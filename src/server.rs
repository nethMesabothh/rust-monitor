use std::{
    collections::HashMap,
    io,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Extension, Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::{Deserialize, Serialize};

use crate::alerts::{ActiveAlert, Alert, Thresholds, Tracker};
use crate::auth::{bearer, random_hex, secrets_match, sha256_hex};
use crate::diskscan::Scanner;
use crate::history::{History, RETENTION_SECS, Sample};
use crate::report::{Report, validate_hostname};
use crate::throttle::Throttle;

const MAX_AGENTS: usize = 10_000;
/// Shorter keys are too easy to guess: nothing limits how often someone may try.
pub const MIN_KEY_LEN: usize = 16;
const MAX_BODY_BYTES: usize = 256 * 1024;

/// What the server remembers about a registered agent. Note: no token here,
/// only its hash.
#[derive(Clone, Serialize, Deserialize)]
struct AgentRecord {
    hostname: String,
    token_hash: String,
}

struct Entry {
    report: Report,
    received: Instant, // server clock: we do not trust the agent's clock
    history: History,
    tracker: Tracker,
}

struct Inner {
    admin_hash: String,
    viewer_hash: String,
    thresholds: Thresholds,
    /// Registered agents, keyed by agent id. Saved to disk.
    agents: RwLock<HashMap<String, AgentRecord>>,
    /// Latest report per agent id. Memory only.
    hosts: RwLock<HashMap<String, Entry>>,
    /// History loaded from disk, waiting for its agent to report again.
    saved_history: Mutex<HashMap<String, Vec<Sample>>>,
    /// Makes sure two history saves never run at the same time.
    history_lock: tokio::sync::Mutex<()>,
    registry_path: Option<PathBuf>,
    /// Wrong tokens per network address.
    throttle: Mutex<Throttle>,
    /// Makes sure two saves never run at the same time.
    persist_lock: tokio::sync::Mutex<()>,
    /// Personal mode: the pages that show program and file names (`local_api`) are switched on.
    local_tools: AtomicBool,
    /// The disk helper (only reachable in personal mode).
    scanner: Scanner,
    cleaner: crate::cleanup::CleanScanner,
    finder: crate::finder::Finder,
    restorer: crate::restore::Restorer,
    restore_env: Mutex<crate::restore::EnvFactory>,
    /// Where the workspace snapshots are (personal mode, when switched on).
    workspace_dir: Mutex<Option<std::path::PathBuf>>,
    updater: crate::update::Updater,
}

/// Shared state. `Clone` copies one pointer (`Arc`), not the data.
#[derive(Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

/// Set by the agent middleware so handlers know *who* is calling.
#[derive(Clone)]
struct AgentId(String);

#[derive(Serialize)]
struct HostSummary {
    agent_id: String,
    hostname: String,
    os: String,
    cpu_percent: f32,
    mem_percent: f64,
    disk_percent: f64,
    last_seen_secs: u64,
    /// "ok", "alert" or "offline"
    status: &'static str,
    alerts: Vec<Alert>,
}

#[derive(Deserialize)]
struct RegisterRequest {
    hostname: String,
}

#[derive(Serialize, Deserialize)]
pub struct RegisterResponse {
    pub agent_id: String,
    /// Shown exactly once. The server keeps only a hash.
    pub token: String,
}

impl AppState {
    /// `admin_key` registers/revokes agents. `viewer_token` reads data.
    /// If `registry_path` exists it is loaded, so agents survive a restart.
    pub fn new(admin_key: &str, viewer_token: &str, registry_path: Option<PathBuf>) -> io::Result<Self> {
        Self::with_thresholds(admin_key, viewer_token, registry_path, Thresholds::default())
    }

    pub fn with_thresholds(
        admin_key: &str,
        viewer_token: &str,
        registry_path: Option<PathBuf>,
        thresholds: Thresholds,
    ) -> io::Result<Self> {
        if admin_key.len() < MIN_KEY_LEN || viewer_token.len() < MIN_KEY_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("the admin key and the viewer token must each be at least {MIN_KEY_LEN} characters"),
            ));
        }
        if admin_key == viewer_token {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the admin key and the viewer token must be different",
            ));
        }
        let agents: HashMap<String, AgentRecord> = match &registry_path {
            Some(p) if p.exists() => {
                // A damaged registry is an error, never silently "no agents".
                serde_json::from_slice(&std::fs::read(p)?).map_err(io::Error::other)?
            }
            _ => HashMap::new(),
        };
        Ok(AppState {
            inner: Arc::new(Inner {
                admin_hash: sha256_hex(admin_key),
                viewer_hash: sha256_hex(viewer_token),
                thresholds,
                agents: RwLock::new(agents),
                hosts: RwLock::new(HashMap::new()),
                saved_history: Mutex::new(HashMap::new()),
                history_lock: tokio::sync::Mutex::new(()),
                registry_path,
                throttle: Mutex::new(Throttle::default()),
                persist_lock: tokio::sync::Mutex::new(()),
                local_tools: AtomicBool::new(false),
                scanner: Scanner::default(),
                cleaner: crate::cleanup::CleanScanner::default(),
                finder: crate::finder::Finder::default(),
                restorer: crate::restore::Restorer::default(),
                restore_env: Mutex::new(crate::restore::real_factory()),
                workspace_dir: Mutex::new(None),
                updater: crate::update::Updater::default(),
            }),
        })
    }

    fn check(headers: &HeaderMap, expected_hash: &str) -> bool {
        bearer(headers).is_some_and(|t| secrets_match(&sha256_hex(t), expected_hash))
    }

    /// Token format is `<agent_id>.<secret>`. Returns the agent id if valid.
    fn authenticate_agent(&self, headers: &HeaderMap) -> Option<String> {
        let (id, secret) = bearer(headers)?.split_once('.')?;
        let agents = self.inner.agents.read().unwrap_or_else(|e| e.into_inner());
        let record = agents.get(id)?;
        secrets_match(&sha256_hex(secret), &record.token_hash).then(|| id.to_string())
    }

    async fn persist(&self) -> io::Result<()> {
        let Some(path) = &self.inner.registry_path else { return Ok(()) };
        let _one_at_a_time = self.inner.persist_lock.lock().await;

        // Copy the data out while holding the lock; write the file after releasing it.
        let json = {
            let agents = self.inner.agents.read().unwrap_or_else(|e| e.into_inner());
            serde_json::to_vec_pretty(&*agents).map_err(io::Error::other)?
        };
        // Write a temp file, then rename: a crash never leaves a half-written registry.
        if let Some(dir) = path.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        let tmp = path.with_extension("json.tmp");
        tokio::fs::write(&tmp, json).await?;
        tokio::fs::rename(&tmp, path).await
    }
}

impl AppState {
    /// Creates an agent record and returns its one-time token.
    /// Used by the HTTP `register` handler and by the built-in agent of `--local` mode.
    pub fn add_agent(&self, hostname: &str) -> Result<RegisterResponse, StatusCode> {
        validate_hostname(hostname).map_err(|_| StatusCode::BAD_REQUEST)?;

        let agent_id = random_hex(8);
        let secret = random_hex(32);
        let mut agents = self.inner.agents.write().unwrap_or_else(|e| e.into_inner());
        if agents.len() >= MAX_AGENTS {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        agents.insert(
            agent_id.clone(),
            AgentRecord { hostname: hostname.to_string(), token_hash: sha256_hex(&secret) },
        );
        Ok(RegisterResponse { token: format!("{agent_id}.{secret}"), agent_id })
    }

    /// Stores one report for an agent that is ALREADY authenticated by the caller.
    pub fn ingest(&self, agent_id: &str, report: Report) -> Result<(), IngestError> {
        report.validate().map_err(IngestError::Invalid)?;
        let now = Instant::now();
        let unix = unix_secs();
        let th = &self.inner.thresholds;

        // Check "still registered" and store under the SAME read lock on `agents`.
        // `revoke` needs the write lock, so it cannot slip in between our check and our store:
        // a revoked agent can never reappear as a ghost machine.
        // (Lock order is always agents -> hosts, and nothing holds both for writing.)
        let agents = self.inner.agents.read().unwrap_or_else(|e| e.into_inner());
        if !agents.contains_key(agent_id) {
            return Err(IngestError::UnknownAgent);
        }
        let mut hosts = self.inner.hosts.write().unwrap_or_else(|e| e.into_inner());
        // Keyed by the authenticated id, not by the hostname the agent claims.
        let entry = hosts.entry(agent_id.to_string()).or_insert_with(|| Entry {
            report: report.clone(),
            received: now,
            // First report since the server started: bring back what was saved on disk.
            history: match self.inner.saved_history.lock().unwrap_or_else(|e| e.into_inner()).remove(agent_id) {
                Some(saved) => History::from_saved(saved, unix),
                None => History::default(),
            },
            tracker: Tracker::default(),
        });
        entry.history.record(now, unix, &report.metrics);
        entry.tracker.update(now, &report.metrics, th);
        entry.report = report;
        entry.received = now;
        drop(hosts);
        drop(agents);
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum IngestError {
    /// The report itself is not acceptable.
    Invalid(&'static str),
    /// The agent was revoked (or never existed).
    UnknownAgent,
}

impl AppState {
    /// Every alert that is active right now, longest-running first.
    pub fn active_alerts(&self) -> Vec<ActiveAlert> {
        let now = Instant::now();
        let th = &self.inner.thresholds;
        let hosts = self.inner.hosts.read().unwrap_or_else(|e| e.into_inner());
        let mut all: Vec<ActiveAlert> = hosts
            .iter()
            .flat_map(|(id, e)| {
                e.tracker
                    .active(now, now.duration_since(e.received), &e.report.metrics, th)
                    .into_iter()
                    .map(|alert| ActiveAlert {
                        agent_id: id.clone(),
                        hostname: e.report.info.hostname.clone(),
                        alert,
                    })
            })
            .collect();
        all.sort_by_key(|a| std::cmp::Reverse(a.alert.since_secs));
        all
    }

    /// Personal mode only: switches on the pages that show program and file names.
    /// Without this call they answer 404.
    pub fn enable_local_tools(&self) {
        self.inner.local_tools.store(true, Ordering::Relaxed);
    }

    /// (CPU %, memory %) of one machine's latest report: the text of the tray tooltip.
    pub fn latest_numbers(&self, agent_id: &str) -> Option<(f32, f64)> {
        let hosts = self.inner.hosts.read().unwrap_or_else(|e| e.into_inner());
        hosts.get(agent_id).map(|e| (e.report.metrics.cpu_percent, e.report.metrics.mem_percent()))
    }

    pub fn restorer(&self) -> &crate::restore::Restorer {
        &self.inner.restorer
    }

    /// Tests: restore with a pretend PC instead of starting real programs.
    pub fn use_restore_env(&self, factory: crate::restore::EnvFactory) {
        *self.inner.restore_env.lock().unwrap_or_else(|e| e.into_inner()) = factory;
    }

    pub fn restore_env(&self) -> (Box<dyn crate::restore::Env + Send>, crate::restore::Guard) {
        let factory = self.inner.restore_env.lock().unwrap_or_else(|e| e.into_inner()).clone();
        factory()
    }

    pub fn set_workspace_dir(&self, dir: std::path::PathBuf) {
        *self.inner.workspace_dir.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir);
    }

    pub fn workspace_dir(&self) -> Option<std::path::PathBuf> {
        self.inner.workspace_dir.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn finder(&self) -> &crate::finder::Finder {
        &self.inner.finder
    }

    pub fn cleaner(&self) -> &crate::cleanup::CleanScanner {
        &self.inner.cleaner
    }

    pub fn updater(&self) -> &crate::update::Updater {
        &self.inner.updater
    }

    pub fn scanner(&self) -> &Scanner {
        &self.inner.scanner
    }

    pub fn local_tools_enabled(&self) -> bool {
        self.inner.local_tools.load(Ordering::Relaxed)
    }

    /// For `--local` mode: a registered agent with a FIXED id, so its saved history
    /// finds its way back after a restart. Its secret is thrown away at once, so nobody
    /// can ever log in as this agent over HTTP: it feeds the server directly instead.
    pub fn ensure_local_agent(&self, id: &str, hostname: &str) {
        let mut agents = self.inner.agents.write().unwrap_or_else(|e| e.into_inner());
        agents.insert(
            id.to_string(),
            AgentRecord { hostname: hostname.to_string(), token_hash: sha256_hex(&random_hex(32)) },
        );
    }

    /// Loads saved history. A missing file is fine (first start). A damaged file is an
    /// error: better to say so than to lose a day of history without a word.
    /// Returns how many machines had history.
    pub fn load_history(&self, path: &std::path::Path) -> io::Result<usize> {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e),
        };
        let loaded: HashMap<String, Vec<Sample>> = serde_json::from_slice(&bytes)
            .map_err(|e| io::Error::other(format!("{} is damaged: {e}", path.display())))?;
        let count = loaded.len();
        *self.inner.saved_history.lock().unwrap_or_else(|e| e.into_inner()) = loaded;
        Ok(count)
    }

    /// Writes the history of every machine (plus history still waiting to be claimed).
    pub async fn save_history(&self, path: &std::path::Path) -> io::Result<()> {
        let _one_at_a_time = self.inner.history_lock.lock().await;

        let json = {
            let mut all: HashMap<String, Vec<Sample>> =
                self.inner.saved_history.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let hosts = self.inner.hosts.read().unwrap_or_else(|e| e.into_inner());
            for (id, e) in hosts.iter() {
                all.insert(id.clone(), e.history.samples());
            }
            // Don't write what would be dropped at load time anyway.
            let oldest = unix_secs().saturating_sub(RETENTION_SECS);
            all.values_mut().for_each(|v| v.retain(|s| s.t >= oldest));
            all.retain(|_, v| !v.is_empty());
            serde_json::to_vec(&all).map_err(io::Error::other)?
        };
        if let Some(dir) = path.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        // Temp file + rename: a crash never leaves a half-written history.
        let tmp = path.with_extension("json.tmp");
        tokio::fs::write(&tmp, json).await?;
        tokio::fs::rename(&tmp, path).await
    }

    /// Saves the history every `every`, until the program ends.
    pub fn spawn_history_saver(&self, path: PathBuf, every: std::time::Duration) {
        let state = self.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(every);
            ticker.tick().await; // the first tick fires at once: skip it
            loop {
                ticker.tick().await;
                let _ = state.save_history(&path).await; // best effort; the next round tries again
            }
        });
    }
}

pub fn router(state: AppState) -> Router {
    let agent_routes = Router::new()
        .route("/api/v1/metrics", post(post_metrics))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_agent));

    let viewer_routes = Router::new()
        .route("/api/v1/hosts", get(list_hosts))
        .route("/api/v1/hosts/{agent_id}", get(get_host))
        .route("/api/v1/hosts/{agent_id}/history", get(get_history))
        .route("/api/v1/alerts", get(list_alerts))
        .merge(crate::local_api::routes())
        .route_layer(middleware::from_fn_with_state(state.clone(), require_viewer));

    let admin_routes = Router::new()
        .route("/api/v1/register", post(register))
        .route("/api/v1/agents/{agent_id}", delete(revoke))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_admin));

    Router::new()
        .route("/", get(|| async { page("text/html; charset=utf-8", include_str!("web/index.html")) }))
        .route("/app.js", get(|| async { page("text/javascript; charset=utf-8", include_str!("web/app.js")) }))
        .route("/app.css", get(|| async { page("text/css; charset=utf-8", include_str!("web/app.css")) }))
        .route("/health", get(|| async { "ok" }))
        .merge(agent_routes)
        .merge(viewer_routes)
        .merge(admin_routes)
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(state)
}

// ---- middleware: runs BEFORE the body is read, so strangers cost us nothing ----

fn unauthorized() -> Response {
    (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")]).into_response()
}

/// The caller's address. It exists only if the server was started with
/// `into_make_service_with_connect_info::<SocketAddr>()`; otherwise we cannot throttle.
fn client_ip(req: &Request) -> Option<IpAddr> {
    req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip())
}

impl AppState {
    /// `Some(429 response)` if this address sent too many wrong tokens recently.
    fn blocked(&self, ip: Option<IpAddr>) -> Option<Response> {
        let wait = self.inner.throttle.lock().unwrap_or_else(|e| e.into_inner()).check(ip?, Instant::now()).err()?;
        Some((StatusCode::TOO_MANY_REQUESTS, [(header::RETRY_AFTER, wait.as_secs().max(1).to_string())]).into_response())
    }

    fn note_failure(&self, ip: Option<IpAddr>) {
        if let Some(ip) = ip {
            self.inner.throttle.lock().unwrap_or_else(|e| e.into_inner()).record_failure(ip, Instant::now());
        }
    }
}

async fn require_agent(State(s): State<AppState>, mut req: Request, next: Next) -> Response {
    let ip = client_ip(&req);
    if let Some(blocked) = s.blocked(ip) {
        return blocked;
    }
    match s.authenticate_agent(req.headers()) {
        Some(id) => {
            req.extensions_mut().insert(AgentId(id));
            next.run(req).await
        }
        None => {
            s.note_failure(ip);
            unauthorized()
        }
    }
}

async fn require_viewer(State(s): State<AppState>, req: Request, next: Next) -> Response {
    let hash = s.inner.viewer_hash.clone();
    guard(&s, req, next, &hash).await
}

async fn require_admin(State(s): State<AppState>, req: Request, next: Next) -> Response {
    let hash = s.inner.admin_hash.clone();
    guard(&s, req, next, &hash).await
}

/// Shared by the viewer and admin checks: throttle, verify, count failures.
async fn guard(s: &AppState, req: Request, next: Next, expected_hash: &str) -> Response {
    let ip = client_ip(&req);
    if let Some(blocked) = s.blocked(ip) {
        return blocked;
    }
    if AppState::check(req.headers(), expected_hash) {
        next.run(req).await
    } else {
        s.note_failure(ip);
        unauthorized()
    }
}

// ---- handlers ----

/// Static files of the dashboard. Compiled into the program with `include_str!`,
/// so there is nothing to deploy next to the executable.
fn page(content_type: &'static str, body: &'static str) -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, content_type),
            // Strict: scripts and styles only from our own server, no inline code at all.
            // Even if an attacker got text into the page, it could not run as a script.
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; \
                 base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
}

async fn register(
    State(state): State<AppState>,
    Json(req): Json<RegisterRequest>,
) -> Result<(StatusCode, Json<RegisterResponse>), StatusCode> {
    let response = state.add_agent(&req.hostname)?;
    if state.persist().await.is_err() {
        // Could not save: undo, so we never hand out a token that a restart would forget.
        state.inner.agents.write().unwrap_or_else(|e| e.into_inner()).remove(&response.agent_id);
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }
    Ok((StatusCode::CREATED, Json(response)))
}

async fn revoke(State(state): State<AppState>, Path(agent_id): Path<String>) -> StatusCode {
    let removed = state.inner.agents.write().unwrap_or_else(|e| e.into_inner()).remove(&agent_id);
    if removed.is_none() {
        return StatusCode::NOT_FOUND;
    }
    state.inner.hosts.write().unwrap_or_else(|e| e.into_inner()).remove(&agent_id);
    match state.persist().await {
        Ok(()) => StatusCode::NO_CONTENT,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

async fn post_metrics(
    State(state): State<AppState>,
    Extension(AgentId(agent_id)): Extension<AgentId>,
    Json(report): Json<Report>,
) -> StatusCode {
    match state.ingest(&agent_id, report) {
        Ok(()) => StatusCode::NO_CONTENT,
        Err(IngestError::Invalid(_)) => StatusCode::BAD_REQUEST,
        Err(IngestError::UnknownAgent) => StatusCode::UNAUTHORIZED,
    }
}

fn unix_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

async fn list_hosts(State(state): State<AppState>) -> Json<Vec<HostSummary>> {
    let now = Instant::now();
    let th = &state.inner.thresholds;
    let hosts = state.inner.hosts.read().unwrap_or_else(|e| e.into_inner());
    let mut list: Vec<HostSummary> = hosts
        .iter()
        .map(|(id, e)| {
            let m = &e.report.metrics;
            let silent = now.duration_since(e.received);
            let alerts = e.tracker.active(now, silent, m, th);
            let status = if alerts.iter().any(|a| a.kind == crate::alerts::AlertKind::Offline) {
                "offline"
            } else if alerts.is_empty() {
                "ok"
            } else {
                "alert"
            };
            HostSummary {
                agent_id: id.clone(),
                hostname: e.report.info.hostname.clone(),
                os: format!("{} {}", e.report.info.os_name, e.report.info.os_version),
                cpu_percent: m.cpu_percent,
                mem_percent: m.mem_percent(),
                disk_percent: m.disk_percent(),
                last_seen_secs: silent.as_secs(),
                status,
                alerts,
            }
        })
        .collect();
    list.sort_by(|a, b| a.hostname.cmp(&b.hostname).then_with(|| a.agent_id.cmp(&b.agent_id)));
    Json(list)
}

async fn list_alerts(State(state): State<AppState>) -> Json<Vec<ActiveAlert>> {
    Json(state.active_alerts())
}

async fn get_host(
    State(state): State<AppState>,
    Path(agent_id): Path<String>,
) -> Result<Json<Report>, StatusCode> {
    let hosts = state.inner.hosts.read().unwrap_or_else(|e| e.into_inner());
    hosts.get(&agent_id).map(|e| Json(e.report.clone())).ok_or(StatusCode::NOT_FOUND)
}

async fn get_history(
    State(state): State<AppState>,
    Path(agent_id): Path<String>,
) -> Result<Json<Vec<Sample>>, StatusCode> {
    let hosts = state.inner.hosts.read().unwrap_or_else(|e| e.into_inner());
    hosts.get(&agent_id).map(|e| Json(e.history.samples())).ok_or(StatusCode::NOT_FOUND)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{metrics::Metrics, system_info::SystemInfo};
    use tokio::net::TcpListener;

    const ADMIN: &str = "admin-key-for-tests";
    const VIEWER: &str = "viewer-token-for-tests";

    pub(super) fn sample(hostname: &str) -> Report {
        let info = SystemInfo {
            hostname: hostname.into(),
            os_name: "TestOS".into(),
            os_version: "1".into(),
            kernel_version: "2".into(),
            cpu_arch: "x86_64".into(),
            uptime_secs: 10,
        };
        let metrics = Metrics {
            cpu_percent: 12.5,
            logical_cores: 4,
            mem_used: 4,
            mem_total: 8,
            disk_used: 1,
            disk_total: 2,
            net_rx_per_sec: 0.0,
            net_tx_per_sec: 0.0,
            top_processes: vec![],
            top_memory: vec![],
            drives: vec![],
        };
        Report::new(&info, &metrics)
    }

    async fn start_with(state: AppState) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        format!("http://{addr}")
    }

    async fn start() -> String {
        start_with(AppState::new(ADMIN, VIEWER, None).unwrap()).await
    }

    #[tokio::test]
    async fn personal_tools_are_hidden_outside_personal_mode() {
        let base = start().await; // normal (multi-machine) mode
        let client = reqwest::Client::new();
        for path in ["/api/v1/local/info", "/api/v1/local/startup"] {
            let r = client.get(format!("{base}{path}")).bearer_auth(VIEWER).send().await.unwrap();
            assert_eq!(r.status(), 404, "{path}");
        }
        let r = client
            .post(format!("{base}/api/v1/local/startup/toggle"))
            .bearer_auth(VIEWER)
            .json(&serde_json::json!({ "id": "user-run:x", "enabled": false }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 404);
    }

    #[tokio::test]
    async fn personal_tools_need_the_viewer_token_even_in_personal_mode() {
        let state = AppState::new(ADMIN, VIEWER, None).unwrap();
        state.enable_local_tools();
        let base = start_with(state).await;
        let client = reqwest::Client::new();
        let get = |path: &'static str| client.get(format!("{base}{path}"));
        assert_eq!(get("/api/v1/local/info").send().await.unwrap().status(), 401, "no token");
        assert_eq!(get("/api/v1/local/info").bearer_auth("wrong").send().await.unwrap().status(), 401);
        assert_eq!(get("/api/v1/local/startup").bearer_auth(ADMIN).send().await.unwrap().status(), 401, "admin key is not a viewer token");
        let toggle = client
            .post(format!("{base}/api/v1/local/startup/toggle"))
            .json(&serde_json::json!({ "id": "user-run:x", "enabled": false }))
            .send()
            .await
            .unwrap();
        assert_eq!(toggle.status(), 401);
    }

    #[tokio::test]
    async fn personal_mode_serves_the_startup_list_and_checks_switch_requests() {
        let state = AppState::new(ADMIN, VIEWER, None).unwrap();
        state.enable_local_tools();
        let base = start_with(state).await;
        let client = reqwest::Client::new();

        let info: serde_json::Value =
            client.get(format!("{base}/api/v1/local/info")).bearer_auth(VIEWER).send().await.unwrap().json().await.unwrap();
        assert_eq!(info["startup"], cfg!(windows));

        let list = client.get(format!("{base}/api/v1/local/startup")).bearer_auth(VIEWER).send().await.unwrap();
        assert_eq!(list.status(), 200);
        let list: serde_json::Value = list.json().await.unwrap();
        assert_eq!(list["supported"], cfg!(windows));
        assert!(list["entries"].is_array());

        let toggle = |body: serde_json::Value| {
            client.post(format!("{base}/api/v1/local/startup/toggle")).bearer_auth(VIEWER).json(&body).send()
        };
        // an id that is not in the list is refused (it never becomes a registry path)
        let r = toggle(serde_json::json!({ "id": "user-run:definitely-not-there-4711", "enabled": false })).await.unwrap();
        assert_eq!(r.status(), 404);
        let r = toggle(serde_json::json!({ "id": "..\\..\\x", "enabled": false })).await.unwrap();
        assert_eq!(r.status(), 404);
        // unknown fields and a missing field are rejected
        let r = toggle(serde_json::json!({ "id": "a", "enabled": true, "extra": 1 })).await.unwrap();
        assert!(r.status().is_client_error());
        let r = toggle(serde_json::json!({ "id": "a" })).await.unwrap();
        assert!(r.status().is_client_error());
    }

    #[tokio::test]
    async fn closing_a_program_is_personal_mode_only_and_needs_the_viewer_token_and_is_safe() {
        let client = reqwest::Client::new();
        let body = serde_json::json!({"name": "whatever.exe"});
        // normal mode: hidden
        let base = start().await;
        let r = client.post(format!("{base}/api/v1/local/process/close")).bearer_auth(VIEWER).json(&body).send().await.unwrap();
        assert_eq!(r.status(), 404);
        // personal mode, no token
        let state = AppState::new(ADMIN, VIEWER, None).unwrap();
        state.enable_local_tools();
        let base = start_with(state).await;
        let post = |body: serde_json::Value| client.post(format!("{base}/api/v1/local/process/close")).bearer_auth(VIEWER).json(&body).send();
        let r = client.post(format!("{base}/api/v1/local/process/close")).json(&body).send().await.unwrap();
        assert_eq!(r.status(), 401);
        // a path or an empty name is refused; a program that does not run is a 404
        assert_eq!(post(serde_json::json!({"name": "C:\\Windows\\notepad.exe"})).await.unwrap().status(), 400);
        assert_eq!(post(serde_json::json!({"name": ""})).await.unwrap().status(), 400);
        assert_eq!(post(serde_json::json!({"name": "no-such-program-4711.exe"})).await.unwrap().status(), 404);
        // unknown or missing fields are rejected
        assert!(post(serde_json::json!({"name": "a.exe", "pid": 4})).await.unwrap().status().is_client_error());
        assert!(post(serde_json::json!({"force": true})).await.unwrap().status().is_client_error());
        // the program that is running this test is the monitor itself: refused with a reason, never closed
        let me = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().to_string();
        if cfg!(windows) {
            let r = post(serde_json::json!({"name": me})).await.unwrap();
            assert_eq!(r.status(), 403);
            let v: serde_json::Value = r.json().await.unwrap();
            assert!(v["error"].as_str().unwrap().starts_with("Not closed"));
        }
    }

    /// A stand-in for GitHub: answers with the given release, or 404.
    async fn fake_github(tag: Option<&'static str>) -> String {
        let app = axum::Router::new().route(
            "/latest",
            axum::routing::get(move || async move {
                match tag {
                    Some(t) => Ok(axum::Json(serde_json::json!({
                        "tag_name": t,
                        "html_url": format!("https://github.com/nethMesabothh/rust-monitor/releases/tag/{t}"),
                    }))),
                    None => Err(StatusCode::NOT_FOUND),
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}/latest")
    }

    #[tokio::test]
    async fn the_update_check_is_personal_mode_only_and_reports_quietly() {
        let client = reqwest::Client::new();
        let get = |base: &str| client.get(format!("{base}/api/v1/local/update")).bearer_auth(VIEWER).send();
        // normal mode: hidden; personal mode without a token: refused
        let base = start().await;
        assert_eq!(get(&base).await.unwrap().status(), 404);
        let state = AppState::new(ADMIN, VIEWER, None).unwrap();
        state.enable_local_tools();
        let base = start_with(state).await;
        let r = client.get(format!("{base}/api/v1/local/update")).send().await.unwrap();
        assert_eq!(r.status(), 401);

        let case = |tag: Option<&'static str>, enabled: bool| async move {
            let state = AppState::new(ADMIN, VIEWER, None).unwrap();
            state.enable_local_tools();
            state.updater().use_api_url(&fake_github(tag).await);
            state.updater().configure(enabled);
            let base = start_with(state).await;
            let v: serde_json::Value = reqwest::Client::new()
                .get(format!("{base}/api/v1/local/update")).bearer_auth(VIEWER).send().await.unwrap().json().await.unwrap();
            let open = reqwest::Client::new()
                .post(format!("{base}/api/v1/local/update/open")).bearer_auth(VIEWER).send().await.unwrap().status();
            (v, open)
        };
        // an older or equal release: no update, and the open button has nothing to open
        let (v, open) = case(Some("v0.0.1"), true).await;
        assert_eq!(v["newer"], false);
        assert_eq!(v["latest"], "0.0.1");
        assert_eq!(v["current"], env!("CARGO_PKG_VERSION"));
        assert_eq!(open, 404);
        // a newer release
        let (v, _) = case(Some("v999.0.0"), true).await;
        assert_eq!(v["newer"], true);
        assert_eq!(v["latest"], "999.0.0");
        // GitHub says "not found" (private project): a quiet problem, never an error or a claimed update
        let (v, open) = case(None, true).await;
        assert_eq!(v["newer"], false);
        assert!(v["problem"].as_str().unwrap().contains("private"));
        assert_eq!(open, 404);
        // switched off in settings: nothing is asked
        let (v, _) = case(Some("v999.0.0"), false).await;
        assert_eq!(v["enabled"], false);
        assert_eq!(v["newer"], false);
    }

    #[tokio::test]
    async fn the_cleanup_scan_is_personal_mode_only_reads_sizes_and_deletes_nothing() {
        use std::time::Duration;
        let tmp = std::env::temp_dir().join(format!("rm-api-clean-{}", random_hex(6)));
        std::fs::create_dir_all(&tmp).unwrap();
        let old = tmp.join("old.tmp");
        std::fs::write(&old, vec![1u8; 700]).unwrap();
        std::fs::File::options().write(true).open(&old).unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(3 * 86_400)).unwrap();

        let client = reqwest::Client::new();
        // normal mode: hidden; personal mode without a token: refused
        let base = start().await;
        let r = client.get(format!("{base}/api/v1/local/clean")).bearer_auth(VIEWER).send().await.unwrap();
        assert_eq!(r.status(), 404);
        let r = client.post(format!("{base}/api/v1/local/clean/scan")).bearer_auth(VIEWER).send().await.unwrap();
        assert_eq!(r.status(), 404);

        let state = AppState::new(ADMIN, VIEWER, None).unwrap();
        state.enable_local_tools();
        state.cleaner().use_dirs(crate::cleanup::Dirs { temp: Some(tmp.clone()), ..Default::default() });
        let base = start_with(state).await;
        let r = client.get(format!("{base}/api/v1/local/clean")).send().await.unwrap();
        assert_eq!(r.status(), 401);
        let get = || client.get(format!("{base}/api/v1/local/clean")).bearer_auth(VIEWER).send();

        let before: serde_json::Value = get().await.unwrap().json().await.unwrap();
        assert_eq!(before["running"], false);
        assert!(before["result"].is_null());

        // nothing from the page can change what is scanned: a body is ignored, not used as a path
        let started = client.post(format!("{base}/api/v1/local/clean/scan")).bearer_auth(VIEWER)
            .json(&serde_json::json!({"path": "C:\\"})).send().await.unwrap();
        assert_eq!(started.status(), 202);

        let mut result = serde_json::Value::Null;
        for _ in 0..200 {
            let s: serde_json::Value = get().await.unwrap().json().await.unwrap();
            if s["running"] == false && !s["result"].is_null() {
                result = s["result"].clone();
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let temp = result["categories"].as_array().unwrap().iter().find(|c| c["id"] == "temp").unwrap().clone();
        assert_eq!(temp["bytes"], 700);
        assert_eq!(temp["files"], 1);
        assert!(old.exists(), "the scan deletes nothing");
        std::fs::remove_dir_all(tmp).unwrap();
    }

    #[tokio::test]
    async fn deleting_cleanup_files_needs_personal_mode_the_token_a_confirmation_and_known_ids() {
        use std::time::Duration;
        let root = std::env::temp_dir().join(format!("rm-api-del-{}", random_hex(6)));
        let t = root.join("Temp");
        std::fs::create_dir_all(&t).unwrap();
        let (old, fresh) = (t.join("old.tmp"), t.join("fresh.tmp"));
        std::fs::write(&old, vec![1u8; 700]).unwrap();
        std::fs::write(&fresh, vec![1u8; 50]).unwrap();
        std::fs::File::options().write(true).open(&old).unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(3 * 86_400)).unwrap();
        let outside = root.join("keep.txt");
        std::fs::write(&outside, "keep").unwrap();

        let client = reqwest::Client::new();
        let body = serde_json::json!({"ids": ["temp"], "confirm": true});
        // normal mode: hidden
        let base = start().await;
        let r = client.post(format!("{base}/api/v1/local/clean/delete")).bearer_auth(VIEWER).json(&body).send().await.unwrap();
        assert_eq!(r.status(), 404);

        let state = AppState::new(ADMIN, VIEWER, None).unwrap();
        state.enable_local_tools();
        state.cleaner().use_dirs(crate::cleanup::Dirs { temp: Some(t.clone()), ..Default::default() });
        let base = start_with(state).await;
        let r = client.post(format!("{base}/api/v1/local/clean/delete")).json(&body).send().await.unwrap();
        assert_eq!(r.status(), 401);
        let post = |b: serde_json::Value| client.post(format!("{base}/api/v1/local/clean/delete")).bearer_auth(VIEWER).json(&b).send();
        // no confirmation, unknown ids, a path, an empty list, missing fields: all refused, nothing deleted
        for bad in [
            serde_json::json!({"ids": ["temp"], "confirm": false}),
            serde_json::json!({"ids": ["temp"]}),
            serde_json::json!({"confirm": true}),
            serde_json::json!({"ids": [], "confirm": true}),
            serde_json::json!({"ids": ["C:\\Windows"], "confirm": true}),
            serde_json::json!({"ids": ["temp", "everything"], "confirm": true}),
            serde_json::json!({"ids": ["temp"], "confirm": true, "path": "C:\\"}),
        ] {
            assert!(post(bad.clone()).await.unwrap().status().is_client_error(), "{bad}");
        }
        assert!(old.exists() && fresh.exists() && outside.exists(), "refused calls delete nothing");

        let r = post(body.clone()).await.unwrap();
        assert_eq!(r.status(), 202);
        let get = || client.get(format!("{base}/api/v1/local/clean")).bearer_auth(VIEWER).send();
        let mut status = serde_json::Value::Null;
        for _ in 0..200 {
            let s: serde_json::Value = get().await.unwrap().json().await.unwrap();
            if s["running"] == false && !s["report"].is_null() && !s["result"].is_null() {
                status = s;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(status["report"]["deleted_files"], 1);
        assert_eq!(status["report"]["freed_bytes"], 700);
        assert!(!old.exists(), "the old file is deleted");
        assert!(fresh.exists() && outside.exists(), "fresh files and neighbours stay");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn the_workspace_list_is_personal_mode_only_needs_the_token_and_only_reads() {
        use crate::workspace::{FORMAT_VERSION, Rect, SavedApp, SavedWindow, Snapshot, Store, WinState};
        let dir = std::env::temp_dir().join(format!("rm-api-ws-{}", random_hex(6)));
        let store = Store::new(&dir, 10);
        let window = SavedWindow { monitor: 0, rect: Rect { x: 1, y: 2, width: 300, height: 200 }, state: WinState::Normal };
        store
            .save_current(&Snapshot {
                version: FORMAT_VERSION,
                created_unix: 1_700_000_000,
                reason: "timer".into(),
                monitors: vec![Rect { x: 0, y: 0, width: 1920, height: 1080 }],
                apps: vec![SavedApp { name: "editor".into(), exe: "C:\\Apps\\editor.exe".into(), windows: vec![window.clone(), window] }],
            })
            .unwrap();
        store.archive_current().unwrap();

        let client = reqwest::Client::new();
        let base = start().await;
        let r = client.get(format!("{base}/api/v1/local/workspace")).bearer_auth(VIEWER).send().await.unwrap();
        assert_eq!(r.status(), 404, "not in personal mode");

        let state = AppState::new(ADMIN, VIEWER, None).unwrap();
        state.enable_local_tools();
        let base = start_with(state.clone()).await;
        let url = format!("{base}/api/v1/local/workspace");
        let r = client.get(&url).bearer_auth(VIEWER).send().await.unwrap();
        assert_eq!(r.status(), 404, "switched off: no folder set");
        let info: serde_json::Value = client.get(format!("{base}/api/v1/local/info")).bearer_auth(VIEWER).send().await.unwrap().json().await.unwrap();
        assert_eq!(info["workspace"], false);

        state.set_workspace_dir(dir.clone());
        assert_eq!(client.get(&url).send().await.unwrap().status(), 401);
        let v: serde_json::Value = client.get(&url).bearer_auth(VIEWER).send().await.unwrap().json().await.unwrap();
        assert_eq!(v["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(v["sessions"][0]["apps_count"], 1);
        assert_eq!(v["sessions"][0]["windows_count"], 2);
        assert_eq!(v["sessions"][0]["apps"][0]["name"], "editor");
        assert_eq!(v["sessions"][0]["apps"][0]["already_open"], false);
        assert_eq!(v["default_id"], v["sessions"][0]["id"]);
        let info: serde_json::Value = client.get(format!("{base}/api/v1/local/info")).bearer_auth(VIEWER).send().await.unwrap().json().await.unwrap();
        assert_eq!(info["workspace"], true);
        // only a read: it cannot be asked to do anything
        assert_eq!(client.post(&url).bearer_auth(VIEWER).send().await.unwrap().status(), 405);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn restoring_needs_confirmation_takes_numbers_not_paths_and_starts_only_what_was_ticked() {
        use crate::restore::{Env, FoundWindow, Guard};
        use crate::workspace::{FORMAT_VERSION, Rect, SavedApp, SavedWindow, Snapshot, Store, WinState};
        use std::collections::HashSet;
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        /// A pretend PC: starting a program only writes its name down.
        struct Pretend(Arc<Mutex<Vec<String>>>);
        impl Env for Pretend {
            fn running_exes(&mut self) -> HashSet<String> {
                HashSet::new()
            }
            fn launch(&mut self, exe: &std::path::Path) -> std::io::Result<()> {
                self.0.lock().unwrap().push(exe.file_name().unwrap().to_string_lossy().to_string());
                Ok(())
            }
            fn windows(&mut self) -> Vec<FoundWindow> {
                Vec::new()
            }
            fn monitors(&mut self) -> Vec<Rect> {
                Vec::new()
            }
            fn place(&mut self, _: isize, _: Rect, _: WinState) -> bool {
                true
            }
            fn elapsed(&mut self) -> Duration {
                Duration::from_secs(60) // no waiting for windows that will never come
            }
            fn pause(&mut self, _: Duration) {}
        }

        let dir = std::env::temp_dir().join(format!("rm-api-restore-{}", random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let mk = |name: &str| {
            let exe = dir.join(format!("{name}.exe"));
            std::fs::write(&exe, b"x").unwrap();
            SavedApp {
                name: name.into(),
                exe: exe.to_string_lossy().to_string(),
                windows: vec![SavedWindow { monitor: 0, rect: Rect { x: 1, y: 2, width: 300, height: 200 }, state: WinState::Normal }],
            }
        };
        let store = Store::new(&dir.join("ws"), 10);
        store
            .save_current(&Snapshot {
                version: FORMAT_VERSION,
                created_unix: 1_700_000_000,
                reason: "timer".into(),
                monitors: vec![Rect { x: 0, y: 0, width: 1920, height: 1080 }],
                apps: vec![mk("alpha"), mk("beta"), mk("gamma")],
            })
            .unwrap();
        store.archive_current().unwrap();
        let session_id = store.sessions_with_ids()[0].0.clone();

        let client = reqwest::Client::new();
        let base = start().await;
        let url = format!("{base}/api/v1/local/workspace/restore");
        let body = serde_json::json!({"session_id": session_id, "apps": [0], "confirm": true});
        let r = client.post(&url).bearer_auth(VIEWER).json(&body).send().await.unwrap();
        assert_eq!(r.status(), 404, "not in personal mode");

        let started = Arc::new(Mutex::new(Vec::new()));
        let state = AppState::new(ADMIN, VIEWER, None).unwrap();
        state.enable_local_tools();
        state.set_workspace_dir(dir.join("ws"));
        let log = started.clone();
        state.use_restore_env(Arc::new(move || {
            (
                Box::new(Pretend(log.clone())) as Box<dyn Env + Send>,
                Guard { windows_dir: None, own_pid: 0, untrusted_dirs: vec![] },
            )
        }));
        let base = start_with(state).await;
        let url = format!("{base}/api/v1/local/workspace/restore");
        let post = |b: serde_json::Value| client.post(&url).bearer_auth(VIEWER).json(&b).send();
        assert_eq!(client.post(&url).json(&body).send().await.unwrap().status(), 401);

        // refused: no confirmation, unknown session, unknown number, nothing chosen, a path instead of a number, an extra field
        for (bad, status) in [
            (serde_json::json!({"session_id": session_id, "apps": [0], "confirm": false}), 400),
            (serde_json::json!({"session_id": "session-1", "apps": [0], "confirm": true}), 404),
            (serde_json::json!({"session_id": "../../etc", "apps": [0], "confirm": true}), 404),
            (serde_json::json!({"session_id": session_id, "apps": [7], "confirm": true}), 400),
            (serde_json::json!({"session_id": session_id, "apps": [], "confirm": true}), 400),
            (serde_json::json!({"session_id": session_id, "apps": ["C:\\Windows\\notepad.exe"], "confirm": true}), 422),
            (serde_json::json!({"session_id": session_id, "apps": [0], "confirm": true, "exe": "C:\\x.exe"}), 422),
        ] {
            let r = post(bad.clone()).await.unwrap();
            assert_eq!(r.status(), status, "{bad}");
        }
        assert!(started.lock().unwrap().is_empty(), "refused calls start nothing");

        // ticked: the first and the third
        let r = post(serde_json::json!({"session_id": session_id, "apps": [2, 0, 0], "confirm": true})).await.unwrap();
        assert_eq!(r.status(), 202);
        let mut status = serde_json::Value::Null;
        for _ in 0..200 {
            let s: serde_json::Value = client.get(&url).bearer_auth(VIEWER).send().await.unwrap().json().await.unwrap();
            if s["running"] == false && !s["report"].is_null() {
                status = s;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(*started.lock().unwrap(), vec!["alpha.exe".to_string(), "gamma.exe".to_string()], "only the ticked ones, in saved order, once");
        let results = status["report"]["results"].as_array().unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0]["outcome"], "started");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn the_finder_is_personal_mode_only_and_deletes_only_ids_of_the_latest_scan() {
        use std::time::Duration;
        let home = std::env::temp_dir().join(format!("rm-api-find-{}", random_hex(6)));
        let project = home.join("web");
        std::fs::create_dir_all(project.join("node_modules/pkg")).unwrap();
        std::fs::write(project.join("package.json"), "{}").unwrap();
        std::fs::write(project.join("node_modules/pkg/big.bin"), vec![1u8; 11 * 1024 * 1024]).unwrap();
        let other = home.join("keep.txt");
        std::fs::write(&other, "keep").unwrap();

        let client = reqwest::Client::new();
        let base = start().await;
        for path in ["/api/v1/local/finder"] {
            let r = client.get(format!("{base}{path}")).bearer_auth(VIEWER).send().await.unwrap();
            assert_eq!(r.status(), 404, "{path}");
        }
        let r = client.post(format!("{base}/api/v1/local/finder/scan")).bearer_auth(VIEWER).send().await.unwrap();
        assert_eq!(r.status(), 404);

        let state = AppState::new(ADMIN, VIEWER, None).unwrap();
        state.enable_local_tools();
        state.finder().use_dirs(crate::cleanup::Dirs { home: Some(home.clone()), ..Default::default() });
        let base = start_with(state).await;
        let r = client.get(format!("{base}/api/v1/local/finder")).send().await.unwrap();
        assert_eq!(r.status(), 401);
        let get = || client.get(format!("{base}/api/v1/local/finder")).bearer_auth(VIEWER).send();
        let post = |path: &str, b: serde_json::Value| client.post(format!("{base}{path}")).bearer_auth(VIEWER).json(&b).send();

        // nothing to delete before a scan
        let r = post("/api/v1/local/finder/delete", serde_json::json!({"scan_id": "x", "ids": [0], "confirm": true})).await.unwrap();
        assert_eq!(r.status(), 409);

        assert_eq!(post("/api/v1/local/finder/scan", serde_json::json!({})).await.unwrap().status(), 202);
        let mut result = serde_json::Value::Null;
        for _ in 0..200 {
            let s: serde_json::Value = get().await.unwrap().json().await.unwrap();
            if s["running"] == false && !s["result"].is_null() {
                result = s["result"].clone();
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(result["dev"].as_array().unwrap().len(), 1);
        assert_eq!(result["dev"][0]["kind"], "node_modules");
        let scan_id = result["scan_id"].as_str().unwrap().to_string();

        // refused: no confirmation, an old scan id, an unknown id, a path instead of an id, an empty list, an extra field
        for (bad, why) in [
            (serde_json::json!({"scan_id": scan_id, "ids": [0], "confirm": false}), "no confirmation"),
            (serde_json::json!({"scan_id": "old", "ids": [0], "confirm": true}), "old scan"),
            (serde_json::json!({"scan_id": scan_id, "ids": [5], "confirm": true}), "unknown id"),
            (serde_json::json!({"scan_id": scan_id, "ids": ["C:\\Windows"], "confirm": true}), "a path"),
            (serde_json::json!({"scan_id": scan_id, "ids": [], "confirm": true}), "empty"),
            (serde_json::json!({"scan_id": scan_id, "ids": [0], "confirm": true, "path": "C:\\"}), "extra field"),
        ] {
            let r = post("/api/v1/local/finder/delete", bad).await.unwrap();
            assert!(r.status().is_client_error(), "{why}");
        }
        assert!(project.join("node_modules/pkg/big.bin").exists(), "refused calls delete nothing");

        let r = post("/api/v1/local/finder/delete", serde_json::json!({"scan_id": scan_id, "ids": [0], "confirm": true})).await.unwrap();
        assert_eq!(r.status(), 202);
        let mut status = serde_json::Value::Null;
        for _ in 0..200 {
            let s: serde_json::Value = get().await.unwrap().json().await.unwrap();
            if s["running"] == false && !s["report"].is_null() && !s["result"].is_null() {
                status = s;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(status["report"]["items"][0]["removed"], true);
        assert!(!project.join("node_modules").exists());
        assert!(project.join("package.json").exists() && other.exists(), "the project and neighbours stay");
        assert_eq!(status["result"]["dev"].as_array().unwrap().len(), 0, "measured again");
        std::fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn the_disk_helper_is_personal_mode_only_and_needs_the_viewer_token() {
        let client = reqwest::Client::new();
        // normal mode: hidden
        let base = start().await;
        let r = client.get(format!("{base}/api/v1/local/disk")).bearer_auth(VIEWER).send().await.unwrap();
        assert_eq!(r.status(), 404);
        let r = client.post(format!("{base}/api/v1/local/disk/scan")).bearer_auth(VIEWER).json(&serde_json::json!({"root": "home"})).send().await.unwrap();
        assert_eq!(r.status(), 404);
        // personal mode, but no token
        let state = AppState::new(ADMIN, VIEWER, None).unwrap();
        state.enable_local_tools();
        let base = start_with(state).await;
        let r = client.get(format!("{base}/api/v1/local/disk")).send().await.unwrap();
        assert_eq!(r.status(), 401);
        let r = client.post(format!("{base}/api/v1/local/disk/scan")).json(&serde_json::json!({"root": "home"})).send().await.unwrap();
        assert_eq!(r.status(), 401);
    }

    #[tokio::test]
    async fn a_disk_scan_can_be_started_and_read_back() {
        use std::time::Duration;
        let tmp = std::env::temp_dir().join(format!("rm-api-disk-{}", random_hex(6)));
        std::fs::create_dir_all(tmp.join("sub")).unwrap();
        std::fs::write(tmp.join("sub/a.bin"), vec![1u8; 300]).unwrap();
        std::fs::write(tmp.join("b.bin"), vec![1u8; 700]).unwrap();

        let state = AppState::new(ADMIN, VIEWER, None).unwrap();
        state.enable_local_tools();
        state.scanner().use_roots(tmp.clone(), tmp.clone());
        let base = start_with(state).await;
        let client = reqwest::Client::new();
        let get = || client.get(format!("{base}/api/v1/local/disk")).bearer_auth(VIEWER).send();

        let before: serde_json::Value = get().await.unwrap().json().await.unwrap();
        assert_eq!(before["running"], false);
        assert!(before["result"].is_null(), "nothing scanned yet");

        let post = |body: serde_json::Value| client.post(format!("{base}/api/v1/local/disk/scan")).bearer_auth(VIEWER).json(&body).send();
        // only the two named places are accepted: never a path from the browser
        assert!(post(serde_json::json!({"root": "C:\\Windows"})).await.unwrap().status().is_client_error());
        assert!(post(serde_json::json!({"root": "home", "path": "C:\\"})).await.unwrap().status().is_client_error());
        assert!(post(serde_json::json!({})).await.unwrap().status().is_client_error());

        let started = post(serde_json::json!({"root": "home"})).await.unwrap();
        assert_eq!(started.status(), 202);

        let mut result = serde_json::Value::Null;
        for _ in 0..200 {
            let s: serde_json::Value = get().await.unwrap().json().await.unwrap();
            if s["running"] == false && !s["result"].is_null() {
                result = s["result"].clone();
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(result["total_bytes"], 1000);
        assert_eq!(result["files"][0]["bytes"], 700);
        assert_eq!(result["folders"][0]["bytes"], 300);
        assert!(result["stopped_early"].is_null());
        std::fs::remove_dir_all(tmp).unwrap();
    }

    #[tokio::test]
    async fn a_second_scan_is_refused_while_one_runs() {
        use std::time::Duration;
        // a big enough folder and a tiny time budget are not needed: just start twice quickly on a slow root
        let tmp = std::env::temp_dir().join(format!("rm-api-disk2-{}", random_hex(6)));
        for i in 0..300 {
            std::fs::create_dir_all(tmp.join(format!("d{i}"))).unwrap();
            std::fs::write(tmp.join(format!("d{i}/f.bin")), b"x").unwrap();
        }
        let state = AppState::new(ADMIN, VIEWER, None).unwrap();
        state.enable_local_tools();
        state.scanner().use_roots(tmp.clone(), tmp.clone());
        let scanner = state.scanner().clone();
        let base = start_with(state).await;
        let client = reqwest::Client::new();
        let post = || client.post(format!("{base}/api/v1/local/disk/scan")).bearer_auth(VIEWER).json(&serde_json::json!({"root": "system"})).send();

        let first = post().await.unwrap().status();
        let second = post().await.unwrap().status();
        // The scan may already be over when the second request arrives (a fast machine): then 202 again is fine.
        assert_eq!(first, 202);
        assert!(second == 409 || second == 202, "{second}");
        while scanner.status().running {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        std::fs::remove_dir_all(tmp).unwrap();
    }

    async fn enroll(client: &reqwest::Client, base: &str, hostname: &str) -> RegisterResponse {
        client
            .post(format!("{base}/api/v1/register"))
            .bearer_auth(ADMIN)
            .json(&serde_json::json!({ "hostname": hostname }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn register_needs_admin_key() {
        let base = start().await;
        let c = reqwest::Client::new();
        let url = format!("{base}/api/v1/register");
        let body = serde_json::json!({ "hostname": "PC" });

        assert_eq!(c.post(&url).json(&body).send().await.unwrap().status(), 401);
        assert_eq!(c.post(&url).bearer_auth("wrong").json(&body).send().await.unwrap().status(), 401);
        // the viewer token must not be able to register agents
        assert_eq!(c.post(&url).bearer_auth(VIEWER).json(&body).send().await.unwrap().status(), 401);
        assert_eq!(c.post(&url).bearer_auth(ADMIN).json(&body).send().await.unwrap().status(), 201);
    }

    #[tokio::test]
    async fn metrics_need_a_valid_agent_token() {
        let base = start().await;
        let c = reqwest::Client::new();
        let url = format!("{base}/api/v1/metrics");
        let agent = enroll(&c, &base, "PC-1").await;

        assert_eq!(c.post(&url).json(&sample("PC-1")).send().await.unwrap().status(), 401);
        assert_eq!(c.post(&url).bearer_auth("nonsense").json(&sample("PC-1")).send().await.unwrap().status(), 401);
        // right id, wrong secret
        let forged = format!("{}.{}", agent.agent_id, "0".repeat(64));
        assert_eq!(c.post(&url).bearer_auth(forged).json(&sample("PC-1")).send().await.unwrap().status(), 401);
        // admin and viewer tokens are not agent tokens
        assert_eq!(c.post(&url).bearer_auth(ADMIN).json(&sample("PC-1")).send().await.unwrap().status(), 401);
        assert_eq!(c.post(&url).bearer_auth(&agent.token).json(&sample("PC-1")).send().await.unwrap().status(), 204);
    }

    #[tokio::test]
    async fn reading_needs_the_viewer_token() {
        let base = start().await;
        let c = reqwest::Client::new();
        let agent = enroll(&c, &base, "PC-1").await;
        c.post(format!("{base}/api/v1/metrics")).bearer_auth(&agent.token).json(&sample("PC-1")).send().await.unwrap();

        let url = format!("{base}/api/v1/hosts");
        assert_eq!(c.get(&url).send().await.unwrap().status(), 401);
        assert_eq!(c.get(&url).bearer_auth(&agent.token).send().await.unwrap().status(), 401);
        assert_eq!(c.get(&url).bearer_auth(ADMIN).send().await.unwrap().status(), 401);

        let list: serde_json::Value = c.get(&url).bearer_auth(VIEWER).send().await.unwrap().json().await.unwrap();
        assert_eq!(list[0]["hostname"], "PC-1");
        assert_eq!(list[0]["mem_percent"], 50.0);

        let one = format!("{base}/api/v1/hosts/{}", agent.agent_id);
        let full: Report = c.get(&one).bearer_auth(VIEWER).send().await.unwrap().json().await.unwrap();
        assert_eq!(full.metrics.logical_cores, 4);
        let missing = c.get(format!("{base}/api/v1/hosts/nobody")).bearer_auth(VIEWER).send().await.unwrap();
        assert_eq!(missing.status(), 404);
    }

    #[tokio::test]
    async fn two_agents_cannot_overwrite_each_other_by_claiming_a_hostname() {
        let base = start().await;
        let c = reqwest::Client::new();
        let a = enroll(&c, &base, "SAME-NAME").await;
        let b = enroll(&c, &base, "SAME-NAME").await;
        for agent in [&a, &b] {
            c.post(format!("{base}/api/v1/metrics")).bearer_auth(&agent.token).json(&sample("SAME-NAME")).send().await.unwrap();
        }
        let list: Vec<serde_json::Value> =
            c.get(format!("{base}/api/v1/hosts")).bearer_auth(VIEWER).send().await.unwrap().json().await.unwrap();
        assert_eq!(list.len(), 2);
    }

    #[tokio::test]
    async fn revoked_agent_is_locked_out_and_its_data_removed() {
        let base = start().await;
        let c = reqwest::Client::new();
        let agent = enroll(&c, &base, "PC-1").await;
        let post = || c.post(format!("{base}/api/v1/metrics")).bearer_auth(&agent.token).json(&sample("PC-1")).send();
        assert_eq!(post().await.unwrap().status(), 204);

        let url = format!("{base}/api/v1/agents/{}", agent.agent_id);
        assert_eq!(c.delete(&url).bearer_auth(VIEWER).send().await.unwrap().status(), 401);
        assert_eq!(c.delete(&url).bearer_auth(ADMIN).send().await.unwrap().status(), 204);
        assert_eq!(c.delete(&url).bearer_auth(ADMIN).send().await.unwrap().status(), 404);

        assert_eq!(post().await.unwrap().status(), 401);
        let list: Vec<serde_json::Value> =
            c.get(format!("{base}/api/v1/hosts")).bearer_auth(VIEWER).send().await.unwrap().json().await.unwrap();
        assert!(list.is_empty());
    }

    #[tokio::test]
    async fn rejects_bad_input_from_a_valid_agent() {
        let base = start().await;
        let c = reqwest::Client::new();
        let agent = enroll(&c, &base, "PC-1").await;
        let url = format!("{base}/api/v1/metrics");

        let r = c.post(&url).bearer_auth(&agent.token).json(&sample("")).send().await.unwrap();
        assert_eq!(r.status(), 400);
        let r = c.post(&url).bearer_auth(&agent.token).json(&serde_json::json!({"hello": 1})).send().await.unwrap();
        assert!(r.status().is_client_error());
        let big = vec![b' '; MAX_BODY_BYTES + 1];
        let r = c.post(&url).bearer_auth(&agent.token).header("content-type", "application/json").body(big).send().await.unwrap();
        assert_eq!(r.status(), 413);
        // empty hostname cannot be registered either
        let r = c.post(format!("{base}/api/v1/register")).bearer_auth(ADMIN).json(&serde_json::json!({"hostname": ""})).send().await.unwrap();
        assert_eq!(r.status(), 400);
    }

    #[tokio::test]
    async fn registry_survives_a_restart_and_stores_no_plain_token() {
        let dir = std::env::temp_dir().join(format!("rm-test-{}", random_hex(6)));
        let path = dir.join("agents.json");
        let c = reqwest::Client::new();

        let base1 = start_with(AppState::new(ADMIN, VIEWER, Some(path.clone())).unwrap()).await;
        let agent = enroll(&c, &base1, "PC-1").await;

        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains(&agent.agent_id));
        let secret = agent.token.split_once('.').unwrap().1;
        assert!(!saved.contains(secret), "the registry must not contain the secret");

        // "restart": a brand-new server state loaded from the same file
        let base2 = start_with(AppState::new(ADMIN, VIEWER, Some(path.clone())).unwrap()).await;
        let r = c.post(format!("{base2}/api/v1/metrics")).bearer_auth(&agent.token).json(&sample("PC-1")).send().await.unwrap();
        assert_eq!(r.status(), 204);

        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn damaged_registry_is_an_error_not_an_empty_list() {
        let dir = std::env::temp_dir().join(format!("rm-test-{}", random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("agents.json");
        std::fs::write(&path, "{ this is not json").unwrap();
        assert!(AppState::new(ADMIN, VIEWER, Some(path)).is_err());
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn page_is_public_but_carries_security_headers() {
        let base = start().await;
        let r = reqwest::get(format!("{base}/")).await.unwrap();
        assert_eq!(r.status(), 200);
        let csp = r.headers()["content-security-policy"].to_str().unwrap();
        assert!(csp.contains("default-src 'none'") && csp.contains("script-src 'self'"));
        assert!(!csp.contains("unsafe-inline"), "no inline code allowed");
        let js = reqwest::get(format!("{base}/app.js")).await.unwrap();
        assert!(js.headers()["content-type"].to_str().unwrap().starts_with("text/javascript"));
        let css = reqwest::get(format!("{base}/app.css")).await.unwrap();
        assert!(css.headers()["content-type"].to_str().unwrap().starts_with("text/css"));
        assert_eq!(r.headers()["x-content-type-options"], "nosniff");
        assert_eq!(reqwest::get(format!("{base}/health")).await.unwrap().status(), 200);
    }

    fn fast_alerts() -> Thresholds {
        Thresholds {
            cpu: 10.0, // the sample has 12.5% CPU, so it breaches at once
            sustain: std::time::Duration::ZERO,
            offline_after: std::time::Duration::from_millis(300),
            ..Thresholds::default()
        }
    }

    #[tokio::test]
    async fn history_and_alerts_are_served_and_protected() {
        let state = AppState::with_thresholds(ADMIN, VIEWER, None, fast_alerts()).unwrap();
        let base = start_with(state).await;
        let c = reqwest::Client::new();
        let agent = enroll(&c, &base, "PC-1").await;
        for _ in 0..3 {
            c.post(format!("{base}/api/v1/metrics")).bearer_auth(&agent.token).json(&sample("PC-1")).send().await.unwrap();
        }

        // history: 3 reports in a row, but only one sample per 10 s is kept
        let url = format!("{base}/api/v1/hosts/{}/history", agent.agent_id);
        assert_eq!(c.get(&url).send().await.unwrap().status(), 401);
        assert_eq!(c.get(&url).bearer_auth(&agent.token).send().await.unwrap().status(), 401);
        let h: Vec<serde_json::Value> = c.get(&url).bearer_auth(VIEWER).send().await.unwrap().json().await.unwrap();
        assert_eq!(h.len(), 1);
        assert_eq!(h[0]["cpu"], 12.5);
        assert_eq!(h[0]["mem"], 50.0);
        let r = c.get(format!("{base}/api/v1/hosts/nobody/history")).bearer_auth(VIEWER).send().await.unwrap();
        assert_eq!(r.status(), 404);

        // alerts
        let url = format!("{base}/api/v1/alerts");
        assert_eq!(c.get(&url).send().await.unwrap().status(), 401);
        let alerts: Vec<serde_json::Value> = c.get(&url).bearer_auth(VIEWER).send().await.unwrap().json().await.unwrap();
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0]["kind"], "cpu");
        assert_eq!(alerts[0]["hostname"], "PC-1");

        let hosts: Vec<serde_json::Value> =
            c.get(format!("{base}/api/v1/hosts")).bearer_auth(VIEWER).send().await.unwrap().json().await.unwrap();
        assert_eq!(hosts[0]["status"], "alert");
        assert_eq!(hosts[0]["disk_percent"], 50.0);
    }

    #[tokio::test]
    async fn silent_machine_turns_offline() {
        let state = AppState::with_thresholds(ADMIN, VIEWER, None, fast_alerts()).unwrap();
        let base = start_with(state).await;
        let c = reqwest::Client::new();
        let agent = enroll(&c, &base, "PC-1").await;
        c.post(format!("{base}/api/v1/metrics")).bearer_auth(&agent.token).json(&sample("PC-1")).send().await.unwrap();

        // Offline after 300 ms of silence. Poll for up to 10 s instead of sleeping a fixed time,
        // so a slow or busy computer cannot make this test fail.
        let mut hosts: Vec<serde_json::Value> = Vec::new();
        for _ in 0..100 {
            hosts = c.get(format!("{base}/api/v1/hosts")).bearer_auth(VIEWER).send().await.unwrap().json().await.unwrap();
            if hosts[0]["status"] == "offline" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert_eq!(hosts[0]["status"], "offline");
        assert_eq!(hosts[0]["alerts"][0]["kind"], "offline");
    }

    #[tokio::test]
    async fn revoking_removes_history_too() {
        let base = start().await;
        let c = reqwest::Client::new();
        let agent = enroll(&c, &base, "PC-1").await;
        c.post(format!("{base}/api/v1/metrics")).bearer_auth(&agent.token).json(&sample("PC-1")).send().await.unwrap();
        c.delete(format!("{base}/api/v1/agents/{}", agent.agent_id)).bearer_auth(ADMIN).send().await.unwrap();
        let r = c.get(format!("{base}/api/v1/hosts/{}/history", agent.agent_id)).bearer_auth(VIEWER).send().await.unwrap();
        assert_eq!(r.status(), 404);
    }

    #[tokio::test]
    async fn built_in_agent_path_feeds_the_viewer_without_http_or_tokens() {
        let state = AppState::new(ADMIN, VIEWER, None).unwrap();
        let agent = state.add_agent("LOCAL-PC").unwrap();
        assert!(state.add_agent("").is_err(), "empty hostname must be refused here too");
        state.ingest(&agent.agent_id, sample("LOCAL-PC")).unwrap();
        assert!(state.ingest(&agent.agent_id, sample("")).is_err(), "invalid reports are refused here too");

        let base = start_with(state).await;
        let c = reqwest::Client::new();
        let list: Vec<serde_json::Value> =
            c.get(format!("{base}/api/v1/hosts")).bearer_auth(VIEWER).send().await.unwrap().json().await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["hostname"], "LOCAL-PC");
        // the built-in agent's token still works over HTTP like any other agent
        let r = c.post(format!("{base}/api/v1/metrics")).bearer_auth(&agent.token).json(&sample("LOCAL-PC")).send().await.unwrap();
        assert_eq!(r.status(), 204);
    }

    /// The React build (`web/`, `npm run build`) must produce exactly the files the server serves.
    #[tokio::test]
    async fn built_page_and_server_agree_on_file_names() {
        let base = start().await;
        let html = reqwest::get(format!("{base}/")).await.unwrap().text().await.unwrap();
        assert!(html.contains(r#"id="root""#), "index.html must be the React page");
        assert!(html.contains(r#"src="/app.js""#) && html.contains(r#"href="/app.css""#));
        assert!(!html.contains("<script>"), "no inline scripts: the CSP would block them");
        let js = reqwest::get(format!("{base}/app.js")).await.unwrap().text().await.unwrap();
        assert!(js.len() > 10_000, "app.js looks empty: run `npm run build` in web/");
    }

    #[tokio::test]
    async fn revoked_agent_cannot_come_back_as_a_ghost() {
        let state = AppState::new(ADMIN, VIEWER, None).unwrap();
        let base = start_with(state.clone()).await;
        let c = reqwest::Client::new();
        let agent = state.add_agent("H").unwrap();
        state.ingest(&agent.agent_id, sample("H")).unwrap();
        c.delete(format!("{base}/api/v1/agents/{}", agent.agent_id)).bearer_auth(ADMIN).send().await.unwrap();

        // A report that had already passed authentication when the revoke happened:
        assert_eq!(state.ingest(&agent.agent_id, sample("H")), Err(IngestError::UnknownAgent));
        let list: Vec<serde_json::Value> =
            c.get(format!("{base}/api/v1/hosts")).bearer_auth(VIEWER).send().await.unwrap().json().await.unwrap();
        assert!(list.is_empty(), "no ghost machine may appear");
    }

    #[tokio::test]
    async fn weak_or_identical_keys_are_refused() {
        let ok = "0123456789abcdef"; // exactly MIN_KEY_LEN
        assert!(AppState::new(ok, "fedcba9876543210", None).is_ok());
        for (admin, viewer) in [("1", "fedcba9876543210"), (ok, "short"), ("", ""), ("0123456789abcde", ok)] {
            let e = AppState::new(admin, viewer, None).err().expect("must refuse");
            assert!(e.to_string().contains("at least 16"), "{admin:?}/{viewer:?}: {e}");
        }
        let e = AppState::new(ok, ok, None).err().expect("identical keys must be refused");
        assert!(e.to_string().contains("different"));
    }

    #[tokio::test]
    async fn oversized_text_fields_are_rejected_over_http() {
        let base = start().await;
        let c = reqwest::Client::new();
        let agent = enroll(&c, &base, "PC").await;
        let mut r = sample("PC");
        r.info.os_name = "x".repeat(257);
        let resp = c.post(format!("{base}/api/v1/metrics")).bearer_auth(&agent.token).json(&r).send().await.unwrap();
        assert_eq!(resp.status(), 400);
        let mut r = sample("PC");
        r.info.os_name = "x".repeat(256); // exactly at the limit is fine
        let resp = c.post(format!("{base}/api/v1/metrics")).bearer_auth(&agent.token).json(&r).send().await.unwrap();
        assert_eq!(resp.status(), 204);
    }

    /// A server that knows the caller's address, like the real one.
    async fn start_with_ip(state: AppState) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, router(state).into_make_service_with_connect_info::<SocketAddr>()).await.unwrap()
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn ten_wrong_tokens_block_the_address_even_for_a_correct_one() {
        let base = start_with_ip(AppState::new(ADMIN, VIEWER, None).unwrap()).await;
        let c = reqwest::Client::new();
        let url = format!("{base}/api/v1/hosts");

        for i in 0..10 {
            let r = c.get(&url).bearer_auth(format!("wrong-{i}")).send().await.unwrap();
            assert_eq!(r.status(), 401, "attempt {i}");
        }
        // Now blocked: even the right token gets 429 and a Retry-After header.
        let r = c.get(&url).bearer_auth(VIEWER).send().await.unwrap();
        assert_eq!(r.status(), 429);
        let wait: u64 = r.headers()["retry-after"].to_str().unwrap().parse().unwrap();
        assert!((1..=60).contains(&wait), "retry-after was {wait}");
        // all protected routes are covered, not just this one
        assert_eq!(c.post(format!("{base}/api/v1/metrics")).bearer_auth("x").send().await.unwrap().status(), 429);
        assert_eq!(c.post(format!("{base}/api/v1/register")).bearer_auth(ADMIN).send().await.unwrap().status(), 429);
        // public routes still work
        assert_eq!(reqwest::get(format!("{base}/health")).await.unwrap().status(), 200);
    }

    #[tokio::test]
    async fn correct_tokens_never_count_as_failures() {
        let base = start_with_ip(AppState::new(ADMIN, VIEWER, None).unwrap()).await;
        let c = reqwest::Client::new();
        for _ in 0..50 {
            let r = c.get(format!("{base}/api/v1/hosts")).bearer_auth(VIEWER).send().await.unwrap();
            assert_eq!(r.status(), 200);
        }
    }

    fn temp_dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("rm-srv-{}", random_hex(6)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[tokio::test]
    async fn history_survives_a_restart() {
        let dir = temp_dir();
        let path = dir.join("history.json");

        let first = AppState::new(ADMIN, VIEWER, None).unwrap();
        first.ensure_local_agent("local", "MY-PC");
        first.ingest("local", sample("MY-PC")).unwrap();
        first.save_history(&path).await.unwrap();
        assert!(!dir.join("history.json.tmp").exists(), "no temp file may be left behind");

        // "restart": a new state that knows nothing, loads the file, and the agent reports again
        let second = AppState::new(ADMIN, VIEWER, None).unwrap();
        second.ensure_local_agent("local", "MY-PC");
        assert_eq!(second.load_history(&path).unwrap(), 1);
        second.ingest("local", sample("MY-PC")).unwrap();

        let base = start_with(second).await;
        let c = reqwest::Client::new();
        let h: Vec<serde_json::Value> = c
            .get(format!("{base}/api/v1/hosts/local/history"))
            .bearer_auth(VIEWER)
            .send().await.unwrap().json().await.unwrap();
        // one sample from before the restart + one new one (the first report after a restart is stored at once)
        assert_eq!(h.len(), 2, "{h:?}");
        assert!(h[0]["t"].as_u64().unwrap() <= h[1]["t"].as_u64().unwrap(), "oldest first");
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn saved_history_of_a_silent_machine_is_kept_for_the_next_save() {
        let dir = temp_dir();
        let path = dir.join("history.json");
        let a = AppState::new(ADMIN, VIEWER, None).unwrap();
        a.ensure_local_agent("local", "PC");
        a.ingest("local", sample("PC")).unwrap();
        a.save_history(&path).await.unwrap();

        // the agent has NOT reported yet after this start, and we save again
        let b = AppState::new(ADMIN, VIEWER, None).unwrap();
        b.load_history(&path).unwrap();
        b.save_history(&path).await.unwrap();

        let c = AppState::new(ADMIN, VIEWER, None).unwrap();
        assert_eq!(c.load_history(&path).unwrap(), 1, "history must not be lost just because nobody reported yet");
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn missing_history_is_fine_but_a_damaged_file_is_an_error() {
        let dir = temp_dir();
        let state = AppState::new(ADMIN, VIEWER, None).unwrap();
        assert_eq!(state.load_history(&dir.join("nope.json")).unwrap(), 0);
        std::fs::write(dir.join("bad.json"), "{ not json").unwrap();
        let e = state.load_history(&dir.join("bad.json")).unwrap_err();
        assert!(e.to_string().contains("damaged"), "{e}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn the_local_agent_cannot_be_used_over_http() {
        let state = AppState::new(ADMIN, VIEWER, None).unwrap();
        state.ensure_local_agent("local", "MY-PC");
        let base = start_with(state).await;
        let c = reqwest::Client::new();
        // its secret was thrown away: no token can log in as "local"
        for token in ["local.", "local.0000", &format!("local.{}", "0".repeat(64)), "local"] {
            let r = c.post(format!("{base}/api/v1/metrics")).bearer_auth(token).json(&sample("MY-PC")).send().await.unwrap();
            assert_eq!(r.status(), 401, "token {token:?}");
        }
    }

    #[tokio::test]
    async fn active_alerts_lists_what_the_page_would_show() {
        let state = AppState::with_thresholds(ADMIN, VIEWER, None, fast_alerts()).unwrap();
        state.ensure_local_agent("local", "MY-PC");
        assert!(state.active_alerts().is_empty());
        state.ingest("local", sample("MY-PC")).unwrap(); // 12.5% CPU, limit is 10%
        let alerts = state.active_alerts();
        assert_eq!(alerts.len(), 1);
        assert_eq!((alerts[0].agent_id.as_str(), alerts[0].hostname.as_str()), ("local", "MY-PC"));
        assert_eq!(alerts[0].alert.kind, crate::alerts::AlertKind::Cpu);
    }
}

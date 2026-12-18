//! Extra pages for PERSONAL mode only (`--local`): they show names of programs and files on this PC,
//! so they answer 404 everywhere else (multi-machine mode) and always need the viewer token.

use axum::{Json, Router, extract::State, http::StatusCode, routing::{get, post}};
use serde::{Deserialize, Serialize};

use crate::{
    closer::{self, CloseError, Outcome},
    diskscan::{Root, StartError, Status},
    server::AppState,
    startup::{self, StartupEntry, StartupList, SwitchError},
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/local/info", get(info))
        .route("/api/v1/local/startup", get(startup_list))
        .route("/api/v1/local/startup/toggle", post(startup_toggle))
        .route("/api/v1/local/disk", get(disk_status))
        .route("/api/v1/local/disk/scan", post(disk_scan))
        .route("/api/v1/local/process/close", post(process_close))
        .route("/api/v1/local/workspace", get(workspace_status))
        .route("/api/v1/local/workspace/restore", get(restore_status).post(restore_start))
        .route("/api/v1/local/finder", get(finder_status))
        .route("/api/v1/local/finder/scan", post(finder_scan))
        .route("/api/v1/local/finder/delete", post(finder_delete))
        .route("/api/v1/local/clean", get(clean_status))
        .route("/api/v1/local/clean/scan", post(clean_scan))
        .route("/api/v1/local/clean/delete", post(clean_delete))
        .route("/api/v1/local/update", get(update_info))
        .route("/api/v1/local/update/open", post(update_open))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CloseRequest {
    name: String,
    /// false (default) = ask politely; true = end the program.
    #[serde(default)]
    force: bool,
}

#[derive(Serialize)]
struct Info {
    /// Does this PC have a startup list (Windows only)?
    startup: bool,
    /// The disk helper works on every system.
    disk: bool,
    /// The clean-up helper works on every system.
    clean: bool,
    /// The finder (big dev folders, Docker size) works on every system.
    finder: bool,
    /// Workspace memory is on (it can be switched off in settings.json).
    workspace: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScanRequest {
    root: Root,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Toggle {
    id: String,
    enabled: bool,
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

type ApiError = (StatusCode, Json<ErrorBody>);

fn error(status: StatusCode, message: impl Into<String>) -> ApiError {
    (status, Json(ErrorBody { error: message.into() }))
}

/// 404 unless personal mode is on.
fn require_local(state: &AppState) -> Result<(), ApiError> {
    if state.local_tools_enabled() { Ok(()) } else { Err(error(StatusCode::NOT_FOUND, "not available")) }
}

async fn info(State(state): State<AppState>) -> Result<Json<Info>, ApiError> {
    require_local(&state)?;
    Ok(Json(Info { startup: cfg!(windows), disk: true, clean: true, finder: true, workspace: state.workspace_dir().is_some() }))
}

async fn startup_list(State(state): State<AppState>) -> Result<Json<StartupList>, ApiError> {
    require_local(&state)?;
    // Reading the registry is quick, but it is blocking work: keep it off the async workers.
    let list = tokio::task::spawn_blocking(startup::list)
        .await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "could not read the startup list"))?;
    Ok(Json(list))
}

async fn startup_toggle(
    State(state): State<AppState>,
    Json(request): Json<Toggle>,
) -> Result<Json<StartupEntry>, ApiError> {
    require_local(&state)?;
    if !cfg!(windows) {
        return Err(error(StatusCode::NOT_FOUND, "not available"));
    }
    let result = tokio::task::spawn_blocking(move || startup::set_enabled(&request.id, request.enabled))
        .await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "could not change the entry"))?;
    match result {
        Ok(entry) => Ok(Json(entry)),
        Err(SwitchError::Unknown) => Err(error(StatusCode::NOT_FOUND, "no such startup entry")),
        Err(SwitchError::NotAllowed(why)) => Err(error(StatusCode::FORBIDDEN, why)),
        Err(SwitchError::Failed(why)) => Err(error(StatusCode::INTERNAL_SERVER_ERROR, why)),
    }
}

async fn disk_status(State(state): State<AppState>) -> Result<Json<Status>, ApiError> {
    require_local(&state)?;
    Ok(Json(state.scanner().status()))
}

/// Starts a scan and returns at once (202): the scan runs in the background, the page asks for progress.
async fn disk_scan(
    State(state): State<AppState>,
    Json(request): Json<ScanRequest>,
) -> Result<(StatusCode, Json<Status>), ApiError> {
    require_local(&state)?;
    match state.scanner().start(request.root) {
        Ok(()) => Ok((StatusCode::ACCEPTED, Json(state.scanner().status()))),
        Err(StartError::AlreadyRunning) => Err(error(StatusCode::CONFLICT, "a scan is already running")),
        Err(StartError::NoSuchFolder) => Err(error(StatusCode::INTERNAL_SERVER_ERROR, "cannot find that folder")),
    }
}

/// Closes the programs with this name (your own only; see `closer`). One press = one call.
async fn process_close(
    State(state): State<AppState>,
    Json(request): Json<CloseRequest>,
) -> Result<Json<Outcome>, ApiError> {
    require_local(&state)?;
    let result = tokio::task::spawn_blocking(move || closer::close(&request.name, request.force))
        .await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "could not close the program"))?;
    match result {
        Ok(outcome) => Ok(Json(outcome)),
        Err(CloseError::BadName) => Err(error(StatusCode::BAD_REQUEST, "that is not a program name")),
        Err(CloseError::NotRunning) => Err(error(StatusCode::NOT_FOUND, "that program is not running any more")),
        Err(CloseError::Unavailable) => Err(error(StatusCode::INTERNAL_SERVER_ERROR, "could not read the list of programs")),
        Err(CloseError::Protected(why)) => Err(error(StatusCode::FORBIDDEN, format!("Not closed: {why}."))),
    }
}

/// Is a newer version out? (Asks GitHub at most every 6 hours; answers quietly when it cannot.)
async fn update_info(State(state): State<AppState>) -> Result<Json<crate::update::Info>, ApiError> {
    require_local(&state)?;
    Ok(Json(state.updater().check().await))
}

/// Opens the release page of the newer version in the browser. No address comes from the page.
async fn update_open(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    require_local(&state)?;
    match state.updater().page_to_open() {
        Some(url) => {
            crate::local::open_url(&url);
            Ok(StatusCode::NO_CONTENT)
        }
        None => Err(error(StatusCode::NOT_FOUND, "there is no newer version")),
    }
}

/// What the clean-up scan found so far (nothing is deleted by this call or by the scan).
async fn clean_status(State(state): State<AppState>) -> Result<Json<crate::cleanup::Status>, ApiError> {
    require_local(&state)?;
    Ok(Json(state.cleaner().status()))
}

/// Starts the read-only size scan in the background and returns at once (202).
async fn clean_scan(State(state): State<AppState>) -> Result<(StatusCode, Json<crate::cleanup::Status>), ApiError> {
    require_local(&state)?;
    match state.cleaner().start() {
        Ok(()) => Ok((StatusCode::ACCEPTED, Json(state.cleaner().status()))),
        Err(crate::cleanup::StartError::AlreadyRunning) => Err(error(StatusCode::CONFLICT, "a scan is already running")),
        Err(crate::cleanup::StartError::NoThread) => Err(error(StatusCode::INTERNAL_SERVER_ERROR, "cannot start the scan")),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteRequest {
    /// The ids of the categories you ticked. Never a path.
    ids: Vec<String>,
    /// Must be true: the page sets it only after you confirmed.
    confirm: bool,
}

/// Deletes the chosen categories (fixed places only) in the background and returns at once (202).
async fn clean_delete(
    State(state): State<AppState>,
    Json(request): Json<DeleteRequest>,
) -> Result<(StatusCode, Json<crate::cleanup::Status>), ApiError> {
    require_local(&state)?;
    if !request.confirm {
        return Err(error(StatusCode::BAD_REQUEST, "deleting needs your confirmation"));
    }
    let ids = crate::cleanup::parse_ids(&request.ids).map_err(|why| error(StatusCode::BAD_REQUEST, why))?;
    match state.cleaner().start_delete(ids) {
        Ok(()) => Ok((StatusCode::ACCEPTED, Json(state.cleaner().status()))),
        Err(crate::cleanup::StartError::AlreadyRunning) => Err(error(StatusCode::CONFLICT, "a scan or delete is already running")),
        Err(crate::cleanup::StartError::NoThread) => Err(error(StatusCode::INTERNAL_SERVER_ERROR, "cannot start")),
    }
}

/// What the finder found (it only looks; nothing is deleted by this call or by the scan).
async fn finder_status(State(state): State<AppState>) -> Result<Json<crate::finder::Status>, ApiError> {
    require_local(&state)?;
    Ok(Json(state.finder().status()))
}

/// Starts the read-only search in the background and returns at once (202).
async fn finder_scan(
    State(state): State<AppState>,
    body: Option<Json<FinderScan>>,
) -> Result<(StatusCode, Json<crate::finder::Status>), ApiError> {
    require_local(&state)?;
    let duplicates = body.is_some_and(|b| b.0.duplicates);
    match state.finder().start(duplicates) {
        Ok(()) => Ok((StatusCode::ACCEPTED, Json(state.finder().status()))),
        Err(crate::finder::StartError::AlreadyRunning) => Err(error(StatusCode::CONFLICT, "a search or delete is already running")),
        Err(crate::finder::StartError::NoThread) => Err(error(StatusCode::INTERNAL_SERVER_ERROR, "cannot start")),
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct FinderScan {
    /// Also compare your files to find copies (slower).
    #[serde(default)]
    duplicates: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FinderDelete {
    /// The scan the ids come from (an old list must not delete things that moved).
    scan_id: String,
    ids: Vec<u32>,
    /// Must be true: the page sets it only after you confirmed.
    confirm: bool,
}

/// Deletes the chosen folders of the LAST scan. Ids, never paths.
async fn finder_delete(
    State(state): State<AppState>,
    Json(request): Json<FinderDelete>,
) -> Result<(StatusCode, Json<crate::finder::Status>), ApiError> {
    use crate::finder::{DeleteError, StartError, check_ids};
    require_local(&state)?;
    if !request.confirm {
        return Err(error(StatusCode::BAD_REQUEST, "deleting needs your confirmation"));
    }
    let last = state.finder().last_result();
    match check_ids(last.as_ref(), &request.scan_id, &request.ids) {
        Ok(()) => {}
        Err(DeleteError::StaleScan) => return Err(error(StatusCode::CONFLICT, "the list is out of date: search again")),
        Err(DeleteError::UnknownId) => return Err(error(StatusCode::BAD_REQUEST, "unknown item")),
        Err(DeleteError::Nothing) => return Err(error(StatusCode::BAD_REQUEST, "nothing was chosen")),
    }
    match state.finder().start_delete(request.ids) {
        Ok(()) => Ok((StatusCode::ACCEPTED, Json(state.finder().status()))),
        Err(StartError::AlreadyRunning) => Err(error(StatusCode::CONFLICT, "a search or delete is already running")),
        Err(StartError::NoThread) => Err(error(StatusCode::INTERNAL_SERVER_ERROR, "cannot start")),
    }
}

/// The saved sessions (what was open, where). Reads only; nothing is started.
async fn workspace_status(State(state): State<AppState>) -> Result<Json<crate::workspace::WorkspaceView>, ApiError> {
    require_local(&state)?;
    let Some(dir) = state.workspace_dir() else { return Err(error(StatusCode::NOT_FOUND, "workspace memory is off")) };
    let view = tokio::task::spawn_blocking(move || {
        crate::workspace::view(&crate::workspace::Store::new(&dir, crate::workspace::KEEP_SESSIONS), &crate::workspace::running_exes())
    })
    .await
    .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "could not read the saved sessions"))?;
    Ok(Json(view))
}

/// What the last restore did (or that one is running).
async fn restore_status(State(state): State<AppState>) -> Result<Json<crate::restore::Status>, ApiError> {
    require_local(&state)?;
    Ok(Json(state.restorer().status()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestoreRequest {
    /// A saved session (its id from the list).
    session_id: String,
    /// The numbers of the ticked programs in that session. Never paths.
    apps: Vec<u32>,
    /// Must be true: the page sets it only after you confirmed.
    confirm: bool,
}

/// Starts the ticked programs of a saved session and puts their windows back. Returns at once (202).
async fn restore_start(
    State(state): State<AppState>,
    Json(request): Json<RestoreRequest>,
) -> Result<(StatusCode, Json<crate::restore::Status>), ApiError> {
    use crate::workspace::{KEEP_SESSIONS, Store};
    require_local(&state)?;
    if !request.confirm {
        return Err(error(StatusCode::BAD_REQUEST, "restoring needs your confirmation"));
    }
    let Some(dir) = state.workspace_dir() else { return Err(error(StatusCode::NOT_FOUND, "workspace memory is off")) };
    let session_id = request.session_id.clone();
    let session = tokio::task::spawn_blocking(move || {
        Store::new(&dir, KEEP_SESSIONS).sessions_with_ids().into_iter().find(|(id, _)| *id == session_id).map(|(_, s)| s)
    })
    .await
    .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "could not read the saved sessions"))?;
    let Some(session) = session else { return Err(error(StatusCode::NOT_FOUND, "unknown session")) };

    let mut numbers = request.apps;
    numbers.sort_unstable();
    numbers.dedup();
    if numbers.is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "nothing was chosen"));
    }
    if numbers.iter().any(|n| *n as usize >= session.apps.len()) {
        return Err(error(StatusCode::BAD_REQUEST, "unknown program"));
    }
    let chosen: Vec<_> = numbers.iter().map(|n| session.apps[*n as usize].clone()).collect();
    let (env, guard) = state.restore_env();
    match state.restorer().start(chosen, session.monitors, env, guard) {
        Ok(()) => Ok((StatusCode::ACCEPTED, Json(state.restorer().status()))),
        Err(crate::restore::StartError::AlreadyRunning) => Err(error(StatusCode::CONFLICT, "a restore is already running")),
        Err(crate::restore::StartError::NoThread) => Err(error(StatusCode::INTERNAL_SERVER_ERROR, "cannot start")),
    }
}

use std::{error::Error, net::SocketAddr, time::Duration};

use axum_server::{Handle, tls_rustls::RustlsConfig};
use rust_monitor::{
    alerts::Watcher,
    auth::random_hex,
    config::{data_dir, env_nonempty},
    local, monitor, notify, workspace,
    logger::Logger,
    report::Report,
    server::{AppState, router},
    server_cli::{ServerCommand, USAGE, parse},
    settings::Settings,
    system_info::SystemInfo,
    tls::ensure_self_signed,
};

/// How often the history is written to disk.
const HISTORY_SAVE_EVERY: Duration = Duration::from_secs(60);
/// The id of the built-in agent of personal mode (fixed, so its saved history finds it again).
const LOCAL_AGENT_ID: &str = "local";

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let command = parse(std::env::args().skip(1)).map_err(|e| format!("{e}\n\n{USAGE}"))?;
    let dir = local::dir();
    match command {
        ServerCommand::Normal => {}
        ServerCommand::Help => {
            println!("{USAGE}");
            return Ok(());
        }
        ServerCommand::Version => {
            println!("rust-monitor-server {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        ServerCommand::Local { background: true, .. } => return start_background(&dir),
        ServerCommand::Local { quiet, .. } => return run_local(&dir, quiet).await,
        ServerCommand::Stop => {
            println!("{}", local::stop(&dir)?);
            return Ok(());
        }
        ServerCommand::Restart => {
            println!("{}", local::stop(&dir)?);
            return start_background(&dir);
        }
        ServerCommand::Open => return open_dashboard(&dir),
        ServerCommand::InstallAutostart => {
            println!("{}", local::install_autostart(&dir)?);
            println!("It starts hidden at every login. Open the dashboard with: rust-monitor-server --open");
            return Ok(());
        }
        ServerCommand::RemoveAutostart => {
            println!("{}", local::remove_autostart(&dir)?);
            return Ok(());
        }
        ServerCommand::Settings => return show_settings(&dir),
        ServerCommand::NotifyTest => return notify_test(),
    }
    let data = std::env::var_os("RUST_MONITOR_DATA_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| data_dir("server"));
    let addr: SocketAddr = env_nonempty("RUST_MONITOR_BIND")
        .unwrap_or_else(|| "127.0.0.1:8443".into())
        .parse()?;
    let allow_http = env_nonempty("RUST_MONITOR_ALLOW_HTTP").as_deref() == Some("1");

    // Keys come from the environment, or are made fresh and shown once.
    let mut generated = false;
    let mut key = |name: &str| {
        env_nonempty(name).unwrap_or_else(|| {
            generated = true;
            random_hex(32)
        })
    };
    let admin_key = key("RUST_MONITOR_ADMIN_KEY");
    let viewer_token = key("RUST_MONITOR_VIEWER_TOKEN");

    // `to_string()` so the message prints as plain text instead of a debug dump.
    let settings = Settings::load(&data.join("settings.json"))?;
    let state = AppState::with_thresholds(&admin_key, &viewer_token, Some(data.join("agents.json")), settings.thresholds())
        .map_err(|e| format!("{e} (variables RUST_MONITOR_ADMIN_KEY and RUST_MONITOR_VIEWER_TOKEN)"))?;
    let history_file = data.join("history.json");
    state.load_history(&history_file)?;
    state.spawn_history_saver(history_file.clone(), HISTORY_SAVE_EVERY);
    let app = router(state.clone());

    let handle = Handle::new();
    let shutdown = handle.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        shutdown.graceful_shutdown(Some(std::time::Duration::from_secs(5)));
    });

    if allow_http {
        // Plain HTTP carries tokens in clear text, so only on this computer.
        if !addr.ip().is_loopback() {
            return Err("RUST_MONITOR_ALLOW_HTTP=1 is only allowed with a localhost address".into());
        }
        println!("WARNING: plain HTTP (localhost only). Do not use this in production.");
        print_banner("http", addr, generated, &admin_key, &viewer_token, None);
        axum_server::bind(addr).handle(handle).serve(app.into_make_service_with_connect_info::<SocketAddr>()).await?;
    } else {
        let (cert, key_file) = match (env_nonempty("RUST_MONITOR_TLS_CERT"), env_nonempty("RUST_MONITOR_TLS_KEY")) {
            (Some(c), Some(k)) => (c.into(), k.into()),
            (None, None) => {
                let extra: Vec<String> = env_nonempty("RUST_MONITOR_TLS_NAMES")
                    .map(|v| v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
                    .unwrap_or_default();
                ensure_self_signed(&data, &extra)?
            }
            _ => return Err("set both RUST_MONITOR_TLS_CERT and RUST_MONITOR_TLS_KEY, or neither".into()),
        };
        let config = RustlsConfig::from_pem_file(&cert, &key_file).await?;
        print_banner("https", addr, generated, &admin_key, &viewer_token, Some(&cert));
        axum_server::bind_rustls(addr, config)
            .handle(handle)
            .serve(app.into_make_service_with_connect_info::<SocketAddr>())
            .await?;
    }
    state.save_history(&history_file).await?; // the last minute must not be lost
    println!("stopped");
    Ok(())
}

fn print_banner(
    scheme: &str,
    addr: SocketAddr,
    generated: bool,
    admin: &str,
    viewer: &str,
    cert: Option<&std::path::Path>,
) {
    println!("rust-monitor-server on {scheme}://{addr}  (Ctrl+C to stop)");
    if generated {
        // Shown on this terminal only, and never written to a file.
        println!("\nKeys made for this run (set RUST_MONITOR_ADMIN_KEY / RUST_MONITOR_VIEWER_TOKEN to keep them):");
        println!("  admin key    : {admin}   (registers agents)");
        println!("  viewer token : {viewer}   (reads data)");
    } else {
        println!("Keys read from the environment.");
    }
    if let Some(cert) = cert {
        println!("\nCertificate for agents (RUST_MONITOR_CA_CERT): {}", cert.display());
        if let Some(warning) = rust_monitor::tls::expiry_warning(cert) {
            println!("WARNING: {warning}");
        }
    }
    println!("Web page: {scheme}://{addr}/\n");
}

/// Starts a hidden copy of this program and returns at once.
fn start_background(dir: &std::path::Path) -> Result<(), Box<dyn Error>> {
    if local::running_pid(dir).is_some() {
        println!("it is already running. Open it with: rust-monitor-server --open");
        return Ok(());
    }
    let addr = local::address()?;
    local::spawn_background(&std::env::current_exe()?, dir)?;
    if !local::wait_until_up(addr, Duration::from_secs(15)) {
        return Err(format!("it did not start. Look at {}", local::log_path(dir).display()).into());
    }
    println!("running in the background. Open it with: rust-monitor-server --open");
    Ok(())
}

fn open_dashboard(dir: &std::path::Path) -> Result<(), Box<dyn Error>> {
    if local::running_pid(dir).is_none() {
        return Err("it is not running. Start it with: rust-monitor-server --local --background".into());
    }
    let url = local::dashboard_url(local::address()?, &local::load_or_create_token(dir)?);
    println!("opening {url}");
    local::open_url(&url);
    Ok(())
}

fn show_settings(dir: &std::path::Path) -> Result<(), Box<dyn Error>> {
    let path = local::settings_path(dir);
    if Settings::write_default_if_missing(&path)? {
        println!("created {} with the default values", path.display());
    }
    let settings = Settings::load(&path)?; // also checks that the file is valid
    println!("settings file: {}\n{}", path.display(), serde_json::to_string_pretty(&settings)?);
    println!("\nEdit the file, then apply it with: rust-monitor-server --restart");
    Ok(())
}

fn notify_test() -> Result<(), Box<dyn Error>> {
    let mut child = notify::show("Rust Monitor", "Test: this is how an alert will look (Disk at 91%).")
        .map_err(|e| format!("cannot show a pop-up: {e}"))?;
    let status = child.wait()?;
    if !status.success() {
        return Err(format!("the pop-up helper failed ({status}). Is a notification service available?").into());
    }
    println!("a test pop-up was sent. If you saw nothing, check that Windows notifications / Focus assist allow it.");
    Ok(())
}

/// Personal mode: the server and an agent for THIS PC, plain HTTP on localhost.
/// Plain HTTP is acceptable ONLY because it never leaves this PC (loopback address).
async fn run_local(dir: &std::path::Path, quiet: bool) -> Result<(), Box<dyn Error>> {
    let addr = local::address()?;
    let settings = Settings::load(&local::settings_path(dir))?;
    let viewer_token = local::load_or_create_token(dir)?;
    let mut log = Logger::console();

    let state = AppState::with_thresholds(&random_hex(32), &viewer_token, None, settings.thresholds())?;

    // The built-in agent feeds the server's memory directly: no HTTP, no token to carry around.
    let info = SystemInfo::collect();
    state.ensure_local_agent(LOCAL_AGENT_ID, &info.hostname);
    state.updater().configure(settings.check_updates);
    state.enable_local_tools(); // personal mode: the startup list (and later the disk helper) are allowed
    let history_file = local::history_path(dir);
    match state.load_history(&history_file) {
        Ok(n) if n > 0 => log.log("history restored from disk"),
        Ok(_) => {}
        // A damaged history file must not stop the monitor: say so and start fresh.
        Err(e) => log.log(&format!("could not restore history ({e}); starting with an empty one")),
    }
    let mut samples = monitor::spawn(Duration::from_secs(2))?;
    let feeder = state.clone();
    tokio::spawn(async move {
        while let Some(m) = samples.recv().await {
            let _ = feeder.ingest(LOCAL_AGENT_ID, Report::new(&info, &m));
        }
    });
    state.spawn_history_saver(history_file.clone(), HISTORY_SAVE_EVERY);

    if settings.notifications && env_nonempty("RUST_MONITOR_NO_NOTIFY").is_none() {
        spawn_notifier(state.clone());
    }
    // Remembers which programs are open and where their windows are (this PC only; switch off in settings.json).
    let recorder = if settings.workspace_snapshots && env_nonempty("RUST_MONITOR_NO_WORKSPACE").is_none() {
        match workspace::Recorder::start(&local::workspace_dir(dir), workspace::real_source(), workspace::Config::default()) {
            Ok(r) => {
                state.set_workspace_dir(local::workspace_dir(dir));
                Some(r)
            }
            Err(e) => {
                log.log(&format!("workspace snapshots are off: {e}"));
                None
            }
        }
    } else {
        None
    };

    let listener = tokio::net::TcpListener::bind(addr).await.map_err(|e| {
        format!("cannot listen on {addr}: {e}\nIs another copy running? Stop it with: rust-monitor-server --stop")
    })?;
    local::write_pid(dir)?;

    let link = local::dashboard_url(addr, &viewer_token);
    // "Quit" in the tray menu (or `--stop`) ends the server the same safe way as Ctrl+C.
    let quit = std::sync::Arc::new(tokio::sync::Notify::new());
    #[cfg(windows)]
    let tray = start_tray(dir, link.clone(), state.clone(), quit.clone(), &mut log);
    log.log(&format!("personal mode on http://{addr} (this PC only); settings: {}", local::settings_path(dir).display()));
    if !quiet {
        let open_it = env_nonempty("RUST_MONITOR_NO_BROWSER").is_none();
        println!(
            "\nOpen this link (it logs you in{}):\n  {link}\n\nTip: run it hidden at every login with: rust-monitor-server --install-autostart\nPress Ctrl+C to stop.",
            if open_it { "; it opens by itself now" } else { "" }
        );
        if open_it {
            local::open_url(&link);
        }
    }

    axum::serve(listener, router(state.clone()).into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = quit.notified() => {}
            }
        })
        .await?;
    state.save_history(&history_file).await?;
    if let Some(recorder) = recorder {
        recorder.stop(); // one last picture
    }
    #[cfg(windows)]
    if let Some(tray) = tray {
        tray.close(); // takes the icon out of the tray
    }
    local::remove_pid(dir);
    log.log("stopped");
    Ok(())
}

/// The tray icon (Windows): tooltip with the numbers, left click / "Open", "Quit". None if it cannot be created.
#[cfg(windows)]
fn start_tray(
    dir: &std::path::Path,
    link: String,
    state: AppState,
    quit: std::sync::Arc<tokio::sync::Notify>,
    log: &mut Logger,
) -> Option<rust_monitor::tray::Tray> {
    use rust_monitor::tray;
    if env_nonempty("RUST_MONITOR_NO_TRAY").is_some() {
        return None; // for tests and scripts
    }
    let dir = dir.to_path_buf();
    let config = tray::Config {
        status: Box::new(move || tray::tooltip(state.latest_numbers(LOCAL_AGENT_ID), state.active_alerts().len())),
        open: Box::new(move || match tray::read_app_path(&dir) {
            // The app window if we know where the app is, otherwise the browser.
            Some(app) => {
                let _ = std::process::Command::new(app).spawn();
            }
            None => local::open_url(&link),
        }),
        quit: Box::new(move || quit.notify_one()),
    };
    match tray::Tray::start(config) {
        Ok(tray) => Some(tray),
        Err(e) => {
            log.log(&format!("no tray icon: {e}"));
            None
        }
    }
}

/// Shows one pop-up when an alert STARTS (see `Watcher`), checked every 5 seconds.
fn spawn_notifier(state: AppState) {
    tokio::spawn(async move {
        let mut watcher = Watcher::default();
        let mut ticker = tokio::time::interval(Duration::from_secs(5));
        loop {
            ticker.tick().await;
            for fresh in watcher.update(&state.active_alerts()) {
                notify::show_detached(&format!("Rust Monitor: {}", fresh.hostname), &fresh.alert.message);
            }
        }
    });
}

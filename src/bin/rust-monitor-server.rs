use std::{error::Error, net::SocketAddr, process::Command, time::Duration};

use axum_server::{Handle, tls_rustls::RustlsConfig};
use rust_monitor::{
    auth::random_hex,
    config::{data_dir, env_nonempty},
    monitor,
    report::Report,
    server::{AppState, router},
    system_info::SystemInfo,
    tls::ensure_self_signed,
};

const USAGE: &str = "\
rust-monitor-server

USAGE:
    rust-monitor-server            secure server (HTTPS) for many agents
    rust-monitor-server --local    easy mode: server + an agent for THIS PC, plain HTTP,
                                   opens your browser already logged in

Settings (environment variables) are described in deploy/README.md.";

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("--local") => return run_local().await,
        Some("-h" | "--help") => {
            println!("{USAGE}");
            return Ok(());
        }
        Some(other) => return Err(format!("unknown option '{other}'\n\n{USAGE}").into()),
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
    let state = AppState::new(&admin_key, &viewer_token, Some(data.join("agents.json")))
        .map_err(|e| format!("{e} (variables RUST_MONITOR_ADMIN_KEY and RUST_MONITOR_VIEWER_TOKEN)"))?;
    let app = router(state);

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

/// Easy mode for one computer: no certificate, no keys to copy.
/// Plain HTTP is acceptable ONLY because it never leaves this PC (loopback address).
async fn run_local() -> Result<(), Box<dyn Error>> {
    let addr: SocketAddr = env_nonempty("RUST_MONITOR_BIND").unwrap_or_else(|| "127.0.0.1:8080".into()).parse()?;
    if !addr.ip().is_loopback() {
        return Err("--local only works with a localhost address (127.0.0.1). Use the normal mode for a network.".into());
    }

    let viewer_token = random_hex(32);
    let state = AppState::new(&random_hex(32), &viewer_token, None)?;

    // The built-in agent talks to the server's memory directly: no HTTP, no token to carry around.
    let info = SystemInfo::collect();
    let agent = state.add_agent(&info.hostname).map_err(|c| format!("cannot register the local agent: {c}"))?;
    let mut samples = monitor::spawn(Duration::from_secs(2))?;
    let feeder = state.clone();
    tokio::spawn(async move {
        while let Some(m) = samples.recv().await {
            let _ = feeder.ingest(&agent.agent_id, Report::new(&info, &m));
        }
    });

    let listener = tokio::net::TcpListener::bind(addr).await.map_err(|e| {
        format!("cannot listen on {addr}: {e}\nIs another copy running? Stop it, or set RUST_MONITOR_BIND=127.0.0.1:8081")
    })?;
    let link = format!("http://{addr}/#token={viewer_token}");
    println!("rust-monitor LOCAL mode: server and agent for this PC, plain HTTP, this PC only.");
    let open_it = env_nonempty("RUST_MONITOR_NO_BROWSER").is_none();
    println!(
        "\nOpen this link (it logs you in{}):\n  {link}",
        if open_it { "; it opens by itself now" } else { "" }
    );
    println!("\nPress Ctrl+C to stop.");
    if open_it {
        open_browser(&link);
    }

    axum::serve(listener, router(state).into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    println!("stopped");
    Ok(())
}

/// Best effort: if it fails, the link is already printed above.
fn open_browser(url: &str) {
    #[cfg(windows)]
    let result = Command::new("cmd").args(["/C", "start", "", url]).spawn();
    #[cfg(target_os = "macos")]
    let result = Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let result = Command::new("xdg-open").arg(url).spawn();
    let _ = result;
}

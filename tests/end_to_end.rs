//! Real server, real TLS, real agent code path. Nothing is mocked.

use std::{net::SocketAddr, path::PathBuf};

use axum_server::{Handle, tls_rustls::RustlsConfig};
use rust_monitor::{
    auth::random_hex,
    metrics::Metrics,
    report::Report,
    reporter::{self, Options},
    server::{AppState, router},
    system_info::SystemInfo,
    tls::ensure_self_signed,
};

const ADMIN: &str = "admin-e2e-key-0123456789";
const VIEWER: &str = "viewer-e2e-key-0123456789";

fn temp_dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("rm-e2e-{}", random_hex(6)));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Starts an HTTPS server on a free port. Returns (url, certificate path).
async fn start_tls_server(dir: &std::path::Path) -> (String, PathBuf) {
    let (cert, key) = ensure_self_signed(dir, &[]).unwrap();
    let config = RustlsConfig::from_pem_file(&cert, &key).await.unwrap();
    let state = AppState::new(ADMIN, VIEWER, Some(dir.join("agents.json"))).unwrap();

    let handle = Handle::new();
    let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let server = axum_server::bind_rustls(addr, config)
        .handle(handle.clone())
        .serve(router(state).into_make_service());
    tokio::spawn(server);

    let bound = handle.listening().await.expect("server did not start");
    (format!("https://localhost:{}", bound.port()), cert)
}

fn sample_report() -> Report {
    let info = SystemInfo {
        hostname: "E2E-PC".into(),
        os_name: "TestOS".into(),
        os_version: "1".into(),
        kernel_version: "2".into(),
        cpu_arch: "x86_64".into(),
        uptime_secs: 1,
    };
    let metrics = Metrics {
        cpu_percent: 33.0,
        logical_cores: 2,
        mem_used: 1,
        mem_total: 2,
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

fn options(url: &str, cert: Option<PathBuf>, key: Option<&str>, creds: PathBuf) -> Options {
    Options {
        server_url: url.into(),
        ca_cert: cert,
        enroll_key: key.map(Into::into),
        credentials_path: creds,
        hostname: "E2E-PC".into(),
    }
}

#[tokio::test]
async fn agent_registers_over_tls_and_data_reaches_the_viewer() {
    let dir = temp_dir();
    let (url, cert) = start_tls_server(&dir).await;
    let creds = dir.join("credentials.json");

    // First start: registers with the admin key and saves credentials.
    let reporter = reporter::connect(options(&url, Some(cert.clone()), Some(ADMIN), creds.clone()))
        .await
        .expect("first connect");
    let saved = std::fs::read_to_string(&creds).expect("credentials saved");
    assert!(saved.contains(&url), "credentials must be tied to this server");

    reporter.tx.send(sample_report()).await.unwrap();

    // Viewer reads it back over TLS (trusting only our certificate).
    let viewer = reqwest::Client::builder()
        .tls_certs_only([reqwest::Certificate::from_pem(&std::fs::read(&cert).unwrap()).unwrap()])
        .build()
        .unwrap();
    let mut seen = serde_json::Value::Null;
    for _ in 0..50 {
        let r = viewer.get(format!("{url}/api/v1/hosts")).bearer_auth(VIEWER).send().await.unwrap();
        let list: serde_json::Value = r.json().await.unwrap();
        if list.as_array().is_some_and(|a| !a.is_empty()) {
            seen = list;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(seen[0]["hostname"], "E2E-PC");
    assert_eq!(seen[0]["cpu_percent"], 33.0);

    // Second start: no admin key needed any more, saved credentials are used.
    reporter::connect(options(&url, Some(cert), None, creds)).await.expect("second connect without key");

    std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn agent_will_not_talk_to_a_server_it_does_not_trust() {
    let dir = temp_dir();
    let (url, _real_cert) = start_tls_server(&dir).await;

    // 1. No certificate given: the self-signed certificate is not trusted.
    let r = reporter::connect(options(&url, None, Some(ADMIN), dir.join("a.json"))).await;
    assert!(r.is_err(), "must fail without the server certificate");
    assert!(!dir.join("a.json").exists(), "no credentials may be saved after a failure");

    // 2. A different (attacker) certificate: also rejected.
    let other = temp_dir();
    let (_c, _k) = ensure_self_signed(&other, &[]).unwrap();
    let r = reporter::connect(options(&url, Some(other.join("cert.pem")), Some(ADMIN), dir.join("b.json"))).await;
    assert!(r.is_err(), "must fail with someone else's certificate");

    std::fs::remove_dir_all(dir).ok();
    std::fs::remove_dir_all(other).ok();
}

#[tokio::test]
async fn saved_token_is_not_reused_for_a_different_server() {
    let dir = temp_dir();
    let (url, cert) = start_tls_server(&dir).await;
    let creds = dir.join("credentials.json");

    // Credentials that belong to some other server.
    std::fs::write(&creds, r#"{"server":"https://other.example","token":"SECRET"}"#).unwrap();

    // No admin key given and the saved token is for another server => must refuse,
    // and above all must not send "SECRET" to this server.
    let r = reporter::connect(options(&url, Some(cert), None, creds)).await;
    assert!(r.is_err());

    std::fs::remove_dir_all(dir).ok();
}

use std::{error::Error, path::PathBuf, time::Duration};

use reqwest::{Certificate, Client, Url};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};

use crate::config::write_private;
use crate::report::Report;
use crate::server::RegisterResponse;

/// Everything `connect` needs, gathered by `main` from the environment.
pub struct Options {
    pub server_url: String,
    /// PEM file with the server certificate to trust (needed for self-signed servers).
    pub ca_cert: Option<PathBuf>,
    /// Admin key. Only needed the very first time, to register this machine.
    pub enroll_key: Option<String>,
    pub credentials_path: PathBuf,
    pub hostname: String,
}

/// Handle to the background sender task.
pub struct Reporter {
    /// Put reports here. Use `try_send` so a slow server never blocks the UI.
    pub tx: mpsc::Sender<Report>,
    /// Latest human-readable status, for the footer of the dashboard.
    pub status: watch::Receiver<String>,
}

/// What we keep on disk after registering. Contains a secret: treat it like a password.
#[derive(Serialize, Deserialize)]
struct Credentials {
    /// The server this token belongs to. We never send it anywhere else.
    server: String,
    token: String,
}

fn is_loopback(url: &Url) -> bool {
    let Some(host) = url.host_str() else { return false };
    host.eq_ignore_ascii_case("localhost")
        // IPv6 hosts come wrapped in brackets: "[::1]"
        || host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Publishes a status, but only if the text is different from the current one.
/// (`send` would wake every listener on every report: log spam and needless redraws.)
fn set_status(tx: &watch::Sender<String>, text: String) {
    tx.send_if_modified(|current| {
        if *current == text {
            false
        } else {
            *current = text;
            true
        }
    });
}

/// Waits for a new status text. With no reporter it waits forever,
/// so that branch of a `select!` simply never fires.
pub async fn next_status(rx: &mut Option<watch::Receiver<String>>) -> Option<String> {
    match rx {
        Some(r) => {
            r.changed().await.ok()?;
            Some(r.borrow_and_update().clone())
        }
        None => std::future::pending().await,
    }
}

/// Registers if needed, then starts the background sender.
/// Runs *before* the terminal UI starts, so errors print normally.
pub async fn connect(opts: Options) -> Result<Reporter, Box<dyn Error>> {
    let url = Url::parse(&opts.server_url)?;

    // Secure by default: tokens must never cross a network in clear text.
    match url.scheme() {
        "https" => {}
        "http" if is_loopback(&url) => {}
        _ => return Err("server URL must be https:// (plain http is only allowed for localhost)".into()),
    }

    let mut builder = Client::builder().timeout(Duration::from_secs(5));
    if let Some(path) = &opts.ca_cert {
        let pem = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        // `tls_certs_only` = trust ONLY this certificate: a stolen certificate from
        // any other authority will not be accepted for our server.
        builder = builder.tls_certs_only([Certificate::from_pem(&pem)?]);
    }
    let client = builder.build()?;
    let base = opts.server_url.trim_end_matches('/').to_string();

    let token = match load_credentials(&opts, &base) {
        Some(token) => token,
        None => {
            let key = opts
                .enroll_key
                .as_deref()
                .ok_or("this machine is not registered: set RUST_MONITOR_ENROLL_KEY once (the server's admin key)")?;
            let response: RegisterResponse = client
                .post(format!("{base}/api/v1/register"))
                .bearer_auth(key)
                .json(&serde_json::json!({ "hostname": opts.hostname }))
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            let creds = Credentials { server: base.clone(), token: response.token.clone() };
            // Blocking file write, but it happens once at startup.
            write_private(&opts.credentials_path, &serde_json::to_vec_pretty(&creds)?)?;
            response.token
        }
    };

    Ok(spawn_sender(client, base, token, opts.credentials_path))
}

/// Saved token, but only if it belongs to the server we are about to talk to.
fn load_credentials(opts: &Options, base: &str) -> Option<String> {
    let bytes = std::fs::read(&opts.credentials_path).ok()?;
    let creds: Credentials = serde_json::from_slice(&bytes).ok()?;
    (creds.server == base).then_some(creds.token)
}

fn spawn_sender(client: Client, base: String, token: String, creds_path: PathBuf) -> Reporter {
    let endpoint = format!("{base}/api/v1/metrics");
    let (tx, mut rx) = mpsc::channel::<Report>(4);
    let (status_tx, status) = watch::channel(format!("server: connected to {base}"));

    tokio::spawn(async move {
        while let Some(report) = rx.recv().await {
            let result = client
                .post(&endpoint)
                .bearer_auth(&token)
                .json(&report)
                .send()
                .await
                .and_then(|r| r.error_for_status());

            match result {
                Ok(_) => {
                    set_status(&status_tx, "server: ok".to_string());
                }
                Err(e) if e.status() == Some(reqwest::StatusCode::UNAUTHORIZED) => {
                    // Revoked or the server lost its registry. Retrying cannot help.
                    set_status(
                        &status_tx,
                        format!("server: REJECTED (401). Delete {} and re-register", creds_path.display()),
                    );
                    break;
                }
                Err(e) => {
                    set_status(&status_tx, format!("server: ERROR ({e})"));
                }
            }
        }
    });

    Reporter { tx, status }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(url: &str) -> Options {
        Options {
            server_url: url.into(),
            ca_cert: None,
            enroll_key: None,
            credentials_path: std::env::temp_dir().join("rm-never-used.json"),
            hostname: "PC".into(),
        }
    }

    #[tokio::test]
    async fn refuses_plain_http_to_a_remote_server() {
        for url in ["http://example.com", "http://192.168.1.10:8443", "ftp://localhost"] {
            let err = connect(opts(url)).await.err().expect("must refuse").to_string();
            assert!(err.contains("https://"), "{url}: {err}");
        }
    }

    #[tokio::test]
    async fn without_credentials_or_key_it_explains_what_to_do() {
        let err = connect(opts("http://127.0.0.1:1")).await.err().unwrap().to_string();
        assert!(err.contains("RUST_MONITOR_ENROLL_KEY"), "{err}");
    }

    #[test]
    fn same_status_twice_wakes_listeners_once() {
        let (tx, mut rx) = watch::channel("a".to_string());
        set_status(&tx, "server: ok".into());
        assert!(rx.has_changed().unwrap());
        rx.borrow_and_update();
        set_status(&tx, "server: ok".into()); // same text again
        assert!(!rx.has_changed().unwrap(), "an identical status must not count as a change");
        set_status(&tx, "server: ERROR".into());
        assert!(rx.has_changed().unwrap());
    }

    #[test]
    fn loopback_detection() {
        for (u, expected) in [
            ("http://localhost:8080", true),
            ("http://127.0.0.1", true),
            ("http://[::1]:8080", true),
            ("http://example.com", false),
            ("http://10.0.0.5", false),
        ] {
            assert_eq!(is_loopback(&Url::parse(u).unwrap()), expected, "{u}");
        }
    }
}

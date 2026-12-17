use std::path::{Path, PathBuf};

use crate::config::write_private;

/// Returns `(cert.pem, key.pem)` inside `dir`, creating a self-signed pair
/// the first time. Good for development and private networks: give the agent
/// `cert.pem` as its trusted certificate. For production, use real certificate
/// files instead (`RUST_MONITOR_TLS_CERT` / `RUST_MONITOR_TLS_KEY`).
///
/// If you change `extra_names`, delete the two files so they are regenerated.
pub fn ensure_self_signed(dir: &Path, extra_names: &[String]) -> std::io::Result<(PathBuf, PathBuf)> {
    let cert_path = dir.join("cert.pem");
    let key_path = dir.join("key.pem");
    if cert_path.exists() && key_path.exists() {
        return Ok((cert_path, key_path));
    }

    let mut names = vec!["localhost".to_string(), "127.0.0.1".to_string(), "::1".to_string()];
    names.extend(extra_names.iter().cloned());

    // The names go into the certificate. A client only accepts the server if the
    // address it connected to is in this list: that is what stops impersonation.
    let pair = rcgen::generate_simple_self_signed(names).map_err(std::io::Error::other)?;

    write_private(&key_path, pair.signing_key.serialize_pem().as_bytes())?;
    std::fs::write(&cert_path, pair.cert.pem())?; // public part, not secret
    Ok((cert_path, key_path))
}

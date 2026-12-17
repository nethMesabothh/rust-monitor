use std::path::{Path, PathBuf};

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::{config::write_private, logger::civil_date};

/// The self-signed certificate is valid for one year. (The library default is the year 4096:
/// a stolen key would stay trusted for ever.)
const VALID_YEARS: i32 = 1;
/// Warn the operator this many days before it expires.
const WARN_AFTER_DAYS: u64 = 300;

/// Same calendar day, `years` later. 29 February becomes 28 February.
pub fn years_after(unix_secs: u64, years: i32) -> (i32, u8, u8) {
    let (y, m, d) = civil_date(unix_secs);
    (y as i32 + years, m as u8, d.min(28) as u8)
}

/// A warning text if the certificate in `cert_path` is old enough to expire soon.
/// Uses the file's age (we created it when we generated the certificate).
pub fn expiry_warning(cert_path: &Path) -> Option<String> {
    let age = SystemTime::now().duration_since(std::fs::metadata(cert_path).ok()?.modified().ok()?).ok()?;
    let days = age.as_secs() / 86_400;
    let valid_days = VALID_YEARS as u64 * 365;
    (days >= WARN_AFTER_DAYS).then(|| {
        if days >= valid_days {
            format!("the certificate {} has EXPIRED: agents will refuse it. Delete cert.pem and key.pem, restart, and give agents the new certificate.", cert_path.display())
        } else {
            format!("the certificate {} expires in about {} days. To renew: delete cert.pem and key.pem, restart, and give agents the new certificate.", cert_path.display(), valid_days - days)
        }
    })
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO).as_secs()
}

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
    let mut params = rcgen::CertificateParams::new(names).map_err(std::io::Error::other)?;
    let (y, m, d) = years_after(now_secs(), VALID_YEARS);
    params.not_after = rcgen::date_time_ymd(y, m, d);
    let key = rcgen::KeyPair::generate().map_err(std::io::Error::other)?;
    let cert = params.self_signed(&key).map_err(std::io::Error::other)?;

    write_private(&key_path, key.serialize_pem().as_bytes())?;
    std::fs::write(&cert_path, cert.pem())?; // public part, not secret
    Ok((cert_path, key_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_year_later_and_leap_day() {
        assert_eq!(years_after(1_797_498_210, 1), (2027, 12, 17)); // 2026-12-17
        assert_eq!(years_after(1_709_251_199, 1), (2025, 2, 28)); // 2024-02-29 -> a date that exists
    }

    #[test]
    fn fresh_certificate_is_created_and_reused_without_a_warning() {
        let dir = std::env::temp_dir().join(format!("rm-tls-{}", crate::auth::random_hex(6)));
        let (cert, key) = ensure_self_signed(&dir, &["monitor.example.com".into()]).unwrap();
        assert!(std::fs::read_to_string(&cert).unwrap().contains("BEGIN CERTIFICATE"));
        assert!(std::fs::read_to_string(&key).unwrap().contains("PRIVATE KEY"));
        let before = std::fs::read(&cert).unwrap();
        ensure_self_signed(&dir, &[]).unwrap(); // second call must not replace it
        assert_eq!(std::fs::read(&cert).unwrap(), before);
        assert!(expiry_warning(&cert).is_none(), "a new certificate must not warn");
        assert!(expiry_warning(&dir.join("missing.pem")).is_none());
        std::fs::remove_dir_all(dir).ok();
    }
}

//! Where the agent gets its settings: environment variables (interactive use)
//! or a config file (the Windows service, which has no shell environment).

use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::{
    cli::parse_interval,
    config::{data_dir, env_nonempty},
    reporter,
};

pub const DEFAULT_INTERVAL_SECS: u64 = 2;

#[derive(Debug, Clone)]
pub struct AgentSettings {
    pub server_url: Option<String>,
    pub ca_cert: Option<PathBuf>,
    pub enroll_key: Option<String>,
    pub credentials_path: PathBuf,
    pub interval: Duration,
}

impl AgentSettings {
    /// `cli_interval` (from `--interval`) wins over `RUST_MONITOR_INTERVAL`.
    pub fn from_env(cli_interval: Option<u64>) -> Result<Self, String> {
        let secs = match (cli_interval, env_nonempty("RUST_MONITOR_INTERVAL")) {
            (Some(n), _) => n,
            (None, Some(v)) => parse_interval(&v).map_err(|e| format!("RUST_MONITOR_INTERVAL: {e}"))?,
            (None, None) => DEFAULT_INTERVAL_SECS,
        };
        Ok(AgentSettings {
            server_url: env_nonempty("RUST_MONITOR_SERVER"),
            ca_cert: env_nonempty("RUST_MONITOR_CA_CERT").map(PathBuf::from),
            enroll_key: env_nonempty("RUST_MONITOR_ENROLL_KEY"),
            credentials_path: std::env::var_os("RUST_MONITOR_CREDENTIALS")
                .map(PathBuf::from)
                .unwrap_or_else(|| data_dir("agent").join("credentials.json")),
            interval: Duration::from_secs(secs),
        })
    }

    /// `None` = local only (no server configured).
    pub fn reporter_options(&self, hostname: &str) -> Option<reporter::Options> {
        Some(reporter::Options {
            server_url: self.server_url.clone()?,
            ca_cert: self.ca_cert.clone(),
            enroll_key: self.enroll_key.clone(),
            credentials_path: self.credentials_path.clone(),
            hostname: hostname.to_string(),
        })
    }
}

/// Machine-wide folder used by the service: `C:\ProgramData\rust-monitor\agent`.
/// (The per-user `%APPDATA%` folder is not the same for the SYSTEM account.)
pub fn machine_dir() -> PathBuf {
    std::env::var_os("PROGRAMDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/lib"))
        .join("rust-monitor")
        .join("agent")
}

/// The file the service reads. It holds no secrets: the token is in `credentials.json`.
#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct FileConfig {
    pub server_url: String,
    pub ca_cert: Option<PathBuf>,
    pub interval_secs: Option<u64>,
}

impl FileConfig {
    const NAME: &'static str = "config.json";

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join(Self::NAME), serde_json::to_vec_pretty(self).map_err(io::Error::other)?)
    }

    pub fn load(dir: &Path) -> Result<Self, String> {
        let path = dir.join(Self::NAME);
        let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        serde_json::from_slice(&bytes).map_err(|e| format!("{} is damaged: {e}", path.display()))
    }

    /// Credentials always live next to the config file. No enroll key here:
    /// the service never registers, it only uses the saved token.
    pub fn into_settings(self, dir: &Path) -> Result<AgentSettings, String> {
        let secs = match self.interval_secs {
            Some(n) => parse_interval(&n.to_string())?,
            None => DEFAULT_INTERVAL_SECS,
        };
        Ok(AgentSettings {
            server_url: Some(self.server_url),
            ca_cert: self.ca_cert,
            enroll_key: None,
            credentials_path: dir.join("credentials.json"),
            interval: Duration::from_secs(secs),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_config_round_trip_and_settings() {
        let dir = std::env::temp_dir().join(format!("rm-cfg-{}", crate::auth::random_hex(6)));
        let cfg = FileConfig { server_url: "https://m:8443".into(), ca_cert: Some(dir.join("ca.pem")), interval_secs: Some(5) };
        cfg.save(&dir).unwrap();

        let loaded = FileConfig::load(&dir).unwrap();
        assert_eq!(loaded, cfg);
        let s = loaded.into_settings(&dir).unwrap();
        assert_eq!(s.interval, Duration::from_secs(5));
        assert_eq!(s.credentials_path, dir.join("credentials.json"));
        assert!(s.enroll_key.is_none(), "the service must never hold the admin key");
        assert_eq!(s.reporter_options("PC").unwrap().hostname, "PC");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn bad_files_and_values_are_clear_errors() {
        let dir = std::env::temp_dir().join(format!("rm-cfg-{}", crate::auth::random_hex(6)));
        assert!(FileConfig::load(&dir).unwrap_err().contains("cannot read"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.json"), "{ nope").unwrap();
        assert!(FileConfig::load(&dir).unwrap_err().contains("damaged"));

        let cfg = FileConfig { server_url: "x".into(), ca_cert: None, interval_secs: Some(0) };
        assert!(cfg.into_settings(&dir).is_err(), "interval 0 must be rejected");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn local_only_when_no_server() {
        let s = AgentSettings {
            server_url: None,
            ca_cert: None,
            enroll_key: None,
            credentials_path: "c.json".into(),
            interval: Duration::from_secs(2),
        };
        assert!(s.reporter_options("PC").is_none());
    }
}

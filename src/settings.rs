//! Personal settings file (`settings.json`). Every field is optional: a missing field
//! keeps its default, and a misspelled field name is an ERROR (so a typo cannot silently
//! leave you with the default you thought you had changed).

use std::{io, path::Path, time::Duration};

use serde::{Deserialize, Serialize};

use crate::alerts::Thresholds;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Alert when CPU / memory / disk is at or above this percent ...
    pub alert_cpu: f32,
    pub alert_memory: f32,
    pub alert_disk: f32,
    /// ... for at least this many seconds.
    pub alert_sustain_secs: u64,
    /// A machine silent for this long counts as offline.
    pub offline_after_secs: u64,
    /// Show a desktop pop-up when an alert starts.
    pub notifications: bool,
    /// Look on GitHub once in a while for a newer version (nothing about you is sent).
    pub check_updates: bool,
    /// Remember which of your programs are open and where their windows are (saved on this PC only).
    pub workspace_snapshots: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            alert_cpu: 90.0,
            alert_memory: 90.0,
            alert_disk: 90.0,
            alert_sustain_secs: 60,
            offline_after_secs: 20,
            notifications: true,
            check_updates: true,
            workspace_snapshots: true,
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        for (name, v) in [("alert_cpu", self.alert_cpu), ("alert_memory", self.alert_memory), ("alert_disk", self.alert_disk)] {
            if !(v.is_finite() && (1.0..=100.0).contains(&v)) {
                return Err(format!("{name} must be a percent between 1 and 100 (it is {v})"));
            }
        }
        if self.alert_sustain_secs > 86_400 {
            return Err("alert_sustain_secs must be at most 86400 (one day)".into());
        }
        if !(5..=86_400).contains(&self.offline_after_secs) {
            return Err("offline_after_secs must be between 5 and 86400".into());
        }
        Ok(())
    }

    pub fn thresholds(&self) -> Thresholds {
        Thresholds {
            cpu: self.alert_cpu,
            memory: self.alert_memory,
            disk: self.alert_disk,
            sustain: Duration::from_secs(self.alert_sustain_secs),
            offline_after: Duration::from_secs(self.offline_after_secs),
        }
    }

    /// A missing file means "all defaults". A damaged or invalid file is an error.
    pub fn load(path: &Path) -> Result<Settings, String> {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Settings::default()),
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        let settings: Settings = serde_json::from_slice(&bytes)
            .map_err(|e| format!("{} is not valid: {e}", path.display()))?;
        settings.validate().map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(settings)
    }

    /// Writes the defaults so you can edit them. Never overwrites an existing file.
    /// Returns true if a file was created.
    pub fn write_default_if_missing(path: &Path) -> io::Result<bool> {
        if path.exists() {
            return Ok(false);
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_vec_pretty(&Settings::default()).map_err(io::Error::other)?)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rm-set-{}", crate::auth::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn missing_file_means_defaults() {
        assert_eq!(Settings::load(&temp("settings.json")).unwrap(), Settings::default());
    }

    #[test]
    fn partial_file_keeps_other_defaults() {
        let p = temp("settings.json");
        std::fs::write(&p, r#"{ "alert_disk": 95 }"#).unwrap();
        let s = Settings::load(&p).unwrap();
        assert_eq!(s.alert_disk, 95.0);
        assert_eq!(s.alert_cpu, 90.0);
        assert!(s.notifications);
        assert!(s.check_updates);
        assert_eq!(s.thresholds().disk, 95.0);
    }

    #[test]
    fn a_typo_in_a_name_is_an_error_not_a_silent_default() {
        let p = temp("settings.json");
        std::fs::write(&p, r#"{ "alert_disc": 95 }"#).unwrap();
        let e = Settings::load(&p).unwrap_err();
        assert!(e.contains("alert_disc"), "{e}");
    }

    #[test]
    fn bad_values_and_broken_json_give_clear_errors() {
        let p = temp("settings.json");
        for (json, needle) in [
            (r#"{ "alert_cpu": 0 }"#, "alert_cpu"),
            (r#"{ "alert_memory": 101 }"#, "alert_memory"),
            (r#"{ "alert_disk": -5 }"#, "alert_disk"),
            (r#"{ "alert_sustain_secs": 999999 }"#, "alert_sustain_secs"),
            (r#"{ "offline_after_secs": 1 }"#, "offline_after_secs"),
            (r#"{ "notifications": "yes" }"#, "not valid"),
            ("{ nope", "not valid"),
        ] {
            std::fs::write(&p, json).unwrap();
            let e = Settings::load(&p).unwrap_err();
            assert!(e.contains(needle), "{json} -> {e}");
        }
    }

    #[test]
    fn default_file_is_written_once_and_never_overwritten() {
        let p = temp("settings.json");
        assert!(Settings::write_default_if_missing(&p).unwrap());
        assert_eq!(Settings::load(&p).unwrap(), Settings::default());
        std::fs::write(&p, r#"{ "alert_disk": 77 }"#).unwrap();
        assert!(!Settings::write_default_if_missing(&p).unwrap());
        assert_eq!(Settings::load(&p).unwrap().alert_disk, 77.0, "the user's file must survive");
    }
}

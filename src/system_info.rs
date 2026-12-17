use serde::{Deserialize, Serialize};
use sysinfo::System;

/// Static facts about the machine. Every field is an owned `String`,
/// so this struct can be moved around freely and outlives the call
/// that created it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemInfo {
    pub hostname: String,
    pub os_name: String,
    pub os_version: String,
    pub kernel_version: String,
    pub cpu_arch: String,
    pub uptime_secs: u64,
}

impl SystemInfo {
    /// Ask the OS for everything. Missing values become "unknown" / 0,
    /// so the rest of the program never has to deal with errors here.
    pub fn collect() -> Self {
        // `System::host_name()` returns Result<String, Error>.
        // `.unwrap_or_else(|_| ...)` = "use the Ok value, or run this closure on Err".
        let unknown = || "unknown".to_string();

        SystemInfo {
            hostname: System::host_name().unwrap_or_else(|_| unknown()),
            os_name: System::name().unwrap_or_else(|_| unknown()),
            os_version: System::os_version().unwrap_or_else(|_| unknown()),
            kernel_version: System::kernel_version().unwrap_or_else(|_| unknown()),
            cpu_arch: System::cpu_arch(),
            uptime_secs: System::uptime().unwrap_or(0),
        }
    }

    /// Borrows `self` (`&self`): reads the struct without taking ownership.
    pub fn uptime_human(&self) -> String {
        let s = self.uptime_secs;
        format!("{}d {}h {}m", s / 86_400, (s % 86_400) / 3_600, (s % 3_600) / 60)
    }
}

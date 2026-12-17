use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::metrics::Metrics;
use crate::system_info::SystemInfo;

const MAX_HOSTNAME_LEN: usize = 253;
const MAX_PROCESSES: usize = 50;

/// What the agent sends to the server: one JSON object per sample.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub info: SystemInfo,
    pub metrics: Metrics,
    /// Agent clock, milliseconds since 1970. For display only: the server
    /// records its own receive time and does not trust this one.
    pub timestamp_ms: u64,
}

impl Report {
    /// Borrows both inputs and clones them, so the UI keeps its copies.
    pub fn new(info: &SystemInfo, metrics: &Metrics) -> Self {
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        Report { info: info.clone(), metrics: metrics.clone(), timestamp_ms }
    }

    /// The server must never trust input from the network.
    pub fn validate(&self) -> Result<(), &'static str> {
        validate_hostname(&self.info.hostname)?;
        if self.metrics.top_processes.len() > MAX_PROCESSES {
            return Err("too many processes");
        }
        Ok(())
    }
}

/// Shared by report validation and agent registration.
pub fn validate_hostname(host: &str) -> Result<(), &'static str> {
    if host.is_empty() || host.len() > MAX_HOSTNAME_LEN {
        return Err("hostname must be 1..=253 bytes");
    }
    Ok(())
}

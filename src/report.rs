use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::metrics::{MAX_DRIVES, Metrics};
use crate::system_info::SystemInfo;

const MAX_HOSTNAME_LEN: usize = 253;
const MAX_PROCESSES: usize = 50;
/// Text fields (OS name, process name, ...). Real values are far shorter.
const MAX_TEXT_LEN: usize = 256;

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
        if self.metrics.top_processes.len() > MAX_PROCESSES || self.metrics.top_memory.len() > MAX_PROCESSES {
            return Err("too many processes");
        }
        if self.metrics.drives.len() > MAX_DRIVES {
            return Err("too many drives");
        }

        // Without these limits one registered agent could fill the server's memory.
        let i = &self.info;
        let texts = [&i.os_name, &i.os_version, &i.kernel_version, &i.cpu_arch]
            .into_iter()
            .chain(self.metrics.top_processes.iter().chain(&self.metrics.top_memory).map(|p| &p.name))
            .chain(self.metrics.drives.iter().map(|d| &d.name));
        if texts.into_iter().any(|t| t.len() > MAX_TEXT_LEN) {
            return Err("a text field is too long");
        }

        let m = &self.metrics;
        let numbers = [m.cpu_percent as f64, m.net_rx_per_sec, m.net_tx_per_sec]
            .into_iter()
            .chain(m.top_processes.iter().chain(&m.top_memory).map(|p| p.cpu_percent as f64));
        if numbers.into_iter().any(|n| !n.is_finite()) {
            return Err("numbers must be finite");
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::{Metrics, ProcessInfo};

    fn report() -> Report {
        let info = SystemInfo {
            hostname: "H".into(),
            os_name: "OS".into(),
            os_version: "1".into(),
            kernel_version: "1".into(),
            cpu_arch: "x".into(),
            uptime_secs: 1,
        };
        let metrics = Metrics {
            cpu_percent: 1.0,
            logical_cores: 1,
            mem_used: 1,
            mem_total: 2,
            disk_used: 1,
            disk_total: 2,
            net_rx_per_sec: 0.0,
            net_tx_per_sec: 0.0,
            top_processes: vec![ProcessInfo { pid: 1, name: "a.exe".into(), cpu_percent: 1.0, memory: 1, count: 1 }],
            top_memory: vec![ProcessInfo { pid: 1, name: "a.exe".into(), cpu_percent: 1.0, memory: 1, count: 1 }],
            drives: vec![crate::metrics::DriveInfo { name: "C:\\".into(), used: 1, total: 2 }],
        };
        Report::new(&info, &metrics)
    }

    #[test]
    fn a_normal_report_is_valid() {
        assert_eq!(report().validate(), Ok(()));
    }

    #[test]
    fn every_text_field_is_limited() {
        let long = "x".repeat(MAX_TEXT_LEN + 1);
        let cases: [fn(&mut Report, String); 7] = [
            |r, s| r.info.os_name = s,
            |r, s| r.info.os_version = s,
            |r, s| r.info.kernel_version = s,
            |r, s| r.info.cpu_arch = s,
            |r, s| r.metrics.top_processes[0].name = s,
            |r, s| r.metrics.top_memory[0].name = s,
            |r, s| r.metrics.drives[0].name = s,
        ];
        for (i, set) in cases.iter().enumerate() {
            let mut r = report();
            set(&mut r, long.clone());
            assert_eq!(r.validate(), Err("a text field is too long"), "field #{i}");
            set(&mut r, "x".repeat(MAX_TEXT_LEN));
            assert_eq!(r.validate(), Ok(()), "field #{i} at the limit");
        }
    }

    #[test]
    fn non_finite_numbers_are_rejected() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut r = report();
            r.metrics.net_rx_per_sec = bad;
            assert_eq!(r.validate(), Err("numbers must be finite"));
        }
        let mut r = report();
        r.metrics.cpu_percent = f32::NAN;
        assert!(r.validate().is_err());
        let mut r = report();
        r.metrics.top_processes[0].cpu_percent = f32::INFINITY;
        assert!(r.validate().is_err());
        let mut r = report();
        r.metrics.top_memory[0].cpu_percent = f32::NAN;
        assert!(r.validate().is_err());
    }

    #[test]
    fn the_drive_list_is_limited_in_length() {
        let mut r = report();
        let d = r.metrics.drives[0].clone();
        r.metrics.drives = vec![d; MAX_DRIVES + 1];
        assert_eq!(r.validate(), Err("too many drives"));
    }

    #[test]
    fn both_top_lists_are_limited_in_length() {
        for memory_list in [false, true] {
            let mut r = report();
            let p = r.metrics.top_processes[0].clone();
            let list = if memory_list { &mut r.metrics.top_memory } else { &mut r.metrics.top_processes };
            *list = vec![p; MAX_PROCESSES + 1];
            assert_eq!(r.validate(), Err("too many processes"), "memory list: {memory_list}");
        }
    }
}

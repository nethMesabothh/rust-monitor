use std::time::Instant;

use serde::{Deserialize, Serialize};
use sysinfo::{Disks, Networks, ProcessesToUpdate, System};

/// A frozen copy of the numbers at one moment. Plain data, no references
/// into `System`, so it can be printed, sent as JSON later, or stored.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Metrics {
    pub cpu_percent: f32,
    pub logical_cores: usize,
    pub mem_used: u64,
    pub mem_total: u64,
    pub disk_used: u64,
    pub disk_total: u64,
    pub net_rx_per_sec: f64,
    pub net_tx_per_sec: f64,
    pub top_processes: Vec<ProcessInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: f32,
    pub memory: u64,
}

impl Metrics {
    /// 0.0 when the total is unknown, so callers never divide by zero.
    pub fn mem_percent(&self) -> f64 {
        percent(self.mem_used, self.mem_total)
    }

    pub fn disk_percent(&self) -> f64 {
        percent(self.disk_used, self.disk_total)
    }
}

fn percent(used: u64, total: u64) -> f64 {
    if total == 0 { 0.0 } else { used as f64 * 100.0 / total as f64 }
}

/// Reading the process list is by far the most expensive part of a refresh
/// (about 30 of 35 ms on a Windows PC with ~400 processes, measured with
/// `examples/collect_bench.rs`). So we read it on the first call and then
/// once every 3 calls: the top-process table can be a few seconds old, while
/// CPU, memory, disk and network stay fresh on every call.
pub const PROCESS_REFRESH_EVERY: u64 = 3;

fn refresh_processes_now(ticks: u64) -> bool {
    // ticks = 1, 4, 7, ...
    ticks >= 1 && (ticks - 1).is_multiple_of(PROCESS_REFRESH_EVERY)
}

/// Owns the long-lived sysinfo objects. CPU usage and network speed are
/// *differences between two refreshes*, so we must keep the previous state.
pub struct Collector {
    /// Counts calls to `refresh`. Used to refresh the (expensive) process list less often.
    ticks: u64,
    sys: System,
    disks: Disks,
    networks: Networks,
    last_refresh: Instant,
}

impl Collector {
    /// `?` = "if this is Err, return it from the function right now;
    /// if Ok, unwrap the value and continue".
    pub fn new() -> Result<Self, sysinfo::Error> {
        let mut sys = System::new()?;
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        sys.refresh_processes(ProcessesToUpdate::All, true);

        Ok(Collector {
            ticks: 0,
            sys,
            disks: Disks::new_with_refreshed_list()?,
            networks: Networks::new_with_refreshed_list()?,
            last_refresh: Instant::now(),
        })
    }

    /// `&mut self`: we change internal state, so we need exclusive access.
    /// While this runs, nobody else may read or write the Collector.
    pub fn refresh(&mut self) {
        self.ticks += 1;
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        if refresh_processes_now(self.ticks) {
            self.sys.refresh_processes(ProcessesToUpdate::All, true);
        }
        self.disks.refresh(true);
        self.networks.refresh(true);
    }

    /// `&mut self` because it also stores the time of this snapshot.
    /// Returns an owned `Metrics`, not references into `self`.
    pub fn snapshot(&mut self) -> Metrics {
        let secs = self.last_refresh.elapsed().as_secs_f64().max(0.001);
        self.last_refresh = Instant::now();

        // Iterator chain: like JS `.map().reduce()`, but compiled to a plain loop.
        let disk_total: u64 = self.disks.iter().map(|d| d.total_space()).sum();
        let disk_free: u64 = self.disks.iter().map(|d| d.available_space()).sum();

        // `received()` = bytes since the last refresh, so divide by elapsed time.
        let rx: u64 = self.networks.values().map(|n| n.received()).sum();
        let tx: u64 = self.networks.values().map(|n| n.transmitted()).sum();

        let mut procs: Vec<ProcessInfo> = self
            .sys
            .processes()
            .values()
            .map(|p| ProcessInfo {
                pid: p.pid().as_u32(),
                // `name()` is an OsStr (maybe not valid UTF-8); convert it to an owned String.
                name: p.name().to_string_lossy().into_owned(),
                cpu_percent: p.cpu_usage(),
                memory: p.memory(),
            })
            .collect();
        procs.sort_by(|a, b| b.cpu_percent.total_cmp(&a.cpu_percent));
        procs.truncate(5);

        Metrics {
            cpu_percent: self.sys.global_cpu_usage(),
            logical_cores: self.sys.cpus().len(),
            mem_used: self.sys.used_memory(),
            mem_total: self.sys.total_memory(),
            disk_used: disk_total.saturating_sub(disk_free),
            disk_total,
            net_rx_per_sec: rx as f64 / secs,
            net_tx_per_sec: tx as f64 / secs,
            top_processes: procs,
        }
    }
}

/// Bytes -> "8.4 GB". Free function, no state needed.
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_list_is_refreshed_on_the_first_call_then_every_third() {
        let when: Vec<u64> = (0..=10).filter(|&t| refresh_processes_now(t)).collect();
        assert_eq!(when, vec![1, 4, 7, 10]);
    }

    #[test]
    fn human_bytes_units() {
        assert_eq!(human_bytes(0), "0.0 B");
        assert_eq!(human_bytes(1536), "1.5 KB");
        assert_eq!(human_bytes(5 << 30), "5.0 GB");
        assert!(human_bytes(u64::MAX).ends_with("TB"));
    }

    #[test]
    fn percentages_never_divide_by_zero() {
        assert_eq!(percent(1, 0), 0.0);
        assert_eq!(percent(1, 4), 25.0);
    }

    /// Uses the real operating system, so it only checks things that are always true.
    #[test]
    fn first_snapshot_already_has_processes() {
        let mut c = Collector::new().expect("collector");
        c.refresh();
        let m = c.snapshot();
        assert!(!m.top_processes.is_empty());
        assert!(m.top_processes.len() <= 5);
        assert!(m.mem_total > 0 && m.mem_used <= m.mem_total);
        assert!(m.logical_cores >= 1);
    }
}

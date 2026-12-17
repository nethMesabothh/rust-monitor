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
    /// Top programs by CPU (the name is kept for old clients).
    pub top_processes: Vec<ProcessInfo>,
    /// Top programs by memory. Reports from older agents do not have it.
    #[serde(default)]
    pub top_memory: Vec<ProcessInfo>,
    /// Each drive on its own (the numbers above add all of them together).
    /// Reports from older agents do not have it.
    #[serde(default)]
    pub drives: Vec<DriveInfo>,
}

/// One drive: "C:\" with how much is used and how big it is.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DriveInfo {
    pub name: String,
    pub used: u64,
    pub total: u64,
}

/// More drives than this are not listed (a damaged or hostile list must not flood the page).
pub const MAX_DRIVES: usize = 32;

/// Turns the OS disk list into drives: no empty ones (card readers without a card), no duplicates.
pub fn drive_list(disks: impl IntoIterator<Item = (String, u64, u64)>) -> Vec<DriveInfo> {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<DriveInfo> = disks
        .into_iter()
        .filter(|(name, total, _)| *total > 0 && seen.insert(name.clone()))
        .map(|(name, total, free)| DriveInfo { name, used: total.saturating_sub(free), total })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.truncate(MAX_DRIVES);
    out
}

/// One PROGRAM: all running copies of the same name added together
/// (Chrome has ~20 processes; people want "chrome.exe uses 3 GB", not 20 lines).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProcessInfo {
    /// The biggest copy's id (so "kill this one" is still possible later).
    pub pid: u32,
    pub name: String,
    /// Share of the WHOLE PC, 0..=100, like Task Manager shows it.
    pub cpu_percent: f32,
    /// Bytes, all copies added together.
    pub memory: u64,
    /// How many copies are running.
    #[serde(default = "one")]
    pub count: u32,
}

fn one() -> u32 {
    1
}

impl ProcessInfo {
    /// "chrome.exe" or, when several copies run, "chrome.exe (x14)".
    pub fn label(&self) -> String {
        if self.count > 1 { format!("{} (x{})", self.name, self.count) } else { self.name.clone() }
    }
}

/// How many programs each top list keeps.
pub const TOP_N: usize = 5;
/// Names come from the OS; cut them so one odd name cannot bloat every report.
const MAX_NAME_CHARS: usize = 60;

/// One process as the OS reports it, before grouping.
pub struct RawProcess {
    pub pid: u32,
    pub name: String,
    /// sysinfo: 100 = one full core, so this can be above 100 on a multi-core PC.
    pub cpu: f32,
    pub memory: u64,
}

/// Groups processes by name. `cores` turns "percent of one core" into "percent of the PC".
/// Pid 0 is skipped: on Windows it is "System Idle Process", which would otherwise
/// be the top "program" exactly when the PC is doing nothing.
pub fn group_programs(raw: impl IntoIterator<Item = RawProcess>, cores: usize) -> Vec<ProcessInfo> {
    let cores = cores.max(1) as f32;
    // (biggest copy's memory, program)
    let mut groups: std::collections::HashMap<String, (u64, ProcessInfo)> = std::collections::HashMap::new();
    for p in raw.into_iter().filter(|p| p.pid != 0) {
        let name: String = p.name.chars().take(MAX_NAME_CHARS).collect();
        let cpu = if p.cpu.is_finite() { p.cpu.max(0.0) / cores } else { 0.0 };
        let entry = groups.entry(name.clone()).or_insert_with(|| {
            (0, ProcessInfo { pid: p.pid, name, cpu_percent: 0.0, memory: 0, count: 0 })
        });
        let (biggest, prog) = entry;
        if p.memory >= *biggest {
            *biggest = p.memory;
            prog.pid = p.pid;
        }
        prog.cpu_percent += cpu;
        prog.memory = prog.memory.saturating_add(p.memory);
        prog.count += 1;
    }
    groups
        .into_values()
        .map(|(_, mut prog)| {
            prog.cpu_percent = prog.cpu_percent.min(100.0);
            prog
        })
        .collect()
}

/// The `TOP_N` biggest by CPU / by memory. Ties are broken by name so the order is stable.
pub fn top_lists(mut programs: Vec<ProcessInfo>) -> (Vec<ProcessInfo>, Vec<ProcessInfo>) {
    programs.sort_by(|a, b| b.cpu_percent.total_cmp(&a.cpu_percent).then_with(|| a.name.cmp(&b.name)));
    let by_cpu: Vec<_> = programs.iter().take(TOP_N).cloned().collect();
    programs.sort_by(|a, b| b.memory.cmp(&a.memory).then_with(|| a.name.cmp(&b.name)));
    programs.truncate(TOP_N);
    (by_cpu, programs)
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

        let cores = self.sys.cpus().len();
        let raw = self.sys.processes().values().map(|p| RawProcess {
            pid: p.pid().as_u32(),
            // `name()` is an OsStr (maybe not valid UTF-8); convert it to an owned String.
            name: p.name().to_string_lossy().into_owned(),
            cpu: p.cpu_usage(),
            memory: p.memory(),
        });
        let (top_cpu, top_memory) = top_lists(group_programs(raw, cores));

        let drives = drive_list(self.disks.iter().map(|d| {
            (d.mount_point().to_string_lossy().into_owned(), d.total_space(), d.available_space())
        }));

        Metrics {
            cpu_percent: self.sys.global_cpu_usage(),
            logical_cores: self.sys.cpus().len(),
            mem_used: self.sys.used_memory(),
            mem_total: self.sys.total_memory(),
            disk_used: disk_total.saturating_sub(disk_free),
            disk_total,
            net_rx_per_sec: rx as f64 / secs,
            net_tx_per_sec: tx as f64 / secs,
            top_processes: top_cpu,
            top_memory,
            drives,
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
        assert!(!m.top_memory.is_empty() && m.top_memory.len() <= TOP_N);
        assert!(m.drives.iter().all(|d| d.total > 0 && d.used <= d.total));
        assert!(m.top_processes.iter().all(|p| p.cpu_percent <= 100.0 && p.count >= 1));
    }

    fn raw(pid: u32, name: &str, cpu: f32, memory: u64) -> RawProcess {
        RawProcess { pid, name: name.into(), cpu, memory }
    }

    #[test]
    fn copies_of_one_program_are_added_together() {
        let list = group_programs(
            [raw(10, "chrome.exe", 40.0, 100), raw(11, "chrome.exe", 20.0, 300), raw(12, "code.exe", 5.0, 50)],
            2,
        );
        let chrome = list.iter().find(|p| p.name == "chrome.exe").unwrap();
        assert_eq!(chrome.count, 2);
        assert_eq!(chrome.memory, 400);
        assert_eq!(chrome.cpu_percent, 30.0, "(40 + 20) / 2 cores");
        assert_eq!(chrome.pid, 11, "the copy that uses the most memory");
        assert_eq!(list.len(), 2);
    }

    #[test]
    fn idle_process_and_bad_numbers_are_ignored() {
        let list = group_programs([raw(0, "System Idle Process", 700.0, 0), raw(5, "a", f32::NAN, 1), raw(6, "b", -3.0, 1)], 8);
        assert_eq!(list.len(), 2, "pid 0 is not a program");
        assert!(list.iter().all(|p| p.cpu_percent == 0.0));
    }

    #[test]
    fn cpu_is_capped_at_the_whole_pc_and_zero_cores_does_not_panic() {
        let list = group_programs([raw(1, "x", 900.0, 1)], 2);
        assert_eq!(list[0].cpu_percent, 100.0);
        assert!(group_programs([raw(1, "x", 50.0, 1)], 0)[0].cpu_percent <= 100.0);
    }

    #[test]
    fn long_names_are_cut_and_never_split_a_character() {
        let long = "é".repeat(200);
        let list = group_programs([raw(1, &long, 1.0, 1)], 1);
        assert_eq!(list[0].name.chars().count(), MAX_NAME_CHARS);
    }

    #[test]
    fn top_lists_are_sorted_limited_and_independent() {
        let programs: Vec<ProcessInfo> = (0..8)
            .map(|i| ProcessInfo {
                pid: i,
                name: format!("p{i}"),
                cpu_percent: i as f32,           // p7 is the busiest
                memory: (10 - i as u64) * 100,   // p0 uses the most memory
                count: 1,
            })
            .collect();
        let (cpu, mem) = top_lists(programs);
        assert_eq!(cpu.len(), TOP_N);
        assert_eq!(mem.len(), TOP_N);
        assert_eq!(cpu[0].name, "p7");
        assert_eq!(mem[0].name, "p0");
        assert!(cpu.windows(2).all(|w| w[0].cpu_percent >= w[1].cpu_percent));
        assert!(mem.windows(2).all(|w| w[0].memory >= w[1].memory));
    }

    #[test]
    fn drives_skip_empty_and_duplicate_entries_and_sort_by_name() {
        let list = drive_list([
            ("D:\\".to_string(), 1000, 400),
            ("C:\\".to_string(), 2000, 100),
            ("E:\\".to_string(), 0, 0),      // card reader without a card
            ("C:\\".to_string(), 2000, 100), // listed twice
            ("F:\\".to_string(), 10, 50),    // "free" larger than total: never underflows
        ]);
        let names: Vec<_> = list.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["C:\\", "D:\\", "F:\\"]);
        assert_eq!((list[0].used, list[0].total), (1900, 2000));
        assert_eq!(list[1].used, 600);
        assert_eq!(list[2].used, 0);
    }

    #[test]
    fn the_drive_list_is_capped() {
        let many = (0..MAX_DRIVES + 10).map(|i| (format!("/mnt/{i}"), 10, 5));
        assert_eq!(drive_list(many).len(), MAX_DRIVES);
    }

    #[test]
    fn a_report_from_an_older_agent_still_loads() {
        let json = r#"{"cpu_percent":1.0,"logical_cores":1,"mem_used":1,"mem_total":2,"disk_used":1,"disk_total":2,
            "net_rx_per_sec":0.0,"net_tx_per_sec":0.0,
            "top_processes":[{"pid":1,"name":"a","cpu_percent":1.0,"memory":5}]}"#;
        let m: Metrics = serde_json::from_str(json).expect("old format");
        assert!(m.top_memory.is_empty());
        assert!(m.drives.is_empty());
        assert_eq!(m.top_processes[0].count, 1);
    }
}

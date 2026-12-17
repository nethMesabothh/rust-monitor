use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use serde::Serialize;

use crate::metrics::{Metrics, human_bytes};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AlertKind {
    Cpu,
    Memory,
    Disk,
    Offline,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Alert {
    pub kind: AlertKind,
    pub message: String,
    /// How long this has been true.
    pub since_secs: u64,
}

/// One alert together with the machine it belongs to (one row of the alert list).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ActiveAlert {
    pub agent_id: String,
    pub hostname: String,
    #[serde(flatten)]
    pub alert: Alert,
}

/// Turns "the list of alerts that are active now" into "the alerts that just STARTED".
/// This is what decides when a pop-up is shown: once per problem, not every few seconds.
#[derive(Debug, Default)]
pub struct Watcher {
    known: HashSet<(String, AlertKind)>,
}

impl Watcher {
    /// Call with the full current list. Returns only the alerts that were not active last time.
    /// An alert that ends and later starts again is new again.
    pub fn update(&mut self, current: &[ActiveAlert]) -> Vec<ActiveAlert> {
        let now: HashSet<_> = current.iter().map(|a| (a.agent_id.clone(), a.alert.kind)).collect();
        let fresh = current
            .iter()
            .filter(|a| !self.known.contains(&(a.agent_id.clone(), a.alert.kind)))
            .cloned()
            .collect();
        self.known = now;
        fresh
    }
}

#[derive(Debug, Clone)]
pub struct Thresholds {
    /// Percent. At or above this value counts as a breach.
    pub cpu: f32,
    pub memory: f32,
    pub disk: f32,
    /// A breach must last this long before it becomes an alert.
    /// This avoids alerts for a 2-second CPU spike.
    pub sustain: Duration,
    /// No report for this long = machine is offline.
    pub offline_after: Duration,
}

impl Default for Thresholds {
    fn default() -> Self {
        Thresholds {
            cpu: 90.0,
            memory: 90.0,
            disk: 90.0,
            sustain: Duration::from_secs(60),
            offline_after: Duration::from_secs(20),
        }
    }
}

/// Remembers, for one machine, since when each value has been too high.
#[derive(Debug, Default)]
pub struct Tracker {
    cpu_since: Option<Instant>,
    mem_since: Option<Instant>,
    disk_since: Option<Instant>,
}

/// `Some(start)` while the value is too high; `None` as soon as it recovers.
fn track(slot: &mut Option<Instant>, now: Instant, breached: bool) {
    *slot = if breached { Some(slot.unwrap_or(now)) } else { None };
}

impl Tracker {
    /// Call on every report.
    pub fn update(&mut self, now: Instant, m: &Metrics, th: &Thresholds) {
        track(&mut self.cpu_since, now, m.cpu_percent >= th.cpu);
        track(&mut self.mem_since, now, m.mem_percent() >= th.memory as f64);
        track(&mut self.disk_since, now, m.disk_percent() >= th.disk as f64);
    }

    /// Which alerts are active right now? `silent_for` = time since the last report.
    pub fn active(&self, now: Instant, silent_for: Duration, latest: &Metrics, th: &Thresholds) -> Vec<Alert> {
        // An offline machine: its last numbers are stale, so say only that.
        if silent_for >= th.offline_after {
            return vec![Alert {
                kind: AlertKind::Offline,
                message: format!("no data for {}s", silent_for.as_secs()),
                since_secs: silent_for.as_secs(),
            }];
        }

        let rows = [
            (self.cpu_since, AlertKind::Cpu, "CPU", latest.cpu_percent as f64, th.cpu),
            (self.mem_since, AlertKind::Memory, "Memory", latest.mem_percent(), th.memory),
            (self.disk_since, AlertKind::Disk, "Disk", latest.disk_percent(), th.disk),
        ];
        rows.into_iter()
            .filter_map(|(since, kind, name, value, limit)| {
                let lasted = now.checked_duration_since(since?)?;
                (lasted >= th.sustain).then(|| Alert {
                    kind,
                    message: format!("{name} at {value:.0}% (limit {limit:.0}%){}", cause(kind, latest)),
                    since_secs: lasted.as_secs(),
                })
            })
            .collect()
    }
}

/// A program using less CPU than this is not "the cause" of a CPU alert.
const MIN_CAUSE_CPU: f32 = 5.0;

/// ": chrome.exe (x14) 40%" for a CPU alert, ": chrome.exe (x14) 3.2 GB" for a memory alert,
/// or "" when nothing stands out (or the kind has no program to blame, like disk).
fn cause(kind: AlertKind, m: &Metrics) -> String {
    match kind {
        AlertKind::Cpu => match m.top_processes.first() {
            Some(p) if p.cpu_percent >= MIN_CAUSE_CPU => format!(": {} {:.0}%", p.label(), p.cpu_percent),
            _ => String::new(),
        },
        AlertKind::Memory => match m.top_memory.first() {
            Some(p) if p.memory > 0 => format!(": {} {}", p.label(), human_bytes(p.memory)),
            _ => String::new(),
        },
        AlertKind::Disk | AlertKind::Offline => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(cpu: f32, mem_pct: u64) -> Metrics {
        Metrics {
            cpu_percent: cpu,
            logical_cores: 1,
            mem_used: mem_pct,
            mem_total: 100,
            disk_used: 0,
            disk_total: 100,
            net_rx_per_sec: 0.0,
            net_tx_per_sec: 0.0,
            top_processes: vec![],
            top_memory: vec![],
            drives: vec![],
        }
    }

    fn prog(name: &str, cpu: f32, memory: u64, count: u32) -> crate::metrics::ProcessInfo {
        crate::metrics::ProcessInfo { pid: 1, name: name.into(), cpu_percent: cpu, memory, count }
    }

    #[test]
    fn cpu_and_memory_alerts_name_the_program_to_blame() {
        let th = Thresholds::default();
        let t0 = Instant::now();
        let mut tr = Tracker::default();
        let mut busy = m(95.0, 95);
        busy.top_processes = vec![prog("chrome.exe", 41.6, 1, 14)];
        busy.top_memory = vec![prog("code.exe", 3.0, 3 << 30, 1)];
        tr.update(t0, &busy, &th);
        let t = t0 + secs(60);
        tr.update(t, &busy, &th);
        let a = tr.active(t, secs(0), &busy, &th);
        let cpu = a.iter().find(|a| a.kind == AlertKind::Cpu).unwrap();
        let mem = a.iter().find(|a| a.kind == AlertKind::Memory).unwrap();
        assert_eq!(cpu.message, "CPU at 95% (limit 90%): chrome.exe (x14) 42%");
        assert_eq!(mem.message, "Memory at 95% (limit 90%): code.exe 3.0 GB");
    }

    #[test]
    fn no_program_is_blamed_when_none_stands_out() {
        let mut quiet = m(95.0, 10);
        quiet.top_processes = vec![prog("tiny.exe", 1.0, 1, 1)]; // below the blame limit
        assert_eq!(cause(AlertKind::Cpu, &quiet), "");
        assert_eq!(cause(AlertKind::Cpu, &m(95.0, 10)), "", "older agent: no process list");
        assert_eq!(cause(AlertKind::Memory, &m(95.0, 10)), "");
        assert_eq!(cause(AlertKind::Disk, &quiet), "");
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn short_spike_is_not_an_alert_but_a_sustained_one_is() {
        let th = Thresholds::default();
        let t0 = Instant::now();
        let mut tr = Tracker::default();

        tr.update(t0, &m(95.0, 10), &th);
        assert!(tr.active(t0, secs(0), &m(95.0, 10), &th).is_empty(), "just started");

        let t1 = t0 + secs(59);
        tr.update(t1, &m(95.0, 10), &th);
        assert!(tr.active(t1, secs(0), &m(95.0, 10), &th).is_empty(), "59 s is not enough");

        let t2 = t0 + secs(60);
        tr.update(t2, &m(95.0, 10), &th);
        let a = tr.active(t2, secs(0), &m(95.0, 10), &th);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].kind, AlertKind::Cpu);
        assert_eq!(a[0].since_secs, 60);
        assert!(a[0].message.contains("95%"));
    }

    #[test]
    fn recovery_resets_the_timer() {
        let th = Thresholds::default();
        let t0 = Instant::now();
        let mut tr = Tracker::default();
        tr.update(t0, &m(95.0, 10), &th);
        tr.update(t0 + secs(50), &m(10.0, 10), &th); // recovered
        tr.update(t0 + secs(55), &m(95.0, 10), &th); // new breach starts here
        let t = t0 + secs(100); // 45 s after the new breach, 100 s after the first
        tr.update(t, &m(95.0, 10), &th);
        assert!(tr.active(t, secs(0), &m(95.0, 10), &th).is_empty());
    }

    #[test]
    fn threshold_is_inclusive_and_kinds_are_independent() {
        let th = Thresholds::default();
        let t0 = Instant::now();
        let mut tr = Tracker::default();
        tr.update(t0, &m(89.9, 90), &th); // memory exactly at the limit
        let t = t0 + secs(60);
        tr.update(t, &m(89.9, 90), &th);
        let kinds: Vec<_> = tr.active(t, secs(0), &m(89.9, 90), &th).iter().map(|a| a.kind).collect();
        assert_eq!(kinds, vec![AlertKind::Memory]);
    }

    #[test]
    fn silent_machine_is_offline_and_hides_stale_alerts() {
        let th = Thresholds::default();
        let t0 = Instant::now();
        let mut tr = Tracker::default();
        tr.update(t0, &m(99.0, 99), &th);
        let t = t0 + secs(300);
        let a = tr.active(t, secs(25), &m(99.0, 99), &th);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].kind, AlertKind::Offline);
        // 19 s of silence is still "online"
        assert!(tr.active(t, secs(19), &m(0.0, 0), &th).iter().all(|a| a.kind != AlertKind::Offline));
    }

    fn active(agent: &str, kind: AlertKind) -> ActiveAlert {
        ActiveAlert {
            agent_id: agent.into(),
            hostname: format!("host-{agent}"),
            alert: Alert { kind, message: "m".into(), since_secs: 1 },
        }
    }

    #[test]
    fn watcher_reports_each_problem_once() {
        let mut w = Watcher::default();
        let disk = active("a", AlertKind::Disk);

        assert_eq!(w.update(&[]), vec![], "nothing active, nothing new");
        let now = std::slice::from_ref(&disk);
        assert_eq!(w.update(now), vec![disk.clone()], "first time: new");
        assert_eq!(w.update(now), vec![], "still active: no repeat");
        assert_eq!(w.update(now), vec![], "still active: no repeat");
    }

    #[test]
    fn watcher_fires_again_after_the_problem_went_away() {
        let mut w = Watcher::default();
        let disk = active("a", AlertKind::Disk);
        w.update(std::slice::from_ref(&disk));
        w.update(&[]); // recovered
        assert_eq!(w.update(std::slice::from_ref(&disk)), vec![disk], "a new episode is a new alert");
    }

    #[test]
    fn watcher_tells_kinds_and_machines_apart() {
        let mut w = Watcher::default();
        let (disk_a, cpu_a, disk_b) =
            (active("a", AlertKind::Disk), active("a", AlertKind::Cpu), active("b", AlertKind::Disk));
        w.update(std::slice::from_ref(&disk_a));
        // a second kind on the same machine, and the same kind on another machine, are both new
        assert_eq!(w.update(&[disk_a, cpu_a.clone(), disk_b.clone()]), vec![cpu_a, disk_b]);
    }
}

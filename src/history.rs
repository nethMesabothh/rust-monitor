use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::metrics::Metrics;

/// 2880 samples, one every 30 s = 24 hours per machine.
/// A fixed size means memory per machine is fixed too: about 92 KB.
pub const MAX_SAMPLES: usize = 2880;
pub const SAMPLE_EVERY: Duration = Duration::from_secs(30);
/// How long history is kept, also when it is loaded back from disk.
pub const RETENTION_SECS: u64 = MAX_SAMPLES as u64 * SAMPLE_EVERY.as_secs();

/// One point on a chart. Short field names: the browser downloads up to 2880 of these.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    /// Seconds since 1970, from the SERVER clock.
    pub t: u64,
    pub cpu: f32,
    pub mem: f32,
    pub disk: f32,
    /// Network bytes per second.
    pub rx: f32,
    pub tx: f32,
}

/// A ring buffer: when it is full, the oldest sample is dropped.
#[derive(Debug, Default)]
pub struct History {
    samples: VecDeque<Sample>,
    last_push: Option<Instant>,
}

impl History {
    /// History restored from disk. Anything that is not trustworthy is dropped:
    /// non-finite numbers, samples from the future or older than the retention time,
    /// and everything beyond the maximum (the newest samples win).
    pub fn from_saved(mut samples: Vec<Sample>, now_unix_secs: u64) -> History {
        samples.retain(|s| {
            [s.cpu, s.mem, s.disk, s.rx, s.tx].iter().all(|v| v.is_finite())
                && s.t <= now_unix_secs
                && now_unix_secs - s.t <= RETENTION_SECS
        });
        samples.sort_by_key(|s| s.t);
        let skip = samples.len().saturating_sub(MAX_SAMPLES);
        History { samples: samples.into_iter().skip(skip).collect(), last_push: None }
    }

    /// Agents report every 2 s but we keep one sample per `SAMPLE_EVERY` (30 s).
    /// `now` is passed in (not read inside) so tests can control time.
    /// Returns true if a sample was stored.
    pub fn record(&mut self, now: Instant, unix_secs: u64, m: &Metrics) -> bool {
        if let Some(last) = self.last_push
            && now.duration_since(last) < SAMPLE_EVERY
        {
            return false;
        }
        if self.samples.len() == MAX_SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back(Sample {
            t: unix_secs,
            cpu: m.cpu_percent,
            mem: m.mem_percent() as f32,
            disk: m.disk_percent() as f32,
            rx: m.net_rx_per_sec as f32,
            tx: m.net_tx_per_sec as f32,
        });
        self.last_push = Some(now);
        true
    }

    pub fn samples(&self) -> Vec<Sample> {
        self.samples.iter().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics(cpu: f32) -> Metrics {
        Metrics {
            cpu_percent: cpu,
            logical_cores: 1,
            mem_used: 1,
            mem_total: 4,
            disk_used: 0,
            disk_total: 0, // unknown total must not crash
            net_rx_per_sec: 5.0,
            net_tx_per_sec: 6.0,
            top_processes: vec![],
            top_memory: vec![],
            drives: vec![],
        }
    }

    #[test]
    fn keeps_one_sample_per_interval() {
        let mut h = History::default();
        let t0 = Instant::now();
        let almost = SAMPLE_EVERY - Duration::from_secs(1);
        assert!(h.record(t0, 100, &metrics(1.0)));
        assert!(!h.record(t0 + Duration::from_secs(2), 102, &metrics(2.0)));
        assert!(!h.record(t0 + almost, 129, &metrics(3.0)));
        assert!(h.record(t0 + SAMPLE_EVERY, 130, &metrics(4.0)));
        assert_eq!(h.len(), 2);
    }

    #[test]
    fn stores_percentages_and_survives_zero_totals() {
        let mut h = History::default();
        h.record(Instant::now(), 7, &metrics(50.0));
        let s = &h.samples()[0];
        assert_eq!(s, &Sample { t: 7, cpu: 50.0, mem: 25.0, disk: 0.0, rx: 5.0, tx: 6.0 });
    }

    #[test]
    fn is_capped_and_drops_the_oldest() {
        let mut h = History::default();
        let t0 = Instant::now();
        for i in 0..(MAX_SAMPLES as u64 + 5) {
            h.record(t0 + SAMPLE_EVERY * i as u32, 1000 + i, &metrics(0.0));
        }
        assert_eq!(h.len(), MAX_SAMPLES);
        assert_eq!(h.samples()[0].t, 1005, "the 5 oldest were dropped");
    }

    fn sample(t: u64, cpu: f32) -> Sample {
        Sample { t, cpu, mem: 1.0, disk: 1.0, rx: 0.0, tx: 0.0 }
    }

    #[test]
    fn restored_history_drops_old_future_and_broken_samples_and_is_sorted() {
        let now = 1_000_000;
        let h = History::from_saved(
            vec![
                sample(now - 10, 3.0),
                sample(now - RETENTION_SECS - 1, 1.0), // too old
                sample(now + 5, 9.0),                  // from the future (clock moved)
                sample(now - 20, f32::NAN),            // broken
                sample(now - 30, 2.0),
            ],
            now,
        );
        let got: Vec<_> = h.samples().iter().map(|s| s.t).collect();
        assert_eq!(got, vec![now - 30, now - 10], "kept the good ones, oldest first");
    }

    #[test]
    fn restored_history_is_capped_to_the_newest_samples() {
        let now = 10_000_000;
        let many: Vec<_> = (0..MAX_SAMPLES as u64 + 100).map(|i| sample(now - 1 - i, 1.0)).collect();
        let h = History::from_saved(many, now);
        assert_eq!(h.len(), MAX_SAMPLES);
        assert_eq!(h.samples().last().unwrap().t, now - 1, "the newest sample survived");
    }

    #[test]
    fn restored_history_accepts_a_new_sample_right_away() {
        let mut h = History::from_saved(vec![sample(1, 1.0)], 100);
        assert!(h.record(Instant::now(), 101, &metrics(5.0)));
        assert_eq!(h.len(), 2);
    }
}

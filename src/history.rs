use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use serde::Serialize;

use crate::metrics::Metrics;

/// 720 samples, one every 10 s = 2 hours per machine.
/// A fixed size means memory per machine is fixed too: about 23 KB.
pub const MAX_SAMPLES: usize = 720;
pub const SAMPLE_EVERY: Duration = Duration::from_secs(10);

/// One point on a chart. Short field names: the browser downloads up to 720 of these.
#[derive(Debug, Clone, PartialEq, Serialize)]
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
    /// Agents report every 2 s but we keep one sample per 10 s.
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
        }
    }

    #[test]
    fn keeps_one_sample_per_interval() {
        let mut h = History::default();
        let t0 = Instant::now();
        assert!(h.record(t0, 100, &metrics(1.0)));
        assert!(!h.record(t0 + Duration::from_secs(2), 102, &metrics(2.0)));
        assert!(!h.record(t0 + Duration::from_secs(9), 109, &metrics(3.0)));
        assert!(h.record(t0 + Duration::from_secs(10), 110, &metrics(4.0)));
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
}

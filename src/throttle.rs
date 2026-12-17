//! Limits how often one network address may send a wrong token.
//! Tokens are 256-bit random, so guessing is hopeless anyway; this protects the
//! keys that a person chose, and keeps the logs and CPU free from floods.

use std::{
    collections::HashMap,
    net::IpAddr,
    time::{Duration, Instant},
};

/// This many wrong tokens inside `WINDOW` ...
pub const MAX_FAILURES: u32 = 10;
pub const WINDOW: Duration = Duration::from_secs(60);
/// ... and the address is blocked for this long.
pub const BLOCK: Duration = Duration::from_secs(60);
/// Memory bound: we never remember more addresses than this.
const MAX_TRACKED: usize = 10_000;

struct Entry {
    failures: u32,
    window_start: Instant,
    blocked_until: Option<Instant>,
}

#[derive(Default)]
pub struct Throttle {
    entries: HashMap<IpAddr, Entry>,
}

impl Throttle {
    /// `Err(wait)` if this address is blocked right now.
    /// `now` is passed in (not read inside) so tests can control time.
    pub fn check(&self, ip: IpAddr, now: Instant) -> Result<(), Duration> {
        match self.entries.get(&ip).and_then(|e| e.blocked_until) {
            Some(until) if until > now => Err(until - now),
            _ => Ok(()),
        }
    }

    pub fn record_failure(&mut self, ip: IpAddr, now: Instant) {
        if !self.entries.contains_key(&ip) && self.entries.len() >= MAX_TRACKED {
            // Forget addresses that are neither counting nor blocked.
            self.entries.retain(|_, e| {
                e.blocked_until.is_some_and(|u| u > now) || now.duration_since(e.window_start) <= WINDOW
            });
            if self.entries.len() >= MAX_TRACKED {
                return; // still full: better to stop tracking new addresses than to grow
            }
        }

        let e = self.entries.entry(ip).or_insert(Entry { failures: 0, window_start: now, blocked_until: None });
        if now.duration_since(e.window_start) > WINDOW {
            e.failures = 0;
            e.window_start = now;
        }
        e.failures += 1;
        if e.failures >= MAX_FAILURES {
            e.blocked_until = Some(now + BLOCK);
            e.failures = 0;
            e.window_start = now;
        }
    }

    pub fn tracked(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(n: u8) -> IpAddr {
        IpAddr::from([10, 0, 0, n])
    }

    #[test]
    fn blocks_on_the_tenth_failure_and_unblocks_after_a_minute() {
        let mut t = Throttle::default();
        let t0 = Instant::now();
        for i in 0..9 {
            t.record_failure(ip(1), t0 + Duration::from_secs(i));
            assert!(t.check(ip(1), t0 + Duration::from_secs(i)).is_ok(), "failure {} must not block yet", i + 1);
        }
        t.record_failure(ip(1), t0 + Duration::from_secs(9));
        let wait = t.check(ip(1), t0 + Duration::from_secs(10)).unwrap_err();
        assert_eq!(wait, Duration::from_secs(59));
        assert!(t.check(ip(1), t0 + Duration::from_secs(68)).is_err(), "still blocked");
        assert!(t.check(ip(1), t0 + Duration::from_secs(69)).is_ok(), "block is over after 60 s");
    }

    #[test]
    fn slow_failures_do_not_add_up() {
        let mut t = Throttle::default();
        let t0 = Instant::now();
        for i in 0..50 {
            // one wrong token every 30 s: never 10 inside one 60 s window
            t.record_failure(ip(1), t0 + Duration::from_secs(i * 30));
            assert!(t.check(ip(1), t0 + Duration::from_secs(i * 30)).is_ok());
        }
    }

    #[test]
    fn addresses_are_independent() {
        let mut t = Throttle::default();
        let t0 = Instant::now();
        for _ in 0..10 {
            t.record_failure(ip(1), t0);
        }
        assert!(t.check(ip(1), t0).is_err());
        assert!(t.check(ip(2), t0).is_ok(), "another address is not affected");
    }

    #[test]
    fn memory_stays_bounded() {
        let mut t = Throttle::default();
        let t0 = Instant::now();
        // 20,000 different addresses, one failure each
        for n in 0..20_000u32 {
            let addr = IpAddr::from(n.to_be_bytes());
            t.record_failure(addr, t0);
        }
        assert!(t.tracked() <= MAX_TRACKED);
        // much later the old counters are forgotten, so new addresses can be tracked again
        t.record_failure(ip(250), t0 + Duration::from_secs(600));
        assert!(t.tracked() <= MAX_TRACKED);
    }
}

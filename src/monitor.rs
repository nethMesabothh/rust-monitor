use std::{
    io,
    time::{Duration, Instant},
};

use tokio::sync::mpsc;

use crate::metrics::{Collector, Metrics};

/// Starts a background thread that collects metrics every `period`
/// and returns the receiving end of a channel.
///
/// Why a plain OS thread and not a `tokio::spawn` task? Reading the system is blocking
/// work (about 17 ms per sample, measured). On an async worker thread it would delay
/// every other task scheduled there, for example web requests in `--local` mode.
/// A thread of its own costs nothing and works with or without a Tokio runtime.
///
/// The thread *owns* the `Collector` (it was moved in), so nothing else can touch it.
/// The only way to talk to it is the channel.
pub fn spawn(period: Duration) -> io::Result<mpsc::Receiver<Metrics>> {
    // Build the collector here, so a failure is reported to the caller
    // instead of dying silently inside the background thread.
    let mut collector = Collector::new().map_err(io::Error::other)?;

    // Bounded channel: holds at most 8 unread snapshots.
    let (tx, rx) = mpsc::channel::<Metrics>(8);

    std::thread::Builder::new().name("collector".into()).spawn(move || {
        // The first sample comes one period from now: CPU % needs time between two refreshes.
        let mut next = Instant::now() + period;
        loop {
            let now = Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            }
            collector.refresh();
            let snapshot = collector.snapshot();

            // `blocking_send` fails only if the receiver was dropped: nobody listens, so stop.
            if tx.blocking_send(snapshot).is_err() {
                break;
            }

            next += period;
            if next < Instant::now() {
                next = Instant::now() + period; // we fell behind: skip missed ticks, no burst
            }
        }
    })?;

    Ok(rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plain test, no Tokio runtime at all: proves the collector does not need one.
    #[test]
    fn delivers_samples_on_its_own_thread_without_a_runtime() {
        let mut rx = spawn(Duration::from_millis(150)).expect("collector");
        let started = Instant::now();
        let first = rx.blocking_recv().expect("first sample");
        let second = rx.blocking_recv().expect("second sample");
        assert!(started.elapsed() >= Duration::from_millis(250), "samples must be about one period apart");
        assert!(first.logical_cores >= 1 && second.mem_total > 0);
    }

    #[test]
    fn stops_by_itself_when_nobody_listens() {
        let rx = spawn(Duration::from_millis(50)).expect("collector");
        drop(rx);
        // The thread notices at its next send and ends; nothing to assert except that
        // dropping the receiver does not hang or panic.
        std::thread::sleep(Duration::from_millis(200));
    }
}

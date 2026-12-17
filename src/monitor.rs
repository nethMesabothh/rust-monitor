use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::{self, Instant, MissedTickBehavior};

use crate::metrics::{Collector, Metrics};

/// Starts a background task that collects metrics every `period`
/// and returns the receiving end of a channel.
///
/// The task *owns* the `Collector` (it was moved into the `async move` block),
/// so nothing else can touch it. The only way to talk to it is the channel.
pub fn spawn(period: Duration) -> Result<mpsc::Receiver<Metrics>, sysinfo::Error> {
    // Build the collector here, so a failure is reported to the caller
    // instead of dying silently inside the background task.
    let mut collector = Collector::new()?;

    // Bounded channel: holds at most 8 unread snapshots.
    let (tx, rx) = mpsc::channel::<Metrics>(8);

    tokio::spawn(async move {
        // `interval_at` starts one period from now. A plain `interval` fires
        // immediately, and CPU % needs time between two refreshes.
        let mut ticker = time::interval_at(Instant::now() + period, period);
        // If we fall behind, skip missed ticks instead of firing a burst.
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

        loop {
            ticker.tick().await; // sleeps without blocking a thread
            collector.refresh();
            let snapshot = collector.snapshot();

            // `send` fails only if the receiver was dropped: nobody listens, so stop.
            if tx.send(snapshot).await.is_err() {
                break;
            }
        }
    });

    Ok(rx)
}

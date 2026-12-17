//! How long does one collection take?  Run with:  cargo run --release --example collect_bench
//! (Always use --release: debug builds are 10-50x slower and tell you nothing.)

use std::time::{Duration, Instant};

use rust_monitor::metrics::Collector;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut collector = Collector::new()?;
    std::thread::sleep(Duration::from_secs(1)); // let the first CPU interval pass

    const ROUNDS: usize = 40;
    let mut refresh = Vec::with_capacity(ROUNDS);
    let mut snapshot = Vec::with_capacity(ROUNDS);
    let mut processes = 0;

    for _ in 0..ROUNDS {
        let t = Instant::now();
        collector.refresh();
        refresh.push(t.elapsed());

        let t = Instant::now();
        let m = collector.snapshot();
        snapshot.push(t.elapsed());
        processes = m.top_processes.len();
        std::thread::sleep(Duration::from_millis(200));
    }

    println!("rounds: {ROUNDS}, top_processes returned: {processes}");
    report("refresh ", &mut refresh);
    report("snapshot", &mut snapshot);
    Ok(())
}

fn report(name: &str, samples: &mut [Duration]) {
    samples.sort();
    let avg = samples.iter().sum::<Duration>() / samples.len() as u32;
    let p95 = samples[samples.len() * 95 / 100];
    println!("{name}: avg {avg:>9.2?}   p95 {p95:>9.2?}   max {:>9.2?}", samples[samples.len() - 1]);
}

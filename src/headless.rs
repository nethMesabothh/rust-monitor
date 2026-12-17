//! Running without a screen: collect, send to the server, write log lines.
//! This is what a service or a server-room machine runs.

use std::future::Future;

use tokio::sync::mpsc;

use crate::{
    logger::Logger,
    metrics::{Metrics, human_bytes},
    report::Report,
    reporter::{Reporter, next_status},
    system_info::SystemInfo,
};

/// One summary line per this many samples (30 x 2 s = once a minute),
/// so the log stays readable and small.
const SUMMARY_EVERY: u64 = 30;

/// Resolves when the process is asked to stop: Ctrl+C anywhere, or SIGTERM on Unix
/// (what `systemctl stop` and `docker stop` send).
pub async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// Runs until `shutdown` finishes or the collector stops.
pub async fn run<F: Future<Output = ()>>(
    info: &SystemInfo,
    mut rx: mpsc::Receiver<Metrics>,
    reporter: Option<Reporter>,
    log: &mut Logger,
    shutdown: F,
) {
    let (report_tx, mut status_rx) = match reporter {
        Some(r) => (Some(r.tx), Some(r.status)),
        None => (None, None),
    };
    log.log(&format!(
        "started on {} ({} {}, {}), {}",
        info.hostname,
        info.os_name,
        info.os_version,
        info.cpu_arch,
        if report_tx.is_some() { "reporting to the server" } else { "local only" }
    ));

    // A future must be pinned in place before `select!` can poll it again and again.
    tokio::pin!(shutdown);
    let mut samples: u64 = 0;

    loop {
        tokio::select! {
            _ = &mut shutdown => {
                log.log("stop requested, shutting down");
                break;
            }
            maybe = rx.recv() => {
                let Some(m) = maybe else {
                    log.log("collector stopped unexpectedly");
                    break;
                };
                if let Some(tx) = &report_tx {
                    // Never wait for a slow server: drop the sample instead.
                    let _ = tx.try_send(Report::new(info, &m));
                }
                if samples.is_multiple_of(SUMMARY_EVERY) {
                    log.log(&summary(&m));
                }
                samples += 1;
            }
            Some(text) = next_status(&mut status_rx) => log.log(&text),
        }
    }
    log.log("stopped");
}

fn summary(m: &Metrics) -> String {
    format!(
        "cpu {:.1}% | mem {}/{} | disk {}/{} | net down {}/s up {}/s",
        m.cpu_percent,
        human_bytes(m.mem_used),
        human_bytes(m.mem_total),
        human_bytes(m.disk_used),
        human_bytes(m.disk_total),
        human_bytes(m.net_rx_per_sec as u64),
        human_bytes(m.net_tx_per_sec as u64),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn info() -> SystemInfo {
        SystemInfo {
            hostname: "H".into(),
            os_name: "OS".into(),
            os_version: "1".into(),
            kernel_version: "1".into(),
            cpu_arch: "x".into(),
            uptime_secs: 1,
        }
    }

    fn metrics() -> Metrics {
        Metrics {
            cpu_percent: 1.0,
            logical_cores: 1,
            mem_used: 1,
            mem_total: 2,
            disk_used: 1,
            disk_total: 2,
            net_rx_per_sec: 0.0,
            net_tx_per_sec: 0.0,
            top_processes: vec![],
            top_memory: vec![],
            drives: vec![],
        }
    }

    fn temp_log() -> (std::path::PathBuf, Logger) {
        let dir = std::env::temp_dir().join(format!("rm-hl-{}", crate::auth::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.log");
        (path.clone(), Logger::file(path, 1_000_000).unwrap())
    }

    #[tokio::test]
    async fn stops_promptly_when_asked_and_logs_start_and_stop() {
        let (path, mut log) = temp_log();
        let (_tx, rx) = mpsc::channel::<Metrics>(1);
        let stop = tokio::time::sleep(Duration::from_millis(50));
        tokio::time::timeout(Duration::from_secs(2), run(&info(), rx, None, &mut log, stop))
            .await
            .expect("run must return after the shutdown future finishes");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("started on H") && text.contains("local only"));
        assert!(text.contains("stop requested") && text.trim_end().ends_with("stopped"));
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[tokio::test]
    async fn logs_a_summary_for_the_first_sample_and_ends_when_collector_ends() {
        let (path, mut log) = temp_log();
        let (tx, rx) = mpsc::channel::<Metrics>(4);
        tx.send(metrics()).await.unwrap();
        drop(tx); // collector "dies" after one sample
        tokio::time::timeout(Duration::from_secs(2), run(&info(), rx, None, &mut log, std::future::pending()))
            .await
            .expect("must end when the channel closes");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("cpu 1.0%"), "{text}");
        assert!(text.contains("collector stopped unexpectedly"));
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }
}

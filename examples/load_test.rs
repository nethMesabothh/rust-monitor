//! How much load can the server take?  Run with:  cargo run --release --example load_test
//!
//! Starts a real server inside this process (plain HTTP on localhost, so TLS cost is
//! NOT included), registers many agents, then makes them all send reports at once.

use std::time::{Duration, Instant};

use rust_monitor::{
    metrics::{Metrics, ProcessInfo},
    report::Report,
    server::{AppState, RegisterResponse, router},
    system_info::SystemInfo,
};
use sysinfo::{Pid, ProcessesToUpdate, System};

const AGENTS: usize = 200;
const REPORTS_PER_AGENT: usize = 50;

fn sample_report(hostname: String) -> Report {
    let info = SystemInfo {
        hostname,
        os_name: "LoadOS".into(),
        os_version: "1".into(),
        kernel_version: "1".into(),
        cpu_arch: "x86_64".into(),
        uptime_secs: 1,
    };
    let top_processes: Vec<ProcessInfo> = (0..5)
        .map(|i| ProcessInfo { pid: 100 + i, name: format!("process-{i}.exe"), cpu_percent: 1.5, memory: 1 << 28, count: 1 })
        .collect();
    let metrics = Metrics {
        cpu_percent: 30.0,
        logical_cores: 8,
        mem_used: 8 << 30,
        mem_total: 16 << 30,
        disk_used: 100 << 30,
        disk_total: 500 << 30,
        net_rx_per_sec: 1000.0,
        net_tx_per_sec: 500.0,
        top_memory: top_processes.clone(),
        drives: vec![],
        top_processes,
    };
    Report::new(&info, &metrics)
}

fn own_memory_mb(sys: &mut System) -> f64 {
    let pid = Pid::from_u32(std::process::id());
    sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    sys.process(pid).map(|p| p.memory() as f64 / 1048576.0).unwrap_or(0.0)
}

fn percentile(sorted: &[Duration], p: f64) -> Duration {
    sorted[((sorted.len() as f64 * p) as usize).min(sorted.len() - 1)]
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (admin, viewer) = ("load-admin-key-0123456789", "load-viewer-key-0123456789");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let app = router(AppState::new(admin, viewer, None)?);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let client = reqwest::Client::builder().pool_max_idle_per_host(AGENTS).build()?;
    let mut sys = System::new()?;
    let mem_start = own_memory_mb(&mut sys);

    // 1. Register all agents.
    let t = Instant::now();
    let mut agents = Vec::new();
    for i in 0..AGENTS {
        let r: RegisterResponse = client
            .post(format!("{base}/api/v1/register"))
            .bearer_auth(admin)
            .json(&serde_json::json!({ "hostname": format!("PC-{i}") }))
            .send()
            .await?
            .json()
            .await?;
        agents.push((r.token, format!("PC-{i}")));
    }
    println!("registered {AGENTS} agents in {:.2?}", t.elapsed());

    // 2. All agents report at the same time.
    let t = Instant::now();
    let tasks: Vec<_> = agents
        .into_iter()
        .map(|(token, host)| {
            let (client, url) = (client.clone(), format!("{base}/api/v1/metrics"));
            tokio::spawn(async move {
                let body = sample_report(host);
                let mut times = Vec::with_capacity(REPORTS_PER_AGENT);
                let mut failures = 0u32;
                for _ in 0..REPORTS_PER_AGENT {
                    let started = Instant::now();
                    match client.post(&url).bearer_auth(&token).json(&body).send().await {
                        Ok(r) if r.status() == 204 => times.push(started.elapsed()),
                        _ => failures += 1,
                    }
                }
                (times, failures)
            })
        })
        .collect();

    let mut all = Vec::new();
    let mut failures = 0;
    for task in tasks {
        let (times, f) = task.await?;
        all.extend(times);
        failures += f;
    }
    let total = t.elapsed();
    all.sort();
    let ok = all.len();
    println!("\n{AGENTS} agents x {REPORTS_PER_AGENT} reports = {} requests, {failures} failed", AGENTS * REPORTS_PER_AGENT);
    println!("total time      : {total:.2?}");
    println!("throughput      : {:.0} reports/s", ok as f64 / total.as_secs_f64());
    println!("latency p50/p99 : {:.2?} / {:.2?}   (max {:.2?})", percentile(&all, 0.5), percentile(&all, 0.99), all[ok - 1]);
    println!("a fleet of {AGENTS} agents at 1 report / 2 s needs only {} reports/s", AGENTS / 2);

    // 3. Reading while data exists.
    let t = Instant::now();
    for _ in 0..20 {
        let list: Vec<serde_json::Value> =
            client.get(format!("{base}/api/v1/hosts")).bearer_auth(viewer).send().await?.json().await?;
        assert_eq!(list.len(), AGENTS);
    }
    println!("GET /hosts ({AGENTS} machines): {:.2?} each", t.elapsed() / 20);

    let mem_end = own_memory_mb(&mut sys);
    println!("memory (client + server in one process): {mem_start:.0} MB -> {mem_end:.0} MB");
    Ok(())
}

use std::{error::Error, process::ExitCode};

use crossterm::event::{Event, EventStream, KeyCode, KeyEventKind, KeyModifiers};
use futures::StreamExt;
use ratatui::DefaultTerminal;
use tokio::sync::{mpsc, watch};

use rust_monitor::agent_config::AgentSettings;
use rust_monitor::cli::{self, Command, RunOptions, USAGE};
use rust_monitor::headless;
use rust_monitor::logger::Logger;
use rust_monitor::metrics::Metrics;
use rust_monitor::monitor;
use rust_monitor::report::Report;
use rust_monitor::reporter::{self, Reporter, next_status};
use rust_monitor::system_info::SystemInfo;
use rust_monitor::ui::{self, App};

fn main() -> ExitCode {
    let command = match cli::parse(std::env::args().skip(1)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}\n\nTry: rust-monitor --help");
            return ExitCode::from(2);
        }
    };

    let result: Result<(), Box<dyn Error>> = match command {
        Command::Help => {
            println!("{USAGE}");
            Ok(())
        }
        Command::Version => {
            println!("rust-monitor {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Command::Run(opts) => build_runtime().and_then(|rt| rt.block_on(run_agent(opts))),
        Command::ServiceInstall { server, ca_cert } => service_install(server, ca_cert),
        Command::ServiceUninstall => service_uninstall(),
        Command::ServiceRun => service_run(),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn build_runtime() -> Result<tokio::runtime::Runtime, Box<dyn Error>> {
    Ok(tokio::runtime::Builder::new_multi_thread().enable_all().build()?)
}

#[cfg(windows)]
fn service_install(server: String, ca_cert: Option<std::path::PathBuf>) -> Result<(), Box<dyn Error>> {
    rust_monitor::winservice::install(server, ca_cert)
}
#[cfg(windows)]
fn service_uninstall() -> Result<(), Box<dyn Error>> {
    rust_monitor::winservice::uninstall()
}
#[cfg(windows)]
fn service_run() -> Result<(), Box<dyn Error>> {
    Ok(rust_monitor::winservice::run_dispatcher()?)
}

#[cfg(not(windows))]
fn service_install(_: String, _: Option<std::path::PathBuf>) -> Result<(), Box<dyn Error>> {
    Err("Windows services exist only on Windows. On Linux use the systemd unit in deploy/".into())
}
#[cfg(not(windows))]
fn service_uninstall() -> Result<(), Box<dyn Error>> {
    service_install(String::new(), None)
}
#[cfg(not(windows))]
fn service_run() -> Result<(), Box<dyn Error>> {
    service_install(String::new(), None)
}

async fn run_agent(opts: RunOptions) -> Result<(), Box<dyn Error>> {
    let settings = AgentSettings::from_env(opts.interval_secs)?;
    let info = SystemInfo::collect();

    // Registration (if needed) happens first, before the screen is taken over,
    // so any error prints normally.
    let reporter = match settings.reporter_options(&info.hostname) {
        Some(options) => Some(reporter::connect(options).await?),
        None => None,
    };

    if opts.enroll_only {
        if reporter.is_none() {
            return Err("--enroll-only needs RUST_MONITOR_SERVER".into());
        }
        println!("registered. Credentials are saved in {}", settings.credentials_path.display());
        return Ok(());
    }

    let rx = monitor::spawn(settings.interval)?;

    if opts.headless {
        headless::run(&info, rx, reporter, &mut Logger::console(), headless::shutdown_signal()).await;
        return Ok(());
    }

    let mut app = App::new(info);
    app.server_status = reporter.as_ref().map(|r| r.status.borrow().clone());

    let mut terminal = ratatui::init();
    let result = run_dashboard(&mut terminal, app, rx, reporter).await;
    ratatui::restore();
    Ok(result?)
}

async fn run_dashboard(
    terminal: &mut DefaultTerminal,
    mut app: App,
    mut rx: mpsc::Receiver<Metrics>,
    reporter: Option<Reporter>,
) -> std::io::Result<()> {
    let mut events = EventStream::new();
    let (report_tx, mut status_rx): (_, Option<watch::Receiver<String>>) = match reporter {
        Some(r) => (Some(r.tx), Some(r.status)),
        None => (None, None),
    };

    loop {
        terminal.draw(|frame| ui::render(frame, &app))?;

        tokio::select! {
            maybe = rx.recv() => match maybe {
                Some(m) => {
                    if let Some(tx) = &report_tx {
                        // try_send never waits: if the queue is full, drop this sample.
                        let _ = tx.try_send(Report::new(&app.info, &m));
                    }
                    app.update(m);
                }
                None => return Ok(()),
            },
            Some(text) = next_status(&mut status_rx) => {
                app.server_status = Some(text);
            }
            Some(Ok(event)) = events.next() => {
                if let Event::Key(key) = event
                    && key.kind == KeyEventKind::Press
                {
                    let ctrl_c = key.modifiers.contains(KeyModifiers::CONTROL)
                        && key.code == KeyCode::Char('c');
                    if ctrl_c || matches!(key.code, KeyCode::Char('q') | KeyCode::Esc) {
                        return Ok(());
                    }
                }
            }
        }
    }
}

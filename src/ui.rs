use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, Gauge, Paragraph, Row, Sparkline, Table},
};

use crate::metrics::{Metrics, human_bytes};
use crate::system_info::SystemInfo;

const HISTORY_LEN: usize = 120;

/// Everything the screen needs. `render` only *reads* it (`&App`).
pub struct App {
    pub info: SystemInfo,
    pub latest: Option<Metrics>,
    pub cpu_history: Vec<u64>,
    /// Text from the reporter task, e.g. "server: ok". None = not sending.
    pub server_status: Option<String>,
}

impl App {
    pub fn new(info: SystemInfo) -> Self {
        App { info, latest: None, cpu_history: Vec::new(), server_status: None }
    }

    /// Takes ownership of `m` (moves it in) and stores it.
    pub fn update(&mut self, m: Metrics) {
        self.cpu_history.push(m.cpu_percent.round() as u64);
        if self.cpu_history.len() > HISTORY_LEN {
            self.cpu_history.remove(0); // drop the oldest sample
        }
        self.latest = Some(m);
    }
}

fn gauge_color(percent: f64) -> Color {
    match percent {
        p if p >= 90.0 => Color::Red,
        p if p >= 70.0 => Color::Yellow,
        _ => Color::Green,
    }
}

fn percent_gauge<'a>(title: &'a str, ratio: f64, label: String) -> Gauge<'a> {
    let ratio = ratio.clamp(0.0, 1.0);
    Gauge::default()
        .block(Block::default().borders(Borders::ALL).title(title))
        .gauge_style(Style::default().fg(gauge_color(ratio * 100.0)))
        .ratio(ratio)
        .label(label)
}

fn footer_text(app: &App) -> String {
    match &app.server_status {
        Some(s) => format!("q / Esc / Ctrl+C = quit | {s}"),
        None => "q / Esc / Ctrl+C = quit | local only".to_string(),
    }
}

pub fn render(frame: &mut Frame, app: &App) {
    let [header, gauges, net, procs, footer] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Length(5),
        Constraint::Min(5),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    let [cpu_area, mem_area, disk_area] = Layout::horizontal([Constraint::Ratio(1, 3); 3]).areas(gauges);

    let i = &app.info;
    frame.render_widget(
        Paragraph::new(Line::from(format!(
            "{} | {} {} | kernel {} | {} | up {}",
            i.hostname, i.os_name, i.os_version, i.kernel_version, i.cpu_arch, i.uptime_human()
        )))
        .block(Block::default().borders(Borders::ALL).title(" Rust Monitor ")),
        header,
    );

    let Some(m) = &app.latest else {
        frame.render_widget(Paragraph::new("Collecting first sample..."), gauges);
        frame.render_widget(Paragraph::new(footer_text(app)), footer);
        return;
    };

    let ratio = |used: u64, total: u64| if total == 0 { 0.0 } else { used as f64 / total as f64 };

    frame.render_widget(
        percent_gauge(
            " CPU ",
            m.cpu_percent as f64 / 100.0,
            format!("{:.1}% ({} cores)", m.cpu_percent, m.logical_cores),
        ),
        cpu_area,
    );
    frame.render_widget(
        percent_gauge(
            " Memory ",
            ratio(m.mem_used, m.mem_total),
            format!("{} / {}", human_bytes(m.mem_used), human_bytes(m.mem_total)),
        ),
        mem_area,
    );
    frame.render_widget(
        percent_gauge(
            " Disk ",
            ratio(m.disk_used, m.disk_total),
            format!("{} / {}", human_bytes(m.disk_used), human_bytes(m.disk_total)),
        ),
        disk_area,
    );

    let title = format!(
        " Network  down {}/s  up {}/s | CPU history ",
        human_bytes(m.net_rx_per_sec as u64),
        human_bytes(m.net_tx_per_sec as u64)
    );
    frame.render_widget(
        Sparkline::default()
            .block(Block::default().borders(Borders::ALL).title(title))
            .max(100)
            .data(&app.cpu_history),
        net,
    );

    let rows = m.top_processes.iter().map(|p| {
        Row::new(vec![
            p.label(),
            p.pid.to_string(),
            format!("{:.1}%", p.cpu_percent),
            human_bytes(p.memory),
        ])
    });
    let table = Table::new(
        rows,
        [
            Constraint::Min(20),
            Constraint::Length(8),
            Constraint::Length(8),
            Constraint::Length(12),
        ],
    )
    .header(Row::new(["Program", "PID", "CPU", "Memory"]).style(Style::default().add_modifier(Modifier::BOLD)))
    .block(Block::default().borders(Borders::ALL).title(" Top programs by CPU "));
    frame.render_widget(table, procs);

    frame.render_widget(Paragraph::new(footer_text(app)), footer);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::ProcessInfo;
    use ratatui::{Terminal, backend::TestBackend};

    fn screen_text(app: &App) -> String {
        // TestBackend = an in-memory screen, so we can test without a real terminal.
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        terminal.draw(|f| render(f, app)).unwrap();
        terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect()
    }

    fn sample_info() -> SystemInfo {
        SystemInfo {
            hostname: "TEST-HOST".into(),
            os_name: "TestOS".into(),
            os_version: "1".into(),
            kernel_version: "2".into(),
            cpu_arch: "x86_64".into(),
            uptime_secs: 3600,
        }
    }

    #[test]
    fn shows_placeholder_before_first_sample() {
        let app = App::new(sample_info());
        let text = screen_text(&app);
        assert!(text.contains("TEST-HOST"));
        assert!(text.contains("Collecting first sample"));
    }

    #[test]
    fn shows_metrics_and_processes() {
        let mut app = App::new(sample_info());
        app.update(Metrics {
            cpu_percent: 24.6,
            logical_cores: 8,
            mem_used: 8 << 30,
            mem_total: 16 << 30,
            disk_used: 310 << 30,
            disk_total: 500 << 30,
            net_rx_per_sec: 2.4 * 1048576.0,
            net_tx_per_sec: 0.0,
            top_processes: vec![ProcessInfo { pid: 8420, name: "chrome.exe".into(), cpu_percent: 12.4, memory: 1 << 30, count: 14 }],
            top_memory: vec![],
            drives: vec![],
        });
        let text = screen_text(&app);
        for needle in ["24.6%", "8 cores", "chrome.exe", "8420", "2.4 MB/s"] {
            assert!(text.contains(needle), "missing {needle:?}");
        }
    }

    #[test]
    fn history_is_capped() {
        let mut app = App::new(sample_info());
        for _ in 0..(HISTORY_LEN + 50) {
            app.update(Metrics {
                cpu_percent: 1.0,
                logical_cores: 1,
                mem_used: 0,
                mem_total: 0,
                disk_used: 0,
                disk_total: 0,
                net_rx_per_sec: 0.0,
                net_tx_per_sec: 0.0,
                top_processes: vec![],
            top_memory: vec![],
            drives: vec![],
            });
        }
        assert_eq!(app.cpu_history.len(), HISTORY_LEN);
    }
}

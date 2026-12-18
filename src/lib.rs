//! Shared code for the agent (`src/main.rs`) and the server (`src/bin/rust-monitor-server.rs`).
//! Both programs use the same `Report` type, so they can never disagree about the JSON shape.

pub mod agent_config;
pub mod app;
pub mod alerts;
pub mod auth;
pub mod cli;
pub mod cleanup;
pub mod closer;
pub mod config;
pub mod diskscan;
pub mod finder;
pub mod restore;
pub mod workspace;
pub mod headless;
pub mod history;
pub mod local;
pub mod local_api;
pub mod logger;
pub mod metrics;
pub mod monitor;
pub mod notify;
pub mod report;
pub mod reporter;
pub mod server;
pub mod server_cli;
pub mod settings;
pub mod startup;
pub mod system_info;
pub mod throttle;
pub mod tray;
pub mod tls;
pub mod update;
pub mod ui;

#[cfg(windows)]
pub mod window;

#[cfg(windows)]
pub mod winservice;

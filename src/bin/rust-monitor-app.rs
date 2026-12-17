//! Double-click this: it starts the hidden monitor (if needed) and opens the dashboard.
//! `windows_subsystem = "windows"` = no black console window.
#![cfg_attr(windows, windows_subsystem = "windows")]

use rust_monitor::{app, local};

fn main() {
    let result = std::env::current_exe()
        .map_err(|e| e.to_string())
        .and_then(|exe| app::run(&local::dir(), &exe, || {
            app::ask_yes_no("Start Rust Monitor automatically when you log in?\n\nIt runs hidden and shows a pop-up when your PC has a problem. You can turn this off later.")
        }));
    if let Err(e) = result {
        app::message(&format!("Rust Monitor could not open.\n\n{e}"));
        std::process::exit(1);
    }
}

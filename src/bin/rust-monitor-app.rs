//! Double-click this: it starts the hidden monitor (if needed) and shows the dashboard in its own window.
//! `windows_subsystem = "windows"` = no black console window.
#![cfg_attr(windows, windows_subsystem = "windows")]

use rust_monitor::{app, local};

fn main() {
    // One window only: a second start just brings the first window to the front.
    #[cfg(windows)]
    let _only_one = match rust_monitor::window::single_instance() {
        Some(guard) => guard,
        None => {
            rust_monitor::window::focus_existing();
            return;
        }
    };

    let dir = local::dir();
    let result = std::env::current_exe().map_err(|e| e.to_string()).and_then(|exe| {
        app::run(&dir, &exe, || {
            app::ask_yes_no(
                "Start Rust Monitor automatically when you log in?\n\nIt runs hidden and shows a pop-up when your PC has a problem. You can turn this off later.",
            )
        })
    });
    let url = match result {
        Ok(url) => url,
        Err(e) => {
            app::message(&format!("Rust Monitor could not open.\n\n{e}"));
            std::process::exit(1);
        }
    };

    #[cfg(windows)]
    {
        let addr = local::address().expect("checked by app::run");
        if let Err(why) = rust_monitor::window::show(&url, addr, &dir) {
            // No window possible (WebView2 missing?): use the normal browser instead.
            local::open_url(&url);
            app::message(&format!("The app window could not open, so the dashboard was opened in your browser.\n\nReason: {why}"));
        }
    }
    #[cfg(not(windows))]
    local::open_url(&url);
}

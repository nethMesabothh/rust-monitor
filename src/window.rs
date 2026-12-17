//! The app window (Windows): shows the dashboard in a native window through the system WebView2,
//! and makes sure only one such window exists.

use std::{net::SocketAddr, path::Path};

use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    platform::{run_return::EventLoopExtRunReturn, windows::IconExtWindows},
    window::{Icon, WindowBuilder},
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE},
    System::Threading::CreateMutexW,
    UI::WindowsAndMessaging::{FindWindowW, IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow},
};
use wry::{NewWindowResponse, WebContext, WebViewBuilder};

use crate::app::{self, TITLE};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Held for as long as this app runs; Windows releases it when the process ends.
pub struct Guard(#[allow(dead_code)] HANDLE);

/// `Some` for the first app, `None` when another one is already running.
pub fn single_instance() -> Option<Guard> {
    let name = wide("Local\\RustMonitorAppWindow");
    // SAFETY: `name` is NUL-terminated and lives past the call; no security attributes are passed.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    // SAFETY: reads the thread's last error right after the call above.
    let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if handle.is_null() || already { None } else { Some(Guard(handle)) }
}

/// Brings the window of the first app to the front (also un-minimizes it).
pub fn focus_existing() {
    let title = wide(TITLE);
    // SAFETY: `title` is NUL-terminated; the window handle is only used if it is non-null.
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if !hwnd.is_null() {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
    }
}

/// Opens the window and returns when it is closed. An `Err` means the window could not be
/// created (for example WebView2 is missing): the caller falls back to the browser.
pub fn show(url: &str, addr: SocketAddr, data_dir: &Path) -> Result<(), String> {
    if std::env::var_os("RUST_MONITOR_NO_WINDOW").is_some_and(|v| !v.is_empty()) {
        return Err("switched off with RUST_MONITOR_NO_WINDOW".into()); // also used to test the fallback
    }
    let mut event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title(TITLE)
        .with_inner_size(LogicalSize::new(1100.0, 780.0))
        .with_min_inner_size(LogicalSize::new(640.0, 480.0))
        .with_window_icon(Icon::from_resource(1, None).ok()) // the icon built into the exe
        .build(&event_loop)
        .map_err(|e| format!("cannot create the window: {e}"))?;

    // The browser profile lives with our data, not next to the exe (that folder may be read-only).
    let mut context = WebContext::new(Some(data_dir.join("webview")));
    let _webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(url)
        .with_devtools(cfg!(debug_assertions))
        .with_navigation_handler(move |next| app::is_own_address(&next, addr))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_download_started_handler(|_, _| false)
        .build(&window)
        .map_err(|e| format!("cannot start the web view (WebView2): {e}"))?;

    event_loop.run_return(|event, _, flow| {
        *flow = ControlFlow::Wait;
        if let Event::WindowEvent { event: WindowEvent::CloseRequested, .. } = event {
            *flow = ControlFlow::Exit;
        }
    });
    Ok(())
}

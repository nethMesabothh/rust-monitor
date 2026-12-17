//! The tray icon (the small icon near the clock). Windows only; elsewhere there is no tray and
//! the server just runs without one.
//!
//! Left click: open the dashboard. Right click: menu with "Open" and "Quit".
//! The tooltip shows CPU, memory and alerts and is refreshed every few seconds.
//!
//! "Quit" (and `--stop`) end the server the safe way: history is saved and the icon is removed.

use std::path::{Path, PathBuf};

/// Windows cuts a tooltip at 127 characters.
const MAX_TIP_UNITS: usize = 127;

/// "Rust Monitor: CPU 12%, memory 55%, 2 alerts". `numbers` = (cpu %, memory %) of this PC, if known yet.
pub fn tooltip(numbers: Option<(f32, f64)>, alerts: usize) -> String {
    let mut text = match numbers {
        Some((cpu, mem)) if cpu.is_finite() && mem.is_finite() => format!("Rust Monitor: CPU {cpu:.0}%, memory {mem:.0}%"),
        _ => "Rust Monitor: starting...".to_string(),
    };
    match alerts {
        0 => {}
        1 => text.push_str(", 1 alert"),
        n => text.push_str(&format!(", {n} alerts")),
    }
    // Cut by UTF-16 units (what Windows counts) without splitting a character.
    let mut units = 0;
    text.chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= MAX_TIP_UNITS
        })
        .collect()
}

/// Where the app writes its own path, so the tray can start it ("Open").
pub fn app_path_file(dir: &Path) -> PathBuf {
    dir.join("app-path")
}

/// The app program to start for "Open", if it is known and still there.
pub fn read_app_path(dir: &Path) -> Option<PathBuf> {
    let path = PathBuf::from(std::fs::read_to_string(app_path_file(dir)).ok()?.trim());
    path.is_file().then_some(path)
}

#[cfg(windows)]
mod imp {
    use std::{
        cell::RefCell,
        sync::mpsc,
        thread::JoinHandle,
        time::Duration,
    };

    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW},
            WindowsAndMessaging::{
                AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW,
                FindWindowExW, GetCursorPos, GetMessageW, GetSystemMetrics, GetWindowThreadProcessId, IDI_APPLICATION,
                IMAGE_ICON, KillTimer, LR_DEFAULTCOLOR, LoadIconW, LoadImageW, MF_SEPARATOR, MF_STRING, MSG, PostMessageW,
                PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON, SetForegroundWindow,
                SetTimer, TPM_BOTTOMALIGN, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP, WM_CLOSE, WM_COMMAND,
                WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
                HICON,
            },
        },
    };

    const CLASS_NAME: &str = "RustMonitorTray";
    /// The message the icon sends to our window.
    const WM_TRAY: u32 = WM_APP + 1;
    const ID_OPEN: usize = 1;
    const ID_QUIT: usize = 2;
    const TIMER_ID: usize = 1;
    const REFRESH_MS: u32 = 3000;
    /// The icon in the exe's resources (the one `build.rs` embeds).
    const ICON_RESOURCE: usize = 1;

    pub struct Config {
        /// The text of the tooltip. Called every few seconds on the tray thread.
        pub status: Box<dyn Fn() -> String + Send>,
        /// "Open dashboard" (menu or left click).
        pub open: Box<dyn Fn() + Send>,
        /// "Quit": the owner shuts the server down.
        pub quit: Box<dyn Fn() + Send>,
    }

    struct Context {
        config: Config,
        icon: HICON,
        /// Windows sends this after Explorer restarts (all tray icons are lost then).
        taskbar_created: u32,
        quit_sent: bool,
    }

    thread_local! {
        // Only the tray thread touches this (the window procedure runs on that thread).
        static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
    }

    pub struct Tray {
        hwnd: isize,
        thread: Option<JoinHandle<()>>,
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn icon_data(hwnd: HWND, icon: HICON, tip: &str) -> NOTIFYICONDATAW {
        // SAFETY: NOTIFYICONDATAW is plain data; all-zero is a valid empty value.
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = 1;
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        data.uCallbackMessage = WM_TRAY;
        data.hIcon = icon;
        for (slot, unit) in data.szTip.iter_mut().take(127).zip(tip.encode_utf16()) {
            *slot = unit;
        }
        data
    }

    fn add_icon(hwnd: HWND) {
        CONTEXT.with(|c| {
            if let Some(ctx) = c.borrow().as_ref() {
                let data = icon_data(hwnd, ctx.icon, &(ctx.config.status)());
                // SAFETY: `data` is fully initialised and outlives the call.
                unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
            }
        });
    }

    fn update_tip(hwnd: HWND) {
        CONTEXT.with(|c| {
            if let Some(ctx) = c.borrow().as_ref() {
                let data = icon_data(hwnd, ctx.icon, &(ctx.config.status)());
                // SAFETY: as above.
                unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
            }
        });
    }

    fn open() {
        CONTEXT.with(|c| {
            if let Some(ctx) = c.borrow().as_ref() {
                (ctx.config.open)();
            }
        });
    }

    fn show_menu(hwnd: HWND) {
        // SAFETY: plain Win32 menu calls; every handle is created and destroyed here.
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            AppendMenuW(menu, MF_STRING, ID_OPEN, wide("Open Rust Monitor").as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            AppendMenuW(menu, MF_STRING, ID_QUIT, wide("Quit (stops the monitor)").as_ptr());
            let mut at = POINT { x: 0, y: 0 };
            GetCursorPos(&mut at);
            // Windows needs our window in front, or the menu does not close when you click elsewhere.
            SetForegroundWindow(hwnd);
            TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, at.x, at.y, 0, hwnd, std::ptr::null());
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
        }
    }

    unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let taskbar_created = CONTEXT.with(|c| c.borrow().as_ref().map(|x| x.taskbar_created));
        match message {
            WM_TRAY => {
                match (lparam & 0xFFFF) as u32 {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => open(),
                    WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                    _ => {}
                }
                0
            }
            WM_COMMAND => {
                match wparam & 0xFFFF {
                    ID_OPEN => open(),
                    // Quit goes through WM_CLOSE, the same way as `--stop` and a normal shutdown.
                    // SAFETY: posting a message to our own window.
                    ID_QUIT => unsafe {
                        PostMessageW(hwnd, WM_CLOSE, 0, 0);
                    },
                    _ => {}
                }
                0
            }
            WM_TIMER => {
                update_tip(hwnd);
                0
            }
            WM_CLOSE => {
                // Tell the owner exactly once, then close.
                let first = CONTEXT.with(|c| {
                    let mut c = c.borrow_mut();
                    match c.as_mut() {
                        Some(ctx) if !ctx.quit_sent => {
                            ctx.quit_sent = true;
                            (ctx.config.quit)();
                            true
                        }
                        _ => false,
                    }
                });
                let _ = first;
                // SAFETY: destroying our own window.
                unsafe { DestroyWindow(hwnd) };
                0
            }
            WM_DESTROY => {
                CONTEXT.with(|c| {
                    if let Some(ctx) = c.borrow().as_ref() {
                        let data = icon_data(hwnd, ctx.icon, "");
                        // SAFETY: removes our icon so no "ghost" stays in the tray.
                        unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
                    }
                });
                // SAFETY: ends this thread's message loop.
                unsafe {
                    KillTimer(hwnd, TIMER_ID);
                    PostQuitMessage(0);
                }
                0
            }
            m if Some(m) == taskbar_created => {
                add_icon(hwnd); // Explorer restarted: put the icon back
                0
            }
            // SAFETY: default handling of every other message.
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }

    fn load_icon() -> HICON {
        // SAFETY: loads an icon from our own exe, or a stock one when the exe has none (test builds).
        unsafe {
            let module = GetModuleHandleW(std::ptr::null());
            let icon = LoadImageW(
                module,
                ICON_RESOURCE as *const u16,
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_DEFAULTCOLOR,
            );
            if icon.is_null() { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) } else { icon as HICON }
        }
    }

    fn run_thread(config: Config, ready: mpsc::Sender<Result<isize, String>>) {
        // SAFETY: standard window class + hidden window + message loop, all on this thread.
        unsafe {
            let module = GetModuleHandleW(std::ptr::null());
            let class = wide(CLASS_NAME);
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(window_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: module,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
            };
            RegisterClassW(&wc); // 0 when it already exists: harmless
            let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
            CONTEXT.with(|c| {
                *c.borrow_mut() = Some(Context { config, icon: load_icon(), taskbar_created, quit_sent: false });
            });
            // A normal (never shown) top-level window, so `request_quit` can find it by class and process.
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                wide("Rust Monitor tray").as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                module,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                let _ = ready.send(Err("cannot create the tray window".into()));
                return;
            }
            add_icon(hwnd);
            SetTimer(hwnd, TIMER_ID, REFRESH_MS, None);
            let _ = ready.send(Ok(hwnd as isize));

            let mut message: MSG = std::mem::zeroed();
            while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    impl Tray {
        /// Puts the icon in the tray. Fails when there is no desktop (for example a service in session 0).
        pub fn start(config: Config) -> Result<Tray, String> {
            let (ready, wait) = mpsc::channel();
            let thread = std::thread::Builder::new()
                .name("tray".into())
                .spawn(move || run_thread(config, ready))
                .map_err(|e| format!("cannot start the tray thread: {e}"))?;
            match wait.recv_timeout(Duration::from_secs(5)) {
                Ok(Ok(hwnd)) => Ok(Tray { hwnd, thread: Some(thread) }),
                Ok(Err(e)) => Err(e),
                Err(_) => Err("the tray did not start".into()),
            }
        }

        /// Removes the icon and ends the tray thread.
        pub fn close(mut self) {
            // SAFETY: posting a message to our own window; harmless if it is already gone.
            unsafe { PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0) };
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// Asks the tray of ONE process (by its id) to quit, as if "Quit" was chosen.
    /// By process id on purpose: other copies of the monitor on this PC are never touched.
    /// Returns whether such a tray window was found.
    pub fn request_quit(pid: u32) -> bool {
        let class = wide(CLASS_NAME);
        let mut after: HWND = std::ptr::null_mut();
        // SAFETY: walks the top-level windows of this class; only reads their owner and posts WM_CLOSE.
        unsafe {
            loop {
                let hwnd = FindWindowExW(std::ptr::null_mut(), after, class.as_ptr(), std::ptr::null());
                if hwnd.is_null() {
                    return false;
                }
                let mut owner = 0u32;
                GetWindowThreadProcessId(hwnd, &mut owner);
                if owner == pid {
                    return PostMessageW(hwnd, WM_CLOSE, 0, 0) != 0;
                }
                after = hwnd;
            }
        }
    }
}

#[cfg(windows)]
pub use imp::{Config, Tray, request_quit};

/// No tray on this system.
#[cfg(not(windows))]
pub fn request_quit(_pid: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::random_hex;

    #[test]
    fn the_tooltip_says_how_the_pc_is_doing() {
        assert_eq!(tooltip(Some((12.4, 55.5)), 0), "Rust Monitor: CPU 12%, memory 56%");
        assert_eq!(tooltip(Some((99.6, 10.0)), 1), "Rust Monitor: CPU 100%, memory 10%, 1 alert");
        assert_eq!(tooltip(Some((1.0, 2.0)), 3), "Rust Monitor: CPU 1%, memory 2%, 3 alerts");
    }

    #[test]
    fn the_tooltip_copes_with_no_data_and_bad_numbers() {
        assert_eq!(tooltip(None, 0), "Rust Monitor: starting...");
        assert_eq!(tooltip(Some((f32::NAN, 5.0)), 2), "Rust Monitor: starting..., 2 alerts");
        assert_eq!(tooltip(Some((1.0, f64::INFINITY)), 0), "Rust Monitor: starting...");
    }

    #[test]
    fn the_tooltip_never_exceeds_what_windows_shows() {
        let long = tooltip(Some((1.0, 1.0)), usize::MAX);
        assert!(long.encode_utf16().count() <= MAX_TIP_UNITS);
    }

    #[test]
    fn the_app_path_is_used_only_if_it_still_exists() {
        let dir = std::env::temp_dir().join(format!("rm-tray-{}", random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read_app_path(&dir), None, "no file yet");

        std::fs::write(app_path_file(&dir), dir.join("gone.exe").display().to_string()).unwrap();
        assert_eq!(read_app_path(&dir), None, "the program was moved or deleted");

        let app = dir.join("Rust Monitor.exe");
        std::fs::write(&app, b"x").unwrap();
        std::fs::write(app_path_file(&dir), format!("{}\n", app.display())).unwrap();
        assert_eq!(read_app_path(&dir), Some(app));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn asking_for_the_tray_of_a_process_without_one_finds_nothing() {
        assert!(!request_quit(u32::MAX));
        assert!(!request_quit(std::process::id()), "this test process has no tray");
    }
}

//! The "click the icon" program: starts the hidden monitor if needed, then opens the dashboard.
//! It has no console window, so every problem is shown in a message box instead of a terminal.

use std::{
    fs, io,
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};

use crate::local;

pub const TITLE: &str = "Rust Monitor";
/// How long to wait for the background monitor to start answering.
const START_TIMEOUT: Duration = Duration::from_secs(20);
/// How long to wait for our own pid file once the port answers.
const OURS_TIMEOUT: Duration = Duration::from_secs(3);

#[cfg(windows)]
const SERVER_EXE: &str = "rust-monitor-server.exe";
#[cfg(not(windows))]
const SERVER_EXE: &str = "rust-monitor-server";

/// The monitor program must sit in the same folder as this app (the download has both).
pub fn find_server_exe(app_exe: &Path) -> Result<PathBuf, String> {
    let folder = app_exe.parent().ok_or("cannot find the folder of this program")?;
    let server = folder.join(SERVER_EXE);
    if server.is_file() {
        Ok(server)
    } else {
        Err(format!("{SERVER_EXE} is missing. Keep it in the same folder as this program:\n{}", folder.display()))
    }
}

fn choice_path(dir: &Path) -> PathBuf {
    dir.join("start-at-login-choice")
}

/// What you answered the first time: `Some(true)` = yes, `Some(false)` = no, `None` = never asked.
pub fn read_choice(dir: &Path) -> Option<bool> {
    match fs::read_to_string(choice_path(dir)).ok()?.trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None, // unknown content: just ask again
    }
}

pub fn write_choice(dir: &Path, yes: bool) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    fs::write(choice_path(dir), if yes { "yes" } else { "no" })
}

/// The port answers, but is it OUR monitor? Another program may be using the port: our monitor then
/// cannot start, and we must not open its page. Our monitor writes its pid file right after it has the port.
fn ours_is_running(dir: &Path, addr: SocketAddr) -> Result<(), String> {
    let started = std::time::Instant::now();
    while started.elapsed() < OURS_TIMEOUT {
        if local::running_pid(dir).is_some() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(format!(
        "another program is already using {addr}, so the monitor could not start.\n\n\
         Close that program, or choose another port by setting RUST_MONITOR_BIND (for example 127.0.0.1:8081).\n\n\
         Log: {}",
        local::log_path(dir).display()
    ))
}

/// May the app window show this address? Only our own monitor (127.0.0.1 and its port):
/// the window must never become a browser for other sites.
pub fn is_own_address(url: &str, addr: SocketAddr) -> bool {
    let origin = format!("http://{}:{}", addr.ip(), addr.port());
    match url.strip_prefix(&origin) {
        // The next character must end the "host:port" part. Otherwise
        // "http://127.0.0.1:8080@evil.com/" or "http://127.0.0.1:80801/" would pass.
        Some(rest) => rest.is_empty() || rest.starts_with(['/', '?', '#']),
        None => false,
    }
}

/// The whole job of the app, up to the window: makes sure the monitor runs and returns the
/// dashboard link. `ask` shows the first-run question and returns the answer.
pub fn run(dir: &Path, app_exe: &Path, ask: impl FnOnce() -> bool) -> Result<String, String> {
    let server = find_server_exe(app_exe)?;
    let addr = local::address()?;

    // Ask once. If start-at-login is already set up (for example from the command line), do not ask.
    let mut installed = false;
    if read_choice(dir).is_none() {
        let yes = local::autostart_installed() || ask();
        write_choice(dir, yes).map_err(|e| format!("cannot save your answer: {e}"))?;
        if yes && !local::autostart_installed() {
            local::install_autostart_exe(dir, &server)?; // also starts it now
            installed = true;
        }
    }

    if !installed && local::running_pid(dir).is_none() {
        local::spawn_background(&server, dir).map_err(|e| format!("cannot start the monitor: {e}"))?;
    }
    if !local::wait_until_up(addr, START_TIMEOUT) {
        return Err(format!("the monitor did not start. Look at the log:\n{}", local::log_path(dir).display()));
    }
    ours_is_running(dir, addr)?;

    // The tray icon of the monitor uses this to start the app ("Open"). Best effort.
    let _ = fs::write(crate::tray::app_path_file(dir), app_exe.display().to_string());

    let token = local::load_or_create_token(dir).map_err(|e| format!("cannot read the login token: {e}"))?;
    Ok(local::dashboard_url(addr, &token))
}

// ------------------------------------------------------------------ message boxes

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Shows a message box (Windows) or prints to stderr (elsewhere).
pub fn message(text: &str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW};
        let (text, title) = (wide(text), wide(TITLE));
        // SAFETY: both buffers are NUL-terminated and live until the call returns.
        unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONINFORMATION) };
    }
    #[cfg(not(windows))]
    eprintln!("{TITLE}: {text}");
}

/// A Yes/No question. Without a window system it answers "no".
pub fn ask_yes_no(text: &str) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONQUESTION, MB_YESNO, MessageBoxW};
        let (text, title) = (wide(text), wide(TITLE));
        // SAFETY: as above.
        let answer = unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_YESNO | MB_ICONQUESTION) };
        answer == IDYES
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::random_hex;

    fn temp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("rm-app-{}", random_hex(6)));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_server_program_is_found_next_to_the_app() {
        let d = temp();
        let app = d.join("app.exe");
        let err = find_server_exe(&app).unwrap_err();
        assert!(err.contains(SERVER_EXE) && err.contains("same folder"), "{err}");

        fs::write(d.join(SERVER_EXE), b"x").unwrap();
        assert_eq!(find_server_exe(&app).unwrap(), d.join(SERVER_EXE));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_first_run_answer_is_remembered() {
        let d = temp();
        assert_eq!(read_choice(&d), None, "never asked");
        write_choice(&d, true).unwrap();
        assert_eq!(read_choice(&d), Some(true));
        write_choice(&d, false).unwrap();
        assert_eq!(read_choice(&d), Some(false));
        fs::write(choice_path(&d), "garbage").unwrap();
        assert_eq!(read_choice(&d), None, "unknown content means ask again");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_window_only_shows_our_own_address() {
        let addr: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        for ok in [
            "http://127.0.0.1:8080",
            "http://127.0.0.1:8080/",
            "http://127.0.0.1:8080/#token=abc",
            "http://127.0.0.1:8080/api/v1/hosts?x=1",
        ] {
            assert!(is_own_address(ok, addr), "{ok}");
        }
        for bad in [
            "https://example.com/",
            "http://127.0.0.1:8081/",
            "http://127.0.0.1:80801/",
            "http://127.0.0.1:8080@evil.com/",
            "http://127.0.0.1:8080.evil.com/",
            "http://localhost:8080/",
            "https://127.0.0.1:8080/",
            "file:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "about:blank",
            "",
        ] {
            assert!(!is_own_address(bad, addr), "{bad}");
        }
    }

    #[test]
    fn a_port_used_by_another_program_is_reported_not_shown() {
        let d = temp();
        let stranger = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); // answers like any server would
        let addr = stranger.local_addr().unwrap();
        let started = std::time::Instant::now();
        let err = ours_is_running(&d, addr).unwrap_err();
        assert!(err.contains("another program") && err.contains("RUST_MONITOR_BIND"), "{err}");
        assert!(err.contains(&addr.to_string()));
        assert!(started.elapsed() >= OURS_TIMEOUT, "it waited for our own pid file first");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_missing_server_program_stops_before_asking_anything() {
        let d = temp();
        let mut asked = false;
        let result = run(&d, &d.join("app.exe"), || {
            asked = true;
            true
        });
        assert!(result.is_err());
        assert!(!asked, "no question when nothing can start");
        fs::remove_dir_all(d).unwrap();
    }
}

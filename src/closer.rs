//! "Close a program" for PERSONAL mode. You press the button; the monitor never closes anything by itself.
//!
//! Safety rules, checked again on every call (the page is never trusted):
//! - only programs of YOUR account; Windows programs, other users' programs and Rust Monitor itself are refused;
//! - a program whose file cannot be found is refused too (we cannot prove it is yours);
//! - gentle first: the program is asked to close its windows, so it can offer to save.
//!   "Force" (a second, separate press) ends it.

use std::path::Path;

use serde::Serialize;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// What happened. All numbers are counts of programs (processes), not of names.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct Outcome {
    /// Programs with that name that are running right now.
    pub matched: usize,
    /// Of those, how many were left alone (protected).
    pub protected: usize,
    /// Gentle close: how many windows (Windows) or programs (other systems) were asked to close.
    pub asked: usize,
    /// Force close: how many programs were ended.
    pub ended: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CloseError {
    /// The name is empty or looks like a path.
    BadName,
    /// Nothing with that name is running.
    NotRunning,
    /// Every program with that name is protected; the text says why.
    Protected(&'static str),
    /// The list of running programs could not be read.
    Unavailable,
}

/// Names that are never closed from the page, on top of the "inside the Windows folder" rule.
const PROTECTED_NAMES: &[&str] = &[
    "system", "system idle process", "registry", "memory compression", "smss", "csrss", "wininit", "winlogon",
    "services", "lsass", "svchost", "dwm", "explorer", "fontdrvhost", "sihost", "taskhostw", "ctfmon",
    "runtimebroker", "audiodg", "spoolsv", "msmpeng", "securityhealthservice", "searchhost",
    "startmenuexperiencehost", "shellexperiencehost", "textinputhost", "wudfhost", "lsm", "init", "systemd",
    // Rust Monitor itself (the window, the hidden monitor, the agent)
    "rust monitor", "rust-monitor", "rust-monitor-server", "rust-monitor-app",
];

fn base_name(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    lower.strip_suffix(".exe").map(str::to_string).unwrap_or(lower)
}

/// Why a program must not be closed, or `None` when it may be. Pure, so it is easy to test.
pub fn protected_reason(
    name: &str,
    pid: u32,
    exe: Option<&Path>,
    mine: bool,
    own_pid: u32,
    windows_dir: Option<&Path>,
) -> Option<&'static str> {
    if pid == own_pid {
        return Some("this is Rust Monitor itself");
    }
    let base = base_name(name);
    if PROTECTED_NAMES.contains(&base.as_str()) {
        return Some("this is a Windows or Rust Monitor program");
    }
    if !mine {
        return Some("this program belongs to another user");
    }
    let Some(exe) = exe else {
        return Some("its file cannot be found, so it cannot be checked");
    };
    if let Some(dir) = windows_dir {
        let (e, d) = (exe.to_string_lossy().to_ascii_lowercase(), dir.to_string_lossy().to_ascii_lowercase());
        if e.starts_with(&d) {
            return Some("this is a Windows program");
        }
    }
    None
}

fn windows_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("SystemRoot").or_else(|| std::env::var_os("windir")).map(Into::into)
}

/// Asks the programs called `name` to close. `force` ends them instead.
pub fn close(name: &str, force: bool) -> Result<Outcome, CloseError> {
    let name = name.trim();
    if name.is_empty() || name.len() > 260 || name.contains(['/', '\\', ':']) {
        return Err(CloseError::BadName);
    }

    let mut sys = System::new().map_err(|_| CloseError::Unavailable)?;
    let kind = ProcessRefreshKind::nothing().with_user(UpdateKind::OnlyIfNotSet).with_exe(UpdateKind::OnlyIfNotSet);
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);

    let own_pid = std::process::id();
    let me = sys.process(Pid::from_u32(own_pid)).and_then(|p| p.user_id().cloned());
    let win = windows_dir();

    let mut outcome = Outcome::default();
    let mut allowed: Vec<&sysinfo::Process> = Vec::new();
    let mut reason = None;
    for p in sys.processes().values() {
        if !p.name().to_string_lossy().eq_ignore_ascii_case(name) {
            continue;
        }
        outcome.matched += 1;
        let mine = me.is_some() && p.user_id() == me.as_ref();
        match protected_reason(&p.name().to_string_lossy(), p.pid().as_u32(), p.exe(), mine, own_pid, win.as_deref()) {
            Some(why) => {
                outcome.protected += 1;
                reason = Some(why);
            }
            None => allowed.push(p),
        }
    }
    if outcome.matched == 0 {
        return Err(CloseError::NotRunning);
    }
    if allowed.is_empty() {
        return Err(CloseError::Protected(reason.unwrap_or("this program is protected")));
    }

    if force {
        for p in &allowed {
            if p.kill() {
                outcome.ended += 1;
            }
        }
    } else {
        outcome.asked = ask_to_close(&allowed);
    }
    Ok(outcome)
}

/// Windows: post WM_CLOSE to the visible windows of these programs (the same as pressing the X).
/// A program without a window (a background program) gets nothing: the page then offers "Force close".
#[cfg(windows)]
fn ask_to_close(procs: &[&sysinfo::Process]) -> usize {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
    };

    struct Search {
        pids: Vec<u32>,
        asked: usize,
    }
    unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> i32 {
        // SAFETY: `lparam` is the `&mut Search` passed below and lives for the whole EnumWindows call.
        let search = unsafe { &mut *(lparam as *mut Search) };
        let mut owner = 0u32;
        // SAFETY: plain reads of the window's owner and visibility; PostMessageW only queues a message.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut owner);
            if search.pids.contains(&owner) && IsWindowVisible(hwnd) != 0 && PostMessageW(hwnd, WM_CLOSE, 0, 0) != 0 {
                search.asked += 1;
            }
        }
        1 // keep going
    }

    let mut search = Search { pids: procs.iter().map(|p| p.pid().as_u32()).collect(), asked: 0 };
    // SAFETY: the callback only touches `search`, which outlives the call.
    unsafe { EnumWindows(Some(each), &mut search as *mut Search as LPARAM) };
    search.asked
}

/// Other systems: SIGTERM is the polite "please quit".
#[cfg(not(windows))]
fn ask_to_close(procs: &[&sysinfo::Process]) -> usize {
    procs.iter().filter(|p| p.kill_with(sysinfo::Signal::Term).unwrap_or(false)).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::random_hex;
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    #[test]
    fn protected_reasons() {
        let win = PathBuf::from(r"C:\Windows");
        let ok = PathBuf::from(r"C:\Users\me\AppData\Local\app\app.exe");
        let sys32 = PathBuf::from(r"C:\Windows\System32\notepad.exe");
        let check = |name: &str, pid, exe: Option<&Path>, mine| protected_reason(name, pid, exe, mine, 999, Some(&win));
        assert_eq!(check("chrome.exe", 5, Some(&ok), true), None);
        assert!(check("chrome.exe", 999, Some(&ok), true).unwrap().contains("itself"), "own pid");
        assert!(check("svchost.exe", 5, Some(&ok), true).is_some(), "protected name");
        assert!(check("Explorer.EXE", 5, Some(&ok), true).is_some(), "case does not matter");
        assert!(check("rust-monitor-server.exe", 5, Some(&ok), true).is_some(), "the monitor");
        assert!(check("Rust Monitor.exe", 5, Some(&ok), true).is_some(), "the window");
        assert!(check("chrome.exe", 5, Some(&ok), false).unwrap().contains("another user"));
        assert!(check("chrome.exe", 5, None, true).unwrap().contains("cannot be found"));
        assert!(check("notepad.exe", 5, Some(&sys32), true).unwrap().contains("Windows program"));
        assert!(check("c.exe", 5, Some(&PathBuf::from(r"c:\WINDOWS\x.exe")), true).is_some(), "path case");
    }

    #[test]
    fn bad_names_and_missing_programs() {
        for bad in ["", "   ", r"C:\Windows\notepad.exe", "../x", "a/b"] {
            assert_eq!(close(bad, false), Err(CloseError::BadName), "{bad:?}");
        }
        assert_eq!(close(&format!("no-such-{}.exe", random_hex(6)), false), Err(CloseError::NotRunning));
    }

    #[test]
    fn this_test_program_is_never_closed() {
        let me = std::env::current_exe().unwrap();
        let name = me.file_name().unwrap().to_string_lossy().to_string();
        // On Linux the name is cut to 15 characters; only run the check where the full name matches.
        if name.len() <= 15 || cfg!(windows) {
            assert!(matches!(close(&name, true), Err(CloseError::Protected(_))));
        }
    }

    /// A harmless program we start ourselves: a copy of a sleeping tool in a temp folder, so it is not a
    /// "Windows program" and has a short unique name.
    fn start_dummy() -> (Child, String, PathBuf) {
        let dir = std::env::temp_dir().join(format!("rm-closer-{}", random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let name = format!("rmz{}{}", random_hex(4), if cfg!(windows) { ".exe" } else { "" });
        let target = dir.join(&name);
        let (source, args): (PathBuf, Vec<&str>) = if cfg!(windows) {
            (PathBuf::from(r"C:\Windows\System32\ping.exe"), vec!["-n", "60", "127.0.0.1"])
        } else {
            (PathBuf::from("/bin/sleep"), vec!["60"])
        };
        std::fs::copy(source, &target).unwrap();
        let child = Command::new(&target).args(args).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        (child, name, dir)
    }

    fn wait_until_listed(name: &str) {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if is_running(name) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the dummy program never showed up");
    }

    fn is_running(name: &str) -> bool {
        let mut sys = System::new().unwrap();
        sys.refresh_processes(ProcessesToUpdate::All, true);
        sys.processes().values().any(|p| p.name().to_string_lossy().eq_ignore_ascii_case(name))
    }

    #[test]
    fn a_program_we_started_can_be_asked_and_then_forced_to_close() {
        let (mut child, name, dir) = start_dummy();
        wait_until_listed(&name);

        // gentle: allowed and counted; (a program without a window may stay: that is what "force" is for)
        let gentle = close(&name, false).expect("gentle close is allowed for our own program");
        assert_eq!(gentle.matched, 1);
        assert_eq!(gentle.protected, 0);
        assert_eq!(gentle.ended, 0, "gentle never ends anything by force");

        // force: ends it (if gentle already ended it on this system, the program is simply gone)
        // (on Linux the gentle request ends it; give that a moment before deciding)
        let end = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < end && child.try_wait().unwrap().is_none() {
            std::thread::sleep(Duration::from_millis(50));
        }
        if child.try_wait().unwrap().is_none() {
            let forced = close(&name, true).expect("force close is allowed for our own program");
            assert_eq!(forced.ended, 1);
        }
        child.wait().unwrap();
        assert!(!is_running(&name), "it is gone");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

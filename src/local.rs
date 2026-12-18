//! Everything "personal PC" mode needs around the server: where its files live, the saved
//! viewer token, running hidden in the background, stopping it, and starting it at login.

use std::{
    fs,
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use sysinfo::{Pid, ProcessesToUpdate, System};

use crate::{
    auth::random_hex,
    config::{data_dir, env_nonempty, write_private},
    server::MIN_KEY_LEN,
};

/// The name used for the start-at-login entry.
pub const AUTOSTART_NAME: &str = "RustMonitor";
const PROGRAM_NAME: &str = "rust-monitor-server";
const LOG_MAX_BYTES: u64 = 1_000_000;

/// Folder for everything of local mode. `RUST_MONITOR_LOCAL_DIR` overrides it (used by tests).
pub fn dir() -> PathBuf {
    std::env::var_os("RUST_MONITOR_LOCAL_DIR").map(PathBuf::from).unwrap_or_else(|| data_dir("local"))
}

pub fn settings_path(dir: &Path) -> PathBuf {
    dir.join("settings.json")
}
pub fn workspace_dir(dir: &Path) -> PathBuf {
    dir.join("workspace")
}
pub fn history_path(dir: &Path) -> PathBuf {
    dir.join("history.json")
}
fn token_path(dir: &Path) -> PathBuf {
    dir.join("viewer-token")
}
fn pid_path(dir: &Path) -> PathBuf {
    dir.join("server.pid")
}
pub fn log_path(dir: &Path) -> PathBuf {
    dir.join("server.log")
}

pub fn address() -> Result<SocketAddr, String> {
    let addr: SocketAddr = env_nonempty("RUST_MONITOR_BIND")
        .unwrap_or_else(|| "127.0.0.1:8080".into())
        .parse()
        .map_err(|e| format!("RUST_MONITOR_BIND is not an address: {e}"))?;
    if !addr.ip().is_loopback() {
        return Err("local mode only works with a localhost address (127.0.0.1)".into());
    }
    Ok(addr)
}

pub fn dashboard_url(addr: SocketAddr, token: &str) -> String {
    format!("http://{addr}/#token={token}")
}

// ------------------------------------------------------------------ the saved viewer token

/// The viewer token is kept in a private file, so the same link works after a restart.
/// (Anyone who can read your user folder could read it, but they could also read everything
/// the monitor shows. The server itself only accepts connections from this PC.)
pub fn load_or_create_token(dir: &Path) -> io::Result<String> {
    if let Ok(text) = fs::read_to_string(token_path(dir)) {
        let t = text.trim();
        if t.len() >= MIN_KEY_LEN && t.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Ok(t.to_string());
        }
    }
    let token = random_hex(32);
    write_private(&token_path(dir), token.as_bytes())?;
    Ok(token)
}

// ------------------------------------------------------------------ is it running? stop it

pub fn write_pid(dir: &Path) -> io::Result<()> {
    write_private(&pid_path(dir), std::process::id().to_string().as_bytes())
}

pub fn remove_pid(dir: &Path) {
    let _ = fs::remove_file(pid_path(dir));
}

/// The process id of the running background server, or None.
/// We check the NAME of that process too: after a reboot the same number may belong to
/// something else, and we must never stop a stranger.
pub fn running_pid(dir: &Path) -> Option<u32> {
    let pid: u32 = fs::read_to_string(pid_path(dir)).ok()?.trim().parse().ok()?;
    let mut sys = System::new().ok()?;
    sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
    let name = sys.process(Pid::from_u32(pid))?.name().to_string_lossy().to_lowercase();
    name.contains(PROGRAM_NAME).then_some(pid)
}

pub fn stop(dir: &Path) -> Result<String, String> {
    let Some(pid) = running_pid(dir) else {
        remove_pid(dir); // a stale file from a crash or a reboot
        return Ok("it was not running".into());
    };
    // Polite first: ask its tray to quit. It then saves the history and removes its tray icon.
    // (Only the tray of THIS process id is asked; other copies on this PC are never touched.)
    if crate::tray::request_quit(pid) {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(6) {
            if running_pid(dir).is_none() {
                remove_pid(dir);
                return Ok(format!("stopped (process {pid})"));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    // No tray, or it did not react in time: end the process.
    let mut sys = System::new().map_err(|e| e.to_string())?;
    sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
    if let Some(p) = sys.process(Pid::from_u32(pid)) {
        p.kill();
    }
    // Wait until it is really gone, so the port and the program file are free again.
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(5) {
        if running_pid(dir).is_none() {
            remove_pid(dir);
            return Ok(format!("stopped (process {pid})"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(format!("process {pid} did not stop within 5 seconds"))
}

// ------------------------------------------------------------------ run hidden in the background

/// Starts `<exe> --local --quiet` with no window, detached from this one.
/// Its messages go to `server.log`.
pub fn spawn_background(exe: &Path, dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let log = log_path(dir);
    if fs::metadata(&log).map(|m| m.len() > LOG_MAX_BYTES).unwrap_or(false) {
        fs::remove_file(&log)?; // keep the log small
    }
    let out = fs::OpenOptions::new().create(true).append(true).open(&log)?;

    let mut command = Command::new(exe);
    command
        .args(["--local", "--quiet"])
        .stdin(Stdio::null())
        .stdout(Stdio::from(out.try_clone()?))
        .stderr(Stdio::from(out));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP
        command.creation_flags(0x0800_0000 | 0x0000_0200);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0); // its own group: closing this terminal does not stop it
    }
    command.spawn().map(|_| ())
}

/// Waits until the background server answers on its port (or gives up).
pub fn wait_until_up(addr: SocketAddr, timeout: Duration) -> bool {
    let started = Instant::now();
    while started.elapsed() < timeout {
        if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

/// A `Command` that never opens a console window. The click-to-run app has no console,
/// so without this every `reg.exe` or `cmd.exe` it starts would flash a black window.
pub(crate) fn command(program: &str) -> Command {
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

pub fn open_url(url: &str) {
    // Unit tests must never open a real browser window (a test once opened a GitHub page on every run).
    if cfg!(test) || std::env::var_os("RUST_MONITOR_NO_BROWSER").is_some_and(|v| !v.is_empty()) {
        return; // for tests and scripts
    }
    #[cfg(windows)]
    let result = command("cmd").args(["/C", "start", "", url]).spawn();
    #[cfg(target_os = "macos")]
    let result = Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let result = Command::new("xdg-open").arg(url).spawn();
    let _ = result; // best effort: the link is printed as well
}

// ------------------------------------------------------------------ start at login

/// The command that Windows / the desktop runs at login.
pub fn autostart_command(exe: &Path) -> String {
    format!("\"{}\" --local --background", exe.display())
}

#[cfg(not(windows))]
fn desktop_entry(exe: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Rust Monitor\nComment=Personal system monitor\nExec={}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        autostart_command(exe)
    )
}

#[cfg(not(windows))]
fn desktop_file() -> Result<PathBuf, String> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .ok_or("cannot find your config folder")?;
    Ok(base.join("autostart").join("rust-monitor.desktop"))
}

#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

fn register_autostart(exe: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        let out = command("reg")
            .args(["add", RUN_KEY, "/v", AUTOSTART_NAME, "/t", "REG_SZ", "/d"])
            .arg(autostart_command(exe))
            .arg("/f")
            .output()
            .map_err(|e| format!("cannot run reg.exe: {e}"))?;
        if !out.status.success() {
            return Err(format!("reg.exe failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let file = desktop_file()?;
        fs::create_dir_all(file.parent().unwrap()).map_err(|e| e.to_string())?;
        fs::write(&file, desktop_entry(exe)).map_err(|e| format!("cannot write {}: {e}", file.display()))
    }
}

fn unregister_autostart() -> Result<bool, String> {
    #[cfg(windows)]
    {
        let query = command("reg").args(["query", RUN_KEY, "/v", AUTOSTART_NAME]).output().map_err(|e| e.to_string())?;
        if !query.status.success() {
            return Ok(false); // it was not there
        }
        let out = command("reg")
            .args(["delete", RUN_KEY, "/v", AUTOSTART_NAME, "/f"])
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!("reg.exe failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(true)
    }
    #[cfg(not(windows))]
    {
        let file = desktop_file()?;
        match fs::remove_file(&file) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(format!("cannot remove {}: {e}", file.display())),
        }
    }
}

pub fn autostart_installed() -> bool {
    #[cfg(windows)]
    {
        command("reg").args(["query", RUN_KEY, "/v", AUTOSTART_NAME]).output().map(|o| o.status.success()).unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        desktop_file().map(|f| f.exists()).unwrap_or(false)
    }
}

/// Copies the program to a stable place, registers it for login, and starts it now.
/// (Running from `target/release` would lock that file and break the next `cargo build`.)
pub fn install_autostart(dir: &Path) -> Result<String, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    install_autostart_exe(dir, &me)
}

/// Same, for a server program that is not the running one (the click-to-run app installs the
/// `rust-monitor-server` that sits next to it).
pub fn install_autostart_exe(dir: &Path, me: &Path) -> Result<String, String> {
    stop(dir)?;

    let bin_dir = dir.join("bin");
    fs::create_dir_all(&bin_dir).map_err(|e| e.to_string())?;
    let installed = bin_dir.join(me.file_name().ok_or("no file name")?);
    fs::copy(me, &installed).map_err(|e| format!("cannot copy the program to {}: {e}", installed.display()))?;

    // Remember which version this copy is, so an older app never puts an older copy back.
    let _ = fs::write(bin_dir.join("installed-version"), env!("CARGO_PKG_VERSION"));
    register_autostart(&installed)?;
    spawn_background(&installed, dir).map_err(|e| format!("installed, but could not start it now: {e}"))?;
    Ok(format!("installed {}", installed.display()))
}

/// The version of the program in `bin` (the copy that starts at login), if it was recorded.
pub fn installed_version(dir: &Path) -> Option<String> {
    fs::read_to_string(dir.join("bin").join("installed-version")).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

pub fn remove_autostart(dir: &Path) -> Result<String, String> {
    let stopped = stop(dir)?;
    let removed = unregister_autostart()?;
    Ok(format!(
        "{} ({stopped}). The copy in {} and your data were kept.",
        if removed { "start at login removed" } else { "start at login was not set" },
        dir.join("bin").display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("rm-local-{}", random_hex(6)));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn token_is_created_once_and_then_reused() {
        let d = temp();
        let a = load_or_create_token(&d).unwrap();
        assert_eq!(a.len(), 64);
        assert_eq!(load_or_create_token(&d).unwrap(), a, "same link after a restart");
        fs::remove_dir_all(d).ok();
    }

    #[test]
    fn a_weak_or_damaged_token_file_is_replaced() {
        let d = temp();
        for bad in ["", "short", "has spaces and is long enough to pass the length", "with\nnewline-inside-0123456789"] {
            fs::write(token_path(&d), bad).unwrap();
            let t = load_or_create_token(&d).unwrap();
            assert_eq!(t.len(), 64, "{bad:?} must be replaced by a strong token");
        }
        fs::remove_dir_all(d).ok();
    }

    #[test]
    fn running_pid_ignores_missing_garbage_and_strangers() {
        let d = temp();
        assert_eq!(running_pid(&d), None, "no pid file");
        fs::write(pid_path(&d), "not a number").unwrap();
        assert_eq!(running_pid(&d), None, "garbage");
        // This test process is alive, but it is not called rust-monitor-server: never treat it as ours.
        fs::write(pid_path(&d), std::process::id().to_string()).unwrap();
        assert_eq!(running_pid(&d), None, "a live process with another name is a stranger");
        assert!(stop(&d).unwrap().contains("not running"), "stop must not touch a stranger");
        assert!(!pid_path(&d).exists(), "the stale pid file is cleaned up");
        fs::remove_dir_all(d).ok();
    }

    #[test]
    fn autostart_command_quotes_a_path_with_spaces() {
        let cmd = autostart_command(Path::new(r"C:\Users\Some One\rust-monitor\rust-monitor-server.exe"));
        assert_eq!(cmd, r#""C:\Users\Some One\rust-monitor\rust-monitor-server.exe" --local --background"#);
    }

    #[test]
    fn address_is_localhost_only() {
        // (reads the environment, so only check the default here)
        if std::env::var_os("RUST_MONITOR_BIND").is_none() {
            assert_eq!(address().unwrap().to_string(), "127.0.0.1:8080");
        }
        assert_eq!(dashboard_url("127.0.0.1:8080".parse().unwrap(), "abc"), "http://127.0.0.1:8080/#token=abc");
    }

    #[cfg(not(windows))]
    #[test]
    fn desktop_entry_has_the_command() {
        let e = desktop_entry(Path::new("/home/me/x y/rust-monitor-server"));
        assert!(e.contains("Exec=\"/home/me/x y/rust-monitor-server\" --local --background"));
    }
}

//! Workspace snapshots ("Rewind", step 1): remembers which of your programs are open and where their windows are,
//! so that after a restart, a crash or a power cut the last good picture is still on disk.
//!
//! What is saved: the program's file path, and for each window its position, size, state and monitor.
//! What is NOT saved: command-line arguments, web addresses, window titles. They can hold secrets.
//! Only your own programs are saved (same protected list as the Close button). Nothing here starts or closes anything.
//!
//! Crash safe: every save writes a new file next to the old one and swaps it in, so a power cut leaves the old good one.
//! A damaged file is ignored, never a crash.

use std::{
    collections::HashMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};

pub const FORMAT_VERSION: u32 = 1;
/// How many finished sessions are kept.
pub const KEEP_SESSIONS: usize = 10;
pub const SNAPSHOT_EVERY: Duration = Duration::from_secs(30);
/// A snapshot file bigger than this is not read (it is not ours).
const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_APPS: usize = 200;
const MAX_WINDOWS_PER_APP: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WinState {
    Normal,
    Maximized,
    Minimized,
}

/// One window of a program. `rect` is the window's normal (restored) place, even when it is maximized or minimized.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedWindow {
    /// Which screen, counted left to right (0 = the leftmost). Compare with `Snapshot::monitors`.
    pub monitor: u32,
    pub rect: Rect,
    pub state: WinState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedApp {
    /// The program's file name without ".exe", for display.
    pub name: String,
    /// Full path of the program.
    pub exe: String,
    pub windows: Vec<SavedWindow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub version: u32,
    pub created_unix: u64,
    /// Why this snapshot was taken: "start", "timer", "lock", "sleep", "shutdown", "quit".
    pub reason: String,
    /// The screens at that time (left to right).
    pub monitors: Vec<Rect>,
    pub apps: Vec<SavedApp>,
}

impl Snapshot {
    /// The same picture, ignoring when and why it was taken.
    fn same_picture(&self, other: &Snapshot) -> bool {
        self.apps == other.apps && self.monitors == other.monitors
    }
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

// ------------------------------------------------------------------ building a snapshot from what is on screen

/// A window as Windows reports it (before we decide whether to keep it).
#[derive(Debug, Clone)]
pub struct RawWindow {
    /// The window handle (0 where there are no windows).
    pub hwnd: isize,
    pub pid: u32,
    pub rect: Rect,
    pub state: WinState,
    /// The screen the window is on.
    pub monitor_rect: Option<Rect>,
}

/// What we know about the program behind a window.
#[derive(Debug, Clone)]
pub struct ProcInfo {
    pub name: String,
    pub exe: Option<PathBuf>,
    /// Started by the same user as the monitor.
    pub mine: bool,
}

/// Keeps your own programs, groups the windows by program, and puts everything in a fixed order
/// (so the same desktop always gives the same snapshot and nothing is rewritten for nothing).
pub fn build_snapshot(
    raw: &[RawWindow],
    procs: &HashMap<u32, ProcInfo>,
    monitors: &[Rect],
    own_pid: u32,
    windows_dir: Option<&Path>,
    reason: &str,
    now: u64,
) -> Snapshot {
    let mut monitors = monitors.to_vec();
    monitors.sort_by_key(|m| (m.x, m.y));
    let mut apps: HashMap<String, SavedApp> = HashMap::new();
    for w in raw {
        let Some(p) = procs.get(&w.pid) else { continue };
        if crate::closer::protected_reason(&p.name, w.pid, p.exe.as_deref(), p.mine, own_pid, windows_dir).is_some() {
            continue;
        }
        let Some(exe) = &p.exe else { continue };
        let exe_text = exe.to_string_lossy().to_string();
        let monitor = w.monitor_rect.and_then(|r| monitors.iter().position(|m| *m == r)).unwrap_or(0) as u32;
        let app = apps.entry(exe_text.to_ascii_lowercase()).or_insert_with(|| SavedApp {
            name: display_name(&exe_text).unwrap_or_else(|| p.name.clone()),
            exe: exe_text.clone(),
            windows: Vec::new(),
        });
        app.windows.push(SavedWindow { monitor, rect: w.rect, state: w.state });
    }
    let mut apps: Vec<SavedApp> = apps.into_values().collect();
    for app in &mut apps {
        app.windows.sort_by_key(|w| (w.monitor, w.rect.y, w.rect.x, w.rect.width, w.rect.height));
        app.windows.dedup();
        app.windows.truncate(MAX_WINDOWS_PER_APP);
    }
    apps.sort_by_key(|a| a.exe.to_ascii_lowercase());
    apps.truncate(MAX_APPS);
    Snapshot { version: FORMAT_VERSION, created_unix: now, reason: reason.to_string(), monitors, apps }
}

/// "C:\\Apps\\Code\\Code.exe" -> "Code" (works with either kind of slash).
fn display_name(exe: &str) -> Option<String> {
    let file = exe.rsplit(['/', '\\']).next()?;
    let lower = file.to_ascii_lowercase();
    let stem = if lower.ends_with(".exe") { &file[..file.len() - 4] } else { file };
    (!stem.is_empty()).then(|| stem.to_string())
}

fn windows_dir() -> Option<PathBuf> {
    std::env::var_os("SystemRoot").or_else(|| std::env::var_os("windir")).map(Into::into)
}

/// The running programs (path, name, owner), by process id.
fn process_table() -> Option<(HashMap<u32, ProcInfo>, u32)> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut sys = System::new().ok()?;
    let kind = ProcessRefreshKind::nothing().with_user(UpdateKind::OnlyIfNotSet).with_exe(UpdateKind::OnlyIfNotSet);
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    let own_pid = std::process::id();
    let me = sys.process(Pid::from_u32(own_pid)).and_then(|p| p.user_id().cloned());
    let table = sys
        .processes()
        .iter()
        .map(|(pid, p)| {
            let mine = me.is_some() && p.user_id() == me.as_ref();
            (pid.as_u32(), ProcInfo { name: p.name().to_string_lossy().to_string(), exe: p.exe().map(Path::to_path_buf), mine })
        })
        .collect();
    Some((table, own_pid))
}

/// Looks at the screen now and builds a snapshot. On systems without window support (not Windows) it is always empty.
pub fn take_snapshot(reason: &str) -> Snapshot {
    let (raw, monitors) = enumerate_windows();
    let Some((procs, own_pid)) = process_table() else {
        return build_snapshot(&[], &HashMap::new(), &monitors, 0, None, reason, unix_now());
    };
    build_snapshot(&raw, &procs, &monitors, own_pid, windows_dir().as_deref(), reason, unix_now())
}

// ------------------------------------------------------------------ windows: what is on screen

#[cfg(not(windows))]
pub fn enumerate_windows() -> (Vec<RawWindow>, Vec<Rect>) {
    (Vec::new(), Vec::new())
}

#[cfg(windows)]
pub fn enumerate_windows() -> (Vec<RawWindow>, Vec<Rect>) {
    win::enumerate()
}

/// Every real window now, with the path of the program that owns it (lower case).
pub fn found_windows() -> Vec<crate::restore::FoundWindow> {
    let (raw, _) = enumerate_windows();
    let Some((procs, _)) = process_table() else { return Vec::new() };
    raw.into_iter()
        .filter_map(|w| {
            let exe = procs.get(&w.pid)?.exe.as_ref()?.to_string_lossy().to_ascii_lowercase();
            Some(crate::restore::FoundWindow { hwnd: w.hwnd, exe })
        })
        .collect()
}

/// Puts a window at a place, size and state. False when Windows refuses (for example a program run as administrator).
pub fn place_window(hwnd: isize, rect: Rect, state: WinState) -> bool {
    #[cfg(windows)]
    {
        win::place(hwnd, rect, state)
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, rect, state);
        false
    }
}

#[cfg(windows)]
mod win {
    use super::{RawWindow, Rect, WinState};
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongW, GetWindowPlacement, GetWindowTextLengthW,
        GetWindowThreadProcessId, IsWindowVisible, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNORMAL,
        SetWindowPlacement, WINDOWPLACEMENT, WPF_ASYNCWINDOWPLACEMENT, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    };

    fn rect(r: &RECT) -> Rect {
        Rect { x: r.left, y: r.top, width: r.right - r.left, height: r.bottom - r.top }
    }

    unsafe extern "system" fn on_monitor(m: HMONITOR, _dc: HDC, _clip: *mut RECT, data: LPARAM) -> i32 {
        // SAFETY: `data` is the address of the Vec<Rect> that `monitors()` keeps alive during the call.
        let list = unsafe { &mut *(data as *mut Vec<Rect>) };
        if let Some(r) = monitor_rect(m) {
            list.push(r);
        }
        1
    }

    fn monitor_rect(m: HMONITOR) -> Option<Rect> {
        // SAFETY: plain data we fill in; `cbSize` is set as the call requires.
        unsafe {
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            (GetMonitorInfoW(m, &mut info) != 0).then(|| rect(&info.rcMonitor))
        }
    }

    pub fn monitors() -> Vec<Rect> {
        let mut list: Vec<Rect> = Vec::new();
        // SAFETY: the callback only runs during this call, and `list` outlives it.
        unsafe {
            EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(on_monitor), &mut list as *mut Vec<Rect> as LPARAM);
        }
        list.sort_by_key(|m| (m.x, m.y));
        list
    }

    unsafe extern "system" fn on_window(hwnd: HWND, data: LPARAM) -> i32 {
        // SAFETY: `data` is the address of the Vec<HWND> that `enumerate()` keeps alive during the call.
        let list = unsafe { &mut *(data as *mut Vec<HWND>) };
        list.push(hwnd);
        1
    }

    /// Is this a window a person would call "an open program"? Visible, top level, with a title, not a tool tip or
    /// a hidden (cloaked) window of a suspended app.
    fn is_real_window(hwnd: HWND) -> bool {
        // SAFETY: only reads about a window handle; a stale handle just makes the calls fail.
        unsafe {
            if IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null() || GetWindowTextLengthW(hwnd) == 0 {
                return false;
            }
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if ex & WS_EX_TOOLWINDOW != 0 && ex & WS_EX_APPWINDOW == 0 {
                return false;
            }
            let mut cloaked: u32 = 0;
            let hr = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, &mut cloaked as *mut u32 as *mut c_void, 4);
            !(hr >= 0 && cloaked != 0)
        }
    }

    fn describe(hwnd: HWND, monitors: &[Rect]) -> Option<RawWindow> {
        // SAFETY: plain data we fill in; `length` is set as the call requires.
        unsafe {
            let mut place: WINDOWPLACEMENT = std::mem::zeroed();
            place.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
            if GetWindowPlacement(hwnd, &mut place) == 0 {
                return None;
            }
            let normal = rect(&place.rcNormalPosition);
            if normal.width <= 0 || normal.height <= 0 {
                return None;
            }
            let state = match place.showCmd as i32 {
                x if x == SW_SHOWMAXIMIZED => WinState::Maximized,
                x if x == SW_SHOWMINIMIZED => WinState::Minimized,
                _ => WinState::Normal,
            };
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            let monitor_rect = monitor_rect(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)).filter(|r| monitors.contains(r));
            Some(RawWindow { hwnd: hwnd as isize, pid, rect: normal, state, monitor_rect })
        }
    }

    pub fn place(hwnd: isize, to: Rect, state: WinState) -> bool {
        // SAFETY: plain data we fill in; a stale handle just makes the call fail.
        unsafe {
            let mut place: WINDOWPLACEMENT = std::mem::zeroed();
            place.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
            place.flags = WPF_ASYNCWINDOWPLACEMENT; // never hang on a program that does not answer
            place.showCmd = match state {
                WinState::Normal => SW_SHOWNORMAL,
                WinState::Maximized => SW_SHOWMAXIMIZED,
                WinState::Minimized => SW_SHOWMINNOACTIVE,
            } as u32;
            place.rcNormalPosition = RECT { left: to.x, top: to.y, right: to.x + to.width, bottom: to.y + to.height };
            SetWindowPlacement(hwnd as HWND, &place) != 0
        }
    }

    pub fn enumerate() -> (Vec<RawWindow>, Vec<Rect>) {
        let monitors = monitors();
        let mut handles: Vec<HWND> = Vec::new();
        // SAFETY: the callback only runs during this call, and `handles` outlives it.
        unsafe {
            EnumWindows(Some(on_window), &mut handles as *mut Vec<HWND> as LPARAM);
        }
        let windows = handles.into_iter().filter(|h| is_real_window(*h)).filter_map(|h| describe(h, &monitors)).collect();
        (windows, monitors)
    }
}

// ------------------------------------------------------------------ the files

/// The snapshot files: `current.json` (this session, the last good save) and `history/` (finished sessions).
pub struct Store {
    dir: PathBuf,
    keep: usize,
}

impl Store {
    pub fn new(dir: &Path, keep: usize) -> Store {
        Store { dir: dir.to_path_buf(), keep: keep.max(1) }
    }

    fn current_path(&self) -> PathBuf {
        self.dir.join("current.json")
    }

    fn history_dir(&self) -> PathBuf {
        self.dir.join("history")
    }

    /// Writes a new file next to the target, then swaps it in. A power cut leaves either the old or the new file whole.
    fn write_atomic(path: &Path, snap: &Snapshot) -> io::Result<()> {
        let parent = path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let tmp = parent.join(format!(
            ".{}.{}.tmp",
            path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            std::process::id()
        ));
        let result = (|| {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(&serde_json::to_vec(snap).map_err(io::Error::other)?)?;
            file.sync_all()?;
            fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    /// Reads a snapshot file. A missing, damaged, oversized or foreign file gives `None`.
    fn read(path: &Path) -> Option<Snapshot> {
        let meta = fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
            return None;
        }
        let mut snap: Snapshot = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        if snap.version != FORMAT_VERSION {
            return None;
        }
        snap.apps.truncate(MAX_APPS);
        for app in &mut snap.apps {
            app.windows.truncate(MAX_WINDOWS_PER_APP);
        }
        Some(snap)
    }

    pub fn save_current(&self, snap: &Snapshot) -> io::Result<()> {
        Store::write_atomic(&self.current_path(), snap)
    }

    pub fn load_current(&self) -> Option<Snapshot> {
        Store::read(&self.current_path())
    }

    /// At start: the last session's picture moves into the history, so the new session never overwrites it.
    /// An empty or damaged one is just removed. Returns the archived snapshot.
    pub fn archive_current(&self) -> io::Result<Option<Snapshot>> {
        let path = self.current_path();
        let Some(snap) = Store::read(&path) else {
            let _ = fs::remove_file(&path); // damaged or missing: nothing to keep
            return Ok(None);
        };
        let mut archived = None;
        let newest_same = self.sessions().first().is_some_and(|s| s.same_picture(&snap));
        if !snap.apps.is_empty() && !newest_same {
            let dir = self.history_dir();
            let mut name = format!("session-{}.json", snap.created_unix);
            let mut n = 1;
            while dir.join(&name).exists() {
                name = format!("session-{}-{n}.json", snap.created_unix);
                n += 1;
            }
            Store::write_atomic(&dir.join(name), &snap)?;
            archived = Some(snap);
        }
        fs::remove_file(&path)?;
        self.prune();
        Ok(archived)
    }

    fn history_files(&self) -> Vec<(u64, PathBuf)> {
        let Ok(reader) = fs::read_dir(self.history_dir()) else { return vec![] };
        let mut files: Vec<(u64, PathBuf)> = reader
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("session-"))
            .filter_map(|e| Store::read(&e.path()).map(|s| (s.created_unix, e.path())))
            .collect();
        files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        files
    }

    /// Finished sessions, newest first. Damaged files are skipped.
    pub fn sessions(&self) -> Vec<Snapshot> {
        self.history_files().into_iter().filter_map(|(_, p)| Store::read(&p)).collect()
    }

    /// The same, each with its id (the file name without ".json").
    pub fn sessions_with_ids(&self) -> Vec<(String, Snapshot)> {
        self.history_files()
            .into_iter()
            .filter_map(|(_, p)| {
                let id = p.file_stem()?.to_string_lossy().to_string();
                Some((id, Store::read(&p)?))
            })
            .collect()
    }

    fn prune(&self) {
        for (_, path) in self.history_files().into_iter().skip(self.keep) {
            let _ = fs::remove_file(path);
        }
    }
}

// ------------------------------------------------------------------ what the page shows

#[derive(Debug, Serialize)]
pub struct AppView {
    pub name: String,
    pub exe: String,
    pub windows: usize,
    /// A program with this path is running now (so restoring would not start it again).
    pub already_open: bool,
}

#[derive(Debug, Serialize)]
pub struct SessionView {
    pub id: String,
    pub created_unix: u64,
    pub reason: String,
    pub monitors: usize,
    pub apps_count: usize,
    pub windows_count: usize,
    pub apps: Vec<AppView>,
}

#[derive(Debug, Serialize)]
pub struct WorkspaceView {
    /// Newest first.
    pub sessions: Vec<SessionView>,
    /// The fullest of the saved sessions (the newest one if several are equally full).
    pub default_id: Option<String>,
}

/// Paths (lower case) of the programs running now.
pub fn running_exes() -> std::collections::HashSet<String> {
    process_table()
        .map(|(t, _)| t.into_values().filter_map(|p| p.exe).map(|e| e.to_string_lossy().to_ascii_lowercase()).collect())
        .unwrap_or_default()
}

/// The saved sessions as the page shows them.
pub fn view(store: &Store, running: &std::collections::HashSet<String>) -> WorkspaceView {
    let sessions: Vec<SessionView> = store
        .sessions_with_ids()
        .into_iter()
        .map(|(id, s)| SessionView {
            id,
            created_unix: s.created_unix,
            reason: s.reason.clone(),
            monitors: s.monitors.len(),
            apps_count: s.apps.len(),
            windows_count: s.apps.iter().map(|a| a.windows.len()).sum(),
            apps: s
                .apps
                .iter()
                .map(|a| AppView {
                    name: a.name.clone(),
                    exe: a.exe.clone(),
                    windows: a.windows.len(),
                    already_open: running.contains(&a.exe.to_ascii_lowercase()),
                })
                .collect(),
        })
        .collect();
    // the list is newest first, so the first maximum is the newest of the fullest
    let default_id = sessions.iter().fold(None::<&SessionView>, |best, s| match best {
        Some(b) if b.apps_count >= s.apps_count => Some(b),
        _ => Some(s),
    });
    let default_id = default_id.map(|s| s.id.clone());
    WorkspaceView { sessions, default_id }
}

// ------------------------------------------------------------------ the recorder

/// Where snapshots come from. The real one looks at the screen; tests give their own.
pub type Source = Arc<dyn Fn(&str) -> Snapshot + Send + Sync>;

pub fn real_source() -> Source {
    Arc::new(take_snapshot)
}

pub struct Config {
    pub every: Duration,
    pub keep_sessions: usize,
    /// Listen for lock, sleep and shutdown (Windows).
    pub events: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config { every: SNAPSHOT_EVERY, keep_sessions: KEEP_SESSIONS, events: true }
    }
}

struct Inner {
    store: Store,
    source: Source,
    last: Mutex<Option<Snapshot>>,
}

impl Inner {
    /// Takes a snapshot and saves it if the picture changed. An empty picture is never saved over a real one
    /// (a locked screen shows no windows). Returns true when a file was written.
    fn snapshot(&self, reason: &str) -> bool {
        let snap = (self.source)(reason);
        if snap.apps.is_empty() {
            return false;
        }
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_ref().is_some_and(|l| l.same_picture(&snap)) {
            return false;
        }
        if self.store.save_current(&snap).is_ok() {
            *last = Some(snap);
            return true;
        }
        false
    }
}

/// Saves a snapshot every 30 seconds, and when the PC locks, sleeps or shuts down. Stop it with `stop()`.
pub struct Recorder {
    inner: Arc<Inner>,
    stop: Arc<AtomicBool>,
    timer: Option<JoinHandle<()>>,
    #[cfg(windows)]
    events: Option<events::Listener>,
}

impl Recorder {
    pub fn start(dir: &Path, source: Source, config: Config) -> io::Result<Recorder> {
        let store = Store::new(dir, config.keep_sessions);
        store.archive_current()?;
        let inner = Arc::new(Inner { store, source, last: Mutex::new(None) });
        inner.snapshot("start");
        let stop = Arc::new(AtomicBool::new(false));
        let timer = {
            let (inner, stop, every) = (inner.clone(), stop.clone(), config.every);
            std::thread::Builder::new().name("workspace-timer".into()).spawn(move || {
                crate::diskscan::lower_priority();
                let step = Duration::from_millis(200).min(every);
                let mut waited = Duration::ZERO;
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(step);
                    waited += step;
                    if waited >= every {
                        waited = Duration::ZERO;
                        inner.snapshot("timer");
                    }
                }
            })?
        };
        #[cfg(windows)]
        let events = config.events.then(|| events::Listener::start(inner.clone())).flatten();
        #[cfg(not(windows))]
        let _ = config.events;
        Ok(Recorder {
            inner,
            stop,
            timer: Some(timer),
            #[cfg(windows)]
            events,
        })
    }

    /// Takes a snapshot right now (for example before something risky).
    pub fn snapshot_now(&self, reason: &str) -> bool {
        self.inner.snapshot(reason)
    }

    /// The window that hears lock / sleep / shutdown (tests send it messages).
    #[cfg(windows)]
    pub fn event_window(&self) -> Option<isize> {
        self.events.as_ref().map(|e| e.hwnd())
    }

    /// Takes a last snapshot and stops the background threads.
    pub fn stop(mut self) {
        self.inner.snapshot("quit");
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.timer.take() {
            let _ = t.join();
        }
        #[cfg(windows)]
        if let Some(e) = self.events.take() {
            e.stop();
        }
    }
}

#[cfg(windows)]
mod events {
    //! A hidden window that hears "the PC is locking / sleeping / shutting down" and takes a snapshot at once.
    //! (A message-only window would not get the shutdown messages, so this is a normal window that is never shown.)
    use super::Inner;
    use std::cell::RefCell;
    use std::sync::{Arc, mpsc};
    use std::thread::JoinHandle;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG, PostMessageW, PostQuitMessage,
        RegisterClassW, TranslateMessage, UnregisterClassW, WM_CLOSE, WM_DESTROY, WNDCLASSW, WS_OVERLAPPED,
    };

    const WM_QUERYENDSESSION: u32 = 0x0011;
    const WM_ENDSESSION: u32 = 0x0016;
    const WM_POWERBROADCAST: u32 = 0x0218;
    const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
    const PBT_APMSUSPEND: usize = 4;
    const WTS_SESSION_LOCK: usize = 7;

    thread_local! {
        static TARGET: RefCell<Option<Arc<Inner>>> = const { RefCell::new(None) };
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let note = |reason: &str| TARGET.with(|t| {
            if let Some(inner) = t.borrow().as_ref() {
                inner.snapshot(reason);
            }
        });
        match msg {
            WM_WTSSESSION_CHANGE if wparam == WTS_SESSION_LOCK => note("lock"),
            WM_POWERBROADCAST if wparam == PBT_APMSUSPEND => {
                note("sleep");
                return 1;
            }
            // "Windows is about to shut down": take the picture now and let it go on (never block a shutdown).
            WM_QUERYENDSESSION => {
                note("shutdown");
                return 1;
            }
            WM_ENDSESSION if wparam != 0 => note("shutdown"),
            WM_CLOSE => {
                // SAFETY: destroys our own window on our own thread.
                unsafe { DestroyWindow(hwnd) };
                return 0;
            }
            WM_DESTROY => {
                // SAFETY: ends this thread's message loop.
                unsafe { PostQuitMessage(0) };
                return 0;
            }
            _ => {}
        }
        // SAFETY: the default handling for every message we did not take.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    pub struct Listener {
        hwnd: isize,
        thread: Option<JoinHandle<()>>,
    }

    impl Listener {
        pub fn start(inner: Arc<Inner>) -> Option<Listener> {
            let (tx, rx) = mpsc::channel::<isize>();
            let thread = std::thread::Builder::new()
                .name("workspace-events".into())
                .spawn(move || {
                    TARGET.with(|t| *t.borrow_mut() = Some(inner));
                    let class = wide(&format!("RustMonitorWorkspaceEvents{}", std::process::id()));
                    // SAFETY: standard window creation on this thread; every pointer outlives its call.
                    unsafe {
                        let instance = GetModuleHandleW(std::ptr::null());
                        let mut wc: WNDCLASSW = std::mem::zeroed();
                        wc.lpfnWndProc = Some(proc);
                        wc.hInstance = instance;
                        wc.lpszClassName = class.as_ptr();
                        if RegisterClassW(&wc) == 0 {
                            let _ = tx.send(0);
                            return;
                        }
                        let hwnd = CreateWindowExW(
                            0, class.as_ptr(), class.as_ptr(), WS_OVERLAPPED, 0, 0, 0, 0,
                            std::ptr::null_mut(), std::ptr::null_mut(), instance, std::ptr::null(),
                        );
                        if hwnd.is_null() {
                            let _ = tx.send(0);
                            return;
                        }
                        WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
                        let _ = tx.send(hwnd as isize);
                        let mut msg: MSG = std::mem::zeroed();
                        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                        WTSUnRegisterSessionNotification(hwnd);
                        UnregisterClassW(class.as_ptr(), instance);
                    }
                })
                .ok()?;
            match rx.recv().ok().filter(|h| *h != 0) {
                Some(hwnd) => Some(Listener { hwnd, thread: Some(thread) }),
                None => {
                    let _ = thread.join();
                    None
                }
            }
        }

        pub fn hwnd(&self) -> isize {
            self.hwnd
        }

        pub fn stop(mut self) {
            // SAFETY: asks our own window to close; the message loop then ends.
            unsafe { PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0) };
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::random_hex;

    fn temp() -> PathBuf {
        let p = std::env::temp_dir().join(format!("rm-ws-{}", random_hex(6)));
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn r(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, width: w, height: h }
    }

    fn app(exe: &str) -> SavedApp {
        SavedApp {
            name: Path::new(exe).file_stem().unwrap().to_string_lossy().to_string(),
            exe: exe.to_string(),
            windows: vec![SavedWindow { monitor: 0, rect: r(10, 10, 800, 600), state: WinState::Normal }],
        }
    }

    fn snap(created: u64, exes: &[&str]) -> Snapshot {
        Snapshot {
            version: FORMAT_VERSION,
            created_unix: created,
            reason: "timer".into(),
            monitors: vec![r(0, 0, 1920, 1080)],
            apps: exes.iter().map(|e| app(e)).collect(),
        }
    }

    fn proc(name: &str, exe: &str, mine: bool) -> ProcInfo {
        ProcInfo { name: name.into(), exe: Some(PathBuf::from(exe)), mine }
    }

    fn win(pid: u32, x: i32, state: WinState, monitor: Option<Rect>) -> RawWindow {
        RawWindow { hwnd: 0, pid, rect: r(x, 20, 500, 400), state, monitor_rect: monitor }
    }

    // ---- building

    #[test]
    fn keeps_your_programs_groups_windows_and_orders_everything_the_same_way() {
        let left = r(0, 0, 1920, 1080);
        let right = r(1920, 0, 1920, 1080);
        let procs = HashMap::from([
            (10, proc("code.exe", r"C:\Apps\Code\Code.exe", true)),
            (11, proc("chrome.exe", r"C:\Apps\Chrome\chrome.exe", true)),
        ]);
        let a = [
            win(11, 50, WinState::Maximized, Some(right)),
            win(10, 300, WinState::Normal, Some(left)),
            win(10, 100, WinState::Normal, Some(left)),
        ];
        let b = [a[2].clone(), a[0].clone(), a[1].clone()]; // the same desktop, listed in another order
        let s1 = build_snapshot(&a, &procs, &[right, left], 1, None, "timer", 100);
        let s2 = build_snapshot(&b, &procs, &[left, right], 1, None, "timer", 200);
        assert!(s1.same_picture(&s2), "the order Windows lists windows in does not matter");
        assert_eq!(s1.monitors, vec![left, right], "screens go left to right");
        assert_eq!(s1.apps.len(), 2);
        assert_eq!(s1.apps[0].name, "chrome");
        assert_eq!((s1.apps[0].windows[0].monitor, s1.apps[0].windows[0].state), (1, WinState::Maximized));
        assert_eq!(s1.apps[1].name, "Code");
        assert_eq!(s1.apps[1].windows.iter().map(|w| w.rect.x).collect::<Vec<_>>(), vec![100, 300]);
    }

    #[test]
    fn windows_programs_rust_monitor_other_users_and_unknown_programs_are_never_saved() {
        let procs = HashMap::from([
            (1, proc("notepad.exe", r"C:\Windows\System32\notepad.exe", true)), // inside the Windows folder
            (2, proc("explorer.exe", r"C:\Apps\explorer.exe", true)),           // a protected name
            (3, proc("rust-monitor-server.exe", r"C:\Apps\rust-monitor-server.exe", true)),
            (4, proc("other.exe", r"C:\Apps\other.exe", false)),                // another user
            (5, ProcInfo { name: "ghost.exe".into(), exe: None, mine: true }),  // path unknown
            (6, proc("me.exe", r"C:\Apps\me.exe", true)),                       // this very process
            (7, proc("good.exe", r"C:\Apps\good.exe", true)),
        ]);
        let raw: Vec<RawWindow> = (1..=8).map(|pid| win(pid, 10, WinState::Normal, None)).collect(); // 8 has no process at all
        let s = build_snapshot(&raw, &procs, &[], 6, Some(Path::new(r"C:\Windows")), "timer", 1);
        assert_eq!(s.apps.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), vec!["good"]);
    }

    #[test]
    fn a_window_on_an_unknown_screen_falls_back_to_the_first_one_and_the_lists_are_limited() {
        let procs = HashMap::from([(1, proc("a.exe", r"C:\Apps\a.exe", true))]);
        let raw: Vec<RawWindow> = (0..40).map(|i| win(1, i * 10, WinState::Normal, Some(r(9000, 0, 10, 10)))).collect();
        let s = build_snapshot(&raw, &procs, &[r(0, 0, 1920, 1080)], 99, None, "timer", 1);
        assert_eq!(s.apps[0].windows.len(), MAX_WINDOWS_PER_APP);
        assert!(s.apps[0].windows.iter().all(|w| w.monitor == 0));
    }

    #[test]
    fn what_we_save_has_no_titles_arguments_or_addresses() {
        let json = serde_json::to_string(&snap(1, &[r"C:\Apps\a.exe"])).unwrap();
        for word in ["title", "args", "arguments", "cmd", "url", "http"] {
            assert!(!json.contains(word), "{word} must not be saved: {json}");
        }
    }

    // ---- the files

    #[test]
    fn a_save_is_whole_and_loads_back() {
        let dir = temp();
        let store = Store::new(&dir, 10);
        let s = snap(100, &[r"C:\Apps\a.exe", r"C:\Apps\b.exe"]);
        store.save_current(&s).unwrap();
        assert_eq!(store.load_current(), Some(s.clone()));
        let again = snap(200, &[r"C:\Apps\a.exe"]);
        store.save_current(&again).unwrap();
        assert_eq!(store.load_current(), Some(again), "a new save replaces the old one");
        let stray: Vec<_> = fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).collect();
        assert!(stray.is_empty(), "no temp files are left behind");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_power_cut_in_the_middle_of_a_save_keeps_the_last_good_file() {
        let dir = temp();
        let store = Store::new(&dir, 10);
        let good = snap(100, &[r"C:\Apps\a.exe"]);
        store.save_current(&good).unwrap();
        // what a power cut leaves behind: a half-written temp file next to the good one
        fs::write(dir.join(".current.json.4242.tmp"), b"{\"version\":1,\"created_unix\":999,\"app").unwrap();
        assert_eq!(store.load_current(), Some(good));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn damaged_oversized_and_foreign_files_are_ignored_not_a_crash() {
        let dir = temp();
        let store = Store::new(&dir, 10);
        fs::write(dir.join("current.json"), b"not json at all").unwrap();
        assert_eq!(store.load_current(), None);
        assert!(store.archive_current().unwrap().is_none(), "a damaged file is removed, nothing archived");
        assert!(!dir.join("current.json").exists());

        fs::write(dir.join("current.json"), vec![b' '; (MAX_FILE_BYTES + 1) as usize]).unwrap();
        assert_eq!(store.load_current(), None);
        let mut other = snap(1, &["a.exe"]);
        other.version = 99;
        fs::write(dir.join("current.json"), serde_json::to_vec(&other).unwrap()).unwrap();
        assert_eq!(store.load_current(), None, "a file from another version is not read");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_last_session_moves_to_the_history_and_only_ten_are_kept_newest_first() {
        let dir = temp();
        let store = Store::new(&dir, 3);
        for i in 1..=5u64 {
            store.save_current(&snap(i * 100, &[&format!(r"C:\Apps\a{i}.exe")])).unwrap();
            let archived = store.archive_current().unwrap();
            assert_eq!(archived.unwrap().created_unix, i * 100);
            assert!(store.load_current().is_none(), "current is free for the new session");
        }
        let kept: Vec<u64> = store.sessions().iter().map(|s| s.created_unix).collect();
        assert_eq!(kept, vec![500, 400, 300], "newest first, oldest removed");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_empty_session_or_an_identical_one_is_not_archived() {
        let dir = temp();
        let store = Store::new(&dir, 10);
        store.save_current(&snap(100, &[])).unwrap();
        assert!(store.archive_current().unwrap().is_none());
        assert!(store.sessions().is_empty());
        store.save_current(&snap(200, &["a.exe"])).unwrap();
        store.archive_current().unwrap();
        store.save_current(&snap(300, &["a.exe"])).unwrap(); // same picture again
        assert!(store.archive_current().unwrap().is_none());
        assert_eq!(store.sessions().len(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    // ---- what the page shows

    #[test]
    fn the_view_counts_marks_open_programs_and_picks_the_fullest_recent_session() {
        let dir = temp();
        let store = Store::new(&dir, 10);
        for (t, exes) in [(100u64, vec!["a.exe", "b.exe", "c.exe"]), (200, vec!["a.exe", "b.exe", "d.exe"]), (300, vec!["a.exe"])] {
            store.save_current(&snap(t, &exes)).unwrap();
            store.archive_current().unwrap();
        }
        let running = std::collections::HashSet::from(["b.exe".to_string()]);
        let v = view(&store, &running);
        assert_eq!(v.sessions.iter().map(|s| s.created_unix).collect::<Vec<_>>(), vec![300, 200, 100]);
        assert_eq!(v.sessions[1].apps_count, 3);
        assert_eq!(v.sessions[1].windows_count, 3);
        assert_eq!(v.default_id.as_deref(), Some(v.sessions[1].id.as_str()), "the fullest; the newest of equally full ones");
        let open: Vec<_> = v.sessions[1].apps.iter().map(|a| (a.name.as_str(), a.already_open)).collect();
        assert_eq!(open, vec![("a", false), ("b", true), ("d", false)]);
        assert!(view(&Store::new(&temp(), 10), &running).default_id.is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    // ---- the recorder

    fn fixed(exes: &'static [&'static str]) -> Source {
        Arc::new(move |reason: &str| {
            let mut s = snap(unix_now(), exes);
            s.reason = reason.to_string();
            s
        })
    }

    fn quiet() -> Config {
        Config { every: Duration::from_millis(50), keep_sessions: 10, events: false }
    }

    #[test]
    fn it_saves_at_once_then_only_when_the_picture_changes() {
        let dir = temp();
        let rec = Recorder::start(&dir, fixed(&["a.exe"]), quiet()).unwrap();
        let store = Store::new(&dir, 10);
        assert_eq!(store.load_current().unwrap().reason, "start");
        std::thread::sleep(Duration::from_millis(300)); // several timer rounds, same picture
        assert_eq!(store.load_current().unwrap().reason, "start", "nothing is rewritten when nothing changed");
        assert!(!rec.snapshot_now("manual"));
        rec.stop();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_new_session_never_overwrites_the_last_one_and_an_empty_screen_never_replaces_a_real_one() {
        let dir = temp();
        Recorder::start(&dir, fixed(&["a.exe", "b.exe"]), quiet()).unwrap().stop();
        // the PC restarts: the monitor starts with an empty desktop
        let rec = Recorder::start(&dir, fixed(&[]), quiet()).unwrap();
        let store = Store::new(&dir, 10);
        assert_eq!(store.sessions().len(), 1, "the earlier session is in the history");
        assert_eq!(store.sessions()[0].apps.len(), 2);
        assert!(store.load_current().is_none(), "an empty desktop writes nothing");
        rec.stop();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_crash_keeps_the_last_picture_for_the_next_start() {
        let dir = temp();
        // a session that is cut off (the recorder is dropped without stop(), like a crash)
        let rec = Recorder::start(&dir, fixed(&["a.exe"]), quiet()).unwrap();
        std::mem::forget(rec);
        let rec = Recorder::start(&dir, fixed(&["z.exe"]), quiet()).unwrap();
        let sessions = Store::new(&dir, 10).sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].apps[0].exe, "a.exe");
        rec.stop();
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    mod on_windows {
        use super::*;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SendMessageW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
        };

        fn wide(t: &str) -> Vec<u16> {
            t.encode_utf16().chain(std::iter::once(0)).collect()
        }

        #[test]
        fn a_window_we_open_ourselves_is_seen_with_its_place_and_size() {
            // far off screen, so nothing flashes on the real desktop
            let (class, title) = (wide("STATIC"), wide("rm-workspace-test"));
            // SAFETY: creates and destroys a plain window on this thread.
            let hwnd = unsafe {
                CreateWindowExW(
                    0, class.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE, -30000, -30000, 321, 234,
                    std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null(),
                )
            };
            assert!(!hwnd.is_null());
            let (raw, monitors) = enumerate_windows();
            unsafe { DestroyWindow(hwnd) };
            assert!(!monitors.is_empty(), "there is at least one screen");
            let mine = raw.iter().find(|w| w.pid == std::process::id() && w.rect.x == -30000).expect("our window is listed");
            assert_eq!((mine.rect.width, mine.rect.height, mine.state), (321, 234, WinState::Normal));
            // and this test program is never saved (it is "Rust Monitor itself")
            let (procs, own) = process_table().unwrap();
            let s = build_snapshot(&raw, &procs, &monitors, own, windows_dir().as_deref(), "t", 1);
            assert!(s.apps.iter().all(|a| !a.exe.to_ascii_lowercase().contains("rust_monitor")));
        }

        #[test]
        fn a_window_can_be_put_back_where_it_was_and_the_screen_list_matches_reality() {
            let (class, title) = (wide("STATIC"), wide("rm-workspace-place-test"));
            // SAFETY: creates, moves and destroys a plain window on this thread.
            unsafe {
                let hwnd = CreateWindowExW(
                    0, class.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE, -30000, -30000, 200, 150,
                    std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null(),
                );
                assert!(!hwnd.is_null());
                assert!(place_window(hwnd as isize, Rect { x: -29000, y: -28000, width: 410, height: 330 }, WinState::Normal));
                let (raw, _) = enumerate_windows();
                let mine = raw.iter().find(|w| w.hwnd == hwnd as isize).expect("our window is listed");
                // Windows never leaves a window off every screen, so the position is pulled onto a screen; the size stays
                assert_eq!((mine.rect.width, mine.rect.height, mine.state), (410, 330, WinState::Normal));
                // maximized: the normal place is remembered for later
                assert!(place_window(hwnd as isize, Rect { x: -29000, y: -28000, width: 410, height: 330 }, WinState::Maximized));
                let (raw, _) = enumerate_windows();
                let mine = raw.iter().find(|w| w.hwnd == hwnd as isize).unwrap();
                assert_eq!(mine.state, WinState::Maximized);
                assert_eq!(mine.rect.width, 410);
                DestroyWindow(hwnd);
                assert!(!place_window(hwnd as isize, Rect { x: 0, y: 0, width: 10, height: 10 }, WinState::Normal), "a closed window cannot be placed");
            }
        }

        #[test]
        fn lock_sleep_and_shutdown_each_take_a_snapshot() {
            let dir = temp();
            let source: Source = {
                let n = Arc::new(Mutex::new(0u32));
                Arc::new(move |reason: &str| {
                    let mut n = n.lock().unwrap();
                    *n += 1; // a different picture every time, so every trigger writes
                    let mut s = snap(unix_now(), &[&format!(r"C:\Apps\app{}.exe", *n)]);
                    s.reason = reason.to_string();
                    s
                })
            };
            let cfg = Config { every: Duration::from_secs(3600), keep_sessions: 10, events: true };
            let rec = Recorder::start(&dir, source, cfg).unwrap();
            let hwnd = rec.event_window().expect("the event window exists") as windows_sys::Win32::Foundation::HWND;
            let store = Store::new(&dir, 10);
            // SAFETY: sends a message to our own hidden window; the call returns after it was handled.
            unsafe {
                SendMessageW(hwnd, 0x0218, 4, 0); // sleep
                assert_eq!(store.load_current().unwrap().reason, "sleep");
                SendMessageW(hwnd, 0x02B1, 7, 0); // lock
                assert_eq!(store.load_current().unwrap().reason, "lock");
                assert_eq!(SendMessageW(hwnd, 0x0011, 0, 0), 1, "a shutdown is never blocked");
                assert_eq!(store.load_current().unwrap().reason, "shutdown");
                SendMessageW(hwnd, 0x0016, 1, 0); // the shutdown goes ahead
                assert_eq!(store.load_current().unwrap().reason, "shutdown");
            }
            rec.stop();
            fs::remove_dir_all(dir).unwrap();
        }
    }
}

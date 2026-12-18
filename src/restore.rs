//! Workspace memory, step 3: bring a saved session back. Starts the programs you ticked and puts their windows where
//! they were (position, size, maximized or not, which screen).
//!
//! Safety, in order:
//! - The page sends a session id and the numbers of the ticked lines, never a path. The paths come from our own saved file.
//! - A program is started only if its file still exists, is a real `.exe`, is not a Windows or Rust Monitor program,
//!   and is not in a temporary or Downloads folder. It is started with no arguments.
//! - A program that is already running is not started again.
//! - A screen that is gone: the window goes to the first screen, cut down to fit.
//! - One restore at a time, with a time limit. Nothing is ever closed or deleted.

use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use serde::Serialize;

use crate::workspace::{Rect, SavedApp, SavedWindow, WinState};

/// How long to wait for the windows of started programs to appear.
const WAIT_MAX: Duration = Duration::from_secs(25);
/// After the first window of a program shows up, how long to wait for the rest of its windows.
const SETTLE: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Started, and its windows were looked for.
    Started,
    AlreadyOpen,
    /// The program's file is gone.
    Missing,
    /// Not allowed to start it (see `reason`).
    Refused,
    /// Windows would not start it.
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppResult {
    pub name: String,
    pub outcome: Outcome,
    /// Plain words for `Refused` and `Failed`.
    pub reason: Option<String>,
    pub windows_wanted: usize,
    pub windows_placed: usize,
}

/// A window that is on screen now.
#[derive(Debug, Clone)]
pub struct FoundWindow {
    pub hwnd: isize,
    /// Path of the program that owns it, in lower case.
    pub exe: String,
}

/// Everything that touches the real PC. Tests give a fake one, so every rule can be tried without opening a program.
pub trait Env {
    /// Paths (lower case) of the running programs.
    fn running_exes(&mut self) -> HashSet<String>;
    fn launch(&mut self, exe: &Path) -> io::Result<()>;
    fn windows(&mut self) -> Vec<FoundWindow>;
    fn monitors(&mut self) -> Vec<Rect>;
    /// Puts a window in place. False when Windows says no (for example a program running as administrator).
    fn place(&mut self, hwnd: isize, rect: Rect, state: WinState) -> bool;
    /// Time since the restore began.
    fn elapsed(&mut self) -> Duration;
    fn pause(&mut self, d: Duration);
}

/// Where programs may not be started from, and who is who.
pub struct Guard {
    pub windows_dir: Option<PathBuf>,
    pub own_pid: u32,
    /// Temporary and download folders: a program there is not "an app you use".
    pub untrusted_dirs: Vec<PathBuf>,
}

impl Guard {
    pub fn from_env() -> Guard {
        let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
        let mut untrusted = vec![std::env::temp_dir()];
        if let Some(home) = var("USERPROFILE").or_else(|| var("HOME")) {
            untrusted.push(home.join("Downloads"));
        }
        Guard { windows_dir: var("SystemRoot").or_else(|| var("windir")), own_pid: std::process::id(), untrusted_dirs: untrusted }
    }

    /// Why this program must not be started, or `None`.
    pub fn refuse(&self, app: &SavedApp) -> Option<&'static str> {
        let exe = Path::new(&app.exe);
        if !exe.is_absolute() {
            return Some("the saved path is not a full path");
        }
        let lower = app.exe.to_ascii_lowercase();
        if cfg!(windows) && !lower.ends_with(".exe") {
            return Some("it is not a program file (.exe)");
        }
        if let Some(why) =
            crate::closer::protected_reason(&app.name, 0, Some(exe), true, u32::MAX, self.windows_dir.as_deref())
        {
            return Some(why);
        }
        if self.untrusted_dirs.iter().any(|d| lower.starts_with(&d.to_string_lossy().to_ascii_lowercase())) {
            return Some("it is in a temporary or Downloads folder");
        }
        None
    }
}

/// Where a saved window should go now. The same place when the screens are the same; otherwise the same spot on the
/// same-numbered screen, or on the first screen when that one is gone, cut down to fit.
pub fn fit_rect(saved: Rect, saved_monitors: &[Rect], monitor: u32, now: &[Rect]) -> Rect {
    let Some(first) = now.first().copied() else { return saved };
    let index = if (monitor as usize) < now.len() { monitor as usize } else { 0 };
    let target = now[index];
    if saved_monitors.get(monitor as usize) == Some(&target) {
        return saved; // the same screen as before
    }
    let (dx, dy) = match saved_monitors.get(monitor as usize) {
        Some(src) => (saved.x - src.x, saved.y - src.y),
        None => (40, 40),
    };
    let target = if target.width > 0 && target.height > 0 { target } else { first };
    let width = saved.width.clamp(1, target.width);
    let height = saved.height.clamp(1, target.height);
    let x = (target.x + dx).clamp(target.x, target.x + target.width - width);
    let y = (target.y + dy).clamp(target.y, target.y + target.height - height);
    Rect { x, y, width, height }
}

struct Pending {
    result: usize,
    exe: String,
    wanted: Vec<SavedWindow>,
    placed: usize,
    /// Windows handled so far (placed or refused).
    tried: usize,
    first_seen: Option<Duration>,
    done: bool,
}

/// Starts the programs and puts their windows back. `apps` are the ticked ones, in the saved order.
pub fn run(apps: &[SavedApp], saved_monitors: &[Rect], env: &mut dyn Env, guard: &Guard) -> Vec<AppResult> {
    let baseline: HashSet<isize> = env.windows().into_iter().map(|w| w.hwnd).collect();
    let running = env.running_exes();
    let mut results: Vec<AppResult> = Vec::new();
    let mut pending: Vec<Pending> = Vec::new();

    for app in apps {
        let mut result = AppResult {
            name: app.name.clone(),
            outcome: Outcome::Started,
            reason: None,
            windows_wanted: app.windows.len(),
            windows_placed: 0,
        };
        let lower = app.exe.to_ascii_lowercase();
        if let Some(why) = guard.refuse(app) {
            result.outcome = Outcome::Refused;
            result.reason = Some(why.to_string());
        } else if running.contains(&lower) {
            result.outcome = Outcome::AlreadyOpen;
        } else if !Path::new(&app.exe).is_file() {
            result.outcome = Outcome::Missing;
            result.reason = Some("the program's file is not there any more".into());
        } else if let Err(e) = env.launch(Path::new(&app.exe)) {
            result.outcome = Outcome::Failed;
            result.reason = Some(format!("Windows would not start it ({e})"));
        } else {
            pending.push(Pending {
                result: results.len(),
                exe: lower,
                wanted: app.windows.clone(),
                placed: 0,
                tried: 0,
                first_seen: None,
                done: false,
            });
        }
        results.push(result);
    }

    let mut claimed: HashSet<isize> = HashSet::new();
    while pending.iter().any(|p| !p.done) {
        let now = env.elapsed();
        let found = env.windows();
        let monitors = env.monitors();
        for p in pending.iter_mut().filter(|p| !p.done) {
            let fresh: Vec<&FoundWindow> =
                found.iter().filter(|w| w.exe == p.exe && !baseline.contains(&w.hwnd) && !claimed.contains(&w.hwnd)).collect();
            if !fresh.is_empty() && p.first_seen.is_none() {
                p.first_seen = Some(now);
            }
            for w in fresh {
                let Some(saved) = p.wanted.get(p.tried) else { break };
                claimed.insert(w.hwnd);
                p.tried += 1;
                if env.place(w.hwnd, fit_rect(saved.rect, saved_monitors, saved.monitor, &monitors), saved.state) {
                    p.placed += 1;
                }
            }
            let settled = p.first_seen.is_some_and(|t| now.saturating_sub(t) >= SETTLE);
            if p.tried >= p.wanted.len() || settled || now >= WAIT_MAX {
                p.done = true;
            }
        }
        if pending.iter().all(|p| p.done) {
            break;
        }
        env.pause(POLL);
    }
    for p in &pending {
        results[p.result].windows_placed = p.placed;
    }
    results
}

// ------------------------------------------------------------------ the real PC

pub struct RealEnv {
    started: std::time::Instant,
}

impl RealEnv {
    pub fn new() -> RealEnv {
        RealEnv { started: std::time::Instant::now() }
    }
}

impl Default for RealEnv {
    fn default() -> Self {
        RealEnv::new()
    }
}

impl Env for RealEnv {
    fn running_exes(&mut self) -> HashSet<String> {
        crate::workspace::running_exes()
    }

    fn launch(&mut self, exe: &Path) -> io::Result<()> {
        use std::process::{Command, Stdio};
        // No arguments, in the program's own folder. We do not wait for it and never touch it again.
        let mut cmd = Command::new(exe);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        if let Some(dir) = exe.parent() {
            cmd.current_dir(dir);
        }
        cmd.spawn().map(drop)
    }

    fn windows(&mut self) -> Vec<FoundWindow> {
        crate::workspace::found_windows()
    }

    fn monitors(&mut self) -> Vec<Rect> {
        crate::workspace::enumerate_windows().1
    }

    fn place(&mut self, hwnd: isize, rect: Rect, state: WinState) -> bool {
        crate::workspace::place_window(hwnd, rect, state)
    }

    fn elapsed(&mut self) -> Duration {
        self.started.elapsed()
    }

    fn pause(&mut self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// Makes the real (or a test's own) environment for one restore.
pub type EnvFactory = Arc<dyn Fn() -> (Box<dyn Env + Send>, Guard) + Send + Sync>;

pub fn real_factory() -> EnvFactory {
    Arc::new(|| (Box::new(RealEnv::new()) as Box<dyn Env + Send>, Guard::from_env()))
}

// ------------------------------------------------------------------ one restore at a time, in the background

#[derive(Debug, Clone, Serialize)]
pub struct RestoreReport {
    pub finished_unix: u64,
    pub seconds: f64,
    pub results: Vec<AppResult>,
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub running: bool,
    pub report: Option<RestoreReport>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum StartError {
    AlreadyRunning,
    NoThread,
}

#[derive(Default)]
struct State {
    running: bool,
    report: Option<RestoreReport>,
}

#[derive(Clone, Default)]
pub struct Restorer {
    state: Arc<Mutex<State>>,
}

struct Done(Arc<Mutex<State>>);

impl Drop for Done {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).running = false;
    }
}

impl Restorer {
    pub fn status(&self) -> Status {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Status { running: s.running, report: s.report.clone() }
    }

    /// Starts a restore in the background. `env` and `guard` are the real ones, or a test's own.
    pub fn start(
        &self,
        apps: Vec<SavedApp>,
        saved_monitors: Vec<Rect>,
        mut env: Box<dyn Env + Send>,
        guard: Guard,
    ) -> Result<(), StartError> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.running {
            return Err(StartError::AlreadyRunning);
        }
        state.running = true;
        let shared = self.state.clone();
        let spawned = std::thread::Builder::new().name("workspace-restore".into()).spawn(move || {
            let _done = Done(shared.clone());
            let started = std::time::Instant::now();
            let results = run(&apps, &saved_monitors, env.as_mut(), &guard);
            let finished_unix =
                std::time::SystemTime::now().duration_since(std::time::SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            shared.lock().unwrap_or_else(|e| e.into_inner()).report =
                Some(RestoreReport { finished_unix, seconds: started.elapsed().as_secs_f64(), results });
        });
        if spawned.is_err() {
            state.running = false;
            return Err(StartError::NoThread);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, width: w, height: h }
    }

    fn sw(monitor: u32, x: i32, state: WinState) -> SavedWindow {
        SavedWindow { monitor, rect: r(x, 50, 800, 600), state }
    }

    fn app(name: &str, windows: Vec<SavedWindow>) -> SavedApp {
        SavedApp { name: name.into(), exe: format!("{}{name}.exe", base()), windows }
    }

    /// A folder that exists on this machine (the programs themselves are fake).
    fn base() -> String {
        let dir = std::env::temp_dir().join("rm-restore-fake");
        std::fs::create_dir_all(&dir).unwrap();
        format!("{}{}", dir.display(), std::path::MAIN_SEPARATOR)
    }

    fn make_files(apps: &[&SavedApp]) {
        for a in apps {
            std::fs::write(&a.exe, b"x").unwrap();
        }
    }

    fn guard() -> Guard {
        Guard { windows_dir: Some(PathBuf::from(r"C:\Windows")), own_pid: 1, untrusted_dirs: vec![] }
    }

    #[derive(Default)]
    struct Fake {
        running: HashSet<String>,
        launched: Vec<String>,
        fail_launch: HashSet<String>,
        /// (exe, windows to show per launch, after how many polls they appear)
        shows: Vec<(String, usize, u32)>,
        polls: u32,
        monitors: Vec<Rect>,
        placed: Vec<(isize, Rect, WinState)>,
        refuse_place: HashSet<isize>,
        clock: Duration,
        next_hwnd: isize,
        visible: Vec<FoundWindow>,
        pending_show: Vec<(String, usize, u32)>,
    }

    impl Env for Fake {
        fn running_exes(&mut self) -> HashSet<String> {
            self.running.clone()
        }
        fn launch(&mut self, exe: &Path) -> io::Result<()> {
            let key = exe.to_string_lossy().to_ascii_lowercase();
            if self.fail_launch.contains(&key) {
                return Err(io::Error::other("no"));
            }
            self.launched.push(key.clone());
            if let Some((_, n, after)) = self.shows.iter().find(|(e, _, _)| *e == key) {
                self.pending_show.push((key, *n, self.polls + after));
            }
            Ok(())
        }
        fn windows(&mut self) -> Vec<FoundWindow> {
            let polls = self.polls;
            let due: Vec<_> = self.pending_show.iter().filter(|(_, _, at)| *at <= polls).cloned().collect();
            self.pending_show.retain(|(_, _, at)| *at > polls);
            for (exe, n, _) in due {
                for _ in 0..n {
                    self.next_hwnd += 1;
                    self.visible.push(FoundWindow { hwnd: 1000 + self.next_hwnd, exe: exe.clone() });
                }
            }
            self.visible.clone()
        }
        fn monitors(&mut self) -> Vec<Rect> {
            self.monitors.clone()
        }
        fn place(&mut self, hwnd: isize, rect: Rect, state: WinState) -> bool {
            self.placed.push((hwnd, rect, state));
            !self.refuse_place.contains(&hwnd)
        }
        fn elapsed(&mut self) -> Duration {
            self.clock
        }
        fn pause(&mut self, d: Duration) {
            self.clock += d;
            self.polls += 1;
        }
    }

    fn screens() -> Vec<Rect> {
        vec![r(0, 0, 1920, 1080), r(1920, 0, 1920, 1080)]
    }

    // ---- where a window goes

    #[test]
    fn a_window_keeps_its_place_when_the_screens_are_the_same() {
        let s = screens();
        assert_eq!(fit_rect(r(100, 50, 800, 600), &s, 1, &s), r(100, 50, 800, 600));
    }

    #[test]
    fn a_window_of_a_missing_screen_moves_to_the_first_one_and_fits() {
        let saved_screens = screens();
        let now = vec![r(0, 0, 1366, 768)];
        // it was on the second screen, 100 px from its left edge, and bigger than the new screen
        let moved = fit_rect(r(2020, 50, 1800, 900), &saved_screens, 1, &now);
        assert_eq!(moved, r(0, 0, 1366, 768));
        // a small one keeps its offset on the first screen
        let small = fit_rect(r(2020, 50, 800, 600), &saved_screens, 1, &now);
        assert_eq!(small, r(100, 50, 800, 600));
        // a window that would fall off the right edge is pulled back in
        let edge = fit_rect(r(1900, 700, 800, 600), &saved_screens, 1, &now);
        assert!(edge.x + edge.width <= 1366 && edge.y + edge.height <= 768 && edge.x >= 0 && edge.y >= 0, "{edge:?}");
    }

    #[test]
    fn a_screen_with_another_size_keeps_the_window_inside_it() {
        let saved_screens = screens();
        let now = vec![r(0, 0, 1280, 720), r(1280, 0, 1280, 720)];
        let moved = fit_rect(r(1920 + 1000, 600, 800, 600), &saved_screens, 1, &now);
        assert!(moved.x >= 1280 && moved.x + moved.width <= 2560 && moved.y + moved.height <= 720, "{moved:?}");
        assert_eq!(fit_rect(r(5, 5, 50, 50), &saved_screens, 0, &[]), r(5, 5, 50, 50), "no screen information: unchanged");
    }

    // ---- the rules

    #[test]
    fn programs_that_must_not_start_are_refused_with_a_reason() {
        let g = Guard { windows_dir: Some(PathBuf::from(r"C:\Windows")), own_pid: 1, untrusted_dirs: vec![PathBuf::from(r"C:\Users\me\Downloads")] };
        let mk = |name: &str, exe: &str| SavedApp { name: name.into(), exe: exe.into(), windows: vec![] };
        if cfg!(windows) {
            assert!(g.refuse(&mk("notepad", r"C:\Windows\System32\notepad.exe")).is_some());
            assert!(g.refuse(&mk("explorer", r"C:\Apps\explorer.exe")).is_some());
            assert!(g.refuse(&mk("rust-monitor-server", r"C:\Apps\rust-monitor-server.exe")).is_some());
            assert!(g.refuse(&mk("setup", r"C:\Users\me\Downloads\setup.exe")).is_some());
            assert!(g.refuse(&mk("notes", r"C:\Apps\notes.txt")).is_some(), "not an .exe");
            assert!(g.refuse(&mk("rel", r"apps\rel.exe")).is_some(), "not a full path");
            assert!(g.refuse(&mk("code", r"C:\Apps\Code\Code.exe")).is_none());
        }
    }

    #[test]
    fn it_starts_what_is_ticked_skips_what_is_open_and_says_what_is_missing() {
        let open = app("open", vec![sw(0, 10, WinState::Normal)]);
        let fresh = app("fresh", vec![sw(0, 10, WinState::Normal), sw(1, 100, WinState::Maximized)]);
        let gone = app("gone", vec![sw(0, 10, WinState::Normal)]);
        let broken = app("broken", vec![sw(0, 10, WinState::Normal)]);
        make_files(&[&open, &fresh, &broken]); // "gone" has no file
        let mut env = Fake { monitors: screens(), ..Default::default() };
        env.running.insert(open.exe.to_ascii_lowercase());
        env.fail_launch.insert(broken.exe.to_ascii_lowercase());
        env.shows.push((fresh.exe.to_ascii_lowercase(), 2, 2));
        let results = run(&[open.clone(), fresh.clone(), gone, broken], &screens(), &mut env, &guard());
        assert_eq!(results.iter().map(|r| r.outcome).collect::<Vec<_>>(), vec![Outcome::AlreadyOpen, Outcome::Started, Outcome::Missing, Outcome::Failed]);
        assert_eq!(env.launched, vec![fresh.exe.to_ascii_lowercase()], "only the one that was needed was started");
        assert_eq!((results[1].windows_wanted, results[1].windows_placed), (2, 2));
        assert!(results[2].reason.is_some() && results[3].reason.as_deref().unwrap().contains("would not start"));
        // each window went to its own saved place and state
        assert_eq!(env.placed.len(), 2);
        assert_eq!((env.placed[0].1, env.placed[0].2), (r(10, 50, 800, 600), WinState::Normal));
        assert_eq!((env.placed[1].1, env.placed[1].2), (r(100, 50, 800, 600), WinState::Maximized));
    }

    #[test]
    fn windows_that_were_already_there_are_never_moved() {
        let a = app("editor", vec![sw(0, 10, WinState::Normal)]);
        make_files(&[&a]);
        let mut env = Fake { monitors: screens(), ..Default::default() };
        // the same program already has a window open (from another copy): it is in the baseline
        env.visible.push(FoundWindow { hwnd: 7, exe: a.exe.to_ascii_lowercase() });
        env.shows.push((a.exe.to_ascii_lowercase(), 1, 1));
        let results = run(&[a], &screens(), &mut env, &guard());
        assert_eq!(results[0].windows_placed, 1);
        assert!(env.placed.iter().all(|(h, _, _)| *h != 7), "the old window is left alone");
    }

    #[test]
    fn a_program_that_never_shows_a_window_does_not_hang_the_restore() {
        let a = app("quiet", vec![sw(0, 10, WinState::Normal)]);
        make_files(&[&a]);
        let mut env = Fake { monitors: screens(), ..Default::default() };
        let results = run(&[a], &screens(), &mut env, &guard());
        assert_eq!((results[0].outcome, results[0].windows_placed), (Outcome::Started, 0));
        assert!(env.clock <= WAIT_MAX + POLL, "it gave up at the time limit: {:?}", env.clock);
    }

    #[test]
    fn fewer_windows_than_saved_are_placed_after_a_short_wait_and_a_refused_window_is_not_counted() {
        let a = app("tool", vec![sw(0, 10, WinState::Normal), sw(0, 20, WinState::Normal), sw(0, 30, WinState::Normal)]);
        make_files(&[&a]);
        let mut env = Fake { monitors: screens(), ..Default::default() };
        env.shows.push((a.exe.to_ascii_lowercase(), 2, 1)); // only two windows ever appear
        env.refuse_place.insert(1001); // Windows refuses the first one (for example it runs as administrator)
        let results = run(&[a], &screens(), &mut env, &guard());
        assert_eq!((results[0].windows_wanted, results[0].windows_placed), (3, 1));
        assert!(env.clock < Duration::from_secs(6), "it stopped waiting soon after the windows settled: {:?}", env.clock);
    }

    #[test]
    fn two_programs_never_claim_the_same_window() {
        let a = app("one", vec![sw(0, 10, WinState::Normal)]);
        let b = app("two", vec![sw(0, 20, WinState::Normal)]);
        make_files(&[&a, &b]);
        let mut env = Fake { monitors: screens(), ..Default::default() };
        env.shows.push((a.exe.to_ascii_lowercase(), 1, 1));
        env.shows.push((b.exe.to_ascii_lowercase(), 1, 1));
        let results = run(&[a, b], &screens(), &mut env, &guard());
        assert_eq!((results[0].windows_placed, results[1].windows_placed), (1, 1));
        let handles: HashSet<isize> = env.placed.iter().map(|p| p.0).collect();
        assert_eq!(handles.len(), 2);
    }

    #[cfg(windows)]
    #[test]
    fn the_real_launcher_starts_a_program_with_no_arguments_and_reports_a_missing_one() {
        // a harmless console program (ping prints its help and ends): copied, so the real one is never involved
        let dir = std::env::temp_dir().join(format!("rm-launch-{}", crate::auth::random_hex(5)));
        std::fs::create_dir_all(&dir).unwrap();
        let copy = dir.join("rm-launch-test.exe");
        let ping = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32").join("PING.EXE");
        std::fs::copy(ping, &copy).unwrap();
        let mut env = RealEnv::new();
        env.launch(&copy).unwrap();
        assert!(env.launch(&dir.join("not-there.exe")).is_err());
        std::thread::sleep(Duration::from_millis(1500)); // let it end before its file is removed
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_one_restore_at_a_time_and_the_report_is_kept() {
        let a = app("solo", vec![sw(0, 10, WinState::Normal)]);
        make_files(&[&a]);
        let restorer = Restorer::default();
        let mut fake = Fake { monitors: screens(), ..Default::default() };
        fake.shows.push((a.exe.to_ascii_lowercase(), 1, 1));
        restorer.start(vec![a.clone()], screens(), Box::new(fake), guard()).unwrap();
        assert_eq!(
            restorer.start(vec![a], screens(), Box::new(Fake::default()), guard()),
            Err(StartError::AlreadyRunning)
        );
        for _ in 0..200 {
            if !restorer.status().running {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let status = restorer.status();
        assert!(!status.running);
        assert_eq!(status.report.unwrap().results[0].windows_placed, 1);
    }
}

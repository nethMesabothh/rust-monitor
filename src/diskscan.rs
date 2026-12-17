//! Disk helper: which folders and files use the most space?
//!
//! READ ONLY: it looks at names and sizes, never opens a file's contents, and has no code that
//! deletes, moves or changes anything. It is polite to the PC: it runs only when asked, on one
//! thread in the lowest priority, one scan at a time, with a time limit, and it never follows
//! shortcuts (symlinks / junctions), so it cannot loop.

use std::{
    cmp::Reverse,
    collections::BinaryHeap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

/// How many folders and files are reported.
pub const TOP_N: usize = 15;
/// Folders are reported down to this depth below the scanned folder (the scanned folder is 0).
const FOLDER_DEPTH: usize = 3;
/// The time and size limits of one scan.
pub const TIME_LIMIT: Duration = Duration::from_secs(120);
pub const ENTRY_LIMIT: u64 = 10_000_000;
/// The clock and the limits are checked once per this many items (cheap, but not free).
const CHECK_EVERY: u64 = 256;

/// Where to look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Root {
    /// Your user folder (Downloads, Documents, AppData ...). Quick.
    Home,
    /// The whole system drive. Slower.
    System,
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub time: Duration,
    pub entries: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { time: TIME_LIMIT, entries: ENTRY_LIMIT }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SizeEntry {
    pub path: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScanResult {
    pub root: String,
    /// When it finished (seconds since 1970).
    pub finished_unix: u64,
    pub seconds: f64,
    /// Everything that was counted (all files, in all folders that could be read).
    pub total_bytes: u64,
    pub entries_seen: u64,
    /// Folders or files that could not be read (no permission and the like).
    pub skipped: u64,
    /// Set when the scan did not finish: the numbers are then only part of the picture.
    pub stopped_early: Option<String>,
    pub folders: Vec<SizeEntry>,
    pub files: Vec<SizeEntry>,
}

/// Keeps only the `n` biggest items, however many are offered.
struct TopN {
    n: usize,
    heap: BinaryHeap<Reverse<(u64, String)>>,
}

impl TopN {
    fn new(n: usize) -> Self {
        TopN { n, heap: BinaryHeap::new() }
    }

    fn offer(&mut self, bytes: u64, path: &Path) {
        if self.heap.len() < self.n {
            self.heap.push(Reverse((bytes, path.display().to_string())));
        } else if self.heap.peek().is_some_and(|Reverse((smallest, _))| bytes > *smallest) {
            self.heap.pop();
            self.heap.push(Reverse((bytes, path.display().to_string())));
        }
    }

    /// Biggest first; equal sizes are ordered by path so the answer is always the same.
    fn into_sorted(self) -> Vec<SizeEntry> {
        let mut all: Vec<_> = self.heap.into_iter().map(|Reverse((bytes, path))| SizeEntry { path, bytes }).collect();
        all.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
        all
    }
}

/// Shortcuts and cloud placeholders are not counted: a shortcut would count things twice (or loop),
/// and a "online-only" cloud file takes no space on this disk although it reports a size.
pub(crate) fn skip_entry(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x0400; // junctions and other special links
        const OFFLINE: u32 = 0x1000;
        const RECALL_ON_OPEN: u32 = 0x0004_0000;
        const RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
        if meta.file_attributes() & (REPARSE_POINT | OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0 {
            return true;
        }
    }
    false
}

struct Frame {
    path: PathBuf,
    depth: usize,
    total: u64,
    reader: fs::ReadDir,
}

/// Walks `root` and reports. `progress` is updated while it runs (items seen so far).
/// A stack instead of recursion: a very deep folder tree cannot overflow the program's stack.
pub fn scan(root: &Path, limits: &Limits, progress: &AtomicU64) -> ScanResult {
    let started = Instant::now();
    let (mut folders, mut files) = (TopN::new(TOP_N), TopN::new(TOP_N));
    let (mut seen, mut skipped, mut grand_total) = (0u64, 0u64, 0u64);
    let mut stopped: Option<String> = None;
    let mut stack: Vec<Frame> = Vec::new();

    match fs::read_dir(root) {
        Ok(reader) => stack.push(Frame { path: root.to_path_buf(), depth: 0, total: 0, reader }),
        Err(e) => stopped = Some(format!("cannot read {}: {e}", root.display())),
    }

    while let Some(frame) = stack.last_mut() {
        if stopped.is_none() && seen.is_multiple_of(CHECK_EVERY) {
            if started.elapsed() >= limits.time {
                stopped = Some(format!("time limit ({} s)", limits.time.as_secs()));
            } else if seen >= limits.entries {
                stopped = Some(format!("more than {} items", limits.entries));
            }
        }
        // After a stop the open folders are closed one by one, so their partial sizes still count.
        let next = if stopped.is_some() { None } else { frame.reader.next() };
        match next {
            None => {
                let done = stack.pop().expect("a frame was just used");
                match stack.last_mut() {
                    Some(parent) => parent.total += done.total,
                    None => grand_total = done.total,
                }
                if (1..=FOLDER_DEPTH).contains(&done.depth) {
                    folders.offer(done.total, &done.path);
                }
            }
            Some(Err(_)) => skipped += 1,
            Some(Ok(entry)) => {
                seen += 1;
                if seen.is_multiple_of(CHECK_EVERY) {
                    progress.store(seen, Ordering::Relaxed);
                }
                // `DirEntry::metadata` does NOT follow links: a link shows up as a link.
                let Ok(meta) = entry.metadata() else {
                    skipped += 1;
                    continue;
                };
                if skip_entry(&meta) {
                    continue;
                }
                if meta.is_dir() {
                    let depth = frame.depth + 1;
                    if cfg!(unix) && depth == 1 && root == Path::new("/") && is_virtual_dir(&entry.file_name()) {
                        continue; // /proc and friends are not files on the disk
                    }
                    match fs::read_dir(entry.path()) {
                        Ok(reader) => stack.push(Frame { path: entry.path(), depth, total: 0, reader }),
                        Err(_) => skipped += 1,
                    }
                } else if meta.is_file() {
                    frame.total += meta.len();
                    files.offer(meta.len(), &entry.path());
                }
            }
        }
    }
    progress.store(seen, Ordering::Relaxed);

    ScanResult {
        root: root.display().to_string(),
        finished_unix: SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        seconds: started.elapsed().as_secs_f64(),
        total_bytes: grand_total,
        entries_seen: seen,
        skipped,
        stopped_early: stopped,
        folders: folders.into_sorted(),
        files: files.into_sorted(),
    }
}

fn is_virtual_dir(name: &std::ffi::OsStr) -> bool {
    matches!(name.to_str(), Some("proc" | "sys" | "dev" | "run"))
}

// ------------------------------------------------------------------ one scan at a time, in the background

#[derive(Debug, PartialEq, Eq)]
pub enum StartError {
    AlreadyRunning,
    NoSuchFolder,
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub running: bool,
    /// Which scan is running (or `None`).
    pub root: Option<Root>,
    /// Items looked at so far in the running scan.
    pub entries_seen: u64,
    /// The last finished scan, if any (kept in memory only).
    pub result: Option<ScanResult>,
}

#[derive(Default)]
struct State {
    running: Option<Root>,
    last: Option<ScanResult>,
}

struct Shared {
    state: Mutex<State>,
    progress: AtomicU64,
    /// Folders to scan. `None` = the real user folder and system drive. Tests put temp folders here.
    roots: Mutex<Option<(PathBuf, PathBuf)>>,
    limits: Mutex<Limits>,
}

/// Cheap to clone (one pointer). Lives inside the server state.
#[derive(Clone)]
pub struct Scanner {
    shared: Arc<Shared>,
}

impl Default for Scanner {
    fn default() -> Self {
        Scanner {
            shared: Arc::new(Shared {
                state: Mutex::new(State::default()),
                progress: AtomicU64::new(0),
                roots: Mutex::new(None),
                limits: Mutex::new(Limits::default()),
            }),
        }
    }
}

/// Clears "running" when the scan thread ends, even if it panicked: a crashed scan must not block the next one.
struct Done(Arc<Shared>);

impl Drop for Done {
    fn drop(&mut self) {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner()).running = None;
    }
}

#[cfg(windows)]
pub(crate) fn lower_priority() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
    // "Background mode": lowest CPU AND disk priority for this thread, so the PC stays responsive.
    // SAFETY: plain system call on the current thread; the result only matters as a best effort.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
}

#[cfg(not(windows))]
pub(crate) fn lower_priority() {}

fn real_root(root: Root) -> Option<PathBuf> {
    match root {
        Root::Home => std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from),
        Root::System => {
            if cfg!(windows) {
                let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
                Some(PathBuf::from(format!("{drive}\\")))
            } else {
                Some(PathBuf::from("/"))
            }
        }
    }
}

impl Scanner {
    /// Use these folders instead of the real ones (tests).
    pub fn use_roots(&self, home: PathBuf, system: PathBuf) {
        *self.shared.roots.lock().unwrap_or_else(|e| e.into_inner()) = Some((home, system));
    }

    pub fn use_limits(&self, limits: Limits) {
        *self.shared.limits.lock().unwrap_or_else(|e| e.into_inner()) = limits;
    }

    pub fn status(&self) -> Status {
        let state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        Status {
            running: state.running.is_some(),
            root: state.running,
            entries_seen: if state.running.is_some() { self.shared.progress.load(Ordering::Relaxed) } else { 0 },
            result: state.last.clone(),
        }
    }

    fn resolve(&self, root: Root) -> Option<PathBuf> {
        match &*self.shared.roots.lock().unwrap_or_else(|e| e.into_inner()) {
            Some((home, system)) => Some(if root == Root::Home { home.clone() } else { system.clone() }),
            None => real_root(root),
        }
    }

    /// Starts a scan in the background. Refused while another one runs.
    pub fn start(&self, root: Root) -> Result<(), StartError> {
        let path = self.resolve(root).ok_or(StartError::NoSuchFolder)?;
        let limits = *self.shared.limits.lock().unwrap_or_else(|e| e.into_inner());
        self.start_job(root, move |progress| scan(&path, &limits, progress))
    }

    /// The scan itself is passed in, so a test can hold a "scan" open without a huge folder tree.
    fn start_job(
        &self,
        root: Root,
        job: impl FnOnce(&AtomicU64) -> ScanResult + Send + 'static,
    ) -> Result<(), StartError> {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.running.is_some() {
            return Err(StartError::AlreadyRunning);
        }
        state.running = Some(root);
        self.shared.progress.store(0, Ordering::Relaxed);
        let shared = self.shared.clone();
        let spawned = std::thread::Builder::new().name("disk-scan".into()).spawn(move || {
            let _done = Done(shared.clone());
            lower_priority();
            let result = job(&shared.progress);
            shared.state.lock().unwrap_or_else(|e| e.into_inner()).last = Some(result);
        });
        if spawned.is_err() {
            state.running = None;
            return Err(StartError::NoSuchFolder); // no thread available: treated as "cannot start"
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::random_hex;
    use std::sync::mpsc;

    fn temp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("rm-disk-{}", random_hex(6)));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn file(path: &Path, bytes: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![7u8; bytes]).unwrap();
    }

    fn quick(root: &Path) -> ScanResult {
        scan(root, &Limits::default(), &AtomicU64::new(0))
    }

    fn names(list: &[SizeEntry], root: &Path) -> Vec<(String, u64)> {
        list.iter()
            .map(|e| (Path::new(&e.path).strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), e.bytes))
            .collect()
    }

    #[test]
    fn sizes_are_added_up_per_folder_and_sorted_biggest_first() {
        let d = temp();
        file(&d.join("a/one.bin"), 100);
        file(&d.join("a/two.bin"), 200);
        file(&d.join("b/c/deep.bin"), 50);
        file(&d.join("big.bin"), 1000);
        let r = quick(&d);

        assert_eq!(r.total_bytes, 1350);
        assert_eq!(r.entries_seen, 7, "3 folders (a, b, b/c) and 4 files");
        assert_eq!(r.stopped_early, None);
        assert_eq!(names(&r.folders, &d), [("a".into(), 300), ("b".into(), 50), ("b/c".into(), 50)]);
        assert_eq!(
            names(&r.files, &d),
            [("big.bin".into(), 1000), ("a/two.bin".into(), 200), ("a/one.bin".into(), 100), ("b/c/deep.bin".into(), 50)]
        );
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn only_the_biggest_few_are_kept() {
        let d = temp();
        for i in 0..(TOP_N + 10) {
            file(&d.join(format!("f{i:02}.bin")), (i + 1) * 10);
        }
        let r = quick(&d);
        assert_eq!(r.files.len(), TOP_N);
        assert_eq!(r.files[0].bytes, (TOP_N as u64 + 10) * 10, "the biggest first");
        assert!(r.files.windows(2).all(|w| w[0].bytes >= w[1].bytes));
        assert_eq!(r.files.last().unwrap().bytes, 11 * 10, "the 15th biggest of 25");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn folders_are_reported_only_down_to_three_levels() {
        let d = temp();
        file(&d.join("l1/l2/l3/l4/l5/deep.bin"), 500);
        let r = quick(&d);
        let folders: Vec<_> = names(&r.folders, &d).into_iter().map(|(p, _)| p).collect();
        assert_eq!(folders, ["l1", "l1/l2", "l1/l2/l3"], "l4 and l5 are too deep, but their bytes count in l3");
        assert!(r.folders.iter().all(|f| f.bytes == 500));
        assert_eq!(r.total_bytes, 500);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_zero_time_limit_stops_at_once_and_says_so() {
        let d = temp();
        for i in 0..50 {
            file(&d.join(format!("d{i}/x.bin")), 10);
        }
        let r = scan(&d, &Limits { time: Duration::ZERO, entries: u64::MAX }, &AtomicU64::new(0));
        assert!(r.stopped_early.as_deref().unwrap().contains("time limit"), "{:?}", r.stopped_early);
        assert_eq!(r.entries_seen, 0);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_item_limit_stops_the_scan_and_keeps_what_was_counted() {
        let d = temp();
        for i in 0..(CHECK_EVERY as usize * 3) {
            file(&d.join(format!("f{i}.bin")), 10);
        }
        let r = scan(&d, &Limits { time: Duration::from_secs(60), entries: CHECK_EVERY }, &AtomicU64::new(0));
        assert!(r.stopped_early.as_deref().unwrap().contains("items"), "{:?}", r.stopped_early);
        assert!(r.entries_seen >= CHECK_EVERY && r.entries_seen < CHECK_EVERY * 3);
        assert_eq!(r.total_bytes, r.entries_seen * 10, "the partial count is still added up");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_folder_that_cannot_be_read_is_reported_not_a_crash() {
        let r = quick(Path::new("this-folder-does-not-exist-4711"));
        assert!(r.stopped_early.as_deref().unwrap().contains("cannot read"));
        assert_eq!((r.total_bytes, r.entries_seen), (0, 0));
        assert!(r.folders.is_empty() && r.files.is_empty());
    }

    /// A link back to the parent would make a scanner that follows links run forever and count everything twice.
    #[cfg(unix)]
    #[test]
    fn symlinks_are_not_followed() {
        let d = temp();
        file(&d.join("real/data.bin"), 100);
        std::os::unix::fs::symlink(&d, d.join("real/loop")).unwrap();
        std::os::unix::fs::symlink(d.join("real/data.bin"), d.join("alias.bin")).unwrap();
        let r = quick(&d);
        assert_eq!(r.total_bytes, 100, "counted once");
        assert_eq!(r.stopped_early, None);
        fs::remove_dir_all(d).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn junctions_are_not_followed() {
        let d = temp();
        file(&d.join("real/data.bin"), 100);
        let link = d.join("real/loop");
        // The temp path may contain "(" or ")" (user names do): quote the paths for cmd.exe.
        use std::os::windows::process::CommandExt;
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .raw_arg(format!("\"{}\"", link.display()))
            .raw_arg(format!("\"{}\"", d.display()))
            .output()
            .expect("cmd");
        assert!(made.status.success(), "mklink failed: {}{}", String::from_utf8_lossy(&made.stdout), String::from_utf8_lossy(&made.stderr));
        let r = quick(&d);
        assert_eq!(r.total_bytes, 100, "counted once, no endless loop");
        assert_eq!(r.stopped_early, None);
        // remove the junction itself first so nothing is ever deleted through it
        fs::remove_dir(&link).unwrap();
        fs::remove_dir_all(d).unwrap();
    }

    fn fake_result(root: &str) -> ScanResult {
        ScanResult {
            root: root.into(),
            finished_unix: 1,
            seconds: 0.1,
            total_bytes: 5,
            entries_seen: 1,
            skipped: 0,
            stopped_early: None,
            folders: vec![],
            files: vec![],
        }
    }

    #[test]
    fn only_one_scan_runs_at_a_time_and_the_result_is_kept() {
        let scanner = Scanner::default();
        assert!(!scanner.status().running);
        assert!(scanner.status().result.is_none());

        let (release, hold) = mpsc::channel::<()>();
        scanner.start_job(Root::Home, move |_| {
            hold.recv().unwrap(); // the "scan" waits here
            fake_result("first")
        }).unwrap();

        let busy = scanner.status();
        assert!(busy.running);
        assert_eq!(busy.root, Some(Root::Home));
        assert_eq!(scanner.start_job(Root::System, |_| fake_result("second")), Err(StartError::AlreadyRunning));

        release.send(()).unwrap();
        let started = Instant::now();
        while scanner.status().running {
            assert!(started.elapsed() < Duration::from_secs(10), "the scan never finished");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(scanner.status().result.unwrap().root, "first");
        // now the next one is allowed
        scanner.start_job(Root::System, |_| fake_result("next")).unwrap();
    }

    #[test]
    fn a_scan_that_panics_does_not_block_the_next_one() {
        let scanner = Scanner::default();
        scanner.start_job(Root::Home, |_| panic!("boom")).unwrap();
        let started = Instant::now();
        while scanner.status().running {
            assert!(started.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(10));
        }
        scanner.start_job(Root::Home, |_| fake_result("ok")).unwrap();
    }

    #[test]
    fn the_scanner_uses_the_folders_it_was_given() {
        let (home, system) = (temp(), temp());
        file(&home.join("h.bin"), 11);
        file(&system.join("s.bin"), 22);
        let scanner = Scanner::default();
        scanner.use_roots(home.clone(), system.clone());
        scanner.start(Root::System).unwrap();
        let started = Instant::now();
        while scanner.status().running {
            assert!(started.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(10));
        }
        let result = scanner.status().result.unwrap();
        assert_eq!(result.total_bytes, 22);
        assert_eq!(result.root, system.display().to_string());
        fs::remove_dir_all(home).unwrap();
        fs::remove_dir_all(system).unwrap();
    }
}

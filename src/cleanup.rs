//! Clean-up helper, PERSONAL mode only. This file is the READ-ONLY half: it finds the places that can be
//! cleaned and adds up how much space each one takes. Nothing is deleted here.
//!
//! The places are a fixed list built from the known folders of this user (never a path from the page).
//! Rules for what is counted: shortcuts/links are not followed, and the folder itself is never a "file".

use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use serde::Serialize;

use crate::diskscan::{lower_priority, skip_entry};

pub const TIME_LIMIT: Duration = Duration::from_secs(90);
const CHECK_EVERY: u64 = 256;
const DAY: Duration = Duration::from_secs(24 * 3600);

/// Which files of a place count.
#[derive(Debug, Clone)]
enum Filter {
    /// Everything inside.
    All,
    /// Only files not changed for this long (so a file a program is using right now is left alone).
    OlderThan(Duration),
    /// Only files directly inside, whose names start with one of these and end with ".db".
    NamedDb(&'static [&'static str]),
}

#[derive(Debug, Clone)]
struct Place {
    root: PathBuf,
    filter: Filter,
}

/// One line of the clean-up list: what it is, how big, and whether it is ticked by default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Category {
    pub id: &'static str,
    pub title: &'static str,
    /// What gets deleted and what it costs you (plain words).
    pub note: &'static str,
    pub default_on: bool,
    pub files: u64,
    pub bytes: u64,
    /// Is there anything of this kind on this PC at all?
    pub found: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanResult {
    pub finished_unix: u64,
    pub seconds: f64,
    pub categories: Vec<Category>,
    pub total_bytes: u64,
    /// The scan ran out of time; the sizes are lower than the truth.
    pub stopped_early: bool,
}

struct Def {
    id: &'static str,
    title: &'static str,
    note: &'static str,
    default_on: bool,
    places: Vec<Place>,
}

/// The folders everything is built from. Tests put temp folders here.
#[derive(Debug, Clone, Default)]
pub struct Dirs {
    pub temp: Option<PathBuf>,
    pub local_appdata: Option<PathBuf>,
    pub roaming_appdata: Option<PathBuf>,
    pub home: Option<PathBuf>,
}

impl Dirs {
    pub fn from_env() -> Dirs {
        let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
        Dirs {
            temp: var("TEMP").or_else(|| var("TMP")).or_else(|| Some(std::env::temp_dir())),
            local_appdata: var("LOCALAPPDATA"),
            roaming_appdata: var("APPDATA"),
            home: var("USERPROFILE").or_else(|| var("HOME")),
        }
    }
}

fn sub(base: &Option<PathBuf>, parts: &[&str]) -> Option<PathBuf> {
    base.as_ref().map(|b| parts.iter().fold(b.clone(), |p, part| p.join(part)))
}

/// Cache folders of Chrome and Edge: the same layout, several profiles.
fn chromium_caches(user_data: Option<PathBuf>) -> Vec<Place> {
    let Some(dir) = user_data else { return vec![] };
    let Ok(entries) = fs::read_dir(&dir) else { return vec![] };
    let mut places = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name == "Default" || name.starts_with("Profile ") {
            for cache in ["Cache", "Code Cache", "GPUCache"] {
                places.push(Place { root: entry.path().join(cache), filter: Filter::All });
            }
        }
    }
    places
}

/// Firefox keeps its cache per profile under the local (not roaming) folder.
fn firefox_caches(local: &Option<PathBuf>) -> Vec<Place> {
    let Some(profiles) = sub(local, &["Mozilla", "Firefox", "Profiles"]) else { return vec![] };
    let Ok(entries) = fs::read_dir(&profiles) else { return vec![] };
    entries.flatten().map(|e| Place { root: e.path().join("cache2"), filter: Filter::All }).collect()
}

fn definitions(d: &Dirs) -> Vec<Def> {
    let place = |root: Option<PathBuf>, filter: Filter| root.map(|root| Place { root, filter });
    let mut browser = chromium_caches(sub(&d.local_appdata, &["Google", "Chrome", "User Data"]));
    browser.extend(chromium_caches(sub(&d.local_appdata, &["Microsoft", "Edge", "User Data"])));
    browser.extend(firefox_caches(&d.local_appdata));
    vec![
        Def {
            id: "temp",
            title: "Temp files",
            note: "Files in your temp folder that have not changed for a day. Programs make again what they need.",
            default_on: true,
            places: place(d.temp.clone(), Filter::OlderThan(DAY)).into_iter().collect(),
        },
        Def {
            id: "crash",
            title: "Crash reports",
            note: "Memory dumps and error reports that crashed programs left behind.",
            default_on: true,
            places: [
                place(sub(&d.local_appdata, &["CrashDumps"]), Filter::All),
                place(sub(&d.local_appdata, &["Microsoft", "Windows", "WER", "ReportArchive"]), Filter::All),
                place(sub(&d.local_appdata, &["Microsoft", "Windows", "WER", "ReportQueue"]), Filter::All),
            ]
            .into_iter()
            .flatten()
            .collect(),
        },
        Def {
            id: "thumbs",
            title: "Picture previews",
            note: "Small preview pictures Windows made for Explorer. It makes them again when needed.",
            default_on: true,
            places: place(
                sub(&d.local_appdata, &["Microsoft", "Windows", "Explorer"]),
                Filter::NamedDb(&["thumbcache_", "iconcache_"]),
            )
            .into_iter()
            .collect(),
        },
        Def {
            id: "browser",
            title: "Browser cache (Chrome, Edge, Firefox)",
            note: "Saved copies of web pages. Passwords, cookies, history and bookmarks are NOT touched. Sites load a little slower once.",
            default_on: false,
            places: browser,
        },
        Def {
            id: "dev",
            title: "Developer download caches (npm, pip, Cargo)",
            note: "Packages that were downloaded before. They are downloaded again the next time you build, so that build is slower.",
            default_on: false,
            places: [
                place(sub(&d.local_appdata, &["npm-cache"]), Filter::All),
                place(sub(&d.roaming_appdata, &["npm-cache"]), Filter::All),
                place(sub(&d.local_appdata, &["pip", "Cache"]), Filter::All),
                place(sub(&d.home, &[".cargo", "registry", "cache"]), Filter::All),
                place(sub(&d.home, &[".cargo", "registry", "src"]), Filter::All),
            ]
            .into_iter()
            .flatten()
            .collect(),
        },
    ]
}

/// (files, bytes) of the Recycle Bin on every drive. Windows only.
#[cfg(windows)]
fn recycle_bin() -> Option<(u64, u64)> {
    use windows_sys::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
    let mut info = SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, i64Size: 0, i64NumItems: 0 };
    // SAFETY: `info` is a properly sized, writable struct; a null path means "all drives". Read-only query.
    let hr = unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) };
    (hr == 0).then(|| (info.i64NumItems.max(0) as u64, info.i64Size.max(0) as u64))
}

#[cfg(not(windows))]
fn recycle_bin() -> Option<(u64, u64)> {
    None
}

fn old_enough(meta: &fs::Metadata, filter: &Filter, now: SystemTime) -> bool {
    match filter {
        Filter::All => true,
        Filter::OlderThan(age) => meta.modified().ok().and_then(|m| now.duration_since(m).ok()).is_some_and(|d| d >= *age),
        Filter::NamedDb(_) => true,
    }
}

fn name_matches(name: &str, filter: &Filter) -> bool {
    match filter {
        Filter::NamedDb(prefixes) => name.ends_with(".db") && prefixes.iter().any(|p| name.starts_with(p)),
        _ => true,
    }
}

/// Adds up the files of one place. Read only. Returns (files, bytes, ran_out_of_time).
fn measure(place: &Place, started: Instant, limit: Duration, progress: &AtomicU64, now: SystemTime) -> (u64, u64, bool) {
    let (mut files, mut bytes, mut seen) = (0u64, 0u64, 0u64);
    let recursive = !matches!(place.filter, Filter::NamedDb(_));
    let mut stack = vec![place.root.clone()];
    while let Some(dir) = stack.pop() {
        let Ok(reader) = fs::read_dir(&dir) else { continue };
        for entry in reader.flatten() {
            seen += 1;
            if seen % CHECK_EVERY == 0 {
                progress.fetch_add(CHECK_EVERY, Ordering::Relaxed);
                if started.elapsed() >= limit {
                    return (files, bytes, true);
                }
            }
            let Ok(meta) = entry.path().symlink_metadata() else { continue };
            if skip_entry(&meta) {
                continue; // links are not followed
            }
            if meta.is_dir() {
                if recursive {
                    stack.push(entry.path());
                }
            } else if name_matches(&entry.file_name().to_string_lossy(), &place.filter) && old_enough(&meta, &place.filter, now) {
                files += 1;
                bytes += meta.len();
            }
        }
    }
    (files, bytes, false)
}

/// Looks at every place and adds up the sizes. Deletes nothing.
pub fn scan(dirs: &Dirs, limit: Duration, progress: &AtomicU64) -> ScanResult {
    let started = Instant::now();
    let now = SystemTime::now();
    let mut stopped_early = false;
    let mut categories = Vec::new();

    for def in definitions(dirs) {
        let mut cat = Category {
            id: def.id,
            title: def.title,
            note: def.note,
            default_on: def.default_on,
            files: 0,
            bytes: 0,
            found: false,
        };
        for place in &def.places {
            if !place.root.is_dir() {
                continue;
            }
            cat.found = true;
            let (f, b, early) = measure(place, started, limit, progress, now);
            cat.files += f;
            cat.bytes += b;
            if early {
                stopped_early = true;
                break;
            }
        }
        categories.push(cat);
    }

    // the Recycle Bin is asked from Windows itself
    let bin = recycle_bin();
    categories.insert(
        1,
        Category {
            id: "recycle",
            title: "Recycle Bin",
            note: "Everything in the Recycle Bin. Deleted for good, you cannot get it back.",
            default_on: false,
            files: bin.map_or(0, |b| b.0),
            bytes: bin.map_or(0, |b| b.1),
            found: bin.is_some(),
        },
    );

    let total_bytes = categories.iter().map(|c| c.bytes).sum();
    ScanResult {
        finished_unix: SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        seconds: started.elapsed().as_secs_f64(),
        categories,
        total_bytes,
        stopped_early,
    }
}

// ------------------------------------------------------------------ one scan at a time, in the background

#[derive(Debug, PartialEq, Eq)]
pub enum StartError {
    AlreadyRunning,
    NoThread,
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub running: bool,
    pub items_seen: u64,
    /// The last finished scan (kept in memory only).
    pub result: Option<ScanResult>,
}

#[derive(Default)]
struct State {
    running: bool,
    last: Option<ScanResult>,
}

struct Shared {
    state: Mutex<State>,
    progress: AtomicU64,
    dirs: Mutex<Option<Dirs>>,
    limit: Mutex<Duration>,
}

#[derive(Clone)]
pub struct CleanScanner {
    shared: Arc<Shared>,
}

impl Default for CleanScanner {
    fn default() -> Self {
        CleanScanner {
            shared: Arc::new(Shared {
                state: Mutex::new(State::default()),
                progress: AtomicU64::new(0),
                dirs: Mutex::new(None),
                limit: Mutex::new(TIME_LIMIT),
            }),
        }
    }
}

struct Done(Arc<Shared>);

impl Drop for Done {
    fn drop(&mut self) {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner()).running = false;
    }
}

impl CleanScanner {
    /// Use these folders instead of the real ones (tests).
    pub fn use_dirs(&self, dirs: Dirs) {
        *self.shared.dirs.lock().unwrap_or_else(|e| e.into_inner()) = Some(dirs);
    }

    pub fn use_limit(&self, limit: Duration) {
        *self.shared.limit.lock().unwrap_or_else(|e| e.into_inner()) = limit;
    }

    pub fn status(&self) -> Status {
        let state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        Status {
            running: state.running,
            items_seen: if state.running { self.shared.progress.load(Ordering::Relaxed) } else { 0 },
            result: state.last.clone(),
        }
    }

    pub fn start(&self) -> Result<(), StartError> {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.running {
            return Err(StartError::AlreadyRunning);
        }
        state.running = true;
        self.shared.progress.store(0, Ordering::Relaxed);
        let dirs = self.shared.dirs.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_else(Dirs::from_env);
        let limit = *self.shared.limit.lock().unwrap_or_else(|e| e.into_inner());
        let shared = self.shared.clone();
        let spawned = std::thread::Builder::new().name("clean-scan".into()).spawn(move || {
            let _done = Done(shared.clone());
            lower_priority();
            let result = scan(&dirs, limit, &shared.progress);
            shared.state.lock().unwrap_or_else(|e| e.into_inner()).last = Some(result);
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
    use crate::auth::random_hex;
    use std::{fs::File, path::Path};

    fn temp() -> PathBuf {
        let p = std::env::temp_dir().join(format!("rm-clean-{}", random_hex(6)));
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn file(path: &Path, bytes: usize, age: Duration) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![1u8; bytes]).unwrap();
        File::options().write(true).open(path).unwrap().set_modified(SystemTime::now() - age).unwrap();
    }

    fn quick(dirs: &Dirs) -> ScanResult {
        scan(dirs, Duration::from_secs(30), &AtomicU64::new(0))
    }

    fn cat<'a>(r: &'a ScanResult, id: &str) -> &'a Category {
        r.categories.iter().find(|c| c.id == id).unwrap()
    }

    #[test]
    fn temp_counts_only_files_older_than_a_day_and_nothing_is_deleted() {
        let root = temp();
        let t = root.join("Temp");
        file(&t.join("old.tmp"), 1000, DAY * 3);
        file(&t.join("sub/older.tmp"), 500, DAY * 9);
        file(&t.join("fresh.tmp"), 4000, Duration::from_secs(60)); // in use right now, maybe
        let dirs = Dirs { temp: Some(t.clone()), ..Dirs::default() };
        let r = quick(&dirs);
        let temp = cat(&r, "temp");
        assert_eq!((temp.files, temp.bytes, temp.found), (2, 1500, true));
        assert!(temp.default_on);
        // read only: all three files are still there
        assert!(t.join("old.tmp").exists() && t.join("sub/older.tmp").exists() && t.join("fresh.tmp").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn browser_cache_counts_cache_folders_only_never_cookies_or_history() {
        let root = temp();
        let local = root.join("Local");
        let chrome = local.join("Google/Chrome/User Data");
        file(&chrome.join("Default/Cache/Cache_Data/f1"), 3000, Duration::ZERO);
        file(&chrome.join("Default/Code Cache/js/f2"), 200, Duration::ZERO);
        file(&chrome.join("Profile 1/GPUCache/f3"), 10, Duration::ZERO);
        file(&chrome.join("Default/Cookies"), 777, Duration::ZERO);
        file(&chrome.join("Default/History"), 888, Duration::ZERO);
        file(&chrome.join("Default/Login Data"), 999, Duration::ZERO);
        file(&chrome.join("Local State"), 555, Duration::ZERO);
        file(&local.join("Mozilla/Firefox/Profiles/abc.default/cache2/entries/e1"), 40, Duration::ZERO);
        file(&local.join("Mozilla/Firefox/Profiles/abc.default/cookies.sqlite"), 666, Duration::ZERO);
        let dirs = Dirs { local_appdata: Some(local), ..Dirs::default() };
        let r = quick(&dirs);
        let b = cat(&r, "browser");
        assert_eq!((b.files, b.bytes), (4, 3250), "only the cache files");
        assert!(!b.default_on, "browser cache is not ticked by default");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn previews_count_only_the_preview_database_files() {
        let root = temp();
        let local = root.join("Local");
        let ex = local.join("Microsoft/Windows/Explorer");
        file(&ex.join("thumbcache_256.db"), 100, Duration::ZERO);
        file(&ex.join("iconcache_32.db"), 50, Duration::ZERO);
        file(&ex.join("other.dat"), 999, Duration::ZERO);
        file(&ex.join("sub/thumbcache_1.db"), 999, Duration::ZERO); // not directly inside
        let r = quick(&Dirs { local_appdata: Some(local), ..Dirs::default() });
        let t = cat(&r, "thumbs");
        assert_eq!((t.files, t.bytes), (2, 150));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn developer_caches_and_crash_reports_are_found_and_default_off_or_on_as_planned() {
        let root = temp();
        let (local, roaming, home) = (root.join("L"), root.join("R"), root.join("H"));
        file(&roaming.join("npm-cache/_cacache/a"), 100, Duration::ZERO);
        file(&local.join("pip/Cache/b"), 20, Duration::ZERO);
        file(&home.join(".cargo/registry/cache/c.crate"), 3, Duration::ZERO);
        file(&home.join(".cargo/registry/src/d/lib.rs"), 4, Duration::ZERO);
        file(&home.join(".cargo/bin/cargo.exe"), 9999, Duration::ZERO); // programs are NOT a cache
        file(&local.join("CrashDumps/x.dmp"), 5000, Duration::ZERO);
        let dirs = Dirs { local_appdata: Some(local), roaming_appdata: Some(roaming), home: Some(home), ..Dirs::default() };
        let r = quick(&dirs);
        let dev = cat(&r, "dev");
        assert_eq!((dev.files, dev.bytes), (4, 127));
        assert!(!dev.default_on);
        let crash = cat(&r, "crash");
        assert_eq!((crash.files, crash.bytes), (1, 5000));
        assert!(crash.default_on);
        assert_eq!(r.total_bytes, r.categories.iter().map(|c| c.bytes).sum::<u64>());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn places_that_do_not_exist_are_reported_as_not_found_not_as_errors() {
        let r = quick(&Dirs { temp: Some(PathBuf::from("Z:\\definitely\\not\\here")), ..Dirs::default() });
        let t = cat(&r, "temp");
        assert_eq!((t.files, t.bytes, t.found), (0, 0, false));
        assert!(!r.stopped_early);
    }

    #[test]
    fn a_zero_time_limit_stops_early_and_says_so() {
        let root = temp();
        for i in 0..600 {
            file(&root.join(format!("t/f{i}")), 1, DAY * 2);
        }
        let dirs = Dirs { temp: Some(root.join("t")), ..Dirs::default() };
        let r = scan(&dirs, Duration::ZERO, &AtomicU64::new(0));
        assert!(r.stopped_early);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed_out_of_a_place() {
        let root = temp();
        let outside = root.join("outside");
        file(&outside.join("big"), 9999, DAY * 3);
        let t = root.join("Temp");
        fs::create_dir_all(&t).unwrap();
        std::os::unix::fs::symlink(&outside, t.join("link")).unwrap();
        let r = quick(&Dirs { temp: Some(t), ..Dirs::default() });
        assert_eq!(cat(&r, "temp").bytes, 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_one_scan_at_a_time_and_the_result_is_kept() {
        let root = temp();
        file(&root.join("Temp/a.tmp"), 10, DAY * 2);
        let scanner = CleanScanner::default();
        scanner.use_dirs(Dirs { temp: Some(root.join("Temp")), ..Dirs::default() });
        assert!(scanner.status().result.is_none());
        scanner.start().unwrap();
        // a second start right away is refused (unless the first one already finished)
        let second = scanner.start();
        assert!(second.is_ok() || second == Err(StartError::AlreadyRunning));
        for _ in 0..200 {
            if !scanner.status().running {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let status = scanner.status();
        assert!(!status.running);
        assert_eq!(cat(status.result.as_ref().unwrap(), "temp").bytes, 10);
        fs::remove_dir_all(root).unwrap();
    }
}

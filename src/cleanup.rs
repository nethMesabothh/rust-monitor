//! Clean-up helper, PERSONAL mode only. It finds the places that can be cleaned, adds up how much space each
//! one takes (`scan`, read only), and deletes what you chose (`purge`/`delete`).
//!
//! The places are a fixed list built from the known folders of this user: the page only sends the ids of the
//! categories you ticked, never a path. Deleting is careful:
//! - links/junctions are never followed, and a place that is itself a link is skipped;
//! - a place that is (or contains) your profile folders, or a temp folder not named "temp"/"tmp", is refused;
//! - the place itself is never removed, only what is inside it;
//! - a file that cannot be deleted (in use, read-only) is skipped and counted, never forced;
//! - the temp folder only loses files that have not changed for a day.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use serde::Serialize;

use crate::diskscan::{lower_priority, skip_entry};

/// Measuring stops after this long (the sizes are then marked as partial).
pub const TIME_LIMIT: Duration = Duration::from_secs(90);
/// Deleting gets longer: a big temp folder (hundreds of thousands of files) takes minutes, and a delete that
/// stops half way makes the user press it again.
pub const DELETE_LIMIT: Duration = Duration::from_secs(600);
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
    /// Really empty the Windows Recycle Bin when asked (off in tests).
    pub empty_recycle: bool,
    pub temp: Option<PathBuf>,
    pub local_appdata: Option<PathBuf>,
    pub roaming_appdata: Option<PathBuf>,
    pub home: Option<PathBuf>,
}

impl Dirs {
    pub fn from_env() -> Dirs {
        let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
        Dirs {
            empty_recycle: true,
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
            if seen.is_multiple_of(CHECK_EVERY) {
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

/// Empties the Recycle Bin of every drive, without questions. Windows only.
#[cfg(windows)]
fn empty_recycle_bin() -> bool {
    use windows_sys::Win32::UI::Shell::{SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW};
    // SAFETY: no window, no path (= all drives) and fixed flags; the call only empties the Recycle Bin.
    let hr = unsafe {
        SHEmptyRecycleBinW(std::ptr::null_mut(), std::ptr::null(), SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND)
    };
    hr >= 0
}

#[cfg(not(windows))]
fn empty_recycle_bin() -> bool {
    false
}

/// Is it safe to delete INSIDE this place? (The place comes from a fixed list, but environment variables can
/// be changed, so the answer is checked again here.)
fn place_is_safe(place: &Place, id: &str, dirs: &Dirs) -> bool {
    let root = &place.root;
    let Ok(meta) = root.symlink_metadata() else { return false };
    if skip_entry(&meta) || !meta.is_dir() {
        return false; // a link, or not a folder
    }
    // never the profile itself, or anything above it (C:\, C:\Users, ...)
    for protected in [&dirs.home, &dirs.local_appdata, &dirs.roaming_appdata].into_iter().flatten() {
        if protected.starts_with(root) {
            return false;
        }
    }
    if id == "temp" {
        let name = root.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase());
        if !matches!(name.as_deref(), Some("temp" | "tmp")) {
            return false;
        }
    }
    true
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Purged {
    pub(crate) files: u64,
    pub(crate) bytes: u64,
    /// Files that could not be deleted (in use, read-only, no permission). They stay.
    pub(crate) skipped: u64,
    pub(crate) early: bool,
}

/// Deletes the files of one place that match its filter, then the folders left empty. Never the place itself.
fn purge(place: &Place, started: Instant, limit: Duration, progress: &AtomicU64, now: SystemTime) -> Purged {
    let mut out = Purged::default();
    let recursive = !matches!(place.filter, Filter::NamedDb(_));
    // every folder we walked through, and whether it was already old BEFORE we deleted anything in it
    let mut visited: Vec<(PathBuf, bool)> = Vec::new();
    let mut stack = vec![place.root.clone()];
    let mut seen = 0u64;
    'walk: while let Some(dir) = stack.pop() {
        let mut was_old = false;
        if dir != place.root {
            // look again right before entering: it must still be a plain folder, not a link
            match dir.symlink_metadata() {
                Ok(m) if m.is_dir() && !skip_entry(&m) => was_old = old_enough(&m, &place.filter, now),
                _ => continue,
            }
        }
        visited.push((dir.clone(), was_old));
        let Ok(reader) = fs::read_dir(&dir) else { continue };
        for entry in reader.flatten() {
            seen += 1;
            if seen.is_multiple_of(CHECK_EVERY) {
                progress.fetch_add(CHECK_EVERY, Ordering::Relaxed);
                if started.elapsed() >= limit {
                    out.early = true;
                    break 'walk;
                }
            }
            let path = entry.path();
            let Ok(meta) = path.symlink_metadata() else { continue };
            if skip_entry(&meta) {
                continue;
            }
            if meta.is_dir() {
                if recursive {
                    stack.push(path);
                }
            } else if name_matches(&entry.file_name().to_string_lossy(), &place.filter) && old_enough(&meta, &place.filter, now) {
                match fs::remove_file(&path) {
                    Ok(()) => {
                        out.files += 1;
                        out.bytes += meta.len();
                    }
                    Err(_) => out.skipped += 1,
                }
            }
        }
    }
    // folders that are now empty (children before parents); a non-empty one simply refuses to go
    if recursive {
        for (dir, was_old) in visited.iter().rev().filter(|(d, _)| *d != place.root) {
            if *was_old {
                let _ = fs::remove_dir(dir);
            }
        }
    }
    out
}

/// Deletes a whole folder (everything in it, then the folder itself). Links are not followed, files in use are
/// skipped (then the folder stays, because it is not empty). The caller has already checked that this folder
/// may be deleted.
pub(crate) fn delete_folder(root: &Path, started: Instant, limit: Duration, progress: &AtomicU64) -> Purged {
    let place = Place { root: root.to_path_buf(), filter: Filter::All };
    let purged = purge(&place, started, limit, progress, SystemTime::now());
    if !purged.early && purged.skipped == 0 {
        let _ = fs::remove_dir(root); // only works when it is empty
    }
    purged
}

/// The category ids that can be deleted, in list order.
pub const IDS: [&str; 6] = ["temp", "recycle", "crash", "thumbs", "browser", "dev"];

/// Turns the ids sent by the page into the fixed list. `Err` for an empty list or an unknown id.
pub fn parse_ids(ids: &[String]) -> Result<Vec<&'static str>, String> {
    let mut chosen = Vec::new();
    for id in ids {
        let Some(known) = IDS.iter().find(|k| **k == id.as_str()) else {
            return Err(format!("unknown category: {id}"));
        };
        if !chosen.contains(known) {
            chosen.push(*known);
        }
    }
    if chosen.is_empty() { Err("nothing was chosen".into()) } else { Ok(chosen) }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Deleted {
    pub id: &'static str,
    pub title: &'static str,
    pub deleted_files: u64,
    pub freed_bytes: u64,
    /// Could not be deleted (in use, read-only, no permission). They stay.
    pub skipped_files: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeleteReport {
    pub finished_unix: u64,
    pub seconds: f64,
    pub items: Vec<Deleted>,
    pub freed_bytes: u64,
    pub deleted_files: u64,
    pub skipped_files: u64,
    /// Places that were refused as unsafe (names only).
    pub refused: Vec<&'static str>,
    pub stopped_early: bool,
}

/// Deletes what is in the chosen categories. Anything not chosen is not touched.
pub fn delete(dirs: &Dirs, ids: &[&'static str], limit: Duration, progress: &AtomicU64) -> DeleteReport {
    let started = Instant::now();
    let now = SystemTime::now();
    let mut items = Vec::new();
    let mut refused = Vec::new();
    let mut stopped_early = false;

    for def in definitions(dirs).into_iter().filter(|d| ids.contains(&d.id)) {
        let mut item = Deleted { id: def.id, title: def.title, deleted_files: 0, freed_bytes: 0, skipped_files: 0 };
        for place in &def.places {
            if !place.root.exists() {
                continue;
            }
            if !place_is_safe(place, def.id, dirs) {
                if !refused.contains(&def.id) {
                    refused.push(def.id);
                }
                continue;
            }
            let p = purge(place, started, limit, progress, now);
            item.deleted_files += p.files;
            item.freed_bytes += p.bytes;
            item.skipped_files += p.skipped;
            if p.early {
                stopped_early = true;
                break;
            }
        }
        items.push(item);
    }

    if ids.contains(&"recycle") && dirs.empty_recycle {
        let before = recycle_bin().unwrap_or((0, 0));
        let ok = empty_recycle_bin();
        items.insert(
            items.iter().position(|i| i.id != "temp").unwrap_or(items.len()),
            Deleted {
                id: "recycle",
                title: "Recycle Bin",
                deleted_files: if ok { before.0 } else { 0 },
                freed_bytes: if ok { before.1 } else { 0 },
                skipped_files: if ok { 0 } else { before.0 },
            },
        );
    }

    DeleteReport {
        finished_unix: SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        seconds: started.elapsed().as_secs_f64(),
        freed_bytes: items.iter().map(|i| i.freed_bytes).sum(),
        deleted_files: items.iter().map(|i| i.deleted_files).sum(),
        skipped_files: items.iter().map(|i| i.skipped_files).sum(),
        items,
        refused,
        stopped_early,
    }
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
    /// A scan or a delete is running (only one job at a time).
    pub running: bool,
    /// True while the running job is a delete (the scan after it counts as running only).
    pub deleting: bool,
    pub items_seen: u64,
    /// The last finished scan (kept in memory only).
    pub result: Option<ScanResult>,
    /// The last finished delete.
    pub report: Option<DeleteReport>,
}

#[derive(Default)]
struct State {
    running: bool,
    deleting: bool,
    last: Option<ScanResult>,
    report: Option<DeleteReport>,
}

struct Shared {
    state: Mutex<State>,
    progress: AtomicU64,
    dirs: Mutex<Option<Dirs>>,
    /// Tests can set one limit for both jobs; `None` = the normal limits.
    limit: Mutex<Option<Duration>>,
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
                limit: Mutex::new(None),
            }),
        }
    }
}

struct Done(Arc<Shared>);

impl Drop for Done {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        state.running = false;
        state.deleting = false;
    }
}

impl CleanScanner {
    /// Use these folders instead of the real ones (tests).
    pub fn use_dirs(&self, dirs: Dirs) {
        *self.shared.dirs.lock().unwrap_or_else(|e| e.into_inner()) = Some(dirs);
    }

    pub fn use_limit(&self, limit: Duration) {
        *self.shared.limit.lock().unwrap_or_else(|e| e.into_inner()) = Some(limit);
    }

    pub fn status(&self) -> Status {
        let state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        Status {
            running: state.running,
            deleting: state.deleting,
            items_seen: if state.running { self.shared.progress.load(Ordering::Relaxed) } else { 0 },
            result: state.last.clone(),
            report: state.report.clone(),
        }
    }

    pub fn start(&self) -> Result<(), StartError> {
        self.start_job(None)
    }

    /// Deletes the chosen categories in the background, then measures again so the page shows the new sizes.
    pub fn start_delete(&self, ids: Vec<&'static str>) -> Result<(), StartError> {
        self.start_job(Some(ids))
    }

    fn start_job(&self, delete_ids: Option<Vec<&'static str>>) -> Result<(), StartError> {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.running {
            return Err(StartError::AlreadyRunning);
        }
        state.running = true;
        state.deleting = delete_ids.is_some();
        self.shared.progress.store(0, Ordering::Relaxed);
        let dirs = self.shared.dirs.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_else(Dirs::from_env);
        let custom = *self.shared.limit.lock().unwrap_or_else(|e| e.into_inner());
        let (scan_limit, delete_limit) = (custom.unwrap_or(TIME_LIMIT), custom.unwrap_or(DELETE_LIMIT));
        let shared = self.shared.clone();
        let spawned = std::thread::Builder::new().name("clean-job".into()).spawn(move || {
            let _done = Done(shared.clone());
            lower_priority();
            if let Some(ids) = delete_ids {
                let report = delete(&dirs, &ids, delete_limit, &shared.progress);
                let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                state.report = Some(report);
                state.deleting = false;
                shared.progress.store(0, Ordering::Relaxed);
            }
            let result = scan(&dirs, scan_limit, &shared.progress);
            shared.state.lock().unwrap_or_else(|e| e.into_inner()).last = Some(result);
        });
        if spawned.is_err() {
            state.running = false;
            state.deleting = false;
            return Err(StartError::NoThread);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::random_hex;
    use std::fs::File;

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

    /// Makes a FOLDER look old (a folder's own change time moves whenever something inside it changes).
    fn age_dir(path: &Path, age: Duration) {
        let mut options = File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.write(true).custom_flags(0x0200_0000); // FILE_FLAG_BACKUP_SEMANTICS: lets a folder be opened
        }
        options.open(path).unwrap().set_modified(SystemTime::now() - age).unwrap();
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

    // ---------------------------------------------------------------- deleting (only on folders made here)

    fn del(dirs: &Dirs, ids: &[&'static str]) -> DeleteReport {
        delete(dirs, ids, Duration::from_secs(30), &AtomicU64::new(0))
    }

    #[test]
    fn temp_delete_removes_old_files_and_empty_old_folders_and_keeps_the_rest() {
        let root = temp();
        let t = root.join("Temp");
        file(&t.join("old.tmp"), 1000, DAY * 3);
        file(&t.join("sub/older.tmp"), 500, DAY * 9);
        file(&t.join("keepdir/fresh.tmp"), 4000, Duration::from_secs(60));
        file(&t.join("mixed/old.tmp"), 10, DAY * 5);
        file(&t.join("mixed/fresh.tmp"), 20, Duration::from_secs(5));
        fs::create_dir_all(t.join("emptyfresh")).unwrap(); // an empty folder made just now: a program may be about to use it
        age_dir(&t.join("sub"), DAY * 9); // an old folder (making files in it moved its time)
        age_dir(&t.join("mixed"), DAY * 5);
        file(&root.join("outside/important.txt"), 77, DAY * 30); // a neighbour: never touched
        let dirs = Dirs { temp: Some(t.clone()), ..Dirs::default() };
        let r = del(&dirs, &["temp"]);
        assert_eq!((r.deleted_files, r.freed_bytes, r.skipped_files), (3, 1510, 0));
        assert!(!t.join("old.tmp").exists() && !t.join("sub/older.tmp").exists() && !t.join("mixed/old.tmp").exists());
        assert!(!t.join("sub").exists(), "a folder left empty and old is removed");
        assert!(t.join("keepdir/fresh.tmp").exists() && t.join("mixed/fresh.tmp").exists(), "fresh files stay");
        assert!(t.join("emptyfresh").exists(), "a fresh empty folder stays");
        assert!(t.exists(), "the temp folder itself stays");
        assert!(root.join("outside/important.txt").exists(), "nothing outside the place is touched");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_the_chosen_categories_are_deleted() {
        let root = temp();
        let (t, local) = (root.join("Temp"), root.join("L"));
        file(&t.join("a.tmp"), 10, DAY * 2);
        file(&local.join("CrashDumps/x.dmp"), 20, Duration::ZERO);
        file(&local.join("pip/Cache/p"), 30, Duration::ZERO);
        let dirs = Dirs { temp: Some(t.clone()), local_appdata: Some(local.clone()), ..Dirs::default() };
        let r = del(&dirs, &["crash"]);
        assert_eq!(r.items.iter().map(|i| i.id).collect::<Vec<_>>(), vec!["crash"]);
        assert!(!local.join("CrashDumps/x.dmp").exists());
        assert!(t.join("a.tmp").exists() && local.join("pip/Cache/p").exists(), "not chosen = not touched");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn browser_delete_keeps_cookies_history_passwords_and_settings() {
        let root = temp();
        let local = root.join("Local");
        let edge = local.join("Microsoft/Edge/User Data");
        file(&edge.join("Default/Cache/Cache_Data/f1"), 3000, Duration::ZERO);
        file(&edge.join("Default/Code Cache/js/f2"), 200, Duration::ZERO);
        for keep in ["Cookies", "History", "Login Data", "Bookmarks", "Preferences", "Web Data"] {
            file(&edge.join("Default").join(keep), 11, Duration::ZERO);
        }
        file(&edge.join("Local State"), 12, Duration::ZERO);
        file(&local.join("Mozilla/Firefox/Profiles/p.default/cache2/e"), 40, Duration::ZERO);
        file(&local.join("Mozilla/Firefox/Profiles/p.default/key4.db"), 13, Duration::ZERO);
        file(&local.join("Mozilla/Firefox/Profiles/p.default/logins.json"), 14, Duration::ZERO);
        let r = del(&Dirs { local_appdata: Some(local), ..Dirs::default() }, &["browser"]);
        assert_eq!((r.deleted_files, r.freed_bytes), (3, 3240));
        for keep in ["Cookies", "History", "Login Data", "Bookmarks", "Preferences", "Web Data"] {
            assert!(edge.join("Default").join(keep).exists(), "{keep} must survive");
        }
        assert!(edge.join("Local State").exists());
        assert!(root.join("Local/Mozilla/Firefox/Profiles/p.default/key4.db").exists());
        assert!(root.join("Local/Mozilla/Firefox/Profiles/p.default/logins.json").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dev_delete_removes_download_caches_but_never_the_programs_in_cargo_bin() {
        let root = temp();
        let (roaming, home) = (root.join("R"), root.join("H"));
        file(&roaming.join("npm-cache/_cacache/a"), 100, Duration::ZERO);
        file(&home.join(".cargo/registry/cache/c.crate"), 3, Duration::ZERO);
        file(&home.join(".cargo/registry/index/keep"), 5, Duration::ZERO); // the index is not in our list
        file(&home.join(".cargo/bin/cargo.exe"), 9999, Duration::ZERO);
        file(&home.join(".cargo/config.toml"), 8, Duration::ZERO);
        let r = del(&Dirs { roaming_appdata: Some(roaming.clone()), home: Some(home.clone()), ..Dirs::default() }, &["dev"]);
        assert_eq!(r.deleted_files, 2);
        assert!(!roaming.join("npm-cache/_cacache/a").exists() && !home.join(".cargo/registry/cache/c.crate").exists());
        assert!(home.join(".cargo/bin/cargo.exe").exists() && home.join(".cargo/config.toml").exists());
        assert!(home.join(".cargo/registry/index/keep").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn previews_delete_only_the_preview_database_files() {
        let root = temp();
        let local = root.join("Local");
        let ex = local.join("Microsoft/Windows/Explorer");
        file(&ex.join("thumbcache_256.db"), 100, Duration::ZERO);
        file(&ex.join("other.dat"), 999, Duration::ZERO);
        file(&ex.join("sub/thumbcache_1.db"), 999, Duration::ZERO);
        let r = del(&Dirs { local_appdata: Some(local), ..Dirs::default() }, &["thumbs"]);
        assert_eq!((r.deleted_files, r.freed_bytes), (1, 100));
        assert!(ex.join("other.dat").exists() && ex.join("sub/thumbcache_1.db").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unsafe_places_are_refused_and_nothing_in_them_is_deleted() {
        let root = temp();
        // a "temp" folder that is really the profile: the whole profile would be at risk
        let home = root.join("Users/me");
        file(&home.join("Documents/thesis.docx"), 50, DAY * 400);
        let dirs = Dirs { temp: Some(home.clone()), home: Some(home.clone()), ..Dirs::default() };
        let r = del(&dirs, &["temp"]);
        assert_eq!(r.refused, vec!["temp"]);
        assert_eq!(r.deleted_files, 0);
        assert!(home.join("Documents/thesis.docx").exists());

        // a temp folder that is above the profile (like C:\Users)
        let dirs = Dirs { temp: Some(root.join("Users")), home: Some(home.clone()), ..Dirs::default() };
        assert_eq!(del(&dirs, &["temp"]).refused, vec!["temp"]);
        assert!(home.join("Documents/thesis.docx").exists());

        // a folder not called temp/tmp is not accepted as "the temp folder"
        file(&root.join("Documents/old.docx"), 5, DAY * 400);
        let dirs = Dirs { temp: Some(root.join("Documents")), ..Dirs::default() };
        assert_eq!(del(&dirs, &["temp"]).refused, vec!["temp"]);
        assert!(root.join("Documents/old.docx").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unknown_ids_and_empty_lists_are_rejected() {
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(parse_ids(&ids(&["temp", "crash", "temp"])).unwrap(), vec!["temp", "crash"]);
        assert!(parse_ids(&ids(&[])).is_err());
        for bad in ["C:\\Windows", "../x", "TEMP", "temp ", "everything", ""] {
            assert!(parse_ids(&ids(&["temp", bad])).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_recycle_bin_is_not_emptied_unless_it_is_really_enabled() {
        // `Dirs::default()` (tests) has empty_recycle = false: asking for it does nothing, never errors
        let r = del(&Dirs::default(), &["recycle"]);
        assert!(r.items.is_empty());
    }

    #[test]
    fn a_file_that_cannot_be_deleted_is_skipped_and_counted_not_forced() {
        let root = temp();
        let t = root.join("Temp");
        file(&t.join("normal.tmp"), 10, DAY * 2);
        file(&t.join("locked.tmp"), 20, DAY * 2);
        let locked = t.join("locked.tmp");
        // Windows: a file another program holds open exclusively cannot be deleted. Unix: a folder without write rights.
        #[cfg(windows)]
        let _held = {
            use std::os::windows::fs::OpenOptionsExt;
            File::options().read(true).share_mode(0).open(&locked).unwrap()
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file(&t.join("ro/locked2.tmp"), 1, DAY * 2);
            fs::set_permissions(t.join("ro"), fs::Permissions::from_mode(0o555)).unwrap();
        }
        let r = del(&Dirs { temp: Some(t.clone()), ..Dirs::default() }, &["temp"]);
        #[cfg(windows)]
        {
            assert_eq!((r.deleted_files, r.skipped_files), (1, 1));
            assert!(locked.exists(), "an open file is skipped, never forced");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // running as root, permissions do not block: only check the counts add up
            assert!(r.deleted_files >= 2 || r.skipped_files >= 1);
            let _ = fs::set_permissions(t.join("ro"), fs::Permissions::from_mode(0o755));
            let _ = &locked;
        }
        assert!(!t.join("normal.tmp").exists());
        #[cfg(windows)]
        drop(_held);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_zero_time_limit_stops_a_delete_early_and_deletes_only_what_it_reached() {
        let root = temp();
        for i in 0..600 {
            file(&root.join(format!("Temp/f{i}")), 1, DAY * 2);
        }
        let dirs = Dirs { temp: Some(root.join("Temp")), ..Dirs::default() };
        let r = delete(&dirs, &["temp"], Duration::ZERO, &AtomicU64::new(0));
        assert!(r.stopped_early);
        assert!(r.deleted_files < 600, "it stopped before the end");
        assert_eq!(fs::read_dir(root.join("Temp")).unwrap().count() as u64, 600 - r.deleted_files);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn delete_never_follows_links_out_of_a_place() {
        let root = temp();
        let outside = root.join("outside");
        file(&outside.join("big"), 9999, DAY * 3);
        let t = root.join("Temp");
        file(&t.join("a.tmp"), 1, DAY * 3);
        std::os::unix::fs::symlink(&outside, t.join("link")).unwrap();
        let r = del(&Dirs { temp: Some(t.clone()), ..Dirs::default() }, &["temp"]);
        assert_eq!(r.deleted_files, 1);
        assert!(outside.join("big").exists(), "the target of a link is never touched");
        // and a place that is itself a link is refused
        let linked = root.join("tmp");
        std::os::unix::fs::symlink(&outside, &linked).unwrap();
        let r = del(&Dirs { temp: Some(linked), ..Dirs::default() }, &["temp"]);
        assert_eq!(r.refused, vec!["temp"]);
        assert!(outside.join("big").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn delete_never_follows_a_junction_out_of_a_place() {
        let root = temp();
        let outside = root.join("outside");
        file(&outside.join("big"), 9999, DAY * 3);
        let t = root.join("Temp");
        file(&t.join("a.tmp"), 1, DAY * 3);
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"]).arg(t.join("link")).arg(&outside)
            .stdout(std::process::Stdio::null()).status().unwrap();
        assert!(status.success());
        let r = del(&Dirs { temp: Some(t.clone()), ..Dirs::default() }, &["temp"]);
        assert_eq!(r.deleted_files, 1);
        assert!(outside.join("big").exists(), "the target of a junction is never touched");
        // remove the junction itself first so cleaning up cannot follow it
        fs::remove_dir(t.join("link")).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_delete_job_reports_then_measures_again() {
        let root = temp();
        file(&root.join("Temp/a.tmp"), 10, DAY * 2);
        file(&root.join("Temp/b.tmp"), 30, DAY * 2);
        let scanner = CleanScanner::default();
        scanner.use_dirs(Dirs { temp: Some(root.join("Temp")), ..Dirs::default() });
        scanner.start_delete(vec!["temp"]).unwrap();
        assert_eq!(scanner.start(), Err(StartError::AlreadyRunning), "one job at a time");
        for _ in 0..200 {
            let s = scanner.status();
            if !s.running && s.result.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let status = scanner.status();
        assert!(!status.running && !status.deleting);
        let report = status.report.unwrap();
        assert_eq!((report.deleted_files, report.freed_bytes), (2, 40));
        assert_eq!(cat(status.result.as_ref().unwrap(), "temp").bytes, 0, "measured again after deleting");
        fs::remove_dir_all(root).unwrap();
    }
}

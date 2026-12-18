//! "Finder", PERSONAL mode only: looks for big things you may no longer need.
//! It finds `node_modules` and Rust `target` folders in your user folder (they come back with
//! `npm install` / `cargo build`), big files, old downloads, and reports how big Docker's disk file is.
//! Scanning only reads. Folders are deleted; files go to the Recycle Bin (you can put them back).
//!
//! Deleting: the page sends the ids of what you ticked (never a path) plus the id of the scan they came from.
//! Before a folder is deleted it is checked AGAIN: still a plain folder (not a link), still called
//! `node_modules`/`target`, still next to its `package.json`/`Cargo.toml`, still inside your user folder.

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{
    cleanup::{Dirs, delete_folder},
    diskscan::{lower_priority, skip_entry},
};

pub const SCAN_LIMIT: Duration = Duration::from_secs(90);
pub const DELETE_LIMIT: Duration = Duration::from_secs(600);
/// Reading files to compare them takes longer than looking at names.
pub const DUP_LIMIT: Duration = Duration::from_secs(300);
/// Duplicates are looked for only here (your own files), from this size up.
const DUP_FOLDERS: [&str; 6] = ["Downloads", "Documents", "Desktop", "Pictures", "Videos", "Music"];
const DUP_MIN_BYTES: u64 = 5 * 1024 * 1024;
const MAX_GROUPS: usize = 50;
const SAMPLE: usize = 64 * 1024;
/// Smaller folders are not worth a line.
const MIN_BYTES: u64 = 10 * 1024 * 1024;
const MAX_ITEMS: usize = 100;
const MAX_DEPTH: usize = 12;
/// Files from this size up are listed as "big files".
const BIG_BYTES: u64 = 100 * 1024 * 1024;
const MAX_BIG: usize = 50;
/// Old downloads: in the Downloads folder, not changed for this long, and at least this big.
const OLD_DOWNLOAD_DAYS: u64 = 90;
const MIN_DOWNLOAD_BYTES: u64 = 1024 * 1024;
const MAX_DOWNLOADS: usize = 100;
const CHECK_EVERY: u64 = 256;
const DAY: Duration = Duration::from_secs(24 * 3600);

/// Folders that are never searched (system-like, or full of other people's code).
const SKIP_DIRS: &[&str] = &[
    "appdata", ".git", ".cargo", ".rustup", ".npm", ".nvm", ".gradle", ".m2", ".docker", ".vscode", ".cache",
    "$recycle.bin", "onedrive", "library",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DevKind {
    NodeModules,
    RustTarget,
}

impl DevKind {
    fn folder(self) -> &'static str {
        match self {
            DevKind::NodeModules => "node_modules",
            DevKind::RustTarget => "target",
        }
    }
    /// The file that proves it is a real project folder.
    fn marker(self) -> &'static str {
        match self {
            DevKind::NodeModules => "package.json",
            DevKind::RustTarget => "Cargo.toml",
        }
    }
    /// Files whose date tells when the project was last worked on.
    fn activity_files(self) -> &'static [&'static str] {
        match self {
            DevKind::NodeModules => &["package.json", "package-lock.json", "yarn.lock", "pnpm-lock.yaml"],
            DevKind::RustTarget => &["Cargo.toml", "Cargo.lock"],
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DevItem {
    /// Position in this scan's list. Only valid together with the scan's `scan_id`.
    pub id: u32,
    pub kind: DevKind,
    /// The project's folder name (for display).
    pub project: String,
    pub path: String,
    pub bytes: u64,
    pub files: u64,
    /// Days since the project's files (and this folder) last changed.
    pub unused_days: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    Big,
    Download,
}

/// A single file you may no longer need. It goes to the Recycle Bin, never straight to "gone".
#[derive(Debug, Clone, Serialize)]
pub struct FileItem {
    /// Same id space as the dev folders (no overlap) and only valid with the scan's `scan_id`.
    pub id: u32,
    pub kind: FileKind,
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub unused_days: u64,
}

/// One copy of a duplicated file.
#[derive(Debug, Clone, Serialize)]
pub struct DupFile {
    pub id: u32,
    pub name: String,
    pub path: String,
    pub unused_days: u64,
}

/// Files with exactly the same content. The first copy listed is the oldest: it is the one to keep.
#[derive(Debug, Clone, Serialize)]
pub struct DupGroup {
    /// Size of each copy.
    pub bytes: u64,
    #[serde(skip)]
    pub hash: String,
    pub files: Vec<DupFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DockerRow {
    #[serde(rename = "type")]
    pub kind: String,
    pub total: String,
    pub active: String,
    pub size: String,
    pub reclaimable: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DockerDisk {
    pub path: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Docker {
    /// Docker Desktop's disk file(s) on this PC.
    pub disk_files: Vec<DockerDisk>,
    /// What `docker system df` says (empty when Docker is not installed or not running).
    pub usage: Vec<DockerRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FinderResult {
    /// Changes with every scan: a delete must name the scan its ids came from.
    pub scan_id: String,
    pub finished_unix: u64,
    pub seconds: f64,
    pub stopped_early: bool,
    pub dev: Vec<DevItem>,
    pub files: Vec<FileItem>,
    /// Only filled when the search was asked to look for duplicates.
    pub duplicates: Vec<DupGroup>,
    pub duplicates_scanned: bool,
    pub docker: Docker,
}

#[derive(Debug, Clone, Serialize)]
pub struct FinderDeleted {
    pub path: String,
    pub freed_bytes: u64,
    pub skipped_files: u64,
    /// True when the folder or file is gone from where it was.
    pub removed: bool,
    /// True when it went to the Recycle Bin (files), false when it was deleted (folders).
    pub recycled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct FinderDeleteReport {
    pub finished_unix: u64,
    pub seconds: f64,
    pub items: Vec<FinderDeleted>,
    pub freed_bytes: u64,
    pub skipped_files: u64,
    /// Folders that failed the second check and were left alone.
    pub refused: Vec<String>,
    pub stopped_early: bool,
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn kind_of(path: &Path) -> Option<DevKind> {
    let name = path.file_name()?.to_string_lossy().to_string();
    [DevKind::NodeModules, DevKind::RustTarget].into_iter().find(|k| k.folder() == name)
}

/// Is this folder a real `node_modules`/`target` of a project? (a plain folder, with the project file next to it)
fn is_dev_folder(path: &Path) -> Option<DevKind> {
    let kind = kind_of(path)?;
    let meta = path.symlink_metadata().ok()?;
    if skip_entry(&meta) || !meta.is_dir() {
        return None;
    }
    path.parent()?.join(kind.marker()).is_file().then_some(kind)
}

fn modified_days(path: &Path, now: SystemTime) -> Option<u64> {
    let m = path.symlink_metadata().ok()?.modified().ok()?;
    now.duration_since(m).ok().map(|d| d.as_secs() / DAY.as_secs())
}

/// Days since the project was last touched: the newest of its key files and the folder itself.
fn unused_days(path: &Path, kind: DevKind, now: SystemTime) -> u64 {
    let project = path.parent().unwrap_or(path);
    let mut newest = modified_days(path, now).unwrap_or(0);
    for file in kind.activity_files() {
        if let Some(d) = modified_days(&project.join(file), now) {
            newest = newest.min(d);
        }
    }
    newest
}

/// (files, bytes) of everything inside, links not followed. `None` when the time ran out.
fn folder_size(root: &Path, started: Instant, limit: Duration, progress: &AtomicU64) -> Option<(u64, u64)> {
    let (mut files, mut bytes, mut seen) = (0u64, 0u64, 0u64);
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(reader) = fs::read_dir(&dir) else { continue };
        for entry in reader.flatten() {
            seen += 1;
            if seen.is_multiple_of(CHECK_EVERY) {
                progress.fetch_add(CHECK_EVERY, Ordering::Relaxed);
                if started.elapsed() >= limit {
                    return None;
                }
            }
            let Ok(meta) = entry.path().symlink_metadata() else { continue };
            if skip_entry(&meta) {
                continue;
            }
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                files += 1;
                bytes += meta.len();
            }
        }
    }
    Some((files, bytes))
}

/// Walks the user folder looking for dev folders. Never goes inside a folder it found, or inside AppData and the like.
fn walk(home: &Path, started: Instant, limit: Duration, progress: &AtomicU64) -> (Vec<DevItem>, Vec<FileItem>, bool) {
    let now = SystemTime::now();
    let mut found: Vec<DevItem> = Vec::new();
    let mut big: Vec<FileItem> = Vec::new();
    let mut old: Vec<FileItem> = Vec::new();
    let downloads = home.join("Downloads");
    let mut stack: Vec<(PathBuf, usize)> = vec![(home.to_path_buf(), 0)];
    let mut seen = 0u64;
    let mut early = false;
    'walk: while let Some((dir, depth)) = stack.pop() {
        let Ok(reader) = fs::read_dir(&dir) else { continue };
        for entry in reader.flatten() {
            seen += 1;
            if seen.is_multiple_of(CHECK_EVERY) {
                progress.fetch_add(CHECK_EVERY, Ordering::Relaxed);
                if started.elapsed() >= limit {
                    early = true;
                    break 'walk;
                }
            }
            let path = entry.path();
            let Ok(meta) = path.symlink_metadata() else { continue };
            if skip_entry(&meta) {
                continue;
            }
            if !meta.is_dir() {
                let bytes = meta.len();
                let days = meta.modified().ok().and_then(|m| now.duration_since(m).ok()).map_or(0, |d| d.as_secs() / DAY.as_secs());
                let make = |kind| FileItem {
                    id: 0,
                    kind,
                    name: entry.file_name().to_string_lossy().to_string(),
                    path: path.to_string_lossy().to_string(),
                    bytes,
                    unused_days: days,
                };
                if meta.is_file() && path.starts_with(&downloads) && days >= OLD_DOWNLOAD_DAYS && bytes >= MIN_DOWNLOAD_BYTES {
                    old.push(make(FileKind::Download));
                } else if meta.is_file() && bytes >= BIG_BYTES {
                    big.push(make(FileKind::Big));
                }
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if let Some(kind) = is_dev_folder(&path) {
                match folder_size(&path, started, limit, progress) {
                    Some((files, bytes)) if bytes >= MIN_BYTES => found.push(DevItem {
                        id: 0,
                        kind,
                        project: path
                            .parent()
                            .and_then(|p| p.file_name())
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default(),
                        path: path.to_string_lossy().to_string(),
                        bytes,
                        files,
                        unused_days: unused_days(&path, kind, now),
                    }),
                    Some(_) => {}
                    None => {
                        early = true;
                        break 'walk;
                    }
                }
                continue; // never search inside it
            }
            if depth < MAX_DEPTH && !SKIP_DIRS.contains(&name.as_str()) && kind_of(&path).is_none() {
                stack.push((path, depth + 1));
            }
        }
    }
    found.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    found.truncate(MAX_ITEMS);
    for list in [&mut big, &mut old] {
        list.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    }
    big.truncate(MAX_BIG);
    old.truncate(MAX_DOWNLOADS);
    for (i, item) in found.iter_mut().enumerate() {
        item.id = i as u32;
    }
    let mut files = big;
    files.extend(old);
    for (i, item) in files.iter_mut().enumerate() {
        item.id = (found.len() + i) as u32;
    }
    (found, files, early)
}

/// SHA-256 of a file, or of a sample of it (start, middle, end) when `sample` is set. `None` = unreadable or out of time.
fn hash_file(path: &Path, sample: bool, started: Instant, limit: Duration) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut hasher = Sha256::new();
    hasher.update(len.to_le_bytes());
    let mut buf = vec![0u8; SAMPLE];
    if sample {
        for at in [0, len / 2, len.saturating_sub(SAMPLE as u64)] {
            file.seek(SeekFrom::Start(at)).ok()?;
            let n = file.read(&mut buf).ok()?;
            hasher.update(&buf[..n]);
        }
    } else {
        loop {
            let n = file.read(&mut buf).ok()?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            if started.elapsed() >= limit {
                return None;
            }
        }
    }
    Some(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Files with the same content in your own folders. Same size first, then a quick sample, then the whole file.
fn find_dups(home: &Path, limit: Duration, progress: &AtomicU64, next_id: u32) -> (Vec<DupGroup>, bool) {
    let started = Instant::now();
    let now = SystemTime::now();
    let mut by_size: HashMap<u64, Vec<(PathBuf, u64)>> = HashMap::new();
    let mut seen_paths = HashSet::new();
    let mut seen = 0u64;
    let mut early = false;
    'walk: for folder in DUP_FOLDERS {
        let mut stack = vec![(home.join(folder), 0usize)];
        while let Some((dir, depth)) = stack.pop() {
            let Ok(reader) = fs::read_dir(&dir) else { continue };
            for entry in reader.flatten() {
                seen += 1;
                if seen.is_multiple_of(CHECK_EVERY) {
                    progress.fetch_add(CHECK_EVERY, Ordering::Relaxed);
                    if started.elapsed() >= limit {
                        early = true;
                        break 'walk;
                    }
                }
                let path = entry.path();
                let Ok(meta) = path.symlink_metadata() else { continue };
                if skip_entry(&meta) {
                    continue;
                }
                if meta.is_dir() {
                    if depth < MAX_DEPTH {
                        stack.push((path, depth + 1));
                    }
                } else if meta.is_file() && meta.len() >= DUP_MIN_BYTES && seen_paths.insert(path.clone()) {
                    let days = meta.modified().ok().and_then(|m| now.duration_since(m).ok()).map_or(0, |d| d.as_secs() / DAY.as_secs());
                    by_size.entry(meta.len()).or_default().push((path, days));
                }
            }
        }
    }
    let mut sizes: Vec<(u64, Vec<(PathBuf, u64)>)> = by_size.into_iter().filter(|(_, v)| v.len() > 1).collect();
    // biggest possible saving first, so a time limit costs the least
    sizes.sort_by_key(|(size, v)| std::cmp::Reverse(size * (v.len() as u64 - 1)));
    let mut groups: Vec<DupGroup> = Vec::new();
    'sizes: for (bytes, candidates) in sizes {
        let mut by_sample: HashMap<String, Vec<(PathBuf, u64)>> = HashMap::new();
        for c in candidates {
            if started.elapsed() >= limit {
                early = true;
                break 'sizes;
            }
            progress.fetch_add(1, Ordering::Relaxed);
            if let Some(h) = hash_file(&c.0, true, started, limit) {
                by_sample.entry(h).or_default().push(c);
            }
        }
        for same in by_sample.into_values().filter(|v| v.len() > 1) {
            let mut by_hash: HashMap<String, Vec<(PathBuf, u64)>> = HashMap::new();
            for c in same {
                progress.fetch_add(1, Ordering::Relaxed);
                match hash_file(&c.0, false, started, limit) {
                    Some(h) => by_hash.entry(h).or_default().push(c),
                    None if started.elapsed() >= limit => {
                        early = true;
                        break 'sizes;
                    }
                    None => {}
                }
            }
            for (hash, mut files) in by_hash.into_iter().filter(|(_, v)| v.len() > 1) {
                files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0))); // oldest first
                groups.push(DupGroup {
                    bytes,
                    hash,
                    files: files
                        .into_iter()
                        .map(|(path, unused_days)| DupFile {
                            id: 0,
                            name: path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                            path: path.to_string_lossy().to_string(),
                            unused_days,
                        })
                        .collect(),
                });
            }
        }
    }
    groups.sort_by(|a, b| {
        let waste = |g: &DupGroup| g.bytes * (g.files.len() as u64 - 1);
        waste(b).cmp(&waste(a)).then_with(|| a.files[0].path.cmp(&b.files[0].path))
    });
    groups.truncate(MAX_GROUPS);
    let mut id = next_id;
    for g in &mut groups {
        for f in &mut g.files {
            f.id = id;
            id += 1;
        }
    }
    (groups, early)
}

/// Docker Desktop's disk file(s). It keeps everything in one file, and cleaning inside Docker does not shrink it.
fn docker_disk_files(local_appdata: &Option<PathBuf>) -> Vec<DockerDisk> {
    let Some(base) = local_appdata else { return vec![] };
    ["wsl/disk/docker_data.vhdx", "wsl/data/ext4.vhdx"]
        .iter()
        .map(|rel| base.join("Docker").join(rel))
        .filter_map(|p| {
            let meta = p.metadata().ok()?;
            meta.is_file().then(|| DockerDisk { path: p.to_string_lossy().to_string(), bytes: meta.len() })
        })
        .collect()
}

/// `docker system df --format {{json .}}` prints one JSON object per line.
pub fn parse_docker_df(output: &str) -> Vec<DockerRow> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Row {
        #[serde(rename = "Type")]
        kind: String,
        #[serde(default)]
        total_count: String,
        #[serde(default)]
        active: String,
        #[serde(default)]
        size: String,
        #[serde(default)]
        reclaimable: String,
    }
    output
        .lines()
        .filter_map(|l| serde_json::from_str::<Row>(l.trim()).ok())
        .map(|r| DockerRow { kind: r.kind, total: r.total_count, active: r.active, size: r.size, reclaimable: r.reclaimable })
        .collect()
}

/// Runs `docker system df` (read only) with a short time limit. Empty when Docker is missing or not running.
fn docker_usage() -> Vec<DockerRow> {
    let mut cmd = crate::local::command("docker");
    cmd.args(["system", "df", "--format", "{{json .}}"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let Ok(mut child) = cmd.spawn() else { return vec![] };
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return vec![];
            }
        }
    }
    let mut text = String::new();
    if let Some(mut out) = child.stdout.take() {
        use std::io::Read;
        let _ = out.read_to_string(&mut text);
    }
    parse_docker_df(&text)
}

/// Looks for the dev folders and Docker. Reads only.
pub fn scan(dirs: &Dirs, limit: Duration, progress: &AtomicU64, ask_docker: bool, dups: Option<Duration>) -> FinderResult {
    let started = Instant::now();
    let (dev, files, mut stopped_early) = match &dirs.home {
        Some(home) => walk(home, started, limit, progress),
        None => (vec![], vec![], false),
    };
    let mut duplicates = Vec::new();
    if let (Some(home), Some(dup_limit)) = (&dirs.home, dups) {
        let (groups, early) = find_dups(home, dup_limit, progress, (dev.len() + files.len()) as u32);
        duplicates = groups;
        stopped_early |= early;
    }
    let docker = Docker {
        disk_files: docker_disk_files(&dirs.local_appdata),
        usage: if ask_docker { docker_usage() } else { vec![] },
    };
    FinderResult {
        scan_id: crate::auth::random_hex(8),
        finished_unix: unix_now(),
        seconds: started.elapsed().as_secs_f64(),
        stopped_early,
        dev,
        files,
        duplicates,
        duplicates_scanned: dups.is_some(),
        docker,
    }
}

/// How a single file is thrown away. The real one uses the Recycle Bin; tests use their own.
pub type Trash = fn(&Path) -> std::io::Result<()>;

/// Moves one file to the Recycle Bin (so you can put it back). Fails rather than deleting for good:
/// if Windows would delete it for good (too big for the bin) it asks you first.
#[cfg(windows)]
pub fn recycle(path: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW, SHFileOperationW,
    };
    let mut from: Vec<u16> = path.as_os_str().encode_wide().collect();
    from.extend([0, 0]); // the list ends with a double zero
    // SAFETY: `op` is plain data we fill in; `from` outlives the call and ends with two zeros.
    let (code, aborted) = unsafe {
        let mut op: SHFILEOPSTRUCTW = std::mem::zeroed();
        op.wFunc = FO_DELETE;
        op.pFrom = from.as_ptr();
        op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_WANTNUKEWARNING) as _;
        let code = SHFileOperationW(&mut op);
        (code, op.fAnyOperationsAborted != 0)
    };
    if code != 0 || aborted {
        return Err(std::io::Error::other(format!("the Recycle Bin did not take it (code {code})")));
    }
    Ok(())
}

/// No Recycle Bin here: refuse instead of deleting for good.
#[cfg(not(windows))]
pub fn recycle(_path: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "no Recycle Bin on this system"))
}

/// Is this file still the one that was listed? (a plain file, not a link, same size, inside your folder)
fn file_still_ok(dirs: &Dirs, f: &FileItem) -> bool {
    let Some(home) = &dirs.home else { return false };
    if f.kind == FileKind::Download && !Path::new(&f.path).starts_with(home.join("Downloads")) {
        return false;
    }
    unchanged_file(dirs, &f.path, f.bytes)
}

/// A plain file (not a link) inside your user folder, still the same size as when it was listed.
fn unchanged_file(dirs: &Dirs, path: &str, bytes: u64) -> bool {
    let path = Path::new(path);
    let Some(home) = &dirs.home else { return false };
    path.starts_with(home) && path.symlink_metadata().is_ok_and(|m| !skip_entry(&m) && m.is_file() && m.len() == bytes)
}

#[derive(Debug, PartialEq, Eq)]
pub enum DeleteError {
    /// The ids belong to an older scan, or there is no scan.
    StaleScan,
    UnknownId,
    Nothing,
}

/// Deletes the chosen dev folders. Each one is checked again right before it goes.
pub fn delete(
    dirs: &Dirs,
    result: &FinderResult,
    ids: &[u32],
    limit: Duration,
    progress: &AtomicU64,
    trash: Trash,
) -> FinderDeleteReport {
    let started = Instant::now();
    let mut items = Vec::new();
    let mut refused = Vec::new();
    let mut stopped_early = false;
    let mut survivor_ok: HashMap<usize, bool> = HashMap::new();
    for id in ids {
        if let Some((gi, group, f)) =
            result.duplicates.iter().enumerate().find_map(|(gi, g)| g.files.iter().find(|f| f.id == *id).map(|f| (gi, g, f)))
        {
            // at least one copy always stays: never all of a group
            let survivor = group.files.iter().find(|o| !ids.contains(&o.id) && unchanged_file(dirs, &o.path, group.bytes));
            let ok = *survivor_ok.entry(gi).or_insert_with(|| {
                survivor.is_some_and(|o| hash_file(Path::new(&o.path), false, started, limit).as_deref() == Some(group.hash.as_str()))
            });
            let same = ok
                && unchanged_file(dirs, &f.path, group.bytes)
                && hash_file(Path::new(&f.path), false, started, limit).as_deref() == Some(group.hash.as_str());
            if !same {
                refused.push(f.path.clone());
                continue;
            }
            let path = PathBuf::from(&f.path);
            let moved = trash(&path).is_ok() && !path.exists();
            items.push(FinderDeleted {
                path: f.path.clone(),
                freed_bytes: if moved { group.bytes } else { 0 },
                skipped_files: u64::from(!moved),
                removed: moved,
                recycled: moved,
            });
            if started.elapsed() >= limit {
                stopped_early = true;
                break;
            }
            continue;
        }
        if let Some(f) = result.files.iter().find(|f| f.id == *id) {
            if !file_still_ok(dirs, f) {
                refused.push(f.path.clone());
                continue;
            }
            let path = PathBuf::from(&f.path);
            let moved = trash(&path).is_ok() && !path.exists();
            items.push(FinderDeleted {
                path: f.path.clone(),
                freed_bytes: if moved { f.bytes } else { 0 },
                skipped_files: u64::from(!moved),
                removed: moved,
                recycled: moved,
            });
            if started.elapsed() >= limit {
                stopped_early = true;
                break;
            }
            continue;
        }
        let Some(item) = result.dev.iter().find(|d| d.id == *id) else { continue };
        let path = PathBuf::from(&item.path);
        let inside_home = dirs.home.as_ref().is_some_and(|h| path.starts_with(h));
        if !inside_home || is_dev_folder(&path) != Some(item.kind) {
            refused.push(item.path.clone());
            continue;
        }
        let purged = delete_folder(&path, started, limit, progress);
        items.push(FinderDeleted {
            path: item.path.clone(),
            freed_bytes: purged.bytes,
            skipped_files: purged.skipped,
            removed: !path.exists(),
            recycled: false,
        });
        if purged.early {
            stopped_early = true;
            break;
        }
    }
    FinderDeleteReport {
        finished_unix: unix_now(),
        seconds: started.elapsed().as_secs_f64(),
        freed_bytes: items.iter().map(|i| i.freed_bytes).sum(),
        skipped_files: items.iter().map(|i| i.skipped_files).sum(),
        items,
        refused,
        stopped_early,
    }
}

/// Checks the ids against the last scan (before a job is started).
pub fn check_ids(result: Option<&FinderResult>, scan_id: &str, ids: &[u32]) -> Result<(), DeleteError> {
    let result = result.filter(|r| r.scan_id == scan_id).ok_or(DeleteError::StaleScan)?;
    if ids.is_empty() {
        return Err(DeleteError::Nothing);
    }
    if ids.iter().all(|id| {
        result.dev.iter().any(|d| d.id == *id)
            || result.files.iter().any(|f| f.id == *id)
            || result.duplicates.iter().any(|g| g.files.iter().any(|f| f.id == *id))
    }) { Ok(()) } else { Err(DeleteError::UnknownId) }
}

// ------------------------------------------------------------------ one job at a time, in the background

#[derive(Debug, PartialEq, Eq)]
pub enum StartError {
    AlreadyRunning,
    NoThread,
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub running: bool,
    pub deleting: bool,
    pub items_seen: u64,
    pub result: Option<FinderResult>,
    pub report: Option<FinderDeleteReport>,
}

#[derive(Default)]
struct State {
    running: bool,
    deleting: bool,
    last: Option<FinderResult>,
    report: Option<FinderDeleteReport>,
}

struct Shared {
    state: Mutex<State>,
    progress: AtomicU64,
    dirs: Mutex<Option<Dirs>>,
    limit: Mutex<Option<Duration>>,
    ask_docker: Mutex<bool>,
    trash: Mutex<Trash>,
}

#[derive(Clone)]
pub struct Finder {
    shared: Arc<Shared>,
}

impl Default for Finder {
    fn default() -> Self {
        Finder {
            shared: Arc::new(Shared {
                state: Mutex::new(State::default()),
                progress: AtomicU64::new(0),
                dirs: Mutex::new(None),
                limit: Mutex::new(None),
                ask_docker: Mutex::new(true),
                trash: Mutex::new(recycle),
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

impl Finder {
    /// Tests: use these folders, and never call the real `docker`.
    pub fn use_dirs(&self, dirs: Dirs) {
        *self.shared.dirs.lock().unwrap_or_else(|e| e.into_inner()) = Some(dirs);
        *self.shared.ask_docker.lock().unwrap_or_else(|e| e.into_inner()) = false;
    }

    /// Tests: throw files away this way instead of using the real Recycle Bin.
    pub fn use_trash(&self, trash: Trash) {
        *self.shared.trash.lock().unwrap_or_else(|e| e.into_inner()) = trash;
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

    /// `duplicates`: also compare your files to find copies (slower).
    pub fn start(&self, duplicates: bool) -> Result<(), StartError> {
        self.start_job(None, duplicates)
    }

    /// The ids must have been checked with `check_ids` first.
    pub fn start_delete(&self, ids: Vec<u32>) -> Result<(), StartError> {
        self.start_job(Some(ids), false)
    }

    fn start_job(&self, delete_ids: Option<Vec<u32>>, duplicates: bool) -> Result<(), StartError> {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.running {
            return Err(StartError::AlreadyRunning);
        }
        state.running = true;
        state.deleting = delete_ids.is_some();
        self.shared.progress.store(0, Ordering::Relaxed);
        let dirs = self.shared.dirs.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_else(Dirs::from_env);
        let custom = *self.shared.limit.lock().unwrap_or_else(|e| e.into_inner());
        let ask_docker = *self.shared.ask_docker.lock().unwrap_or_else(|e| e.into_inner());
        let trash = *self.shared.trash.lock().unwrap_or_else(|e| e.into_inner());
        let before = state.last.clone();
        // a delete is followed by the same kind of search as before
        let duplicates = if delete_ids.is_some() { before.as_ref().is_some_and(|r| r.duplicates_scanned) } else { duplicates };
        let shared = self.shared.clone();
        let spawned = std::thread::Builder::new().name("finder-job".into()).spawn(move || {
            let _done = Done(shared.clone());
            lower_priority();
            if let (Some(ids), Some(result)) = (delete_ids, before) {
                let report = delete(&dirs, &result, &ids, custom.unwrap_or(DELETE_LIMIT), &shared.progress, trash);
                let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                state.report = Some(report);
                state.deleting = false;
                shared.progress.store(0, Ordering::Relaxed);
            }
            let dups = duplicates.then(|| custom.unwrap_or(DUP_LIMIT));
            let result = scan(&dirs, custom.unwrap_or(SCAN_LIMIT), &shared.progress, ask_docker, dups);
            shared.state.lock().unwrap_or_else(|e| e.into_inner()).last = Some(result);
        });
        if spawned.is_err() {
            state.running = false;
            state.deleting = false;
            return Err(StartError::NoThread);
        }
        Ok(())
    }

    /// The last scan, for checking ids before a delete.
    pub fn last_result(&self) -> Option<FinderResult> {
        self.shared.state.lock().unwrap_or_else(|e| e.into_inner()).last.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::random_hex;
    use std::fs::File;

    const MB: usize = 1024 * 1024;

    fn temp() -> PathBuf {
        let p = std::env::temp_dir().join(format!("rm-find-{}", random_hex(6)));
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn file(path: &Path, bytes: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![1u8; bytes]).unwrap();
    }

    fn age(path: &Path, days: u64) {
        let mut o = File::options();
        o.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            o.write(true).custom_flags(0x0200_0000);
        }
        o.open(path).unwrap().set_modified(SystemTime::now() - DAY * days as u32).unwrap();
    }

    fn quick_dups(home: &Path) -> FinderResult {
        scan(&dirs(home), Duration::from_secs(30), &AtomicU64::new(0), false, Some(Duration::from_secs(30)))
    }

    fn fake_trash(path: &Path) -> std::io::Result<()> {
        fs::remove_file(path)
    }

    fn dirs(home: &Path) -> Dirs {
        Dirs { home: Some(home.to_path_buf()), ..Dirs::default() }
    }

    fn quick(home: &Path) -> FinderResult {
        scan(&dirs(home), Duration::from_secs(30), &AtomicU64::new(0), false, None)
    }

    /// A project with a big node_modules / target next to its project file.
    fn project(home: &Path, rel: &str, kind: DevKind, mb: usize) -> PathBuf {
        let root = home.join(rel);
        file(&root.join(kind.marker()), 10);
        file(&root.join("src/main.rs"), 10);
        let dev = root.join(kind.folder());
        file(&dev.join("pkg/big.bin"), mb * MB);
        file(&dev.join("small.txt"), 5);
        dev
    }

    #[test]
    fn finds_node_modules_and_rust_target_next_to_their_project_file_biggest_first() {
        let home = temp();
        let nm = project(&home, "code/webapp", DevKind::NodeModules, 12);
        let tg = project(&home, "code/tool", DevKind::RustTarget, 30);
        let r = quick(&home);
        assert_eq!(r.dev.len(), 2);
        assert_eq!(r.dev[0].kind, DevKind::RustTarget);
        assert_eq!(Path::new(&r.dev[0].path), tg);
        assert_eq!(r.dev[0].project, "tool");
        assert_eq!(r.dev[0].bytes, (30 * MB + 5) as u64);
        assert_eq!(r.dev[0].files, 2);
        assert_eq!(Path::new(&r.dev[1].path), nm);
        assert_eq!((r.dev[0].id, r.dev[1].id), (0, 1));
        assert!(!r.scan_id.is_empty() && !r.stopped_early);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn folders_without_their_project_file_small_ones_and_nested_ones_are_ignored() {
        let home = temp();
        // a folder called node_modules with no package.json next to it: not ours
        file(&home.join("stuff/node_modules/x.bin"), 20 * MB);
        // a "target" with no Cargo.toml
        file(&home.join("proj/target/y.bin"), 20 * MB);
        // too small to matter
        project(&home, "small", DevKind::NodeModules, 1);
        // nested: only the outer one counts, and we never look inside it
        let outer = project(&home, "outer", DevKind::NodeModules, 15);
        file(&outer.join("dep/package.json"), 5);
        file(&outer.join("dep/node_modules/z.bin"), 40 * MB);
        let r = quick(&home);
        assert_eq!(r.dev.len(), 1, "{:?}", r.dev.iter().map(|d| &d.path).collect::<Vec<_>>());
        assert_eq!(Path::new(&r.dev[0].path), outer);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn appdata_git_and_cargo_folders_are_not_searched() {
        let home = temp();
        project(&home, "AppData/Local/app", DevKind::NodeModules, 20);
        project(&home, ".cargo/registry/x", DevKind::RustTarget, 20);
        project(&home, "ok/proj", DevKind::NodeModules, 20);
        let r = quick(&home);
        assert_eq!(r.dev.len(), 1);
        assert!(r.dev[0].path.contains("proj"));
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn unused_days_come_from_the_project_files_and_the_folder() {
        let home = temp();
        let old = project(&home, "old", DevKind::NodeModules, 12);
        let active = project(&home, "active", DevKind::NodeModules, 12);
        for dev in [&old, &active] {
            age(&dev.parent().unwrap().join("package.json"), 200);
            age(&dev.join("pkg/big.bin"), 200);
            age(&dev.join("pkg"), 200);
            age(dev, 200);
        }
        age(&active.parent().unwrap().join("package.json"), 3); // edited 3 days ago
        let r = quick(&home);
        let days = |name: &str| r.dev.iter().find(|d| d.project == name).unwrap().unused_days;
        assert!(days("old") >= 199, "{}", days("old"));
        assert!(days("active") <= 4, "{}", days("active"));
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn delete_removes_only_the_chosen_folder_and_keeps_the_project() {
        let home = temp();
        let a = project(&home, "a", DevKind::NodeModules, 12);
        let b = project(&home, "b", DevKind::RustTarget, 13);
        let r = quick(&home);
        let id_a = r.dev.iter().find(|d| Path::new(&d.path) == a).unwrap().id;
        let report = delete(&dirs(&home), &r, &[id_a], Duration::from_secs(30), &AtomicU64::new(0), fake_trash);
        assert_eq!(report.items.len(), 1);
        assert!(report.items[0].removed);
        assert_eq!(report.freed_bytes, (12 * MB + 5) as u64);
        assert!(!a.exists(), "the node_modules folder is gone");
        assert!(
            a.parent().unwrap().join("package.json").exists() && a.parent().unwrap().join("src/main.rs").exists(),
            "the project stays"
        );
        assert!(b.exists(), "not chosen = not touched");
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_folder_that_no_longer_passes_the_check_is_refused() {
        let home = temp();
        let a = project(&home, "a", DevKind::NodeModules, 12);
        let r = quick(&home);
        // after the scan, the project file disappears (so it may be something else now)
        fs::remove_file(a.parent().unwrap().join("package.json")).unwrap();
        let report = delete(&dirs(&home), &r, &[0], Duration::from_secs(30), &AtomicU64::new(0), fake_trash);
        assert_eq!(report.refused.len(), 1);
        assert_eq!(Path::new(&report.refused[0]), a);
        assert!(a.join("pkg/big.bin").exists(), "nothing deleted");
        // a folder outside the user folder is refused even if the list says so
        let other = temp();
        let mut fake = r.clone();
        fake.dev[0].path = other.join("node_modules").to_string_lossy().to_string();
        let report = delete(&dirs(&home), &fake, &[0], Duration::from_secs(30), &AtomicU64::new(0), fake_trash);
        assert_eq!(report.refused.len(), 1);
        fs::remove_dir_all(home).unwrap();
        fs::remove_dir_all(other).unwrap();
    }

    #[test]
    fn ids_must_come_from_the_latest_scan() {
        let home = temp();
        project(&home, "a", DevKind::NodeModules, 12);
        let r = quick(&home);
        assert_eq!(check_ids(Some(&r), &r.scan_id, &[0]), Ok(()));
        assert_eq!(check_ids(Some(&r), "old-scan", &[0]), Err(DeleteError::StaleScan));
        assert_eq!(check_ids(None, "x", &[0]), Err(DeleteError::StaleScan));
        assert_eq!(check_ids(Some(&r), &r.scan_id, &[7]), Err(DeleteError::UnknownId));
        assert_eq!(check_ids(Some(&r), &r.scan_id, &[]), Err(DeleteError::Nothing));
        fs::remove_dir_all(home).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn links_are_never_followed_when_searching_or_deleting() {
        let home = temp();
        let outside = temp();
        file(&outside.join("package.json"), 5);
        file(&outside.join("node_modules/big.bin"), 20 * MB);
        std::os::unix::fs::symlink(&outside, home.join("link")).unwrap();
        let a = project(&home, "a", DevKind::NodeModules, 12);
        std::os::unix::fs::symlink(&outside, a.join("evil")).unwrap();
        let r = quick(&home);
        assert_eq!(r.dev.len(), 1, "the link was not searched");
        delete(&dirs(&home), &r, &[0], Duration::from_secs(30), &AtomicU64::new(0), fake_trash);
        assert!(outside.join("node_modules/big.bin").exists(), "the target of a link is never touched");
        fs::remove_dir_all(home).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_inside_a_dev_folder_is_never_followed() {
        let home = temp();
        let outside = temp();
        file(&outside.join("precious.txt"), 100);
        let a = project(&home, "a", DevKind::NodeModules, 12);
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(a.join("evil"))
            .arg(&outside)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        let r = quick(&home);
        assert_eq!(r.dev.len(), 1);
        delete(&dirs(&home), &r, &[0], Duration::from_secs(30), &AtomicU64::new(0), fake_trash);
        assert!(outside.join("precious.txt").exists(), "the target of a junction is never touched");
        let _ = fs::remove_dir(a.join("evil"));
        fs::remove_dir_all(home).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    fn a_zero_time_limit_stops_the_scan_and_says_so() {
        let home = temp();
        for i in 0..600 {
            file(&home.join(format!("many/f{i}")), 1);
        }
        let r = scan(&dirs(&home), Duration::ZERO, &AtomicU64::new(0), false, None);
        assert!(r.stopped_early);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn docker_output_is_read_and_the_disk_file_is_found() {
        let text = concat!(
            r#"{"Active":"3","Reclaimable":"2.1GB (80%)","Size":"2.6GB","TotalCount":"10","Type":"Images"}"#,
            "\n",
            "garbage line\n",
            r#"{"Active":"0","Reclaimable":"500MB","Size":"500MB","TotalCount":"4","Type":"Build Cache"}"#,
            "\n",
        );
        let rows = parse_docker_df(text);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            (rows[0].kind.as_str(), rows[0].size.as_str(), rows[0].reclaimable.as_str()),
            ("Images", "2.6GB", "2.1GB (80%)")
        );
        assert_eq!(rows[1].kind, "Build Cache");
        assert!(parse_docker_df("").is_empty() && parse_docker_df("Cannot connect to the Docker daemon").is_empty());

        let local = temp();
        file(&local.join("Docker/wsl/disk/docker_data.vhdx"), 3 * MB);
        let files = docker_disk_files(&Some(local.clone()));
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].bytes, (3 * MB) as u64);
        assert!(docker_disk_files(&None).is_empty());
        fs::remove_dir_all(local).unwrap();
    }

    #[test]
    fn big_files_and_old_downloads_are_listed_and_never_twice() {
        let home = temp();
        file(&home.join("Videos/movie.mkv"), 101 * MB);
        file(&home.join("Videos/small.mkv"), 5 * MB);
        file(&home.join("Downloads/old.iso"), 3 * MB);
        file(&home.join("Downloads/new.zip"), 3 * MB);
        file(&home.join("Downloads/tiny-old.txt"), 100);
        file(&home.join("Downloads/old-and-huge.iso"), 102 * MB);
        file(&home.join("Documents/notes.txt"), 3 * MB); // old, but not in Downloads
        for old in ["Downloads/old.iso", "Downloads/tiny-old.txt", "Downloads/old-and-huge.iso", "Documents/notes.txt"] {
            age(&home.join(old), 120);
        }
        let r = quick(&home);
        let named = |kind: FileKind| r.files.iter().filter(|f| f.kind == kind).map(|f| f.name.as_str()).collect::<Vec<_>>();
        assert_eq!(named(FileKind::Big), vec!["movie.mkv"]);
        assert_eq!(named(FileKind::Download), vec!["old-and-huge.iso", "old.iso"], "biggest first");
        assert!(r.files.iter().all(|f| f.id as usize >= r.dev.len()), "ids never overlap with folders");
        let ids: std::collections::HashSet<_> = r.files.iter().map(|f| f.id).collect();
        assert_eq!(ids.len(), r.files.len());
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn files_go_to_the_trash_one_by_one_and_only_the_chosen_ones() {
        let home = temp();
        file(&home.join("Videos/a.mkv"), 101 * MB);
        file(&home.join("Videos/b.mkv"), 102 * MB);
        let r = quick(&home);
        let a = r.files.iter().find(|f| f.name == "a.mkv").unwrap().id;
        assert_eq!(check_ids(Some(&r), &r.scan_id, &[a]), Ok(()));
        let report = delete(&dirs(&home), &r, &[a], Duration::from_secs(30), &AtomicU64::new(0), fake_trash);
        assert_eq!(report.items.len(), 1);
        assert!(report.items[0].removed && report.items[0].recycled);
        assert_eq!(report.freed_bytes, (101 * MB) as u64);
        assert!(!home.join("Videos/a.mkv").exists() && home.join("Videos/b.mkv").exists());
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_file_that_changed_or_moved_since_the_scan_is_refused() {
        let home = temp();
        file(&home.join("Videos/a.mkv"), 101 * MB);
        file(&home.join("Videos/b.mkv"), 102 * MB);
        let r = quick(&home);
        let id = |n: &str| r.files.iter().find(|f| f.name == n).unwrap().id;
        file(&home.join("Videos/a.mkv"), 103 * MB); // changed after the scan (different size)
        let report = delete(&dirs(&home), &r, &[id("a.mkv")], Duration::from_secs(30), &AtomicU64::new(0), fake_trash);
        assert_eq!(report.refused.len(), 1);
        assert!(home.join("Videos/a.mkv").exists());
        // a path outside your folder, even if the list says so
        let other = temp();
        file(&other.join("x.bin"), 101 * MB);
        let mut fake = r.clone();
        fake.files[0].path = other.join("x.bin").to_string_lossy().to_string();
        fake.files[0].bytes = (101 * MB) as u64;
        let report = delete(&dirs(&home), &fake, &[fake.files[0].id], Duration::from_secs(30), &AtomicU64::new(0), fake_trash);
        assert_eq!(report.refused.len(), 1);
        assert!(other.join("x.bin").exists());
        fs::remove_dir_all(home).unwrap();
        fs::remove_dir_all(other).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn the_real_recycle_bin_takes_a_file_and_keeps_it_restorable() {
        let dir = temp();
        let f = dir.join(format!("rm-recycle-test-{}.txt", random_hex(4)));
        fs::write(&f, "tiny test file made by the tests, safe to empty").unwrap();
        recycle(&f).unwrap();
        assert!(!f.exists(), "gone from its folder (it is in the Recycle Bin)");
        assert!(recycle(&dir.join("not-there.txt")).is_err(), "a missing file is an error, never a silent success");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn identical_files_are_grouped_oldest_first_and_near_copies_are_not() {
        let home = temp();
        file(&home.join("Documents/a.bin"), 6 * MB);
        file(&home.join("Downloads/a copy.bin"), 6 * MB);
        file(&home.join("Pictures/trips/a.bin"), 6 * MB);
        // same size, different content (changed in the middle)
        fs::create_dir_all(home.join("Music")).unwrap();
        fs::write(home.join("Music/near.bin"), vec![2u8; 6 * MB]).unwrap();
        let mut data = vec![2u8; 6 * MB];
        data[3 * MB] = 9;
        fs::write(home.join("Music/near2.bin"), data).unwrap();
        // too small, and outside the six folders
        file(&home.join("Documents/small1"), 4 * MB);
        file(&home.join("Documents/small2"), 4 * MB);
        file(&home.join("Other/a.bin"), 6 * MB);
        age(&home.join("Pictures/trips/a.bin"), 300);
        let r = quick_dups(&home);
        assert!(r.duplicates_scanned);
        assert_eq!(r.duplicates.len(), 1, "{:?}", r.duplicates.iter().map(|g| g.files.len()).collect::<Vec<_>>());
        let g = &r.duplicates[0];
        assert_eq!((g.bytes, g.files.len()), ((6 * MB) as u64, 3));
        assert!(g.files[0].path.contains("trips"), "the oldest copy comes first (the one to keep)");
        let ids: HashSet<u32> = g.files.iter().map(|f| f.id).collect();
        assert_eq!(ids.len(), 3);
        assert!(ids.iter().all(|i| *i as usize >= r.dev.len() + r.files.len()));
        assert!(!quick(&home).duplicates_scanned, "a normal search does not read your files");
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn at_least_one_copy_always_stays() {
        let home = temp();
        for n in ["Documents/a.bin", "Downloads/b.bin", "Desktop/c.bin"] {
            file(&home.join(n), 6 * MB);
        }
        let r = quick_dups(&home);
        let all: Vec<u32> = r.duplicates[0].files.iter().map(|f| f.id).collect();
        assert_eq!(check_ids(Some(&r), &r.scan_id, &all), Ok(()));
        // asking for every copy: every one is refused, nothing is touched
        let report = delete(&dirs(&home), &r, &all, Duration::from_secs(30), &AtomicU64::new(0), fake_trash);
        assert_eq!((report.items.len(), report.refused.len()), (0, 3));
        // two of three: both go, the third stays
        let report = delete(&dirs(&home), &r, &all[1..], Duration::from_secs(30), &AtomicU64::new(0), fake_trash);
        assert_eq!(report.items.len(), 2);
        assert_eq!(report.freed_bytes, (12 * MB) as u64);
        let left = ["Documents/a.bin", "Downloads/b.bin", "Desktop/c.bin"].iter().filter(|n| home.join(n).exists()).count();
        assert_eq!(left, 1);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_copy_is_refused_when_the_other_copy_changed_after_the_search() {
        let home = temp();
        file(&home.join("Documents/a.bin"), 6 * MB);
        file(&home.join("Downloads/b.bin"), 6 * MB);
        let r = quick_dups(&home);
        let keep = &r.duplicates[0].files[0];
        let gone = &r.duplicates[0].files[1];
        // the copy that should stay is edited (same size, different content)
        let mut data = vec![1u8; 6 * MB];
        data[10] = 7;
        fs::write(&keep.path, data).unwrap();
        let report = delete(&dirs(&home), &r, &[gone.id], Duration::from_secs(30), &AtomicU64::new(0), fake_trash);
        assert_eq!(report.items.len(), 0);
        assert_eq!(report.refused.len(), 1);
        assert!(Path::new(&gone.path).exists() && Path::new(&keep.path).exists());
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_zero_time_limit_stops_the_duplicate_search_and_says_so() {
        let home = temp();
        for i in 0..300 {
            file(&home.join(format!("Documents/f{i}")), 1);
        }
        let r = scan(&dirs(&home), Duration::from_secs(30), &AtomicU64::new(0), false, Some(Duration::ZERO));
        assert!(r.stopped_early && r.duplicates.is_empty());
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn one_job_at_a_time_and_a_delete_is_followed_by_a_new_scan() {
        let home = temp();
        let a = project(&home, "a", DevKind::NodeModules, 12);
        let finder = Finder::default();
        finder.use_dirs(dirs(&home));
        finder.use_trash(fake_trash);
        finder.start(false).unwrap();
        for _ in 0..200 {
            if !finder.status().running {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let first = finder.last_result().unwrap();
        assert_eq!(first.dev.len(), 1);
        finder.start_delete(vec![0]).unwrap();
        assert_eq!(finder.start(false), Err(StartError::AlreadyRunning));
        for _ in 0..200 {
            let s = finder.status();
            if !s.running && s.report.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let status = finder.status();
        assert_eq!(status.report.unwrap().items.len(), 1);
        assert!(status.result.unwrap().dev.is_empty(), "measured again after deleting");
        assert!(!a.exists());
        fs::remove_dir_all(home).unwrap();
    }
}

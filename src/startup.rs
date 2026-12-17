//! "What starts when I log in?" (Windows). Lists the usual places and lets you switch YOUR OWN
//! entries off and on again.
//!
//! Switching uses Windows' own `StartupApproved` flag (the one Task Manager's Startup tab uses):
//! the entry itself is never edited or deleted, so switching it back on restores everything.
//! Not covered: scheduled tasks and services.

use serde::Serialize;

/// A list longer than this is cut (a damaged registry must not flood the page).
const MAX_ENTRIES: usize = 200;
/// Commands are shown, never run. Cut so one odd value cannot bloat the page.
const MAX_COMMAND_CHARS: usize = 300;
const MAX_NAME_CHARS: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    UserRun,
    MachineRun,
    MachineRun32,
    UserFolder,
    MachineFolder,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::UserRun, Kind::MachineRun, Kind::MachineRun32, Kind::UserFolder, Kind::MachineFolder];

    fn slug(self) -> &'static str {
        match self {
            Kind::UserRun => "user-run",
            Kind::MachineRun => "machine-run",
            Kind::MachineRun32 => "machine-run32",
            Kind::UserFolder => "user-folder",
            Kind::MachineFolder => "machine-folder",
        }
    }

    fn from_slug(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.slug() == s)
    }

    fn label(self) -> &'static str {
        match self {
            Kind::UserRun => "Registry (your account)",
            Kind::MachineRun => "Registry (all users)",
            Kind::MachineRun32 => "Registry (all users, 32-bit)",
            Kind::UserFolder => "Startup folder (your account)",
            Kind::MachineFolder => "Startup folder (all users)",
        }
    }

    /// Only your own entries can be switched without an administrator.
    fn is_yours(self) -> bool {
        matches!(self, Kind::UserRun | Kind::UserFolder)
    }
}

/// One thing found on the PC, before it is combined with its on/off flag.
#[derive(Debug, Clone, PartialEq)]
pub struct Raw {
    pub kind: Kind,
    /// The registry value name, or the file name in the startup folder. This is the key of the flag.
    pub key: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StartupEntry {
    /// `<kind>:<key>`. The page sends it back to switch the entry; only ids from the list are accepted.
    pub id: String,
    pub name: String,
    pub command: String,
    pub source: &'static str,
    pub enabled: bool,
    pub can_toggle: bool,
    /// Why it cannot be switched here (shown on the page).
    pub note: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct StartupList {
    /// False on systems where this feature does not exist (not Windows).
    pub supported: bool,
    pub entries: Vec<StartupEntry>,
}

// ------------------------------------------------------------------ the on/off flag

/// Windows stores a small binary value per entry. First byte: even (2, 6) = enabled, odd (3, 7) = disabled.
/// No value at all means enabled.
pub fn is_enabled(flag: Option<&[u8]>) -> bool {
    flag.and_then(|b| b.first()).is_none_or(|first| first % 2 == 0)
}

/// What to write to switch an entry. Disabled carries the time (Windows FILETIME), like Task Manager does.
pub fn flag_bytes(enabled: bool, unix_secs: u64) -> [u8; 12] {
    let mut out = [0u8; 12];
    if enabled {
        out[0] = 2;
    } else {
        out[0] = 3;
        let filetime = (unix_secs + 11_644_473_600) * 10_000_000; // 100 ns since 1601
        out[4..].copy_from_slice(&filetime.to_le_bytes());
    }
    out
}

// ------------------------------------------------------------------ pure logic

fn cut(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// A startup folder entry is shown without its extension ("Discord.lnk" -> "Discord").
fn display_name(kind: Kind, key: &str) -> String {
    let name = match kind {
        Kind::UserFolder | Kind::MachineFolder => key.rsplit_once('.').map_or(key, |(stem, _)| stem),
        _ => key,
    };
    cut(name, MAX_NAME_CHARS)
}

/// Combines what was found with the on/off flags. `flag` looks up the flag of one entry.
/// `own_name` is Rust Monitor's own start-at-login entry: it is managed by its own commands.
pub fn build_entries(raw: Vec<Raw>, flag: impl Fn(Kind, &str) -> Option<Vec<u8>>, own_name: &str) -> Vec<StartupEntry> {
    let mut entries: Vec<StartupEntry> = raw
        .into_iter()
        .take(MAX_ENTRIES)
        .map(|r| {
            let is_self = r.kind == Kind::UserRun && r.key == own_name;
            let (can_toggle, note) = if is_self {
                (false, Some("This is Rust Monitor itself. Use: rust-monitor-server --remove-autostart".to_string()))
            } else if !r.kind.is_yours() {
                (false, Some("Applies to all users: change it in Task Manager (needs an administrator).".to_string()))
            } else {
                (true, None)
            };
            StartupEntry {
                id: format!("{}:{}", r.kind.slug(), r.key),
                name: display_name(r.kind, &r.key),
                command: cut(&r.command, MAX_COMMAND_CHARS),
                source: r.kind.label(),
                enabled: is_enabled(flag(r.kind, &r.key).as_deref()),
                can_toggle,
                note,
            }
        })
        .collect();
    entries.sort_by_key(|e| (e.name.to_lowercase(), e.id.clone()));
    entries
}

/// What a switch request would change, or why it is refused. Only ids that are in the list are accepted.
pub fn plan_switch(entries: &[StartupEntry], id: &str) -> Result<(Kind, String), SwitchError> {
    let entry = entries.iter().find(|e| e.id == id).ok_or(SwitchError::Unknown)?;
    if !entry.can_toggle {
        return Err(SwitchError::NotAllowed(entry.note.clone().unwrap_or_default()));
    }
    let (slug, key) = id.split_once(':').ok_or(SwitchError::Unknown)?;
    let kind = Kind::from_slug(slug).ok_or(SwitchError::Unknown)?;
    Ok((kind, key.to_string()))
}

#[derive(Debug, PartialEq)]
pub enum SwitchError {
    Unknown,
    NotAllowed(String),
    Failed(String),
}

// ------------------------------------------------------------------ Windows: the real registry and folders

#[cfg(windows)]
mod windows_impl {
    use std::{path::PathBuf, time::SystemTime};

    use winreg::{
        RegKey, RegValue,
        enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_BINARY},
    };

    use super::*;

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const RUN_32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
    const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

    fn root(kind: Kind) -> RegKey {
        RegKey::predef(if kind.is_yours() { HKEY_CURRENT_USER } else { HKEY_LOCAL_MACHINE })
    }

    fn approved_path(kind: Kind) -> String {
        let leaf = match kind {
            Kind::UserRun | Kind::MachineRun => "Run",
            Kind::MachineRun32 => "Run32",
            Kind::UserFolder | Kind::MachineFolder => "StartupFolder",
        };
        format!(r"{APPROVED}\{leaf}")
    }

    fn folder(kind: Kind) -> Option<PathBuf> {
        let base = match kind {
            Kind::UserFolder => std::env::var_os("APPDATA")?,
            Kind::MachineFolder => std::env::var_os("PROGRAMDATA")?,
            _ => return None,
        };
        Some(PathBuf::from(base).join(r"Microsoft\Windows\Start Menu\Programs\Startup"))
    }

    pub fn read_raw() -> Vec<Raw> {
        let mut out = Vec::new();
        for (kind, path) in [(Kind::UserRun, RUN), (Kind::MachineRun, RUN), (Kind::MachineRun32, RUN_32)] {
            // A key that is missing or not readable simply has no entries.
            let Ok(key) = root(kind).open_subkey_with_flags(path, KEY_READ) else { continue };
            for (name, _) in key.enum_values().filter_map(Result::ok) {
                let command = key.get_value::<String, _>(&name).unwrap_or_default();
                out.push(Raw { kind, key: name, command });
            }
        }
        for kind in [Kind::UserFolder, Kind::MachineFolder] {
            let Some(dir) = folder(kind) else { continue };
            let Ok(items) = std::fs::read_dir(dir) else { continue };
            for item in items.filter_map(Result::ok) {
                let file_name = item.file_name().to_string_lossy().into_owned();
                if file_name.eq_ignore_ascii_case("desktop.ini") || !item.path().is_file() {
                    continue;
                }
                out.push(Raw { kind, key: file_name, command: item.path().display().to_string() });
            }
        }
        out
    }

    fn read_flag(kind: Kind, key: &str) -> Option<Vec<u8>> {
        let approved = root(kind).open_subkey_with_flags(approved_path(kind), KEY_READ).ok()?;
        approved.get_raw_value(key).ok().map(|v| v.bytes.to_vec())
    }

    pub fn list() -> StartupList {
        StartupList { supported: true, entries: build_entries(read_raw(), read_flag, crate::local::AUTOSTART_NAME) }
    }

    pub fn set_enabled(id: &str, enabled: bool) -> Result<StartupEntry, SwitchError> {
        let entries = list().entries;
        let (kind, key) = plan_switch(&entries, id)?;
        let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let value = RegValue { bytes: flag_bytes(enabled, secs).to_vec().into(), vtype: REG_BINARY };
        let (approved, _) = root(kind)
            .create_subkey_with_flags(approved_path(kind), KEY_SET_VALUE | KEY_READ)
            .map_err(|e| SwitchError::Failed(format!("cannot open the Windows startup settings: {e}")))?;
        approved.set_raw_value(&key, &value).map_err(|e| SwitchError::Failed(format!("cannot save: {e}")))?;
        list().entries.into_iter().find(|e| e.id == id).ok_or(SwitchError::Unknown)
    }
}

#[cfg(windows)]
pub use windows_impl::{list, set_enabled};

#[cfg(not(windows))]
pub fn list() -> StartupList {
    StartupList { supported: false, entries: Vec::new() }
}

#[cfg(not(windows))]
pub fn set_enabled(_id: &str, _enabled: bool) -> Result<StartupEntry, SwitchError> {
    Err(SwitchError::Failed("the startup list exists only on Windows".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(kind: Kind, key: &str, command: &str) -> Raw {
        Raw { kind, key: key.into(), command: command.into() }
    }

    #[test]
    fn the_flag_is_read_the_way_windows_writes_it() {
        assert!(is_enabled(None), "no flag = enabled");
        assert!(is_enabled(Some(&[])), "empty = enabled");
        assert!(is_enabled(Some(&[2, 0, 0, 0])));
        assert!(is_enabled(Some(&[6, 0, 0, 0])));
        assert!(!is_enabled(Some(&[3, 0, 0, 0])));
        assert!(!is_enabled(Some(&[7, 0, 0, 0])));
    }

    #[test]
    fn written_flags_read_back_correctly() {
        assert!(is_enabled(Some(&flag_bytes(true, 1_700_000_000))));
        assert!(!is_enabled(Some(&flag_bytes(false, 1_700_000_000))));
        let off = flag_bytes(false, 0);
        assert_eq!(off[0], 3);
        // 1970-01-01 as a Windows FILETIME
        assert_eq!(u64::from_le_bytes(off[4..].try_into().unwrap()), 116_444_736_000_000_000);
        assert_eq!(flag_bytes(true, 5), [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn entries_get_their_flag_their_name_and_a_stable_order() {
        let list = build_entries(
            vec![
                raw(Kind::UserRun, "zeta", "z.exe"),
                raw(Kind::UserFolder, "Discord.lnk", r"C:\Startup\Discord.lnk"),
                raw(Kind::UserRun, "Alpha", "a.exe"),
            ],
            |kind, key| (kind == Kind::UserRun && key == "zeta").then(|| vec![3, 0, 0, 0]),
            "RustMonitor",
        );
        let names: Vec<_> = list.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "Discord", "zeta"]);
        assert!(!list[2].enabled, "zeta was switched off");
        assert!(list[0].enabled && list[1].enabled);
        assert_eq!(list[1].id, "user-folder:Discord.lnk");
        assert_eq!(list[1].source, "Startup folder (your account)");
    }

    #[test]
    fn only_your_own_entries_can_be_switched_and_rust_monitor_is_protected() {
        let list = build_entries(
            vec![
                raw(Kind::UserRun, "Mine", "m.exe"),
                raw(Kind::MachineRun, "Everyone", "e.exe"),
                raw(Kind::MachineFolder, "Shared.lnk", "s"),
                raw(Kind::UserRun, "RustMonitor", "rm.exe"),
            ],
            |_, _| None,
            "RustMonitor",
        );
        let by = |n: &str| list.iter().find(|e| e.name == n).unwrap();
        assert!(by("Mine").can_toggle && by("Mine").note.is_none());
        assert!(!by("Everyone").can_toggle);
        assert!(by("Everyone").note.as_deref().unwrap().contains("Task Manager"));
        assert!(!by("Shared").can_toggle);
        assert!(!by("RustMonitor").can_toggle);
        assert!(by("RustMonitor").note.as_deref().unwrap().contains("--remove-autostart"));
    }

    #[test]
    fn a_switch_request_must_name_an_entry_from_the_list() {
        let list = build_entries(vec![raw(Kind::UserRun, "Mine: odd", "m.exe"), raw(Kind::MachineRun, "All", "a")], |_, _| None, "RustMonitor");
        // names may contain ':'; only the first one ends the kind
        assert_eq!(plan_switch(&list, "user-run:Mine: odd"), Ok((Kind::UserRun, "Mine: odd".to_string())));
        assert_eq!(plan_switch(&list, "user-run:Nope"), Err(SwitchError::Unknown));
        assert_eq!(plan_switch(&list, "../../etc:passwd"), Err(SwitchError::Unknown));
        assert_eq!(plan_switch(&list, ""), Err(SwitchError::Unknown));
        assert!(matches!(plan_switch(&list, "machine-run:All"), Err(SwitchError::NotAllowed(_))));
    }

    #[test]
    fn long_text_is_cut_without_splitting_a_character() {
        let list = build_entries(vec![raw(Kind::UserRun, &"é".repeat(500), &"ü".repeat(900))], |_, _| None, "x");
        assert_eq!(list[0].name.chars().count(), MAX_NAME_CHARS);
        assert_eq!(list[0].command.chars().count(), MAX_COMMAND_CHARS);
    }

    #[test]
    fn a_huge_list_is_cut() {
        let many: Vec<Raw> = (0..MAX_ENTRIES + 50).map(|i| raw(Kind::UserRun, &format!("e{i}"), "x")).collect();
        assert_eq!(build_entries(many, |_, _| None, "x").len(), MAX_ENTRIES);
    }

    #[cfg(windows)]
    #[test]
    fn the_real_registry_can_be_listed() {
        let list = list();
        assert!(list.supported);
        assert!(list.entries.iter().all(|e| !e.id.is_empty() && !e.source.is_empty()));
    }
}

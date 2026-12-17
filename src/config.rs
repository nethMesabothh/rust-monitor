use std::path::PathBuf;

/// Per-user folder for this program, e.g. `%APPDATA%\rust-monitor\<kind>`
/// on Windows or `~/.local/share/rust-monitor/<kind>` elsewhere.
/// `kind` keeps the agent's files apart from the server's.
pub fn data_dir(kind: &str) -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("XDG_DATA_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("rust-monitor").join(kind)
}

/// Reads an environment variable; empty or blank counts as "not set".
pub fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// Writes a file that only the current user should read (secrets).
/// On Unix this sets mode 0600. On Windows the file inherits the permissions
/// of the user's own profile folder, which other users cannot read by default.
pub fn write_private(path: &std::path::Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    // `mode()` above only applies when the file is CREATED. If it already existed with looser
    // permissions (say 0644), tighten them explicitly before any secret goes in.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(contents)
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn private_files_are_owner_only() {
        let dir = std::env::temp_dir().join(format!("rm-priv-{}", crate::auth::random_hex(6)));
        let file = dir.join("sub").join("secret.json");
        super::write_private(&file, b"{}").unwrap();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "mode was {mode:o}");

        // A file that already exists with loose permissions must be tightened too.
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        super::write_private(&file, b"{\"new\":1}").unwrap();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "existing file kept mode {mode:o}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"new\":1}");
        std::fs::remove_dir_all(dir).ok();
    }
}

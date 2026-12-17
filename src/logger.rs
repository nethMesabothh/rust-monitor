//! A tiny logger: timestamped lines to the console and, optionally, to a file that
//! rotates itself so it can never fill the disk. (A Windows service has no console.)

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

pub struct Logger {
    console: bool,
    file: Option<LogFile>,
}

struct LogFile {
    path: PathBuf,
    handle: File,
    size: u64,
    max_bytes: u64,
}

impl Logger {
    pub fn console() -> Self {
        Logger { console: true, file: None }
    }

    /// File only (for services). At `max_bytes`, `x.log` becomes `x.log.1`
    /// (the previous `.1` is deleted), so at most about 2 x `max_bytes` stay on disk.
    pub fn file(path: PathBuf, max_bytes: u64) -> io::Result<Self> {
        let handle = OpenOptions::new().create(true).append(true).open(&path)?;
        let size = handle.metadata()?.len();
        Ok(Logger { console: false, file: Some(LogFile { path, handle, size, max_bytes }) })
    }

    pub fn log(&mut self, message: &str) {
        let line = format!("{} {message}\n", utc_stamp(unix_now()));
        if self.console {
            print!("{line}");
            let _ = io::stdout().flush();
        }
        if let Some(f) = &mut self.file {
            // A full disk must never crash the monitor: ignore write errors.
            let _ = f.write_line(&line);
        }
    }
}

impl LogFile {
    fn write_line(&mut self, line: &str) -> io::Result<()> {
        if self.size + line.len() as u64 > self.max_bytes {
            let old = self.path.with_extension("log.1");
            let _ = fs::remove_file(&old);
            fs::rename(&self.path, &old)?;
            self.handle = OpenOptions::new().create(true).append(true).open(&self.path)?;
            self.size = 0;
        }
        self.handle.write_all(line.as_bytes())?;
        self.size += line.len() as u64;
        Ok(())
    }
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Seconds since 1970 -> (year, month, day) in UTC, without a date library.
/// Uses the well-known "civil from days" algorithm by Howard Hinnant.
pub fn civil_date(secs: u64) -> (i64, i64, i64) {
    let days = (secs / 86_400) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097); // day of era
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Seconds since 1970 -> "2026-12-17T09:03:30Z" (UTC).
pub fn utc_stamp(secs: u64) -> String {
    let (year, month, day) = civil_date(secs);
    let rem = secs % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_dates() {
        assert_eq!(utc_stamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_stamp(951_782_400), "2000-02-29T00:00:00Z"); // leap day
        assert_eq!(utc_stamp(1_000_000_000), "2001-09-09T01:46:40Z");
        assert_eq!(utc_stamp(1_797_498_210), "2026-12-17T09:03:30Z");
        assert_eq!(utc_stamp(4_102_444_799), "2099-12-31T23:59:59Z");
        assert_eq!(utc_stamp(1_709_251_199), "2024-02-29T23:59:59Z");
    }

    #[test]
    fn file_rotates_and_stays_bounded() {
        let dir = std::env::temp_dir().join(format!("rm-log-{}", crate::auth::random_hex(6)));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("agent.log");
        let mut log = Logger::file(path.clone(), 200).unwrap();
        for i in 0..50 {
            log.log(&format!("line number {i}"));
        }
        let current = fs::metadata(&path).unwrap().len();
        let rotated = fs::metadata(dir.join("agent.log.1")).unwrap().len();
        assert!(current <= 200 && rotated <= 200, "current {current}, rotated {rotated}");
        assert!(fs::read_to_string(&path).unwrap().contains("line number 49"), "newest line is in the current file");
        assert!(!dir.join("agent.log.2").exists(), "only one old file is kept");
        fs::remove_dir_all(dir).ok();
    }
}

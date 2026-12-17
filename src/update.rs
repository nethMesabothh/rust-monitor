//! "Is there a newer version?" for PERSONAL mode. It asks GitHub's public release list once in a while
//! (at most every 6 hours) and says nothing else: no data about you or this PC is sent (a generic
//! program name is the only header). It never downloads or installs anything: the page offers a button that
//! opens the release page in your browser. Turn it off with `"check_updates": false` in settings.json.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

const API_URL: &str = "https://api.github.com/repos/nethMesabothh/rust-monitor/releases/latest";
/// The only place the "open" button may send you.
const PAGE_PREFIX: &str = "https://github.com/nethMesabothh/rust-monitor/releases";
const FRESH_FOR: Duration = Duration::from_secs(6 * 3600);
const RETRY_AFTER_PROBLEM: Duration = Duration::from_secs(600);

/// What the page is told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Info {
    pub current: String,
    /// The newest release, when GitHub could be asked.
    pub latest: Option<String>,
    pub newer: bool,
    /// False when the check is switched off in settings.json.
    pub enabled: bool,
    /// Why the check could not be done (no internet, repo not public, ...). Shown quietly or not at all.
    pub problem: Option<String>,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
}

struct State {
    enabled: bool,
    api_url: String,
    cache: Option<(Instant, Info, Option<String>)>, // when, what, release page
}

#[derive(Clone)]
pub struct Updater {
    inner: Arc<Mutex<State>>,
}

impl Default for Updater {
    fn default() -> Self {
        Updater { inner: Arc::new(Mutex::new(State { enabled: true, api_url: API_URL.into(), cache: None })) }
    }
}

/// "v1.4.0" or "1.4.0" -> (1, 4, 0). Anything else is not a version.
pub fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.trim().trim_start_matches(['v', 'V']).split('.');
    let mut next = || parts.next()?.parse::<u64>().ok();
    let v = (next()?, next()?, next()?);
    if parts.next().is_some() { None } else { Some(v) }
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

pub fn is_release_page(url: &str) -> bool {
    url == PAGE_PREFIX || url.strip_prefix(PAGE_PREFIX).is_some_and(|rest| rest.starts_with('/'))
}

fn current() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

impl Updater {
    pub fn configure(&self, enabled: bool) {
        self.inner.lock().unwrap().enabled = enabled;
    }

    /// For tests: ask this address instead of GitHub.
    pub fn use_api_url(&self, url: &str) {
        let mut s = self.inner.lock().unwrap();
        s.api_url = url.to_string();
        s.cache = None;
    }

    pub async fn check(&self) -> Info {
        let (enabled, api_url) = {
            let s = self.inner.lock().unwrap();
            if s.enabled
                && let Some((when, info, _)) = &s.cache
            {
                let limit = if info.problem.is_some() { RETRY_AFTER_PROBLEM } else { FRESH_FOR };
                if when.elapsed() < limit {
                    return info.clone();
                }
            }
            (s.enabled, s.api_url.clone())
        };
        if !enabled {
            return Info { current: current(), latest: None, newer: false, enabled: false, problem: None };
        }
        let (info, page) = match fetch(&api_url).await {
            Ok(r) => {
                let newer = is_newer(&r.tag_name, &current());
                let info = Info {
                    current: current(),
                    latest: Some(r.tag_name.trim_start_matches(['v', 'V']).to_string()),
                    newer,
                    enabled: true,
                    problem: None,
                };
                (info, Some(r.html_url))
            }
            Err(problem) => (Info { current: current(), latest: None, newer: false, enabled: true, problem: Some(problem) }, None),
        };
        self.inner.lock().unwrap().cache = Some((Instant::now(), info.clone(), page));
        info
    }

    /// The release page of the newest version, only when it is newer and really on our GitHub page.
    pub fn page_to_open(&self) -> Option<String> {
        let s = self.inner.lock().unwrap();
        let (_, info, page) = s.cache.as_ref()?;
        let page = page.as_ref()?;
        (info.newer && is_release_page(page)).then(|| page.clone())
    }
}

async fn fetch(url: &str) -> Result<Release, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent("rust-monitor-update-check")
        .build()
        .map_err(|_| "cannot start the check".to_string())?;
    let response = client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|_| "cannot reach GitHub (no internet?)".to_string())?;
    match response.status().as_u16() {
        200 => response.json::<Release>().await.map_err(|_| "GitHub's answer was not understood".to_string()),
        404 => Err("no public release found (the project may still be private)".into()),
        403 | 429 => Err("GitHub says: too many checks, try later".into()),
        code => Err(format!("GitHub answered {code}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number_not_by_text() {
        assert_eq!(parse_version("v1.4.0"), Some((1, 4, 0)));
        assert_eq!(parse_version("1.10.2"), Some((1, 10, 2)));
        for bad in ["", "1.4", "1.4.0.1", "v1.x.0", "latest"] {
            assert_eq!(parse_version(bad), None, "{bad:?}");
        }
        assert!(is_newer("v1.4.1", "1.4.0"));
        assert!(is_newer("v1.10.0", "1.9.0"), "10 is bigger than 9");
        assert!(!is_newer("v1.4.0", "1.4.0"));
        assert!(!is_newer("v1.3.9", "1.4.0"));
        assert!(!is_newer("nonsense", "1.4.0"), "never claims an update it cannot read");
    }

    #[test]
    fn only_our_release_pages_may_be_opened() {
        assert!(is_release_page("https://github.com/nethMesabothh/rust-monitor/releases/tag/v1.5.0"));
        assert!(is_release_page("https://github.com/nethMesabothh/rust-monitor/releases"));
        for bad in [
            "https://github.com/nethMesabothh/rust-monitor/releasesevil",
            "https://evil.example/nethMesabothh/rust-monitor/releases/tag/v1",
            "http://github.com/nethMesabothh/rust-monitor/releases/tag/v1",
            "file:///C:/Windows/System32/calc.exe",
            "",
        ] {
            assert!(!is_release_page(bad), "{bad:?}");
        }
    }
}

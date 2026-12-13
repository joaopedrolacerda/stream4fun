//! Tells the user when a newer release is published on GitHub. It only informs: nothing is
//! downloaded or replaced automatically.

use crate::{AppState, APP_VERSION};
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const REPOSITORY_URL: &str = env!("CARGO_PKG_REPOSITORY");
const GITHUB: &str = "https://github.com/";
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Clone, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct UpdateInfo {
    current: &'static str,
    /// Set only when it is newer than the running version.
    latest: Option<String>,
    release_url: Option<String>,
    /// Windows executable attached to the release, when this server runs on Windows.
    download_url: Option<String>,
    runs_on_windows: bool,
}

pub struct UpdateChecker {
    http: reqwest::Client,
    /// `None` turns the check off.
    api_url: Option<String>,
    checked: Mutex<Option<(Instant, Option<Release>)>>,
}

impl UpdateChecker {
    pub fn new(http: reqwest::Client) -> Self {
        let api_url = REPOSITORY_URL
            .strip_prefix(GITHUB)
            .map(|repo| format!("https://api.github.com/repos/{repo}/releases/latest"));
        Self { http, api_url, checked: Mutex::default() }
    }

    pub fn with_url(http: reqwest::Client, api_url: Option<String>) -> Self {
        Self { http, api_url, checked: Mutex::default() }
    }

    async fn latest_release(&self) -> Option<Release> {
        let api_url = self.api_url.as_deref()?;
        let mut checked = self.checked.lock().await;
        if let Some((checked_at, release)) = checked.as_ref() {
            if checked_at.elapsed() < CHECK_EVERY {
                return release.clone();
            }
        }
        // Failures are remembered too: being offline must not cost a request per page load.
        let release = self.fetch(api_url).await.ok();
        *checked = Some((Instant::now(), release.clone()));
        release
    }

    async fn fetch(&self, api_url: &str) -> reqwest::Result<Release> {
        let response = self.http.get(api_url).timeout(TIMEOUT).send().await?;
        response.error_for_status()?.json().await
    }
}

pub async fn check(State(state): State<AppState>) -> Json<UpdateInfo> {
    let release = state.updates.latest_release().await;
    Json(describe(release, APP_VERSION, cfg!(windows)))
}

fn describe(release: Option<Release>, current: &'static str, runs_on_windows: bool) -> UpdateInfo {
    let newer = release.filter(|r| {
        is_newer(&r.tag_name, current) && r.html_url.starts_with(GITHUB)
    });
    let download_url = newer.as_ref().filter(|_| runs_on_windows).and_then(|r| {
        r.assets
            .iter()
            .find(|a| a.name.ends_with(".exe") && a.browser_download_url.starts_with(GITHUB))
            .map(|a| a.browser_download_url.clone())
    });
    UpdateInfo {
        current,
        latest: newer.as_ref().map(|r| r.tag_name.trim_start_matches('v').to_string()),
        release_url: newer.map(|r| r.html_url),
        download_url,
        runs_on_windows,
    }
}

/// Unreadable versions are never newer, so an odd tag cannot nag the user.
fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(candidate), Some(current)) => candidate > current,
        _ => false,
    }
}

fn parse_version(text: &str) -> Option<[u64; 3]> {
    let mut parts = text.trim().trim_start_matches('v').split('.').map(|p| p.parse().ok());
    let version = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Release {
        serde_json::from_value(serde_json::json!({
            "tag_name": tag,
            "html_url": format!("https://github.com/a/b/releases/tag/{tag}"),
            "assets": [
                { "name": "notes.txt", "browser_download_url": "https://github.com/a/b/notes.txt" },
                { "name": "app.exe", "browser_download_url": "https://github.com/a/b/app.exe" }
            ]
        }))
        .unwrap()
    }

    #[test]
    fn compares_versions_numerically() {
        assert!(is_newer("v0.10.0", "0.9.9"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("v0.2.0", "0.2.0"));
        assert!(!is_newer("v0.1.9", "0.2.0"));
        assert!(!is_newer("nightly", "0.2.0"));
        assert!(!is_newer("v0.3.0-beta", "0.2.0"));
    }

    #[test]
    fn offers_the_executable_only_on_windows() {
        let windows = describe(Some(release("v0.3.0")), "0.2.0", true);
        assert_eq!(windows.latest.as_deref(), Some("0.3.0"));
        assert_eq!(windows.download_url.as_deref(), Some("https://github.com/a/b/app.exe"));
        assert!(describe(Some(release("v0.3.0")), "0.2.0", false).download_url.is_none());
    }

    #[test]
    fn says_nothing_when_up_to_date_or_from_elsewhere() {
        assert!(describe(Some(release("v0.2.0")), "0.2.0", true).latest.is_none());
        assert!(describe(None, "0.2.0", true).latest.is_none());
        let foreign = Release { html_url: "https://evil.example".into(), ..release("v9.0.0") };
        assert!(describe(Some(foreign), "0.2.0", true).latest.is_none());
    }
}

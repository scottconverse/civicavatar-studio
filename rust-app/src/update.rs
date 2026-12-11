//! Opt-in update check.
//!
//! Off by default. When the `update_check` setting is on, the app asks GitHub
//! once a day for the newest release number. It sends a fixed User-Agent and
//! nothing else: no cookies, no query data, no personal data.

use serde::Serialize;
use std::env;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Where the check goes unless `CIVICAVATAR_UPDATE_URL` says otherwise.
pub const UPDATE_URL: &str =
    "https://api.github.com/repos/scottconverse/civicavatar-studio/releases/latest";
pub const UPDATE_URL_ENV: &str = "CIVICAVATAR_UPDATE_URL";
pub const USER_AGENT: &str = "CivicAvatar-update-check";
/// At most one outbound call per day.
pub const CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const TIMEOUT: Duration = Duration::from_secs(5);

pub fn update_url() -> String {
    env::var(UPDATE_URL_ENV)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| UPDATE_URL.to_string())
}

/// The answer of one check, cached in memory.
#[derive(Clone, Debug, Serialize)]
pub struct UpdateInfo {
    pub enabled: bool,
    pub current: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    pub newer: bool,
    /// Only kept when it is a GitHub page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub checked_at: String,
    pub error: Option<String>,
}

#[derive(Clone)]
pub struct UpdateChecker {
    url: Arc<String>,
    cache: Arc<Mutex<Option<(Instant, UpdateInfo)>>>,
}

impl UpdateChecker {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: Arc::new(url.into()),
            cache: Arc::new(Mutex::new(None)),
        }
    }

    pub fn from_env() -> Self {
        Self::new(update_url())
    }

    /// The cached answer if it is younger than a day.
    fn cached(&self, force: bool) -> Option<UpdateInfo> {
        if force {
            return None;
        }
        let guard = self.cache.lock().unwrap();
        guard
            .as_ref()
            .filter(|(at, _)| at.elapsed() < CACHE_TTL)
            .map(|(_, info)| info.clone())
    }

    /// Check for a newer release. Any problem becomes an `error` in plain
    /// words with `newer: false`; this never panics.
    pub async fn check(&self, current: &str, force: bool) -> UpdateInfo {
        if let Some(info) = self.cached(force) {
            return info;
        }
        let info = self.fetch(current).await;
        *self.cache.lock().unwrap() = Some((Instant::now(), info.clone()));
        info
    }

    async fn fetch(&self, current: &str) -> UpdateInfo {
        let client = match reqwest::Client::builder()
            .timeout(TIMEOUT)
            .user_agent(USER_AGENT)
            .build()
        {
            Ok(c) => c,
            Err(e) => return failed(current, format!("Could not start the update check: {e}")),
        };
        let resp = match client.get(self.url.as_str()).send().await {
            Ok(r) => r,
            Err(e) => {
                return failed(
                    current,
                    format!("Could not reach GitHub to check for updates: {e}"),
                )
            }
        };
        let status = resp.status();
        if !status.is_success() {
            return failed(
                current,
                format!(
                    "GitHub answered with status {status}. The release page may be private or not set up yet."
                ),
            );
        }
        let body: serde_json::Value = match resp.json().await {
            Ok(v) => v,
            Err(_) => {
                return failed(
                    current,
                    "GitHub sent an answer this app does not understand.".to_string(),
                )
            }
        };
        let latest = match body.get("tag_name").and_then(|v| v.as_str()) {
            Some(tag) if !tag.trim().is_empty() => tag.trim().to_string(),
            _ => {
                return failed(
                    current,
                    "GitHub sent an answer this app does not understand.".to_string(),
                )
            }
        };
        let url = body
            .get("html_url")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|u| u.starts_with("https://github.com/"))
            .map(str::to_string);

        UpdateInfo {
            enabled: true,
            current: current.to_string(),
            newer: is_newer(current, &latest),
            latest: Some(latest),
            url,
            checked_at: now_iso(),
            error: None,
        }
    }
}

fn failed(current: &str, error: String) -> UpdateInfo {
    UpdateInfo {
        enabled: true,
        current: current.to_string(),
        latest: None,
        newer: false,
        url: None,
        checked_at: now_iso(),
        error: Some(error),
    }
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// A version as numbers plus an optional pre-release suffix.
#[derive(Debug, PartialEq, Eq)]
pub struct Version {
    pub numbers: Vec<u64>,
    pub pre: Option<Vec<String>>,
}

/// Parse `"v1.2.3"`, `"0.10.0"`, `"1.0.0-rc.1"`. A leading `v` and build
/// metadata (`+...`) are ignored.
pub fn parse_version(raw: &str) -> Version {
    let mut s = raw.trim();
    if let Some(rest) = s.strip_prefix('v').or_else(|| s.strip_prefix('V')) {
        s = rest;
    }
    let s = s.split('+').next().unwrap_or(s);
    let (numbers, pre) = match s.split_once('-') {
        Some((n, p)) => (n, Some(p)),
        None => (s, None),
    };
    let numbers = numbers
        .split('.')
        .map(|part| part.trim().parse::<u64>().unwrap_or(0))
        .collect();
    let pre = pre.map(|p| p.split('.').map(|x| x.to_string()).collect());
    Version { numbers, pre }
}

/// Numeric compare, so 0.10.0 > 0.9.0. A release beats its pre-release
/// (`1.0.0` > `1.0.0-rc.1`).
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let a = parse_version(a);
    let b = parse_version(b);
    let len = a.numbers.len().max(b.numbers.len());
    for i in 0..len {
        let x = a.numbers.get(i).copied().unwrap_or(0);
        let y = b.numbers.get(i).copied().unwrap_or(0);
        match x.cmp(&y) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    match (&a.pre, &b.pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => {
            for (p, q) in x.iter().zip(y.iter()) {
                let ord = match (p.parse::<u64>(), q.parse::<u64>()) {
                    (Ok(n), Ok(m)) => n.cmp(&m),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => p.cmp(q),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            x.len().cmp(&y.len())
        }
    }
}

/// True when `latest` is a newer version than `current`.
pub fn is_newer(current: &str, latest: &str) -> bool {
    compare_versions(latest, current) == std::cmp::Ordering::Greater
}

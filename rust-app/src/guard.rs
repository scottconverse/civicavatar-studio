//! Browser-safety guard for the local API.
//!
//! The app listens on 127.0.0.1 only, but a web page the user opens can still
//! send a plain form post (multipart uploads need no CORS preflight) or load
//! a local file through a cross-site tag. DNS rebinding can reach the server
//! too. This middleware rejects requests that clearly come from a browser
//! page on another site, while leaving ordinary local callers (curl, the
//! MCP server, TownReporter) alone: they send no Origin and no Sec-Fetch-Site.

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::json;

/// Extra origins a caller may allow, comma separated, e.g. the Vite dev server.
pub const ALLOWED_ORIGINS_ENV: &str = "CIVICAVATAR_ALLOWED_ORIGINS";

#[derive(Clone, Debug)]
pub struct GuardConfig {
    pub port: u16,
    /// Origins from `CIVICAVATAR_ALLOWED_ORIGINS`, lowercased and trimmed.
    pub extra_origins: Vec<String>,
}

impl GuardConfig {
    pub fn from_env(port: u16) -> Self {
        let extra_origins = std::env::var(ALLOWED_ORIGINS_ENV)
            .unwrap_or_default()
            .split(',')
            .map(normalize_origin)
            .filter(|s| !s.is_empty())
            .collect();
        Self {
            port,
            extra_origins,
        }
    }

    /// The Host values this app answers to.
    fn hosts(&self) -> Vec<String> {
        let mut hosts = vec![
            format!("127.0.0.1:{}", self.port),
            format!("localhost:{}", self.port),
            format!("[::1]:{}", self.port),
        ];
        if self.port == 80 {
            hosts.extend([
                "127.0.0.1".to_string(),
                "localhost".to_string(),
                "[::1]".to_string(),
            ]);
        }
        hosts
    }

    /// A `Host` header is allowed only when it names this machine and port.
    pub fn host_allowed(&self, raw: &str) -> bool {
        let host = raw.trim().to_ascii_lowercase();
        self.hosts().iter().any(|h| h == &host)
    }

    /// An `Origin` header is allowed for this app's own pages and for the
    /// extra origins named in the environment.
    pub fn origin_allowed(&self, raw: &str) -> bool {
        let origin = normalize_origin(raw);
        if origin.is_empty() || origin == "null" {
            return false;
        }
        self.hosts()
            .into_iter()
            .map(|h| format!("http://{h}"))
            .chain(self.extra_origins.iter().cloned())
            .any(|allowed| allowed == origin)
    }
}

fn normalize_origin(raw: &str) -> String {
    raw.trim().trim_end_matches('/').to_ascii_lowercase()
}

fn reject(message: String) -> Response {
    (StatusCode::FORBIDDEN, axum::Json(json!({ "error": message }))).into_response()
}

fn header_text(headers: &HeaderMap, name: &str) -> Option<Result<String, ()>> {
    headers
        .get(name)
        .map(|v| v.to_str().map(str::to_string).map_err(|_| ()))
}

/// axum middleware: run only on the API routes.
pub async fn api_guard(State(cfg): State<GuardConfig>, req: Request, next: Next) -> Response {
    let headers = req.headers();

    // A browser tells us where it came from. "cross-site" is a page on
    // another site (an <img> or <video> tag counts too).
    match header_text(headers, "sec-fetch-site") {
        Some(Ok(site)) if site.eq_ignore_ascii_case("cross-site") => {
            return reject(
                "This request came from another website. The CivicAvatar API only accepts requests from this computer.".to_string(),
            )
        }
        Some(Err(())) => {
            return reject(
                "This request had an unreadable Sec-Fetch-Site header, so it was refused.".to_string(),
            )
        }
        _ => {}
    }

    // Host catches DNS rebinding: a page on evil.test that resolves to
    // 127.0.0.1 still sends its own name here.
    match header_text(headers, header::HOST.as_str()) {
        Some(Ok(host)) if !cfg.host_allowed(&host) => {
            return reject(format!(
                "This request used the address \"{host}\". The CivicAvatar API only answers at 127.0.0.1:{}.",
                cfg.port
            ))
        }
        Some(Err(())) => {
            return reject("This request had an unreadable Host header, so it was refused.".to_string())
        }
        _ => {}
    }

    // A page on another site sends an Origin. Local callers send none.
    match header_text(headers, header::ORIGIN.as_str()) {
        Some(Ok(origin)) if !cfg.origin_allowed(&origin) => {
            return reject(format!(
                "This request came from another website (\"{origin}\"). The CivicAvatar API only accepts requests from its own pages."
            ))
        }
        Some(Err(())) => {
            return reject("This request had an unreadable Origin header, so it was refused.".to_string())
        }
        _ => {}
    }

    next.run(req).await
}

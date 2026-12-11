//! Script drafting and translation for the saved Writer choice.
//!
//! Two calls:
//! - `/api/script/draft` takes a topic, a web page or the user's notes and
//!   asks the saved Writer for a spoken script of about `seconds` long.
//! - `/api/script/translate` asks the saved Writer to translate a script for
//!   speaking aloud.
//!
//! The saved choice lives in `engine_choices` (job `writer`). Automatic means
//! the best ready LOCAL Writer, which is Ollama on this PC. A page is fetched
//! by this server (never by the model); only its readable text is sent on.
//! Sign-in Writers run with their tools off or in a read-only mode, because
//! page text could carry instructions.

use crate::cli_writers;
use crate::config::AppConfig;
use crate::db::JobStore;
use crate::engines::{self, LOCAL_WRITER_MODEL};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// How long the page fetch may take, all redirects included.
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// The largest page body we accept, in bytes.
pub const MAX_PAGE_BYTES: usize = 2 * 1024 * 1024;

/// The most page text we hand to a Writer, in characters.
pub const MAX_PAGE_CHARS: usize = 12_000;

/// Spoken words per minute, used to turn `seconds` into a word count.
pub const WORDS_PER_MINUTE: u32 = 150;

/// The cloud model the plan names for Ollama Cloud.
pub const CLOUD_WRITER_MODEL: &str = "deepseek-v4.1-flash:1017-cloud";

// ---- Prompts (all in one place, easy to change) --------------------------

/// `{TOPIC}`, `{WORDS}`, `{SECONDS}` are filled in.
pub const TOPIC_PROMPT: &str = "You write scripts for short spoken news videos. \
Write a spoken script about this topic:\n{TOPIC}\n\n\
Length: about {WORDS} words (about {SECONDS} seconds read aloud at {WPM} words per minute).\n\
Rules: plain spoken sentences; no stage directions, headings, notes, labels or markdown; \
no bullet points; do not mention that this is a script. Reply with the script only.";

/// `{WORDS}`, `{SECONDS}`, `{WPM}`, `{PAGE}` are filled in.
pub const URL_PROMPT: &str = "You write scripts for short spoken news videos. \
Below is the readable text of a web page.\n\
Write a spoken script of about {WORDS} words (about {SECONDS} seconds at {WPM} words per minute) \
that tells the story on the page.\n\
Rules: use only facts found in the page text; plain spoken sentences; no stage directions, \
headings, notes, labels or markdown; do not mention the page. Reply with the script only.\n\n\
PAGE TEXT:\n{PAGE}";

/// `{WORDS}`, `{SECONDS}`, `{WPM}`, `{NOTES}` are filled in.
pub const TEXT_PROMPT: &str = "You write scripts for short spoken news videos. \
Tidy these notes into a spoken script.\n\
Length: about {WORDS} words (about {SECONDS} seconds at {WPM} words per minute).\n\
Rules: keep the facts; plain spoken sentences; no stage directions, headings, notes, labels \
or markdown; do not mention that these were notes. Reply with the script only.\n\n\
NOTES:\n{NOTES}";

/// `{LANGUAGE}`, `{TEXT}` are filled in.
pub const TRANSLATE_PROMPT: &str = "Translate this script into {LANGUAGE} for speaking aloud. \
Keep names as they are; translate everything else. \
Reply with the translation only, with no notes and no quotation marks.\n\nTEXT:\n{TEXT}";

// ---- Request and answer types --------------------------------------------

#[derive(Deserialize)]
pub struct DraftRequest {
    /// `topic`, `url` or `text`.
    pub source: String,
    pub value: String,
    pub seconds: Option<f64>,
}

#[derive(Deserialize)]
pub struct TranslateRequest {
    pub text: String,
    pub language: String,
}

#[derive(Debug, Serialize)]
pub struct ScriptAnswer {
    pub text: String,
    pub engine: String,
    pub seconds_taken: f64,
}

/// A plain-words failure. `BadRequest` maps to 400, `Failed` to 502.
#[derive(Debug, PartialEq)]
pub enum ScriptError {
    BadRequest(String),
    Failed(String),
}

impl ScriptError {
    pub fn message(&self) -> &str {
        match self {
            ScriptError::BadRequest(m) | ScriptError::Failed(m) => m,
        }
    }
}

// ---- Settings used by the public calls (tests override them) -------------

pub struct ScriptEnv {
    pub ollama_url: String,
    /// Tests point this at a local server; the app never allows it.
    pub allow_private_hosts: bool,
    pub fetch_timeout: Duration,
}

impl ScriptEnv {
    pub fn from_environment() -> Self {
        let ollama_url = std::env::var("CIVICAVATAR_OLLAMA_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:11434".to_string())
            .trim_end_matches('/')
            .to_string();
        ScriptEnv {
            ollama_url,
            allow_private_hosts: false,
            fetch_timeout: FETCH_TIMEOUT,
        }
    }
}

// ---- The two public calls ------------------------------------------------

pub async fn draft(
    cfg: &AppConfig,
    store: &JobStore,
    req: DraftRequest,
) -> Result<ScriptAnswer, ScriptError> {
    draft_with(cfg, store, req, &ScriptEnv::from_environment()).await
}

pub async fn translate(
    cfg: &AppConfig,
    store: &JobStore,
    req: TranslateRequest,
) -> Result<ScriptAnswer, ScriptError> {
    translate_with(cfg, store, req, &ScriptEnv::from_environment()).await
}

pub async fn draft_with(
    cfg: &AppConfig,
    store: &JobStore,
    req: DraftRequest,
    env: &ScriptEnv,
) -> Result<ScriptAnswer, ScriptError> {
    let value = req.value.trim().to_string();
    if value.is_empty() {
        return Err(ScriptError::BadRequest(
            "There is nothing to write about yet.".to_string(),
        ));
    }
    let seconds = normal_seconds(req.seconds);
    let words = words_for(seconds);
    let source = req.source.trim().to_ascii_lowercase();

    let prompt = match source.as_str() {
        "topic" => fill_topic(&value, words, seconds),
        "text" => TEXT_PROMPT
            .replace("{WORDS}", &words.to_string())
            .replace("{SECONDS}", &seconds.to_string())
            .replace("{WPM}", &WORDS_PER_MINUTE.to_string())
            .replace("{NOTES}", &value),
        "url" => {
            let page = fetch_page_with(&value, env)
                .await
                .map_err(ScriptError::BadRequest)?;
            URL_PROMPT
                .replace("{WORDS}", &words.to_string())
                .replace("{SECONDS}", &seconds.to_string())
                .replace("{WPM}", &WORDS_PER_MINUTE.to_string())
                .replace("{PAGE}", &page)
        }
        _ => {
            return Err(ScriptError::BadRequest(
                "Choose where the script comes from: a topic, a link or your notes.".to_string(),
            ))
        }
    };

    run_writer(cfg, store, &prompt, env).await
}

pub async fn translate_with(
    cfg: &AppConfig,
    store: &JobStore,
    req: TranslateRequest,
    env: &ScriptEnv,
) -> Result<ScriptAnswer, ScriptError> {
    let text = req.text.trim();
    if text.is_empty() {
        return Err(ScriptError::BadRequest(
            "There is no text to translate yet.".to_string(),
        ));
    }
    let language = req.language.trim();
    if language.is_empty() {
        return Err(ScriptError::BadRequest(
            "Choose a language to translate into.".to_string(),
        ));
    }
    let prompt = TRANSLATE_PROMPT
        .replace("{LANGUAGE}", language)
        .replace("{TEXT}", text);
    run_writer(cfg, store, &prompt, env).await
}

fn fill_topic(topic: &str, words: u32, seconds: u32) -> String {
    TOPIC_PROMPT
        .replace("{TOPIC}", topic)
        .replace("{WORDS}", &words.to_string())
        .replace("{SECONDS}", &seconds.to_string())
        .replace("{WPM}", &WORDS_PER_MINUTE.to_string())
}

/// A sane length: 10 to 1800 seconds, 60 when missing.
fn normal_seconds(raw: Option<f64>) -> u32 {
    let s = raw.unwrap_or(60.0);
    if !s.is_finite() || s <= 0.0 {
        return 60;
    }
    (s.round() as u32).clamp(10, 1800)
}

fn words_for(seconds: u32) -> u32 {
    ((seconds * WORDS_PER_MINUTE) / 60).max(20)
}

// ---- The saved Writer choice ---------------------------------------------

/// The engine id to use: the saved choice, or the best ready local Writer
/// (Automatic). A saved cloud Writer is used as saved; it is never upgraded.
fn writer_engine(store: &JobStore) -> Result<String, ScriptError> {
    let saved = store.engine_choices().map_err(ScriptError::Failed)?;
    let choice = saved
        .get("writer")
        .cloned()
        .unwrap_or_else(|| "auto".to_string());
    let id = if choice == "auto" {
        engines::auto_order("writer")
            .first()
            .map(|id| id.to_string())
            .ok_or_else(|| {
                ScriptError::Failed("No Writer is ready on this PC. Check the Engines page.".to_string())
            })?
    } else {
        choice
    };
    engines::validate_choice("writer", &id).map_err(ScriptError::BadRequest)?;
    Ok(id)
}

async fn run_writer(
    cfg: &AppConfig,
    store: &JobStore,
    prompt: &str,
    env: &ScriptEnv,
) -> Result<ScriptAnswer, ScriptError> {
    let engine = writer_engine(store)?;
    let started = Instant::now();
    let text = match engine.as_str() {
        "writer.ollama-local" => {
            ollama_chat(&env.ollama_url, LOCAL_WRITER_MODEL, true, prompt)
                .await
                .map_err(ScriptError::Failed)?
        }
        "writer.ollama-cloud" => {
            ollama_chat(&env.ollama_url, CLOUD_WRITER_MODEL, false, prompt)
                .await
                .map_err(ScriptError::Failed)?
        }
        id => {
            let writer = cli_writers::find(id).ok_or_else(|| {
                ScriptError::Failed(format!("There is no sign-in Writer {id}."))
            })?;
            let work = cli_writers::work_dir(cfg).map_err(ScriptError::Failed)?;
            let prompt = prompt.to_string();
            tokio::task::spawn_blocking(move || {
                cli_writers::run(writer, &prompt, cli_writers::CLI_TIMEOUT, &work)
            })
            .await
            .map_err(|e| ScriptError::Failed(format!("The Writer stopped early: {e}")))?
            .map_err(ScriptError::Failed)?
        }
    };
    let text = tidy_script(&text);
    if text.is_empty() {
        return Err(ScriptError::Failed(
            "The Writer sent back no words.".to_string(),
        ));
    }
    let seconds_taken = (started.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    Ok(ScriptAnswer {
        text,
        engine,
        seconds_taken,
    })
}

/// The writer output with surrounding space and blank runs tidied.
fn tidy_script(text: &str) -> String {
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() && lines.last().map(|l| l.is_empty()).unwrap_or(true) {
            continue;
        }
        lines.push(line);
    }
    lines
        .join("\n")
        .trim()
        .trim_matches('"')
        .trim()
        .to_string()
}

// ---- Ollama ---------------------------------------------------------------

/// Ask Ollama for a chat answer. `keep_alive: 0` is sent for local models so
/// the model unloads straight away and does not hold the GPU.
async fn ollama_chat(
    url: &str,
    model: &str,
    keep_alive_zero: bool,
    prompt: &str,
) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|e| format!("Could not make the web client: {e}"))?;
    // `think: false` saves a reasoning model's thinking pass (about 8 s here);
    // the script quality is the same without it. Local models get a large
    // context because the first load can be slow.
    let mut body = json!({
        "model": model,
        "messages": [{ "role": "user", "content": prompt }],
        "stream": false,
        "think": false
    });
    if keep_alive_zero {
        body["keep_alive"] = json!(0);
        body["options"] = json!({ "num_ctx": 8192 });
    }
    let resp = client
        .post(format!("{url}/api/chat"))
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                "Ollama took longer than 5 minutes, so I stopped waiting.".to_string()
            } else {
                format!("Ollama did not answer. Is it running? ({e})")
            }
        })?;
    if !resp.status().is_success() {
        return Err(format!("Ollama said {}.", resp.status()));
    }
    let v: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("Ollama sent back something odd: {e}"))?;
    v["message"]["content"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "Ollama sent back no words.".to_string())
}

// ---- Page fetching --------------------------------------------------------

/// Fetch a page and return its readable text, capped at `MAX_PAGE_CHARS`.
pub async fn fetch_page_with(url: &str, env: &ScriptEnv) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .timeout(env.fetch_timeout)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("Could not make the web client: {e}"))?;
    let mut url = reqwest::Url::parse(url)
        .map_err(|_| "That does not look like a web link.".to_string())?;
    let mut hops = 0u32;
    loop {
        if !env.allow_private_hosts {
            check_public_url(&url).await?;
        }
        let resp = client.get(url.clone()).send().await.map_err(|e| {
            if e.is_timeout() {
                format!(
                    "The page did not answer within {} seconds.",
                    env.fetch_timeout.as_secs()
                )
            } else {
                format!("Could not fetch the page: {e}")
            }
        })?;
        let status = resp.status();
        if status.is_redirection() {
            hops += 1;
            if hops > 3 {
                return Err("The page redirected more than 3 times, so I stopped.".to_string());
            }
            let location = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| "The page redirected somewhere I could not follow.".to_string())?;
            url = url
                .join(location)
                .map_err(|_| "The page redirected to a link I could not read.".to_string())?;
            continue;
        }
        if !status.is_success() {
            return Err(format!("The page answered with {}.", status.as_u16()));
        }
        let bytes = read_limited(resp, MAX_PAGE_BYTES).await?;
        let html = String::from_utf8_lossy(&bytes);
        let text = strip_html(&html);
        let text: String = text.chars().take(MAX_PAGE_CHARS).collect();
        if text.trim().is_empty() {
            return Err("I could not find readable text on that page.".to_string());
        }
        return Ok(text);
    }
}

/// Read the body, refusing anything larger than `limit` bytes.
async fn read_limited(mut resp: reqwest::Response, limit: usize) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Could not read the page: {e}"))?
    {
        if out.len() + chunk.len() > limit {
            return Err(format!(
                "That page is larger than {} MB, so I stopped.",
                limit / (1024 * 1024)
            ));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Only http/https, and never a loopback or private address.
async fn check_public_url(url: &reqwest::Url) -> Result<(), String> {
    match url.scheme() {
        "http" | "https" => {}
        _ => return Err("Only http and https links can be read.".to_string()),
    }
    let host = url
        .host_str()
        .ok_or_else(|| "That link has no site name.".to_string())?;
    let port = url.port_or_known_default().unwrap_or(80);
    let lower = host.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") {
        return Err("I will not open a link on this machine.".to_string());
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        if is_private_ip(ip) {
            return Err("I will not open a link to a private or local address.".to_string());
        }
        return Ok(());
    }
    let addrs = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| format!("Could not look up {host}: {e}"))?;
    let mut seen = false;
    for addr in addrs {
        seen = true;
        if is_private_ip(addr.ip()) {
            return Err("I will not open a link to a private or local address.".to_string());
        }
    }
    if !seen {
        return Err(format!("Could not look up {host}."));
    }
    Ok(())
}

fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.octets()[0] == 0
                // 100.64.0.0/10, carrier-grade NAT
                || (v4.octets()[0] == 100 && (64..=127).contains(&v4.octets()[1]))
        }
        IpAddr::V6(v6) => {
            v6.is_loopback() || v6.is_unspecified() || v6.is_unique_local() || v6.is_unicast_link_local()
        }
    }
}

/// Turn HTML into plain readable text: drop scripts, styles and navigation,
/// keep the words, and one line per block.
pub fn strip_html(html: &str) -> String {
    let drop = regex::Regex::new(
        r"(?is)<script[^>]*>.*?</script\s*>|<style[^>]*>.*?</style\s*>|<nav[^>]*>.*?</nav\s*>|<header[^>]*>.*?</header\s*>|<footer[^>]*>.*?</footer\s*>|<aside[^>]*>.*?</aside\s*>|<noscript[^>]*>.*?</noscript\s*>|<svg[^>]*>.*?</svg\s*>",
    )
    .expect("drop regex");
    let without = drop.replace_all(html, " ");
    let breaks = regex::Regex::new(
        r"(?i)<\s*(br|/p|/div|/li|/h[1-6]|/tr|/section|/article|/blockquote)[^>]*>",
    )
    .expect("break regex");
    let with_breaks = breaks.replace_all(&without, "\n");
    let tags = regex::Regex::new(r"(?s)<[^>]*>").expect("tag regex");
    let bare = tags.replace_all(&with_breaks, " ");
    let decoded = decode_entities(&bare);
    let mut lines: Vec<String> = Vec::new();
    for line in decoded.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !line.is_empty() {
            lines.push(line);
        }
    }
    lines.join("\n")
}

/// Decode the common HTML entities, including numeric ones.
fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let semi = tail.find(';').filter(|&i| i <= 10);
        let Some(end) = semi else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => {
                if let Some(hex) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
                    u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                } else if let Some(dec) = entity.strip_prefix('#') {
                    dec.parse::<u32>().ok().and_then(char::from_u32)
                } else {
                    None
                }
            }
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    // ---- helpers ---------------------------------------------------------

    fn scratch() -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join(".scratch")
            .join("script");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn test_cfg(root: &Path) -> AppConfig {
        AppConfig {
            data_root: root.to_path_buf(),
            models_dir: root.join("models"),
            tools_dir: root.join("tools"),
            db_path: root.join("state").join("civicavatar.db"),
            profiles_dir: root.join("profiles"),
            outputs_dir: root.join("outputs"),
            logs_dir: root.join("logs"),
            gufo_exe: root.join("gufo").join("gufo.exe"),
            gufo_models_dir: root.join("gufo"),
            gufo_tts_port: 18891,
            ffmpeg_exe: root.join("ffmpeg.exe"),
            ffprobe_exe: root.join("ffprobe.exe"),
            port: 8799,
            flashhead_repo: root.join("fh"),
            flashhead_python: root.join("py.exe"),
            flashhead_warm_worker: root.join("warm.py"),
            flashhead_ckpt_dir: root.join("ckpt"),
            wav2vec_dir: root.join("w2v"),
            backgrounds_dir: root.join("bg"),
            matting_dir: root.join("matting"),
            rvm_addon_dir: root.join("rvm-addon"),
            ui_dir: root.join("ui"),
            latentsync_dir: root.join("halo"),
            aligner_dir: root.join("aligner"),
            envs_dir: root.join("envs"),
            latentsync_python: root.join("ls_py.exe"),
            aligner_python: root.join("align_py.exe"),
        }
    }

    /// A throwaway config and store. The choice defaults to Automatic.
    fn test_state() -> (AppConfig, JobStore) {
        let root = std::env::temp_dir().join(format!(
            "civicavatar_script_{}",
            uuid::Uuid::new_v4().simple()
        ));
        let cfg = test_cfg(&root);
        std::fs::create_dir_all(cfg.db_path.parent().unwrap()).unwrap();
        let store = JobStore::new(cfg.db_path.clone()).unwrap();
        (cfg, store)
    }

    fn env_with(url: String, allow_private: bool) -> ScriptEnv {
        ScriptEnv {
            ollama_url: url,
            allow_private_hosts: allow_private,
            fetch_timeout: Duration::from_secs(10),
        }
    }

    /// A mock Ollama that answers with `text` and records every request body.
    async fn mock_ollama(text: &'static str) -> (String, Arc<Mutex<Vec<serde_json::Value>>>) {
        let seen: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
        let state = seen.clone();
        let app = Router::new()
            .route(
                "/api/chat",
                post(move |Json(body): Json<serde_json::Value>| {
                    let state = state.clone();
                    async move {
                        state.lock().unwrap().push(body);
                        Json(json!({ "message": { "role": "assistant", "content": text } }))
                    }
                }),
            );
        (serve(app).await, seen)
    }

    async fn serve(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}")
    }

    /// A test web server whose only page is `html`.
    async fn serve_page(html: &'static str) -> String {
        let app = Router::new().route(
            "/page",
            get(move || async move { axum::response::Html(html) }),
        );
        serve(app).await
    }

    /// A page whose body is larger than the 2 MB cap.
    async fn serve_huge_page() -> String {
        let big = "x".repeat(MAX_PAGE_BYTES + 1024);
        let app = Router::new().route(
            "/big",
            get(move || {
                let big = big.clone();
                async move { big }
            }),
        );
        serve(app).await
    }

    /// A page that answers only after `delay`.
    async fn serve_slow_page(delay: Duration) -> String {
        let app = Router::new().route(
            "/slow",
            get(move || async move {
                tokio::time::sleep(delay).await;
                axum::response::Html("<p>late</p>")
            }),
        );
        serve(app).await
    }

    // ---- draft: topic / text --------------------------------------------

    #[tokio::test]
    async fn topic_draft_uses_local_writer_with_word_target() {
        let (cfg, store) = test_state();
        let (url, seen) = mock_ollama("Good evening. The council met tonight.").await;
        let answer = draft_with(
            &cfg,
            &store,
            DraftRequest {
                source: "topic".into(),
                value: "the town budget".into(),
                seconds: Some(30.0),
            },
            &env_with(url, false),
        )
        .await
        .unwrap();

        assert_eq!(answer.text, "Good evening. The council met tonight.");
        assert_eq!(answer.engine, "writer.ollama-local");
        let body = seen.lock().unwrap()[0].clone();
        assert_eq!(body["keep_alive"], json!(0), "local model must unload");
        assert_eq!(body["think"], json!(false), "no reasoning pass for a script");
        assert_eq!(body["options"]["num_ctx"], json!(8192), "room for the prompt");
        let prompt = body["messages"][0]["content"].as_str().unwrap();
        assert!(prompt.contains("the town budget"), "{prompt}");
        // 30 s at 150 words per minute is 75 words.
        assert!(prompt.contains("75 words"), "{prompt}");
        assert!(prompt.contains("30 seconds"), "{prompt}");
    }

    #[tokio::test]
    async fn text_draft_tidies_the_notes() {
        let (cfg, store) = test_state();
        let (url, seen) = mock_ollama("The library reopens on Monday.").await;
        let answer = draft_with(
            &cfg,
            &store,
            DraftRequest {
                source: "text".into(),
                value: "lib closed / reopens monday".into(),
                seconds: None,
            },
            &env_with(url, false),
        )
        .await
        .unwrap();
        assert_eq!(answer.text, "The library reopens on Monday.");
        let prompt = seen.lock().unwrap()[0]["messages"][0]["content"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(prompt.contains("lib closed / reopens monday"), "{prompt}");
        // Default length is 60 s -> 150 words.
        assert!(prompt.contains("150 words"), "{prompt}");
    }

    // ---- draft: url ------------------------------------------------------

    #[tokio::test]
    async fn url_draft_strips_html_before_sending() {
        let (cfg, store) = test_state();
        let page = serve_page(
            "<html><head><style>.x{color:red}</style>\
             <script>alert('hi')</script></head>\
             <body><nav>Home About</nav>\
             <h1>Town news</h1><p>The bridge is &amp; stays open.</p>\
             <script>secret()</script><footer>Footer words</footer></body></html>",
        )
        .await;
        let (ollama, seen) = mock_ollama("The bridge stays open.").await;
        let answer = draft_with(
            &cfg,
            &store,
            DraftRequest {
                source: "url".into(),
                value: format!("{page}/page"),
                seconds: Some(60.0),
            },
            &env_with(ollama, true),
        )
        .await
        .unwrap();
        assert_eq!(answer.text, "The bridge stays open.");
        let prompt = seen.lock().unwrap()[0]["messages"][0]["content"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(prompt.contains("The bridge is & stays open."), "{prompt}");
        assert!(prompt.contains("Town news"), "{prompt}");
        for gone in ["<script", "alert", "secret", "color:red", "Home About", "Footer words"] {
            assert!(!prompt.contains(gone), "page leaked {gone:?}: {prompt}");
        }
    }

    #[tokio::test]
    async fn url_refuses_private_and_loopback_addresses() {
        for link in [
            "http://127.0.0.1/page",
            "http://localhost/page",
            "http://10.0.0.5/page",
            "http://192.168.1.10/page",
            "http://172.16.0.1/page",
            "http://169.254.1.1/page",
        ] {
            let env = env_with("http://127.0.0.1:9".into(), false);
            let err = fetch_page_with(link, &env).await.unwrap_err();
            assert!(
                err.contains("private or local") || err.contains("this machine"),
                "{link}: {err}"
            );
        }
    }

    #[tokio::test]
    async fn url_enforces_the_size_limit() {
        let page = serve_huge_page().await;
        let env = env_with("http://127.0.0.1:9".into(), true);
        let err = fetch_page_with(&format!("{page}/big"), &env)
            .await
            .unwrap_err();
        assert!(err.contains("larger than 2 MB"), "{err}");
    }

    #[tokio::test]
    async fn url_enforces_the_timeout() {
        let page = serve_slow_page(Duration::from_secs(3)).await;
        let env = ScriptEnv {
            ollama_url: "http://127.0.0.1:9".into(),
            allow_private_hosts: true,
            fetch_timeout: Duration::from_secs(1),
        };
        let err = fetch_page_with(&format!("{page}/slow"), &env)
            .await
            .unwrap_err();
        assert!(err.contains("did not answer within 1 seconds"), "{err}");
    }

    #[test]
    fn only_http_and_https_are_allowed() {
        let env = ScriptEnv::from_environment();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let err = rt
            .block_on(fetch_page_with("file:///C:/secret.txt", &env))
            .unwrap_err();
        assert!(err.contains("http and https"), "{err}");
    }

    // ---- translate -------------------------------------------------------

    #[tokio::test]
    async fn translate_passes_the_language() {
        let (cfg, store) = test_state();
        let (url, seen) = mock_ollama("Buenas noches. El concejo se reunió.").await;
        let answer = translate_with(
            &cfg,
            &store,
            TranslateRequest {
                text: "Good evening. The council met.".into(),
                language: "Spanish".into(),
            },
            &env_with(url, false),
        )
        .await
        .unwrap();
        assert_eq!(answer.text, "Buenas noches. El concejo se reunió.");
        assert_eq!(answer.engine, "writer.ollama-local");
        let prompt = seen.lock().unwrap()[0]["messages"][0]["content"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(prompt.contains("Spanish"), "{prompt}");
        assert!(prompt.contains("Good evening. The council met."), "{prompt}");
    }

    #[tokio::test]
    async fn translate_empty_text_is_a_bad_request() {
        let (cfg, store) = test_state();
        let err = translate_with(
            &cfg,
            &store,
            TranslateRequest {
                text: "   ".into(),
                language: "Spanish".into(),
            },
            &env_with("http://127.0.0.1:9".into(), false),
        )
        .await
        .unwrap_err();
        assert_eq!(
            err,
            ScriptError::BadRequest("There is no text to translate yet.".to_string())
        );
    }

    // ---- saved choice ----------------------------------------------------

    #[tokio::test]
    async fn a_saved_signin_writer_is_used() {
        let (cfg, store) = test_state();
        store.set_engine_choice("writer", "writer.claude-code").unwrap();
        let script = scratch().join(format!("fake-{}.cmd", uuid::Uuid::new_v4().simple()));
        std::fs::write(&script, "@echo off\r\necho A written script.\r\n").unwrap();
        std::env::set_var("CIVICAVATAR_CLAUDE_CMD", &script);
        let answer = translate_with(
            &cfg,
            &store,
            TranslateRequest {
                text: "Hello.".into(),
                language: "French".into(),
            },
            &env_with("http://127.0.0.1:9".into(), false),
        )
        .await
        .unwrap();
        std::env::remove_var("CIVICAVATAR_CLAUDE_CMD");
        assert_eq!(answer.text, "A written script.");
        assert_eq!(answer.engine, "writer.claude-code");
    }

    #[tokio::test]
    async fn automatic_never_picks_a_cloud_writer() {
        let (_, store) = test_state();
        assert_eq!(writer_engine(&store).unwrap(), "writer.ollama-local");
    }

    // ---- html helpers ----------------------------------------------------

    #[test]
    fn entities_are_decoded() {
        assert_eq!(
            decode_entities("a &amp; b &lt;c&gt; &#39;d&#39; &#x41; &nbsp;e"),
            "a & b <c> 'd' A  e"
        );
    }

    #[test]
    fn tiny_and_huge_lengths_are_clamped() {
        assert_eq!(normal_seconds(Some(1.0)), 10);
        assert_eq!(normal_seconds(Some(99_999.0)), 1800);
        assert_eq!(normal_seconds(None), 60);
        assert_eq!(words_for(60), 150);
    }
}

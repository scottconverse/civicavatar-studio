//! One pure registry of every engine, plus IO readiness checks.
//!
//! The registry is data only: no network, no files. Readiness (`views`) does
//! the IO and fills `status` and `status_detail`.
//!
//! The owner's rule: local AI first. Automatic (`auto_order`) lists engines on this
//! PC only. Cloud Writers are listed last and picked by hand only.

use crate::cli_writers;
use crate::config::AppConfig;
use serde::Serialize;
use std::time::Duration;

pub const JOBS: [&str; 4] = ["writer", "voice", "face", "ears"];

/// The default local Writer model.
pub const LOCAL_WRITER_MODEL: &str = "inkling-2-mini:latest";

pub const STATUS_READY: &str = "ready";
pub const STATUS_NOT_READY: &str = "not_ready";
pub const STATUS_NOT_BUILT: &str = "not_built";

#[derive(Clone, Copy, Debug)]
pub struct Engine {
    pub id: &'static str,
    pub job: &'static str,
    pub label: &'static str,
    pub where_: &'static str, // "local" | "cloud"
    pub built: bool,
    /// False for engines picked by the job's mode, never by Automatic.
    pub auto_pick: bool,
}

macro_rules! engine {
    ($id:expr, $job:expr, $label:expr, $where:expr, $built:expr) => {
        Engine {
            id: $id,
            job: $job,
            label: $label,
            where_: $where,
            built: $built,
            auto_pick: true,
        }
    };
}

macro_rules! engine_by_mode {
    ($id:expr, $job:expr, $label:expr, $where:expr, $built:expr) => {
        Engine {
            id: $id,
            job: $job,
            label: $label,
            where_: $where,
            built: $built,
            auto_pick: false,
        }
    };
}

/// Engines on this PC come first; cloud engines come last.
pub static REGISTRY: &[Engine] = &[
    // Writer: local first, then the cloud sign-in Writers.
    engine!(
        "writer.ollama-local",
        "writer",
        "Ollama on this PC",
        "local",
        true
    ),
    engine!(
        "writer.ollama-cloud",
        "writer",
        "Ollama Cloud",
        "cloud",
        true
    ),
    engine!("writer.claude-code", "writer", "Claude Code", "cloud", true),
    engine!("writer.codex", "writer", "Codex", "cloud", true),
    engine!("writer.gemini-cli", "writer", "Gemini CLI", "cloud", true),
    engine!(
        "writer.antigravity",
        "writer",
        "Antigravity CLI",
        "cloud",
        true
    ),
    // Voice
    engine!("voice.omnivoice", "voice", "OmniVoice", "local", true),
    engine!("voice.gufo", "voice", "Gufo Qwen3-TTS", "local", true),
    // Face
    engine!("face.flashhead", "face", "FlashHead", "local", true),
    // Video Twin is chosen by the job's mode, so Automatic never picks it.
    engine_by_mode!(
        "face.video-twin",
        "face",
        "Video Twin (LatentSync)",
        "local",
        true
    ),
    // Ears
    engine!("ears.gufo", "ears", "Gufo Qwen3-ASR", "local", true),
    engine!("ears.whisper-cpp", "ears", "whisper.cpp", "local", false),
];

pub fn find(id: &str) -> Option<&'static Engine> {
    REGISTRY.iter().find(|e| e.id == id)
}

pub fn is_job(job: &str) -> bool {
    JOBS.contains(&job)
}

/// Check a requested choice. `auto` is always allowed for a known job.
pub fn validate_choice(job: &str, engine: &str) -> Result<(), String> {
    if !is_job(job) {
        return Err(format!("Unknown job: {job}"));
    }
    if engine == "auto" {
        return Ok(());
    }
    match find(engine) {
        Some(e) if e.job == job && e.built => Ok(()),
        Some(e) if e.job != job => Err(format!("Engine {engine} is not for job {job}.")),
        Some(_) => Err(format!("Engine {engine} is not built yet.")),
        None => Err(format!("Unknown engine: {engine}")),
    }
}

/// The Automatic ladder for a job: built engines on this PC only.
pub fn auto_order(job: &str) -> Vec<&'static str> {
    REGISTRY
        .iter()
        .filter(|e| e.job == job && e.built && e.where_ == "local" && e.auto_pick)
        .map(|e| e.id)
        .collect()
}

#[derive(Serialize, Clone)]
pub struct EngineView {
    pub id: &'static str,
    pub job: &'static str,
    pub label: &'static str,
    #[serde(rename = "where")]
    pub where_: &'static str,
    pub built: bool,
    pub status: &'static str,
    pub status_detail: String,
}

struct Status {
    status: &'static str,
    detail: String,
}

fn st(status: &'static str, detail: impl Into<String>) -> Status {
    Status {
        status,
        detail: detail.into(),
    }
}

fn ollama_url() -> String {
    std::env::var("CIVICAVATAR_OLLAMA_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:11434".to_string())
        .trim_end_matches('/')
        .to_string()
}

/// How long we wait for Ollama's first answer. Ollama can be slow on the
/// first page load after it was idle, so this is more than a few seconds.
pub const OLLAMA_TAGS_TIMEOUT: Duration = Duration::from_secs(8);

/// What the model-list check saw.
#[derive(Debug)]
pub enum OllamaProbe {
    Models(Vec<String>),
    /// The connection opened but Ollama did not answer in time.
    Timeout {
        secs: u64,
    },
    /// Ollama did not answer for another reason (for example, not running).
    Unreachable,
}

/// Ask `{url}/api/tags` for the model list.
pub async fn ollama_probe(url: &str, timeout: Duration) -> OllamaProbe {
    let client = match reqwest::Client::builder().timeout(timeout).build() {
        Ok(c) => c,
        Err(_) => return OllamaProbe::Unreachable,
    };
    let resp = match client.get(format!("{url}/api/tags")).send().await {
        Ok(r) => r,
        Err(e) if e.is_timeout() => {
            return OllamaProbe::Timeout {
                secs: timeout.as_secs(),
            }
        }
        Err(_) => return OllamaProbe::Unreachable,
    };
    if !resp.status().is_success() {
        return OllamaProbe::Unreachable;
    }
    let v: serde_json::Value = match resp.json().await {
        Ok(v) => v,
        Err(e) if e.is_timeout() => {
            return OllamaProbe::Timeout {
                secs: timeout.as_secs(),
            }
        }
        Err(_) => return OllamaProbe::Unreachable,
    };
    let mut out = Vec::new();
    if let Some(list) = v.get("models").and_then(|m| m.as_array()) {
        for m in list {
            if let Some(name) = m.get("name").and_then(|n| n.as_str()) {
                out.push(name.to_string());
            }
        }
    }
    OllamaProbe::Models(out)
}

/// Ask Ollama for its model list. `None` when Ollama does not answer.
pub async fn ollama_models() -> Option<Vec<String>> {
    match ollama_probe(&ollama_url(), OLLAMA_TAGS_TIMEOUT).await {
        OllamaProbe::Models(models) => Some(models),
        OllamaProbe::Timeout { .. } | OllamaProbe::Unreachable => None,
    }
}

pub fn is_cloud_model(name: &str) -> bool {
    name.ends_with(":cloud") || name.contains("-cloud")
}

impl Engine {
    fn readiness(&self, cfg: &AppConfig, ollama: &OllamaProbe) -> Status {
        if !self.built {
            return st(STATUS_NOT_BUILT, "Not built yet.");
        }
        if let Some(w) = cli_writers::find(self.id) {
            let (status, detail) = cli_writers::readiness(w);
            return st(status, detail);
        }
        match self.id {
            "writer.ollama-local" => match ollama {
                OllamaProbe::Timeout { secs } => st(
                    STATUS_NOT_READY,
                    format!("Ollama did not answer in {secs} s. Press Check again."),
                ),
                OllamaProbe::Unreachable => st(STATUS_NOT_READY, "Ollama is not running."),
                OllamaProbe::Models(models) if models.iter().any(|m| m == LOCAL_WRITER_MODEL) => {
                    st(STATUS_READY, format!("{LOCAL_WRITER_MODEL} found"))
                }
                OllamaProbe::Models(_) => st(
                    STATUS_NOT_READY,
                    format!("Model {LOCAL_WRITER_MODEL} is not downloaded."),
                ),
            },
            "writer.ollama-cloud" => match ollama {
                OllamaProbe::Timeout { secs } => st(
                    STATUS_NOT_READY,
                    format!("Ollama did not answer in {secs} s. Press Check again."),
                ),
                OllamaProbe::Unreachable => st(STATUS_NOT_READY, "Ollama is not running."),
                OllamaProbe::Models(models) if models.iter().any(|m| is_cloud_model(m)) => {
                    st(STATUS_READY, "Ollama Cloud is signed in.")
                }
                OllamaProbe::Models(_) => st(
                    STATUS_NOT_READY,
                    "No Ollama Cloud model signed in. Run ollama signin.",
                ),
            },
            "voice.omnivoice" => match cfg.omnivoice_ready() {
                Ok(()) => st(STATUS_READY, "OmniVoice runtime and model found."),
                Err(error) => st(STATUS_NOT_READY, error),
            },
            "voice.gufo" | "ears.gufo" => {
                if cfg.gufo_exe.exists() {
                    st(STATUS_READY, "Gufo found.")
                } else {
                    st(STATUS_NOT_READY, "Gufo is not installed.")
                }
            }
            "face.flashhead" => {
                if cfg.flashhead_python.exists() {
                    st(STATUS_READY, "FlashHead python found.")
                } else {
                    st(STATUS_NOT_READY, "FlashHead python is not installed.")
                }
            }
            "face.video-twin" => {
                let python = cfg.latentsync_python();
                let ckpt = cfg.latentsync_checkpoint();
                match (python.exists(), ckpt.exists()) {
                    (true, true) => st(STATUS_READY, "LatentSync 1.5 and its checkpoint found."),
                    (false, _) => st(
                        STATUS_NOT_READY,
                        format!("LatentSync venv Python is missing: {}", python.display()),
                    ),
                    (_, false) => st(
                        STATUS_NOT_READY,
                        format!("LatentSync checkpoint is missing: {}", ckpt.display()),
                    ),
                }
            }
            _ => st(STATUS_READY, "Ready."),
        }
    }
}

/// Build the full engine list with readiness filled in.
pub async fn views(cfg: &AppConfig) -> Vec<EngineView> {
    let probe = ollama_probe(&ollama_url(), OLLAMA_TAGS_TIMEOUT).await;
    REGISTRY
        .iter()
        .map(|e| {
            let s = e.readiness(cfg, &probe);
            EngineView {
                id: e.id,
                job: e.job,
                label: e.label,
                where_: e.where_,
                built: e.built,
                status: s.status,
                status_detail: s.detail,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_engine_has_a_known_job_and_where() {
        for e in REGISTRY {
            assert!(is_job(e.job), "bad job on {}", e.id);
            assert!(
                e.where_ == "local" || e.where_ == "cloud",
                "bad where on {}",
                e.id
            );
        }
    }

    #[test]
    fn ids_are_unique() {
        use std::collections::HashSet;
        let mut seen = HashSet::new();
        for e in REGISTRY {
            assert!(seen.insert(e.id), "duplicate id {}", e.id);
        }
    }

    #[test]
    fn local_engines_come_before_cloud_ones_in_each_job() {
        for job in JOBS {
            let mut seen_cloud = false;
            for e in REGISTRY.iter().filter(|e| e.job == job) {
                if e.where_ == "cloud" {
                    seen_cloud = true;
                } else {
                    assert!(
                        !seen_cloud,
                        "local engine {} is listed after a cloud one in {job}",
                        e.id
                    );
                }
            }
        }
    }

    #[test]
    fn auto_order_has_no_cloud_engine() {
        for job in JOBS {
            for id in auto_order(job) {
                let e = find(id).expect("auto id in registry");
                assert_eq!(e.where_, "local", "{job} Auto lists cloud engine {id}");
            }
        }
    }

    #[test]
    fn auto_order_is_local_first_and_built_only() {
        for job in JOBS {
            let order = auto_order(job);
            assert!(!order.is_empty(), "empty auto order for {job}");
            for id in &order {
                let e = find(id).expect("auto id in registry");
                assert_eq!(e.job, job);
                assert!(e.built, "{id} is not built but is in Auto");
            }
            let first = find(order[0]).unwrap();
            assert_eq!(first.where_, "local", "{job} Auto must start local");
        }
    }

    #[test]
    fn video_twin_is_local_but_never_in_automatic() {
        let e = find("face.video-twin").expect("face.video-twin in registry");
        assert_eq!(e.job, "face");
        assert_eq!(e.where_, "local");
        assert!(!e.auto_pick);
        assert!(!auto_order("face").contains(&"face.video-twin"));
        // Picked by hand (or by the job's mode) it is a valid choice.
        assert!(validate_choice("face", "face.video-twin").is_ok());
    }

    #[test]
    fn auto_orders_match_plan() {
        assert_eq!(auto_order("writer"), vec!["writer.ollama-local"]);
        assert_eq!(auto_order("voice"), vec!["voice.omnivoice", "voice.gufo"]);
        assert_eq!(auto_order("face"), vec!["face.flashhead"]);
        assert_eq!(auto_order("ears"), vec!["ears.gufo"]);
    }

    #[test]
    fn removed_engines_are_gone() {
        for id in [
            "voice.elevenlabs",
            "voice.fish-audio",
            "face.fal",
            "face.hedra",
            "face.sync",
            "face.heygen",
            "ears.elevenlabs",
            "writer.openrouter",
            "writer.openai-compatible",
        ] {
            assert!(find(id).is_none(), "{id} should be removed");
        }
    }

    #[test]
    fn cloud_writer_engines_are_all_built() {
        for id in [
            "writer.ollama-cloud",
            "writer.claude-code",
            "writer.codex",
            "writer.gemini-cli",
            "writer.antigravity",
        ] {
            let e = find(id).unwrap();
            assert!(e.built, "{id} should be built");
            assert_eq!(e.where_, "cloud");
        }
    }

    /// A server that accepts connections but never sends an answer.
    fn spawn_never_answering_server() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind mock");
        let port = listener.local_addr().expect("addr").port();
        std::thread::spawn(move || {
            let mut held = Vec::new();
            for stream in listener.incoming() {
                match stream {
                    Ok(s) => held.push(s),
                    Err(_) => break,
                }
            }
        });
        port
    }

    /// A port nobody listens on.
    fn closed_port() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind probe");
        let port = listener.local_addr().expect("addr").port();
        drop(listener);
        port
    }

    #[tokio::test]
    async fn slow_ollama_says_it_timed_out() {
        let port = spawn_never_answering_server();
        let url = format!("http://127.0.0.1:{port}");
        let probe = ollama_probe(&url, Duration::from_secs(1)).await;
        assert!(matches!(probe, OllamaProbe::Timeout { .. }), "{probe:?}");

        for id in ["writer.ollama-local", "writer.ollama-cloud"] {
            let s = find(id).unwrap().readiness(&AppConfig::from_env(), &probe);
            assert_eq!(s.status, STATUS_NOT_READY);
            assert_eq!(s.detail, "Ollama did not answer in 1 s. Press Check again.");
        }
    }

    #[tokio::test]
    async fn refused_ollama_says_it_is_not_running() {
        let port = closed_port();
        let url = format!("http://127.0.0.1:{port}");
        // Windows can take ~2 s to report the refusal, so use the real timeout.
        let probe = ollama_probe(&url, OLLAMA_TAGS_TIMEOUT).await;
        assert!(matches!(probe, OllamaProbe::Unreachable), "{probe:?}");

        for id in ["writer.ollama-local", "writer.ollama-cloud"] {
            let s = find(id).unwrap().readiness(&AppConfig::from_env(), &probe);
            assert_eq!(s.status, STATUS_NOT_READY);
            assert_eq!(s.detail, "Ollama is not running.");
        }
    }

    #[test]
    fn choice_validation() {
        assert!(validate_choice("writer", "auto").is_ok());
        assert!(validate_choice("voice", "voice.omnivoice").is_ok());
        assert!(validate_choice("voice", "voice.gufo").is_ok());
        assert!(validate_choice("writer", "writer.claude-code").is_ok());
        // Unknown job.
        assert!(validate_choice("video", "auto").is_err());
        // Unknown engine.
        assert!(validate_choice("writer", "writer.nope").is_err());
        // Removed engine.
        assert!(validate_choice("writer", "writer.openrouter").is_err());
        // Wrong job for this engine.
        assert!(validate_choice("writer", "voice.gufo").is_err());
        // Not built yet.
        assert!(validate_choice("ears", "ears.whisper-cpp").is_err());
    }
}

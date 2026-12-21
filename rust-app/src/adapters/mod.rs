//! Real "Test" jobs for each built engine.
//!
//! Every adapter runs the smallest honest job it can: a sentence for the
//! writer, a sentence spoken for the voice, the built-in test sentence
//! transcribed for the ears, and a short clip for the face. Outputs land in
//! `<data root>/engine-tests/` and are served by `GET /api/engine-tests/:file`.
//!
//! Every engine is local, or a sign-in Writer that runs the user's own
//! program. No test reads a presenter for a cloud engine.

pub mod ears;
pub mod face;
pub mod voice;
pub mod writer;

use crate::config::AppConfig;
use crate::db::JobStore;
use crate::engines::Engine;
use crate::tts::VoiceEngine;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

/// The sentence used by the voice and ears tests. It is spoken by a stock
/// Windows voice, never by a presenter's voice.
pub const TEST_SENTENCE: &str = "This is a short test of the voice engine.";

/// The built-in test WAV, compiled into the binary so it is always present.
pub const TEST_WAV: &[u8] = include_bytes!("../../assets/test/test_sentence_16k.wav");

/// A test result worth showing on screen. `Err` carries plain words instead.
pub struct Outcome {
    pub summary: String,
    pub output_url: Option<String>,
}

/// Folder that holds test outputs.
pub fn tests_dir(cfg: &AppConfig) -> PathBuf {
    cfg.data_root.join("engine-tests")
}

/// Write the built-in WAV into the tests folder and return its path.
pub fn ensure_test_wav(cfg: &AppConfig) -> Result<PathBuf, String> {
    let dir = tests_dir(cfg);
    fs::create_dir_all(&dir).map_err(|e| format!("Could not make the test folder: {e}"))?;
    let path = dir.join("test_sentence_16k.wav");
    if !path.exists() || fs::metadata(&path).map(|m| m.len()).unwrap_or(0) != TEST_WAV.len() as u64
    {
        fs::write(&path, TEST_WAV).map_err(|e| format!("Could not write the test sound: {e}"))?;
    }
    Ok(path)
}

/// Test files are plain names inside the engine-tests folder. Anything with a
/// path separator, a parent step or a leading dot is refused.
pub fn is_safe_test_file(name: &str) -> bool {
    if name.is_empty() || name.len() > 128 || name.starts_with('.') || name.contains("..") {
        return false;
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

/// Serialize engine tests that share the GPU.
static GPU_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How long a test may run, in seconds (from the brief).
pub fn timeout_secs(job: &str) -> u64 {
    match job {
        "writer" => 120,
        "voice" | "ears" => 180,
        _ => 900,
    }
}

/// Run the tiny real job for `engine`. `Err` is a plain-words reason.
pub async fn run(cfg: &AppConfig, store: &JobStore, engine: &Engine) -> Result<Outcome, String> {
    let secs = timeout_secs(engine.job);
    let job = engine.job;
    let fut = async {
        match engine.id {
            "voice.omnivoice" | "voice.gufo" | "ears.gufo" | "face.flashhead" => {
                let _gpu = GPU_LOCK.lock().await;
                run_inner(cfg, store, engine.id).await
            }
            _ => run_inner(cfg, store, engine.id).await,
        }
    };
    match tokio::time::timeout(Duration::from_secs(secs), fut).await {
        Ok(result) => result,
        Err(_) => Err(format!(
            "The {job} test took longer than {secs} seconds, so I stopped it."
        )),
    }
}

async fn run_inner(cfg: &AppConfig, _store: &JobStore, id: &str) -> Result<Outcome, String> {
    match id {
        "writer.ollama-local" => writer::ollama_local(cfg).await,
        "writer.ollama-cloud" => writer::ollama_cloud(cfg).await,
        "writer.claude-code" | "writer.codex" | "writer.gemini-cli" | "writer.antigravity" => {
            writer::cli(cfg, id).await
        }
        "voice.omnivoice" => voice::test(cfg, VoiceEngine::OmniVoice).await,
        "voice.gufo" => voice::test(cfg, VoiceEngine::Gufo).await,
        "face.flashhead" => face::flashhead(cfg).await,
        "ears.gufo" => ears::gufo(cfg).await,
        other => Err(format!("There is no test for {other}.")),
    }
}

/// Output URL for a file in the tests folder.
pub fn output_url(name: &str) -> String {
    format!("/api/engine-tests/{name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_names_pass_and_paths_are_refused() {
        for good in [
            "voice.omnivoice.wav",
            "voice.gufo.wav",
            "face.flashhead.mp4",
            "writer-ollama-local.txt",
            "a_b-1.txt",
        ] {
            assert!(is_safe_test_file(good), "should allow {good}");
        }
        for bad in [
            "",
            ".",
            "..",
            "../secret.txt",
            "..\\secret.txt",
            "a/b.txt",
            "a\\b.txt",
            ".hidden",
            "x y.txt",
        ] {
            assert!(!is_safe_test_file(bad), "should refuse {bad:?}");
        }
    }

    #[test]
    fn timeout_matches_the_brief() {
        assert_eq!(timeout_secs("writer"), 120);
        assert_eq!(timeout_secs("voice"), 180);
        assert_eq!(timeout_secs("ears"), 180);
        assert_eq!(timeout_secs("face"), 900);
    }
}

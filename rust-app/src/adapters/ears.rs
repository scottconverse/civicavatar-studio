//! Ears tests: transcribe the built-in test sentence with local Gufo.
//!
//! There is no cloud ears engine.

use super::{ensure_test_wav, output_url, tests_dir, Outcome};
use crate::config::AppConfig;
use std::fs::{self, File};
use std::process::{Command, Stdio};
use std::time::Duration;

/// The local Gufo speech model, the same one the app transcribes with.
pub const GUFO_ASR_MODEL: &str = "qwen3-asr";
const DEFAULT_ASR_PORT: u16 = 18895;

fn asr_port() -> u16 {
    std::env::var("CIVICAVATAR_GUFO_ASR_PORT")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(DEFAULT_ASR_PORT)
}

fn save_text(cfg: &AppConfig, id: &str, text: &str) -> Result<Outcome, String> {
    let spoken = text.trim().to_string();
    if spoken.is_empty() {
        return Err("The ears engine heard nothing.".to_string());
    }
    let dir = tests_dir(cfg);
    fs::create_dir_all(&dir).map_err(|e| format!("Could not make the test folder: {e}"))?;
    let name = format!("{id}.txt");
    fs::write(dir.join(&name), &spoken)
        .map_err(|e| format!("Could not save the test text: {e}"))?;
    Ok(Outcome {
        summary: format!("Heard: {spoken}"),
        output_url: Some(output_url(&name)),
    })
}

/// Listen with Gufo's OpenAI-style `/v1/audio/transcriptions` endpoint.
pub async fn gufo(cfg: &AppConfig) -> Result<Outcome, String> {
    let wav = ensure_test_wav(cfg)?;
    let port = asr_port();
    let log_path = tests_dir(cfg).join("_gufo_asr.log");
    let log = File::create(&log_path).map_err(|e| format!("Could not make the Gufo log: {e}"))?;
    let log_err = log
        .try_clone()
        .map_err(|e| format!("Could not make the Gufo log: {e}"))?;

    let mut child = Command::new(&cfg.gufo_exe)
        .args([
            "serve",
            "asr",
            "--host",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "--model",
            GUFO_ASR_MODEL,
        ])
        .env("GUFO_MODELS_DIR", &cfg.gufo_models_dir)
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err))
        .spawn()
        .map_err(|e| format!("Could not start Gufo: {e}"))?;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(80))
        .build()
        .map_err(|e| format!("Could not make the web client: {e}"))?;

    let result: Result<String, String> = async {
        let models_url = format!("http://127.0.0.1:{port}/v1/models");
        let mut ready = false;
        for _ in 0..90 {
            if let Ok(Some(status)) = child.try_wait() {
                return Err(format!("Gufo stopped early with {status}."));
            }
            if client
                .get(&models_url)
                .timeout(Duration::from_secs(2))
                .send()
                .await
                .is_ok()
            {
                ready = true;
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        if !ready {
            return Err("Gufo did not start in time for the ears test.".to_string());
        }

        let bytes = fs::read(&wav).map_err(|e| format!("Could not read the test sound: {e}"))?;
        let form = reqwest::multipart::Form::new()
            .part(
                "file",
                reqwest::multipart::Part::bytes(bytes)
                    .file_name("test_sentence_16k.wav")
                    .mime_str("audio/wav")
                    .map_err(|e| format!("Could not build the sound upload: {e}"))?,
            )
            .text("model", GUFO_ASR_MODEL);
        let resp = client
            .post(format!("http://127.0.0.1:{port}/v1/audio/transcriptions"))
            .multipart(form)
            .send()
            .await
            .map_err(|e| format!("Could not reach Gufo: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Gufo said {}.", resp.status()));
        }
        let v: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| format!("Gufo sent back something odd: {e}"))?;
        v["text"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| "Gufo sent back no words.".to_string())
    }
    .await;

    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_file(&log_path);

    let text = result?;
    save_text(cfg, "ears.gufo", &text)
}

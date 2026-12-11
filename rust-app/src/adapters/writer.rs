//! Writer tests: one short sentence from the chosen writer engine.
//!
//! Local: Ollama on this PC. Cloud: Ollama Cloud, and the four sign-in Writers
//! that run the user's own signed-in programs (`cli_writers`).

use super::{output_url, tests_dir, Outcome};
use crate::cli_writers;
use crate::config::AppConfig;
use crate::engines::LOCAL_WRITER_MODEL;
use serde_json::json;
use std::fs;
use std::time::Duration;

/// The cloud model the plan names for Ollama Cloud.
pub const CLOUD_WRITER_MODEL: &str = "deepseek-v4.1-flash:1017-cloud";

const PROMPT: &str =
    "Write one short, friendly sentence about a town hall meeting. Answer with the sentence only.";

fn ollama_url() -> String {
    std::env::var("CIVICAVATAR_OLLAMA_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:11434".to_string())
        .trim_end_matches('/')
        .to_string()
}

fn clean_sentence(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches('"')
        .trim()
        .to_string()
}

fn finish(cfg: &AppConfig, id: &str, text: &str) -> Result<Outcome, String> {
    let sentence = clean_sentence(text);
    if sentence.is_empty() {
        return Err("The writer engine sent back no words.".to_string());
    }
    let dir = tests_dir(cfg);
    fs::create_dir_all(&dir).map_err(|e| format!("Could not make the test folder: {e}"))?;
    let name = format!("{id}.txt");
    fs::write(dir.join(&name), &sentence)
        .map_err(|e| format!("Could not save the test text: {e}"))?;
    Ok(Outcome {
        summary: sentence,
        output_url: Some(output_url(&name)),
    })
}

/// Ask Ollama for one sentence. `url` is the base URL, for mock tests.
pub async fn ollama_chat(url: &str, model: &str, timeout: Duration) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| format!("Could not make the web client: {e}"))?;
    let body = json!({
        "model": model,
        "messages": [{ "role": "user", "content": PROMPT }],
        "stream": false
    });
    let resp = client
        .post(format!("{url}/api/chat"))
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Could not reach Ollama: {e}"))?;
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

pub async fn ollama_local(cfg: &AppConfig) -> Result<Outcome, String> {
    let url = ollama_url();
    let text = ollama_chat(&url, LOCAL_WRITER_MODEL, Duration::from_secs(110)).await?;
    finish(cfg, "writer.ollama-local", &text)
}

pub async fn ollama_cloud(cfg: &AppConfig) -> Result<Outcome, String> {
    let url = ollama_url();
    let text = ollama_chat(&url, CLOUD_WRITER_MODEL, Duration::from_secs(110)).await?;
    finish(cfg, "writer.ollama-cloud", &text)
}

/// Run one sign-in Writer in a blocking task, with the plan's timeout.
pub async fn cli(cfg: &AppConfig, id: &str) -> Result<Outcome, String> {
    let writer =
        cli_writers::find(id).ok_or_else(|| format!("There is no sign-in Writer {id}."))?;
    let work = cli_writers::work_dir(cfg)?;
    let label_id = writer.id;
    let text = tokio::task::spawn_blocking(move || {
        cli_writers::run(
            writer,
            cli_writers::TEST_PROMPT,
            cli_writers::CLI_TIMEOUT,
            &work,
        )
    })
    .await
    .map_err(|e| format!("The writer test stopped early: {e}"))??;
    finish(cfg, label_id, &text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use axum::routing::post;
    use axum::{Json, Router};

    async fn mock_ollama(status: StatusCode, text: &'static str) -> String {
        let app = Router::new().route(
            "/api/chat",
            post(move || async move {
                (
                    status,
                    Json(json!({ "message": { "role": "assistant", "content": text } })),
                )
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn ollama_ok_returns_the_sentence() {
        let url = mock_ollama(StatusCode::OK, "The town hall opens at nine.").await;
        let text = ollama_chat(&url, "test-model", Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(text, "The town hall opens at nine.");
    }

    #[tokio::test]
    async fn ollama_error_status_is_plain_words() {
        let url = mock_ollama(StatusCode::INTERNAL_SERVER_ERROR, "ignored").await;
        let err = ollama_chat(&url, "test-model", Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(err.contains("Ollama said"), "error was {err}");
    }

    #[test]
    fn sentence_is_tidied() {
        assert_eq!(
            clean_sentence("  \"Hello   town   hall.\" \n"),
            "Hello town hall."
        );
    }
}

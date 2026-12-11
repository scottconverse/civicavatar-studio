//! Voice tests: speak the built-in test sentence and save a WAV.
//!
//! The only engine is local (Gufo Qwen3-TTS). There is no cloud voice engine.

use super::{ensure_test_wav, output_url, tests_dir, Outcome, TEST_SENTENCE};
use crate::config::AppConfig;
use std::fs;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

/// Local Gufo Qwen3-TTS test through the existing `tts.rs` path.
pub async fn gufo(cfg: &AppConfig) -> Result<Outcome, String> {
    let dir = tests_dir(cfg);
    fs::create_dir_all(&dir).map_err(|e| format!("Could not make the test folder: {e}"))?;
    let ref_wav = ensure_test_wav(cfg)?;
    let ref_txt = dir.join("voice-ref.txt");
    fs::write(&ref_txt, TEST_SENTENCE)
        .map_err(|e| format!("Could not write the reference text: {e}"))?;

    let work = dir.join("_voice_work");
    let out_24k = dir.join("voice.gufo-24k.wav");
    let out_16k = dir.join("voice.gufo.wav");
    let cancel = Arc::new(AtomicBool::new(false));
    let log = |_: &str| {};
    let progress = |_: usize, _: usize| {};

    let secs = crate::tts::synthesize_with_gufo(
        cfg,
        TEST_SENTENCE,
        &ref_wav,
        &ref_txt,
        &work,
        &out_24k,
        &out_16k,
        1.0,
        false,
        false,
        "English",
        &cancel,
        &log,
        &progress,
    )
    .await?;

    Ok(Outcome {
        summary: format!("Made {secs:.1} s of speech."),
        output_url: Some(output_url("voice.gufo.wav")),
    })
}

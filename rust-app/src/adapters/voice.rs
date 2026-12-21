//! Voice tests: speak the built-in test sentence and save a WAV.
//!
//! Each test calls the selected local engine directly.

use super::{ensure_test_wav, output_url, tests_dir, Outcome, TEST_SENTENCE};
use crate::config::AppConfig;
use crate::tts::{synthesize_with_engine, VoiceEngine};
use std::fs;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

pub async fn test(cfg: &AppConfig, engine: VoiceEngine) -> Result<Outcome, String> {
    let id = match engine {
        VoiceEngine::OmniVoice => "voice.omnivoice",
        VoiceEngine::Gufo => "voice.gufo",
    };
    let dir = tests_dir(cfg);
    fs::create_dir_all(&dir).map_err(|e| format!("Could not make the test folder: {e}"))?;
    let ref_wav = ensure_test_wav(cfg)?;
    let ref_txt = dir.join("voice-ref.txt");
    fs::write(&ref_txt, TEST_SENTENCE)
        .map_err(|e| format!("Could not write the reference text: {e}"))?;

    let work = dir.join(format!("_{id}_work"));
    let out_24k = dir.join(format!("{id}-24k.wav"));
    let output_name = format!("{id}.wav");
    let out_16k = dir.join(&output_name);
    let cancel = Arc::new(AtomicBool::new(false));
    let log = |_: &str| {};
    let progress = |_: usize, _: usize| {};

    let secs = synthesize_with_engine(
        engine,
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
        output_url: Some(output_url(&output_name)),
    })
}

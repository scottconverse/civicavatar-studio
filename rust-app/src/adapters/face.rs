//! Face tests: a short clip from the built-in test sound.
//!
//! The only engine is local: FlashHead renders with the first presenter's
//! portrait, and nothing leaves this PC. There is no cloud face engine.

use super::{ensure_test_wav, output_url, tests_dir, Outcome};
use crate::avatar::WarmFlashHeadRunner;
use crate::config::AppConfig;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn first_portrait(cfg: &AppConfig) -> Result<PathBuf, String> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(&cfg.profiles_dir)
        .map_err(|_| "Add a presenter first.".to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for d in dirs {
        let portrait = d.join("portrait.png");
        if portrait.exists() {
            return Ok(portrait);
        }
    }
    Err("Add a presenter first.".to_string())
}

pub async fn flashhead(cfg: &AppConfig) -> Result<Outcome, String> {
    let portrait = first_portrait(cfg)?;
    let audio = ensure_test_wav(cfg)?;
    let dir = tests_dir(cfg);
    fs::create_dir_all(&dir).map_err(|e| format!("Could not make the test folder: {e}"))?;
    let out_mp4 = dir.join("face.flashhead.mp4");

    let runner = WarmFlashHeadRunner::new(cfg.clone());
    let runner_task = runner.clone();
    let portrait_task = portrait.clone();
    let audio_task = audio.clone();
    let out_task = out_mp4.clone();

    let rendered = tokio::task::spawn_blocking(move || {
        let cancel = Arc::new(AtomicBool::new(false));
        let log = |_: &str| {};
        let stage = |_: &str, _: f64| {};
        let progress = |_: i64, _: i64, _: Option<f64>| {};
        runner_task.render(
            "lite",
            &portrait_task,
            &audio_task,
            &out_task,
            &cancel,
            &log,
            &stage,
            &progress,
        )
    })
    .await
    .map_err(|e| format!("The FlashHead test stopped early: {e}"));

    // Release the Radeon whether the render worked or not.
    runner.kill_warm();

    let (secs, _peak) = rendered??;
    Ok(Outcome {
        summary: format!("Made a {secs:.1} s clip."),
        output_url: Some(output_url("face.flashhead.mp4")),
    })
}

use crate::avatar::{composite_aspect_ratio, replace_audio, WarmFlashHeadRunner};
use crate::config::{self, AppConfig, PhotoEngine};
use crate::db::{Job, JobStore};
use crate::tts::{synthesize_with_engines, VoiceEngine};
use crate::twin::{self, WarmLatentSyncRunner};
use chrono::Local;
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;

/// One GPU job at a time: studio jobs and engine tests share the Radeon.
pub static GPU_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone)]
pub struct GpuWorker {
    cfg: AppConfig,
    store: JobStore,
    flashhead: WarmFlashHeadRunner,
    twin: WarmLatentSyncRunner,
    notify: Arc<Notify>,
    cancels: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
}

impl GpuWorker {
    pub fn new(cfg: AppConfig, store: JobStore) -> Self {
        let flashhead = WarmFlashHeadRunner::new(cfg.clone());
        let twin = WarmLatentSyncRunner::new(cfg.clone());
        Self {
            cfg,
            store,
            flashhead,
            twin,
            notify: Arc::new(Notify::new()),
            cancels: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn spawn(&self) {
        let w = self.clone();
        tokio::spawn(async move {
            w.run_loop().await;
        });
    }

    pub fn wake(&self) {
        self.notify.notify_one();
    }

    pub fn request_cancel(&self, job_id: &str) -> bool {
        {
            let map = self.cancels.lock().unwrap();
            if let Some(flag) = map.get(job_id) {
                flag.store(true, Ordering::Relaxed);
                self.flashhead.kill_warm();
                self.twin.kill_warm();
                return true;
            }
        }
        if let Ok(Some(job)) = self.store.get(job_id) {
            if job.status == "QUEUED" {
                let _ = self.store.update_status(
                    job_id,
                    "CANCELLED",
                    "Cancelled before start",
                    job.progress_pct,
                    None,
                );
                return true;
            }
        }
        false
    }

    async fn run_loop(&self) {
        loop {
            match self.store.next_queued() {
                Ok(Some(job)) => self.execute_job(job).await,
                _ => {
                    let _ = tokio::time::timeout(Duration::from_secs(2), self.notify.notified()).await;
                }
            }
        }
    }

    async fn execute_job(&self, job: Job) {
        // Engine tests wait on this same lock, so the GPU is never shared.
        let _gpu = GPU_LOCK.lock().await;
        let job_id = job.id.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancels
            .lock()
            .unwrap()
            .insert(job_id.clone(), cancel.clone());

        let log_path = self.cfg.logs_dir.join(format!("{job_id}.log"));
        let work_dir = self.cfg.outputs_dir.join(format!("_work_{job_id}"));
        let out_wav_24k = self.cfg.outputs_dir.join(format!("{job_id}.wav"));
        let out_wav_16k = work_dir.join(format!("{job_id}_16k.wav"));
        let out_mp4 = self.cfg.outputs_dir.join(format!("{job_id}.mp4"));
        let partial_mkv = self.cfg.outputs_dir.join(format!("{job_id}_video_only.mkv"));

        let profile_dir = self.cfg.profiles_dir.join(&job.profile_id);
        let portrait = profile_dir.join("portrait.png");
        // A picked "best" clip wins; profiles that never ran a pick keep calm.
        let (ref_wav, ref_txt) = if profile_dir.join("voice_ref_best.wav").exists() {
            (
                profile_dir.join("voice_ref_best.wav"),
                profile_dir.join("voice_ref_best.txt"),
            )
        } else {
            (
                profile_dir.join("voice_ref_calm.wav"),
                profile_dir.join("voice_ref_calm.txt"),
            )
        };

        let log_path_clone = log_path.clone();
        let append_log = move |msg: &str| {
            let ts = Local::now().format("%H:%M:%S");
            if let Ok(mut f) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log_path_clone)
            {
                let _ = writeln!(f, "[{ts}] {msg}");
            }
        };

        let first_stage = if job.mode == "voice" {
            "Finding your best voice clip"
        } else {
            "Synthesizing cloned voice"
        };
        let _ = self.store.update_status(&job_id, "RUNNING", first_stage, 5.0, None);
        let _ = self.store.update_paths(
            &job_id,
            Some(log_path.to_str().unwrap()),
            Some(out_wav_24k.to_str().unwrap()),
            if job.audio_only != 0 { None } else { Some(out_mp4.to_str().unwrap()) },
            None,
            None,
        );

        let res: Result<(), String> = async {
            if job.mode == "voice" {
                let sample = find_voice_sample(&profile_dir)?;
                append_log(&format!(
                    "Picking the best clip from {} for presenter {}...",
                    sample.display(),
                    job.profile_id
                ));
                let _ = self.store.update_progress(
                    &job_id,
                    "Finding your best voice clip",
                    10.0,
                    0,
                    0,
                    None,
                );
                let cfg_v = self.cfg.clone();
                let profile_v = profile_dir.clone();
                let sample_v = sample.clone();
                let log_v = append_log.clone();
                tokio::task::spawn_blocking(move || {
                    run_voice_pick(&cfg_v, &profile_v, &sample_v, &log_v)
                })
                .await
                .map_err(|e| format!("voice pick task join: {e}"))??;
                let _ = self.store.update_progress(
                    &job_id,
                    "Your best voice clip is ready",
                    100.0,
                    0,
                    0,
                    None,
                );
                let _ = self.store.update_status(
                    &job_id,
                    "SUCCEEDED",
                    "Your best voice clip is ready",
                    100.0,
                    None,
                );
                return Ok(());
            }
            if !ref_wav.exists() || !ref_txt.exists() {
                return Err(format!("Missing voice reference files in {}", profile_dir.display()));
            }
            let footage = profile_dir.join("twin_footage.mp4");
            let is_twin = job.mode == "twin";
            if is_twin && !footage.exists() {
                return Err(format!(
                    "This presenter has no twin footage. Upload footage first (expected {}).",
                    footage.display()
                ));
            }
            if !is_twin && job.audio_only == 0 && !portrait.exists() {
                return Err(format!("Missing portrait image: {}", portrait.display()));
            }

            let store_tts = self.store.clone();
            let id_tts = job_id.clone();
            let audio_only = job.audio_only != 0;
            let on_tts = move |cur: usize, tot: usize| {
                let span = if audio_only { 90.0 } else { 20.0 };
                let pct = 5.0 + span * (cur as f64 / tot.max(1) as f64);
                let _ = store_tts.update_progress(
                    &id_tts,
                    &format!("Synthesizing speech ({cur}/{tot})"),
                    (pct * 10.0).round() / 10.0,
                    0,
                    0,
                    None,
                );
            };

            let choices = self.store.engine_choices()?;
            let engines: &[VoiceEngine] = match choices.get("voice").map(String::as_str) {
                Some("voice.gufo") => &[VoiceEngine::Gufo],
                Some("voice.omnivoice") => &[VoiceEngine::OmniVoice],
                _ => &[VoiceEngine::OmniVoice, VoiceEngine::Gufo],
            };
            let dur_sec = synthesize_with_engines(
                engines,
                &self.cfg,
                &job.script_text,
                &ref_wav,
                &ref_txt,
                &work_dir,
                &out_wav_24k,
                &out_wav_16k,
                job.pace,
                job.level_audio != 0,
                job.trim_breaths != 0,
                &job.language,
                &cancel,
                &append_log,
                &on_tts,
            )
            .await?;

            if audio_only {
                let _ = self.store.update_paths(&job_id, None, None, None, None, Some(dur_sec));
                let _ = self.store.update_status(&job_id, "SUCCEEDED", "Audio preview ready", 100.0, None);
                return Ok(());
            }

            if is_twin {
                let twin_job = TwinJob {
                    cfg: self.cfg.clone(),
                    store: self.store.clone(),
                    id: job_id.clone(),
                    footage,
                    script: job.script_text.clone(),
                    language: job.language.clone(),
                    captions: job.captions != 0,
                    wav_24k: out_wav_24k.clone(),
                    wav_16k: out_wav_16k.clone(),
                    out_mp4: out_mp4.clone(),
                    work_dir: work_dir.clone(),
                    runner: self.twin.clone(),
                    cancel: cancel.clone(),
                };
                let (final_dur, peak) = tokio::task::spawn_blocking(move || run_twin_job(twin_job))
                    .await
                    .map_err(|e| format!("twin task join: {e}"))??;
                let _ = self.store.update_progress(
                    &job_id,
                    "Twin video ready",
                    100.0,
                    0,
                    0,
                    peak,
                );
                let _ = self.store.update_paths(&job_id, None, None, None, None, Some(final_dur));
                let _ = self.store.update_status(&job_id, "SUCCEEDED", "Twin video ready", 100.0, None);
                return Ok(());
            }

            // Photo jobs: hybrid (default, FlashHead motion + LatentSync
            // mouth), LatentSync-only, or the old SoulX-FlashHead path below.
            match PhotoEngine::from_env() {
                PhotoEngine::LatentSync => {
                    let photo_job = PhotoLsJob {
                        cfg: self.cfg.clone(),
                        store: self.store.clone(),
                        id: job_id.clone(),
                        profile_dir: profile_dir.clone(),
                        portrait: portrait.clone(),
                        aspect: job.aspect_ratio.clone(),
                        bg_mode: job.bg_mode.clone(),
                        layout: job.layout.clone(),
                        captions: job.captions != 0,
                        language: job.language.clone(),
                        script: job.script_text.clone(),
                        wav_16k: out_wav_16k.clone(),
                        wav_24k: out_wav_24k.clone(),
                        out_mp4: out_mp4.clone(),
                        work_dir: work_dir.clone(),
                        runner: self.twin.clone(),
                        cancel: cancel.clone(),
                    };
                    let (final_dur, peak) =
                        tokio::task::spawn_blocking(move || run_photo_latentsync(photo_job))
                            .await
                            .map_err(|e| format!("photo task join: {e}"))??;
                    let _ = self.store.update_progress(
                        &job_id,
                        "Photo avatar ready",
                        100.0,
                        0,
                        0,
                        peak,
                    );
                    let _ =
                        self.store
                            .update_paths(&job_id, None, None, None, None, Some(final_dur));
                    let _ = self
                        .store
                        .update_status(&job_id, "SUCCEEDED", "Photo avatar ready", 100.0, None);
                    return Ok(());
                }
                PhotoEngine::Hybrid => {
                    let photo_job = PhotoHybridJob {
                        cfg: self.cfg.clone(),
                        store: self.store.clone(),
                        id: job_id.clone(),
                        profile_dir: profile_dir.clone(),
                        portrait: portrait.clone(),
                        model_type: job.model_type.clone(),
                        aspect: job.aspect_ratio.clone(),
                        bg_mode: job.bg_mode.clone(),
                        layout: job.layout.clone(),
                        captions: job.captions != 0,
                        language: job.language.clone(),
                        script: job.script_text.clone(),
                        wav_16k: out_wav_16k.clone(),
                        wav_24k: out_wav_24k.clone(),
                        out_mp4: out_mp4.clone(),
                        work_dir: work_dir.clone(),
                        flashhead: self.flashhead.clone(),
                        twin: self.twin.clone(),
                        cancel: cancel.clone(),
                    };
                    let (final_dur, peak) =
                        tokio::task::spawn_blocking(move || run_photo_hybrid(photo_job))
                            .await
                            .map_err(|e| format!("photo hybrid task join: {e}"))??;
                    let _ = self.store.update_progress(
                        &job_id,
                        "Photo avatar ready",
                        100.0,
                        0,
                        0,
                        peak,
                    );
                    let _ =
                        self.store
                            .update_paths(&job_id, None, None, None, None, Some(final_dur));
                    let _ = self
                        .store
                        .update_status(&job_id, "SUCCEEDED", "Photo avatar ready", 100.0, None);
                    return Ok(());
                }
                PhotoEngine::FlashHead => {}
            }

            let model_label = if job.model_type == "pro" { "Pro" } else { "Lite" };
            tokio::time::sleep(Duration::from_secs(2)).await;
            let _ = self.store.update_paths(&job_id, None, None, None, None, Some(dur_sec));
            let _ = self.store.update_status(
                &job_id,
                "RUNNING",
                &format!("Loading SoulX-FlashHead {model_label} on Radeon 8060S"),
                28.0,
                None,
            );

            let runner = self.flashhead.clone();
            let cfg_v = self.cfg.clone();
            let model_type_v = job.model_type.clone();
            let aspect_v = job.aspect_ratio.clone();
            let bg_mode_v = job.bg_mode.clone();
            let layout_v = job.layout.clone();
            let profile_dir_v = profile_dir.clone();
            let portrait_v = portrait.clone();
            let audio_v = out_wav_16k.clone();
            let mp4_v = out_mp4.clone();
            let wav24_v = out_wav_24k.clone();
            let work_v = work_dir.clone();
            let script_v = job.script_text.clone();
            let language_v = job.language.clone();
            let captions_v = job.captions != 0;
            let cancel_v = cancel.clone();
            let log_v = append_log.clone();
            let store_v = self.store.clone();
            let id_v = job_id.clone();
            let store_st = self.store.clone();
            let id_st = job_id.clone();

            let (final_dur, peak_vram) = tokio::task::spawn_blocking(move || {
                let on_stage = move |stage_txt: &str, pct: f64| {
                    let _ = store_st.update_status(&id_st, "RUNNING", stage_txt, pct, None);
                };
                let on_vid = move |cur: i64, tot: i64, vram: Option<f64>| {
                    let pct = (30.0 + 68.0 * (cur as f64 / tot.max(1) as f64)).min(98.0);
                    let _ = store_v.update_progress(
                        &id_v,
                        &format!("Rendering avatar ({cur}/{tot} chunks)"),
                        (pct * 10.0).round() / 10.0,
                        cur,
                        tot,
                        vram,
                    );
                };
                let (_render_dur, vram) = runner.render(
                    &model_type_v,
                    &portrait_v,
                    &audio_v,
                    &mp4_v,
                    &cancel_v,
                    &log_v,
                    &on_stage,
                    &on_vid,
                )?;
                if aspect_v == "16:9" || aspect_v == "9:16" {
                    let lbl = if bg_mode_v == "real_room" {
                        format!("Compositing seamless {aspect_v} room frame...")
                    } else {
                        format!("Cutting out presenter & compositing {aspect_v} background...")
                    };
                    on_stage(&lbl, 98.5);
                    let _composite_dur = composite_aspect_ratio(&cfg_v, &mp4_v, &aspect_v, &bg_mode_v, &layout_v, &profile_dir_v, &log_v)?;
                }
                // Final step: captions burn the ASS onto the composited video
                // (keeping the 24 kHz master); otherwise just swap the audio.
                let dur = match photo_finish(captions_v) {
                    PhotoFinish::BurnCaptions => {
                        fs::create_dir_all(&work_v)
                            .map_err(|e| format!("mkdir work: {e}"))?;
                        let transcript = work_v.join("transcript.txt");
                        fs::write(&transcript, &script_v)
                            .map_err(|e| format!("write transcript: {e}"))?;
                        let srt = mp4_v.with_extension("srt");
                        let vtt = mp4_v.with_extension("vtt");
                        twin::caption_video(
                            &cfg_v,
                            &mp4_v,
                            &audio_v,
                            &wav24_v,
                            &transcript,
                            &language_v,
                            &srt,
                            &vtt,
                            &mp4_v,
                            &work_v,
                            &log_v,
                            &on_stage,
                        )?;
                        twin::probe_duration(&mp4_v)?
                    }
                    PhotoFinish::MuxOnly => {
                        on_stage("Muxing 24 kHz master audio...", 99.0);
                        log_v("Replacing MP4 audio with the 24 kHz master...");
                        replace_audio(&mp4_v, &wav24_v)?
                    }
                };
                Ok::<(f64, Option<f64>), String>((dur, vram))
            })
            .await
            .map_err(|e| format!("render task join: {e}"))??;

            let _ = self.store.update_progress(
                &job_id,
                "Verified MP4 ready",
                100.0,
                0,
                0,
                peak_vram,
            );
            let _ = self.store.update_paths(&job_id, None, None, None, None, Some(final_dur));
            let _ = self.store.update_status(&job_id, "SUCCEEDED", "Verified MP4 ready", 100.0, None);
            Ok(())
        }
        .await;

        if let Err(err) = res {
            append_log(&format!("ERROR: {err}"));
            let partial = if fs::metadata(&partial_mkv).map(|m| m.len() > 10_000).unwrap_or(false) {
                Some(partial_mkv.to_string_lossy().to_string())
            } else {
                None
            };
            let is_cancel = cancel.load(Ordering::Relaxed);
            let status = if is_cancel { "CANCELLED" } else { "FAILED" };
            let stage = if is_cancel && partial.is_some() {
                "Cancelled (partial video saved)"
            } else if is_cancel {
                "Cancelled"
            } else {
                "Failed"
            };
            let _ = self.store.update_paths(&job_id, None, None, None, partial.as_deref(), None);
            let _ = self.store.update_status(&job_id, status, stage, job.progress_pct, Some(&err));
        }

        self.cancels.lock().unwrap().remove(&job_id);
    }
}

/// The presenter's uploaded long voice sample (`voice_sample_long.<ext>`).
fn find_voice_sample(profile_dir: &std::path::Path) -> Result<PathBuf, String> {
    let entries = fs::read_dir(profile_dir)
        .map_err(|e| format!("read profile folder {}: {e}", profile_dir.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("voice_sample_long.") {
            return Ok(entry.path());
        }
    }
    Err(format!(
        "No long voice sample was uploaded for {}.",
        profile_dir.display()
    ))
}

/// Run `app/voice_pick.py` (halo venv Python) on the long sample. It writes
/// `voice_ref_best/calm/energetic.wav/.txt` and `voice_pick.json` in place.
fn run_voice_pick(
    cfg: &AppConfig,
    profile_dir: &std::path::Path,
    sample: &std::path::Path,
    log: &dyn Fn(&str),
) -> Result<(), String> {
    let script = cfg.flashhead_warm_worker.with_file_name("voice_pick.py");
    if !script.is_file() {
        return Err(format!("voice_pick.py not found at {}", script.display()));
    }
    log("Starting voice_pick.py (Gufo ASR, forced alignment, Gufo TTS clone test)...");
    let out = Command::new(cfg.latentsync_python())
        .arg(&script)
        .arg(sample)
        .arg(profile_dir)
        .arg("--gufo")
        .arg(&cfg.gufo_exe)
        .arg("--aligner-dir")
        .arg(&cfg.aligner_dir)
        .env("GUFO_MODELS_DIR", &cfg.gufo_models_dir)
        .output()
        .map_err(|e| format!("spawn voice_pick.py: {e}"))?;
    for line in String::from_utf8_lossy(&out.stderr).lines() {
        if !line.trim().is_empty() {
            log(line.trim());
        }
    }
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let all: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).collect();
        let tail = all[all.len().saturating_sub(12)..].join(" | ");
        return Err(format!("voice_pick.py failed ({}): {tail}", out.status));
    }
    Ok(())
}

/// Everything one twin job needs, handed to a blocking thread.
struct TwinJob {
    cfg: AppConfig,
    store: JobStore,
    id: String,
    footage: PathBuf,
    script: String,
    language: String,
    captions: bool,
    wav_24k: PathBuf,
    wav_16k: PathBuf,
    out_mp4: PathBuf,
    work_dir: PathBuf,
    runner: WarmLatentSyncRunner,
    cancel: Arc<AtomicBool>,
}

fn run_twin_job(j: TwinJob) -> Result<(f64, Option<f64>), String> {
    let log_path = j.cfg.logs_dir.join(format!("{}.log", j.id));
    let log = move |msg: &str| {
        let ts = Local::now().format("%H:%M:%S");
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
            let _ = writeln!(f, "[{ts}] {msg}");
        }
    };
    let store_stage = j.store.clone();
    let id_stage = j.id.clone();
    let stage = move |text: &str, pct: f64| {
        let _ = store_stage.update_status(&id_stage, "RUNNING", text, pct, None);
    };

    fs::create_dir_all(&j.work_dir).map_err(|e| format!("mkdir work: {e}"))?;
    let transcript = j.work_dir.join("transcript.txt");
    fs::write(&transcript, &j.script).map_err(|e| format!("write transcript: {e}"))?;

    if j.cancel.load(Ordering::Relaxed) {
        return Err("Cancelled by user.".to_string());
    }

    // 1. Footage plan: forward first, then ping-pong if the audio is longer.
    let footage_dur = twin::probe_duration(&j.footage)?;
    let audio_dur = twin::probe_duration(&j.wav_16k)?;
    let plan = twin::build_segment_plan(0.0, footage_dur, audio_dur, twin::FPS)?;
    log(&format!(
        "Footage {footage_dur:.2}s for {audio_dur:.2}s of audio -> {} piece(s) (ping-pong when needed).",
        plan.len()
    ));
    stage("Cutting twin footage segments", 33.0);
    let segment = j.work_dir.join("segment_1080p.mp4");
    twin::make_segment(&j.footage, &plan, &segment, &j.work_dir, &log)?;

    if j.cancel.load(Ordering::Relaxed) {
        return Err("Cancelled by user.".to_string());
    }

    // 2. Warm LatentSync 1.5 (10 steps, DeepCache, guidance 1.5).
    stage("Loading LatentSync 1.5", 40.0);
    let lipsync = j.work_dir.join("lipsync_1080p.mp4");
    let (wall, peak) =
        j.runner
            .render(&segment, &j.wav_16k, &lipsync, &j.cancel, &log, &stage)?;
    log(&format!("Lip-sync finished in {wall:.1}s."));

    if j.cancel.load(Ordering::Relaxed) {
        return Err("Cancelled by user.".to_string());
    }

    // 3. Captions (aligner on CPU), then burn + mux; or just mux the audio.
    if j.captions {
        let srt = j.out_mp4.with_extension("srt");
        let vtt = j.out_mp4.with_extension("vtt");
        twin::caption_video(
            &j.cfg,
            &lipsync,
            &j.wav_16k,
            &j.wav_24k,
            &transcript,
            &j.language,
            &srt,
            &vtt,
            &j.out_mp4,
            &j.work_dir,
            &log,
            &stage,
        )?;
    } else {
        stage("Muxing 24 kHz master audio", 93.0);
        twin::mux_audio(&lipsync, &j.wav_24k, &j.out_mp4, &j.work_dir, &log)?;
    }

    let dur = twin::probe_duration(&j.out_mp4)?;
    let (w, h) = twin::probe_dimensions(&j.out_mp4)?;
    log(&format!("Twin video ready: {w}x{h}, {dur:.2}s."));
    Ok((dur, peak))
}

// --------------------------------------------------------------------------- //
// Photo avatar on the twin (LatentSync) engine
// --------------------------------------------------------------------------- //

/// One stage of a photo pipeline, in run order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhotoStep {
    FlashHead,
    Composite,
    LatentSync,
    Finish,
}

/// The ordered stages each photo engine runs. The hybrid engine is the
/// two-step mix: FlashHead motion, composite, LatentSync mouth, finish.
pub fn photo_steps(engine: PhotoEngine) -> &'static [PhotoStep] {
    match engine {
        PhotoEngine::Hybrid => &[
            PhotoStep::FlashHead,
            PhotoStep::Composite,
            PhotoStep::LatentSync,
            PhotoStep::Finish,
        ],
        PhotoEngine::LatentSync => &[PhotoStep::LatentSync, PhotoStep::Composite, PhotoStep::Finish],
        PhotoEngine::FlashHead => &[PhotoStep::FlashHead, PhotoStep::Composite, PhotoStep::Finish],
    }
}

/// What the photo path must do for a given engine, background and aspect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhotoPlan {
    /// Whether this job runs the old SoulX-FlashHead runner.
    pub uses_flashhead: bool,
    /// Whether the warm LatentSync runner lip-syncs the video.
    pub runs_latentsync: bool,
    /// Whether the person cutout (`rvm_cutout.py` in the add-on) runs.
    pub needs_cutout: bool,
    /// Whether a real-room 9:16 job needs the face-centred crop.
    pub needs_real_room_crop: bool,
}

/// Pick the photo pipeline for an engine, background and aspect.
pub fn photo_plan(engine: PhotoEngine, bg_mode: &str, aspect: &str) -> PhotoPlan {
    match engine {
        PhotoEngine::Hybrid => PhotoPlan {
            uses_flashhead: true,
            runs_latentsync: true,
            needs_cutout: false,
            needs_real_room_crop: false,
        },
        PhotoEngine::FlashHead => PhotoPlan {
            uses_flashhead: true,
            runs_latentsync: false,
            needs_cutout: false,
            needs_real_room_crop: false,
        },
        PhotoEngine::LatentSync => PhotoPlan {
            uses_flashhead: false,
            runs_latentsync: true,
            needs_cutout: bg_mode != "real_room",
            needs_real_room_crop: bg_mode == "real_room" && aspect == "9:16",
        },
    }
}

/// The `ffmpeg` arguments that turn a still portrait into a silent 25 fps
/// 1920x1080 clip of `duration` seconds.
pub fn still_video_args(img: &Path, out: &Path, duration: f64) -> Vec<String> {
    let fps = twin::FPS;
    let vf = "scale=1920:1080:force_original_aspect_ratio=decrease,pad=1920:1080:(ow-iw)/2:(oh-ih)/2,format=yuv420p";
    vec![
        "-y".to_string(),
        "-loop".to_string(),
        "1".to_string(),
        "-framerate".to_string(),
        fps.to_string(),
        "-i".to_string(),
        img.to_string_lossy().to_string(),
        "-t".to_string(),
        format!("{duration:.3}"),
        "-vf".to_string(),
        vf.to_string(),
        "-c:v".to_string(),
        "libx264".to_string(),
        "-preset".to_string(),
        "medium".to_string(),
        "-crf".to_string(),
        "16".to_string(),
        "-pix_fmt".to_string(),
        "yuv420p".to_string(),
        "-r".to_string(),
        fps.to_string(),
        out.to_string_lossy().to_string(),
    ]
}

fn run_logged(cmd: &mut Command, log_path: &Path, what: &str) -> Result<(), String> {
    if let Some(parent) = log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let log = File::create(log_path).map_err(|e| format!("create {what} log: {e}"))?;
    let err = log.try_clone().map_err(|e| format!("clone {what} log: {e}"))?;
    let status = cmd
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(err))
        .status()
        .map_err(|e| format!("{what} spawn: {e}"))?;
    if !status.success() {
        let msg = fs::read_to_string(log_path).unwrap_or_default();
        let tail: Vec<&str> = msg.lines().rev().take(15).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        return Err(format!("{what} failed: {}", tail.join(" | ")));
    }
    Ok(())
}

/// Everything one LatentSync photo job needs, handed to a blocking thread.
struct PhotoLsJob {
    cfg: AppConfig,
    store: JobStore,
    id: String,
    profile_dir: PathBuf,
    portrait: PathBuf,
    aspect: String,
    bg_mode: String,
    layout: String,
    captions: bool,
    language: String,
    script: String,
    wav_16k: PathBuf,
    wav_24k: PathBuf,
    out_mp4: PathBuf,
    work_dir: PathBuf,
    runner: WarmLatentSyncRunner,
    cancel: Arc<AtomicBool>,
}

fn run_photo_latentsync(j: PhotoLsJob) -> Result<(f64, Option<f64>), String> {
    let log_path = j.cfg.logs_dir.join(format!("{}.log", j.id));
    let log = move |msg: &str| {
        let ts = Local::now().format("%H:%M:%S");
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
            let _ = writeln!(f, "[{ts}] {msg}");
        }
    };
    let store_stage = j.store.clone();
    let id_stage = j.id.clone();
    let stage = move |text: &str, pct: f64| {
        let _ = store_stage.update_status(&id_stage, "RUNNING", text, pct, None);
    };

    log(&format!(
        "Photo engine: {} (warm LatentSync runner, shared GPU lock).",
        PhotoEngine::LatentSync.as_str()
    ));
    fs::create_dir_all(&j.work_dir).map_err(|e| format!("mkdir work: {e}"))?;
    let transcript = j.work_dir.join("transcript.txt");
    fs::write(&transcript, &j.script).map_err(|e| format!("write transcript: {e}"))?;

    if j.cancel.load(Ordering::Relaxed) {
        return Err("Cancelled by user.".to_string());
    }

    // 1. Still video: the lip-synced clip must be as long as the 16 kHz audio
    // plus a small tail so LatentSync never runs short.
    let audio_dur = twin::probe_duration(&j.wav_16k)?;
    let still_dur = audio_dur + 0.2;
    let portrait_16x9 = j.profile_dir.join("portrait_16x9.png");
    let still_src = if portrait_16x9.exists() {
        portrait_16x9
    } else {
        j.portrait.clone()
    };
    if !still_src.exists() {
        return Err(format!("Missing portrait image: {}", still_src.display()));
    }
    log(&format!(
        "Building a {still_dur:.2}s 1920x1080 still video from {}.",
        still_src.display()
    ));
    stage("Creating still video from portrait", 33.0);
    let still = j.work_dir.join("still_1080p.mp4");
    let args = still_video_args(&still_src, &still, still_dur);
    let mut cmd = Command::new(config::ffmpeg_exe());
    cmd.args(&args);
    run_logged(&mut cmd, &j.work_dir.join("ff_still.log"), "ffmpeg still video")?;

    if j.cancel.load(Ordering::Relaxed) {
        return Err("Cancelled by user.".to_string());
    }

    // 2. Warm LatentSync 1.5 (10 steps, DeepCache, guidance 1.5).
    stage("Loading LatentSync 1.5", 40.0);
    let lipsync = j.work_dir.join("photo_lipsync_1080p.mp4");
    let (wall, peak) = j
        .runner
        .render(&still, &j.wav_16k, &lipsync, &j.cancel, &log, &stage)?;
    log(&format!("Photo lip-sync finished in {wall:.1}s."));

    if j.cancel.load(Ordering::Relaxed) {
        return Err("Cancelled by user.".to_string());
    }

    // 3. real_room keeps the lip-synced room frame; cutout backgrounds run the
    // existing person cutout on it (9:16 real_room is the face-centred crop).
    let plan = photo_plan(PhotoEngine::LatentSync, &j.bg_mode, &j.aspect);
    if plan.needs_cutout || plan.needs_real_room_crop {
        stage("Compositing the photo avatar", 86.0);
        composite_aspect_ratio(
            &j.cfg,
            &lipsync,
            &j.aspect,
            &j.bg_mode,
            &j.layout,
            &j.profile_dir,
            &log,
        )?;
    }

    // 4. Captions / 24 kHz master, same finish as the other paths.
    match photo_finish(j.captions) {
        PhotoFinish::BurnCaptions => {
            let srt = j.out_mp4.with_extension("srt");
            let vtt = j.out_mp4.with_extension("vtt");
            twin::caption_video(
                &j.cfg,
                &lipsync,
                &j.wav_16k,
                &j.wav_24k,
                &transcript,
                &j.language,
                &srt,
                &vtt,
                &j.out_mp4,
                &j.work_dir,
                &log,
                &stage,
            )?;
        }
        PhotoFinish::MuxOnly => {
            stage("Muxing 24 kHz master audio", 96.0);
            twin::mux_audio(&lipsync, &j.wav_24k, &j.out_mp4, &j.work_dir, &log)?;
        }
    }

    let dur = twin::probe_duration(&j.out_mp4)?;
    let (w, h) = twin::probe_dimensions(&j.out_mp4)?;
    log(&format!("Photo avatar ready: {w}x{h}, {dur:.2}s."));
    Ok((dur, peak))
}

// --------------------------------------------------------------------------- //
// Photo avatar, hybrid engine (FlashHead motion + LatentSync mouth)
// --------------------------------------------------------------------------- //

/// Everything one hybrid photo job needs, handed to a blocking thread.
struct PhotoHybridJob {
    cfg: AppConfig,
    store: JobStore,
    id: String,
    profile_dir: PathBuf,
    portrait: PathBuf,
    model_type: String,
    aspect: String,
    bg_mode: String,
    layout: String,
    captions: bool,
    language: String,
    script: String,
    wav_16k: PathBuf,
    wav_24k: PathBuf,
    out_mp4: PathBuf,
    work_dir: PathBuf,
    flashhead: WarmFlashHeadRunner,
    twin: WarmLatentSyncRunner,
    cancel: Arc<AtomicBool>,
}

/// The two-step mix: render the broadcast frame with SoulX-FlashHead exactly
/// like the `flashhead` engine, then lip-sync the finished frame with the warm
/// LatentSync runner, then finish (captions / 24 kHz master) as usual.
fn run_photo_hybrid(j: PhotoHybridJob) -> Result<(f64, Option<f64>), String> {
    let log_path = j.cfg.logs_dir.join(format!("{}.log", j.id));
    let log = move |msg: &str| {
        let ts = Local::now().format("%H:%M:%S");
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
            let _ = writeln!(f, "[{ts}] {msg}");
        }
    };
    let store_stage = j.store.clone();
    let id_stage = j.id.clone();
    let stage = move |text: &str, pct: f64| {
        let _ = store_stage.update_status(&id_stage, "RUNNING", text, pct, None);
    };

    log(&format!(
        "Photo engine: {} (FlashHead motion + LatentSync mouth, shared GPU lock) {:?}.",
        PhotoEngine::Hybrid.as_str(),
        photo_steps(PhotoEngine::Hybrid)
    ));
    fs::create_dir_all(&j.work_dir).map_err(|e| format!("mkdir work: {e}"))?;
    let transcript = j.work_dir.join("transcript.txt");
    fs::write(&transcript, &j.script).map_err(|e| format!("write transcript: {e}"))?;

    if j.cancel.load(Ordering::Relaxed) {
        return Err("Cancelled by user.".to_string());
    }

    // 1. SoulX-FlashHead motion, exactly as the `flashhead` engine renders it.
    stage("Rendering motion with SoulX-FlashHead", 10.0);
    let flashhead_out = j.work_dir.join("photo_hybrid_flashhead.mp4");
    let on_stage = |text: &str, pct: f64| stage(text, pct.clamp(5.0, 48.0));
    let store_v = j.store.clone();
    let id_v = j.id.clone();
    let on_vid = move |cur: i64, tot: i64, vram: Option<f64>| {
        let pct = (20.0 + 28.0 * (cur as f64 / tot.max(1) as f64)).min(48.0);
        let _ = store_v.update_progress(
            &id_v,
            &format!("Rendering avatar ({cur}/{tot} chunks)"),
            (pct * 10.0).round() / 10.0,
            cur,
            tot,
            vram,
        );
    };
    let (_, fh_peak) = j.flashhead.render(
        &j.model_type,
        &j.portrait,
        &j.wav_16k,
        &flashhead_out,
        &j.cancel,
        &log,
        &on_stage,
        &on_vid,
    )?;

    if j.cancel.load(Ordering::Relaxed) {
        return Err("Cancelled by user.".to_string());
    }

    // 2. Composite the broadcast frame (the flashhead path's last video step).
    if j.aspect == "16:9" || j.aspect == "9:16" {
        let lbl = if j.bg_mode == "real_room" {
            format!("Compositing seamless {} room frame...", j.aspect)
        } else {
            format!("Cutting out presenter & compositing {} background...", j.aspect)
        };
        stage(&lbl, 50.0);
        composite_aspect_ratio(
            &j.cfg,
            &flashhead_out,
            &j.aspect,
            &j.bg_mode,
            &j.layout,
            &j.profile_dir,
            &log,
        )?;
    }

    if j.cancel.load(Ordering::Relaxed) {
        return Err("Cancelled by user.".to_string());
    }

    // 3. Fix the mouth with the warm LatentSync runner on the composited video.
    // A LatentSync failure fails the job; the FlashHead-only video is never
    // silently kept.
    stage("Fixing lip-sync (twin engine)", 55.0);
    let lipsync = j.work_dir.join("photo_hybrid_lipsync.mp4");
    let ls_stage = |text: &str, pct: f64| stage(text, 55.0 + pct.clamp(0.0, 100.0) * 0.30);
    let (wall, ls_peak) = j.twin.render(
        &flashhead_out,
        &j.wav_16k,
        &lipsync,
        &j.cancel,
        &log,
        &ls_stage,
    )?;
    log(&format!("Hybrid lip-sync finished in {wall:.1}s."));

    if j.cancel.load(Ordering::Relaxed) {
        return Err("Cancelled by user.".to_string());
    }

    let peak = match (fh_peak, ls_peak) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };

    // 4. Captions / 24 kHz master on the LatentSync output, the same finish.
    match photo_finish(j.captions) {
        PhotoFinish::BurnCaptions => {
            let srt = j.out_mp4.with_extension("srt");
            let vtt = j.out_mp4.with_extension("vtt");
            twin::caption_video(
                &j.cfg,
                &lipsync,
                &j.wav_16k,
                &j.wav_24k,
                &transcript,
                &j.language,
                &srt,
                &vtt,
                &j.out_mp4,
                &j.work_dir,
                &log,
                &stage,
            )?;
        }
        PhotoFinish::MuxOnly => {
            stage("Muxing 24 kHz master audio", 96.0);
            twin::mux_audio(&lipsync, &j.wav_24k, &j.out_mp4, &j.work_dir, &log)?;
        }
    }

    let dur = twin::probe_duration(&j.out_mp4)?;
    let (w, h) = twin::probe_dimensions(&j.out_mp4)?;
    log(&format!("Photo avatar ready (hybrid): {w}x{h}, {dur:.2}s."));
    Ok((dur, peak))
}

/// How the photo (FlashHead) path finalizes the composited video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PhotoFinish {
    /// Align the script, write SRT/VTT, and burn captions, keeping the 24 kHz master.
    BurnCaptions,
    /// Skip captions and just swap in the 24 kHz master track.
    MuxOnly,
}

/// The photo path must honor the same caption switch as the twin path.
fn photo_finish(captions: bool) -> PhotoFinish {
    if captions {
        PhotoFinish::BurnCaptions
    } else {
        PhotoFinish::MuxOnly
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// Captions on: the photo path aligns words and burns captions.
    #[test]
    fn photo_captions_on_asks_for_caption_burn() {
        assert_eq!(photo_finish(true), PhotoFinish::BurnCaptions);
    }

    /// Captions off: the photo path only muxes the 24 kHz master.
    #[test]
    fn photo_captions_off_skips_captions() {
        assert_eq!(photo_finish(false), PhotoFinish::MuxOnly);
    }

    // ---- photo avatar engine (hybrid default, LatentSync, FlashHead) ------

    #[test]
    fn photo_engine_reads_env() {
        std::env::set_var("CIVICAVATAR_PHOTO_ENGINE", "flashhead");
        assert_eq!(PhotoEngine::from_env(), PhotoEngine::FlashHead);
        std::env::remove_var("CIVICAVATAR_PHOTO_ENGINE");
        assert_eq!(PhotoEngine::from_env(), PhotoEngine::Hybrid);
        std::env::set_var("CIVICAVATAR_PHOTO_ENGINE", "LATENTSYNC");
        assert_eq!(PhotoEngine::from_env(), PhotoEngine::LatentSync);
        std::env::set_var("CIVICAVATAR_PHOTO_ENGINE", "hybrid");
        assert_eq!(PhotoEngine::from_env(), PhotoEngine::Hybrid);
        std::env::remove_var("CIVICAVATAR_PHOTO_ENGINE");
    }

    #[test]
    fn photo_hybrid_is_the_default_engine() {
        assert_eq!(PhotoEngine::parse(""), PhotoEngine::Hybrid);
        assert_eq!(PhotoEngine::parse("  "), PhotoEngine::Hybrid);
        assert_eq!(PhotoEngine::parse("unknown"), PhotoEngine::Hybrid);
    }

    #[test]
    fn photo_hybrid_runs_flashhead_then_latentsync_then_finish() {
        assert_eq!(
            photo_steps(PhotoEngine::Hybrid),
            &[
                PhotoStep::FlashHead,
                PhotoStep::Composite,
                PhotoStep::LatentSync,
                PhotoStep::Finish,
            ]
        );
    }

    #[test]
    fn photo_hybrid_plan_uses_flashhead_and_latentsync() {
        let plan = photo_plan(PhotoEngine::Hybrid, "real_room", "16:9");
        assert!(plan.uses_flashhead, "hybrid renders motion with FlashHead");
        assert!(plan.runs_latentsync, "hybrid fixes the mouth with LatentSync");
        let plan = photo_plan(PhotoEngine::Hybrid, "custom:Studio_Civic_Hall.jpg", "16:9");
        assert!(plan.uses_flashhead && plan.runs_latentsync);
    }

    #[test]
    fn photo_hybrid_latentsync_and_flashhead_values_keep_their_paths() {
        assert_eq!(PhotoEngine::parse("latentsync"), PhotoEngine::LatentSync);
        assert_eq!(
            photo_steps(PhotoEngine::LatentSync),
            &[PhotoStep::LatentSync, PhotoStep::Composite, PhotoStep::Finish]
        );
        assert_eq!(PhotoEngine::parse("flashhead"), PhotoEngine::FlashHead);
        assert_eq!(
            photo_steps(PhotoEngine::FlashHead),
            &[PhotoStep::FlashHead, PhotoStep::Composite, PhotoStep::Finish]
        );
        assert!(!photo_plan(PhotoEngine::LatentSync, "real_room", "16:9").uses_flashhead);
        assert!(photo_plan(PhotoEngine::FlashHead, "real_room", "16:9").uses_flashhead);
        assert!(!photo_plan(PhotoEngine::FlashHead, "real_room", "16:9").runs_latentsync);
    }

    #[test]
    fn photo_hybrid_has_no_zoom_setting() {
        // The invisible 1.04 push-in is gone: args carry no zoompan.
        let args = still_video_args(Path::new("portrait_16x9.png"), Path::new("still.mp4"), 5.2);
        let joined = args.join(" ");
        assert!(!joined.contains("zoompan"), "{joined}");
        assert!(!joined.contains("zoom"), "{joined}");
    }

    #[test]
    fn photo_engine_plan_latentsync_real_room_keeps_frame_no_cutout() {
        let plan = photo_plan(PhotoEngine::LatentSync, "real_room", "16:9");
        assert!(!plan.uses_flashhead, "latentsync must not use the FlashHead runner");
        assert!(!plan.needs_cutout, "real_room needs no person cutout");
        assert!(!plan.needs_real_room_crop, "16:9 real_room keeps the frame as is");
    }

    #[test]
    fn photo_engine_plan_latentsync_custom_bg_needs_cutout() {
        let plan = photo_plan(PhotoEngine::LatentSync, "custom:Studio_Civic_Hall.jpg", "16:9");
        assert!(!plan.uses_flashhead);
        assert!(plan.needs_cutout, "custom backgrounds run the person cutout");
        assert!(!plan.needs_real_room_crop);
    }

    #[test]
    fn photo_engine_plan_latentsync_real_room_916_crops() {
        let plan = photo_plan(PhotoEngine::LatentSync, "real_room", "9:16");
        assert!(!plan.needs_cutout);
        assert!(plan.needs_real_room_crop, "9:16 real_room crops around the face");
    }

    #[test]
    fn photo_engine_plan_flashhead_uses_flashhead_runner() {
        let plan = photo_plan(PhotoEngine::FlashHead, "real_room", "16:9");
        assert!(plan.uses_flashhead);
    }

    #[test]
    fn photo_engine_still_video_args_build_1080p_25fps_clip() {
        let args = still_video_args(Path::new("portrait_16x9.png"), Path::new("still.mp4"), 5.2);
        let joined = args.join(" ");
        assert!(joined.contains("-loop 1"), "{joined}");
        assert!(joined.contains("-t 5.200"), "{joined}");
        assert!(joined.contains("-framerate 25"), "{joined}");
        assert!(joined.contains("scale=1920:1080"), "{joined}");
        assert!(joined.ends_with("still.mp4"), "{joined}");
    }

    /// Two callers of the GPU lock never run at the same time.
    #[tokio::test]
    async fn gpu_lock_serializes_two_callers() {
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..2 {
            let active = active.clone();
            let peak = peak.clone();
            handles.push(tokio::spawn(async move {
                let _guard = GPU_LOCK.lock().await;
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(50)).await;
                active.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        for h in handles {
            h.await.unwrap();
        }
        assert_eq!(peak.load(Ordering::SeqCst), 1, "two jobs shared the GPU lock");
    }
}

mod adapters;
mod avatar;
mod cli_writers;
mod config;
mod db;
mod engines;
mod guard;
mod hardware;
mod mcp;
mod script;
mod setup;
mod tts;
mod twin;
mod update;
mod worker;

use axum::extract::{DefaultBodyLimit, Multipart, Path as AxumPath, Query, Request, State};
use axum::http::StatusCode;
use axum::middleware;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use config::AppConfig;
use db::{Job, JobStore};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::env;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};
use tower_http::services::{ServeDir, ServeFile};
use uuid::Uuid;
use worker::GpuWorker;

const INDEX_HTML: &str = include_str!("../../app/static/index.html");

#[derive(Clone)]
struct AppState {
    cfg: AppConfig,
    store: JobStore,
    worker: GpuWorker,
    updates: update::UpdateChecker,
    setup: std::sync::Arc<setup::SetupState>,
}

#[derive(Deserialize)]
struct CreateJobRequest {
    title: Option<String>,
    profile_id: Option<String>,
    #[serde(alias = "text")]
    script_text: String,
    pace: Option<f64>,
    level_audio: Option<bool>,
    trim_breaths: Option<bool>,
    audio_only: Option<bool>,
    model_type: Option<String>,
    language: Option<String>,
    aspect_ratio: Option<String>,
    bg_mode: Option<String>,
    layout: Option<String>,
    /// "photo" (default, FlashHead) or "twin" (Video Twin / LatentSync).
    mode: Option<String>,
    /// Default true for twin jobs, false for photo jobs.
    captions: Option<bool>,
}

#[derive(Serialize)]
struct ProfileInfo {
    id: String,
    name: String,
    has_portrait: bool,
    has_voice: bool,
    has_twin_footage: bool,
    transcript: String,
    portrait_url: Option<String>,
    voice_url: Option<String>,
    /// Picked reference clips present in the profile: "best", "calm", "energetic".
    voice_refs: Vec<String>,
}

fn now_ts() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

const VALID_LANGUAGES: [&str; 9] = [
    "English",
    "Spanish",
    "French",
    "German",
    "Portuguese",
    "Italian",
    "Chinese",
    "Japanese",
    "Korean",
];

/// The picked "best" clip when a pick has run; older profiles only have "calm".
fn voice_ref_name(dir: &Path) -> &'static str {
    if dir.join("voice_ref_best.wav").exists() {
        "best"
    } else {
        "calm"
    }
}

/// Map the UI's language names (any case) or ISO codes to a canonical name.
/// Accepts both the 9 full names and en/es/fr/de/pt/it/zh/ja/ko.
fn normalize_language(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let lower = trimmed.to_lowercase();
    let code = match lower.as_str() {
        "en" => Some("English"),
        "es" => Some("Spanish"),
        "fr" => Some("French"),
        "de" => Some("German"),
        "pt" => Some("Portuguese"),
        "it" => Some("Italian"),
        "zh" => Some("Chinese"),
        "ja" => Some("Japanese"),
        "ko" => Some("Korean"),
        _ => None,
    };
    if let Some(name) = code {
        return Ok(name.to_string());
    }
    if let Some(name) = VALID_LANGUAGES.iter().find(|n| n.to_lowercase() == lower) {
        return Ok(name.to_string());
    }
    Err(format!(
        "Unsupported language \"{trimmed}\". Valid languages: {}.",
        VALID_LANGUAGES.join(", ")
    ))
}

/// "photo" or "twin"; anything else is a clear 400.
fn resolve_mode(raw: Option<&str>) -> Result<&'static str, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("photo") => Ok("photo"),
        Some("twin") => Ok("twin"),
        Some(other) => Err(format!(
            "Unknown mode \"{other}\". Use \"photo\" or \"twin\"."
        )),
    }
}

/// Captions default on for twin jobs and off for photo jobs.
fn resolve_captions(mode: &str, raw: Option<bool>) -> bool {
    raw.unwrap_or(mode == "twin")
}

async fn index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

fn update_check_enabled(st: &AppState) -> bool {
    matches!(
        st.store.get_setting("update_check").ok().flatten().as_deref(),
        Some("1") | Some("true")
    )
}

fn settings_json(st: &AppState) -> serde_json::Value {
    json!({ "update_check": update_check_enabled(st) })
}

/// The one outbound call in the app, and only when the person turned it on.
async fn health(State(st): State<AppState>) -> Json<serde_json::Value> {
    let update_check = update_check_enabled(&st);
    let mut body = json!({
        "status": "ok",
        "runtime": "rust-native",
        "version": env!("CARGO_PKG_VERSION"),
        "local_only": !update_check,
        "update_check": update_check,
        "gpu": "AMD Radeon 8060S (ROCm 10.0)"
    });
    if env::var("CIVICAVATAR_DEBUG_PATHS").as_deref() == Ok("1") {
        body["paths"] = st.cfg.paths_json();
    }
    Json(body)
}

async fn get_settings(State(st): State<AppState>) -> Json<serde_json::Value> {
    Json(settings_json(&st))
}

#[derive(Deserialize)]
struct SettingsRequest {
    update_check: bool,
}

async fn put_settings(
    State(st): State<AppState>,
    Json(req): Json<SettingsRequest>,
) -> Json<serde_json::Value> {
    let value = if req.update_check { "1" } else { "0" };
    let _ = st.store.set_setting("update_check", value);
    Json(settings_json(&st))
}

#[derive(Deserialize)]
struct UpdateQuery {
    /// `?force=1` re-checks now (the Setup page button) instead of the daily cache.
    force: Option<String>,
}

async fn get_update(
    State(st): State<AppState>,
    Query(q): Query<UpdateQuery>,
) -> Json<serde_json::Value> {
    let current = env!("CARGO_PKG_VERSION");
    if !update_check_enabled(&st) {
        // Off means off: no network call at all.
        return Json(json!({ "enabled": false, "current": current }));
    }
    let force = matches!(q.force.as_deref(), Some("1") | Some("true"));
    let info = st.updates.check(current, force).await;
    Json(
        serde_json::to_value(info)
            .unwrap_or_else(|_| json!({ "enabled": true, "current": current, "newer": false })),
    )
}

/// Presenter folder ids, sorted. Used when a job names no presenter.
fn presenter_ids(cfg: &AppConfig) -> Vec<String> {
    let mut ids: Vec<String> = fs::read_dir(&cfg.profiles_dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .filter_map(|p| {
                    p.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

async fn list_profiles(State(st): State<AppState>) -> Json<Vec<ProfileInfo>> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(&st.cfg.profiles_dir) {
        let mut dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for d in dirs {
            let id = d
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let has_portrait = d.join("portrait.png").exists();
            let voice_ref = voice_ref_name(&d);
            let has_voice = d.join(format!("voice_ref_{voice_ref}.wav")).exists();
            let has_twin_footage = d.join("twin_footage.mp4").exists();
            let voice_refs: Vec<String> = ["best", "calm", "energetic"]
                .into_iter()
                .filter(|name| d.join(format!("voice_ref_{name}.wav")).exists())
                .map(str::to_string)
                .collect();
            let name = fs::read_to_string(d.join("display_name.txt"))
                .map(|s| s.trim().to_string())
                .ok()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| id.clone());
            let transcript = fs::read_to_string(d.join(format!("voice_ref_{voice_ref}.txt")))
                .unwrap_or_default()
                .trim()
                .to_string();
            out.push(ProfileInfo {
                portrait_url: if has_portrait {
                    Some(format!("/api/profiles/{id}/portrait"))
                } else {
                    None
                },
                voice_url: if has_voice {
                    Some(format!("/api/profiles/{id}/voice"))
                } else {
                    None
                },
                id,
                name,
                has_portrait,
                has_voice,
                has_twin_footage,
                transcript,
                voice_refs,
            });
        }
    }
    Json(out)
}

async fn serve_file_with_ranges(path: PathBuf, req: Request) -> Response {
    if !path.exists() {
        return (StatusCode::NOT_FOUND, "File not found").into_response();
    }
    let svc = ServeFile::new(path);
    match tower::ServiceExt::oneshot(svc, req).await {
        Ok(resp) => resp.into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "Serve error").into_response(),
    }
}

async fn get_portrait(
    State(st): State<AppState>,
    AxumPath(profile_id): AxumPath<String>,
    req: Request,
) -> Response {
    let ok_re = Regex::new(r"^[a-zA-Z0-9_-]+$").unwrap();
    if !ok_re.is_match(&profile_id) {
        return (StatusCode::BAD_REQUEST, "Invalid profile id").into_response();
    }
    serve_file_with_ranges(
        st.cfg.profiles_dir.join(profile_id).join("portrait.png"),
        req,
    )
    .await
}

async fn get_profile_voice(
    State(st): State<AppState>,
    AxumPath(profile_id): AxumPath<String>,
    req: Request,
) -> Response {
    let ok_re = Regex::new(r"^[a-zA-Z0-9_-]+$").unwrap();
    if !ok_re.is_match(&profile_id) {
        return (StatusCode::BAD_REQUEST, "Invalid profile id").into_response();
    }
    let pdir = st.cfg.profiles_dir.join(profile_id);
    let voice_ref = voice_ref_name(&pdir);
    serve_file_with_ranges(pdir.join(format!("voice_ref_{voice_ref}.wav")), req).await
}

/// Upload the presenter's twin footage (multipart field `file`), saved as
/// `<profiles>/<id>/twin_footage.mp4`.
async fn upload_footage(
    State(st): State<AppState>,
    AxumPath(profile_id): AxumPath<String>,
    mut multipart: Multipart,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let ok_re = Regex::new(r"^[a-zA-Z0-9_-]+$").unwrap();
    if !ok_re.is_match(&profile_id) {
        return Err((StatusCode::BAD_REQUEST, "Invalid profile id".to_string()));
    }
    let pdir = st.cfg.profiles_dir.join(&profile_id);
    if !pdir.is_dir() {
        return Err((
            StatusCode::NOT_FOUND,
            format!("There is no presenter \"{profile_id}\"."),
        ));
    }
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("multipart: {e}")))?
    {
        if field.name() == Some("file") {
            let bytes = field
                .bytes()
                .await
                .map_err(|e| (StatusCode::BAD_REQUEST, format!("read footage: {e}")))?;
            if bytes.len() < 1_000 {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "The footage file is empty or too small.".to_string(),
                ));
            }
            let out = pdir.join("twin_footage.mp4");
            fs::write(&out, &bytes).map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("write footage: {e}"),
                )
            })?;
            if twin::probe_duration(&out).is_err() {
                let _ = fs::remove_file(&out);
                return Err((
                    StatusCode::BAD_REQUEST,
                    "That file is not a video I can read.".to_string(),
                ));
            }
            return Ok(Json(json!({
                "profile_id": profile_id,
                "has_twin_footage": true,
                "bytes": bytes.len(),
            })));
        }
    }
    Err((
        StatusCode::BAD_REQUEST,
        "No footage file provided (multipart field \"file\").".to_string(),
    ))
}

/// Keep the upload's real extension when it is a plain audio/video one.
fn audio_extension(raw: &str) -> String {
    let ext = PathBuf::from(raw)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("wav")
        .to_lowercase();
    let known = [
        "wav", "mp3", "m4a", "aac", "flac", "ogg", "opus", "webm", "mp4", "mov", "mkv", "aiff",
    ];
    if known.contains(&ext.as_str()) {
        ext
    } else {
        "wav".to_string()
    }
}

/// Upload a long voice sample (multipart field `file`, any audio ffmpeg reads),
/// saved as `<profiles>/<id>/voice_sample_long.<ext>`, and queue the GPU job
/// that picks the best 8-15 s clip plus calm and energetic alternates.
async fn upload_voice_sample(
    State(st): State<AppState>,
    AxumPath(profile_id): AxumPath<String>,
    mut multipart: Multipart,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let ok_re = Regex::new(r"^[a-zA-Z0-9_-]+$").unwrap();
    if !ok_re.is_match(&profile_id) {
        return Err((StatusCode::BAD_REQUEST, "Invalid profile id".to_string()));
    }
    let pdir = st.cfg.profiles_dir.join(&profile_id);
    if !pdir.is_dir() {
        return Err((
            StatusCode::NOT_FOUND,
            format!("There is no presenter \"{profile_id}\"."),
        ));
    }
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("multipart: {e}")))?
    {
        if field.name() != Some("file") {
            continue;
        }
        let fname = field.file_name().unwrap_or("voice-sample.wav").to_string();
        let bytes = field
            .bytes()
            .await
            .map_err(|e| (StatusCode::BAD_REQUEST, format!("read voice sample: {e}")))?;
        if bytes.len() < 1_000 {
            return Err((
                StatusCode::BAD_REQUEST,
                "The voice sample is empty or too small.".to_string(),
            ));
        }
        let ext = audio_extension(&fname);
        let tmp = pdir.join(format!("_voice_sample_upload.{ext}"));
        fs::write(&tmp, &bytes).map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("write voice sample: {e}"),
            )
        })?;
        let sample_seconds = match twin::probe_duration(&tmp) {
            Ok(d) if d >= 1.0 => d,
            _ => {
                let _ = fs::remove_file(&tmp);
                return Err((
                    StatusCode::BAD_REQUEST,
                    "That file is not audio I can read.".to_string(),
                ));
            }
        };
        // One long sample per presenter: drop older uploads of another format.
        if let Ok(entries) = fs::read_dir(&pdir) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with("voice_sample_long.") {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
        let long = pdir.join(format!("voice_sample_long.{ext}"));
        fs::rename(&tmp, &long).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("store voice sample: {e}"),
            )
        })?;

        let now = now_ts();
        let short_id = &Uuid::new_v4().simple().to_string()[..6];
        let job = Job {
            id: format!("voice-{short_id}"),
            title: format!("Pick the best voice clip for {profile_id}"),
            profile_id: profile_id.clone(),
            script_text: String::new(),
            pace: 0.94,
            level_audio: 1,
            trim_breaths: 1,
            audio_only: 1,
            model_type: "pro".to_string(),
            language: "English".to_string(),
            aspect_ratio: "16:9".to_string(),
            bg_mode: "real_room".to_string(),
            layout: "center".to_string(),
            mode: "voice".to_string(),
            captions: 0,
            status: "QUEUED".to_string(),
            stage: "Finding your best voice clip".to_string(),
            progress_pct: 0.0,
            chunk_current: 0,
            chunk_total: 0,
            output_mp4: None,
            output_wav: None,
            partial_mkv: None,
            duration_sec: None,
            peak_vram_gib: None,
            error_msg: None,
            log_path: None,
            created_at: now,
            updated_at: now,
        };
        let created = st
            .store
            .create(&job)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        st.worker.wake();
        return Ok(Json(json!({
            "profile_id": profile_id,
            "sample_seconds": (sample_seconds * 10.0).round() / 10.0,
            "job_id": created.id,
            "job": created,
        })));
    }
    Err((
        StatusCode::BAD_REQUEST,
        "No voice sample provided (multipart field \"file\").".to_string(),
    ))
}

/// Import or update a local presenter profile from webcam capture, USB mic recording, or local file picker.
/// Zero cloud uploads: crops portrait via FFmpeg, levels voice via FFmpeg, and transcribes locally via Gufo qwen3-asr.
async fn import_profile_media(
    State(st): State<AppState>,
    mut multipart: Multipart,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let mut profile_id = String::new();
    let mut display_name = String::new();
    let mut manual_transcript = String::new();
    let mut portrait_bytes: Option<(String, Vec<u8>)> = None;
    let mut audio_bytes: Option<(String, Vec<u8>)> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("multipart: {e}")))?
    {
        let name = field.name().unwrap_or("").to_string();
        let fname = field.file_name().unwrap_or("upload.bin").to_string();
        match name.as_str() {
            "profile_id" => {
                profile_id = field.text().await.unwrap_or_default().trim().to_string();
            }
            "display_name" => {
                display_name = field.text().await.unwrap_or_default().trim().to_string();
            }
            "transcript" => {
                manual_transcript = field.text().await.unwrap_or_default().trim().to_string();
            }
            "portrait" => {
                let b = field
                    .bytes()
                    .await
                    .map_err(|e| (StatusCode::BAD_REQUEST, format!("read portrait: {e}")))?;
                if !b.is_empty() {
                    portrait_bytes = Some((fname, b.to_vec()));
                }
            }
            "audio" => {
                let b = field
                    .bytes()
                    .await
                    .map_err(|e| (StatusCode::BAD_REQUEST, format!("read audio: {e}")))?;
                if !b.is_empty() {
                    audio_bytes = Some((fname, b.to_vec()));
                }
            }
            _ => {}
        }
    }

    let slug_re = Regex::new(r"[^a-zA-Z0-9_-]+").unwrap();
    if profile_id.is_empty() {
        let base = if display_name.is_empty() {
            format!("presenter-{}", &Uuid::new_v4().simple().to_string()[..6])
        } else {
            slug_re
                .replace_all(&display_name.to_lowercase(), "-")
                .trim_matches('-')
                .to_string()
        };
        profile_id = if base.is_empty() {
            "presenter".to_string()
        } else {
            base
        };
    } else {
        profile_id = slug_re.replace_all(&profile_id, "").to_string();
    }

    let pdir = st.cfg.profiles_dir.join(&profile_id);
    fs::create_dir_all(&pdir)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("mkdir: {e}")))?;
    if !display_name.is_empty() {
        let _ = fs::write(pdir.join("display_name.txt"), &display_name);
    }

    let mut updated_portrait = false;
    let mut updated_voice = false;
    let mut final_transcript = manual_transcript.clone();

    if let Some((fname, bytes)) = portrait_bytes {
        let ext = PathBuf::from(&fname)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("png")
            .to_lowercase();
        let raw_in = pdir.join(format!("_raw_portrait.{ext}"));
        fs::write(&raw_in, &bytes).map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("write portrait: {e}"),
            )
        })?;
        let out_16x9 = pdir.join("portrait_16x9.png");
        let out_png = pdir.join("portrait.png");
        // 1. Save full 1920x1080 16:9 room backdrop for seamless widescreen compositing
        let status_bg = Command::new(config::ffmpeg_exe())
            .args([
                "-y",
                "-i",
                raw_in.to_str().unwrap(),
                "-frames:v",
                "1",
                "-vf",
                "scale=1920:1080:force_original_aspect_ratio=increase,crop=1920:1080",
                out_16x9.to_str().unwrap(),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("ffmpeg 16x9: {e}"),
                )
            })?;
        // 2. Frame the portrait so the face fills ~half the square, then crop to 760x760
        //    for SoulX-FlashHead. Falls back to the old fixed center crop on any failure.
        let ok = if status_bg.success() {
            let frame_script = st
                .cfg
                .flashhead_warm_worker
                .with_file_name("frame_portrait.py");
            let onnx = st
                .cfg
                .models_dir
                .join("facedet")
                .join("face_detection_yunet_2023mar.onnx");
            let json_path = pdir.join("portrait_16x9.json");
            let mut cmd = Command::new(&st.cfg.flashhead_python);
            cmd.arg(&frame_script)
                .arg("--in")
                .arg(&out_16x9)
                .arg("--out-square")
                .arg(&out_png)
                .arg("--out-json")
                .arg(&json_path);
            cmd.arg("--onnx").arg(&onnx);
            let framed = cmd
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if framed {
                true
            } else {
                eprintln!("frame_portrait.py failed; falling back to fixed center crop");
                let _ = fs::write(&json_path, r#"{"x":420,"y":0,"size":1080}"#);
                Command::new(config::ffmpeg_exe())
                    .args([
                        "-y",
                        "-i",
                        out_16x9.to_str().unwrap(),
                        "-vf",
                        "crop=1080:1080:420:0,scale=760:760",
                        out_png.to_str().unwrap(),
                    ])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map_err(|e| {
                        (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            format!("ffmpeg portrait: {e}"),
                        )
                    })?
                    .success()
            }
        } else {
            false
        };
        let _ = fs::remove_file(&raw_in);
        if !ok {
            return Err((
                StatusCode::BAD_REQUEST,
                "Could not decode portrait image or video.".to_string(),
            ));
        }
        updated_portrait = true;
    }

    if let Some((fname, bytes)) = audio_bytes {
        let ext = PathBuf::from(&fname)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("webm")
            .to_lowercase();
        let raw_in = pdir.join(format!("_raw_audio.{ext}"));
        fs::write(&raw_in, &bytes).map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("write audio: {e}"),
            )
        })?;
        let out_wav = pdir.join("voice_ref_calm.wav");
        // Extract up to 15s of clean, leveled 24 kHz mono speech from audio or video file
        let status = Command::new(config::ffmpeg_exe())
            .args([
                "-y",
                "-i",
                raw_in.to_str().unwrap(),
                "-vn",
                "-t",
                "15",
                "-af",
                "highpass=f=75,loudnorm=I=-16:TP=-1.5:LRA=7",
                "-ar",
                "24000",
                "-ac",
                "1",
                out_wav.to_str().unwrap(),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("ffmpeg audio: {e}"),
                )
            })?;
        let _ = fs::remove_file(&raw_in);
        if !status.success() {
            return Err((
                StatusCode::BAD_REQUEST,
                "Could not decode audio or video file.".to_string(),
            ));
        }
        updated_voice = true;

        // Auto-transcribe locally via Gufo qwen3-asr if no manual transcript was provided
        if final_transcript.is_empty() && st.cfg.gufo_exe.exists() {
            let gufo_exe = st.cfg.gufo_exe.clone();
            let gufo_models = st.cfg.gufo_models_dir.clone();
            let wav_p = out_wav.clone();
            if let Ok(Ok(out)) = tokio::task::spawn_blocking(move || {
                Command::new(&gufo_exe)
                    .args([
                        "transcribe",
                        "--model",
                        "qwen3-asr",
                        "--audio",
                        wav_p.to_str().unwrap(),
                    ])
                    .env("GUFO_MODELS_DIR", &gufo_models)
                    .output()
            })
            .await
            {
                let tx = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !tx.is_empty() {
                    final_transcript = tx;
                }
            }
        }
        let _ = fs::write(pdir.join("voice_ref_calm.txt"), &final_transcript);
    } else if !manual_transcript.is_empty() {
        let _ = fs::write(pdir.join("voice_ref_calm.txt"), &manual_transcript);
    }

    Ok(Json(json!({
        "profile_id": profile_id,
        "updated_portrait": updated_portrait,
        "updated_voice": updated_voice,
        "transcript": final_transcript
    })))
}

async fn get_jobs(State(st): State<AppState>) -> Result<Json<Vec<Job>>, (StatusCode, String)> {
    st.store
        .list(60)
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))
}

/// Absolute paths of the files this job wrote that still exist: the video,
/// the SRT captions and the VTT captions. Missing files are left out.
fn job_outputs(cfg: &AppConfig, job: &Job) -> serde_json::Value {
    let mut out = serde_json::Map::new();
    let mut add = |key: &str, path: PathBuf| {
        if path.is_file() {
            // Normal absolute path: no `\\?\` verbatim prefix that some tools
            // cannot open.
            let abs = std::path::absolute(&path).unwrap_or(path);
            out.insert(key.to_string(), json!(abs.to_string_lossy()));
        }
    };
    if let Some(p) = &job.output_mp4 {
        add("video", PathBuf::from(p));
    }
    add(
        "captions_srt",
        cfg.outputs_dir.join(format!("{}.srt", job.id)),
    );
    add(
        "captions_vtt",
        cfg.outputs_dir.join(format!("{}.vtt", job.id)),
    );
    serde_json::Value::Object(out)
}

/// `GET /api/jobs/:id`: one job, the same JSON as one item of `GET /api/jobs`,
/// plus an `outputs` object with the local file paths that exist.
async fn get_job(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    match st.store.get(&id) {
        Ok(Some(job)) => {
            let mut body = serde_json::to_value(&job).unwrap_or_else(|_| json!({}));
            if let Some(obj) = body.as_object_mut() {
                obj.insert("outputs".to_string(), job_outputs(&st.cfg, &job));
            }
            Ok(Json(body))
        }
        Ok(None) => Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("There is no job with id \"{id}\".") })),
        )),
        Err(e) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e })),
        )),
    }
}

async fn submit_job(
    State(st): State<AppState>,
    Json(req): Json<CreateJobRequest>,
) -> Result<Json<Job>, (StatusCode, String)> {
    let script = req.script_text.trim().to_string();
    if script.len() < 2 {
        return Err((StatusCode::BAD_REQUEST, "Script is too short.".to_string()));
    }
    let title = req
        .title
        .unwrap_or_else(|| "Untitled Presenter Clip".to_string())
        .trim()
        .to_string();
    let slug_re = Regex::new(r"[^a-zA-Z0-9]+").unwrap();
    let lower = title.to_lowercase();
    let slug_raw = slug_re.replace_all(&lower, "-");
    let slug = slug_raw.trim_matches('-');
    let slug_short = if slug.is_empty() {
        "clip"
    } else {
        &slug[..slug.len().min(32)]
    };
    let short_id = &Uuid::new_v4().simple().to_string()[..6];
    let now = now_ts();
    let language = match req
        .language
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => normalize_language(raw).map_err(|m| (StatusCode::BAD_REQUEST, m))?,
        None => "English".to_string(),
    };

    let mode = resolve_mode(req.mode.as_deref()).map_err(|m| (StatusCode::BAD_REQUEST, m))?;
    let captions = resolve_captions(mode, req.captions);
    // Custom/studio backgrounds need the separate RVM cutout add-on. Fail
    // early with the plain sentence instead of after the GPU render.
    let wants_cutout = mode == "photo"
        && req
            .bg_mode
            .as_deref()
            .is_some_and(|m| !m.trim().is_empty() && m.trim() != "real_room");
    if wants_cutout && !st.cfg.rvm_cutout_available() {
        return Err((
            StatusCode::BAD_REQUEST,
            AppConfig::RVM_MISSING_MSG.to_string(),
        ));
    }
    let profile_id = match req
        .profile_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        Some(id) => id,
        None => {
            let ids = presenter_ids(&st.cfg);
            if ids.len() == 1 {
                ids[0].clone()
            } else {
                return Err((StatusCode::BAD_REQUEST, "Pick a presenter.".to_string()));
            }
        }
    };
    if mode == "twin"
        && !st
            .cfg
            .profiles_dir
            .join(&profile_id)
            .join("twin_footage.mp4")
            .exists()
    {
        return Err((
            StatusCode::BAD_REQUEST,
            format!(
                "This presenter has no twin footage. Upload footage first for presenter \"{profile_id}\"."
            ),
        ));
    }

    let job = Job {
        id: format!("{slug_short}-{short_id}"),
        title: if title.is_empty() {
            "Untitled Presenter Clip".to_string()
        } else {
            title
        },
        profile_id,
        script_text: script,
        pace: req.pace.unwrap_or(0.94).clamp(0.75, 1.25),
        level_audio: if req.level_audio.unwrap_or(true) {
            1
        } else {
            0
        },
        trim_breaths: if req.trim_breaths.unwrap_or(true) {
            1
        } else {
            0
        },
        audio_only: if req.audio_only.unwrap_or(false) {
            1
        } else {
            0
        },
        model_type: match req.model_type.as_deref() {
            Some("lite") => "lite".to_string(),
            _ => "pro".to_string(),
        },
        language,
        aspect_ratio: match req.aspect_ratio.as_deref() {
            Some("1:1") => "1:1".to_string(),
            Some("9:16") => "9:16".to_string(),
            _ => "16:9".to_string(),
        },
        bg_mode: req
            .bg_mode
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "real_room".to_string()),
        layout: match req.layout.as_deref() {
            Some("pip_br") => "pip_br".to_string(),
            _ => "center".to_string(),
        },
        mode: mode.to_string(),
        captions: if captions { 1 } else { 0 },
        status: "QUEUED".to_string(),
        stage: "Waiting for GPU queue".to_string(),
        progress_pct: 0.0,
        chunk_current: 0,
        chunk_total: 0,
        output_mp4: None,
        output_wav: None,
        partial_mkv: None,
        duration_sec: None,
        peak_vram_gib: None,
        error_msg: None,
        log_path: None,
        created_at: now,
        updated_at: now,
    };

    let created = st
        .store
        .create(&job)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    st.worker.wake();
    Ok(Json(created))
}

async fn cancel_job(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if st.worker.request_cancel(&id) {
        Ok(Json(json!({ "cancelled": true, "id": id })))
    } else {
        Err((
            StatusCode::BAD_REQUEST,
            "Job is not running or queued.".to_string(),
        ))
    }
}

async fn delete_job(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if let Ok(Some(job)) = st.store.get(&id) {
        if job.status == "RUNNING" {
            let _ = st.worker.request_cancel(&id);
        }
        for p in [
            job.output_mp4,
            job.output_wav,
            job.partial_mkv,
            job.log_path,
        ]
        .into_iter()
        .flatten()
        {
            let _ = fs::remove_file(p);
        }
        let _ = fs::remove_file(st.cfg.outputs_dir.join(format!("{id}_thumb.jpg")));
    }
    st.store
        .delete(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({ "deleted": true, "id": id })))
}

async fn job_thumb(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    req: Request,
) -> Response {
    let thumb = st.cfg.outputs_dir.join(format!("{id}_thumb.jpg"));
    if !thumb.exists() {
        if let Ok(Some(job)) = st.store.get(&id) {
            if let Some(mp4) = job.output_mp4 {
                if PathBuf::from(&mp4).exists() {
                    let _ = Command::new(config::ffmpeg_exe())
                        .args([
                            "-y",
                            "-ss",
                            "1.5",
                            "-i",
                            &mp4,
                            "-frames:v",
                            "1",
                            "-q:v",
                            "4",
                            thumb.to_str().unwrap(),
                        ])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
            }
        }
    }
    serve_file_with_ranges(thumb, req).await
}

async fn job_logs(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let job = st
        .store
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or((StatusCode::NOT_FOUND, "Job not found".to_string()))?;
    let text = job
        .log_path
        .as_deref()
        .and_then(|p| fs::read_to_string(p).ok())
        .map(|s| {
            if s.len() > 12000 {
                s[s.len() - 12000..].to_string()
            } else {
                s
            }
        })
        .unwrap_or_default();
    Ok(Json(json!({ "id": id, "logs": text })))
}

async fn job_video(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    req: Request,
) -> Response {
    match st.store.get(&id) {
        Ok(Some(job)) => match job.output_mp4 {
            Some(p) => serve_file_with_ranges(PathBuf::from(p), req).await,
            None => (StatusCode::NOT_FOUND, "Video not found").into_response(),
        },
        _ => (StatusCode::NOT_FOUND, "Job not found").into_response(),
    }
}

async fn job_audio(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    req: Request,
) -> Response {
    match st.store.get(&id) {
        Ok(Some(job)) => match job.output_wav {
            Some(p) => serve_file_with_ranges(PathBuf::from(p), req).await,
            None => (StatusCode::NOT_FOUND, "Audio not found").into_response(),
        },
        _ => (StatusCode::NOT_FOUND, "Job not found").into_response(),
    }
}

/// Serve a twin job's caption file (`srt` or `vtt`); 404 when the job has none.
async fn job_captions(st: AppState, id: String, ext: &str, req: Request) -> Response {
    match st.store.get(&id) {
        Ok(Some(job)) => {
            let path = st.cfg.outputs_dir.join(format!("{id}.{ext}"));
            if job.captions == 0 || !path.is_file() {
                return (StatusCode::NOT_FOUND, "No captions for this job").into_response();
            }
            serve_file_with_ranges(path, req).await
        }
        Ok(None) => (StatusCode::NOT_FOUND, "Job not found").into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "Job lookup failed").into_response(),
    }
}

async fn job_captions_srt(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    req: Request,
) -> Response {
    job_captions(st, id, "srt", req).await
}

async fn job_captions_vtt(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    req: Request,
) -> Response {
    job_captions(st, id, "vtt", req).await
}

async fn recover_partial(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let job = st
        .store
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or((StatusCode::NOT_FOUND, "Job not found".to_string()))?;
    let mkv = job.partial_mkv.ok_or((
        StatusCode::NOT_FOUND,
        "No partial MKV available".to_string(),
    ))?;
    let out_mp4 = st.cfg.outputs_dir.join(format!("{id}_recovered.mp4"));
    let mut cmd = Command::new(config::ffmpeg_exe());
    cmd.args(["-y", "-i", &mkv]);
    if let Some(wav) = job.output_wav.filter(|w| PathBuf::from(w).exists()) {
        cmd.args([
            "-i",
            &wav,
            "-c:v",
            "copy",
            "-c:a",
            "aac",
            "-b:a",
            "160k",
            "-shortest",
        ]);
    } else {
        cmd.args(["-c:v", "copy"]);
    }
    cmd.arg(&out_mp4)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let status = cmd
        .status()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("ffmpeg: {e}")))?;
    if !status.success() {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "Recovery mux failed".to_string(),
        ));
    }
    let out_s = out_mp4.to_string_lossy().to_string();
    let _ = st
        .store
        .update_paths(&id, None, None, Some(&out_s), None, None);
    let _ = st
        .store
        .update_status(&id, "SUCCEEDED", "Partial video recovered", 100.0, None);
    Ok(Json(json!({ "recovered_mp4": out_s })))
}

async fn list_backgrounds(State(st): State<AppState>) -> Json<serde_json::Value> {
    let dir = st.cfg.backgrounds_dir.clone();
    let _ = fs::create_dir_all(&dir);
    let mut custom = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_file() {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    custom.push(name.to_string());
                }
            }
        }
    }
    custom.sort();
    Json(json!({
        "custom": custom,
        "cutout_available": st.cfg.rvm_cutout_available(),
    }))
}

/// A background file name is safe when it has no path parts at all.
fn is_safe_background_name(name: &str) -> bool {
    if name.is_empty() || name.contains("..") || name.len() > 200 {
        return false;
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' || c == ' ')
}

/// Serve a background image or video from the backgrounds folder.
async fn get_background(
    State(st): State<AppState>,
    AxumPath(file): AxumPath<String>,
    req: Request,
) -> Response {
    if !is_safe_background_name(&file) {
        return (StatusCode::BAD_REQUEST, "Invalid background name").into_response();
    }
    serve_file_with_ranges(st.cfg.backgrounds_dir.join(&file), req).await
}

async fn upload_background(
    State(st): State<AppState>,
    mut multipart: Multipart,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let dir = st.cfg.backgrounds_dir.clone();
    fs::create_dir_all(&dir)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("mkdir: {e}")))?;
    let safe_re = Regex::new(r"[^a-zA-Z0-9._-]+").unwrap();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("multipart: {e}")))?
    {
        if field.name() == Some("file") {
            let raw_name = field.file_name().unwrap_or("background.png").to_string();
            let clean_name = safe_re.replace_all(&raw_name, "_").to_string();
            let bytes = field
                .bytes()
                .await
                .map_err(|e| (StatusCode::BAD_REQUEST, format!("read file: {e}")))?;
            if bytes.is_empty() {
                return Err((StatusCode::BAD_REQUEST, "Empty file".to_string()));
            }
            fs::write(dir.join(&clean_name), &bytes)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("write bg: {e}")))?;
            return Ok(Json(
                json!({ "filename": clean_name, "bg_mode": format!("custom:{clean_name}") }),
            ));
        }
    }
    Err((
        StatusCode::BAD_REQUEST,
        "No background file provided.".to_string(),
    ))
}

async fn open_outputs(State(st): State<AppState>) -> Json<serde_json::Value> {
    let _ = Command::new("explorer.exe")
        .arg(&st.cfg.outputs_dir)
        .spawn();
    Json(json!({ "opened": st.cfg.outputs_dir }))
}

fn open_desktop_window(url: &str) {
    let edge_paths = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ];
    for p in edge_paths {
        if PathBuf::from(p).exists() {
            let _ = Command::new(p)
                .args([&format!("--app={url}"), "--window-size=1360,860"])
                .spawn();
            return;
        }
    }
    let _ = Command::new("cmd").args(["/C", "start", "", url]).spawn();
}

// ---- Phase 3: engines, choices, connections, hardware ------------------

#[derive(Serialize)]
struct EnginesPayload {
    jobs: Vec<&'static str>,
    engines: Vec<engines::EngineView>,
    choices: BTreeMap<String, String>,
    auto_order: BTreeMap<String, Vec<&'static str>>,
}

fn choice_map(saved: &HashMap<String, String>) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for job in engines::JOBS {
        m.insert(
            job.to_string(),
            saved
                .get(job)
                .cloned()
                .unwrap_or_else(|| "auto".to_string()),
        );
    }
    m
}

fn auto_map() -> BTreeMap<String, Vec<&'static str>> {
    let mut m = BTreeMap::new();
    for job in engines::JOBS {
        m.insert(job.to_string(), engines::auto_order(job));
    }
    m
}

async fn get_engines(
    State(st): State<AppState>,
) -> Result<Json<EnginesPayload>, (StatusCode, String)> {
    let views = engines::views(&st.cfg).await;
    let saved = st
        .store
        .engine_choices()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(EnginesPayload {
        jobs: engines::JOBS.to_vec(),
        engines: views,
        choices: choice_map(&saved),
        auto_order: auto_map(),
    }))
}

#[derive(Deserialize)]
struct ChoiceRequest {
    job: String,
    engine: String,
}

async fn set_engine_choice(
    State(st): State<AppState>,
    Json(req): Json<ChoiceRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    engines::validate_choice(&req.job, &req.engine).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    st.store
        .set_engine_choice(&req.job, &req.engine)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let saved = st
        .store
        .engine_choices()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({ "choices": choice_map(&saved) })))
}

/// `POST /api/script/draft`: a spoken script from a topic, a link or notes.
async fn draft_script(
    State(st): State<AppState>,
    Json(req): Json<script::DraftRequest>,
) -> Result<Json<script::ScriptAnswer>, (StatusCode, String)> {
    script::draft(&st.cfg, &st.store, req)
        .await
        .map(Json)
        .map_err(script_error)
}

/// `POST /api/script/translate`: the script in another language.
async fn translate_script(
    State(st): State<AppState>,
    Json(req): Json<script::TranslateRequest>,
) -> Result<Json<script::ScriptAnswer>, (StatusCode, String)> {
    script::translate(&st.cfg, &st.store, req)
        .await
        .map(Json)
        .map_err(script_error)
}

fn script_error(err: script::ScriptError) -> (StatusCode, String) {
    let status = match err {
        script::ScriptError::BadRequest(_) => StatusCode::BAD_REQUEST,
        script::ScriptError::Failed(_) => StatusCode::BAD_GATEWAY,
    };
    (status, err.message().to_string())
}

/// Run a tiny real job for one engine and answer with the test contract.
async fn test_engine(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let Some(engine) = engines::find(&id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "There is no such engine." })),
        );
    };
    if !engine.built {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "That engine is not built yet." })),
        );
    }

    let views = engines::views(&st.cfg).await;
    if let Some(view) = views.iter().find(|v| v.id == id) {
        if view.status != engines::STATUS_READY {
            return (
                StatusCode::OK,
                Json(json!({ "ok": false, "error": view.status_detail })),
            );
        }
    }

    // One GPU lock shared with studio jobs: never use the GPU at the same time.
    let is_gpu = matches!(
        id.as_str(),
        "voice.omnivoice" | "voice.gufo" | "ears.gufo" | "face.flashhead" | "face.video-twin"
    );
    let _gpu = if is_gpu {
        match tokio::time::timeout(
            std::time::Duration::from_secs(20),
            worker::GPU_LOCK.lock(),
        )
        .await
        {
            Ok(guard) => Some(guard),
            Err(_) => {
                return (
                    StatusCode::OK,
                    Json(json!({
                        "ok": false,
                        "error": "The GPU is busy with a studio job. Try again when it finishes."
                    })),
                )
            }
        }
    } else {
        None
    };

    let started = std::time::Instant::now();
    match adapters::run(&st.cfg, &st.store, engine).await {
        Ok(outcome) => {
            let seconds = (started.elapsed().as_secs_f64() * 10.0).round() / 10.0;
            (
                StatusCode::OK,
                Json(json!({
                    "ok": true,
                    "engine": id,
                    "seconds": seconds,
                    "summary": outcome.summary,
                    "output_url": outcome.output_url,
                })),
            )
        }
        Err(error) => (StatusCode::OK, Json(json!({ "ok": false, "error": error }))),
    }
}

/// Serve one test output file, and only from the engine-tests folder.
async fn get_engine_test(
    State(st): State<AppState>,
    AxumPath(file): AxumPath<String>,
    req: Request,
) -> Response {
    if !adapters::is_safe_test_file(&file) {
        return (StatusCode::BAD_REQUEST, "Invalid file name").into_response();
    }
    let path = adapters::tests_dir(&st.cfg).join(&file);
    if !path.is_file() {
        return (StatusCode::NOT_FOUND, "Test file not found").into_response();
    }
    serve_file_with_ranges(path, req).await
}

/// The Sign-ins page: the 5 cloud Writers and their one sign-in command.
async fn get_signins() -> Json<serde_json::Value> {
    let rows = cli_writers::signins().await;
    Json(json!({ "signins": rows }))
}

async fn get_hardware(State(st): State<AppState>) -> Json<hardware::Hardware> {
    Json(hardware::collect(&st.cfg).await)
}

// ---- Phase 6: setup pre-checks, plan and downloader --------------------

/// `GET /api/setup/checks`: Windows, GPU, free disk and Ollama.
async fn get_setup_checks(State(st): State<AppState>) -> Json<Vec<setup::Check>> {
    let hw = hardware::collect(&st.cfg).await;
    let items = setup::selected_items(&st.setup, &hw, &[]);
    let total = setup::disk_total(&items);
    Json(setup::run_checks(&st.cfg, &hw, total).await)
}

/// `GET /api/setup/plan`: the items for this PC and their present state.
async fn get_setup_plan(State(st): State<AppState>) -> Json<setup::ItemsResponse> {
    let hw = hardware::collect(&st.cfg).await;
    let roots = setup::Roots::from_config(&st.cfg);
    let state = std::sync::Arc::clone(&st.setup);
    let plan = tokio::task::spawn_blocking(move || setup::plan_for(&state, &roots, &hw))
        .await
        .unwrap_or_else(|_| setup::ItemsResponse {
            running: false,
            items: Vec::new(),
            total_bytes: 0,
            done_bytes: 0,
        });
    Json(plan)
}

#[derive(Deserialize)]
struct SetupStartRequest {
    /// When present, download only these ids.
    #[serde(default)]
    only: Vec<String>,
}

/// `POST /api/setup/start`: download the selected items, one at a time.
async fn post_setup_start(
    State(st): State<AppState>,
    Json(req): Json<SetupStartRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if st.setup.is_running() {
        return Err((
            StatusCode::CONFLICT,
            "A download is already running.".to_string(),
        ));
    }
    let hw = hardware::collect(&st.cfg).await;
    // v1.0 is AMD Ryzen AI Max only. A failed graphics check blocks the
    // download, so nothing is fetched on a PC the engines cannot run on.
    let gpu = setup::gpu_check(&hw);
    if gpu.level != "ok" {
        return Err((StatusCode::PRECONDITION_FAILED, gpu.detail));
    }
    let items = setup::selected_items(&st.setup, &hw, &req.only);
    if items.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "No items match this PC and the ids you gave.".to_string(),
        ));
    }
    let ids: Vec<String> = items.iter().map(|i| i.id.clone()).collect();
    if !st.setup.try_begin() {
        return Err((
            StatusCode::CONFLICT,
            "A download is already running.".to_string(),
        ));
    }
    let state = std::sync::Arc::clone(&st.setup);
    let roots = setup::Roots::from_config(&st.cfg);
    tokio::spawn(setup::run_job(state, roots, items));
    Ok(Json(json!({ "started": ids })))
}

/// `POST /api/setup/cancel`: stop after the current chunk; the `.part` stays.
async fn post_setup_cancel(State(st): State<AppState>) -> Json<serde_json::Value> {
    st.setup.request_cancel();
    Json(json!({ "cancelling": true }))
}

/// `GET /api/setup/status`: progress for every item plus the log tail.
async fn get_setup_status(State(st): State<AppState>) -> Json<serde_json::Value> {
    let hw = hardware::collect(&st.cfg).await;
    let roots = setup::Roots::from_config(&st.cfg);
    let state = std::sync::Arc::clone(&st.setup);
    let plan = tokio::task::spawn_blocking(move || setup::plan_for(&state, &roots, &hw))
        .await
        .unwrap_or_else(|_| setup::ItemsResponse {
            running: false,
            items: Vec::new(),
            total_bytes: 0,
            done_bytes: 0,
        });
    let log = st.setup.log_lines();
    let mut body = serde_json::to_value(plan).unwrap_or_else(|_| json!({}));
    body["log"] = json!(log);
    Json(body)
}

async fn ui_not_built() -> impl IntoResponse {
    (StatusCode::NOT_FOUND, "UI not built")
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    // `civic-avatar.exe mcp [--port N]`: stdio MCP server for the running app.
    // It starts no server, no GPU worker, no window and no browser.
    if args.get(1).map(String::as_str) == Some("mcp") {
        let port = mcp::port_from_args(&args);
        if let Err(e) = mcp::run(port).await {
            eprintln!("civic-avatar mcp: {e}");
            std::process::exit(1);
        }
        return;
    }
    let headless = args.iter().any(|a| a == "--headless");
    let cfg = AppConfig::load();
    // Log the resolved paths once, so a fresh install can be checked from the
    // console without turning anything else on.
    println!(
        "Resolved paths: {}",
        serde_json::to_string_pretty(&cfg.paths_json()).unwrap_or_default()
    );
    // First start: put the four bundled studio backgrounds into the data
    // root when that folder has no images yet. A missing bundle is fine.
    match config::seed_default_backgrounds(&cfg.backgrounds_dir) {
        Ok(n) if n > 0 => println!("Added {n} default studio backgrounds."),
        Ok(_) => {}
        Err(e) => eprintln!("Could not add the default studio backgrounds: {e}"),
    }
    // Python helpers the app starts call FFmpeg by full path from these vars.
    std::env::set_var("CIVICAVATAR_FFMPEG", &cfg.ffmpeg_exe);
    std::env::set_var("CIVICAVATAR_FFPROBE", &cfg.ffprobe_exe);
    let addr = SocketAddr::from(([127, 0, 0, 1], cfg.port));
    let url = format!("http://{addr}");

    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(_) => {
            if !headless {
                open_desktop_window(&url);
            }
            return;
        }
    };

    let store = JobStore::new(cfg.db_path.clone()).expect("Failed to open SQLite job DB");
    let worker = GpuWorker::new(cfg.clone(), store.clone());
    worker.spawn();

    let ui_dir = cfg.ui_dir.clone();
    let ui_ready = ui_dir.is_dir();
    let guard_cfg = guard::GuardConfig::from_env(cfg.port);
    let updates = update::UpdateChecker::from_env();
    let state = AppState {
        cfg,
        store,
        worker,
        updates,
        setup: std::sync::Arc::new(setup::SetupState::new()),
    };
    // Every API route sits behind the browser-safety guard. `/` and `/app`
    // stay outside it: the UI is same-origin and the old index is a page.
    let api = Router::new()
        .route("/api/health", get(health))
        .route("/api/profiles", get(list_profiles))
        .route("/api/profiles/import", post(import_profile_media))
        .route("/api/profiles/:profile_id/portrait", get(get_portrait))
        .route("/api/profiles/:profile_id/voice", get(get_profile_voice))
        .route(
            "/api/profiles/:profile_id/footage",
            post(upload_footage),
        )
        .route(
            "/api/profiles/:profile_id/voice-sample",
            post(upload_voice_sample),
        )
        .route("/api/backgrounds", get(list_backgrounds))
        .route("/api/backgrounds/upload", post(upload_background))
        .route("/api/backgrounds/:file", get(get_background))
        .route("/api/jobs", get(get_jobs).post(submit_job))
        .route("/api/jobs/:id", get(get_job).delete(delete_job))
        .route("/api/jobs/:id/cancel", post(cancel_job))
        .route("/api/jobs/:id/logs", get(job_logs))
        .route("/api/jobs/:id/video", get(job_video))
        .route("/api/jobs/:id/audio", get(job_audio))
        .route("/api/jobs/:id/thumb", get(job_thumb))
        .route("/api/jobs/:id/captions.srt", get(job_captions_srt))
        .route("/api/jobs/:id/captions.vtt", get(job_captions_vtt))
        .route("/api/jobs/:id/recover", post(recover_partial))
        .route("/api/open-outputs", post(open_outputs))
        .route("/api/engines", get(get_engines))
        .route("/api/engines/choice", put(set_engine_choice))
        .route("/api/engines/:id/test", post(test_engine))
        .route("/api/engine-tests/:file", get(get_engine_test))
        .route("/api/signins", get(get_signins))
        .route("/api/script/draft", post(draft_script))
        .route("/api/script/translate", post(translate_script))
        .route("/api/hardware", get(get_hardware))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/update", get(get_update))
        .route("/api/setup/checks", get(get_setup_checks))
        .route("/api/setup/plan", get(get_setup_plan))
        .route("/api/setup/start", post(post_setup_start))
        .route("/api/setup/cancel", post(post_setup_cancel))
        .route("/api/setup/status", get(get_setup_status))
        .route_layer(middleware::from_fn_with_state(
            guard_cfg,
            guard::api_guard,
        ));

    let mut app = Router::new()
        .route("/", get(index))
        .merge(api)
        .layer(DefaultBodyLimit::max(250 * 1024 * 1024));
    if ui_ready {
        app = app.nest_service(
            "/app",
            ServeDir::new(ui_dir).append_index_html_on_directories(true),
        );
    } else {
        app = app
            .route("/app", get(ui_not_built))
            .route("/app/", get(ui_not_built))
            .route("/app/*path", get(ui_not_built));
    }
    let app = app.with_state(state);

    println!(
        "CivicAvatar Studio v{} (Rust) listening on {url}",
        env!("CARGO_PKG_VERSION")
    );
    if !headless {
        open_desktop_window(&url);
    }

    axum::serve(listener, app).await.expect("Axum server error");
}

#[cfg(test)]
mod language_tests {
    use super::normalize_language;

    #[test]
    fn full_name_any_case() {
        assert_eq!(normalize_language("english").unwrap(), "English");
        assert_eq!(normalize_language("SPANISH").unwrap(), "Spanish");
        assert_eq!(normalize_language("  Korean ").unwrap(), "Korean");
    }

    #[test]
    fn iso_codes() {
        assert_eq!(normalize_language("en").unwrap(), "English");
        assert_eq!(normalize_language("ko").unwrap(), "Korean");
        assert_eq!(normalize_language("JA").unwrap(), "Japanese");
    }

    #[test]
    fn unknown_rejected() {
        let err = normalize_language("Klingon").unwrap_err();
        assert!(err.contains("Unsupported language"));
        assert!(err.contains("English"));
    }
}

#[cfg(test)]
mod signin_tests {
    use super::*;
    use std::path::Path;

    /// A config pointed at a throwaway folder, never at a real data root.
    pub(crate) fn test_cfg(root: &Path) -> AppConfig {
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
            latentsync_dir: root.join("halo"),
            aligner_dir: root.join("aligner"),
            envs_dir: root.join("envs"),
            latentsync_python: root.join("ls_py.exe"),
            aligner_python: root.join("align_py.exe"),
            ui_dir: root.join("ui"),
        }
    }

    pub(crate) fn state() -> AppState {
        let root =
            std::env::temp_dir().join(format!("civicavatar_p3_signin_{}", Uuid::new_v4().simple()));
        let cfg = test_cfg(&root);
        fs::create_dir_all(cfg.db_path.parent().unwrap()).unwrap();
        let store = JobStore::new(cfg.db_path.clone()).unwrap();
        let worker = GpuWorker::new(cfg.clone(), store.clone());
        let updates = update::UpdateChecker::from_env();
        AppState {
            cfg,
            store,
            worker,
            updates,
            setup: std::sync::Arc::new(setup::SetupState::new()),
        }
    }

    #[tokio::test]
    async fn removed_engines_return_404_on_test() {
        let st = state();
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
            let (status, body) = test_engine(State(st.clone()), AxumPath(id.to_string())).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{id}");
            assert_eq!(body.0["ok"], json!(false), "{id}");
        }
    }

    #[tokio::test]
    async fn background_file_serves_and_rejects_bad_names() {
        // The static upload route and the :file route must coexist.
        let _ = Router::new()
            .route("/api/backgrounds/upload", post(upload_background))
            .route("/api/backgrounds/:file", get(get_background));

        let st = state();
        fs::create_dir_all(&st.cfg.backgrounds_dir).unwrap();
        fs::write(
            st.cfg.backgrounds_dir.join("Studio_Civic_Hall.jpg"),
            b"jpegbytes",
        )
        .unwrap();

        let ok = get_background(
            State(st.clone()),
            AxumPath("Studio_Civic_Hall.jpg".to_string()),
            get_request("/api/backgrounds/Studio_Civic_Hall.jpg"),
        )
        .await;
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(
            ok.headers()[axum::http::header::CONTENT_TYPE],
            "image/jpeg"
        );

        let missing = get_background(
            State(st.clone()),
            AxumPath("nope.jpg".to_string()),
            get_request("/api/backgrounds/nope.jpg"),
        )
        .await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);

        for bad in ["..", "../secret.png", "a/b", ""] {
            let resp = get_background(
                State(st.clone()),
                AxumPath(bad.to_string()),
                get_request("/api/backgrounds/x"),
            )
            .await;
            assert!(
                resp.status() == StatusCode::BAD_REQUEST || resp.status() == StatusCode::NOT_FOUND,
                "{bad} gave {}",
                resp.status()
            );
        }
    }

    #[tokio::test]
    async fn empty_translate_text_is_400() {
        let st = state();
        let (status, body) = translate_script(
            State(st),
            Json(script::TranslateRequest {
                text: "  ".into(),
                language: "Spanish".into(),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body.contains("no text to translate"), "{body}");
    }

    #[tokio::test]
    async fn signins_lists_the_five_cloud_writers() {
        let rows = cli_writers::signins().await;
        let ids: Vec<&str> = rows.iter().map(|r| r.engine).collect();
        assert_eq!(
            ids,
            vec![
                "writer.ollama-cloud",
                "writer.claude-code",
                "writer.codex",
                "writer.gemini-cli",
                "writer.antigravity",
            ]
        );
        for row in &rows {
            assert!(
                !row.signin_command.is_empty(),
                "{} has no command",
                row.engine
            );
            assert!(!row.detail.is_empty(), "{} has no detail", row.engine);
        }
        for row in rows.iter().filter(|r| r.engine != "writer.ollama-cloud") {
            // We never run the programs to check the sign-in.
            assert_eq!(row.signed_in, None, "{}", row.engine);
        }
    }
    pub(crate) fn test_job(id: &str, captions: i64) -> Job {
        Job {
            id: id.to_string(),
            title: "Twin test".to_string(),
            profile_id: "test-presenter-current".to_string(),
            script_text: "Buenas noches.".to_string(),
            pace: 0.94,
            level_audio: 1,
            trim_breaths: 1,
            audio_only: 0,
            model_type: "pro".to_string(),
            language: "Spanish".to_string(),
            aspect_ratio: "16:9".to_string(),
            bg_mode: "real_room".to_string(),
            layout: "center".to_string(),
            mode: "twin".to_string(),
            captions,
            status: "SUCCEEDED".to_string(),
            stage: "Twin video ready".to_string(),
            progress_pct: 100.0,
            chunk_current: 0,
            chunk_total: 0,
            output_mp4: None,
            output_wav: None,
            partial_mkv: None,
            duration_sec: None,
            peak_vram_gib: None,
            error_msg: None,
            log_path: None,
            created_at: 1.0,
            updated_at: 1.0,
        }
    }

    fn get_request(uri: &str) -> Request {
        Request::builder()
            .uri(uri)
            .body(axum::body::Body::empty())
            .unwrap()
    }

    #[test]
    fn job_request_parses_mode_and_captions_and_accepts_text_alias() {
        let req: CreateJobRequest =
            serde_json::from_str(r#"{"text":"Buenas noches.","mode":"twin","language":"Spanish","captions":true}"#)
                .unwrap();
        assert_eq!(req.script_text, "Buenas noches.");
        assert_eq!(req.mode.as_deref(), Some("twin"));
        assert_eq!(req.captions, Some(true));

        let plain: CreateJobRequest = serde_json::from_str(r#"{"script_text":"Hello."}"#).unwrap();
        assert!(plain.mode.is_none());
        assert!(plain.captions.is_none());
    }

    #[test]
    fn mode_and_caption_defaults_follow_the_contract() {
        assert_eq!(resolve_mode(None).unwrap(), "photo");
        assert_eq!(resolve_mode(Some("photo")).unwrap(), "photo");
        assert_eq!(resolve_mode(Some("twin")).unwrap(), "twin");
        assert!(resolve_mode(Some("video")).is_err());

        assert!(resolve_captions("twin", None));
        assert!(!resolve_captions("photo", None));
        assert!(!resolve_captions("twin", Some(false)));
        assert!(resolve_captions("photo", Some(true)));
    }

    /// A tiny real 16 kHz mono PCM WAV so ffprobe can read a duration.
    fn tiny_wav(seconds: f32) -> Vec<u8> {
        let sr: u32 = 16_000;
        let samples = (seconds * sr as f32) as u32;
        let data_len = samples * 2;
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36 + data_len).to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes()); // PCM
        v.extend_from_slice(&1u16.to_le_bytes()); // mono
        v.extend_from_slice(&sr.to_le_bytes());
        v.extend_from_slice(&(sr * 2).to_le_bytes());
        v.extend_from_slice(&2u16.to_le_bytes());
        v.extend_from_slice(&16u16.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&data_len.to_le_bytes());
        v.extend(std::iter::repeat(0u8).take(data_len as usize));
        v
    }

    fn multipart_body(boundary: &str, filename: &str, data: &[u8]) -> Vec<u8> {
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: audio/wav\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        body
    }

    /// Upload route only: no worker is spawned, so the job stays QUEUED
    /// (the fake runner is simply "nothing dequeues it").
    #[tokio::test]
    async fn voice_sample_upload_stores_the_sample_and_queues_a_voice_job() {
        use axum::body::Body;
        use tower::ServiceExt;

        let st = state();
        let pdir = st.cfg.profiles_dir.join("test-presenter");
        fs::create_dir_all(&pdir).unwrap();
        let router = Router::new()
            .route(
                "/api/profiles/:profile_id/voice-sample",
                post(upload_voice_sample),
            )
            .with_state(st.clone());

        let boundary = "CA_BOUNDARY";
        let req = Request::builder()
            .method("POST")
            .uri("/api/profiles/test-presenter/voice-sample")
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(multipart_body(
                boundary,
                "sample.wav",
                &tiny_wav(1.2),
            )))
            .unwrap();
        let resp = router.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        assert!(pdir.join("voice_sample_long.wav").is_file());
        let jobs = st.store.list(10).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].mode, "voice");
        assert_eq!(jobs[0].status, "QUEUED");
        assert_eq!(jobs[0].stage, "Finding your best voice clip");
        assert_eq!(jobs[0].profile_id, "test-presenter");
    }

    #[tokio::test]
    async fn profiles_report_the_picked_voice_refs() {
        let st = state();
        let pdir = st.cfg.profiles_dir.join("test-presenter");
        fs::create_dir_all(&pdir).unwrap();
        fs::write(pdir.join("voice_ref_best.wav"), b"x").unwrap();
        fs::write(pdir.join("voice_ref_calm.wav"), b"x").unwrap();
        let profiles = list_profiles(State(st)).await;
        let presenter = profiles.0.iter().find(|p| p.id == "test-presenter").unwrap();
        assert_eq!(presenter.voice_refs, vec!["best", "calm"]);
    }

    #[test]
    fn presenter_ids_lists_profile_folders_only() {
        let root = std::env::temp_dir().join(format!(
            "civicavatar_presenters_{}",
            Uuid::new_v4().simple()
        ));
        let cfg = test_cfg(&root);
        fs::create_dir_all(cfg.profiles_dir.join("test-presenter")).unwrap();
        fs::create_dir_all(cfg.profiles_dir.join("second")).unwrap();
        fs::write(cfg.profiles_dir.join("display_name.txt"), "not a folder").unwrap();
        assert_eq!(
            presenter_ids(&cfg),
            vec!["second".to_string(), "test-presenter".to_string()]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn voice_ref_name_prefers_best_and_falls_back_to_calm() {
        let base = std::env::temp_dir().join(format!("ca-voiceref-{}", Uuid::new_v4()));
        fs::create_dir_all(&base).unwrap();

        // A profile that ran a pick has a best clip; it wins.
        fs::write(base.join("voice_ref_best.wav"), b"x").unwrap();
        fs::write(base.join("voice_ref_calm.wav"), b"x").unwrap();
        assert_eq!(voice_ref_name(&base), "best");

        // An older profile without a best clip keeps using calm.
        fs::remove_file(base.join("voice_ref_best.wav")).unwrap();
        assert_eq!(voice_ref_name(&base), "calm");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn audio_extension_is_sanitized() {
        assert_eq!(audio_extension("take.MP3"), "mp3");
        assert_eq!(audio_extension("no-extension"), "wav");
        assert_eq!(audio_extension("evil.exe"), "wav");
        assert_eq!(audio_extension("../../x.wav"), "wav");
    }

    #[tokio::test]
    async fn captions_endpoints_are_404_then_200() {
        let st = state();
        // Missing job.
        let resp = job_captions_srt(
            State(st.clone()),
            AxumPath("nope".to_string()),
            get_request("/api/jobs/nope/captions.srt"),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        // Job with no captions.
        st.store.create(&test_job("twin-nocap", 0)).unwrap();
        let resp = job_captions_srt(
            State(st.clone()),
            AxumPath("twin-nocap".to_string()),
            get_request("/api/jobs/twin-nocap/captions.srt"),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        // Job with a real caption file.
        std::fs::create_dir_all(&st.cfg.outputs_dir).unwrap();
        std::fs::write(st.cfg.outputs_dir.join("twin-cap.srt"), "1
00:00:00,000 --> 00:00:01,000
Hola
").unwrap();
        std::fs::write(st.cfg.outputs_dir.join("twin-cap.vtt"), "WEBVTT

00:00:00.000 --> 00:00:01.000
Hola
").unwrap();
        st.store.create(&test_job("twin-cap", 1)).unwrap();
        let resp = job_captions_srt(
            State(st.clone()),
            AxumPath("twin-cap".to_string()),
            get_request("/api/jobs/twin-cap/captions.srt"),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = job_captions_vtt(
            State(st),
            AxumPath("twin-cap".to_string()),
            get_request("/api/jobs/twin-cap/captions.vtt"),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
    }
}

#[cfg(test)]
mod guard_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{header, Request};
    use tower::ServiceExt;

    const PORT: u16 = 8799;

    fn guard(extra: &[&str]) -> guard::GuardConfig {
        guard::GuardConfig {
            port: PORT,
            extra_origins: extra.iter().map(|s| s.to_ascii_lowercase()).collect(),
        }
    }

    /// A throwaway data root with the presenter folder the upload route needs.
    fn profiles_state() -> (AppState, PathBuf) {
        let st = super::signin_tests::state();
        let pdir = st.cfg.profiles_dir.join("test-presenter");
        fs::create_dir_all(&pdir).unwrap();
        (st, pdir)
    }

    fn guarded_app(st: AppState, cfg: guard::GuardConfig) -> Router {
        Router::new()
            .route("/api/profiles/:profile_id/footage", post(upload_footage))
            .route("/api/profiles/:profile_id/portrait", get(get_portrait))
            .route_layer(middleware::from_fn_with_state(cfg, guard::api_guard))
            .with_state(st)
    }

    /// A multipart upload of a tiny (<1 KB) file, which the handler refuses
    /// with 400 — so a 200/400 means the guard let it through and no file was
    /// written; a 403 means the guard stopped it.
    fn upload_request(origin: Option<&str>, host: &str, fetch_site: Option<&str>) -> Request<Body> {
        let body = "--X\r\nContent-Disposition: form-data; name=\"file\"; filename=\"small.mp4\"\r\nContent-Type: video/mp4\r\n\r\nsmall\r\n--X--\r\n";
        let mut b = Request::builder()
            .method("POST")
            .uri("/api/profiles/test-presenter/footage")
            .header(header::HOST, host)
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=X");
        if let Some(o) = origin {
            b = b.header(header::ORIGIN, o);
        }
        if let Some(site) = fetch_site {
            b = b.header("sec-fetch-site", site);
        }
        b.body(Body::from(body)).unwrap()
    }

    async fn send(app: &Router, req: Request<Body>) -> (StatusCode, serde_json::Value) {
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }

    const HOST: &str = "127.0.0.1:8799";

    #[tokio::test]
    async fn evil_origin_upload_is_refused_and_writes_nothing() {
        let (st, pdir) = profiles_state();
        let app = guarded_app(st, guard(&[]));
        let (status, body) = send(
            &app,
            upload_request(Some("http://evil.example"), HOST, None),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(
            body["error"].as_str().unwrap_or("").contains("another website"),
            "{body}"
        );
        assert!(!pdir.join("twin_footage.mp4").exists(), "file was written");
    }

    #[tokio::test]
    async fn allowed_origin_passes_the_guard() {
        let (st, pdir) = profiles_state();
        let app = guarded_app(st, guard(&[]));
        for origin in [
            "http://127.0.0.1:8799",
            "http://localhost:8799",
            "http://[::1]:8799",
        ] {
            let (status, _) = send(&app, upload_request(Some(origin), HOST, None)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{origin}");
        }
        assert!(!pdir.join("twin_footage.mp4").exists(), "file was written");
    }

    #[tokio::test]
    async fn no_origin_from_curl_passes() {
        let (st, pdir) = profiles_state();
        let app = guarded_app(st, guard(&[]));
        let (status, _) = send(&app, upload_request(None, HOST, None)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!pdir.join("twin_footage.mp4").exists(), "file was written");
    }

    #[tokio::test]
    async fn null_origin_is_refused() {
        let (st, pdir) = profiles_state();
        let app = guarded_app(st, guard(&[]));
        let (status, body) = send(&app, upload_request(Some("null"), HOST, None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body["error"].is_string(), "{body}");
        assert!(!pdir.join("twin_footage.mp4").exists(), "file was written");
    }

    #[tokio::test]
    async fn foreign_host_is_refused() {
        let (st, pdir) = profiles_state();
        let app = guarded_app(st, guard(&[]));
        let (status, body) = send(
            &app,
            upload_request(None, "evil.test:8799", None),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(
            body["error"].as_str().unwrap_or("").contains("127.0.0.1:8799"),
            "{body}"
        );
        assert!(!pdir.join("twin_footage.mp4").exists(), "file was written");
    }

    #[tokio::test]
    async fn cross_site_fetch_is_refused_but_same_origin_passes() {
        let (st, _) = profiles_state();
        let app = guarded_app(st, guard(&[]));

        let cross = Request::builder()
            .uri("/api/profiles/test-presenter/portrait")
            .header(header::HOST, HOST)
            .header("sec-fetch-site", "cross-site")
            .body(Body::empty())
            .unwrap();
        let (status, body) = send(&app, cross).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(
            body["error"].as_str().unwrap_or("").contains("another website"),
            "{body}"
        );

        // Same-origin page: the guard lets it through; the file is missing (404).
        let same = Request::builder()
            .uri("/api/profiles/test-presenter/portrait")
            .header(header::HOST, HOST)
            .header("sec-fetch-site", "same-origin")
            .body(Body::empty())
            .unwrap();
        let (status, _) = send(&app, same).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn env_allow_list_is_used() {
        std::env::set_var(
            guard::ALLOWED_ORIGINS_ENV,
            " http://localhost:5173 , https://example.test/ ",
        );
        let cfg = guard::GuardConfig::from_env(PORT);
        std::env::remove_var(guard::ALLOWED_ORIGINS_ENV);

        assert!(cfg.origin_allowed("http://localhost:5173"));
        assert!(cfg.origin_allowed("https://example.test"));
        assert!(!cfg.origin_allowed("http://localhost:5174"));
        assert!(cfg.origin_allowed("http://127.0.0.1:8799"));
        assert!(!cfg.origin_allowed("http://evil.example"));
    }
}

#[cfg(test)]
mod job_status_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    fn app(st: AppState) -> Router {
        Router::new()
            .route("/api/jobs/:id", get(get_job))
            .with_state(st)
    }

    async fn fetch(app: &Router, uri: &str) -> (StatusCode, serde_json::Value) {
        let req = Request::builder().uri(uri).body(Body::empty()).unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }

    #[tokio::test]
    async fn known_job_is_one_item_of_the_list() {
        let st = super::signin_tests::state();
        st.store
            .create(&super::signin_tests::test_job("guard-job-1", 0))
            .unwrap();

        let (status, body) = fetch(&app(st.clone()), "/api/jobs/guard-job-1").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["id"], json!("guard-job-1"));
        assert_eq!(body["status"], json!("SUCCEEDED"));
        assert!(body["script_text"].is_string());
        assert!(body["progress_pct"].is_number());

        // One extra field: the local output paths.
        assert!(body["outputs"].is_object());
        let mut expected = body.clone();
        expected.as_object_mut().unwrap().remove("outputs");
        let listed = get_jobs(State(st)).await.unwrap();
        assert_eq!(listed.0.len(), 1);
        assert_eq!(serde_json::to_value(&listed.0[0]).unwrap(), expected);
    }

    #[tokio::test]
    async fn job_outputs_lists_the_files_that_exist() {
        let st = super::signin_tests::state();
        fs::create_dir_all(&st.cfg.outputs_dir).unwrap();
        let video = st.cfg.outputs_dir.join("outputs-job.mp4");
        let srt = st.cfg.outputs_dir.join("outputs-job.srt");
        fs::write(&video, b"mp4").unwrap();
        fs::write(&srt, b"1").unwrap();

        let mut job = super::signin_tests::test_job("outputs-job", 1);
        job.output_mp4 = Some(video.to_string_lossy().to_string());
        st.store.create(&job).unwrap();

        let (status, body) = fetch(&app(st.clone()), "/api/jobs/outputs-job").await;
        assert_eq!(status, StatusCode::OK);
        let outputs = &body["outputs"];
        assert_eq!(
            outputs["video"],
            json!(std::path::absolute(&video).unwrap().to_string_lossy())
        );
        assert_eq!(
            outputs["captions_srt"],
            json!(std::path::absolute(&srt).unwrap().to_string_lossy())
        );
        assert!(outputs.get("captions_vtt").is_none(), "{outputs}");
    }

    #[tokio::test]
    async fn unknown_job_is_404_with_an_error() {
        let st = super::signin_tests::state();
        let (status, body) = fetch(&app(st), "/api/jobs/no-such-job").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(
            body["error"].as_str().unwrap_or("").contains("no-such-job"),
            "{body}"
        );
    }
}

#[cfg(test)]
mod update_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    const GOOD: &str = r#"{"tag_name":"v9.9.9","html_url":"https://github.com/x/y/releases/tag/v9.9.9"}"#;

    fn test_state(update_url: &str) -> AppState {
        let root = std::env::temp_dir().join(format!("ca_p5_update_{}", Uuid::new_v4().simple()));
        let cfg = signin_tests::test_cfg(&root);
        fs::create_dir_all(cfg.db_path.parent().unwrap()).unwrap();
        let store = JobStore::new(cfg.db_path.clone()).unwrap();
        let worker = GpuWorker::new(cfg.clone(), store.clone());
        AppState {
            cfg,
            store,
            worker,
            updates: update::UpdateChecker::new(update_url),
            setup: std::sync::Arc::new(setup::SetupState::new()),
        }
    }

    /// A local stub standing in for the release JSON. Counts every hit.
    async fn stub(status: StatusCode, body: &'static str) -> (String, Arc<AtomicUsize>) {
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = hits.clone();
        let app = Router::new().route(
            "/latest.json",
            get(move || {
                let counter = counter.clone();
                async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    (status, body)
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}/latest.json"), hits)
    }

    fn enable(st: &AppState, on: bool) {
        st.store
            .set_setting("update_check", if on { "1" } else { "0" })
            .unwrap();
    }

    async fn check(st: &AppState, force: bool) -> serde_json::Value {
        let q = UpdateQuery {
            force: force.then(|| "1".to_string()),
        };
        get_update(State(st.clone()), Query(q)).await.0
    }

    #[test]
    fn version_compare_numbers_not_strings() {
        assert!(update::is_newer("0.9.0", "0.10.0"));
        assert!(!update::is_newer("0.10.0", "0.9.0"));
        assert!(update::is_newer("1.9.9", "2.0"));
        assert!(!update::is_newer("1.0.0", "v1.0.0"));
        assert!(!update::is_newer("1.2.3", "1.2.2"));
        assert!(!update::is_newer("1.2.3", "1.2.3"));
    }

    #[test]
    fn version_compare_prerelease_is_older() {
        assert!(update::is_newer("1.0.0-rc.1", "1.0.0"));
        assert!(!update::is_newer("1.0.0", "1.0.0-rc.1"));
        assert!(update::is_newer("1.0.0-rc.1", "1.0.0-rc.2"));
        assert!(!update::is_newer("1.0.0-rc.2", "1.0.0-rc.1"));
        // Build metadata is ignored.
        assert!(!update::is_newer("1.2.3+abc", "1.2.3"));
    }

    #[tokio::test]
    async fn off_makes_no_network_call() {
        let (url, hits) = stub(StatusCode::OK, GOOD).await;
        let st = test_state(&url);
        let body = check(&st, false).await;
        assert_eq!(body["enabled"], json!(false));
        assert_eq!(body["current"], json!(env!("CARGO_PKG_VERSION")));
        assert!(body.get("latest").is_none(), "{body}");
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn on_reports_the_newer_release() {
        let (url, hits) = stub(StatusCode::OK, GOOD).await;
        let st = test_state(&url);
        enable(&st, true);
        let body = check(&st, false).await;
        assert_eq!(body["enabled"], json!(true));
        assert_eq!(body["latest"], json!("v9.9.9"));
        assert_eq!(body["newer"], json!(true));
        assert_eq!(
            body["url"],
            json!("https://github.com/x/y/releases/tag/v9.9.9")
        );
        assert_eq!(body["error"], json!(null));
        assert!(body["checked_at"].as_str().unwrap_or("").contains('T'));
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn stub_404_is_a_plain_error_not_newer() {
        let (url, _hits) = stub(StatusCode::NOT_FOUND, r#"{"message":"Not Found"}"#).await;
        let st = test_state(&url);
        enable(&st, true);
        let body = check(&st, false).await;
        assert_eq!(body["enabled"], json!(true));
        assert_eq!(body["newer"], json!(false));
        let err = body["error"].as_str().unwrap_or("");
        assert!(err.contains("404"), "{body}");
        assert!(err.contains("private"), "{body}");
    }

    #[tokio::test]
    async fn non_github_url_is_dropped() {
        let (url, _hits) = stub(
            StatusCode::OK,
            r#"{"tag_name":"v9.9.9","html_url":"http://evil.test/x"}"#,
        )
        .await;
        let st = test_state(&url);
        enable(&st, true);
        let body = check(&st, false).await;
        assert_eq!(body["newer"], json!(true));
        assert!(body.get("url").is_none(), "{body}");
    }

    #[tokio::test]
    async fn cache_one_call_per_day_and_force_rechecks() {
        let (url, hits) = stub(StatusCode::OK, GOOD).await;
        let st = test_state(&url);
        enable(&st, true);
        let _ = check(&st, false).await;
        let _ = check(&st, false).await;
        assert_eq!(hits.load(Ordering::SeqCst), 1, "second call came from the cache");
        let _ = check(&st, true).await;
        assert_eq!(hits.load(Ordering::SeqCst), 2, "force bypasses the cache");
    }

    #[tokio::test]
    async fn settings_get_and_put() {
        let st = test_state("http://127.0.0.1:1/never");
        assert_eq!(get_settings(State(st.clone())).await.0["update_check"], json!(false));

        let saved = put_settings(
            State(st.clone()),
            Json(SettingsRequest { update_check: true }),
        )
        .await
        .0;
        assert_eq!(saved["update_check"], json!(true));
        assert_eq!(get_settings(State(st.clone())).await.0["update_check"], json!(true));

        let saved = put_settings(
            State(st.clone()),
            Json(SettingsRequest { update_check: false }),
        )
        .await
        .0;
        assert_eq!(saved["update_check"], json!(false));
    }

    #[tokio::test]
    async fn health_reports_the_crate_version() {
        let st = test_state("http://127.0.0.1:1/never");
        let body = health(State(st)).await.0;
        assert_eq!(body["version"], json!(env!("CARGO_PKG_VERSION")));
    }

    #[tokio::test]
    async fn health_local_only_flips_with_the_setting() {
        let st = test_state("http://127.0.0.1:1/never");

        let body = health(State(st.clone())).await.0;
        assert_eq!(body["local_only"], json!(true));
        assert_eq!(body["update_check"], json!(false));
        assert_eq!(body["version"], json!(env!("CARGO_PKG_VERSION")));

        enable(&st, true);
        let body = health(State(st.clone())).await.0;
        assert_eq!(body["local_only"], json!(false));
        assert_eq!(body["update_check"], json!(true));
    }
}

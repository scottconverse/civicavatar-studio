use crate::config::{self, AppConfig};
use serde_json::{json, Value};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub fn verify_mp4(mp4_path: &Path) -> Result<f64, String> {
    let meta = fs::metadata(mp4_path).map_err(|_| "Output MP4 missing.".to_string())?;
    if meta.len() < 10_000 {
        return Err("Output MP4 too small.".to_string());
    }
    let out = Command::new(config::ffprobe_exe())
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration:stream=codec_type,codec_name,width,height",
            "-of",
            "json",
            mp4_path.to_str().unwrap(),
        ])
        .output()
        .map_err(|e| format!("ffprobe spawn: {e}"))?;
    let v: Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("ffprobe json: {e}"))?;
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let has_v = streams.iter().any(|s| s["codec_type"] == "video");
    let has_a = streams.iter().any(|s| s["codec_type"] == "audio");
    let dur: f64 = v["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.0);
    if !has_v || !has_a || dur <= 0.5 {
        return Err(format!(
            "Invalid MP4 streams: video={has_v}, audio={has_a}, dur={dur}"
        ));
    }
    Ok(dur)
}

/// Replace the MP4's audio track with the 24 kHz master WAV, keeping the video stream untouched.
/// Returns the duration reported by ffprobe for the replaced file.
pub fn replace_audio(mp4_path: &Path, wav_path: &Path) -> Result<f64, String> {
    if !wav_path.exists() {
        return Err(format!("24 kHz master WAV missing: {}", wav_path.display()));
    }
    let tmp = mp4_path.with_extension("audio.mp4");
    let status = Command::new(config::ffmpeg_exe())
        .args([
            "-y",
            "-i",
            mp4_path.to_str().unwrap(),
            "-i",
            wav_path.to_str().unwrap(),
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-c:v",
            "copy",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-ar",
            "24000",
            "-shortest",
            "-movflags",
            "+faststart",
            tmp.to_str().unwrap(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("ffmpeg replace_audio spawn: {e}"))?;
    if !status.success() {
        let _ = fs::remove_file(&tmp);
        return Err(format!("ffmpeg replace_audio failed ({:?})", status.code()));
    }
    fs::rename(&tmp, mp4_path).map_err(|e| format!("replace mp4 with 24 kHz audio: {e}"))?;
    verify_mp4(mp4_path)
}

struct WarmProcess {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

#[derive(Clone)]
pub struct WarmFlashHeadRunner {
    cfg: AppConfig,
    proc: Arc<Mutex<Option<WarmProcess>>>,
}

impl WarmFlashHeadRunner {
    pub fn new(cfg: AppConfig) -> Self {
        Self {
            cfg,
            proc: Arc::new(Mutex::new(None)),
        }
    }

    pub fn kill_warm(&self) {
        if let Ok(mut guard) = self.proc.lock() {
            if let Some(mut wp) = guard.take() {
                let _ = wp.child.kill();
                let _ = wp.child.wait();
            }
        }
    }

    pub fn worker_stderr_path(&self) -> std::path::PathBuf {
        self.cfg.logs_dir.join("flashhead_worker_stderr.log")
    }

    /// Append the last `n` lines of the warm worker's stderr file to the job log.
    fn log_worker_stderr_tail(&self, log_fn: &dyn Fn(&str), n: usize) {
        let path = self.worker_stderr_path();
        let Ok(mut f) = File::open(&path) else { return };
        let mut buf = Vec::new();
        const MAX: u64 = 64 * 1024;
        if let Ok(meta) = f.metadata() {
            let len = meta.len();
            if len > MAX {
                let _ = f.seek(SeekFrom::Start(len - MAX));
            }
        }
        if f.read_to_end(&mut buf).is_err() {
            return;
        }
        let text = String::from_utf8_lossy(&buf);
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        if lines.is_empty() {
            return;
        }
        log_fn("--- FlashHead worker stderr (last 30 lines) ---");
        let start = lines.len().saturating_sub(n);
        for l in &lines[start..] {
            log_fn(l);
        }
        log_fn("--- end worker stderr ---");
    }

    fn ensure_spawned(&self, guard: &mut Option<WarmProcess>, log_fn: &dyn Fn(&str)) -> Result<(), String> {
        let alive = match guard.as_mut() {
            Some(wp) => matches!(wp.child.try_wait(), Ok(None)),
            None => false,
        };
        if alive {
            return Ok(());
        }
        *guard = None;

        log_fn("Starting persistent SoulX-FlashHead GPU worker...");
        let _ = fs::create_dir_all(&self.cfg.logs_dir);
        let stderr_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.worker_stderr_path())
            .map_err(|e| format!("open worker stderr log: {e}"))?;
        let mut child = Command::new(&self.cfg.flashhead_python)
            .current_dir(&self.cfg.flashhead_repo)
            .arg("-u")
            .arg(&self.cfg.flashhead_warm_worker)
            .env("HIP_VISIBLE_DEVICES", "0")
            .env("TORCH_ROCM_AOTRITON_ENABLE_EXPERIMENTAL", "1")
            .env("CIVICAVATAR_CKPT_DIR", &self.cfg.flashhead_ckpt_dir)
            .env("CIVICAVATAR_WAV2VEC_DIR", &self.cfg.wav2vec_dir)
            .env_remove("PYTORCH_TUNABLEOP_ENABLED")
            .env_remove("PYTORCH_TUNABLEOP_TUNING")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(stderr_file))
            .spawn()
            .map_err(|e| format!("spawn warm flashhead worker: {e}"))?;

        let stdin = child.stdin.take().ok_or("missing stdin")?;
        let mut stdout = BufReader::new(child.stdout.take().ok_or("missing stdout")?);

        let mut line = String::new();
        if let Err(e) = stdout.read_line(&mut line) {
            let _ = child.kill();
            self.log_worker_stderr_tail(log_fn, 30);
            return Err(format!("worker startup read: {e}"));
        }
        if !line.contains("worker_started") {
            let _ = child.kill();
            self.log_worker_stderr_tail(log_fn, 30);
            return Err(format!("Unexpected worker startup line: {}", line.trim()));
        }
        *guard = Some(WarmProcess {
            child,
            stdin,
            stdout,
        });
        Ok(())
    }

    pub fn render(
        &self,
        model_type: &str,
        portrait_path: &Path,
        audio_16k_path: &Path,
        output_mp4: &Path,
        cancel: &Arc<AtomicBool>,
        log_fn: &(dyn Fn(&str) + Send + Sync),
        stage_fn: &(dyn Fn(&str, f64) + Send + Sync),
        progress_fn: &(dyn Fn(i64, i64, Option<f64>) + Send + Sync),
    ) -> Result<(f64, Option<f64>), String> {
        if let Some(parent) = output_mp4.parent() {
            let _ = fs::create_dir_all(parent);
        }

        let mut guard = self.proc.lock().unwrap();
        self.ensure_spawned(&mut guard, log_fn)?;

        let req = json!({
            "cmd": "render",
            "model_type": model_type,
            "cond_image": portrait_path.to_str().unwrap(),
            "audio_path": audio_16k_path.to_str().unwrap(),
            "save_file": output_mp4.to_str().unwrap(),
            "audio_encode_mode": "once"
        });

        {
            let wp = guard.as_mut().unwrap();
            writeln!(wp.stdin, "{req}").map_err(|e| format!("worker write: {e}"))?;
            wp.stdin.flush().map_err(|e| format!("worker flush: {e}"))?;
        }

        // Background ticker thread to update live elapsed time during model load
        let loading_flag = Arc::new(AtomicBool::new(false));
        let loading_done = Arc::new(AtomicBool::new(false));
        let mut peak_vram: Option<f64> = None;

        let mut line = String::new();
        loop {
            if cancel.load(Ordering::Relaxed) {
                loading_done.store(true, Ordering::Relaxed);
                log_fn("Cancellation requested. Terminating FlashHead worker...");
                if let Some(mut wp) = guard.take() {
                    let _ = wp.child.kill();
                    let _ = wp.child.wait();
                }
                return Err("Cancelled by user.".to_string());
            }

            line.clear();
            let n = {
                let wp = guard.as_mut().unwrap();
                match wp.stdout.read_line(&mut line) {
                    Ok(n) => n,
                    Err(e) => {
                        self.log_worker_stderr_tail(log_fn, 30);
                        return Err(format!("worker read: {e}"));
                    }
                }
            };
            if n == 0 {
                loading_done.store(true, Ordering::Relaxed);
                *guard = None;
                self.log_worker_stderr_tail(log_fn, 30);
                return Err("FlashHead worker exited unexpectedly.".to_string());
            }

            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(ev) = serde_json::from_str::<Value>(trimmed) else {
                log_fn(trimmed);
                continue;
            };

            match ev["event"].as_str().unwrap_or("") {
                "loading" => {
                    let mt = ev["model_type"].as_str().unwrap_or(model_type).to_uppercase();
                    log_fn(&format!(
                        "Loading SoulX-FlashHead {mt} weights into Radeon 8060S (only happens once)..."
                    ));
                    stage_fn(
                        &format!("Loading {mt} model into GPU (about 1 to 4 minutes the first time)..."),
                        28.0,
                    );
                    if !loading_flag.swap(true, Ordering::Relaxed) {
                        // Note: we avoid borrowing stage_fn across threads; client UI also ticks live elapsed time!
                        let _t0 = Instant::now();
                        let _ = Duration::from_secs(1);
                    }
                }
                "ready" => {
                    loading_done.store(true, Ordering::Relaxed);
                    let warm = ev["warm"].as_bool().unwrap_or(false);
                    let mt = ev["model_type"].as_str().unwrap_or(model_type).to_uppercase();
                    if warm {
                        log_fn(&format!("SoulX-FlashHead {mt} already WARM in GPU memory! Starting immediately."));
                    } else {
                        log_fn(&format!("SoulX-FlashHead {mt} loaded and ready on Radeon 8060S."));
                    }
                    stage_fn(&format!("Rendering with {mt} model..."), 30.0);
                }
                "chunk" => {
                    let cur = ev["current"].as_i64().unwrap_or(0);
                    let tot = ev["total"].as_i64().unwrap_or(1);
                    let vram = ev["vram"].as_f64();
                    let sec = ev["sec"].as_f64().unwrap_or(0.0);
                    if let Some(v) = vram {
                        peak_vram = Some(peak_vram.map_or(v, |p| p.max(v)));
                    }
                    log_fn(&format!(
                        "Chunk {cur}/{tot} done in {sec:.2}s (Peak VRAM: {:.2} GiB)",
                        peak_vram.unwrap_or(0.0)
                    ));
                    progress_fn(cur, tot, peak_vram);
                }
                "done" => {
                    loading_done.store(true, Ordering::Relaxed);
                    break;
                }
                "error" => {
                    loading_done.store(true, Ordering::Relaxed);
                    let msg = ev["message"].as_str().unwrap_or("Unknown worker error").to_string();
                    self.log_worker_stderr_tail(log_fn, 30);
                    return Err(msg);
                }
                _ => {}
            }
        }

        let dur = verify_mp4(output_mp4)?;
        log_fn(&format!(
            "Verified MP4: {} ({dur:.2}s, H.264 + AAC).",
            output_mp4.file_name().unwrap_or_default().to_string_lossy()
        ));
        Ok((dur, peak_vram))
    }
}

/// Composite native 512x512 avatar into 16:9 (1920x1080) or 9:16 (1080x1920) broadcast frame.
/// - `bg_mode == "real_room"`: seamless feathered blend into `portrait_16x9.png` (~1s).
/// - `studio_news`, `studio_dark`, `blur_room`, or `custom:<filename>`: 100% local GPU person
///   cutout via RobustVideoMatting (RVM) on Radeon 8060S + custom image/slide/video or studio backdrop.
/// Build the ffmpeg `geq` luminance expression that feathers every square edge
/// not touching the frame border. ffmpeg's `min()` takes exactly two arguments,
/// so the terms are folded into nested pairs.
fn feather_expr(cx: i32, cy: i32, csize: i32, bg_w: i32, bg_h: i32) -> String {
    let mut terms: Vec<&str> = Vec::new();
    if cx > 0 {
        terms.push("X/96");
    }
    if cx + csize < bg_w {
        terms.push("(W-1-X)/96");
    }
    if cy > 0 {
        terms.push("Y/48");
    }
    if cy + csize < bg_h {
        terms.push("(H-1-Y)/48");
    }
    if terms.is_empty() {
        return "255".to_string();
    }
    let mut fold = terms[0].to_string();
    for t in &terms[1..] {
        fold = format!("min({fold},{t})");
    }
    format!("255*min(1,{fold})")
}

/// Read the face square `{x, y, size}` from `portrait_16x9.json`, defaulting to
/// the centered 1080 square at (420, 0).
fn read_square_meta(profile_dir: &Path) -> (i32, i32, i32) {
    let (mut cx, mut cy, mut csize) = (420i32, 0i32, 1080i32);
    if let Ok(raw) = fs::read_to_string(profile_dir.join("portrait_16x9.json")) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
            cx = v["x"].as_i64().unwrap_or(420) as i32;
            cy = v["y"].as_i64().unwrap_or(0) as i32;
            csize = v["size"].as_i64().unwrap_or(1080) as i32;
        }
    }
    (cx, cy, csize)
}

/// True when the clip is already the full 1920x1080 broadcast frame (the
/// LatentSync photo path) rather than a square FlashHead face clip.
fn is_full_1080p_frame(mp4_path: &Path) -> bool {
    matches!(crate::twin::probe_dimensions(mp4_path), Ok((1920, 1080)))
}

/// Crop one frame region with ffmpeg, copying the audio stream through.
fn crop_video(src: &Path, out: &Path, vf: &str) -> Result<(), String> {
    let status = Command::new(config::ffmpeg_exe())
        .args([
            "-y",
            "-i",
            src.to_str().unwrap(),
            "-vf",
            vf,
            "-c:v",
            "libx264",
            "-preset",
            "fast",
            "-crf",
            "18",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "copy",
            "-movflags",
            "+faststart",
            out.to_str().unwrap(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("ffmpeg crop spawn: {e}"))?;
    if !status.success() {
        let _ = fs::remove_file(out);
        return Err(format!("ffmpeg crop failed ({:?})", status.code()));
    }
    Ok(())
}

/// Crop the 608x1080 face-centred 9:16 window out of a full 1920x1080 frame and
/// scale it to 1080x1920 (the same crop the FlashHead 9:16 path uses).
fn crop_916_from_full_frame(mp4_path: &Path, profile_dir: &Path) -> Result<(), String> {
    const BG_W: i32 = 1920;
    const BG_H: i32 = 1080;
    const CROP_W: i32 = 608;
    let (cx, _cy, csize) = read_square_meta(profile_dir);
    let face_cx = cx + csize / 2;
    let wx = (face_cx - CROP_W / 2).clamp(0, BG_W - CROP_W);
    let vf = format!(
        "crop={CROP_W}:{BG_H}:{wx}:0,scale=1080:1920:flags=lanczos,unsharp=5:5:0.6:5:5:0.0"
    );
    let tmp = mp4_path.with_extension("916.mp4");
    crop_video(mp4_path, &tmp, &vf)?;
    fs::rename(&tmp, mp4_path).map_err(|e| format!("replace 9:16 crop: {e}"))?;
    Ok(())
}

pub fn composite_aspect_ratio(
    cfg: &AppConfig,
    mp4_path: &Path,
    aspect_ratio: &str,
    bg_mode: &str,
    layout: &str,
    profile_dir: &Path,
    log_fn: &dyn Fn(&str),
) -> Result<f64, String> {
    if aspect_ratio != "16:9" && aspect_ratio != "9:16" {
        return verify_mp4(mp4_path);
    }
    let tmp = mp4_path.with_extension("comp.mp4");
    let bg_16x9 = profile_dir.join("portrait_16x9.png");
    let full_frame = is_full_1080p_frame(mp4_path);

    // Option 2: True Local GPU Person Cutout (the separate RVM add-on) for
    // virtual studios, bokeh blur, or custom backgrounds/videos.
    if bg_mode != "real_room" {
        if !cfg.rvm_cutout_available() {
            return Err(AppConfig::RVM_MISSING_MSG.to_string());
        }
        // The cutout was written for a square FlashHead face clip. The
        // LatentSync photo output is the full 1920x1080 room frame, so crop the
        // face square out of it first (the same region FlashHead would render).
        let (fg_path, fg_tmp) = if full_frame {
            let (cx, cy, csize) = read_square_meta(profile_dir);
            let square = mp4_path.with_extension("facesq.mp4");
            log_fn(&format!(
                "Cropping the {csize}x{csize} face square at {cx},{cy} for the person cutout..."
            ));
            crop_video(
                mp4_path,
                &square,
                &format!("crop={csize}:{csize}:{cx}:{cy}"),
            )?;
            (square.clone(), Some(square))
        } else {
            (mp4_path.to_path_buf(), None)
        };
        let matte_script = cfg.rvm_cutout_script();
        let (mode_arg, custom_file) = if let Some(fname) = bg_mode.strip_prefix("custom:") {
            let p = cfg.backgrounds_dir.join(fname);
            ("custom", p.to_string_lossy().to_string())
        } else {
            (bg_mode, String::new())
        };
        let room_arg = if bg_16x9.exists() {
            bg_16x9.to_string_lossy().to_string()
        } else {
            String::new()
        };
        log_fn(&format!(
            "Running local RVM GPU person cutout ({bg_mode}, layout={layout})..."
        ));
        let out = Command::new(&cfg.flashhead_python)
            .env("CIVICAVATAR_MATTING_DIR", &cfg.rvm_addon_dir)
            .args([
                matte_script.to_str().unwrap(),
                "--fg",
                fg_path.to_str().unwrap(),
                "--out",
                tmp.to_str().unwrap(),
                "--aspect",
                aspect_ratio,
                "--bg_mode",
                mode_arg,
                "--bg_file",
                &custom_file,
                "--room_bg",
                &room_arg,
                "--layout",
                layout,
            ])
            .output()
            .map_err(|e| format!("spawn rvm_cutout.py: {e}"))?;
        let stdout_s = String::from_utf8_lossy(&out.stdout);
        for line in stdout_s.lines() {
            if !line.trim().is_empty() {
                log_fn(line.trim());
            }
        }
        if let Some(sq) = &fg_tmp {
            let _ = fs::remove_file(sq);
        }
        if !out.status.success() {
            let _ = fs::remove_file(&tmp);
            let err_s = String::from_utf8_lossy(&out.stderr);
            return Err(format!("RVM person cutout failed: {}", err_s.trim()));
        }
        fs::rename(&tmp, mp4_path).map_err(|e| format!("replace matted mp4: {e}"))?;
        let dur = verify_mp4(mp4_path)?;
        log_fn(&format!("Verified {aspect_ratio} cutout studio MP4 ({dur:.2}s)."));
        return Ok(dur);
    }

    // LatentSync photo path: the lip-synced clip already is the room. 16:9 is
    // the frame as is; 9:16 crops around the face like the FlashHead path.
    if full_frame {
        if aspect_ratio == "9:16" {
            crop_916_from_full_frame(mp4_path, profile_dir)?;
            let dur = verify_mp4(mp4_path)?;
            log_fn(&format!("Verified 9:16 crop MP4 ({dur:.2}s)."));
            return Ok(dur);
        }
        return verify_mp4(mp4_path);
    }

    let status = if bg_16x9.exists() {
        // Read exact crop alignment metadata {x, y, size} (default center 1080x1080 at x=420, y=0)
        let (cx, cy, csize) = read_square_meta(profile_dir);
        // The backdrop is always 1920x1080 (written by import_profile_media).
        const BG_W: i32 = 1920;
        const BG_H: i32 = 1080;
        let mask_path = profile_dir.join(format!("_feather_mask_{csize}_{cx}_{cy}.png"));
        if !mask_path.exists() {
            let expr = feather_expr(cx, cy, csize, BG_W, BG_H);
            let mstat = Command::new(config::ffmpeg_exe())
                .args([
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    &format!("color=c=white:s={csize}x{csize}:d=0.04"),
                    "-vf",
                    &format!("format=gray,geq=lum='{expr}'"),
                    "-frames:v",
                    "1",
                    mask_path.to_str().unwrap(),
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map_err(|e| format!("ffmpeg mask spawn: {e}"))?;
            if !mstat.success() {
                return Err("Failed to generate 16:9 feather mask".to_string());
            }
        }
        let mut fc = format!(
            "[1:v]scale={csize}:{csize}:flags=lanczos,unsharp=5:5:0.45:3:3:0.0,format=yuva420p[fg];\
             [2:v]format=gray[mask];\
             [fg][mask]alphamerge[fg_a];\
             [0:v][fg_a]overlay={cx}:{cy}[v]"
        );
        // 9:16 is a crop of the same 16:9 real-room frame, centred on the face square.
        let mut out_label = "[v]";
        if aspect_ratio == "9:16" {
            const CROP_W: i32 = 608;
            let face_cx = cx + csize / 2;
            let wx = (face_cx - CROP_W / 2).clamp(0, BG_W - CROP_W);
            fc.push_str(&format!(
                ";[v]crop={CROP_W}:{BG_H}:{wx}:0,scale=1080:1920:flags=lanczos,unsharp=5:5:0.6:5:5:0.0[v916]"
            ));
            out_label = "[v916]";
        }
        log_fn(&format!(
            "Compositing seamless {aspect_ratio} full-room frame (aligned at {cx},{cy} {csize}x{csize})..."
        ));
        Command::new(config::ffmpeg_exe())
            .args([
                "-y",
                "-i",
                bg_16x9.to_str().unwrap(),
                "-i",
                mp4_path.to_str().unwrap(),
                "-i",
                mask_path.to_str().unwrap(),
                "-filter_complex",
                &fc,
                "-map",
                out_label,
                "-map",
                "1:a:0",
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "copy",
                "-movflags",
                "+faststart",
                tmp.to_str().unwrap(),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("ffmpeg seamless composite spawn: {e}"))?
    } else {
        let fc = if aspect_ratio == "16:9" {
            "[0:v]scale=1920:1080:force_original_aspect_ratio=increase,crop=1920:1080,gblur=sigma=28,eq=brightness=-0.12:saturation=0.85[bg];\
             [0:v]scale=980:980:flags=lanczos,unsharp=5:5:0.6:3:3:0.0[fg];\
             [bg][fg]overlay=(W-w)/2:(H-h)/2[v]"
        } else {
            "[0:v]scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920,gblur=sigma=28,eq=brightness=-0.12:saturation=0.85[bg];\
             [0:v]scale=1040:1040:flags=lanczos,unsharp=5:5:0.6:3:3:0.0[fg];\
             [bg][fg]overlay=(W-w)/2:(H-h)/2[v]"
        };
        log_fn(&format!("Compositing {aspect_ratio} broadcast studio frame..."));
        Command::new(config::ffmpeg_exe())
            .args([
                "-y",
                "-i",
                mp4_path.to_str().unwrap(),
                "-filter_complex",
                fc,
                "-map",
                "[v]",
                "-map",
                "0:a:0",
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "copy",
                "-movflags",
                "+faststart",
                tmp.to_str().unwrap(),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("ffmpeg composite spawn: {e}"))?
    };

    if !status.success() {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Studio composite failed ({:?})", status.code()));
    }
    fs::rename(&tmp, mp4_path).map_err(|e| format!("replace composited mp4: {e}"))?;
    let dur = verify_mp4(mp4_path)?;
    log_fn(&format!("Verified {aspect_ratio} studio MP4 ({dur:.2}s)."));
    Ok(dur)
}

#[cfg(test)]
mod replace_audio_tests {
    use super::replace_audio;
    use crate::config;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    fn run(cmd: &mut Command) {
        let st = cmd.status().expect("spawn ffmpeg/ffprobe");
        assert!(st.success(), "command failed: {cmd:?}");
    }

    #[test]
    fn replaces_audio_with_24k_master() {
        let dir = std::env::temp_dir().join(format!(
            "civicavatar_replace_audio_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let mp4: PathBuf = dir.join("in.mp4");
        let wav: PathBuf = dir.join("master24.wav");

        run(Command::new(config::ffmpeg_exe()).args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=640x480:rate=25:duration=2",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=16000:duration=2",
            "-c:v",
            "libx264",
            "-crf",
            "18",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-ar",
            "16000",
            "-shortest",
            mp4.to_str().unwrap(),
        ]));
        run(Command::new(config::ffmpeg_exe()).args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=660:sample_rate=24000:duration=2",
            "-c:a",
            "pcm_s16le",
            wav.to_str().unwrap(),
        ]));

        let dur = replace_audio(&mp4, &wav).expect("replace_audio");
        assert!(dur > 0.5, "duration {dur}");

        let out = Command::new(config::ffprobe_exe())
            .args([
                "-v",
                "error",
                "-select_streams",
                "a:0",
                "-show_entries",
                "stream=sample_rate,codec_name",
                "-of",
                "json",
                mp4.to_str().unwrap(),
            ])
            .output()
            .expect("ffprobe");
        let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let sr = json["streams"][0]["sample_rate"].as_str().unwrap_or("");
        assert_eq!(sr, "24000");

        fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod feather_mask_tests {
    use super::feather_expr;
    use crate::config;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    // Realize each logical open/closed edge combination with concrete geometry.
    // Both edges on an axis can only be closed when the square spans the axis.
    fn geom(left_open: bool, right_open: bool, csize: i32) -> (i32, i32) {
        match (left_open, right_open) {
            (true, true) => (96, csize * 3),      // cx>0, cx+size<bg
            (false, true) => (0, csize * 3),      // cx==0, cx+size<bg
            (true, false) => (1, csize),          // cx>0, cx+size==bg
            (false, false) => (0, csize),         // cx==0, cx+size==bg
        }
    }

    #[test]
    fn feather_expr_passes_ffmpeg_for_all_edge_combinations() {
        let dir: PathBuf = std::env::temp_dir().join(format!(
            "civicavatar_feather_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let csize = 526;

        for bits in 0u8..16 {
            let left_open = bits & 1 != 0;
            let right_open = bits & 2 != 0;
            let top_open = bits & 4 != 0;
            let bottom_open = bits & 8 != 0;

            let (cx, bg_w) = geom(left_open, right_open, csize);
            let (cy, bg_h) = geom(top_open, bottom_open, csize);
            let expr = feather_expr(cx, cy, csize, bg_w, bg_h);

            let png = dir.join(format!("mask_{bits}.png"));
            let out = Command::new(config::ffmpeg_exe())
                .args([
                    "-v",
                    "error",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=white:s=200x200",
                    "-frames:v",
                    "1",
                    "-vf",
                    &format!("format=gray,geq=lum='{expr}'"),
                    png.to_str().unwrap(),
                ])
                .output()
                .expect("spawn ffmpeg");
            assert!(
                out.status.success(),
                "bits={bits:04b} expr={expr} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn feather_expr_has_four_terms_for_inset_square() {
        let expr = feather_expr(690, 106, 526, 1920, 1080);
        for term in ["X/96", "(W-1-X)/96", "Y/48", "(H-1-Y)/48"] {
            assert!(expr.contains(term), "missing {term} in {expr}");
        }
        assert_eq!(
            expr,
            "255*min(1,min(min(min(X/96,(W-1-X)/96),Y/48),(H-1-Y)/48))"
        );
    }
}

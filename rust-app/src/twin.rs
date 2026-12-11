//! warm LatentSync 1.5 runner.
//!
//! The runner keeps the LatentSync models in GPU memory between twin jobs.
//! Protocol is JSON lines on stdin/stdout, the same shape as the FlashHead
//! worker, so a second job skips the 2-6 minute load.

use crate::config::{self, AppConfig};
use serde_json::{json, Value};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const FPS: u32 = 25;
pub const DEFAULT_STEPS: u32 = 10;
pub const DEFAULT_GUIDANCE: f64 = 1.5;

/// One play of a footage range. `reverse` means the range plays backward.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub src_start: f64,
    pub src_end: f64,
    pub reverse: bool,
    pub duration: f64,
}

impl Piece {
    #[cfg(test)]
    pub fn plan_duration(pieces: &[Piece]) -> f64 {
        pieces.iter().map(|p| p.duration).sum()
    }
}

/// Split `needed` seconds into plays of `[footage_start, footage_end]`.
///
/// The first play is forward. When more time is needed than the footage holds,
/// the same range plays backward (ping-pong), then forward again, and so on.
/// Every piece covers the whole range except the last, partial one. Rounded up
/// to whole frames so the video is never shorter than the audio.
pub fn build_segment_plan(
    footage_start: f64,
    footage_end: f64,
    needed: f64,
    fps: u32,
) -> Result<Vec<Piece>, String> {
    if needed <= 0.0 {
        return Err("needed must be > 0".to_string());
    }
    let available = footage_end - footage_start;
    if available <= 0.0 {
        return Err("footage_end must be > footage_start".to_string());
    }
    let fps_f = fps as f64;
    let frames = ((needed * fps_f - 1e-9).ceil() as i64).max(1);
    let total = frames as f64 / fps_f;

    let mut pieces = Vec::new();
    let mut used = 0.0;
    let mut reverse = false;
    while used < total - 1e-9 {
        let take = available.min(total - used);
        pieces.push(Piece {
            src_start: footage_start,
            src_end: footage_start + take,
            reverse,
            duration: take,
        });
        used += take;
        reverse = !reverse;
    }
    Ok(pieces)
}

// --------------------------------------------------------------------------- //
// Media helpers
// --------------------------------------------------------------------------- //

pub fn probe_duration(path: &Path) -> Result<f64, String> {
    let out = Command::new(config::ffprobe_exe())
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
            path.to_str().unwrap_or_default(),
        ])
        .output()
        .map_err(|e| format!("ffprobe spawn: {e}"))?;
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<f64>()
        .map_err(|_| format!("ffprobe could not read a duration from {}", path.display()))
}

pub fn probe_dimensions(path: &Path) -> Result<(u32, u32), String> {
    let out = Command::new(config::ffprobe_exe())
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "json",
            path.to_str().unwrap_or_default(),
        ])
        .output()
        .map_err(|e| format!("ffprobe spawn: {e}"))?;
    let v: Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("ffprobe json: {e}"))?;
    let stream = &v["streams"][0];
    Ok((
        stream["width"].as_u64().unwrap_or(0) as u32,
        stream["height"].as_u64().unwrap_or(0) as u32,
    ))
}

fn tail(path: &Path, lines: usize) -> String {
    let Ok(mut f) = File::open(path) else {
        return String::new();
    };
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    all[start..].join("\n")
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
        return Err(format!(
            "{what} failed: {}",
            tail(log_path, 30).trim()
        ));
    }
    Ok(())
}

/// Render the footage pieces (center-cropped 16:9, 1080p, CFR 25 fps) and
/// concatenate them. One piece is just moved into place.
pub fn make_segment(
    footage: &Path,
    pieces: &[Piece],
    out: &Path,
    work_dir: &Path,
    log: &dyn Fn(&str),
) -> Result<(), String> {
    fs::create_dir_all(work_dir).map_err(|e| format!("mkdir work: {e}"))?;
    let mut piece_paths: Vec<PathBuf> = Vec::new();
    for (idx, piece) in pieces.iter().enumerate() {
        let piece_path = work_dir.join(format!("seg_{idx:02}.mp4"));
        let mut vf = format!(
            "scale=1920:1080:force_original_aspect_ratio=increase,crop=1920:1080:0:0,fps={FPS}"
        );
        if piece.reverse {
            vf.push_str(",reverse");
        }
        let mut cmd = Command::new(config::ffmpeg_exe());
        cmd.args([
            "-y",
            "-ss",
            &format!("{:.6}", piece.src_start),
            "-t",
            &format!("{:.6}", piece.duration),
            "-i",
            footage.to_str().unwrap_or_default(),
            "-vf",
            &vf,
            "-an",
            "-c:v",
            "libx264",
            "-preset",
            "medium",
            "-crf",
            "18",
            "-pix_fmt",
            "yuv420p",
            "-r",
            &FPS.to_string(),
            piece_path.to_str().unwrap_or_default(),
        ]);
        log(&format!(
            "Cutting footage piece {}/{} ({:.2}s{})...",
            idx + 1,
            pieces.len(),
            piece.duration,
            if piece.reverse { ", reversed" } else { "" }
        ));
        run_logged(&mut cmd, &work_dir.join(format!("ff_seg_{idx}.log")), "ffmpeg segment")?;
        piece_paths.push(piece_path);
    }

    if piece_paths.len() == 1 {
        fs::rename(&piece_paths[0], out)
            .map_err(|e| format!("move segmented video into place: {e}"))?;
        return Ok(());
    }

    let concat_file = work_dir.join("segments.txt");
    let lines: Vec<String> = piece_paths
        .iter()
        .map(|p| format!("file '{}'", p.to_string_lossy().replace('\\', "/")))
        .collect();
    fs::write(&concat_file, lines.join("\n") + "\n")
        .map_err(|e| format!("write segment list: {e}"))?;
    let mut cmd = Command::new(config::ffmpeg_exe());
    cmd.args([
        "-y",
        "-f",
        "concat",
        "-safe",
        "0",
        "-i",
        concat_file.to_str().unwrap_or_default(),
        "-c",
        "copy",
        "-r",
        &FPS.to_string(),
        out.to_str().unwrap_or_default(),
    ]);
    run_logged(&mut cmd, &work_dir.join("ff_seg_concat.log"), "ffmpeg segment concat")
}

/// Burn the ASS captions and mux the 24 kHz master audio.
pub fn burn_captions(
    video: &Path,
    audio_24k: &Path,
    ass: &Path,
    out: &Path,
    work_dir: &Path,
    log: &dyn Fn(&str),
) -> Result<(), String> {
    // Run inside the ASS folder with a bare filename: a Windows drive colon
    // cannot be escaped inside an ffmpeg filter-graph option.
    let name = ass
        .file_name()
        .ok_or("caption file has no name")?
        .to_string_lossy()
        .to_string();
    log("Burning captions and muxing the 24 kHz master...");
    let mut cmd = Command::new(config::ffmpeg_exe());
    cmd.current_dir(work_dir)
        .args([
            "-y",
            "-i",
            video.to_str().unwrap_or_default(),
            "-i",
            audio_24k.to_str().unwrap_or_default(),
            "-vf",
            &format!("ass={name}"),
            "-map",
            "0:v:0",
            "-map",
            "1:a:0",
            "-c:v",
            "libx264",
            "-preset",
            "medium",
            "-crf",
            "18",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-shortest",
            "-movflags",
            "+faststart",
            out.to_str().unwrap_or_default(),
        ]);
    run_logged(&mut cmd, &work_dir.join("ff_burn.log"), "ffmpeg caption burn")
}

/// Mux the 24 kHz master audio without captions; the video is stream-copied.
pub fn mux_audio(
    video: &Path,
    audio_24k: &Path,
    out: &Path,
    work_dir: &Path,
    log: &dyn Fn(&str),
) -> Result<(), String> {
    log("Muxing the 24 kHz master audio...");
    let mut cmd = Command::new(config::ffmpeg_exe());
    cmd.args([
        "-y",
        "-i",
        video.to_str().unwrap_or_default(),
        "-i",
        audio_24k.to_str().unwrap_or_default(),
        "-map",
        "0:v:0",
        "-map",
        "1:a:0",
        "-c:v",
        "copy",
        "-c:a",
        "aac",
        "-b:a",
        "192k",
        "-shortest",
        "-movflags",
        "+faststart",
        out.to_str().unwrap_or_default(),
    ]);
    run_logged(&mut cmd, &work_dir.join("ff_mux.log"), "ffmpeg audio mux")
}

// --------------------------------------------------------------------------- //
// Forced alignment + caption files (twin_core.py in the aligner venv)
// --------------------------------------------------------------------------- //

pub fn run_alignment(
    cfg: &AppConfig,
    wav_16k: &Path,
    transcript_file: &Path,
    language: &str,
    out_json: &Path,
    log: &dyn Fn(&str),
) -> Result<(), String> {
    log("Aligning words with Qwen3-ForcedAligner (CPU)...");
    let mut cmd = Command::new(cfg.aligner_python());
    cmd.arg(cfg.twin_core())
        .arg("align")
        .arg(wav_16k)
        .arg(transcript_file)
        .arg(language)
        .arg(out_json)
        .env("CIVICAVATAR_ALIGNER_DIR", &cfg.aligner_dir);
    run_logged(
        &mut cmd,
        &out_json.with_extension("align.log"),
        "forced alignment",
    )
}

pub fn run_captions(
    cfg: &AppConfig,
    words_json: &Path,
    transcript_file: &Path,
    srt: &Path,
    vtt: &Path,
    ass: &Path,
    work_dir: &Path,
    log: &dyn Fn(&str),
) -> Result<(), String> {
    log("Building SRT, VTT and ASS captions...");
    let mut cmd = Command::new(cfg.aligner_python());
    cmd.arg(cfg.twin_core())
        .arg("captions")
        .arg(words_json)
        .arg(transcript_file)
        .arg(srt)
        .arg(vtt)
        .arg(ass)
        .env("CIVICAVATAR_ALIGNER_DIR", &cfg.aligner_dir);
    run_logged(&mut cmd, &work_dir.join("captions.log"), "caption build")
}

/// Align the script against the 16 kHz voice, write SRT/VTT next to the final
/// video, and burn the captions onto `video` with the 24 kHz master audio.
///
/// `video` may be the same file as `out` (the photo path composites in place):
/// the burn goes to a temp file in `work_dir` and is moved into place only
/// after ffmpeg succeeds, so a failure never leaves a half-written video. A
/// failed run also removes any half-written SRT/VTT.
pub fn caption_video(
    cfg: &AppConfig,
    video: &Path,
    wav_16k: &Path,
    wav_24k: &Path,
    transcript_file: &Path,
    language: &str,
    srt: &Path,
    vtt: &Path,
    out: &Path,
    work_dir: &Path,
    log: &dyn Fn(&str),
    stage: &dyn Fn(&str, f64),
) -> Result<(), String> {
    let result = (|| -> Result<(), String> {
        stage("Aligning words for captions", 86.0);
        let words = work_dir.join("words.json");
        run_alignment(cfg, wav_16k, transcript_file, language, &words, log)?;
        let ass = work_dir.join("captions.ass");
        run_captions(cfg, &words, transcript_file, srt, vtt, &ass, work_dir, log)?;
        stage("Burning captions into the video", 93.0);
        let burned = work_dir.join("captioned.mp4");
        burn_captions(video, wav_24k, &ass, &burned, work_dir, log)?;
        fs::rename(&burned, out).map_err(|e| format!("move captioned video into place: {e}"))
    })();
    if result.is_err() {
        let _ = fs::remove_file(srt);
        let _ = fs::remove_file(vtt);
    }
    result
}

// --------------------------------------------------------------------------- //
// Warm LatentSync runner
// --------------------------------------------------------------------------- //

struct WarmProcess {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<String>,
}

#[derive(Clone)]
pub struct WarmLatentSyncRunner {
    cfg: AppConfig,
    proc: Arc<Mutex<Option<WarmProcess>>>,
}

impl WarmLatentSyncRunner {
    pub fn new(cfg: AppConfig) -> Self {
        Self {
            cfg,
            proc: Arc::new(Mutex::new(None)),
        }
    }

    /// Stop the warm worker if nobody else is using it. When a render owns the
    /// lock, its cancel-flag loop stops the worker instead.
    pub fn kill_warm(&self) {
        if let Ok(mut guard) = self.proc.try_lock() {
            if let Some(mut wp) = guard.take() {
                let _ = wp.child.kill();
                let _ = wp.child.wait();
            }
        }
    }

    pub fn worker_stderr_path(&self) -> PathBuf {
        self.cfg.logs_dir.join("latentsync_worker_stderr.log")
    }

    /// The last `n` non-empty worker stderr lines, oldest first.
    fn worker_stderr_lines(&self, n: usize) -> Vec<String> {
        let path = self.worker_stderr_path();
        let Ok(mut f) = File::open(&path) else {
            return Vec::new();
        };
        let mut buf = Vec::new();
        const MAX: u64 = 64 * 1024;
        if let Ok(meta) = f.metadata() {
            if meta.len() > MAX {
                let _ = f.seek(SeekFrom::Start(meta.len() - MAX));
            }
        }
        if f.read_to_end(&mut buf).is_err() {
            return Vec::new();
        }
        let text = String::from_utf8_lossy(&buf);
        let lines: Vec<String> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect();
        let start = lines.len().saturating_sub(n);
        lines[start..].to_vec()
    }

    fn log_worker_stderr_tail(&self, log_fn: &dyn Fn(&str), n: usize) {
        let lines = self.worker_stderr_lines(n);
        if lines.is_empty() {
            return;
        }
        log_fn("--- LatentSync worker stderr (last lines) ---");
        for l in &lines {
            log_fn(l);
        }
        log_fn("--- end worker stderr ---");
    }

    /// A short tail of the worker's stderr for an error message.
    fn worker_stderr_text(&self, n: usize) -> String {
        let lines = self.worker_stderr_lines(n);
        if lines.is_empty() {
            String::new()
        } else {
            format!("\n{}", lines.join("\n"))
        }
    }

    fn ensure_spawned(
        &self,
        guard: &mut Option<WarmProcess>,
        log_fn: &dyn Fn(&str),
    ) -> Result<(), String> {
        let alive = match guard.as_mut() {
            Some(wp) => matches!(wp.child.try_wait(), Ok(None)),
            None => false,
        };
        if alive {
            return Ok(());
        }
        *guard = None;

        // Fail plainly when the worker script is not where the config says.
        // Spawning python with a missing file only fails 180 s later with a
        // python "can't open file" line, which says nothing useful.
        let worker_script = self.cfg.latentsync_worker();
        if !worker_script.exists() {
            return Err(format!(
                "The LatentSync worker script is missing: {}\n\
                 CIVICAVATAR_APP_DIR sets this folder; point it at the app folder that holds warm_latentsync_worker.py.",
                worker_script.display()
            ));
        }

        log_fn("Starting persistent LatentSync GPU worker...");
        let _ = fs::create_dir_all(&self.cfg.logs_dir);
        let stderr_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.worker_stderr_path())
            .map_err(|e| format!("open worker stderr log: {e}"))?;
        let mut child = Command::new(self.cfg.latentsync_python())
            .current_dir(&self.cfg.latentsync_dir)
            .arg("-u")
            .arg(self.cfg.latentsync_worker())
            .env("HIP_VISIBLE_DEVICES", "0")
            .env("TORCH_ROCM_AOTRITON_ENABLE_EXPERIMENTAL", "1")
            .env("CIVICAVATAR_LATENTSYNC_DIR", &self.cfg.latentsync_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(stderr_file))
            .spawn()
            .map_err(|e| format!("spawn warm latentsync worker: {e}"))?;

        let stdin = child.stdin.take().ok_or("missing worker stdin")?;
        let stdout = child.stdout.take().ok_or("missing worker stdout")?;
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                match line {
                    Ok(l) => {
                        if tx.send(l).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });

        // The worker announces itself before loading any model. While waiting,
        // notice the child exiting so a bad command fails in seconds, not 180.
        let deadline = Instant::now() + Duration::from_secs(180);
        loop {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(line) if line.contains("worker_started") => break,
                Ok(line) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    self.log_worker_stderr_tail(log_fn, 30);
                    return Err(format!(
                        "Unexpected worker startup line: {}{}",
                        line.trim(),
                        self.worker_stderr_text(30)
                    ));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    let _ = child.wait();
                    self.log_worker_stderr_tail(log_fn, 30);
                    return Err(format!(
                        "The LatentSync worker exited before it was ready.{}",
                        self.worker_stderr_text(30)
                    ));
                }
                Err(RecvTimeoutError::Timeout) => {
                    if let Ok(Some(status)) = child.try_wait() {
                        self.log_worker_stderr_tail(log_fn, 30);
                        return Err(format!(
                            "The LatentSync worker exited before it was ready ({status}).{}",
                            self.worker_stderr_text(30)
                        ));
                    }
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        self.log_worker_stderr_tail(log_fn, 30);
                        return Err(format!(
                            "LatentSync worker did not start within 180 s.{}",
                            self.worker_stderr_text(30)
                        ));
                    }
                }
            }
        }

        *guard = Some(WarmProcess { child, stdin, rx });
        Ok(())
    }

    /// Lip-sync `video` with `audio_16k`. Returns (wall seconds, peak GPU MiB).
    pub fn render(
        &self,
        video: &Path,
        audio_16k: &Path,
        output_mp4: &Path,
        cancel: &Arc<AtomicBool>,
        log_fn: &(dyn Fn(&str) + Send + Sync),
        stage_fn: &(dyn Fn(&str, f64) + Send + Sync),
    ) -> Result<(f64, Option<f64>), String> {
        if let Some(parent) = output_mp4.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut guard = self.proc.lock().unwrap();
        self.ensure_spawned(&mut guard, log_fn)?;

        let req = json!({
            "cmd": "render",
            "video": video.to_str().unwrap_or_default(),
            "audio": audio_16k.to_str().unwrap_or_default(),
            "save_file": output_mp4.to_str().unwrap_or_default(),
            "steps": DEFAULT_STEPS,
            "guidance": DEFAULT_GUIDANCE,
            "deepcache": true,
        });
        {
            let wp = guard.as_mut().unwrap();
            writeln!(wp.stdin, "{req}").map_err(|e| format!("worker write: {e}"))?;
            wp.stdin.flush().map_err(|e| format!("worker flush: {e}"))?;
        }

        let peak: Option<f64>;
        let wall: Option<f64>;
        let mut used_steps: u64 = DEFAULT_STEPS as u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                log_fn("Cancellation requested. Terminating LatentSync worker...");
                if let Some(mut wp) = guard.take() {
                    let _ = wp.child.kill();
                    let _ = wp.child.wait();
                }
                return Err("Cancelled by user.".to_string());
            }
            match guard.as_mut().unwrap().rx.recv_timeout(Duration::from_millis(500)) {
                Ok(line) => {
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
                            log_fn(
                                "Loading LatentSync 1.5 into the Radeon (2 to 6 minutes the first time)...",
                            );
                            stage_fn(
                                "Loading LatentSync 1.5 model into GPU (2 to 6 minutes the first time)...",
                                40.0,
                            );
                        }
                        "ready" => {
                            let warm = ev["warm"].as_bool().unwrap_or(false);
                            used_steps = ev["steps"].as_u64().unwrap_or(DEFAULT_STEPS as u64);
                            log_fn(&format!("LatentSync steps: {used_steps}"));
                            if warm {
                                log_fn("LatentSync 1.5 already WARM in GPU memory; starting immediately.");
                            } else {
                                log_fn("LatentSync 1.5 loaded and ready.");
                            }
                            stage_fn("Lip-syncing with LatentSync 1.5...", 60.0);
                        }
                        "done" => {
                            peak = ev["peak_gpu_mib"].as_f64();
                            wall = Some(ev["wall_seconds"].as_f64().unwrap_or(0.0));
                            break;
                        }
                        "error" => {
                            let msg = ev["message"]
                                .as_str()
                                .unwrap_or("Unknown LatentSync worker error")
                                .to_string();
                            self.log_worker_stderr_tail(log_fn, 30);
                            return Err(msg);
                        }
                        _ => {}
                    }
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    *guard = None;
                    self.log_worker_stderr_tail(log_fn, 30);
                    return Err("LatentSync worker exited unexpectedly.".to_string());
                }
            }
        }

        let meta = fs::metadata(output_mp4).map_err(|_| {
            format!("LatentSync wrote no output at {}", output_mp4.display())
        })?;
        if meta.len() < 10_000 {
            return Err("LatentSync output is too small to be a video.".to_string());
        }
        let wall = wall.unwrap_or(0.0);
        log_fn(&format!(
            "LatentSync done in {wall:.1}s at {used_steps} steps (peak GPU {:.0} MiB).",
            peak.unwrap_or(0.0)
        ));
        Ok((wall, peak))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_fits_in_footage_is_one_forward_piece() {
        let plan = build_segment_plan(30.0, 179.84, 12.3, FPS).unwrap();
        assert_eq!(plan.len(), 1);
        assert!(!plan[0].reverse);
        assert_eq!(plan[0].src_start, 30.0);
        assert!(Piece::plan_duration(&plan) >= 12.3);
        assert!(Piece::plan_duration(&plan) - 12.3 < 1.0 / FPS as f64 + 1e-9);
    }

    #[test]
    fn segment_ping_pongs_when_audio_is_longer() {
        let plan = build_segment_plan(0.0, 100.0, 250.0, FPS).unwrap();
        assert_eq!(
            plan.iter().map(|p| p.reverse).collect::<Vec<_>>(),
            vec![false, true, false]
        );
        assert_eq!(
            plan.iter().map(|p| p.duration).collect::<Vec<_>>(),
            vec![100.0, 100.0, 50.0]
        );
    }

    #[test]
    fn segment_exactly_two_passes_does_not_add_a_third() {
        let plan = build_segment_plan(10.0, 60.0, 100.0, FPS).unwrap();
        assert_eq!(plan.len(), 2);
        assert!(!plan[0].reverse && plan[1].reverse);
    }

    #[test]
    fn segment_rounds_up_to_whole_frames() {
        let plan = build_segment_plan(0.0, 10.0, 1.001, FPS).unwrap();
        assert!((Piece::plan_duration(&plan) - 1.04).abs() < 1e-9); // 26 frames at 25 fps
    }

    #[test]
    fn segment_second_pass_respects_start_offset() {
        let plan = build_segment_plan(30.0, 40.0, 15.0, FPS).unwrap();
        assert_eq!(plan[0].src_start, 30.0);
        assert!((plan[0].src_end - 40.0).abs() < 1e-9);
        assert!((plan[1].duration - 5.0).abs() < 1e-9);
        assert!(plan[1].reverse);
    }

    #[test]
    fn segment_rejects_bad_input() {
        assert!(build_segment_plan(0.0, 10.0, 0.0, FPS).is_err());
        assert!(build_segment_plan(10.0, 10.0, 5.0, FPS).is_err());
    }

    // ---- warm runner startup --------------------------------------------

    fn test_cfg(root: &Path, app_dir: &Path) -> AppConfig {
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
            flashhead_warm_worker: app_dir.join("warm_flashhead_worker.py"),
            flashhead_ckpt_dir: root.join("ckpt"),
            wav2vec_dir: root.join("w2v"),
            backgrounds_dir: root.join("bg"),
            matting_dir: root.join("matting"),
            rvm_addon_dir: root.join("rvm-addon"),
            ui_dir: root.join("ui"),
            latentsync_dir: root.join("halo"),
            aligner_dir: root.join("aligner"),
            envs_dir: root.join("envs"),
            latentsync_python: root.join("ls_py.exe"),
            aligner_python: root.join("align_py.exe"),
        }
    }

    fn scratch_root() -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("civicavatar_twin_{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn render_with(cfg: AppConfig) -> Result<(f64, Option<f64>), String> {
        let out = cfg.outputs_dir.join("twin.mp4");
        let runner = WarmLatentSyncRunner::new(cfg);
        let cancel = Arc::new(AtomicBool::new(false));
        runner.render(
            Path::new("in.mp4"),
            Path::new("in.wav"),
            &out,
            &cancel,
            &|_| {},
            &|_, _| {},
        )
    }

    #[test]
    fn warm_worker_that_exits_at_once_fails_fast() {
        let root = scratch_root();
        let app_dir = root.join("app");
        fs::create_dir_all(&app_dir).unwrap();
        fs::write(app_dir.join("warm_latentsync_worker.py"), "# fake worker\n").unwrap();
        let cfg = test_cfg(&root, &app_dir);
        // A copy of cmd.exe stands in for python: `cmd.exe -u <script>` exits
        // at once with an error on stderr, so the runner must not wait 180 s.
        let python = cfg.latentsync_python();
        fs::create_dir_all(python.parent().unwrap()).unwrap();
        let comspec = std::env::var("COMSPEC")
            .unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".to_string());
        fs::copy(comspec, &python).unwrap();

        let started = Instant::now();
        let err = render_with(cfg).unwrap_err();
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "took {:?}: {err}",
            started.elapsed()
        );
        assert!(
            err.contains("exited before it was ready") || err.contains("worker"),
            "{err}"
        );
    }

    #[test]
    fn missing_worker_script_names_the_path_and_app_dir() {
        let root = scratch_root();
        let app_dir = root.join("app");
        fs::create_dir_all(&app_dir).unwrap();
        let cfg = test_cfg(&root, &app_dir);
        let expected = cfg.latentsync_worker();
        let started = Instant::now();
        let err = render_with(cfg).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(5), "{err}");
        assert!(err.contains(&expected.display().to_string()), "{err}");
        assert!(err.contains("CIVICAVATAR_APP_DIR"), "{err}");
    }
}

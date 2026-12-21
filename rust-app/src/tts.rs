use crate::config::{self, AppConfig};
use regex::Regex;
use serde_json::json;
use std::fs::{self, File};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Silent lead-in before the first word, so the face starts at rest and the
/// first word is not snapped open by the closed-mouth video frame 0.
const LEAD_IN_SEC: f64 = 0.40;

/// Build the ffmpeg concat list: lead-in silence, then each chunk separated by
/// a pause (paragraph or sentence), with no pause after the last chunk.
pub fn build_concat_lines(
    chunk_paths: &[std::path::PathBuf],
    para_ends: &[bool],
    sil_sent: &Path,
    sil_para: &Path,
    sil_lead: &Path,
) -> Vec<String> {
    let mut lines = Vec::new();
    let lead = sil_lead.to_string_lossy().replace('\\', "/");
    lines.push(format!("file '{lead}'"));
    for (idx, chunk) in chunk_paths.iter().enumerate() {
        let c = chunk.to_string_lossy().replace('\\', "/");
        lines.push(format!("file '{c}'"));
        if idx < chunk_paths.len() - 1 {
            let pause = if para_ends.get(idx).copied().unwrap_or(false) {
                sil_para
            } else {
                sil_sent
            };
            let ps = pause.to_string_lossy().replace('\\', "/");
            lines.push(format!("file '{ps}'"));
        }
    }
    lines
}

pub fn split_script_into_chunks(script_text: &str, max_chars: usize) -> Vec<(String, bool)> {
    let para_re = Regex::new(r"\n\s*\n+").unwrap();
    let sent_re = Regex::new(r"([.!?])\s+").unwrap();
    let mut chunks = Vec::new();

    for raw_p in para_re.split(script_text.trim()) {
        let p = raw_p.trim();
        if p.is_empty() {
            continue;
        }
        // Split cleanly at sentence boundaries
        let marked = sent_re.replace_all(p, "$1\n");
        let sents: Vec<&str> = marked
            .lines()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();

        let mut buf = String::new();
        for (idx, s) in sents.iter().enumerate() {
            let is_last = idx == sents.len() - 1;
            if !buf.is_empty() && buf.len() + 1 + s.len() > max_chars {
                chunks.push((buf.clone(), false));
                buf.clear();
                buf.push_str(s);
            } else {
                if !buf.is_empty() {
                    buf.push(' ');
                }
                buf.push_str(s);
            }
            if is_last && !buf.is_empty() {
                chunks.push((buf.clone(), true));
                buf.clear();
            }
        }
        if !buf.is_empty() {
            chunks.push((buf, true));
        }
    }
    chunks
}

fn run_ffmpeg(args: &[&str]) -> Result<(), String> {
    let status = Command::new(config::ffmpeg_exe())
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("ffmpeg spawn failed: {e}"))?;
    if !status.success() {
        return Err(format!("ffmpeg exited with code {:?}", status.code()));
    }
    Ok(())
}

pub async fn synthesize_with_engine(
    engine: VoiceEngine,
    cfg: &AppConfig,
    script_text: &str,
    ref_wav: &Path,
    ref_txt: &Path,
    work_dir: &Path,
    out_wav_24k: &Path,
    out_wav_16k: &Path,
    pace: f64,
    level_audio: bool,
    trim_breaths: bool,
    language: &str,
    cancel: &Arc<AtomicBool>,
    log_fn: &(dyn Fn(&str) + Send + Sync),
    progress_fn: &(dyn Fn(usize, usize) + Send + Sync),
) -> Result<f64, String> {
    synthesize_with_engines(
        &[engine],
        cfg,
        script_text,
        ref_wav,
        ref_txt,
        work_dir,
        out_wav_24k,
        out_wav_16k,
        pace,
        level_audio,
        trim_breaths,
        language,
        cancel,
        log_fn,
        progress_fn,
    )
    .await
}

pub async fn synthesize_with_engines(
    engines: &[VoiceEngine],
    cfg: &AppConfig,
    script_text: &str,
    ref_wav: &Path,
    ref_txt: &Path,
    work_dir: &Path,
    out_wav_24k: &Path,
    out_wav_16k: &Path,
    pace: f64,
    level_audio: bool,
    trim_breaths: bool,
    language: &str,
    cancel: &Arc<AtomicBool>,
    log_fn: &(dyn Fn(&str) + Send + Sync),
    progress_fn: &(dyn Fn(usize, usize) + Send + Sync),
) -> Result<f64, String> {
    let chunks = split_script_into_chunks(script_text, 240);
    if chunks.is_empty() {
        return Err("Script is empty.".to_string());
    }
    fs::create_dir_all(work_dir).map_err(|e| format!("mkdir work_dir: {e}"))?;

    let mut completed = None;
    let mut failures = Vec::new();
    for &engine in engines {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled by user during TTS.".to_string());
        }
        match render_chunks(
            engine,
            cfg,
            ref_wav,
            ref_txt,
            work_dir,
            language,
            &chunks,
            cancel,
            log_fn,
            progress_fn,
        )
        .await
        {
            Ok(paths) => {
                completed = Some(paths);
                break;
            }
            Err(error) => {
                let failure = format!("{} TTS failed: {error}", engine.label());
                log_fn(&failure);
                failures.push(failure);
            }
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled by user during TTS.".to_string());
    }
    let raw_chunks = completed.ok_or_else(|| failures.join(" | "))?;

    let sil_sent = work_dir.join("sil_sent.wav");
    let sil_para = work_dir.join("sil_para.wav");
    let sil_lead = work_dir.join("sil_lead.wav");
    run_ffmpeg(&[
        "-y",
        "-f",
        "lavfi",
        "-i",
        "anullsrc=r=24000:cl=mono",
        "-t",
        "0.22",
        sil_sent.to_str().unwrap(),
    ])?;
    run_ffmpeg(&[
        "-y",
        "-f",
        "lavfi",
        "-i",
        "anullsrc=r=24000:cl=mono",
        "-t",
        "0.45",
        sil_para.to_str().unwrap(),
    ])?;
    run_ffmpeg(&[
        "-y",
        "-f",
        "lavfi",
        "-i",
        "anullsrc=r=24000:cl=mono",
        "-t",
        &format!("{LEAD_IN_SEC:.2}"),
        sil_lead.to_str().unwrap(),
    ])?;

    let mut chunk_paths = Vec::with_capacity(chunks.len());
    let mut para_ends = Vec::with_capacity(chunks.len());
    for (idx, (raw_chunk, (_, is_para_end))) in raw_chunks.into_iter().zip(&chunks).enumerate() {
        let clean_chunk = work_dir.join(format!("chunk_{idx:03}_clean.wav"));
        let final_chunk = if trim_breaths {
            run_ffmpeg(&[
                    "-y",
                    "-i",
                    raw_chunk.to_str().unwrap(),
                    "-af",
                    "silenceremove=start_periods=1:start_duration=0.05:start_threshold=-40dB:stop_periods=-1:stop_duration=0.32:stop_threshold=-40dB",
                    "-ar",
                    "24000",
                    "-ac",
                    "1",
                    clean_chunk.to_str().unwrap(),
                ])?;
            let sz = fs::metadata(&clean_chunk).map(|m| m.len()).unwrap_or(0);
            if sz < 2000 {
                raw_chunk
            } else {
                clean_chunk
            }
        } else {
            raw_chunk
        };

        chunk_paths.push(final_chunk);
        para_ends.push(*is_para_end);
    }
    let concat_lines =
        build_concat_lines(&chunk_paths, &para_ends, &sil_sent, &sil_para, &sil_lead);
    let concat_file = work_dir.join("concat.txt");
    fs::write(&concat_file, concat_lines.join("\n") + "\n")
        .map_err(|e| format!("write concat.txt: {e}"))?;

    let stitched = work_dir.join("stitched_24k.wav");
    run_ffmpeg(&[
        "-y",
        "-f",
        "concat",
        "-safe",
        "0",
        "-i",
        concat_file.to_str().unwrap(),
        "-c",
        "copy",
        stitched.to_str().unwrap(),
    ])?;

    let clamped_pace = pace.clamp(0.75, 1.25);
    let mut filters: Vec<String> = Vec::new();
    if (clamped_pace - 1.0).abs() > 0.005 {
        filters.push(format!("atempo={clamped_pace:.3}"));
    }
    if level_audio {
        filters.push("highpass=f=75".to_string());
        filters.push("acompressor=threshold=-18dB:ratio=2.5:attack=10:release=120".to_string());
        filters.push("loudnorm=I=-15:TP=-1.5:LRA=7".to_string());
    }
    let af = if filters.is_empty() {
        "anull".to_string()
    } else {
        filters.join(",")
    };
    log_fn(&format!(
        "Mastering audio (pace={clamped_pace:.2}x, level={level_audio}, trim_breaths={trim_breaths})..."
    ));

    run_ffmpeg(&[
        "-y",
        "-i",
        stitched.to_str().unwrap(),
        "-af",
        &af,
        "-ar",
        "24000",
        "-ac",
        "1",
        out_wav_24k.to_str().unwrap(),
    ])?;
    run_ffmpeg(&[
        "-y",
        "-i",
        out_wav_24k.to_str().unwrap(),
        "-ar",
        "16000",
        "-ac",
        "1",
        out_wav_16k.to_str().unwrap(),
    ])?;

    let out = Command::new(config::ffprobe_exe())
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
            out_wav_16k.to_str().unwrap(),
        ])
        .output()
        .map_err(|e| format!("ffprobe duration: {e}"))?;
    let dur: f64 = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .unwrap_or(0.0);
    log_fn(&format!(
        "Mastered audio ready: {dur:.2}s (24 kHz + 16 kHz)."
    ));
    Ok(dur)
}

#[derive(Clone, Copy)]
pub enum VoiceEngine {
    OmniVoice,
    Gufo,
}

impl VoiceEngine {
    fn label(self) -> &'static str {
        match self {
            Self::OmniVoice => "OmniVoice",
            Self::Gufo => "Gufo",
        }
    }
}

fn omni_language(language: &str) -> &str {
    match language {
        "en" => "English",
        "es" => "Spanish",
        "fr" => "French",
        "de" => "German",
        "pt" => "Portuguese",
        "it" => "Italian",
        "zh" => "Chinese",
        "ja" => "Japanese",
        "ko" => "Korean",
        _ => language,
    }
}

async fn render_chunks(
    engine: VoiceEngine,
    cfg: &AppConfig,
    ref_wav: &Path,
    ref_txt: &Path,
    work_dir: &Path,
    language: &str,
    chunks: &[(String, bool)],
    cancel: &AtomicBool,
    log_fn: &(dyn Fn(&str) + Send + Sync),
    progress_fn: &(dyn Fn(usize, usize) + Send + Sync),
) -> Result<Vec<std::path::PathBuf>, String> {
    let port;
    let voice_registration;
    let mut command;
    match engine {
        VoiceEngine::OmniVoice => {
            cfg.omnivoice_ready()?;
            let exe = cfg
                .omnivoice_exe()
                .canonicalize()
                .map_err(|e| e.to_string())?;
            let (model, codec) = cfg.omnivoice_models();
            let model = model.canonicalize().map_err(|e| e.to_string())?;
            let codec = codec.canonicalize().map_err(|e| e.to_string())?;
            let voice_text = fs::read_to_string(ref_txt)
                .map_err(|e| format!("read reference transcript: {e}"))?;
            let voice_text = voice_text.trim_start_matches('\u{feff}').trim();
            if voice_text.is_empty() {
                return Err("Reference transcript is empty.".to_string());
            }
            use base64::Engine as _;
            let voice_wav = fs::read(ref_wav).map_err(|e| format!("read reference audio: {e}"))?;
            voice_registration = Some(json!({
                "name": "presenter", "ref_text": voice_text,
                "wav_b64": base64::engine::general_purpose::STANDARD.encode(voice_wav),
            }));
            port = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .and_then(|listener| listener.local_addr())
                .map_err(|e| format!("allocate local OmniVoice port: {e}"))?
                .port();
            command = tokio::process::Command::new(&exe);
            command
                .current_dir(
                    exe.parent()
                        .ok_or("OmniVoice runtime directory is missing.")?,
                )
                .arg("--model")
                .arg(model)
                .arg("--codec")
                .arg(codec)
                .args(["--host", "127.0.0.1", "--port", &port.to_string()]);
            if let Ok(backend) = std::env::var("CIVICAVATAR_OMNIVOICE_BACKEND") {
                command.env("GGML_BACKEND", backend);
            }
        }
        VoiceEngine::Gufo => {
            port = cfg.gufo_tts_port;
            voice_registration = None;
            if std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).is_ok() {
                return Err(format!("Gufo TTS port {port} is already in use."));
            }
            command = tokio::process::Command::new(&cfg.gufo_exe);
            command
                .args([
                    "serve",
                    "tts",
                    "--host",
                    "127.0.0.1",
                    "--port",
                    &port.to_string(),
                    "--model",
                    "qwen3-tts",
                    "--voice",
                    &format!("presenter={}", ref_wav.display()),
                    "--voice-text",
                    &format!("presenter={}", ref_txt.display()),
                    "--voice-lang",
                    &format!("presenter={language}"),
                ])
                .env("GUFO_MODELS_DIR", &cfg.gufo_models_dir);
        }
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(180))
        .build()
        .map_err(|e| format!("create TTS client: {e}"))?;
    let log_path = work_dir.join(format!("{}_tts.log", engine.label().to_ascii_lowercase()));
    let log = File::create(&log_path).map_err(|e| format!("create TTS log: {e}"))?;
    let stderr = log.try_clone().map_err(|e| format!("clone TTS log: {e}"))?;
    let mut child = command
        .kill_on_drop(true)
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(stderr))
        .spawn()
        .map_err(|e| format!("start TTS server: {e}"))?;
    let result = tokio::select! {
        result = async {
            let base = format!("http://127.0.0.1:{port}/v1/audio");
            let voices_url = format!("{base}/voices");
            tokio::time::timeout(Duration::from_secs(90), async {
                loop {
                    if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                        return Err(format!("TTS server exited with status {status}"));
                    }
                    if let Ok(response) = client.get(&voices_url).timeout(Duration::from_secs(2)).send().await {
                        if response.status().is_success() {
                            break Ok(());
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }).await.map_err(|_| "TTS server did not become ready within 90s.".to_string())??;

            if let Some(registration) = voice_registration {
                client.post(&voices_url).json(&registration).send().await
                    .and_then(reqwest::Response::error_for_status)
                    .map_err(|e| format!("register presenter voice: {e}"))?;
            }

            log_fn(&format!("{} ready. Synthesizing {} sentence chunk(s)...", engine.label(), chunks.len()));
            let speech_url = format!("{base}/speech");
            let mut paths = Vec::with_capacity(chunks.len());
            for (idx, (text, _)) in chunks.iter().enumerate() {
                let payload = match engine {
                    VoiceEngine::OmniVoice => json!({
                        "voice": "presenter", "input": text, "response_format": "wav",
                        "language": omni_language(language),
                    }),
                    VoiceEngine::Gufo => json!({
                        "model": "qwen3-tts-12hz-1.7b-base", "voice": "presenter",
                        "input": text, "max_new_tokens": 520,
                    }),
                };
                let bytes = client.post(&speech_url).json(&payload).send().await
                    .and_then(reqwest::Response::error_for_status)
                    .map_err(|e| format!("TTS request: {e}"))?
                    .bytes().await.map_err(|e| format!("read TTS response: {e}"))?;
                if bytes.len() <= 44 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
                    return Err("TTS response was not a WAV with audio.".to_string());
                }
                let path = work_dir.join(format!("chunk_{idx:03}_raw.wav"));
                fs::write(&path, &bytes).map_err(|e| format!("write raw chunk: {e}"))?;
                paths.push(path);
                progress_fn(idx + 1, chunks.len());
                log_fn(&format!("TTS chunk {}/{} complete.", idx + 1, chunks.len()));
            }
            Ok(paths)
        } => result,
        _ = async {
            while !cancel.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        } => Err("Cancelled by user during TTS.".to_string()),
    };
    if child
        .try_wait()
        .map_err(|e| format!("check TTS process: {e}"))?
        .is_none()
    {
        child
            .kill()
            .await
            .map_err(|e| format!("stop TTS process: {e}"))?;
    }
    result.map_err(|e| format!("{e} (see {})", log_path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn concat_starts_with_lead_in_and_pauses_only_between_chunks() {
        let chunks = vec![
            PathBuf::from("chunk_000.wav"),
            PathBuf::from("chunk_001.wav"),
            PathBuf::from("chunk_002.wav"),
        ];
        let para_ends = vec![false, true, true];
        let lines = build_concat_lines(
            &chunks,
            &para_ends,
            Path::new("sil_sent.wav"),
            Path::new("sil_para.wav"),
            Path::new("sil_lead.wav"),
        );
        let expected = vec![
            "file 'sil_lead.wav'",
            "file 'chunk_000.wav'",
            "file 'sil_sent.wav'",
            "file 'chunk_001.wav'",
            "file 'sil_para.wav'",
            "file 'chunk_002.wav'",
        ];
        assert_eq!(lines, expected);
    }
}

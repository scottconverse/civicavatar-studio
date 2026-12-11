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

pub async fn synthesize_with_gufo(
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

    let gufo_log = File::create(work_dir.join("gufo_tts.log"))
        .map_err(|e| format!("create gufo log: {e}"))?;
    let gufo_err = gufo_log
        .try_clone()
        .map_err(|e| format!("clone gufo log: {e}"))?;

    let mut child = Command::new(&cfg.gufo_exe)
        .args([
            "serve",
            "tts",
            "--host",
            "127.0.0.1",
            "--port",
            &cfg.gufo_tts_port.to_string(),
            "--model",
            "qwen3-tts",
            "--voice",
            &format!("presenter={}", ref_wav.display()),
            "--voice-text",
            &format!("presenter={}", ref_txt.display()),
            "--voice-lang",
            &format!("presenter={language}"),
        ])
        .env("GUFO_MODELS_DIR", &cfg.gufo_models_dir)
        .stdout(Stdio::from(gufo_log))
        .stderr(Stdio::from(gufo_err))
        .spawn()
        .map_err(|e| format!("spawn gufo.exe: {e}"))?;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(180))
        .build()
        .map_err(|e| format!("reqwest client: {e}"))?;

    let synth_result: Result<Vec<String>, String> = async {
        let voices_url = format!("http://127.0.0.1:{}/v1/audio/voices", cfg.gufo_tts_port);
        let mut ready = false;
        for _ in 0..90 {
            if cancel.load(Ordering::Relaxed) {
                return Err("Cancelled by user during TTS startup.".to_string());
            }
            if let Ok(Some(st)) = child.try_wait() {
                return Err(format!("Gufo TTS exited early with status {st}"));
            }
            if let Ok(resp) = client.get(&voices_url).timeout(Duration::from_secs(2)).send().await {
                if resp.status().is_success() {
                    ready = true;
                    break;
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        if !ready {
            return Err("Gufo TTS did not become ready within 90s.".to_string());
        }

        log_fn(&format!(
            "Gufo Qwen3-TTS ready. Synthesizing {} sentence chunk(s)...",
            chunks.len()
        ));

        let sil_sent = work_dir.join("sil_sent.wav");
        let sil_para = work_dir.join("sil_para.wav");
        let sil_lead = work_dir.join("sil_lead.wav");
        run_ffmpeg(&[
            "-y", "-f", "lavfi", "-i", "anullsrc=r=24000:cl=mono", "-t", "0.22",
            sil_sent.to_str().unwrap(),
        ])?;
        run_ffmpeg(&[
            "-y", "-f", "lavfi", "-i", "anullsrc=r=24000:cl=mono", "-t", "0.45",
            sil_para.to_str().unwrap(),
        ])?;
        run_ffmpeg(&[
            "-y", "-f", "lavfi", "-i", "anullsrc=r=24000:cl=mono", "-t",
            &format!("{LEAD_IN_SEC:.2}"),
            sil_lead.to_str().unwrap(),
        ])?;

        let speech_url = format!("http://127.0.0.1:{}/v1/audio/speech", cfg.gufo_tts_port);
        let mut chunk_paths: Vec<std::path::PathBuf> = Vec::new();
        let mut para_ends: Vec<bool> = Vec::new();

        for (idx, (text, is_para_end)) in chunks.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err("Cancelled by user during TTS synthesis.".to_string());
            }
            let raw_chunk = work_dir.join(format!("chunk_{idx:03}_raw.wav"));
            let clean_chunk = work_dir.join(format!("chunk_{idx:03}_clean.wav"));

            let payload = json!({
                "model": "qwen3-tts-12hz-1.7b-base",
                "voice": "presenter",
                "input": text,
                "max_new_tokens": 520
            });
            let resp = client
                .post(&speech_url)
                .json(&payload)
                .send()
                .await
                .map_err(|e| format!("Gufo TTS request failed: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("Gufo TTS HTTP {}", resp.status()));
            }
            let bytes = resp.bytes().await.map_err(|e| format!("Gufo TTS read: {e}"))?;
            fs::write(&raw_chunk, &bytes).map_err(|e| format!("write raw chunk: {e}"))?;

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
            progress_fn(idx + 1, chunks.len());
            log_fn(&format!("TTS chunk {}/{} complete.", idx + 1, chunks.len()));
        }
        Ok(build_concat_lines(
            &chunk_paths,
            &para_ends,
            &sil_sent,
            &sil_para,
            &sil_lead,
        ))
    }
    .await;

    // Always terminate Gufo cleanly to release GPU memory
    let _ = child.kill();
    let _ = child.wait();

    let concat_lines = synth_result?;
    let concat_file = work_dir.join("concat.txt");
    fs::write(&concat_file, concat_lines.join("\n") + "\n")
        .map_err(|e| format!("write concat.txt: {e}"))?;

    let stitched = work_dir.join("stitched_24k.wav");
    run_ffmpeg(&[
        "-y", "-f", "concat", "-safe", "0", "-i", concat_file.to_str().unwrap(),
        "-c", "copy", stitched.to_str().unwrap(),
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
        "-y", "-i", stitched.to_str().unwrap(), "-af", &af,
        "-ar", "24000", "-ac", "1", out_wav_24k.to_str().unwrap(),
    ])?;
    run_ffmpeg(&[
        "-y", "-i", out_wav_24k.to_str().unwrap(),
        "-ar", "16000", "-ac", "1", out_wav_16k.to_str().unwrap(),
    ])?;

    let out = Command::new(config::ffprobe_exe())
        .args([
            "-v", "error", "-show_entries", "format=duration",
            "-of", "default=noprint_wrappers=1:nokey=1",
            out_wav_16k.to_str().unwrap(),
        ])
        .output()
        .map_err(|e| format!("ffprobe duration: {e}"))?;
    let dur: f64 = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .unwrap_or(0.0);
    log_fn(&format!("Mastered audio ready: {dur:.2}s (24 kHz + 16 kHz)."));
    Ok(dur)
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

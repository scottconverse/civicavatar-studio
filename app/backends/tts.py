import json
import os
import re
import subprocess
import threading
import time
import urllib.request
from pathlib import Path
from typing import Callable, List, Optional, Tuple

from ..config import GUFO_EXE, GUFO_MODELS_DIR, GUFO_TTS_PORT


def split_script_into_chunks(script_text: str, max_chars: int = 240) -> List[Tuple[str, bool]]:
    """
    Split text into clean sentence chunks while tracking paragraph breaks.
    Returns list of (sentence_text, is_paragraph_end).
    Short, clean sentence chunks prevent double-breathing and pacing drift.
    """
    paragraphs = [p.strip() for p in re.split(r"\n\s*\n+", script_text.strip()) if p.strip()]
    chunks: List[Tuple[str, bool]] = []
    for p in paragraphs:
        sents = [s.strip() for s in re.split(r"(?<=[.!?])\s+", p) if s.strip()]
        buf = ""
        for idx, s in enumerate(sents):
            is_last_in_para = idx == len(sents) - 1
            if buf and len(buf) + 1 + len(s) > max_chars:
                chunks.append((buf, False))
                buf = s
            else:
                buf = f"{buf} {s}".strip() if buf else s
            if is_last_in_para and buf:
                chunks.append((buf, True))
                buf = ""
        if buf:
            chunks.append((buf, True))
    return chunks


class GufoQwen3TTSBackend:
    name = "gufo-qwen3-tts-1.7b-base"

    def synthesize(
        self,
        script_text: str,
        ref_wav: Path,
        ref_txt: Path,
        work_dir: Path,
        out_wav_24k: Path,
        out_wav_16k: Path,
        pace: float = 0.94,
        level_audio: bool = True,
        trim_breaths: bool = True,
        cancel_event: Optional[threading.Event] = None,
        log_fn: Optional[Callable[[str], None]] = None,
        progress_fn: Optional[Callable[[int, int], None]] = None,
    ) -> float:
        def log(msg: str) -> None:
            if log_fn:
                log_fn(msg)

        chunks = split_script_into_chunks(script_text)
        if not chunks:
            raise ValueError("Script is empty.")

        work_dir.mkdir(parents=True, exist_ok=True)
        env = os.environ.copy()
        env["GUFO_MODELS_DIR"] = str(GUFO_MODELS_DIR)

        gufo_err = open(work_dir / "gufo_tts.log", "w", encoding="utf-8")
        proc = subprocess.Popen(
            [
                str(GUFO_EXE),
                "serve",
                "tts",
                "--host",
                "127.0.0.1",
                "--port",
                str(GUFO_TTS_PORT),
                "--model",
                "qwen3-tts",
                "--voice",
                f"presenter={ref_wav}",
                "--voice-text",
                f"presenter={ref_txt}",
                "--voice-lang",
                "presenter=English",
            ],
            env=env,
            stdout=gufo_err,
            stderr=subprocess.STDOUT,
        )

        try:
            # Wait for local Gufo HTTP server
            ready = False
            for _ in range(90):
                if cancel_event and cancel_event.is_set():
                    raise RuntimeError("Cancelled by user during TTS startup.")
                if proc.poll() is not None:
                    raise RuntimeError(f"Gufo TTS exited early with code {proc.returncode}")
                try:
                    with urllib.request.urlopen(
                        f"http://127.0.0.1:{GUFO_TTS_PORT}/v1/audio/voices", timeout=2
                    ) as r:
                        if r.status == 200:
                            ready = True
                            break
                except Exception:
                    time.sleep(1.0)
            if not ready:
                raise RuntimeError("Gufo TTS did not become ready within 90s.")

            log(f"Gufo Qwen3-TTS ready. Synthesizing {len(chunks)} sentence chunk(s)...")

            sil_sent = work_dir / "sil_sent.wav"
            sil_para = work_dir / "sil_para.wav"
            subprocess.run(
                ["ffmpeg", "-y", "-f", "lavfi", "-i", "anullsrc=r=24000:cl=mono", "-t", "0.22", str(sil_sent)],
                check=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            subprocess.run(
                ["ffmpeg", "-y", "-f", "lavfi", "-i", "anullsrc=r=24000:cl=mono", "-t", "0.45", str(sil_para)],
                check=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )

            concat_lines: List[str] = []
            for idx, (text, is_para_end) in enumerate(chunks):
                if cancel_event and cancel_event.is_set():
                    raise RuntimeError("Cancelled by user during TTS synthesis.")
                raw_chunk = work_dir / f"chunk_{idx:03d}_raw.wav"
                clean_chunk = work_dir / f"chunk_{idx:03d}_clean.wav"
                payload = json.dumps(
                    {
                        "model": "qwen3-tts-12hz-1.7b-base",
                        "voice": "presenter",
                        "input": text,
                        "max_new_tokens": 520,
                    }
                ).encode("utf-8")
                req = urllib.request.Request(
                    f"http://127.0.0.1:{GUFO_TTS_PORT}/v1/audio/speech",
                    data=payload,
                    headers={"Content-Type": "application/json"},
                    method="POST",
                )
                with urllib.request.urlopen(req, timeout=180) as resp:
                    raw_chunk.write_bytes(resp.read())

                # Trim leading/trailing breaths & excessive mid-sentence double-breath gaps
                af_parts: List[str] = []
                if trim_breaths:
                    af_parts.append(
                        "silenceremove=start_periods=1:start_duration=0.05:start_threshold=-40dB"
                        ":stop_periods=-1:stop_duration=0.32:stop_threshold=-40dB"
                    )
                if af_parts:
                    subprocess.run(
                        ["ffmpeg", "-y", "-i", str(raw_chunk), "-af", ",".join(af_parts), "-ar", "24000", "-ac", "1", str(clean_chunk)],
                        check=True,
                        stdout=subprocess.DEVNULL,
                        stderr=subprocess.DEVNULL,
                    )
                    # Fallback if aggressive trim emptied a tiny chunk
                    if clean_chunk.stat().st_size < 2000:
                        clean_chunk.write_bytes(raw_chunk.read_bytes())
                else:
                    clean_chunk = raw_chunk

                concat_lines.append(f"file '{clean_chunk.as_posix()}'")
                if idx < len(chunks) - 1:
                    pause_file = sil_para if is_para_end else sil_sent
                    concat_lines.append(f"file '{pause_file.as_posix()}'")

                if progress_fn:
                    progress_fn(idx + 1, len(chunks))
                log(f"TTS chunk {idx + 1}/{len(chunks)} complete.")
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except Exception:
                    proc.kill()
            gufo_err.close()

        # Stitch sentences + apply speaking pace (atempo) + broadcast audio leveling (loudnorm)
        concat_file = work_dir / "concat.txt"
        concat_file.write_text("\n".join(concat_lines) + "\n", encoding="ascii")
        stitched = work_dir / "stitched_24k.wav"
        subprocess.run(
            ["ffmpeg", "-y", "-f", "concat", "-safe", "0", "-i", str(concat_file), "-c", "copy", str(stitched)],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )

        master_filters: List[str] = []
        clamped_pace = max(0.75, min(1.25, float(pace)))
        if abs(clamped_pace - 1.0) > 0.005:
            master_filters.append(f"atempo={clamped_pace:.3f}")
        if level_audio:
            master_filters.extend(
                [
                    "highpass=f=75",
                    "acompressor=threshold=-18dB:ratio=2.5:attack=10:release=120",
                    "loudnorm=I=-15:TP=-1.5:LRA=7",
                ]
            )
        af_str = ",".join(master_filters) if master_filters else "anull"
        log(f"Mastering audio (pace={clamped_pace:.2f}x, level={level_audio}, trim_breaths={trim_breaths})...")
        subprocess.run(
            ["ffmpeg", "-y", "-i", str(stitched), "-af", af_str, "-ar", "24000", "-ac", "1", str(out_wav_24k)],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        subprocess.run(
            ["ffmpeg", "-y", "-i", str(out_wav_24k), "-ar", "16000", "-ac", "1", str(out_wav_16k)],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        dur = float(
            subprocess.check_output(
                [
                    "ffprobe",
                    "-v",
                    "error",
                    "-show_entries",
                    "format=duration",
                    "-of",
                    "default=noprint_wrappers=1:nokey=1",
                    str(out_wav_16k),
                ],
                text=True,
            ).strip()
        )
        log(f"Mastered audio ready: {dur:.2f}s (24 kHz + 16 kHz).")
        return dur

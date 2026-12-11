"""Pick the best voice reference clip (plus calm and energetic alternates)
from one long voice sample.

Qwen3-TTS clones a voice from a 10-15 s reference, so a 3-minute recording is
split into sentence-bounded candidates, each one is scored on the signal and
spoken words, the top candidates are clone-tested through Gufo TTS + ASR, and
the winners are written as::

    voice_ref_best.wav/.txt
    voice_ref_calm.wav/.txt
    voice_ref_energetic.wav/.txt
    voice_pick.json

Usage::

    python voice_pick.py <long audio> <out dir> [options]

Options: ``--gufo <gufo.exe>``, ``--aligner-dir <dir>``, ``--asr-port``,
``--tts-port``, ``--top``, ``--language``, ``--min-sec``, ``--max-sec``.

Run it with the halo venv Python (numpy) or uv; it shells out to ffmpeg/ffprobe
and to the aligner venv Python for forced alignment. The pure helpers below
(``sentence_units``, ``build_clips``, ``score_signals``, ``pick_roles``) have
no external dependency and are covered by ``test_voice_pick.py``.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import shutil
import socket
import subprocess
import sys
import time
import urllib.request
import uuid
import wave
from pathlib import Path

import numpy as np

# FFmpeg is called by full path when the app supplies one (sealed tools folder).
FFMPEG = os.environ.get("CIVICAVATAR_FFMPEG") or "ffmpeg"
FFPROBE = os.environ.get("CIVICAVATAR_FFPROBE") or "ffprobe"

SAMPLE_RATE = 16000
REF_RATE = 24000
MIN_CLIP_SEC = 8.0
MAX_CLIP_SEC = 15.0
TARGET_CLIP_SEC = 11.0
TOP_N = 5
SENTENCE_GAP_SEC = 0.55
CLONE_SENTENCE = (
    "The morning light came through the window as the city slowly woke up."
)

# Score weights (sum = 1.0).
W_CLIPPING = 0.20
W_LOUDNESS = 0.20
W_NOISE = 0.20
W_RATE = 0.15
W_SILENCE = 0.15
W_COVERAGE = 0.10

# Final pick: quality score plus how well a clone of it re-transcribes.
W_SCORE = 0.60
W_CLONE = 0.40

# A clip with a stumble may only win when every clean clip is this much worse.
DISFLUENCY_MARGIN = 0.15
FILLER_WORDS = {"um", "uh", "er", "erm", "hmm", "mm", "mmm", "ah", "eh"}
FILLER_PHRASES = [("you", "know")]


def log(msg: str) -> None:
    print(f"[voice_pick] {msg}", file=sys.stderr, flush=True)


# --------------------------------------------------------------------------- #
# Pure helpers: sentence units, clips, scores, roles
# --------------------------------------------------------------------------- #

def _is_sentence_end(word: dict) -> bool:
    text = str(word.get("word", "")).strip()
    return bool(text) and text[-1] in ".!?…"


def sentence_units(words: list[dict], gap_sec: float = SENTENCE_GAP_SEC) -> list[list[dict]]:
    """Group timed words into sentences: final punctuation or a real pause."""
    units: list[list[dict]] = []
    current: list[dict] = []
    for idx, word in enumerate(words):
        current.append(word)
        gap = 0.0
        if idx + 1 < len(words):
            gap = float(words[idx + 1]["start"]) - float(word["end"])
        if _is_sentence_end(word) or gap >= gap_sec:
            units.append(current)
            current = []
    if current:
        units.append(current)
    return units


def _clip_duration(words: list[dict]) -> float:
    return float(words[-1]["end"]) - float(words[0]["start"])


def build_clips(
    words: list[dict],
    min_sec: float = MIN_CLIP_SEC,
    max_sec: float = MAX_CLIP_SEC,
    target_sec: float = TARGET_CLIP_SEC,
) -> list[dict]:
    """Sentence-bounded candidate windows, each ``min_sec``..``max_sec`` long.

    A window ends on a sentence boundary when one fits. When no sentence fits
    (one sentence is longer than ``max_sec``) it ends on the word boundary
    closest to ``target_sec``, preferring the largest pause after the word, so
    a cut is never mid-word and lands in a pause where possible.
    """
    if not words:
        return []
    unit_ends: set[int] = set()
    start = 0
    for unit in sentence_units(words):
        start += len(unit)
        unit_ends.add(start - 1)

    clips: list[dict] = []
    start = 0
    while start < len(words):
        t0 = float(words[start]["start"])
        fits = [
            j
            for j in range(start, len(words))
            if min_sec <= float(words[j]["end"]) - t0 <= max_sec
        ]
        if not fits:
            break
        sentence_fits = [j for j in fits if j in unit_ends]
        pool = sentence_fits or fits

        def rank(j: int) -> tuple:
            gap = (
                float(words[j + 1]["start"]) - float(words[j]["end"])
                if j + 1 < len(words)
                else 0.0
            )
            dur = float(words[j]["end"]) - t0
            return (1 if j in unit_ends else 0, round(gap, 3), -abs(dur - target_sec))

        end = max(pool, key=rank)
        chunk = words[start : end + 1]
        clips.append(
            {
                "start": round(float(chunk[0]["start"]), 3),
                "end": round(float(chunk[-1]["end"]), 3),
                "duration": round(_clip_duration(chunk), 3),
                "text": " ".join(str(w.get("word", "")) for w in chunk).strip(),
                "words": chunk,
            }
        )
        start = end + 1
    return clips


def frame_db(samples: np.ndarray, sr: int, frame_ms: int = 25, hop_ms: int = 10) -> np.ndarray:
    """Short-time RMS in dBFS, one value per hop."""
    frame = max(1, int(sr * frame_ms / 1000))
    hop = max(1, int(sr * hop_ms / 1000))
    if len(samples) < frame:
        samples = np.pad(samples, (0, frame - len(samples)))
    count = 1 + (len(samples) - frame) // hop
    out = np.empty(count, dtype=np.float64)
    for i in range(count):
        seg = samples[i * hop : i * hop + frame].astype(np.float64)
        rms = math.sqrt(float(np.mean(seg * seg)) + 1e-12)
        out[i] = 20.0 * math.log10(rms + 1e-12)
    return np.maximum(out, -90.0)


def audio_metrics(samples: np.ndarray, sr: int, hop_ms: int = 10) -> dict:
    """Clipping, loudness, noise floor, silence runs and energy spread."""
    x = np.asarray(samples, dtype=np.float32)
    if x.size == 0:
        return {
            "clipping": 0.0,
            "rms_db": -90.0,
            "noise_floor_db": -90.0,
            "peak_db": -90.0,
            "longest_silence_sec": 0.0,
            "speech_ratio": 0.0,
            "energy_std_db": 0.0,
        }
    frames = frame_db(x, sr, hop_ms=hop_ms)
    rms_db = 20.0 * math.log10(math.sqrt(float(np.mean(x.astype(np.float64) ** 2))) + 1e-12)
    peak_db = 20.0 * math.log10(float(np.max(np.abs(x))) + 1e-12)
    noise = float(np.percentile(frames, 10))
    speech_threshold = max(noise + 10.0, -52.0)
    speech = frames > speech_threshold

    longest = 0
    run = 0
    for is_speech in speech:
        if is_speech:
            run = 0
        else:
            run += 1
            longest = max(longest, run)

    return {
        "clipping": round(float(np.mean(np.abs(x) >= 0.999)), 6),
        "rms_db": round(rms_db, 2),
        "noise_floor_db": round(noise, 2),
        "peak_db": round(peak_db, 2),
        "longest_silence_sec": round(longest * hop_ms / 1000.0, 3),
        "speech_ratio": round(float(np.mean(speech)), 3),
        "energy_std_db": round(float(np.std(frames[speech])), 2) if speech.any() else 0.0,
    }


def _clamp01(v: float) -> float:
    return max(0.0, min(1.0, v))


def score_signals(metrics: dict, word_count: int, duration: float) -> tuple[float, dict, list[str]]:
    """Weighted 0..1 quality score with the component scores and reasons."""
    clipping_score = _clamp01(1.0 - (metrics["clipping"] - 0.0005) / 0.005) if metrics["clipping"] > 0.0005 else 1.0
    loudness_score = _clamp01(1.0 - abs(metrics["rms_db"] + 22.0) / 14.0)
    noise_score = _clamp01((-30.0 - metrics["noise_floor_db"]) / 30.0)
    rate = word_count / duration if duration > 0 else 0.0
    rate_score = _clamp01(1.0 - abs(rate - 2.6) / 1.6)
    silence_score = _clamp01(1.0 - metrics["longest_silence_sec"] / 1.5)
    coverage_score = 1.0 if word_count > 0 else 0.0

    score = (
        W_CLIPPING * clipping_score
        + W_LOUDNESS * loudness_score
        + W_NOISE * noise_score
        + W_RATE * rate_score
        + W_SILENCE * silence_score
        + W_COVERAGE * coverage_score
    )
    parts = {
        "clipping": round(clipping_score, 3),
        "loudness": round(loudness_score, 3),
        "noise": round(noise_score, 3),
        "speech_rate": round(rate_score, 3),
        "silence": round(silence_score, 3),
        "coverage": round(coverage_score, 3),
    }
    reasons: list[str] = []
    if clipping_score < 1.0:
        reasons.append(f"clipped {metrics['clipping'] * 100:.2f}% of samples")
    if loudness_score < 0.7:
        reasons.append(f"loudness {metrics['rms_db']} dBFS")
    if noise_score < 0.7:
        reasons.append(f"noise floor {metrics['noise_floor_db']} dBFS")
    if rate_score < 0.6:
        reasons.append(f"{rate:.1f} words per second")
    if silence_score < 0.7:
        reasons.append(f"{metrics['longest_silence_sec']:.1f}s pause")
    return round(score, 4), parts, reasons


def pitch_statistics(samples: np.ndarray, sr: int, min_hz: float = 70.0, max_hz: float = 400.0) -> dict:
    """Autocorrelation F0 over voiced frames: median, spread, voiced ratio."""
    x = np.asarray(samples, dtype=np.float64)
    frame = max(1, int(sr * 0.04))
    hop = max(1, int(sr * 0.02))
    if len(x) < frame:
        return {"pitch_median_hz": 0.0, "pitch_std_hz": 0.0, "voiced_ratio": 0.0}
    lag_min = max(1, int(sr / max_hz))
    lag_max = min(frame - 1, int(sr / min_hz))
    f0s: list[float] = []
    total = 0
    for i in range(0, len(x) - frame + 1, hop):
        total += 1
        seg = x[i : i + frame]
        if math.sqrt(float(np.mean(seg * seg)) + 1e-12) < 10 ** (-48 / 20):
            continue
        seg = seg - np.mean(seg)
        corr = np.correlate(seg, seg, mode="full")[frame - 1 :]
        if corr[0] <= 0:
            continue
        window = corr[lag_min : lag_max + 1]
        if not len(window):
            continue
        lag = lag_min + int(np.argmax(window))
        if corr[lag] / corr[0] < 0.3:
            continue
        f0s.append(sr / lag)
    if len(f0s) < 3:
        return {"pitch_median_hz": 0.0, "pitch_std_hz": 0.0, "voiced_ratio": 0.0}
    arr = np.asarray(f0s)
    return {
        "pitch_median_hz": round(float(np.median(arr)), 1),
        "pitch_std_hz": round(float(np.std(arr)), 1),
        "voiced_ratio": round(len(f0s) / total, 3),
    }


def expressiveness(metrics: dict, pitch: dict) -> float:
    """Higher = more energetic delivery (pitch spread plus energy spread)."""
    return float(pitch.get("pitch_std_hz", 0.0)) / 10.0 + float(metrics.get("energy_std_db", 0.0))


def _tokens(text: str) -> list[str]:
    import re

    return re.findall(r"[a-z']+", text.lower())


def find_disfluencies(text: str) -> list[str]:
    """Stumbles in a candidate transcript: fillers and adjacent repeats.

    Catches filler words ("um", "uh", "er"), the phrase "you know", a word
    spoken twice in a row, and any 2-4 word phrase said twice next to itself
    ("some extraordinary some extraordinary"). Returns short human labels.
    """
    toks = _tokens(text)
    found: list[str] = []
    for i, tok in enumerate(toks):
        if tok in FILLER_WORDS:
            found.append(f"filler: {tok}")
    for phrase in FILLER_PHRASES:
        n = len(phrase)
        for i in range(len(toks) - n + 1):
            if tuple(toks[i : i + n]) == phrase:
                found.append(f"filler: {' '.join(phrase)}")
    for i in range(len(toks) - 1):
        if toks[i] == toks[i + 1]:
            found.append(f"repeat: {toks[i]}")
    for n in range(2, 5):
        for i in range(len(toks) - 2 * n + 1):
            if toks[i : i + n] == toks[i + n : i + 2 * n]:
                found.append(f"repeat: {' '.join(toks[i : i + n])}")
    seen: set[str] = set()
    unique: list[str] = []
    for label in found:
        if label not in seen:
            seen.add(label)
            unique.append(label)
    return unique


def _final_score(cand: dict) -> float:
    return float(cand.get("final_score", cand.get("score", 0.0)))


def _drop_stumbles(candidates: list[dict]) -> list[dict]:
    """Drop a stumble clip unless it beats every clean clip by the margin."""
    clean_scores = [_final_score(c) for c in candidates if not c.get("disfluencies")]
    if not clean_scores:
        return list(candidates)
    best_clean = max(clean_scores)
    return [
        c
        for c in candidates
        if not c.get("disfluencies")
        or _final_score(c) - best_clean > DISFLUENCY_MARGIN
    ]


def pick_roles(candidates: list[dict], good_fraction: float = 0.82) -> dict:
    """Best by final score; calm/energetic extremes among the good candidates.

    ``candidates`` items need ``final_score``/``score``, ``metrics`` and
    ``pitch``. Alternates avoid repeating the best when another good clip
    exists. A candidate with ``disfluencies`` is skipped whenever a clean
    candidate scores within ``DISFLUENCY_MARGIN`` of it.
    """
    if not candidates:
        return {"best": None, "calm": None, "energetic": None}
    eligible = _drop_stumbles(candidates)
    best = max(eligible, key=_final_score)
    good = [c for c in eligible if c.get("score", 0.0) >= good_fraction * best.get("score", 0.0)]
    if len(good) < 2:
        good = sorted(eligible, key=_final_score, reverse=True)[:3]
    pool = [c for c in good if c is not best] or good
    calm = min(pool, key=lambda c: expressiveness(c["metrics"], c["pitch"]))
    energetic = max(pool, key=lambda c: expressiveness(c["metrics"], c["pitch"]))
    return {"best": best, "calm": calm, "energetic": energetic}


# --------------------------------------------------------------------------- #
# I/O and external tools
# --------------------------------------------------------------------------- #

def run(cmd: list[str], **kwargs) -> subprocess.CompletedProcess:
    return subprocess.run(cmd, capture_output=True, text=True, **kwargs)


def decode_16k(src: Path, out: Path) -> None:
    res = run(
        [
            FFMPEG, "-y", "-v", "error", "-i", str(src),
            "-vn", "-ac", "1", "-ar", str(SAMPLE_RATE), str(out),
        ]
    )
    if res.returncode != 0:
        raise RuntimeError(f"ffmpeg could not decode {src}: {res.stderr.strip()}")


def read_wav(path: Path) -> tuple[np.ndarray, int]:
    with wave.open(str(path), "rb") as w:
        sr = w.getframerate()
        channels = w.getnchannels()
        width = w.getsampwidth()
        raw = w.readframes(w.getnframes())
    if width != 2:
        raise RuntimeError(f"{path} is not 16-bit PCM")
    data = np.frombuffer(raw, dtype="<i2").astype(np.float32) / 32768.0
    if channels > 1:
        data = data.reshape(-1, channels).mean(axis=1)
    return data, sr


def probe_duration(path: Path) -> float:
    res = run(
        [
            FFPROBE, "-v", "error", "-show_entries", "format=duration",
            "-of", "default=noprint_wrappers=1:nokey=1", str(path),
        ]
    )
    try:
        return float(res.stdout.strip())
    except ValueError:
        raise RuntimeError(f"ffprobe could not read {path}: {res.stderr.strip()}")


def export_ref(src: Path, start: float, end: float, out_wav: Path, text: str) -> None:
    dur = max(0.4, end - start)
    res = run(
        [
            FFMPEG, "-y", "-v", "error", "-ss", f"{start:.3f}", "-t", f"{dur:.3f}",
            "-i", str(src), "-vn",
            "-af", "highpass=f=75,loudnorm=I=-16:TP=-1.5:LRA=7",
            "-ar", str(REF_RATE), "-ac", "1", str(out_wav),
        ]
    )
    if res.returncode != 0:
        raise RuntimeError(f"ffmpeg export failed: {res.stderr.strip()}")
    out_wav.with_suffix(".txt").write_text(text, encoding="utf-8")


def backup_once(path: Path, suffix: str) -> None:
    if not path.exists():
        return
    dest = path.with_name(path.stem + suffix + path.suffix)
    if not dest.exists():
        shutil.copy2(path, dest)
        log(f"kept the old file as {dest.name}")


def transcribe_full(gufo: Path, models_dir: Path, sample16k: Path, work: Path) -> str:
    res = run(
        [str(gufo), "transcribe", "--model", "qwen3-asr", "--audio", str(sample16k), "--format", "json"],
        timeout=900,
        env={**os.environ, "GUFO_MODELS_DIR": str(models_dir)},
    )
    if res.returncode != 0:
        raise RuntimeError(f"Gufo ASR failed: {res.stderr.strip()[-800:]}")
    payload = json.loads(res.stdout)
    text = str(payload.get("text", "")).strip()
    if not text:
        raise RuntimeError("Gufo ASR returned an empty transcript")
    (work / "transcript.txt").write_text(text, encoding="utf-8")
    return text


def align_words(aligner_dir: Path, wav: Path, transcript: Path, language: str, out_json: Path) -> list[dict]:
    aligner_python = aligner_dir / "venv" / "Scripts" / "python.exe"
    core = Path(__file__).with_name("twin_core.py")
    res = run(
        [str(aligner_python), str(core), "align", str(wav), str(transcript), language, str(out_json)],
        timeout=1800,
        env={**os.environ, "HIP_VISIBLE_DEVICES": "-1", "CUDA_VISIBLE_DEVICES": "-1"},
    )
    if res.returncode != 0:
        raise RuntimeError(f"forced alignment failed: {res.stderr.strip()[-800:]}")
    return json.loads(out_json.read_text(encoding="utf-8"))["words"]


# --------------------------------------------------------------------------- #
# Gufo TTS / ASR over HTTP (one model load each)
# --------------------------------------------------------------------------- #

def free_port(preferred: int) -> int:
    for port in [preferred, *range(preferred + 1, preferred + 5)]:
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
            try:
                s.bind(("127.0.0.1", port))
                return port
            except OSError:
                continue
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait_http(url: str, seconds: float, child: subprocess.Popen) -> None:
    deadline = time.time() + seconds
    while time.time() < deadline:
        if child.poll() is not None:
            raise RuntimeError("Gufo server exited before it was ready")
        try:
            with urllib.request.urlopen(url, timeout=2) as resp:
                if resp.status == 200:
                    return
        except Exception:
            time.sleep(1.0)
    raise RuntimeError(f"Gufo server did not answer {url} within {seconds:.0f}s")


def spawn_gufo_server(
    gufo: Path, models_dir: Path, args: list[str], log_path: Path
) -> subprocess.Popen:
    logf = open(log_path, "w", encoding="utf-8")
    return subprocess.Popen(
        [str(gufo), *args],
        stdout=logf,
        stderr=logf,
        env={**os.environ, "GUFO_MODELS_DIR": str(models_dir)},
    )


def post_multipart(url: str, fields: dict, file_field: str, file_path: Path, timeout: float) -> dict:
    boundary = uuid.uuid4().hex
    body = bytearray()
    for name, value in fields.items():
        body += f"--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n".encode()
    data = file_path.read_bytes()
    body += (
        f"--{boundary}\r\nContent-Disposition: form-data; name=\"{file_field}\"; "
        f"filename=\"{file_path.name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
    ).encode()
    body += data + b"\r\n"
    body += f"--{boundary}--\r\n".encode()
    req = urllib.request.Request(
        url,
        data=bytes(body),
        headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
    )
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return json.loads(resp.read().decode("utf-8"))


def clone_test(
    gufo: Path, models_dir: Path, ref_wav: Path, ref_txt: Path, work: Path, index: int,
    tts_port: int, asr_port: int, language: str,
) -> dict:
    """Synthesize one fixed sentence with ``ref_wav`` and re-transcribe it."""
    out_wav = work / f"clone_{index:02d}.wav"
    port = free_port(tts_port)
    child = spawn_gufo_server(
        gufo,
        models_dir,
        [
            "serve", "tts", "--host", "127.0.0.1", "--port", str(port),
            "--model", "qwen3-tts",
            "--voice", f"presenter={ref_wav}",
            "--voice-text", f"presenter={ref_txt}",
            "--voice-lang", f"presenter={language}",
        ],
        work / f"tts_{index:02d}.log",
    )
    try:
        wait_http(f"http://127.0.0.1:{port}/v1/audio/voices", 240.0, child)
        payload = json.dumps(
            {
                "model": "qwen3-tts-12hz-1.7b-base",
                "voice": "presenter",
                "input": CLONE_SENTENCE,
                "max_new_tokens": 200,
            }
        ).encode()
        req = urllib.request.Request(
            f"http://127.0.0.1:{port}/v1/audio/speech",
            data=payload,
            headers={"Content-Type": "application/json"},
        )
        with urllib.request.urlopen(req, timeout=300) as resp:
            out_wav.write_bytes(resp.read())
    finally:
        child.kill()
        child.wait(timeout=30)

    heard = post_multipart(
        f"http://127.0.0.1:{asr_port}/v1/audio/transcriptions",
        {"model": "qwen3-asr-1.7b"},
        "file",
        out_wav,
        timeout=300,
    )
    return {"sentence": CLONE_SENTENCE, "heard": str(heard.get("text", "")).strip()}


def word_match_percent(reference: str, hypothesis: str) -> float:
    import difflib

    def norm(text: str) -> list[str]:
        import re

        return re.findall(r"[^\W_]+(?:['’][^\W_]+)?", text.lower(), re.UNICODE)

    ref = norm(reference)
    hyp = norm(hypothesis)
    if not ref:
        return 0.0
    return round(100.0 * difflib.SequenceMatcher(None, ref, hyp).ratio(), 2)


# --------------------------------------------------------------------------- #
# Main pipeline
# --------------------------------------------------------------------------- #

def pick(sample: Path, out_dir: Path, opts: argparse.Namespace) -> dict:
    started = time.time()
    out_dir.mkdir(parents=True, exist_ok=True)
    work = Path(opts.work_dir) if opts.work_dir else out_dir / "voice_pick_work"
    work.mkdir(parents=True, exist_ok=True)

    sample = Path(sample).resolve()
    log(f"sample: {sample} ({probe_duration(sample):.1f}s)")

    sample16k = work / "sample_16k.wav"
    decode_16k(sample, sample16k)
    audio, sr = read_wav(sample16k)
    duration = len(audio) / sr
    log(f"decoded {duration:.1f}s at {sr} Hz")

    log("transcribing the whole sample (Gufo ASR)...")
    transcript = transcribe_full(Path(opts.gufo), Path(opts.gufo_models), sample16k, work)

    log("aligning words (Qwen3-ForcedAligner, CPU)...")
    raw_words = align_words(
        Path(opts.aligner_dir), sample16k, work / "transcript.txt", opts.language,
        work / "words.json",
    )
    here = str(Path(__file__).parent)
    if here not in sys.path:
        sys.path.insert(0, here)
    import twin_core

    words = twin_core.restore_punctuation(raw_words, transcript)
    clips = build_clips(words, opts.min_sec, opts.max_sec)
    log(f"{len(words)} words -> {len(clips)} candidates ({opts.min_sec:g}-{opts.max_sec:g}s)")

    candidates: list[dict] = []
    for idx, clip in enumerate(clips):
        seg = audio[int(clip["start"] * sr) : int(clip["end"] * sr)]
        metrics = audio_metrics(seg, sr)
        pitch = pitch_statistics(seg, sr)
        score, parts, reasons = score_signals(metrics, len(clip["words"]), clip["duration"])
        disfluencies = find_disfluencies(clip["text"])
        candidates.append(
            {
                "index": idx,
                "start": clip["start"],
                "end": clip["end"],
                "duration": clip["duration"],
                "text": clip["text"],
                "words": len(clip["words"]),
                "score": score,
                "score_parts": parts,
                "reasons": reasons,
                "disfluencies": disfluencies,
                "metrics": metrics,
                "pitch": pitch,
                "expressiveness": round(expressiveness(metrics, pitch), 3),
            }
        )
    candidates.sort(key=lambda c: c["score"], reverse=True)
    if not candidates:
        raise RuntimeError("No 8-15 s candidate could be cut from the sample")
    top = candidates[: opts.top]

    log(f"clone-testing the top {len(top)} candidates (Gufo TTS + ASR)...")
    asr_port = free_port(opts.asr_port)
    asr_child = spawn_gufo_server(
        Path(opts.gufo),
        Path(opts.gufo_models),
        ["serve", "asr", "--model", "qwen3-asr", "--host", "127.0.0.1", "--port", str(asr_port)],
        work / "asr_server.log",
    )
    try:
        wait_http(f"http://127.0.0.1:{asr_port}/v1/models", 240.0, asr_child)
        for pos, cand in enumerate(top):
            ref_wav = work / f"candidate_{cand['index']:02d}.wav"
            export_ref(sample, cand["start"], cand["end"], ref_wav, cand["text"])
            test = clone_test(
                Path(opts.gufo), Path(opts.gufo_models), ref_wav,
                ref_wav.with_suffix(".txt"), work,
                cand["index"], opts.tts_port, asr_port, opts.language,
            )
            test["word_match"] = word_match_percent(CLONE_SENTENCE, test["heard"])
            cand["clone_test"] = test
            cand["final_score"] = round(
                W_SCORE * cand["score"] + W_CLONE * (test["word_match"] / 100.0), 4
            )
            log(f"  candidate {cand['index']} ({cand['start']:.1f}-{cand['end']:.1f}s): "
                f"score {cand['score']:.2f}, clone word match {test['word_match']:.0f}%")
    finally:
        asr_child.kill()
        asr_child.wait(timeout=30)

    for cand in candidates:
        if "final_score" not in cand:
            cand["final_score"] = cand["score"]
    roles = pick_roles(top)
    if roles["best"] is None:
        raise RuntimeError("No candidate survived the clone test")

    picks = {
        "best": roles["best"],
        "calm": roles["calm"],
        "energetic": roles["energetic"],
    }
    for name, cand in picks.items():
        if cand is not None and name in ("calm", "energetic"):
            cand["why"] = (
                "lowest pitch/energy spread among the good clips"
                if name == "calm"
                else "highest pitch/energy spread among the good clips"
            )
    roles["best"]["why"] = "highest combined quality score and clone word match"

    # Keep the old references, then write the three new ones.
    backup_once(out_dir / "voice_ref_calm.wav", ".before-pick")
    backup_once(out_dir / "voice_ref_calm.txt", ".before-pick")
    backup_once(out_dir / "voice_ref_best.wav", ".before-pick")

    written = {}
    for name, cand in picks.items():
        if cand is None:
            continue
        wav = out_dir / f"voice_ref_{name}.wav"
        export_ref(sample, cand["start"], cand["end"], wav, cand["text"])
        written[name] = {
            "wav": str(wav),
            "txt": str(wav.with_suffix(".txt")),
            "start": cand["start"],
            "end": cand["end"],
            "duration": cand["duration"],
            "text": cand["text"],
            "score": cand["score"],
            "final_score": cand.get("final_score"),
            "clone_word_match": cand.get("clone_test", {}).get("word_match"),
            "disfluencies": cand.get("disfluencies", []),
        }
        log(f"{name}: {cand['start']:.2f}-{cand['end']:.2f}s ({cand['duration']:.2f}s) {cand['text'][:60]}")

    result = {
        "schema": "civicavatar.voice_pick.v1",
        "sample": str(sample),
        "sample_seconds": round(duration, 2),
        "engine": {
            "asr": "gufo qwen3-asr",
            "aligner": "Qwen3-ForcedAligner-0.6B",
            "clone": "gufo qwen3-tts",
            "clone_sentence": CLONE_SENTENCE,
        },
        "settings": {
            "min_sec": opts.min_sec,
            "max_sec": opts.max_sec,
            "top": opts.top,
            "language": opts.language,
            "weights": {
                "clipping": W_CLIPPING, "loudness": W_LOUDNESS, "noise": W_NOISE,
                "speech_rate": W_RATE, "silence": W_SILENCE, "coverage": W_COVERAGE,
                "final_score": W_SCORE, "clone_match": W_CLONE,
            },
        },
        "transcript": transcript,
        "written": written,
        "picks": {
            name: {
                "index": c["index"],
                "start": c["start"],
                "end": c["end"],
                "duration": c["duration"],
                "text": c["text"],
                "score": c["score"],
                "final_score": c.get("final_score"),
                "clone_word_match": c.get("clone_test", {}).get("word_match"),
                "disfluencies": c.get("disfluencies", []),
                "expressiveness": c["expressiveness"],
                "why": c.get("why", ""),
            }
            for name, c in picks.items()
            if c is not None
        },
        "candidates": [
            {k: v for k, v in c.items() if k != "words"} for c in candidates
        ],
        "seconds_taken": round(time.time() - started, 1),
    }
    (out_dir / "voice_pick.json").write_text(
        json.dumps(result, indent=1, ensure_ascii=False), encoding="utf-8"
    )
    log(f"done in {result['seconds_taken']:.0f}s -> {out_dir / 'voice_pick.json'}")
    return result


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Pick voice reference clips from a long sample")
    parser.add_argument("sample", help="long audio file (any format ffmpeg reads)")
    parser.add_argument("out_dir", help="folder for voice_ref_*.wav/.txt and voice_pick.json")
    parser.add_argument("--work-dir", default="")
    parser.add_argument("--gufo", default=os.environ.get("CIVICAVATAR_GUFO_EXE", ""))
    parser.add_argument(
        "--gufo-models",
        default=os.environ.get("GUFO_MODELS_DIR", ""),
    )
    parser.add_argument(
        "--aligner-dir",
        default=os.environ.get("CIVICAVATAR_ALIGNER_DIR", ""),
    )
    parser.add_argument("--asr-port", type=int, default=18896)
    parser.add_argument("--tts-port", type=int, default=18897)
    parser.add_argument("--top", type=int, default=TOP_N)
    parser.add_argument("--language", default="English")
    parser.add_argument("--min-sec", type=float, default=MIN_CLIP_SEC)
    parser.add_argument("--max-sec", type=float, default=MAX_CLIP_SEC)
    opts = parser.parse_args(argv)
    missing = [
        flag
        for flag, value in (
            ("--gufo or CIVICAVATAR_GUFO_EXE", opts.gufo),
            ("--gufo-models or GUFO_MODELS_DIR", opts.gufo_models),
            ("--aligner-dir or CIVICAVATAR_ALIGNER_DIR", opts.aligner_dir),
        )
        if not value
    ]
    if missing:
        parser.error("missing path: " + ", ".join(missing))
    result = pick(Path(opts.sample), Path(opts.out_dir), opts)
    print(json.dumps({"best": result["picks"]["best"], "written": result["written"]}, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())

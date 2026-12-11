"""Video Twin core: pure helpers plus the two small Python entry points.

The app (Rust) and ``tools/twin_pipeline.py`` both import the pure functions
from here, so segment math, caption grouping and ASS formatting have one copy.

Command line (run with any Python 3.11+ for ``captions``; the aligner venv
Python for ``align``, which needs torch + transformers)::

    python twin_core.py align <wav> <transcript-file> <language> <out.json>
    python twin_core.py captions <words.json> <transcript-file> <out.srt> <out.vtt> <out.ass>

Alignment model folder: ``CIVICAVATAR_ALIGNER_DIR`` (the app sets it from
`<tools>/aligner`), model at ``models/Qwen3-ForcedAligner-0.6B-hf``.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import re
import sys
import time
from pathlib import Path

FPS = 25
CAPTION_MAX_WORDS = 7

HIGHLIGHT_COLOR = r"{\c&H00FFFF&}"  # yellow (ASS is BGR)
RESET_COLOR = r"{\c&HFFFFFF&}"

ALIGNER_DIR = Path(
    os.environ.get(
        "CIVICAVATAR_ALIGNER_DIR",
        str(Path(__file__).resolve().parent.parent / "tools" / "aligner"),
    )
)
ALIGNER_MODEL = ALIGNER_DIR / "models" / "Qwen3-ForcedAligner-0.6B-hf"


class StageError(RuntimeError):
    """A pipeline stage failed; the message is shown to the user."""


# --------------------------------------------------------------------------- #
# Pure helpers
# --------------------------------------------------------------------------- #

def build_segment_plan(footage_start: float, footage_end: float, needed: float,
                       fps: int = FPS) -> list[dict]:
    """Split ``needed`` seconds into plays of ``[footage_start, footage_end]``.

    The first play is forward. When more time is needed than the footage holds,
    the same range plays backward (ping-pong), then forward again, and so on.
    Every piece covers the whole available range except the last, partial one.
    """
    if needed <= 0:
        raise ValueError("needed must be > 0")
    available = footage_end - footage_start
    if available <= 0:
        raise ValueError("footage_end must be > footage_start")

    # Round up to whole frames so the video is never shorter than the audio.
    frames = max(1, math.ceil(needed * fps - 1e-9))
    total = frames / fps

    pieces: list[dict] = []
    used = 0.0
    reverse = False
    while used < total - 1e-9:
        take = min(available, total - used)
        pieces.append({
            "src_start": footage_start,
            "src_end": footage_start + take,
            "reverse": reverse,
            "duration": take,
        })
        used += take
        reverse = not reverse
    return pieces


def plan_duration(pieces: list[dict]) -> float:
    return sum(p["duration"] for p in pieces)


def restore_punctuation(words: list[dict], reference: str) -> list[dict]:
    """Copy punctuation from the script onto aligned words (the aligner drops it)."""
    ref_tokens = reference.split()
    restored: list[dict] = []
    ri = 0
    for word in words:
        norm = normalize_words(word.get("word", ""))
        text = str(word.get("word", ""))
        while ri < len(ref_tokens) and normalize_words(ref_tokens[ri]) != norm:
            ri += 1
        if ri < len(ref_tokens):
            match = re.search(r"[.!?,;:…]+$", ref_tokens[ri])
            if match and not re.search(r"[.!?,;:…]$", text):
                text += match.group(0)
            ri += 1
        restored.append({**word, "word": text})
    return restored


def split_caption_lines(words: list[dict], max_words: int = CAPTION_MAX_WORDS) -> list[list[dict]]:
    """Group timed words into caption lines, max ``max_words``, break on . ! ?"""
    lines: list[list[dict]] = []
    current: list[dict] = []
    for word in words:
        current.append(word)
        text = str(word.get("word", "")).strip()
        if len(current) >= max_words or (text and text[-1] in ".!?…"):
            lines.append(current)
            current = []
    if current:
        lines.append(current)
    return lines


def words_to_cues(words: list[dict], max_words: int = CAPTION_MAX_WORDS) -> list[dict]:
    cues = []
    for line in split_caption_lines(words, max_words):
        cues.append({
            "start": float(line[0]["start"]),
            "end": float(line[-1]["end"]),
            "words": line,
        })
    return cues


def format_timestamp(seconds: float, sep: str = ",") -> str:
    seconds = max(0.0, float(seconds))
    total_ms = round(seconds * 1000)
    hours, rem = divmod(total_ms, 3_600_000)
    minutes, rem = divmod(rem, 60_000)
    secs, ms = divmod(rem, 1000)
    return f"{hours:02d}:{minutes:02d}:{secs:02d}{sep}{ms:03d}"


def _caption_text(line: list[dict]) -> str:
    return " ".join(str(w.get("word", "")).replace("\n", " ") for w in line).strip()


def format_srt(cues: list[dict]) -> str:
    blocks = []
    for idx, cue in enumerate(cues, start=1):
        blocks.append(
            f"{idx}\n{format_timestamp(cue['start'])} --> {format_timestamp(cue['end'])}\n"
            f"{_caption_text(cue['words'])}\n"
        )
    return "\n".join(blocks) + ("\n" if blocks else "")


def format_vtt(cues: list[dict]) -> str:
    blocks = ["WEBVTT\n"]
    for cue in cues:
        blocks.append(
            f"{format_timestamp(cue['start'], '.')} --> {format_timestamp(cue['end'], '.')}\n"
            f"{_caption_text(cue['words'])}\n"
        )
    return "\n".join(blocks)


def ass_escape(text: str) -> str:
    """Escape text for an ASS Dialogue line."""
    text = str(text)
    text = text.replace("\\", "\\\\")
    text = text.replace("{", "\\{").replace("}", "\\}")
    text = text.replace("\r\n", "\n").replace("\r", "\n").replace("\n", "\\N")
    return text


def ass_time(seconds: float) -> str:
    seconds = max(0.0, float(seconds))
    total_cs = round(seconds * 100)
    hours, rem = divmod(total_cs, 360_000)
    minutes, rem = divmod(rem, 6000)
    secs, cs = divmod(rem, 100)
    return f"{hours}:{minutes:02d}:{secs:02d}.{cs:02d}"


ASS_HEADER = """[Script Info]
ScriptType: v4.00+
PlayResX: 1920
PlayResY: 1080
WrapStyle: 2
ScaledBorderAndShadow: yes

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Caption,Arial,64,&H00FFFFFF,&H00FFFFFF,&H00000000,&H80000000,1,0,0,0,100,100,0,0,1,4,0,2,90,90,60,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
"""


def build_ass(cues: list[dict]) -> str:
    """Base line events plus one highlight layer per current word."""
    events = []
    for cue in cues:
        line_text = " ".join(ass_escape(w.get("word", "")) for w in cue["words"])
        events.append(
            f"Dialogue: 0,{ass_time(cue['start'])},{ass_time(cue['end'])},Caption,,0,0,0,,{line_text}"
        )
        for idx, word in enumerate(cue["words"]):
            highlighted = []
            for j, w in enumerate(cue["words"]):
                escaped = ass_escape(w.get("word", ""))
                if j == idx:
                    highlighted.append(f"{HIGHLIGHT_COLOR}{escaped}{RESET_COLOR}")
                else:
                    highlighted.append(escaped)
            events.append(
                f"Dialogue: 1,{ass_time(word['start'])},{ass_time(word['end'])},Caption,,0,0,0,,"
                + " ".join(highlighted)
            )
    return ASS_HEADER + "\n".join(events) + "\n"


def ffmpeg_filter_path(path: Path | str) -> str:
    """Path usable inside an ffmpeg filter argument (ass=...)."""
    text = str(path).replace("\\", "/")
    text = text.replace(":", r"\:")
    text = text.replace("'", r"\'")
    return text


def normalize_words(text: str) -> list[str]:
    return re.findall(r"[^\W_]+(?:['’][^\W_]+)?", text.lower(), re.UNICODE)


def word_match_percent(reference: str, hypothesis: str) -> float:
    import difflib

    ref = normalize_words(reference)
    hyp = normalize_words(hypothesis)
    if not ref:
        return 0.0
    return round(100.0 * difflib.SequenceMatcher(None, ref, hyp).ratio(), 2)


def split_sentences(text: str, max_chars: int = 240) -> list[str]:
    """Sentence chunks, mirroring rust-app/src/tts.rs split behaviour."""
    text = re.sub(r"\s+", " ", text).strip()
    if not text:
        return []
    sentences = re.split(r"(?<=[.!?])\s+", text)
    chunks: list[str] = []
    buf = ""
    for sentence in sentences:
        sentence = sentence.strip()
        if not sentence:
            continue
        if buf and len(buf) + 1 + len(sentence) > max_chars:
            chunks.append(buf)
            buf = sentence
        else:
            buf = f"{buf} {sentence}".strip()
    if buf:
        chunks.append(buf)
    return chunks


# --------------------------------------------------------------------------- #
# Captions from an alignment result
# --------------------------------------------------------------------------- #

def captions_for_transcript(words: list[dict], transcript: str) -> dict:
    """Turn raw aligner words into the three caption files' contents."""
    cues = words_to_cues(restore_punctuation(words, transcript))
    return {
        "srt": format_srt(cues),
        "vtt": format_vtt(cues),
        "ass": build_ass(cues),
        "words": len(words),
        "cues": len(cues),
    }


def write_captions(words_json: Path, transcript: str,
                   out_srt: Path, out_vtt: Path, out_ass: Path) -> dict:
    words = json.loads(Path(words_json).read_text(encoding="utf-8"))["words"]
    files = captions_for_transcript(words, transcript)
    Path(out_srt).write_text(files["srt"], encoding="utf-8")
    Path(out_vtt).write_text(files["vtt"], encoding="utf-8")
    Path(out_ass).write_text(files["ass"], encoding="utf-8")
    return {"words": files["words"], "cues": files["cues"]}


# --------------------------------------------------------------------------- #
# Forced alignment (aligner venv Python: torch + transformers)
# --------------------------------------------------------------------------- #

def align_words(wav: str | Path, transcript: str, language: str, out: str | Path) -> int:
    """Run Qwen3-ForcedAligner on CPU and write ``{"words": [...]}`` to ``out``."""
    os.environ.setdefault("HIP_VISIBLE_DEVICES", "-1")
    os.environ.setdefault("CUDA_VISIBLE_DEVICES", "-1")
    import torch
    from transformers import AutoModelForTokenClassification, AutoProcessor

    started = time.time()
    processor = AutoProcessor.from_pretrained(str(ALIGNER_MODEL))
    model = AutoModelForTokenClassification.from_pretrained(
        str(ALIGNER_MODEL), dtype=torch.float32, device_map="cpu"
    ).eval()
    inputs, word_lists = processor.prepare_forced_aligner_inputs(
        audio=str(wav), transcript=transcript, language=language
    )
    inputs = inputs.to(model.device, model.dtype)
    with torch.inference_mode():
        outputs = model(**inputs)
    stamps = processor.decode_forced_alignment(
        logits=outputs.logits,
        input_ids=inputs["input_ids"],
        word_lists=word_lists,
        timestamp_token_id=model.config.timestamp_token_id,
    )[0]
    words = [
        {"word": x["text"], "start": float(x["start_time"]), "end": float(x["end_time"])}
        for x in stamps
    ]
    Path(out).write_text(
        json.dumps({"audio": str(wav), "language": language,
                    "seconds": round(time.time() - started, 2), "words": words},
                   indent=1, ensure_ascii=False),
        encoding="utf-8",
    )
    print(json.dumps({"words": len(words), "seconds": round(time.time() - started, 2)}),
          flush=True)
    return 0


# --------------------------------------------------------------------------- #
# CLI
# --------------------------------------------------------------------------- #

def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Video Twin core helpers")
    sub = parser.add_subparsers(dest="cmd", required=True)

    align_p = sub.add_parser("align", help="forced alignment (aligner venv)")
    align_p.add_argument("wav")
    align_p.add_argument("transcript_file")
    align_p.add_argument("language")
    align_p.add_argument("out")

    cap_p = sub.add_parser("captions", help="words.json -> srt/vtt/ass")
    cap_p.add_argument("words_json")
    cap_p.add_argument("transcript_file")
    cap_p.add_argument("out_srt")
    cap_p.add_argument("out_vtt")
    cap_p.add_argument("out_ass")

    args = parser.parse_args(argv)
    if args.cmd == "align":
        transcript = Path(args.transcript_file).read_text(encoding="utf-8")
        return align_words(args.wav, transcript, args.language, args.out)
    transcript = Path(args.transcript_file).read_text(encoding="utf-8")
    result = write_captions(Path(args.words_json), transcript,
                            Path(args.out_srt), Path(args.out_vtt), Path(args.out_ass))
    print(json.dumps(result), flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())

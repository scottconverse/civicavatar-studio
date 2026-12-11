import json
import math
import os
import re
import subprocess
import threading
from pathlib import Path
from typing import Callable, Optional, Tuple

from ..config import FLASHHEAD_CKPT_DIR, FLASHHEAD_PYTHON, FLASHHEAD_REPO, WAV2VEC_DIR

CHUNK_RE = re.compile(r"Generate video chunk-(\d+) done")
VRAM_RE = re.compile(r"Peak accelerator tensor memory:\s*([0-9.]+)\s*GiB")


def verify_mp4(mp4_path: Path) -> Tuple[bool, float, str]:
    if not mp4_path.exists() or mp4_path.stat().st_size < 10_000:
        return False, 0.0, "Output MP4 missing or too small."
    out = subprocess.check_output(
        [
            "ffprobe",
            "-v",
            "error",
            "-show_entries",
            "format=duration:stream=codec_type,codec_name,width,height",
            "-of",
            "json",
            str(mp4_path),
        ],
        text=True,
    )
    data = json.loads(out)
    streams = data.get("streams", [])
    has_video = any(s.get("codec_type") == "video" for s in streams)
    has_audio = any(s.get("codec_type") == "audio" for s in streams)
    dur = float(data.get("format", {}).get("duration", 0.0) or 0.0)
    if not (has_video and has_audio and dur > 0.5):
        return False, dur, f"Invalid streams: video={has_video}, audio={has_audio}, dur={dur}"
    return True, dur, "OK"


class SoulXFlashHeadLiteBackend:
    name = "soulx-flashhead-1.3b-lite-rocm"

    def render(
        self,
        portrait_path: Path,
        audio_16k_path: Path,
        output_mp4: Path,
        audio_duration_sec: float,
        cancel_event: Optional[threading.Event] = None,
        log_fn: Optional[Callable[[str], None]] = None,
        progress_fn: Optional[Callable[[int, int, Optional[float]], None]] = None,
    ) -> Tuple[float, Optional[float]]:
        def log(msg: str) -> None:
            if log_fn:
                log_fn(msg)

        est_chunks = max(1, math.ceil((audio_duration_sec * 25.0) / 24.0))
        output_mp4.parent.mkdir(parents=True, exist_ok=True)

        env = os.environ.copy()
        env["HIP_VISIBLE_DEVICES"] = "0"
        env["TORCH_ROCM_AOTRITON_ENABLE_EXPERIMENTAL"] = "1"
        env.pop("PYTORCH_TUNABLEOP_ENABLED", None)
        env.pop("PYTORCH_TUNABLEOP_TUNING", None)

        cmd = [
            str(FLASHHEAD_PYTHON),
            "generate_video.py",
            "--ckpt_dir",
            str(FLASHHEAD_CKPT_DIR),
            "--wav2vec_dir",
            str(WAV2VEC_DIR),
            "--model_type",
            "lite",
            "--cond_image",
            str(portrait_path),
            "--audio_path",
            str(audio_16k_path),
            "--save_file",
            str(output_mp4),
            "--audio_encode_mode",
            "stream",
            "--dtype",
            "float16",
            "--attention-backend",
            "sdpa",
            "--no-compile-model",
            "--no-compile-vae",
            "--async-video-write",
            "--rope-implementation",
            "legacy",
            "--motion-cache-mode",
            "reencode",
        ]

        log(f"Starting SoulX-FlashHead Lite (~{est_chunks} chunks) on AMD Radeon 8060S...")
        proc = subprocess.Popen(
            cmd,
            cwd=str(FLASHHEAD_REPO),
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            encoding="utf-8",
            errors="replace",
            bufsize=1,
        )

        peak_vram: Optional[float] = None
        assert proc.stdout is not None
        try:
            for line in proc.stdout:
                line_s = line.strip()
                if line_s:
                    log(line_s)
                vm = VRAM_RE.search(line_s)
                if vm:
                    v = float(vm.group(1))
                    peak_vram = max(peak_vram or 0.0, v)
                cm = CHUNK_RE.search(line_s)
                if cm:
                    cur = int(cm.group(1)) + 1
                    if progress_fn:
                        progress_fn(cur, max(est_chunks, cur), peak_vram)
                if cancel_event and cancel_event.is_set():
                    log("Cancellation requested. Stopping FlashHead process...")
                    proc.terminate()
                    try:
                        proc.wait(timeout=6)
                    except Exception:
                        proc.kill()
                    raise RuntimeError("Cancelled by user.")
            code = proc.wait()
            if code != 0:
                raise RuntimeError(f"SoulX-FlashHead exited with code {code}")
        finally:
            if proc.poll() is None:
                proc.kill()

        ok, dur, detail = verify_mp4(output_mp4)
        if not ok:
            raise RuntimeError(f"Post-render MP4 verification failed: {detail}")
        log(f"Verified MP4: {output_mp4.name} ({dur:.2f}s, H.264 + AAC).")
        return dur, peak_vram

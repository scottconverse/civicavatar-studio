import threading
import time
from pathlib import Path
from typing import Dict, Optional

from . import db
from .backends.avatar import SoulXFlashHeadLiteBackend
from .backends.tts import GufoQwen3TTSBackend
from .config import LOGS_DIR, OUTPUTS_DIR, PROFILES_DIR


class SerializedGPUWorker:
    """Runs strictly one GPU job at a time with cancellation and partial MKV recovery."""

    def __init__(self) -> None:
        self.tts = GufoQwen3TTSBackend()
        self.avatar = SoulXFlashHeadLiteBackend()
        self._stop = threading.Event()
        self._wake = threading.Event()
        self._cancel_events: Dict[str, threading.Event] = {}
        self._lock = threading.Lock()
        self._thread = threading.Thread(target=self._loop, daemon=True, name="CivicAvatarGPUWorker")

    def start(self) -> None:
        self._thread.start()

    def notify(self) -> None:
        self._wake.set()

    def request_cancel(self, job_id: str) -> bool:
        with self._lock:
            ev = self._cancel_events.get(job_id)
            if ev is not None:
                ev.set()
                return True
        job = db.get_job(job_id)
        if job and job["status"] == "QUEUED":
            db.update_job(job_id, status="CANCELLED", stage="Cancelled before start")
            return True
        return False

    def _loop(self) -> None:
        while not self._stop.is_set():
            job = db.next_queued_job()
            if not job:
                self._wake.wait(timeout=1.5)
                self._wake.clear()
                continue
            self._run_job(job)

    def _run_job(self, job: dict) -> None:
        job_id = job["id"]
        cancel_ev = threading.Event()
        with self._lock:
            self._cancel_events[job_id] = cancel_ev

        log_path = LOGS_DIR / f"{job_id}.log"
        work_dir = OUTPUTS_DIR / f"_work_{job_id}"
        out_wav_24k = OUTPUTS_DIR / f"{job_id}.wav"
        out_wav_16k = work_dir / f"{job_id}_16k.wav"
        out_mp4 = OUTPUTS_DIR / f"{job_id}.mp4"
        partial_mkv = OUTPUTS_DIR / f"{job_id}_video_only.mkv"

        profile_dir = PROFILES_DIR / job["profile_id"]
        portrait = profile_dir / "portrait.png"
        ref_wav = profile_dir / "voice_ref_calm.wav"
        ref_txt = profile_dir / "voice_ref_calm.txt"

        def append_log(msg: str) -> None:
            ts = time.strftime("%H:%M:%S")
            with open(log_path, "a", encoding="utf-8") as f:
                f.write(f"[{ts}] {msg}\n")

        db.update_job(
            job_id,
            status="RUNNING",
            stage="Synthesizing cloned voice",
            progress_pct=5.0,
            log_path=str(log_path),
            output_wav=str(out_wav_24k),
            output_mp4=None if job["audio_only"] else str(out_mp4),
        )

        try:
            for p, label in [(ref_wav, "voice reference WAV"), (ref_txt, "voice reference transcript")]:
                if not p.exists():
                    raise FileNotFoundError(f"Missing {label}: {p}")
            if not job["audio_only"] and not portrait.exists():
                raise FileNotFoundError(f"Missing portrait image: {portrait}")

            def on_tts_progress(cur: int, tot: int) -> None:
                pct = 5.0 + (20.0 if not job["audio_only"] else 90.0) * (cur / max(1, tot))
                db.update_job(
                    job_id,
                    stage=f"Synthesizing speech ({cur}/{tot})",
                    progress_pct=round(pct, 1),
                )

            dur_sec = self.tts.synthesize(
                script_text=job["script_text"],
                ref_wav=ref_wav,
                ref_txt=ref_txt,
                work_dir=work_dir,
                out_wav_24k=out_wav_24k,
                out_wav_16k=out_wav_16k,
                pace=float(job["pace"]),
                level_audio=bool(job["level_audio"]),
                trim_breaths=bool(job["trim_breaths"]),
                cancel_event=cancel_ev,
                log_fn=append_log,
                progress_fn=on_tts_progress,
            )

            if job["audio_only"]:
                db.update_job(
                    job_id,
                    status="SUCCEEDED",
                    stage="Audio preview ready",
                    progress_pct=100.0,
                    duration_sec=round(dur_sec, 2),
                )
                return

            # Brief pause so ROCm releases Gufo GPU context cleanly before FlashHead starts
            time.sleep(2.0)
            db.update_job(
                job_id,
                stage="Loading SoulX-FlashHead Lite on Radeon 8060S",
                progress_pct=28.0,
                duration_sec=round(dur_sec, 2),
            )

            def on_vid_progress(cur: int, tot: int, peak_vram: Optional[float]) -> None:
                pct = 30.0 + 68.0 * (cur / max(1, tot))
                db.update_job(
                    job_id,
                    stage=f"Rendering avatar ({cur}/{tot} chunks)",
                    progress_pct=round(min(98.0, pct), 1),
                    chunk_current=cur,
                    chunk_total=tot,
                    peak_vram_gib=peak_vram,
                )

            final_dur, peak_vram = self.avatar.render(
                portrait_path=portrait,
                audio_16k_path=out_wav_16k,
                output_mp4=out_mp4,
                audio_duration_sec=dur_sec,
                cancel_event=cancel_ev,
                log_fn=append_log,
                progress_fn=on_vid_progress,
            )

            db.update_job(
                job_id,
                status="SUCCEEDED",
                stage="Verified MP4 ready",
                progress_pct=100.0,
                duration_sec=round(final_dur, 2),
                peak_vram_gib=peak_vram,
                partial_mkv=None,
            )
        except Exception as exc:
            err_s = str(exc)
            append_log(f"ERROR: {err_s}")
            partial = str(partial_mkv) if partial_mkv.exists() and partial_mkv.stat().st_size > 10_000 else None
            status = "CANCELLED" if cancel_ev.is_set() else "FAILED"
            db.update_job(
                job_id,
                status=status,
                stage="Cancelled (partial video saved)" if (status == "CANCELLED" and partial) else status.title(),
                error_msg=err_s,
                partial_mkv=partial,
            )
        finally:
            with self._lock:
                self._cancel_events.pop(job_id, None)

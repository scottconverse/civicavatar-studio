import os
import re
import subprocess
import uuid
from pathlib import Path
from typing import Optional

from fastapi import FastAPI, HTTPException
from fastapi.responses import FileResponse, HTMLResponse
from pydantic import BaseModel, Field

from . import db
from .config import APP_ROOT, OUTPUTS_DIR, PROFILES_DIR
from .worker import SerializedGPUWorker

# FFmpeg is called by full path when the app supplies one (sealed tools folder).
FFMPEG = os.environ.get("CIVICAVATAR_FFMPEG") or "ffmpeg"
FFPROBE = os.environ.get("CIVICAVATAR_FFPROBE") or "ffprobe"

app = FastAPI(title="CivicAvatar Studio", version="0.2.0")
worker = SerializedGPUWorker()


@app.on_event("startup")
def _startup() -> None:
    db.init_db()
    worker.start()


class CreateJobRequest(BaseModel):
    title: str = Field(default="Untitled Presenter Clip", max_length=120)
    profile_id: str = Field(default="")
    script_text: str = Field(min_length=2, max_length=25000)
    pace: float = Field(default=0.94, ge=0.75, le=1.25)
    level_audio: bool = True
    trim_breaths: bool = True
    audio_only: bool = False


@app.get("/", response_class=HTMLResponse)
def index() -> HTMLResponse:
    html = (APP_ROOT / "static" / "index.html").read_text(encoding="utf-8")
    return HTMLResponse(html)


@app.get("/api/health")
def health() -> dict:
    return {"status": "ok", "local_only": True, "gpu": "AMD Radeon 8060S (ROCm 10.0)"}


@app.get("/api/profiles")
def list_profiles() -> list:
    profiles = []
    if PROFILES_DIR.exists():
        for d in sorted(PROFILES_DIR.iterdir()):
            if not d.is_dir():
                continue
            portrait = d / "portrait.png"
            voice = d / "voice_ref_calm.wav"
            name_file = d / "display_name.txt"
            name = (
                name_file.read_text(encoding="utf-8").strip()
                if name_file.exists()
                else d.name
            )
            profiles.append(
                {
                    "id": d.name,
                    "name": name,
                    "has_portrait": portrait.exists(),
                    "has_voice": voice.exists(),
                    "portrait_url": f"/api/profiles/{d.name}/portrait" if portrait.exists() else None,
                }
            )
    return profiles


@app.get("/api/profiles/{profile_id}/portrait")
def get_portrait(profile_id: str) -> FileResponse:
    if not re.fullmatch(r"[a-zA-Z0-9_-]+", profile_id):
        raise HTTPException(400, "Invalid profile id")
    p = PROFILES_DIR / profile_id / "portrait.png"
    if not p.exists():
        raise HTTPException(404, "Portrait not found")
    return FileResponse(p, media_type="image/png")


@app.get("/api/jobs")
def get_jobs() -> list:
    return db.list_jobs(50)


@app.post("/api/jobs")
def submit_job(req: CreateJobRequest) -> dict:
    slug = re.sub(r"[^a-zA-Z0-9]+", "-", req.title.strip().lower()).strip("-")[:32] or "clip"
    job_id = f"{slug}-{uuid.uuid4().hex[:6]}"
    job = db.create_job(
        {
            "id": job_id,
            "title": req.title.strip() or "Untitled Presenter Clip",
            "profile_id": req.profile_id,
            "script_text": req.script_text.strip(),
            "pace": req.pace,
            "level_audio": 1 if req.level_audio else 0,
            "trim_breaths": 1 if req.trim_breaths else 0,
            "audio_only": 1 if req.audio_only else 0,
            "status": "QUEUED",
            "stage": "Waiting for GPU queue",
            "progress_pct": 0.0,
        }
    )
    worker.notify()
    return job


@app.post("/api/jobs/{job_id}/cancel")
def cancel_job(job_id: str) -> dict:
    ok = worker.request_cancel(job_id)
    if not ok:
        raise HTTPException(400, "Job is not running or queued.")
    return {"cancelled": True, "id": job_id}


@app.get("/api/jobs/{job_id}/logs")
def job_logs(job_id: str) -> dict:
    job = db.get_job(job_id)
    if not job:
        raise HTTPException(404, "Job not found")
    lp = Path(job["log_path"]) if job.get("log_path") else None
    text = lp.read_text(encoding="utf-8", errors="replace")[-12000:] if (lp and lp.exists()) else ""
    return {"id": job_id, "logs": text}


@app.get("/api/jobs/{job_id}/video")
def job_video(job_id: str) -> FileResponse:
    job = db.get_job(job_id)
    if not job or not job.get("output_mp4"):
        raise HTTPException(404, "Video not found")
    p = Path(job["output_mp4"])
    if not p.exists():
        raise HTTPException(404, "Video file missing")
    return FileResponse(p, media_type="video/mp4", filename=p.name)


@app.get("/api/jobs/{job_id}/audio")
def job_audio(job_id: str) -> FileResponse:
    job = db.get_job(job_id)
    if not job or not job.get("output_wav"):
        raise HTTPException(404, "Audio not found")
    p = Path(job["output_wav"])
    if not p.exists():
        raise HTTPException(404, "Audio file missing")
    return FileResponse(p, media_type="audio/wav", filename=p.name)


@app.post("/api/jobs/{job_id}/recover")
def recover_partial(job_id: str) -> dict:
    """Mux a preserved partial _video_only.mkv with its audio into a playable MP4."""
    job = db.get_job(job_id)
    if not job or not job.get("partial_mkv"):
        raise HTTPException(404, "No partial MKV available for this job.")
    mkv = Path(job["partial_mkv"])
    wav = Path(job["output_wav"]) if job.get("output_wav") else None
    if not mkv.exists():
        raise HTTPException(404, "Partial MKV missing on disk.")
    out_mp4 = OUTPUTS_DIR / f"{job_id}_recovered.mp4"
    cmd = [FFMPEG, "-y", "-i", str(mkv)]
    if wav and wav.exists():
        cmd += ["-i", str(wav), "-c:v", "copy", "-c:a", "aac", "-b:a", "160k", "-shortest", str(out_mp4)]
    else:
        cmd += ["-c:v", "copy", str(out_mp4)]
    subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    db.update_job(job_id, output_mp4=str(out_mp4), stage="Partial video recovered")
    return {"recovered_mp4": str(out_mp4)}


@app.post("/api/open-outputs")
def open_outputs() -> dict:
    OUTPUTS_DIR.mkdir(parents=True, exist_ok=True)
    os.startfile(str(OUTPUTS_DIR))
    return {"opened": str(OUTPUTS_DIR)}

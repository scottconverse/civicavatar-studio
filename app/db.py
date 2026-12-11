import sqlite3
import threading
import time
from typing import Any, Dict, List, Optional

from .config import DB_PATH

_LOCK = threading.Lock()


def _conn() -> sqlite3.Connection:
    c = sqlite3.connect(str(DB_PATH), check_same_thread=False)
    c.row_factory = sqlite3.Row
    return c


def init_db() -> None:
    with _LOCK:
        c = _conn()
        try:
            c.execute(
                """
                CREATE TABLE IF NOT EXISTS jobs (
                    id TEXT PRIMARY KEY,
                    title TEXT NOT NULL,
                    profile_id TEXT NOT NULL,
                    script_text TEXT NOT NULL,
                    pace REAL NOT NULL DEFAULT 0.94,
                    level_audio INTEGER NOT NULL DEFAULT 1,
                    trim_breaths INTEGER NOT NULL DEFAULT 1,
                    audio_only INTEGER NOT NULL DEFAULT 0,
                    status TEXT NOT NULL,
                    stage TEXT NOT NULL,
                    progress_pct REAL NOT NULL DEFAULT 0.0,
                    chunk_current INTEGER NOT NULL DEFAULT 0,
                    chunk_total INTEGER NOT NULL DEFAULT 0,
                    output_mp4 TEXT,
                    output_wav TEXT,
                    partial_mkv TEXT,
                    duration_sec REAL,
                    peak_vram_gib REAL,
                    error_msg TEXT,
                    log_path TEXT,
                    created_at REAL NOT NULL,
                    updated_at REAL NOT NULL
                )
                """
            )
            # Mark any jobs left RUNNING from an unclean shutdown as INTERRUPTED
            c.execute(
                "UPDATE jobs SET status='INTERRUPTED', stage='Interrupted on restart', updated_at=? WHERE status='RUNNING'",
                (time.time(),),
            )
            c.commit()
        finally:
            c.close()


def create_job(job: Dict[str, Any]) -> Dict[str, Any]:
    now = time.time()
    job.setdefault("created_at", now)
    job.setdefault("updated_at", now)
    with _LOCK:
        c = _conn()
        try:
            cols = ", ".join(job.keys())
            qs = ", ".join(["?"] * len(job))
            c.execute(f"INSERT INTO jobs ({cols}) VALUES ({qs})", list(job.values()))
            c.commit()
        finally:
            c.close()
    return get_job(job["id"])  # type: ignore


def update_job(job_id: str, **fields: Any) -> Optional[Dict[str, Any]]:
    if not fields:
        return get_job(job_id)
    fields["updated_at"] = time.time()
    sets = ", ".join([f"{k}=?" for k in fields.keys()])
    vals = list(fields.values()) + [job_id]
    with _LOCK:
        c = _conn()
        try:
            c.execute(f"UPDATE jobs SET {sets} WHERE id=?", vals)
            c.commit()
        finally:
            c.close()
    return get_job(job_id)


def get_job(job_id: str) -> Optional[Dict[str, Any]]:
    with _LOCK:
        c = _conn()
        try:
            row = c.execute("SELECT * FROM jobs WHERE id=?", (job_id,)).fetchone()
            return dict(row) if row else None
        finally:
            c.close()


def list_jobs(limit: int = 50) -> List[Dict[str, Any]]:
    with _LOCK:
        c = _conn()
        try:
            rows = c.execute(
                "SELECT * FROM jobs ORDER BY created_at DESC LIMIT ?", (limit,)
            ).fetchall()
            return [dict(r) for r in rows]
        finally:
            c.close()


def next_queued_job() -> Optional[Dict[str, Any]]:
    with _LOCK:
        c = _conn()
        try:
            row = c.execute(
                "SELECT * FROM jobs WHERE status='QUEUED' ORDER BY created_at ASC LIMIT 1"
            ).fetchone()
            return dict(row) if row else None
        finally:
            c.close()

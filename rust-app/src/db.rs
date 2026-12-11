use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub title: String,
    pub profile_id: String,
    pub script_text: String,
    pub pace: f64,
    pub level_audio: i64,
    pub trim_breaths: i64,
    pub audio_only: i64,
    pub model_type: String,
    pub language: String,
    pub aspect_ratio: String,
    pub bg_mode: String,
    pub layout: String,
    /// "photo" (FlashHead, today's path) or "twin" (Video Twin / LatentSync).
    pub mode: String,
    /// 1 when the job wrote captions.srt / captions.vtt.
    pub captions: i64,
    pub status: String,
    pub stage: String,
    pub progress_pct: f64,
    pub chunk_current: i64,
    pub chunk_total: i64,
    pub output_mp4: Option<String>,
    pub output_wav: Option<String>,
    pub partial_mkv: Option<String>,
    pub duration_sec: Option<f64>,
    pub peak_vram_gib: Option<f64>,
    pub error_msg: Option<String>,
    pub log_path: Option<String>,
    pub created_at: f64,
    pub updated_at: f64,
}

#[derive(Clone)]
pub struct JobStore {
    path: PathBuf,
    lock: Arc<Mutex<()>>,
}

fn now_ts() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

impl JobStore {
    pub fn new(path: PathBuf) -> Result<Self, String> {
        let store = Self {
            path,
            lock: Arc::new(Mutex::new(())),
        };
        store.init()?;
        Ok(store)
    }

    fn conn(&self) -> Result<Connection, String> {
        Connection::open(&self.path).map_err(|e| format!("sqlite open: {e}"))
    }

    fn init(&self) -> Result<(), String> {
        let _g = self.lock.lock().unwrap();
        let c = self.conn()?;
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS jobs (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                profile_id TEXT NOT NULL,
                script_text TEXT NOT NULL,
                pace REAL NOT NULL DEFAULT 0.94,
                level_audio INTEGER NOT NULL DEFAULT 1,
                trim_breaths INTEGER NOT NULL DEFAULT 1,
                audio_only INTEGER NOT NULL DEFAULT 0,
                model_type TEXT NOT NULL DEFAULT 'pro',
                language TEXT NOT NULL DEFAULT 'English',
                aspect_ratio TEXT NOT NULL DEFAULT '16:9',
                bg_mode TEXT NOT NULL DEFAULT 'real_room',
                layout TEXT NOT NULL DEFAULT 'center',
                mode TEXT NOT NULL DEFAULT 'photo',
                captions INTEGER NOT NULL DEFAULT 0,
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
            );
            CREATE TABLE IF NOT EXISTS engine_choices (
                job TEXT PRIMARY KEY,
                engine TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );",
        )
        .map_err(|e| format!("sqlite init: {e}"))?;
        let _ = c.execute(
            "ALTER TABLE jobs ADD COLUMN model_type TEXT NOT NULL DEFAULT 'pro'",
            [],
        );
        let _ = c.execute(
            "ALTER TABLE jobs ADD COLUMN language TEXT NOT NULL DEFAULT 'English'",
            [],
        );
        let _ = c.execute(
            "ALTER TABLE jobs ADD COLUMN aspect_ratio TEXT NOT NULL DEFAULT '1:1'",
            [],
        );
        let _ = c.execute(
            "ALTER TABLE jobs ADD COLUMN bg_mode TEXT NOT NULL DEFAULT 'real_room'",
            [],
        );
        let _ = c.execute(
            "ALTER TABLE jobs ADD COLUMN layout TEXT NOT NULL DEFAULT 'center'",
            [],
        );
        let _ = c.execute(
            "ALTER TABLE jobs ADD COLUMN mode TEXT NOT NULL DEFAULT 'photo'",
            [],
        );
        let _ = c.execute(
            "ALTER TABLE jobs ADD COLUMN captions INTEGER NOT NULL DEFAULT 0",
            [],
        );
        c.execute(
            "UPDATE jobs SET status='INTERRUPTED', stage='Interrupted on restart', updated_at=?1 WHERE status='RUNNING'",
            params![now_ts()],
        )
        .map_err(|e| format!("sqlite recover: {e}"))?;
        Ok(())
    }

    fn map_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Job> {
        Ok(Job {
            id: r.get("id")?,
            title: r.get("title")?,
            profile_id: r.get("profile_id")?,
            script_text: r.get("script_text")?,
            pace: r.get("pace")?,
            level_audio: r.get("level_audio")?,
            trim_breaths: r.get("trim_breaths")?,
            audio_only: r.get("audio_only")?,
            model_type: r
                .get::<_, String>("model_type")
                .unwrap_or_else(|_| "pro".to_string()),
            language: r
                .get::<_, String>("language")
                .unwrap_or_else(|_| "English".to_string()),
            aspect_ratio: r
                .get::<_, String>("aspect_ratio")
                .unwrap_or_else(|_| "1:1".to_string()),
            bg_mode: r
                .get::<_, String>("bg_mode")
                .unwrap_or_else(|_| "real_room".to_string()),
            layout: r
                .get::<_, String>("layout")
                .unwrap_or_else(|_| "center".to_string()),
            mode: r
                .get::<_, String>("mode")
                .unwrap_or_else(|_| "photo".to_string()),
            captions: r.get::<_, i64>("captions").unwrap_or(0),
            status: r.get("status")?,
            stage: r.get("stage")?,
            progress_pct: r.get("progress_pct")?,
            chunk_current: r.get("chunk_current")?,
            chunk_total: r.get("chunk_total")?,
            output_mp4: r.get("output_mp4")?,
            output_wav: r.get("output_wav")?,
            partial_mkv: r.get("partial_mkv")?,
            duration_sec: r.get("duration_sec")?,
            peak_vram_gib: r.get("peak_vram_gib")?,
            error_msg: r.get("error_msg")?,
            log_path: r.get("log_path")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
        })
    }

    pub fn create(&self, job: &Job) -> Result<Job, String> {
        let _g = self.lock.lock().unwrap();
        let c = self.conn()?;
        c.execute(
            "INSERT INTO jobs (id, title, profile_id, script_text, pace, level_audio, trim_breaths, audio_only, model_type, language, aspect_ratio, bg_mode, layout, mode, captions, status, stage, progress_pct, chunk_current, chunk_total, output_mp4, output_wav, partial_mkv, duration_sec, peak_vram_gib, error_msg, log_path, created_at, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29)",
            params![
                job.id, job.title, job.profile_id, job.script_text, job.pace,
                job.level_audio, job.trim_breaths, job.audio_only, job.model_type, job.language, job.aspect_ratio, job.bg_mode, job.layout, job.mode, job.captions, job.status,
                job.stage, job.progress_pct, job.chunk_current, job.chunk_total,
                job.output_mp4, job.output_wav, job.partial_mkv, job.duration_sec,
                job.peak_vram_gib, job.error_msg, job.log_path, job.created_at, job.updated_at
            ],
        )
        .map_err(|e| format!("sqlite insert: {e}"))?;
        Ok(job.clone())
    }

    pub fn get(&self, id: &str) -> Result<Option<Job>, String> {
        let _g = self.lock.lock().unwrap();
        let c = self.conn()?;
        c.query_row("SELECT * FROM jobs WHERE id=?1", params![id], Self::map_row)
            .optional()
            .map_err(|e| format!("sqlite get: {e}"))
    }

    pub fn list(&self, limit: i64) -> Result<Vec<Job>, String> {
        let _g = self.lock.lock().unwrap();
        let c = self.conn()?;
        let mut stmt = c
            .prepare("SELECT * FROM jobs ORDER BY created_at DESC LIMIT ?1")
            .map_err(|e| format!("sqlite prep: {e}"))?;
        let rows = stmt
            .query_map(params![limit], Self::map_row)
            .map_err(|e| format!("sqlite query: {e}"))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| format!("sqlite row: {e}"))?);
        }
        Ok(out)
    }

    pub fn next_queued(&self) -> Result<Option<Job>, String> {
        let _g = self.lock.lock().unwrap();
        let c = self.conn()?;
        c.query_row(
            "SELECT * FROM jobs WHERE status='QUEUED' ORDER BY created_at ASC LIMIT 1",
            [],
            Self::map_row,
        )
        .optional()
        .map_err(|e| format!("sqlite next_queued: {e}"))
    }

    pub fn update_status(
        &self,
        id: &str,
        status: &str,
        stage: &str,
        progress_pct: f64,
        error_msg: Option<&str>,
    ) -> Result<(), String> {
        let _g = self.lock.lock().unwrap();
        let c = self.conn()?;
        c.execute(
            "UPDATE jobs SET status=?1, stage=?2, progress_pct=?3, error_msg=?4, updated_at=?5 WHERE id=?6",
            params![status, stage, progress_pct, error_msg, now_ts(), id],
        )
        .map_err(|e| format!("sqlite update_status: {e}"))?;
        Ok(())
    }

    pub fn update_progress(
        &self,
        id: &str,
        stage: &str,
        progress_pct: f64,
        chunk_current: i64,
        chunk_total: i64,
        peak_vram_gib: Option<f64>,
    ) -> Result<(), String> {
        let _g = self.lock.lock().unwrap();
        let c = self.conn()?;
        c.execute(
            "UPDATE jobs SET stage=?1, progress_pct=?2, chunk_current=?3, chunk_total=?4, peak_vram_gib=COALESCE(?5, peak_vram_gib), updated_at=?6 WHERE id=?7",
            params![stage, progress_pct, chunk_current, chunk_total, peak_vram_gib, now_ts(), id],
        )
        .map_err(|e| format!("sqlite update_progress: {e}"))?;
        Ok(())
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        let _g = self.lock.lock().unwrap();
        let c = self.conn()?;
        c.execute("DELETE FROM jobs WHERE id=?1", params![id])
            .map_err(|e| format!("sqlite delete: {e}"))?;
        Ok(())
    }

    pub fn update_paths(
        &self,
        id: &str,
        log_path: Option<&str>,
        output_wav: Option<&str>,
        output_mp4: Option<&str>,
        partial_mkv: Option<&str>,
        duration_sec: Option<f64>,
    ) -> Result<(), String> {
        let _g = self.lock.lock().unwrap();
        let c = self.conn()?;
        c.execute(
            "UPDATE jobs SET log_path=COALESCE(?1, log_path), output_wav=COALESCE(?2, output_wav), output_mp4=COALESCE(?3, output_mp4), partial_mkv=?4, duration_sec=COALESCE(?5, duration_sec), updated_at=?6 WHERE id=?7",
            params![log_path, output_wav, output_mp4, partial_mkv, duration_sec, now_ts(), id],
        )
        .map_err(|e| format!("sqlite update_paths: {e}"))?;
        Ok(())
    }

    // ---- engine choices -------------------------------------------------

    pub fn engine_choices(&self) -> Result<std::collections::HashMap<String, String>, String> {
        let _g = self.lock.lock().unwrap();
        let c = self.conn()?;
        let mut stmt = c
            .prepare("SELECT job, engine FROM engine_choices")
            .map_err(|e| format!("sqlite prep choices: {e}"))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| format!("sqlite query choices: {e}"))?;
        let mut out = std::collections::HashMap::new();
        for r in rows {
            let (job, engine) = r.map_err(|e| format!("sqlite choice row: {e}"))?;
            out.insert(job, engine);
        }
        Ok(out)
    }

    // ---- settings -------------------------------------------------------

    /// One app setting from the key/value `settings` table.
    pub fn get_setting(&self, key: &str) -> Result<Option<String>, String> {
        let _g = self.lock.lock().unwrap();
        let c = self.conn()?;
        c.query_row(
            "SELECT value FROM settings WHERE key=?1",
            params![key],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| format!("sqlite get setting: {e}"))
    }

    /// Save an app setting (insert or replace).
    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
        let _g = self.lock.lock().unwrap();
        let c = self.conn()?;
        c.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )
        .map_err(|e| format!("sqlite set setting: {e}"))?;
        Ok(())
    }

    pub fn set_engine_choice(&self, job: &str, engine: &str) -> Result<(), String> {
        let _g = self.lock.lock().unwrap();
        let c = self.conn()?;
        c.execute(
            "INSERT INTO engine_choices (job, engine) VALUES (?1, ?2)
             ON CONFLICT(job) DO UPDATE SET engine=excluded.engine",
            params![job, engine],
        )
        .map_err(|e| format!("sqlite set choice: {e}"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;
    use super::*;

    fn sample_job(id: &str) -> Job {
        Job {
            id: id.to_string(),
            title: "Test clip".to_string(),
            profile_id: "test-presenter".to_string(),
            script_text: "Hello.".to_string(),
            pace: 0.94,
            level_audio: 1,
            trim_breaths: 1,
            audio_only: 0,
            model_type: "pro".to_string(),
            language: "Spanish".to_string(),
            aspect_ratio: "16:9".to_string(),
            bg_mode: "real_room".to_string(),
            layout: "center".to_string(),
            mode: "twin".to_string(),
            captions: 1,
            status: "QUEUED".to_string(),
            stage: "Waiting".to_string(),
            progress_pct: 0.0,
            chunk_current: 0,
            chunk_total: 0,
            output_mp4: None,
            output_wav: None,
            partial_mkv: None,
            duration_sec: None,
            peak_vram_gib: None,
            error_msg: None,
            log_path: None,
            created_at: 1.0,
            updated_at: 1.0,
        }
    }

    #[test]
    fn new_job_round_trips_mode_and_captions() {
        let dir = std::env::temp_dir().join(format!("ca_p4_db_round_{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = JobStore::new(dir.join("new.db")).unwrap();
        store.create(&sample_job("twin-1")).unwrap();
        let got = store.get("twin-1").unwrap().unwrap();
        assert_eq!(got.mode, "twin");
        assert_eq!(got.captions, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_rows_migrate_to_photo_mode_without_captions() {
        let dir = std::env::temp_dir().join(format!("ca_p4_db_old_{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.db");
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE jobs (
                    id TEXT PRIMARY KEY, title TEXT NOT NULL, profile_id TEXT NOT NULL,
                    script_text TEXT NOT NULL, pace REAL NOT NULL DEFAULT 0.94,
                    level_audio INTEGER NOT NULL DEFAULT 1,
                    trim_breaths INTEGER NOT NULL DEFAULT 1,
                    audio_only INTEGER NOT NULL DEFAULT 0,
                    status TEXT NOT NULL, stage TEXT NOT NULL,
                    progress_pct REAL NOT NULL DEFAULT 0.0,
                    chunk_current INTEGER NOT NULL DEFAULT 0,
                    chunk_total INTEGER NOT NULL DEFAULT 0,
                    output_mp4 TEXT, output_wav TEXT, partial_mkv TEXT,
                    duration_sec REAL, peak_vram_gib REAL, error_msg TEXT,
                    log_path TEXT, created_at REAL NOT NULL, updated_at REAL NOT NULL
                );
                INSERT INTO jobs (id, title, profile_id, script_text, status, stage, created_at, updated_at)
                VALUES ('old-1', 'Old', 'test-presenter', 'Hi.', 'SUCCEEDED', 'Done', 1.0, 1.0);",
            )
            .unwrap();
        }
        let store = JobStore::new(path).unwrap();
        let got = store.get("old-1").unwrap().unwrap();
        assert_eq!(got.mode, "photo");
        assert_eq!(got.captions, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

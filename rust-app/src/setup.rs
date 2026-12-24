//! Setup downloader, pre-checks and the final manifest (Phase 6 wave 4).
//!
//! The manifest (`setup/manifest.json`) is compiled in. This module:
//! - runs the pre-checks (`GET /api/setup/checks`),
//! - plans the items for this PC's hardware (`GET /api/setup/plan`),
//! - downloads one item at a time with Range resume and SHA-256 checks
//!   (`POST /api/setup/start`, `POST /api/setup/cancel`, `GET /api/setup/status`).
//!
//! Everything is local: the app asks public URLs for the files named in the
//! manifest and never uploads anything.

use crate::config::AppConfig;
use crate::hardware::Hardware;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The manifest is compiled in so a release never depends on a loose file.
pub const MANIFEST_JSON: &str = include_str!("../../setup/manifest.json");

const CHUNK_UPDATE: Duration = Duration::from_millis(200);
const RETRIES: u32 = 3;
const OMNIVOICE_EXTRACTOR: &str = "omnivoice-extractor";
const OMNIVOICE_RUNTIME: &str = "omnivoice-runtime";

#[derive(Clone, Debug, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    pub release_base: String,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Item {
    pub id: String,
    pub kind: String,
    pub url: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub installed_bytes: Option<u64>,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub dest: String,
    #[serde(default)]
    pub strip_top: bool,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub engine: Option<String>,
    #[serde(default)]
    pub licence: String,
    #[serde(default)]
    pub hardware: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub required: bool,
    /// Files a folder item must contain to count as present. Several items can
    /// share one folder (the RVM add-on), so an existing folder alone does not
    /// prove that this item was installed.
    #[serde(default)]
    pub files: Option<Vec<FileEntry>>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct FileEntry {
    pub path: String,
    #[serde(default)]
    pub size_bytes: u64,
}

impl Manifest {
    pub fn builtin() -> Self {
        serde_json::from_str(MANIFEST_JSON).expect("setup/manifest.json must be valid")
    }

    /// Replace the compiled-in release base with a mirror or test URL
    /// (`CIVICAVATAR_RELEASE_BASE` / the `release_base` settings key).
    pub fn with_release_base(mut self, base: Option<String>) -> Self {
        if let Some(base) = base.filter(|b| !b.trim().is_empty()) {
            self.release_base = base.trim().trim_end_matches('/').to_string();
        }
        self
    }

    /// The URL for an item, with `{release_base}` and `{version}` filled in.
    pub fn resolved_url(&self, item: &Item) -> String {
        let version = env!("CARGO_PKG_VERSION");
        let base = self.release_base.replace("{version}", version);
        item.url
            .replace("{release_base}", &base)
            .replace("{version}", version)
    }

    pub fn item(&self, id: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }
}

/// The three destination roots from the settings file.
#[derive(Clone, Debug)]
pub struct Roots {
    pub models: PathBuf,
    pub tools: PathBuf,
    pub envs: PathBuf,
}

impl Roots {
    pub fn from_config(cfg: &AppConfig) -> Self {
        Self {
            models: cfg.models_dir.clone(),
            tools: cfg.tools_dir.clone(),
            envs: cfg.envs_dir.clone(),
        }
    }

    fn root(&self, name: &str) -> Option<&Path> {
        match name {
            "models" => Some(&self.models),
            "tools" => Some(&self.tools),
            "envs" => Some(&self.envs),
            _ => None,
        }
    }
}

/// Where an item lands. `None` for `external` items (detect only).
pub fn dest_path(roots: &Roots, item: &Item) -> Option<PathBuf> {
    if item.kind == "external" || item.root == "external" {
        return None;
    }
    let root = roots.root(&item.root)?;
    let dest = item.dest.replace('/', std::path::MAIN_SEPARATOR_STR);
    if dest.is_empty() {
        Some(root.to_path_buf())
    } else {
        Some(root.join(dest))
    }
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct ItemState {
    pub id: String,
    pub kind: String,
    pub group: String,
    pub licence: String,
    pub hardware: String,
    pub required: bool,
    /// missing | present-ok | present-bad-hash | downloading | done | failed |
    /// cancelled | skipped | external
    pub state: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub speed_bps: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Serialize)]
pub struct ItemsResponse {
    pub running: bool,
    pub items: Vec<ItemState>,
    pub total_bytes: u64,
    pub done_bytes: u64,
}

/// The shared downloader state behind the API routes.
pub struct SetupState {
    pub manifest: Manifest,
    progress: Mutex<HashMap<String, ItemState>>,
    log: Mutex<Vec<String>>,
    cancel: AtomicBool,
    running: AtomicBool,
    current: Mutex<Option<String>>,
}

impl SetupState {
    pub fn new() -> Self {
        Self::from_manifest(
            Manifest::builtin().with_release_base(crate::config::release_base_override()),
        )
    }

    pub fn from_manifest(manifest: Manifest) -> Self {
        Self {
            manifest,
            progress: Mutex::new(HashMap::new()),
            log: Mutex::new(Vec::new()),
            cancel: AtomicBool::new(false),
            running: AtomicBool::new(false),
            current: Mutex::new(None),
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Claim the one installer slot before the caller spawns [`run_job`].
    pub fn try_begin(&self) -> bool {
        let mut log = self.log.lock().unwrap();
        if self.is_running() {
            return false;
        }
        self.cancel.store(false, Ordering::SeqCst);
        log.clear();
        self.running.store(true, Ordering::SeqCst);
        true
    }

    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn log_lines(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn log(&self, line: impl Into<String>) {
        let mut log = self.log.lock().unwrap();
        log.push(line.into());
        // Keep the last 400 lines: enough for a person, not a memory leak.
        if log.len() > 400 {
            let drop = log.len() - 400;
            log.drain(0..drop);
        }
    }

    fn set(&self, id: &str, f: impl FnOnce(&mut ItemState)) {
        let mut map = self.progress.lock().unwrap();
        let entry = map.entry(id.to_string()).or_default();
        entry.id = id.to_string();
        f(entry);
    }

    pub fn progress_of(&self, id: &str) -> Option<ItemState> {
        self.progress.lock().unwrap().get(id).cloned()
    }

    fn set_state(&self, id: &str, state: &str) {
        self.set(id, |s| s.state = state.to_string());
    }

    fn fail(&self, id: &str, message: String) {
        self.set(id, |s| {
            s.state = "failed".to_string();
            s.message = Some(message.clone());
        });
        self.log(format!("{id}: {message}"));
    }
}

impl Default for SetupState {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Hardware matching
// ---------------------------------------------------------------------------

/// True when an item marked with `tag` fits the GPUs on this PC.
pub fn hardware_matches(hw: &Hardware, tag: &str) -> bool {
    match tag {
        "" | "any" => true,
        "amd-gfx1151" => hw.gpus.iter().any(|g| g.vendor == "amd"),
        _ => true,
    }
}

// ---------------------------------------------------------------------------
// Plan / present checks
// ---------------------------------------------------------------------------

fn marker_path(dest: &Path) -> PathBuf {
    let name = dest
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "item".to_string());
    dest.with_file_name(format!("{name}.sha256ok"))
}

fn marker_text(meta: &fs::Metadata) -> String {
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}\n{}\n", meta.len(), mtime)
}

fn cache_matches(dest: &Path) -> bool {
    let Ok(meta) = fs::metadata(dest) else {
        return false;
    };
    let Ok(saved) = fs::read_to_string(marker_path(dest)) else {
        return false;
    };
    saved.trim() == marker_text(&meta).trim()
}

fn write_cache(dest: &Path) {
    if let Ok(meta) = fs::metadata(dest) {
        let _ = fs::write(marker_path(dest), marker_text(&meta));
    }
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn dir_has_entries(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|mut it| it.next().is_some())
        .unwrap_or(false)
}

/// True when every file the item lists is under `dest` with a matching size.
/// Items without a list keep the old "folder is not empty" rule.
fn folder_files_present(dest: &Path, item: &Item) -> bool {
    let Some(files) = item.files.as_ref() else {
        return true;
    };
    files.iter().all(|f| {
        let path = dest.join(f.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        match fs::metadata(&path) {
            Ok(meta) => meta.is_file() && (f.size_bytes == 0 || meta.len() == f.size_bytes),
            Err(_) => false,
        }
    })
}

fn hash_is_ok(path: &Path, expected: &str) -> bool {
    if expected.is_empty() {
        return true;
    }
    sha256_file(path)
        .map(|got| got.eq_ignore_ascii_case(expected))
        .unwrap_or(false)
}

/// The present state of one item, using the `<dest>.sha256ok` cache so the
/// page does not re-hash a large file on every load.
pub fn present_state(roots: &Roots, item: &Item) -> ItemState {
    let mut st = base_state(item);
    if item.kind == "external" {
        st.state = "external".to_string();
        return st;
    }
    let Some(dest) = dest_path(roots, item) else {
        st.state = "missing".to_string();
        return st;
    };
    st.bytes_total = item.size_bytes;
    match item.kind.as_str() {
        "file" => {
            if !dest.is_file() {
                st.state = "missing".to_string();
            } else if cache_matches(&dest) {
                st.state = "present-ok".to_string();
            } else if hash_is_ok(&dest, &item.sha256) {
                write_cache(&dest);
                st.state = "present-ok".to_string();
            } else {
                st.state = "present-bad-hash".to_string();
                st.message = Some(
                    "This file is here but it is not the expected file. Remove it and download again."
                        .to_string(),
                );
            }
        }
        // Folder items (zip, git-archive, python, env) cannot be hashed as one
        // file; a non-empty destination folder counts as present.
        _ => {
            if dest.is_dir() && dir_has_entries(&dest) && folder_files_present(&dest, item) {
                st.state = "present-ok".to_string();
            } else {
                st.state = "missing".to_string();
            }
        }
    }
    st
}

fn base_state(item: &Item) -> ItemState {
    ItemState {
        id: item.id.clone(),
        kind: item.kind.clone(),
        group: item.group.clone(),
        licence: item.licence.clone(),
        hardware: item.hardware.clone(),
        required: item.required,
        state: "missing".to_string(),
        bytes_done: 0,
        bytes_total: item.size_bytes,
        speed_bps: 0,
        message: None,
    }
}

// ---------------------------------------------------------------------------
// Downloading
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum DownloadError {
    NotFound,
    Cancelled,
    Failed(String),
}

fn client() -> Result<reqwest::Client, DownloadError> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .user_agent("CivicAvatar-setup")
        .build()
        .map_err(|e| DownloadError::Failed(format!("Could not start the download: {e}")))
}

/// Download `url` to `part`, resuming a partial file with a Range request.
/// The SHA-256 is computed while writing. A mismatch deletes `part`.
async fn download_to_part(
    state: &SetupState,
    id: &str,
    url: &str,
    part: &Path,
    expected_size: u64,
    expected_sha: &str,
) -> Result<(), DownloadError> {
    if let Some(parent) = part.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| DownloadError::Failed(format!("Could not make the folder: {e}")))?;
    }

    let mut attempt = 0u32;
    let mut hasher;
    loop {
        if state.cancel.load(Ordering::SeqCst) {
            return Err(DownloadError::Cancelled);
        }
        let existing = tokio::fs::metadata(part)
            .await
            .map(|m| m.len())
            .unwrap_or(0);
        if expected_size > 0 && existing > expected_size {
            let _ = tokio::fs::remove_file(part).await;
        }
        let existing = tokio::fs::metadata(part)
            .await
            .map(|m| m.len())
            .unwrap_or(0);

        // Rebuild the hash state from the bytes already on disk.
        hasher = Sha256::new();
        if existing > 0 {
            let p = part.to_path_buf();
            let digest = tokio::task::spawn_blocking(move || {
                let mut f = File::open(&p)?;
                let mut buf = vec![0u8; 1 << 20];
                let mut h = Sha256::new();
                loop {
                    let n = f.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    h.update(&buf[..n]);
                }
                Ok::<_, std::io::Error>(h)
            })
            .await
            .map_err(|e| DownloadError::Failed(e.to_string()))?
            .map_err(|e| DownloadError::Failed(e.to_string()))?;
            hasher = digest;
            state.log(format!(
                "{id}: resuming at {} of {} bytes (Range request)",
                existing, expected_size
            ));
        }

        let cl = client()?;
        let mut req = cl.get(url);
        if existing > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={existing}-"));
        }
        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                if attempt >= RETRIES {
                    return Err(DownloadError::Failed(format!(
                        "The connection dropped and could not be restored: {e}"
                    )));
                }
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(500 * (1 << attempt))).await;
                continue;
            }
        };

        let status = resp.status().as_u16();
        if status == 404 {
            return Err(DownloadError::NotFound);
        }
        if status == 416 {
            // The server says the range is beyond the file: treat the part as
            // complete and let the hash and size checks decide.
            break;
        }
        if !(status == 200 || status == 206) {
            if attempt >= RETRIES {
                return Err(DownloadError::Failed(format!(
                    "The server answered with status {status}."
                )));
            }
            attempt += 1;
            tokio::time::sleep(Duration::from_millis(500 * (1 << attempt))).await;
            continue;
        }

        // A server that ignores Range sends 200 with the whole file: start over.
        let (mut file, mut done) = if status == 206 && existing > 0 {
            (
                tokio::fs::OpenOptions::new()
                    .append(true)
                    .open(part)
                    .await
                    .map_err(|e| DownloadError::Failed(format!("Could not open the file: {e}")))?,
                existing,
            )
        } else {
            hasher = Sha256::new();
            let f = tokio::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(part)
                .await
                .map_err(|e| DownloadError::Failed(format!("Could not open the file: {e}")))?;
            (f, 0)
        };

        let mut stream = resp.bytes_stream();
        use futures_util::StreamExt;
        let started = Instant::now();
        let mut last_update = Instant::now();
        let mut last_bytes = done;
        let mut dropped: Option<String> = None;
        loop {
            if state.cancel.load(Ordering::SeqCst) {
                return Err(DownloadError::Cancelled);
            }
            match stream.next().await {
                Some(Ok(chunk)) => {
                    file.write_all(&chunk)
                        .await
                        .map_err(|e| DownloadError::Failed(format!("Could not write the file: {e}")))?;
                    hasher.update(&chunk);
                    done += chunk.len() as u64;
                    if last_update.elapsed() >= CHUNK_UPDATE {
                        let speed = if started.elapsed().as_secs_f64() > 0.01 {
                            ((done - last_bytes) as f64 / last_update.elapsed().as_secs_f64())
                                as u64
                        } else {
                            0
                        };
                        let total = if expected_size > 0 {
                            expected_size
                        } else {
                            done
                        };
                        state.set(id, |s| {
                            s.bytes_done = done;
                            s.bytes_total = total;
                            s.speed_bps = speed;
                        });
                        last_update = Instant::now();
                        last_bytes = done;
                    }
                }
                Some(Err(e)) => {
                    dropped = Some(e.to_string());
                    break;
                }
                None => break,
            }
        }
        let _ = file.flush().await;
        drop(file);

        if let Some(why) = dropped {
            if attempt >= RETRIES {
                return Err(DownloadError::Failed(format!(
                    "The connection dropped and could not be restored: {why}"
                )));
            }
            attempt += 1;
            state.log(format!(
                "{id}: connection dropped at {done} bytes; retrying ({attempt}/{RETRIES})"
            ));
            tokio::time::sleep(Duration::from_millis(500 * (1 << attempt))).await;
            continue;
        }
        break;
    }

    let got_len = tokio::fs::metadata(part)
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    if expected_size > 0 && got_len != expected_size {
        return Err(DownloadError::Failed(format!(
            "The download stopped at {got_len} of {expected_size} bytes. Try again."
        )));
    }
    // `hasher` is rebuilt for every attempt, so the final one covers the file.
    let digest = hasher.finalize();
    let got = format!("{digest:x}");
    if !expected_sha.is_empty() && !got.eq_ignore_ascii_case(expected_sha) {
        let _ = tokio::fs::remove_file(part).await;
        return Err(DownloadError::Failed(
            "The file did not match its checksum, so it was deleted. Try again.".to_string(),
        ));
    }
    Ok(())
}

fn extract_zip(archive: &Path, dest: &Path, strip_top: bool) -> Result<(), DownloadError> {
    let tmp = dest.with_file_name(format!(
        "{}.extract",
        dest.file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "item".to_string())
    ));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)
        .map_err(|e| DownloadError::Failed(format!("Could not make the folder: {e}")))?;

    let file = File::open(archive)
        .map_err(|e| DownloadError::Failed(format!("Could not open the archive: {e}")))?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| DownloadError::Failed(format!("Could not read the archive: {e}")))?;

    let result = (|| -> Result<(), DownloadError> {
        for i in 0..zip.len() {
            let mut entry = zip
                .by_index(i)
                .map_err(|e| DownloadError::Failed(format!("Could not read the archive: {e}")))?;
            let Some(name) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
                continue;
            };
            let rel = if strip_top {
                let mut comps = name.components();
                let first = comps.next();
                if !matches!(first, Some(Component::Normal(_))) {
                    name.clone()
                } else {
                    comps.collect::<PathBuf>()
                }
            } else {
                name.clone()
            };
            if rel.as_os_str().is_empty() {
                continue;
            }
            let out = tmp.join(&rel);
            if entry.is_dir() {
                fs::create_dir_all(&out)
                    .map_err(|e| DownloadError::Failed(format!("Could not make the folder: {e}")))?;
            } else {
                if let Some(parent) = out.parent() {
                    fs::create_dir_all(parent).map_err(|e| {
                        DownloadError::Failed(format!("Could not make the folder: {e}"))
                    })?;
                }
                let mut f = File::create(&out)
                    .map_err(|e| DownloadError::Failed(format!("Could not write the file: {e}")))?;
                std::io::copy(&mut entry, &mut f)
                    .map_err(|e| DownloadError::Failed(format!("Could not write the file: {e}")))?;
            }
        }
        Ok(())
    })();

    if let Err(e) = result {
        let _ = fs::remove_dir_all(&tmp);
        return Err(e);
    }
    if dest.exists() {
        // Several items can share one folder (the RVM add-on script, its code
        // and its weights all land in addons/rvm-cutout), so merge into it
        // instead of replacing it.
        merge_into(&tmp, dest)?;
        let _ = fs::remove_dir_all(&tmp);
    } else {
        if let Some(parent) = dest.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::rename(&tmp, dest)
            .map_err(|e| DownloadError::Failed(format!("Could not move the files into place: {e}")))?;
    }
    Ok(())
}

/// Copy every file under `from` into `to`, creating folders as needed and
/// overwriting files of the same name.
fn merge_into(from: &Path, to: &Path) -> Result<(), DownloadError> {
    fs::create_dir_all(to)
        .map_err(|e| DownloadError::Failed(format!("Could not make the folder: {e}")))?;
    let entries = fs::read_dir(from)
        .map_err(|e| DownloadError::Failed(format!("Could not read the folder: {e}")))?;
    for entry in entries {
        let entry =
            entry.map_err(|e| DownloadError::Failed(format!("Could not read the folder: {e}")))?;
        let path = entry.path();
        let target = to.join(entry.file_name());
        if path.is_dir() {
            merge_into(&path, &target)?;
        } else {
            let _ = fs::remove_file(&target);
            fs::rename(&path, &target).map_err(|e| {
                DownloadError::Failed(format!("Could not move the files into place: {e}"))
            })?;
        }
    }
    Ok(())
}

fn replace_file(part: &Path, dest: &Path) -> Result<(), DownloadError> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| DownloadError::Failed(format!("Could not make the folder: {e}")))?;
    }
    let _ = fs::remove_file(dest);
    fs::rename(part, dest)
        .map_err(|e| DownloadError::Failed(format!("Could not move the file into place: {e}")))
}

async fn run_extractor(
    state: &SetupState,
    mut command: tokio::process::Command,
) -> Result<(), DownloadError> {
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    command.kill_on_drop(true);
    let output = tokio::select! {
        output = command.output() => output.map_err(|e| {
            DownloadError::Failed(format!("Could not start archive extraction: {e}"))
        })?,
        _ = async {
            while !state.cancel.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        } => return Err(DownloadError::Cancelled),
    };
    if !output.status.success() {
        return Err(DownloadError::Failed(format!(
            "Archive extraction failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

/// Extract the pinned Windows packages as data. Neither installer is executed.
async fn extract_omnivoice_package(
    state: &SetupState,
    roots: &Roots,
    item: &Item,
    part: &Path,
    dest: &Path,
) -> Result<(), DownloadError> {
    let stage = dest.with_extension("extract");
    let payload = stage.join("payload");
    // The staging folder is dedicated to this item. A previous interrupted
    // process may have left files here; validate only the current extraction.
    if stage.exists() {
        fs::remove_dir_all(&stage)
            .map_err(|e| DownloadError::Failed(format!("Could not clear extraction staging: {e}")))?;
    }
    fs::create_dir_all(&payload)
        .map_err(|e| DownloadError::Failed(format!("Could not make extraction staging: {e}")))?;
    let result = async {
        if item.kind == "7zip-sfx" {
            let tar = std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .ok_or_else(|| DownloadError::Failed("Windows SystemRoot is missing.".into()))?
                .join("System32").join("tar.exe");
            let mut command = tokio::process::Command::new(tar);
            command.arg("-xf").arg(part).arg("-C").arg(&payload)
                .args(["7z.exe", "7z.dll", "License.txt"]);
            run_extractor(state, command).await?;
        } else {
            let extractor = state.manifest.item(OMNIVOICE_EXTRACTOR)
                .filter(|helper| present_state(roots, helper).state == "present-ok")
                .and_then(|helper| dest_path(roots, helper))
                .ok_or_else(|| DownloadError::Failed("The 7-Zip extraction tool is missing.".into()))?
                .join("7z.exe");
            let mut outer_dir = std::ffi::OsString::from("-o");
            outer_dir.push(&stage);
            let mut outer = tokio::process::Command::new(&extractor);
            outer.args(["x", "-y", "-tNsis"]).arg(outer_dir).arg(part)
                .arg("$PLUGINSDIR/app-64.7z");
            run_extractor(state, outer).await?;

            let mut inner_dir = std::ffi::OsString::from("-o");
            inner_dir.push(&payload);
            let mut inner = tokio::process::Command::new(&extractor);
            inner.args(["e", "-y", "-t7z"]).arg(inner_dir)
                .arg(stage.join("$PLUGINSDIR").join("app-64.7z"))
                .args(["resources/bin/tts-server-windows-x86_64.exe", "resources/bin/*.dll"]);
            run_extractor(state, inner).await?;
        }

        if !folder_files_present(&payload, item) {
            return Err(DownloadError::Failed("The archive is missing expected runtime files.".into()));
        }
        if state.cancel.load(Ordering::SeqCst) {
            return Err(DownloadError::Cancelled);
        }
        if dest.exists() {
            merge_into(&payload, dest)?;
        } else {
            fs::rename(&payload, dest)
                .map_err(|e| DownloadError::Failed(format!("Could not install the extracted files: {e}")))?;
        }
        Ok(())
    }.await;
    let _ = fs::remove_dir_all(&stage);
    result
}

/// Download and install one item. External items are never downloaded.
async fn install_item(
    state: &Arc<SetupState>,
    roots: &Roots,
    item: &Item,
) -> Result<(), DownloadError> {
    if item.kind == "external" {
        state.set(&item.id, |s| {
            s.state = "external".to_string();
            s.message = Some(external_message(item));
        });
        return Ok(());
    }
    if item.kind == "env" {
        return run_env_item(state, roots, item);
    }
    let Some(dest) = dest_path(roots, item) else {
        return Err(DownloadError::Failed(
            "This item has no destination folder.".to_string(),
        ));
    };
    let url = state.manifest.resolved_url(item);

    let is_archive = matches!(
        item.kind.as_str(), "zip" | "git-archive" | "7zip-sfx" | "voicestudio-runtime"
    );
    let part = if is_archive {
        dest.with_file_name(format!(
            "{}.part",
            dest.file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "item".to_string())
        ))
    } else if item.kind == "python" {
        dest.with_file_name("python313.part")
    } else {
        PathBuf::from(format!("{}.part", dest.display()))
    };

    download_to_part(state, &item.id, &url, &part, item.size_bytes, &item.sha256).await?;

    match item.kind.as_str() {
        "zip" | "git-archive" => {
            extract_zip(&part, &dest, item.strip_top)?;
            let _ = fs::remove_file(&part);
            if dest.is_dir() {
                write_cache(&dest);
            }
        }
        "7zip-sfx" | "voicestudio-runtime" => {
            state.set(&item.id, |s| s.message = Some("Extracting runtime files…".into()));
            extract_omnivoice_package(state, roots, item, &part, &dest).await?;
            let _ = fs::remove_file(&part);
        }
        "python" => {
            // A .nupkg is a zip: extract so tools\python.exe lands in dest.
            extract_zip(&part, &dest, false)?;
            let _ = fs::remove_file(&part);
            write_cache(&dest);
        }
        _ => {
            replace_file(&part, &dest)?;
            write_cache(&dest);
        }
    }
    state.set(&item.id, |s| {
        s.state = "done".to_string();
        s.bytes_done = item.size_bytes;
        s.bytes_total = item.size_bytes;
        s.speed_bps = 0;
        s.message = None;
    });
    state.log(format!("{}: installed", item.id));
    Ok(())
}

fn external_message(item: &Item) -> String {
    if item.id == "ollama-windows" {
        if ollama_present() {
            "Ollama is installed on this PC.".to_string()
        } else {
            "Ollama is not installed. Get it from ollama.com (it is a separate install)."
                .to_string()
        }
    } else {
        "This model lives in Ollama. Pull it from the Ollama app when you want the local Writer."
            .to_string()
    }
}

fn ollama_present() -> bool {
    command_ok("ollama", &["--version"])
}

fn run_env_item(
    state: &Arc<SetupState>,
    roots: &Roots,
    item: &Item,
) -> Result<(), DownloadError> {
    let engine = item
        .engine
        .clone()
        .unwrap_or_else(|| item.dest.clone());
    let base = roots
        .envs
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| roots.envs.clone());
    let script = find_build_script(&roots.envs).ok_or_else(|| {
        DownloadError::Failed(
            "The environment builder (setup/build_envs.ps1) is missing from this install."
                .to_string(),
        )
    })?;
    let wheels = roots.envs.join("wheels");
    let _ = fs::create_dir_all(&wheels);
    state.log(format!("{}: building the {engine} environment", item.id));

    let mut cmd = std::process::Command::new("powershell");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
    ])
    .arg(&script)
    .arg("-BaseDir")
    .arg(&base)
    .arg("-Engine")
    .arg(&engine)
    .arg("-WheelsDir")
    .arg(&wheels)
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped());
    // Windows PowerShell 5.1 started from PowerShell 7 inherits a PSModulePath
    // full of PS7 module folders, and then cannot find its own Utility module
    // (Get-FileHash). Removing the variable makes 5.1 rebuild its default list.
    cmd.env_remove("PSModulePath");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| DownloadError::Failed(format!("Could not start the environment builder: {e}")))?;
    // Both streams feed the setup log. Stderr matters most: the builder's
    // `throw` messages (download, hash, pip) go there, and a piped stderr that
    // nobody reads would also block the child once the pipe buffer fills.
    if let Some(out) = child.stdout.take() {
        spawn_log_reader(Arc::clone(state), item.id.clone(), out);
    }
    if let Some(err) = child.stderr.take() {
        spawn_log_reader(Arc::clone(state), item.id.clone(), err);
    }
    let status = child
        .wait()
        .map_err(|e| DownloadError::Failed(format!("The environment builder failed: {e}")))?;
    if !status.success() {
        return Err(DownloadError::Failed(
            "The environment builder stopped with an error. See the log lines.".to_string(),
        ));
    }
    write_cache(&roots.envs.join(&item.dest));
    state.set(&item.id, |s| {
        s.state = "done".to_string();
        s.message = None;
    });
    Ok(())
}

fn spawn_log_reader(
    state: Arc<SetupState>,
    id: String,
    stream: impl std::io::Read + Send + 'static,
) {
    std::thread::spawn(move || {
        use std::io::BufRead;
        let reader = std::io::BufReader::new(stream);
        for line in reader.lines().flatten() {
            if line.trim().is_empty() {
                continue;
            }
            state.log(format!("{id}: {line}"));
            state.set(&id, |s| s.message = Some(line));
        }
    });
}

/// Look for `setup/build_envs.ps1`: `CIVICAVATAR_SETUP_DIR`, then the app
/// folder and its parents, then the current folder.
fn find_build_script(envs: &Path) -> Option<PathBuf> {
    let name = Path::new("setup").join("build_envs.ps1");
    if let Ok(dir) = std::env::var("CIVICAVATAR_SETUP_DIR") {
        let p = PathBuf::from(dir).join("build_envs.ps1");
        if p.is_file() {
            return Some(p);
        }
    }
    let mut bases = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            bases.push(dir.to_path_buf());
        }
    }
    if let Some(parent) = envs.parent() {
        bases.push(parent.to_path_buf());
    }
    if let Ok(cwd) = std::env::current_dir() {
        bases.push(cwd);
    }
    for base in bases {
        let mut here = Some(base);
        for _ in 0..5 {
            let Some(dir) = here else { break };
            let candidate = dir.join(&name);
            if candidate.is_file() {
                return Some(candidate);
            }
            here = dir.parent().map(Path::to_path_buf);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Running a download job
// ---------------------------------------------------------------------------

/// The items that fit this PC and, when `only` names ids, only those ids.
pub fn selected_items(state: &SetupState, hw: &Hardware, only: &[String]) -> Vec<Item> {
    state
        .manifest
        .items
        .iter()
        .filter(|i| hardware_matches(hw, &i.hardware))
        .filter(|i| {
            only.is_empty() || only.contains(&i.id)
                || (i.id == OMNIVOICE_EXTRACTOR && only.iter().any(|id| id == OMNIVOICE_RUNTIME))
        })
        .cloned()
        .collect()
}

/// The disk space the selected items need (installed size when known).
/// Setup never downloads `external` items, so they do not count.
pub fn disk_total(items: &[Item]) -> u64 {
    items
        .iter()
        .filter(|i| i.kind != "external")
        .map(|i| i.installed_bytes.unwrap_or(i.size_bytes))
        .sum()
}

/// The page's item list: the cached present state, with live progress taking
/// over for items that were downloaded in this run.
pub fn plan_for(state: &SetupState, roots: &Roots, hw: &Hardware) -> ItemsResponse {
    let mut items = Vec::new();
    let mut total_bytes = 0u64;
    let mut done_bytes = 0u64;
    for item in state
        .manifest
        .items
        .iter()
        .filter(|i| hardware_matches(hw, &i.hardware))
    {
        let mut st = present_state(roots, item);
        // A finished item is reported by its present state ("present-ok"), so
        // the plan reads the same after a restart as it did at the end of a run.
        if let Some(live) = state.progress_of(&item.id) {
            if matches!(
                live.state.as_str(),
                "downloading" | "failed" | "cancelled" | "skipped"
            ) {
                st = live;
            }
        }
        if item.kind != "external" {
            total_bytes = total_bytes.saturating_add(item.size_bytes);
            if matches!(st.state.as_str(), "present-ok" | "done") {
                done_bytes = done_bytes.saturating_add(item.size_bytes);
            }
        }
        items.push(st);
    }
    ItemsResponse {
        running: state.is_running(),
        items,
        total_bytes,
        done_bytes,
    }
}

/// Download the selected items one at a time. Called from a spawned task.
pub async fn run_job(state: Arc<SetupState>, roots: Roots, items: Vec<Item>) {
    for item in items {
        if state.cancel.load(Ordering::SeqCst) {
            state.set_state(&item.id, "cancelled");
            continue;
        }
        *state.current.lock().unwrap() = Some(item.id.clone());
        let mut st = base_state(&item);
        st.state = "downloading".to_string();
        state.set(&item.id, |s| *s = st);
        state.log(format!("{}: starting", item.id));
        match install_item(&state, &roots, &item).await {
            Ok(()) => {}
            Err(DownloadError::Cancelled) => {
                state.set_state(&item.id, "cancelled");
                state.log(format!("{}: cancelled; the partial file is kept", item.id));
            }
            Err(DownloadError::NotFound) => {
                state.set(&item.id, |s| {
                    s.state = "skipped".to_string();
                    s.message = Some("Not published yet.".to_string());
                });
                state.log(format!("{}: not published yet; skipped", item.id));
            }
            Err(DownloadError::Failed(m)) => state.fail(&item.id, m),
        }
    }
    *state.current.lock().unwrap() = None;
    state.log("done".to_string());
    state.running.store(false, Ordering::SeqCst);
}

// ---------------------------------------------------------------------------
// Pre-checks
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize)]
pub struct Check {
    pub id: String,
    pub label: String,
    /// ok | warn | fail
    pub level: String,
    pub detail: String,
}

fn check(id: &str, label: &str, level: &str, detail: impl Into<String>) -> Check {
    Check {
        id: id.to_string(),
        label: label.to_string(),
        level: level.to_string(),
        detail: detail.into(),
    }
}

/// Windows 11 is build 22000 and later.
pub fn os_build_check(build: u32) -> Check {
    if build >= 22000 {
        check(
            "windows",
            "Windows",
            "ok",
            format!("Windows 11 (build {build})."),
        )
    } else if build == 0 {
        check(
            "windows",
            "Windows",
            "warn",
            "Could not read the Windows build number.",
        )
    } else {
        check(
            "windows",
            "Windows",
            "fail",
            format!("This app needs Windows 11. This PC reports build {build}."),
        )
    }
}

/// Free space must cover the selected download plus 10%.
pub fn needed_with_margin(total: u64) -> u64 {
    total + total / 10
}

pub fn disk_check(free: u64, needed: u64) -> Check {
    let need = needed_with_margin(needed);
    let gb = |b: u64| format!("{:.1} GB", b as f64 / 1_073_741_824.0);
    if free >= need {
        check(
            "disk",
            "Free space",
            "ok",
            format!("{} free; this setup needs about {}.", gb(free), gb(need)),
        )
    } else {
        check(
            "disk",
            "Free space",
            "fail",
            format!(
                "Not enough free space: {} free, about {} needed. Free some space and try again.",
                gb(free),
                gb(need)
            ),
        )
    }
}

fn run_cmd(program: &str, args: &[&str]) -> Option<String> {
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let (tx, rx) = std::sync::mpsc::channel();
    if let Some(mut out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = out.read_to_string(&mut s);
            let _ = tx.send(s);
        });
    }
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let text = rx.recv_timeout(Duration::from_secs(1)).unwrap_or_default();
                return if status.success() { Some(text) } else { None };
            }
            Ok(None) => {}
            Err(_) => return None,
        }
        if Instant::now() >= deadline {
            // Kill only the child this check started, never by image name.
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn command_ok(program: &str, args: &[&str]) -> bool {
    run_cmd(program, args).is_some()
}

fn windows_build() -> u32 {
    run_cmd(
        "powershell",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[System.Environment]::OSVersion.Version.Build",
        ],
    )
    .and_then(|t| t.trim().parse().ok())
    .unwrap_or(0)
}

/// The sentence shown when this PC's graphics chip is not supported.
pub const UNSUPPORTED_GPU_SENTENCE: &str = "CivicAvatar Studio 1.0 needs an AMD Ryzen AI Max (Radeon 8060S class) graphics chip. Other graphics chips are not supported yet.";

/// v1.0 runs only on AMD Ryzen AI Max (gfx1151: Radeon 8050S/8060S).
fn is_gfx1151(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("8060s") || n.contains("8050s") || n.contains("gfx1151")
}

/// True when this PC has the one graphics chip v1.0 supports.
pub fn supports_v1_gpu(hw: &Hardware) -> bool {
    hw.gpus.iter().any(|g| g.vendor == "amd" && is_gfx1151(&g.name))
}

pub fn gpu_check(hw: &Hardware) -> Check {
    if !supports_v1_gpu(hw) {
        return check("gpu", "Graphics card", "fail", UNSUPPORTED_GPU_SENTENCE);
    }
    let names: Vec<String> = hw
        .gpus
        .iter()
        .filter(|g| g.vendor == "amd" && is_gfx1151(&g.name))
        .map(|g| format!("{} ({})", g.name, g.vendor))
        .collect();
    let driver = run_cmd(
        "powershell",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-CimInstance Win32_VideoController | Select-Object -First 1).DriverVersion",
        ],
    )
    .map(|t| t.trim().to_string())
    .filter(|t| !t.is_empty());
    let detail = match driver {
        Some(v) => format!("{} - driver {v}.", names.join(", ")),
        None => format!("{}.", names.join(", ")),
    };
    check("gpu", "Graphics card", "ok", detail)
}

fn free_disk(data_root: &Path) -> u64 {
    let drive = data_root
        .components()
        .find_map(|c| match c {
            Component::Prefix(p) => Some(p.as_os_str().to_string_lossy().to_string()),
            _ => None,
        })
        .map(|p| p.trim_end_matches('\\').to_string());
    let Some(letter) = drive else {
        return 0;
    };
    let script = format!("(Get-PSDrive -Name '{}').Free", letter.trim_end_matches(':'));
    run_cmd(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", &script],
    )
    .and_then(|t| t.trim().parse().ok())
    .unwrap_or(0)
}

fn ollama_check() -> Check {
    if ollama_present() {
        let version = run_cmd("ollama", &["--version"])
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "installed".to_string());
        check("ollama", "Ollama", "ok", version)
    } else {
        check(
            "ollama",
            "Ollama",
            "warn",
            "Ollama is not installed. The local Writer needs it; voice, ears and video do not.",
        )
    }
}

/// Run every pre-check. The blocking work happens on a blocking thread.
pub async fn run_checks(cfg: &AppConfig, hw: &Hardware, selected_total: u64) -> Vec<Check> {
    let data_root = cfg.data_root.clone();
    let hw2 = hw.clone();
    let selected = selected_total;
    tokio::task::spawn_blocking(move || {
        let build = windows_build();
        let free = free_disk(&data_root);
        vec![
            os_build_check(build),
            gpu_check(&hw2),
            disk_check(free, selected),
            ollama_check(),
        ]
    })
    .await
    .unwrap_or_else(|_| vec![])
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod setup_tests {
    use super::*;

    use std::sync::atomic::AtomicUsize;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ca-setup-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn roots(dir: &Path) -> Roots {
        Roots {
            models: dir.join("models"),
            tools: dir.join("tools"),
            envs: dir.join("envs"),
        }
    }

    fn hw() -> Hardware {
        Hardware {
            os: "windows".to_string(),
            cpu: "test".to_string(),
            ram_gb: 32,
            gpus: vec![crate::hardware::Gpu {
                name: "AMD Radeon test".to_string(),
                vendor: "amd".to_string(),
                vram_gb: None,
                note: None,
            }],
            services: crate::hardware::Services {
                gufo: false,
                ollama: false,
                flashhead_python: false,
            },
        }
    }

    fn sha_hex(bytes: &[u8]) -> String {
        let mut h = Sha256::new();
        h.update(bytes);
        format!("{:x}", h.finalize())
    }

    /// A small HTTP/1.1 server. The first response (when `cut_at` is set)
    /// declares the full length but sends only `cut_at` bytes and closes the
    /// socket, so the client sees a dropped connection. Later Range requests
    /// answer 206 correctly.
    async fn serve(
        body: Vec<u8>,
        cut_at: Option<usize>,
        not_found: bool,
    ) -> std::net::SocketAddr {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let body = Arc::new(body);
        let count = Arc::new(AtomicUsize::new(0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let body = Arc::clone(&body);
                let count = Arc::clone(&count);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let mut nread = 0;
                    loop {
                        let n = match sock.read(&mut buf[nread..]).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        nread += n;
                        if buf[..nread].windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let req = String::from_utf8_lossy(&buf[..nread]).to_string();
                    if not_found {
                        let _ = sock
                            .write_all(
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            )
                            .await;
                        return;
                    }
                    let start = req
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                        .and_then(|l| l.split("bytes=").nth(1))
                        .and_then(|v| v.trim().trim_end_matches('-').parse::<usize>().ok())
                        .unwrap_or(0);
                    let n = count.fetch_add(1, Ordering::SeqCst);
                    if start > 0 && start <= body.len() {
                        let rest = &body[start..];
                        let head = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                            rest.len(),
                            start,
                            body.len() - 1,
                            body.len()
                        );
                        let _ = sock.write_all(head.as_bytes()).await;
                        let _ = sock.write_all(rest).await;
                    } else {
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = sock.write_all(head.as_bytes()).await;
                        let cut = if n == 0 {
                            cut_at.unwrap_or(body.len()).min(body.len())
                        } else {
                            body.len()
                        };
                        let _ = sock.write_all(&body[..cut]).await;
                    }
                    let _ = sock.shutdown().await;
                });
            }
        });
        addr
    }

    fn one_item(id: &str, url: String, size: u64, sha: &str, kind: &str, dest: &str) -> Item {
        Item {
            id: id.to_string(),
            kind: kind.to_string(),
            url,
            size_bytes: size,
            installed_bytes: None,
            sha256: sha.to_string(),
            root: "tools".to_string(),
            dest: dest.to_string(),
            strip_top: true,
            host: None,
            engine: None,
            licence: "MIT".to_string(),
            hardware: "any".to_string(),
            group: "test".to_string(),
            required: true,
            files: None,
        }
    }

    async fn run(state: Arc<SetupState>, roots: Roots, items: Vec<Item>) {
        run_job(state.clone(), roots, items).await;
    }

    #[tokio::test]
    async fn downloads_and_matches_the_hash() {
        let dir = temp_dir("ok");
        let body = b"hello setup".to_vec();
        let addr = serve(body.clone(), None, false).await;
        let item = one_item(
            "file",
            format!("http://{addr}/f"),
            body.len() as u64,
            &sha_hex(&body),
            "file",
            "out.bin",
        );
        let state = Arc::new(SetupState::from_manifest(Manifest {
            schema: 1,
            release_base: String::new(),
            items: vec![item.clone()],
        }));
        run(state.clone(), roots(&dir), vec![item]).await;
        let dest = dir.join("tools").join("out.bin");
        assert!(dest.is_file());
        assert_eq!(fs::read(&dest).unwrap(), body);
        assert_eq!(state.progress_of("file").unwrap().state, "done");
        assert!(marker_path(&dest).is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn resumes_after_a_dropped_connection() {
        let dir = temp_dir("resume");
        let body: Vec<u8> = (0..40_000u32).map(|i| (i % 251) as u8).collect();
        let addr = serve(body.clone(), Some(15_000), false).await;
        let item = one_item(
            "file",
            format!("http://{addr}/f"),
            body.len() as u64,
            &sha_hex(&body),
            "file",
            "out.bin",
        );
        let state = Arc::new(SetupState::from_manifest(Manifest {
            schema: 1,
            release_base: String::new(),
            items: vec![item.clone()],
        }));
        run(state.clone(), roots(&dir), vec![item]).await;
        assert_eq!(state.progress_of("file").unwrap().state, "done");
        assert_eq!(fs::read(dir.join("tools").join("out.bin")).unwrap(), body);
        assert!(
            state.log_lines().iter().any(|l| l.contains("resuming")),
            "log should show a Range resume: {:?}",
            state.log_lines()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_bad_hash_deletes_the_part_file() {
        let dir = temp_dir("bad");
        let body = b"not what you expected".to_vec();
        let addr = serve(body.clone(), None, false).await;
        let item = one_item(
            "file",
            format!("http://{addr}/f"),
            body.len() as u64,
            "0000000000000000000000000000000000000000000000000000000000000000",
            "file",
            "out.bin",
        );
        let state = Arc::new(SetupState::from_manifest(Manifest {
            schema: 1,
            release_base: String::new(),
            items: vec![item.clone()],
        }));
        run(state.clone(), roots(&dir), vec![item]).await;
        let st = state.progress_of("file").unwrap();
        assert_eq!(st.state, "failed");
        assert!(st.message.unwrap().contains("checksum"));
        assert!(!dir.join("tools").join("out.bin").exists());
        assert!(!dir.join("tools").join("out.bin.part").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_404_release_item_is_skipped() {
        let dir = temp_dir("404");
        let addr = serve(Vec::new(), None, true).await;
        let mut item = one_item("rel", format!("http://{addr}/f"), 10, "", "file", "out.bin");
        item.host = Some("civicavatar-release".to_string());
        let state = Arc::new(SetupState::from_manifest(Manifest {
            schema: 1,
            release_base: format!("http://{addr}"),
            items: vec![item.clone()],
        }));
        run(state.clone(), roots(&dir), vec![item]).await;
        let st = state.progress_of("rel").unwrap();
        assert_eq!(st.state, "skipped");
        assert!(st.message.unwrap().contains("Not published yet"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_zip_strips_its_single_top_folder() {
        let dir = temp_dir("zip");
        let mut buf = Vec::new();
        {
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            w.start_file("top/model.txt", opts).unwrap();
            w.write_all(b"weights").unwrap();
            w.finish().unwrap();
        }
        let addr = serve(buf.clone(), None, false).await;
        let item = one_item(
            "code",
            format!("http://{addr}/f"),
            buf.len() as u64,
            &sha_hex(&buf),
            "git-archive",
            "thecode",
        );
        let state = Arc::new(SetupState::from_manifest(Manifest {
            schema: 1,
            release_base: String::new(),
            items: vec![item.clone()],
        }));
        run(state.clone(), roots(&dir), vec![item]).await;
        assert_eq!(state.progress_of("code").unwrap().state, "done");
        assert_eq!(
            fs::read(dir.join("tools").join("thecode").join("model.txt")).unwrap(),
            b"weights"
        );
        assert!(!dir.join("tools").join("thecode").join("top").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_zip_merges_into_a_folder_that_already_has_files() {
        let dir = temp_dir("zip-merge");
        let dest = dir.join("tools").join("addons").join("rvm-cutout");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("rvm_resnet50.pth"), b"weights").unwrap();

        let mut buf = Vec::new();
        {
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            w.start_file("rvm_cutout.py", opts).unwrap();
            w.write_all(b"# script").unwrap();
            w.finish().unwrap();
        }
        let addr = serve(buf.clone(), None, false).await;
        let mut item = one_item(
            "addon",
            format!("http://{addr}/f"),
            buf.len() as u64,
            &sha_hex(&buf),
            "zip",
            "addons/rvm-cutout",
        );
        item.strip_top = false;
        let state = Arc::new(SetupState::from_manifest(Manifest {
            schema: 1,
            release_base: String::new(),
            items: vec![item.clone()],
        }));
        run(state.clone(), roots(&dir), vec![item]).await;
        assert_eq!(state.progress_of("addon").unwrap().state, "done");
        assert_eq!(fs::read(dest.join("rvm_cutout.py")).unwrap(), b"# script");
        // The file that was already there is kept.
        assert_eq!(fs::read(dest.join("rvm_resnet50.pth")).unwrap(), b"weights");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_present_cache_avoids_a_rehash_and_spots_a_change() {
        let dir = temp_dir("cache");
        let roots = roots(&dir);
        let body = b"present".to_vec();
        let mut item = one_item("file", "http://unused/f".to_string(), body.len() as u64, &sha_hex(&body), "file", "out.bin");
        item.root = "models".to_string();
        let dest = dest_path(&roots, &item).unwrap();
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, &body).unwrap();
        write_cache(&dest);

        assert_eq!(present_state(&roots, &item).state, "present-ok");
        // Appending changes the size, so the cache no longer matches.
        fs::OpenOptions::new()
            .append(true)
            .open(&dest)
            .unwrap()
            .write_all(b"x")
            .unwrap();
        assert_eq!(present_state(&roots, &item).state, "present-bad-hash");
        let _ = fs::remove_dir_all(&dir);
    }

    /// The environment builder runs Windows PowerShell 5.1. Started from
    /// PowerShell 7 with PS7 module folders on PSModulePath, 5.1 cannot find
    /// Get-FileHash; with the variable removed it can.
    #[test]
    fn powershell_without_psmodulepath_can_hash_a_file() {
        let run = |ps7_modules: bool| {
            let mut cmd = std::process::Command::new("powershell");
            cmd.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "(Get-FileHash $env:WINDIR\\win.ini).Hash",
            ]);
            if ps7_modules {
                cmd.env(
                    "PSModulePath",
                    r"C:\Program Files\PowerShell\7\Modules",
                );
            } else {
                cmd.env_remove("PSModulePath");
            }
            cmd.output()
        };
        let removed = run(false).expect("spawn powershell");
        assert!(
            removed.status.success(),
            "Get-FileHash failed with PSModulePath removed: {}",
            String::from_utf8_lossy(&removed.stderr)
        );
        // The control: a PS7-only module path is what breaks it.
        let broken = run(true).expect("spawn powershell");
        assert!(!broken.status.success());
    }

    #[test]
    fn gufo_is_extracted_without_stripping_a_top_folder() {
        // The gufo zip has no single top folder: gufo.exe sits at the root.
        // Stripping the first path component dropped the executable entirely.
        let m = Manifest::builtin();
        let gufo = m.item("gufo-windows").unwrap();
        assert!(!gufo.strip_top);
        assert_eq!(gufo.files.as_ref().unwrap()[0].path, "gufo.exe");
    }

    #[test]
    fn setup_selects_omnivoice_and_keeps_gufo() {
        let state = SetupState::from_manifest(Manifest::builtin());
        let default = selected_items(&state, &hw(), &[]);
        for id in [
            OMNIVOICE_EXTRACTOR,
            OMNIVOICE_RUNTIME,
            "omnivoice-base-q8",
            "omnivoice-tokenizer-q8",
            "gufo-windows",
            "qwen3-tts-model",
            "qwen3-asr-model-1",
        ] {
            assert!(default.iter().any(|item| item.id == id && item.required), "{id}");
        }
        let retry = selected_items(&state, &hw(), &[OMNIVOICE_RUNTIME.to_string()]);
        let ids: Vec<_> = retry.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, [OMNIVOICE_EXTRACTOR, OMNIVOICE_RUNTIME]);
    }

    #[test]
    fn setup_allows_one_install_at_a_time() {
        let state = SetupState::from_manifest(Manifest::builtin());
        assert!(state.try_begin());
        state.request_cancel();
        state.log("first request still owns the install");
        assert!(!state.try_begin());
        assert!(state.cancel.load(Ordering::SeqCst));
        assert_eq!(state.log_lines(), ["first request still owns the install"]);
    }

    #[test]
    fn a_shared_folder_is_not_present_until_this_item_s_file_lands() {
        let dir = temp_dir("folder-files");
        let roots = roots(&dir);
        let mut item = one_item(
            "addon",
            "http://unused/f".to_string(),
            10,
            "",
            "zip",
            "addons/rvm-cutout",
        );
        item.files = Some(vec![FileEntry {
            path: "rvm_cutout.py".to_string(),
            size_bytes: 5,
        }]);
        let dest = dest_path(&roots, &item).unwrap();
        fs::create_dir_all(&dest).unwrap();
        // Weights from another item make the folder non-empty, but not complete.
        fs::write(dest.join("rvm_resnet50.pth"), b"weights").unwrap();
        assert_eq!(present_state(&roots, &item).state, "missing");
        fs::write(dest.join("rvm_cutout.py"), b"#stub").unwrap();
        assert_eq!(present_state(&roots, &item).state, "present-ok");
        // The add-on item in the real manifest lists its script.
        let m = Manifest::builtin();
        let addon = m.item("rvm-cutout-addon").unwrap();
        assert_eq!(
            addon.files.as_ref().unwrap()[0].path,
            "rvm_cutout.py"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn disk_total_leaves_out_what_setup_does_not_download() {
        let state = SetupState::from_manifest(Manifest::builtin());
        let all = selected_items(&state, &hw(), &[]);
        let external: Vec<_> = all.iter().filter(|i| i.kind == "external").collect();
        // The Ollama model is about 19 GB and is a separate install.
        assert!(external.iter().any(|i| i.size_bytes > 10_000_000_000));
        let downloaded: Vec<_> = all
            .iter()
            .filter(|i| i.kind != "external")
            .cloned()
            .collect();
        let expected: u64 = downloaded
            .iter()
            .map(|i| i.installed_bytes.unwrap_or(i.size_bytes))
            .sum();
        assert_eq!(disk_total(&all), expected);
    }

    #[test]
    fn disk_check_math() {
        assert_eq!(needed_with_margin(1_000), 1_100);
        assert_eq!(disk_check(2_000, 1_000).level, "ok");
        assert_eq!(disk_check(1_000, 1_000).level, "fail");
        assert_eq!(os_build_check(22631).level, "ok");
        assert_eq!(os_build_check(19045).level, "fail");
        // Hardware matching: the AMD item fits an AMD PC, the any item fits all.
        assert!(hardware_matches(&hw(), "amd-gfx1151"));
        assert!(hardware_matches(&hw(), "any"));
    }

    fn with_gpu(name: &str, vendor: &str) -> Hardware {
        let mut h = hw();
        h.gpus = vec![crate::hardware::Gpu {
            name: name.to_string(),
            vendor: vendor.to_string(),
            vram_gb: None,
            note: None,
        }];
        h
    }

    #[test]
    fn gpu_check_amd_gfx1151_is_ok() {
        let h = with_gpu("AMD Radeon(TM) 8060S Graphics", "amd");
        assert!(supports_v1_gpu(&h));
        let c = gpu_check(&h);
        assert_eq!(c.level, "ok");
    }

    #[test]
    fn gpu_check_nvidia_fails_with_the_required_sentence() {
        let h = with_gpu("NVIDIA GeForce RTX 4090", "nvidia");
        assert!(!supports_v1_gpu(&h));
        let c = gpu_check(&h);
        assert_eq!(c.level, "fail");
        assert_eq!(c.detail, UNSUPPORTED_GPU_SENTENCE);
    }

    #[test]
    fn gpu_check_amd_without_gfx1151_fails() {
        let h = with_gpu("AMD Radeon RX 7900 XTX", "amd");
        let c = gpu_check(&h);
        assert_eq!(c.level, "fail");
        assert_eq!(c.detail, UNSUPPORTED_GPU_SENTENCE);
    }

    #[test]
    fn release_base_templates_are_filled() {
        let manifest = Manifest::builtin();
        let item = manifest.item("insightface-wheel").unwrap();
        let url = manifest.resolved_url(item);
        assert!(url.starts_with("https://github.com/"));
        assert!(url.ends_with("/insightface-0.7.3-cp313-cp313-win_amd64.whl"));
        assert!(!url.contains("{release_base}"));
        assert!(!url.contains("{version}"));
    }

    #[test]
    fn the_release_base_override_fills_the_release_urls() {
        let m = Manifest::builtin().with_release_base(Some("http://127.0.0.1:8899/".into()));
        let url = m.resolved_url(m.item("insightface-wheel").unwrap());
        assert_eq!(
            url,
            "http://127.0.0.1:8899/insightface-0.7.3-cp313-cp313-win_amd64.whl"
        );
        // An empty override keeps the compiled-in base.
        let m = Manifest::builtin().with_release_base(Some("   ".into()));
        assert!(m
            .resolved_url(m.item("insightface-wheel").unwrap())
            .starts_with("https://github.com/"));
    }

    #[test]
    fn version_is_filled_in_the_filename_not_just_the_base() {
        let m = Manifest::builtin().with_release_base(Some("http://127.0.0.1:8899".into()));
        let url = m.resolved_url(m.item("rvm-cutout-addon").unwrap());
        assert_eq!(
            url,
            format!(
                "http://127.0.0.1:8899/rvm-cutout-addon-{}.zip",
                env!("CARGO_PKG_VERSION")
            )
        );
        assert!(!url.contains('{'));
    }

    #[test]
    fn engine_models_land_where_the_engines_read_them() {
        let m = Manifest::builtin();
        // twin_core.py reads <aligner_dir>/models/Qwen3-ForcedAligner-0.6B-hf,
        // and the aligner dir default is <tools>/aligner.
        let aligner = m.item("qwen3-forcedaligner-0.6b").unwrap();
        assert_eq!(aligner.root, "tools");
        assert_eq!(
            aligner.dest,
            "aligner/models/Qwen3-ForcedAligner-0.6B-hf/model.safetensors"
        );
        // The tokenizer/config files the engines read are separate items.
        for id in [
            "aligner-config.json",
            "aligner-processor-config",
            "aligner-tokenizer",
            "aligner-tokenizer-config",
            "aligner-chat-template",
            "tts-config",
            "tts-merges",
            "tts-vocab",
            "tts-speech-tokenizer-config",
            "asr-config",
            "asr-tokenizer-config",
            "asr-index",
        ] {
            assert!(m.item(id).is_some(), "missing manifest item {id}");
        }
    }

    #[test]
    fn every_manifest_item_has_the_required_fields() {
        let manifest = Manifest::builtin();
        assert_eq!(manifest.schema, 1);
        for item in &manifest.items {
            assert!(!item.id.is_empty(), "id");
            assert!(
                matches!(
                    item.kind.as_str(),
                    "file" | "zip" | "git-archive" | "python" | "env" | "external"
                        | "7zip-sfx" | "voicestudio-runtime"
                ),
                "kind for {}",
                item.id
            );
            assert!(!item.url.is_empty(), "url for {}", item.id);
            assert!(!item.licence.is_empty(), "licence for {}", item.id);
            assert!(!item.hardware.is_empty(), "hardware for {}", item.id);
            assert!(!item.group.is_empty(), "group for {}", item.id);
            assert!(!item.dest.is_empty(), "dest for {}", item.id);
            if item.kind != "external" {
                assert!(!item.sha256.is_empty(), "sha256 for {}", item.id);
                assert!(item.size_bytes > 0, "size for {}", item.id);
                assert!(
                    matches!(item.root.as_str(), "models" | "tools" | "envs"),
                    "root for {}",
                    item.id
                );
            }
            if item.host.as_deref() == Some("civicavatar-release") {
                assert!(item.url.starts_with("{release_base}/"), "template for {}", item.id);
            } else if item.kind != "env" && item.kind != "external" {
                assert!(
                    item.url.starts_with("https://"),
                    "https url for {}",
                    item.id
                );
            }
        }
    }
}

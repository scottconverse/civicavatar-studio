use serde::Deserialize;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct AppConfig {
    /// The data root all other folders hang from (`<root>/engine-tests` too).
    pub data_root: PathBuf,
    /// Model weights root (`<data_root>/models` unless set).
    pub models_dir: PathBuf,
    /// Tools root: FFmpeg, Gufo, the engine repos (`<data_root>/tools`).
    pub tools_dir: PathBuf,
    pub db_path: PathBuf,
    pub profiles_dir: PathBuf,
    pub outputs_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub gufo_exe: PathBuf,
    pub gufo_models_dir: PathBuf,
    pub gufo_tts_port: u16,
    /// Full path of the FFmpeg build shipped with the app (or from
    /// `CIVICAVATAR_FFMPEG_DIR`). Falls back to `ffmpeg` on PATH.
    pub ffmpeg_exe: PathBuf,
    /// Full path of the matching ffprobe executable.
    pub ffprobe_exe: PathBuf,
    pub port: u16,
    pub flashhead_repo: PathBuf,
    pub flashhead_python: PathBuf,
    pub flashhead_warm_worker: PathBuf,
    pub flashhead_ckpt_dir: PathBuf,
    pub wav2vec_dir: PathBuf,
    pub backgrounds_dir: PathBuf,
    pub matting_dir: PathBuf,
    /// The separate GPL-3.0 RVM cutout add-on (script, RVM code and weights).
    /// Default `<tools>/addons/rvm-cutout`; `CIVICAVATAR_RVM_ADDON_DIR` or the
    /// settings key overrides it.
    pub rvm_addon_dir: PathBuf,
    /// LatentSync 1.5 source checkout (holds `latentsync/` and `checkpoints/`).
    pub latentsync_dir: PathBuf,
    /// Qwen3-ForcedAligner folder (models).
    pub aligner_dir: PathBuf,
    /// Sealed Python environments root; engine pythons live in
    /// `<envs>/<engine>/Scripts/python.exe`.
    pub envs_dir: PathBuf,
    /// Resolved LatentSync Python (env > settings > `<envs>/latentsync`).
    pub latentsync_python: PathBuf,
    /// Resolved forced-aligner Python (env > settings > `<envs>/aligner`).
    pub aligner_python: PathBuf,
    /// Folder of the built React UI, served at `/app`.
    pub ui_dir: PathBuf,
}

/// The optional `settings.json` keys. Every key is optional; a missing file or
/// key means "use the portable default".
#[derive(Clone, Debug, Default, Deserialize)]
struct SettingsFile {
    data_root: Option<String>,
    models_dir: Option<String>,
    tools_dir: Option<String>,
    /// Separate from `tools_dir` so a sealed tools folder and a local Gufo
    /// build can live in different places.
    gufo_dir: Option<String>,
    envs_dir: Option<String>,
    flashhead_python: Option<String>,
    latentsync_python: Option<String>,
    aligner_python: Option<String>,
    flashhead_repo: Option<String>,
    latentsync_dir: Option<String>,
    aligner_dir: Option<String>,
    rvm_addon_dir: Option<String>,
    app_dir: Option<String>,
    ui_dir: Option<String>,
    port: Option<u16>,
    /// Base URL for the release-hosted setup files (`{release_base}` in the
    /// manifest). `CIVICAVATAR_RELEASE_BASE` wins over this key.
    release_base: Option<String>,
}

fn env_nonempty(key: &str) -> Option<String> {
    env::var(key).ok().filter(|v| !v.trim().is_empty())
}

fn env_u16(key: &str, default: u16) -> u16 {
    env::var(key)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

/// `%LOCALAPPDATA%\CivicAvatar\settings.json`, or whatever
/// `CIVICAVATAR_SETTINGS` names.
pub fn settings_path() -> PathBuf {
    match env_nonempty("CIVICAVATAR_SETTINGS") {
        Some(v) => PathBuf::from(v),
        None => local_app_data().join("CivicAvatar").join("settings.json"),
    }
}

fn local_app_data() -> PathBuf {
    match env_nonempty("LOCALAPPDATA") {
        Some(v) => PathBuf::from(v),
        None => env::temp_dir(),
    }
}

/// The `{release_base}` override for setup mirrors and tests:
/// `CIVICAVATAR_RELEASE_BASE`, then the `release_base` settings key, else
/// `None` (the manifest's own base is used). Empty values are ignored.
pub fn release_base_override() -> Option<String> {
    if let Some(v) = env_nonempty("CIVICAVATAR_RELEASE_BASE") {
        return Some(v);
    }
    SettingsFile::load()
        .release_base
        .filter(|s| !s.trim().is_empty())
}

impl SettingsFile {
    fn load() -> Self {
        let path = settings_path();
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(_) => return Self::default(),
        };
        match serde_json::from_str(&text) {
            Ok(s) => s,
            Err(e) => {
                eprintln!(
                    "warning: could not read {} ({e}); using the built-in paths",
                    path.display()
                );
                Self::default()
            }
        }
    }
}

/// The folder holding `civic-avatar.exe`; `app`, `ui` and the built-in
/// defaults hang from here.
fn exe_dir() -> PathBuf {
    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Precedence: environment variable, then the settings file, then the default.
fn pick(env_key: &str, file_value: Option<&str>, default: PathBuf) -> PathBuf {
    if let Some(v) = env_nonempty(env_key) {
        return PathBuf::from(v);
    }
    if let Some(v) = file_value.filter(|s| !s.trim().is_empty()) {
        return PathBuf::from(v);
    }
    default
}

fn data_root(file: &SettingsFile) -> PathBuf {
    if let Some(v) = env_nonempty("CIVICAVATAR_DATA_ROOT") {
        return PathBuf::from(v);
    }
    // CIVICAVATAR_ROOT is a short alias that also beats the settings file.
    if let Some(v) = env_nonempty("CIVICAVATAR_ROOT") {
        return PathBuf::from(v);
    }
    if let Some(v) = file.data_root.as_deref().filter(|s| !s.trim().is_empty()) {
        return PathBuf::from(v);
    }
    local_app_data().join("CivicAvatar")
}

fn tools_dir(file: &SettingsFile) -> PathBuf {
    pick(
        "CIVICAVATAR_TOOLS_DIR",
        file.tools_dir.as_deref(),
        data_root(file).join("tools"),
    )
}

/// Resolve an FFmpeg tool by full path.
///
/// Order: `CIVICAVATAR_FFMPEG_DIR` (the folder holding both executables),
/// then `<tools>/ffmpeg/bin/<file>`, then the bare name from PATH with a
/// warning on stderr. The bare name is the last resort only.
pub fn resolve_tool(
    env_dir: Option<&Path>,
    tools_dir: Option<&Path>,
    file: &str,
    bare: &str,
) -> PathBuf {
    if let Some(dir) = env_dir {
        return dir.join(file);
    }
    if let Some(tools) = tools_dir {
        let candidate = tools.join("ffmpeg").join("bin").join(file);
        if candidate.is_file() {
            return candidate;
        }
    }
    eprintln!(
        "warning: {file} not found in CIVICAVATAR_FFMPEG_DIR or <tools>/ffmpeg/bin; \
         falling back to '{bare}' on PATH"
    );
    PathBuf::from(bare)
}

/// `ffmpeg.exe` for a process that has no `AppConfig` at hand (the app sets
/// `CIVICAVATAR_FFMPEG` for its Python children from `AppConfig`).
pub fn ffmpeg_exe() -> PathBuf {
    let file = SettingsFile::load();
    let tools = tools_dir(&file);
    resolve_tool(
        env_nonempty("CIVICAVATAR_FFMPEG_DIR")
            .map(PathBuf::from)
            .as_deref(),
        Some(&tools),
        "ffmpeg.exe",
        "ffmpeg",
    )
}

/// `ffprobe.exe`, resolved the same way as [`ffmpeg_exe`].
pub fn ffprobe_exe() -> PathBuf {
    let file = SettingsFile::load();
    let tools = tools_dir(&file);
    resolve_tool(
        env_nonempty("CIVICAVATAR_FFMPEG_DIR")
            .map(PathBuf::from)
            .as_deref(),
        Some(&tools),
        "ffprobe.exe",
        "ffprobe",
    )
}

/// Which engine renders a photo-avatar job.
///
/// `hybrid` (default) renders motion with SoulX-FlashHead, composites the
/// broadcast frame, then fixes the mouth with the warm LatentSync runner the
/// Video Twin uses. `latentsync` skips FlashHead (stiff, mouth only);
/// `flashhead` keeps the old SoulX-FlashHead path unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhotoEngine {
    Hybrid,
    LatentSync,
    FlashHead,
}

impl PhotoEngine {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "flashhead" => PhotoEngine::FlashHead,
            "latentsync" => PhotoEngine::LatentSync,
            _ => PhotoEngine::Hybrid,
        }
    }

    pub fn from_env() -> Self {
        Self::parse(&env::var("CIVICAVATAR_PHOTO_ENGINE").unwrap_or_default())
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            PhotoEngine::Hybrid => "hybrid",
            PhotoEngine::LatentSync => "latentsync",
            PhotoEngine::FlashHead => "flashhead",
        }
    }
}

/// True when `dir` holds the cutout script and at least one weight file.
pub fn rvm_addon_ready(dir: &Path) -> bool {
    dir.join("rvm_cutout.py").is_file()
        && (dir.join("rvm_resnet50.pth").is_file()
            || dir.join("rvm_mobilenetv3.pth").is_file())
}

/// True for the image files the studio backgrounds come in.
pub fn is_background_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| matches!(e.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png" | "webp"))
        .unwrap_or(false)
}

fn dir_has_image(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .any(|e| e.path().is_file() && is_background_image(&e.path()))
        })
        .unwrap_or(false)
}

/// Copy the bundled default backgrounds from `source` into `dest` when `dest`
/// holds no image yet. A missing source folder is not an error. Returns how
/// many files were copied.
pub fn seed_backgrounds_from(source: &Path, dest: &Path) -> std::io::Result<usize> {
    if dir_has_image(dest) || !source.is_dir() {
        return Ok(0);
    }
    fs::create_dir_all(dest)?;
    let mut copied = 0;
    for entry in fs::read_dir(source)?.flatten() {
        let path = entry.path();
        if path.is_file() && is_background_image(&path) {
            if let Some(name) = path.file_name() {
                fs::copy(&path, dest.join(name))?;
                copied += 1;
            }
        }
    }
    Ok(copied)
}

/// Seed `<data_root>/backgrounds` from `<exe dir>/backgrounds-default`.
pub fn seed_default_backgrounds(backgrounds_dir: &Path) -> std::io::Result<usize> {
    seed_backgrounds_from(&exe_dir().join("backgrounds-default"), backgrounds_dir)
}

impl AppConfig {
    /// Build the config from the environment, then `settings.json`, then the
    /// portable defaults. Creates no folders.
    pub fn from_env() -> Self {
        let file = SettingsFile::load();
        let data_root = data_root(&file);
        let models_dir = pick(
            "CIVICAVATAR_MODELS_DIR",
            file.models_dir.as_deref(),
            data_root.join("models"),
        );
        let tools_dir = tools_dir(&file);
        let envs_dir = pick(
            "CIVICAVATAR_ENVS_DIR",
            file.envs_dir.as_deref(),
            data_root.join("envs"),
        );
        let gufo_dir = pick(
            "CIVICAVATAR_GUFO_DIR",
            file.gufo_dir.as_deref(),
            tools_dir.join("gufo"),
        );
        let app_dir = pick(
            "CIVICAVATAR_APP_DIR",
            file.app_dir.as_deref(),
            exe_dir().join("app"),
        );

        let state_dir = data_root.join("state");
        let profiles_dir = data_root.join("profiles");
        let outputs_dir = data_root.join("private-outputs").join("studio");
        let logs_dir = data_root.join("logs").join("studio");

        let ffmpeg_dir = env_nonempty("CIVICAVATAR_FFMPEG_DIR").map(PathBuf::from);
        let ffmpeg_exe = resolve_tool(
            ffmpeg_dir.as_deref(),
            Some(&tools_dir),
            "ffmpeg.exe",
            "ffmpeg",
        );
        let ffprobe_exe = resolve_tool(
            ffmpeg_dir.as_deref(),
            Some(&tools_dir),
            "ffprobe.exe",
            "ffprobe",
        );

        let engine_python = |engine: &str| envs_dir.join(engine).join("Scripts").join("python.exe");

        Self {
            data_root: data_root.clone(),
            models_dir: models_dir.clone(),
            tools_dir: tools_dir.clone(),
            db_path: state_dir.join("civicavatar.db"),
            profiles_dir,
            outputs_dir,
            logs_dir,
            gufo_exe: gufo_dir.join("gufo.exe"),
            gufo_models_dir: models_dir.join("gufo"),
            gufo_tts_port: env_u16("CIVICAVATAR_GUFO_PORT", 18891),
            ffmpeg_exe,
            ffprobe_exe,
            port: env_u16("CIVICAVATAR_PORT", file.port.unwrap_or(8787)),
            flashhead_repo: pick(
                "CIVICAVATAR_FLASHHEAD_REPO",
                file.flashhead_repo.as_deref(),
                tools_dir.join("SoulX-FlashHead-ROCm"),
            ),
            flashhead_python: pick(
                "CIVICAVATAR_FLASHHEAD_PYTHON",
                file.flashhead_python.as_deref(),
                engine_python("flashhead"),
            ),
            flashhead_warm_worker: app_dir.join("warm_flashhead_worker.py"),
            flashhead_ckpt_dir: models_dir.join("SoulX-FlashHead-1_3B"),
            wav2vec_dir: models_dir.join("wav2vec2-base-960h"),
            backgrounds_dir: pick(
                "CIVICAVATAR_BACKGROUNDS_DIR",
                None,
                data_root.join("backgrounds"),
            ),
            matting_dir: pick(
                "CIVICAVATAR_MATTING_DIR",
                None,
                models_dir.join("matting"),
            ),
            rvm_addon_dir: pick(
                "CIVICAVATAR_RVM_ADDON_DIR",
                file.rvm_addon_dir.as_deref(),
                tools_dir.join("addons").join("rvm-cutout"),
            ),
            latentsync_dir: pick(
                "CIVICAVATAR_LATENTSYNC_DIR",
                file.latentsync_dir.as_deref(),
                tools_dir.join("LatentSync"),
            ),
            aligner_dir: pick(
                "CIVICAVATAR_ALIGNER_DIR",
                file.aligner_dir.as_deref(),
                tools_dir.join("aligner"),
            ),
            envs_dir: envs_dir.clone(),
            latentsync_python: pick(
                "CIVICAVATAR_LATENTSYNC_PYTHON",
                file.latentsync_python.as_deref(),
                engine_python("latentsync"),
            ),
            aligner_python: pick(
                "CIVICAVATAR_ALIGNER_PYTHON",
                file.aligner_python.as_deref(),
                engine_python("aligner"),
            ),
            ui_dir: pick(
                "CIVICAVATAR_UI_DIR",
                file.ui_dir.as_deref(),
                exe_dir().join("ui"),
            ),
        }
    }

    pub fn omnivoice_exe(&self) -> PathBuf {
        env_nonempty("CIVICAVATAR_OMNIVOICE_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                self.tools_dir
                    .join("omnivoice")
                    .join("tts-server-windows-x86_64.exe")
            })
    }

    pub fn omnivoice_models(&self) -> (PathBuf, PathBuf) {
        let dir = env_nonempty("CIVICAVATAR_OMNIVOICE_MODELS_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| self.models_dir.join("omnivoice"));
        (
            dir.join("omnivoice-base-Q8_0.gguf"),
            dir.join("omnivoice-tokenizer-Q8_0.gguf"),
        )
    }

    pub fn omnivoice_ready(&self) -> Result<(), String> {
        let (model, codec) = self.omnivoice_models();
        for path in [self.omnivoice_exe(), model, codec] {
            if !path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
                return Err(format!("OmniVoice file missing or empty: {}", path.display()));
            }
        }
        Ok(())
    }

    /// The RVM cutout add-on script (`<rvm_addon_dir>/rvm_cutout.py`).
    pub fn rvm_cutout_script(&self) -> PathBuf {
        self.rvm_addon_dir.join("rvm_cutout.py")
    }

    /// True when the add-on script and at least one weight file are present.
    pub fn rvm_cutout_available(&self) -> bool {
        rvm_addon_ready(&self.rvm_addon_dir)
    }

    /// The plain sentence a person sees when the add-on is not installed.
    pub const RVM_MISSING_MSG: &'static str =
        "Background cutout is not installed. Install it on the Setup page.";

    /// The resolved paths as JSON (the `paths` block of `GET /api/health`
    /// when `CIVICAVATAR_DEBUG_PATHS=1`, and the startup log line).
    pub fn paths_json(&self) -> serde_json::Value {
        serde_json::json!({
            "data_root": self.data_root,
            "models_dir": self.models_dir,
            "tools_dir": self.tools_dir,
            "envs_dir": self.envs_dir,
            "ffmpeg_exe": self.ffmpeg_exe,
            "ffprobe_exe": self.ffprobe_exe,
            "gufo_exe": self.gufo_exe,
            "gufo_models_dir": self.gufo_models_dir,
            "flashhead_repo": self.flashhead_repo,
            "flashhead_python": self.flashhead_python,
            "latentsync_dir": self.latentsync_dir,
            "latentsync_python": self.latentsync_python,
            "aligner_dir": self.aligner_dir,
            "aligner_python": self.aligner_python,
            "rvm_addon_dir": self.rvm_addon_dir,
            "rvm_cutout_available": self.rvm_cutout_available(),
            "app_dir": self.flashhead_warm_worker.parent(),
            "ui_dir": self.ui_dir,
            "port": self.port,
        })
    }

    /// The halo venv Python that runs LatentSync. `CIVICAVATAR_LATENTSYNC_PYTHON`
    /// lets a sealed environment live outside `latentsync_dir`.
    pub fn latentsync_python(&self) -> PathBuf {
        self.latentsync_python.clone()
    }

    /// The warm LatentSync worker script, next to the FlashHead one.
    pub fn latentsync_worker(&self) -> PathBuf {
        self.flashhead_warm_worker.with_file_name("warm_latentsync_worker.py")
    }

    /// The shared Python module (segment/caption helpers, alignment + captions CLI).
    pub fn twin_core(&self) -> PathBuf {
        self.flashhead_warm_worker.with_file_name("twin_core.py")
    }

    /// The aligner venv Python (CPU forced alignment).
    /// `CIVICAVATAR_ALIGNER_PYTHON` overrides it for a sealed environment.
    pub fn aligner_python(&self) -> PathBuf {
        self.aligner_python.clone()
    }

    /// The LatentSync UNet checkpoint the worker loads.
    pub fn latentsync_checkpoint(&self) -> PathBuf {
        let src = self.latentsync_dir.join("latentsync-src");
        if src.is_dir() {
            src.join("checkpoints").join("latentsync_unet.pt")
        } else {
            self.latentsync_dir
                .join("checkpoints")
                .join("latentsync_unet.pt")
        }
    }

    pub fn load() -> Self {
        let cfg = Self::from_env();
        for d in [&cfg.profiles_dir, &cfg.outputs_dir, &cfg.logs_dir] {
            let _ = fs::create_dir_all(d);
        }
        if let Some(state_dir) = cfg.db_path.parent() {
            let _ = fs::create_dir_all(state_dir);
        }
        cfg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    const ALL_VARS: [&str; 26] = [
        "CIVICAVATAR_SETTINGS",
        "LOCALAPPDATA",
        "CIVICAVATAR_UPDATE_URL",
        "CIVICAVATAR_DATA_ROOT",
        "CIVICAVATAR_ROOT",
        "CIVICAVATAR_UI_DIR",
        "CIVICAVATAR_FLASHHEAD_REPO",
        "CIVICAVATAR_PORT",
        "CIVICAVATAR_GUFO_PORT",
        "CIVICAVATAR_APP_DIR",
        "CIVICAVATAR_MODELS_DIR",
        "CIVICAVATAR_TOOLS_DIR",
        "CIVICAVATAR_GUFO_DIR",
        "CIVICAVATAR_ENVS_DIR",
        "CIVICAVATAR_BACKGROUNDS_DIR",
        "CIVICAVATAR_MATTING_DIR",
        "CIVICAVATAR_RVM_ADDON_DIR",
        "CIVICAVATAR_LATENTSYNC_DIR",
        "CIVICAVATAR_ALIGNER_DIR",
        "CIVICAVATAR_ALLOWED_ORIGINS",
        "CIVICAVATAR_FFMPEG_DIR",
        "CIVICAVATAR_FLASHHEAD_PYTHON",
        "CIVICAVATAR_LATENTSYNC_PYTHON",
        "CIVICAVATAR_ALIGNER_PYTHON",
        "CIVICAVATAR_DEBUG_PATHS",
        "CIVICAVATAR_RELEASE_BASE",
    ];

    fn clear_env() {
        for k in ALL_VARS {
            env::remove_var(k);
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "ca-config-{tag}-{}-{}",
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

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn defaults_are_portable() {
        let _g = lock();
        clear_env();
        let local = temp_dir("local");
        env::set_var("LOCALAPPDATA", &local);
        // Point at a file that does not exist so no stale settings leak in.
        env::set_var("CIVICAVATAR_SETTINGS", local.join("none.json"));
        let root = local.join("CivicAvatar");
        let bin = root.join("tools").join("ffmpeg").join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("ffmpeg.exe"), b"stub").unwrap();
        fs::write(bin.join("ffprobe.exe"), b"stub").unwrap();

        let cfg = AppConfig::from_env();
        assert_eq!(cfg.data_root, root);
        assert_eq!(cfg.port, 8787);
        assert_eq!(cfg.gufo_tts_port, 18891);
        assert_eq!(cfg.db_path, root.join("state").join("civicavatar.db"));
        assert_eq!(cfg.profiles_dir, root.join("profiles"));
        assert_eq!(cfg.outputs_dir, root.join("private-outputs").join("studio"));
        assert_eq!(cfg.logs_dir, root.join("logs").join("studio"));
        assert_eq!(cfg.gufo_exe, root.join("tools").join("gufo").join("gufo.exe"));
        assert_eq!(cfg.gufo_models_dir, root.join("models").join("gufo"));
        assert_eq!(
            cfg.flashhead_python,
            root.join("envs")
                .join("flashhead")
                .join("Scripts")
                .join("python.exe")
        );
        assert_eq!(
            cfg.latentsync_python(),
            root.join("envs")
                .join("latentsync")
                .join("Scripts")
                .join("python.exe")
        );
        assert_eq!(
            cfg.aligner_python(),
            root.join("envs").join("aligner").join("Scripts").join("python.exe")
        );
        assert_eq!(cfg.flashhead_repo, root.join("tools").join("SoulX-FlashHead-ROCm"));
        assert_eq!(cfg.latentsync_dir, root.join("tools").join("LatentSync"));
        assert_eq!(cfg.aligner_dir, root.join("tools").join("aligner"));
        assert_eq!(
            cfg.flashhead_ckpt_dir,
            root.join("models").join("SoulX-FlashHead-1_3B")
        );
        assert_eq!(cfg.wav2vec_dir, root.join("models").join("wav2vec2-base-960h"));
        assert_eq!(cfg.backgrounds_dir, root.join("backgrounds"));
        assert_eq!(cfg.matting_dir, root.join("models").join("matting"));
        assert_eq!(
            cfg.rvm_addon_dir,
            root.join("tools").join("addons").join("rvm-cutout")
        );
        assert_eq!(cfg.ffmpeg_exe, root.join("tools").join("ffmpeg").join("bin").join("ffmpeg.exe"));
        assert_eq!(cfg.ffprobe_exe, root.join("tools").join("ffmpeg").join("bin").join("ffprobe.exe"));
        // App scripts and the UI ship next to the executable.
        assert_eq!(
            cfg.flashhead_warm_worker,
            exe_dir().join("app").join("warm_flashhead_worker.py")
        );
        assert_eq!(cfg.ui_dir, exe_dir().join("ui"));

        clear_env();
        let _ = fs::remove_dir_all(&local);
    }

    #[test]
    fn settings_file_is_used_and_env_wins() {
        let _g = lock();
        clear_env();
        let dir = temp_dir("file");
        let settings = dir.join("settings.json");
        fs::write(
            &settings,
            r#"{
                "data_root": "C:/settings/data",
                "models_dir": "C:/settings/models",
                "tools_dir": "C:/settings/tools",
                "gufo_dir": "C:/settings/gufo",
                "envs_dir": "C:/settings/envs",
                "flashhead_python": "C:/settings/py/flashhead.exe",
                "latentsync_python": "C:/settings/py/latentsync.exe",
                "aligner_python": "C:/settings/py/aligner.exe",
                "flashhead_repo": "C:/settings/repo",
                "latentsync_dir": "C:/settings/latentsync",
                "ui_dir": "C:/settings/ui",
                "port": 9911
            }"#,
        )
        .unwrap();
        env::set_var("CIVICAVATAR_SETTINGS", &settings);

        let cfg = AppConfig::from_env();
        assert_eq!(cfg.data_root, PathBuf::from("C:/settings/data"));
        assert_eq!(cfg.port, 9911);
        assert_eq!(cfg.gufo_exe, PathBuf::from("C:/settings/gufo/gufo.exe"));
        assert_eq!(cfg.gufo_models_dir, PathBuf::from("C:/settings/models/gufo"));
        assert_eq!(cfg.flashhead_python, PathBuf::from("C:/settings/py/flashhead.exe"));
        assert_eq!(cfg.latentsync_python(), PathBuf::from("C:/settings/py/latentsync.exe"));
        assert_eq!(cfg.aligner_python(), PathBuf::from("C:/settings/py/aligner.exe"));
        assert_eq!(cfg.flashhead_repo, PathBuf::from("C:/settings/repo"));
        assert_eq!(cfg.latentsync_dir, PathBuf::from("C:/settings/latentsync"));
        assert_eq!(cfg.ui_dir, PathBuf::from("C:/settings/ui"));
        assert_eq!(cfg.envs_dir, PathBuf::from("C:/settings/envs"));

        // The environment beats the file for every mapped key.
        env::set_var("CIVICAVATAR_DATA_ROOT", "C:/env/data");
        env::set_var("CIVICAVATAR_PORT", "8788");
        env::set_var("CIVICAVATAR_TOOLS_DIR", "C:/env/tools");
        env::set_var("CIVICAVATAR_LATENTSYNC_PYTHON", "C:/env/latentsync.exe");
        let cfg = AppConfig::from_env();
        assert_eq!(cfg.data_root, PathBuf::from("C:/env/data"));
        assert_eq!(cfg.port, 8788);
        assert_eq!(cfg.gufo_exe, PathBuf::from("C:/settings/gufo/gufo.exe"));
        assert_eq!(cfg.flashhead_ckpt_dir, PathBuf::from("C:/settings/models/SoulX-FlashHead-1_3B"));
        assert_eq!(
            cfg.latentsync_python(),
            PathBuf::from("C:/env/latentsync.exe")
        );

        clear_env();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn root_alias_beats_the_settings_file() {
        let _g = lock();
        clear_env();
        let dir = temp_dir("root-alias");
        let settings = dir.join("settings.json");
        fs::write(&settings, r#"{ "data_root": "C:/file/root" }"#).unwrap();
        env::set_var("CIVICAVATAR_SETTINGS", &settings);
        env::set_var("CIVICAVATAR_ROOT", "C:/env/root");
        let cfg = AppConfig::from_env();
        assert_eq!(cfg.data_root, PathBuf::from("C:/env/root"));
        assert_eq!(cfg.profiles_dir, PathBuf::from("C:/env/root/profiles"));
        clear_env();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_settings_file_falls_back_to_defaults() {
        let _g = lock();
        clear_env();
        let dir = temp_dir("broken");
        let settings = dir.join("settings.json");
        fs::write(&settings, "{ not json").unwrap();
        env::set_var("CIVICAVATAR_SETTINGS", &settings);
        env::set_var("LOCALAPPDATA", &dir);
        let cfg = AppConfig::from_env();
        assert_eq!(cfg.data_root, dir.join("CivicAvatar"));
        assert_eq!(cfg.port, 8787);
        clear_env();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn release_base_comes_from_env_then_settings() {
        let _g = lock();
        clear_env();
        let dir = temp_dir("release-base");
        let settings = dir.join("settings.json");
        fs::write(&settings, r#"{ "release_base": "http://settings.example" }"#).unwrap();
        env::set_var("CIVICAVATAR_SETTINGS", &settings);
        assert_eq!(
            release_base_override().as_deref(),
            Some("http://settings.example")
        );
        // The environment variable beats the settings key.
        env::set_var("CIVICAVATAR_RELEASE_BASE", "http://127.0.0.1:8899");
        assert_eq!(
            release_base_override().as_deref(),
            Some("http://127.0.0.1:8899")
        );
        // An empty env value falls back to the file.
        env::set_var("CIVICAVATAR_RELEASE_BASE", "   ");
        assert_eq!(
            release_base_override().as_deref(),
            Some("http://settings.example")
        );
        clear_env();
        let _ = fs::remove_dir_all(&dir);
    }

    /// 1x1 JPEG bytes, enough for the seeder (it never decodes them).
    const ONE_PIXEL_JPG: [u8; 4] = [0xFF, 0xD8, 0xFF, 0xD9];

    #[test]
    fn default_backgrounds_tests() {
        // Empty destination: every image is copied.
        let base = temp_dir("bg-copy");
        let src = base.join("backgrounds-default");
        let dest = base.join("backgrounds");
        fs::create_dir_all(&src).unwrap();
        for name in [
            "Studio_Civic_Hall.jpg",
            "Studio_Modern_Newsroom.jpg",
            "Studio_Tech_Acoustic.jpg",
            "Studio_Warm_Bookshelf.jpg",
        ] {
            fs::write(src.join(name), ONE_PIXEL_JPG).unwrap();
        }
        assert_eq!(seed_backgrounds_from(&src, &dest).unwrap(), 4);
        assert!(dest.join("Studio_Civic_Hall.jpg").is_file());
        assert!(dest.join("Studio_Warm_Bookshelf.jpg").is_file());

        // A destination that already holds an image is left untouched.
        fs::write(dest.join("mine.jpg"), ONE_PIXEL_JPG).unwrap();
        fs::remove_file(dest.join("Studio_Civic_Hall.jpg")).unwrap();
        assert_eq!(seed_backgrounds_from(&src, &dest).unwrap(), 0);
        assert!(!dest.join("Studio_Civic_Hall.jpg").exists());
        assert!(dest.join("mine.jpg").is_file());

        // A missing source folder is not an error and copies nothing.
        let missing = base.join("no-such-folder");
        let empty_dest = base.join("empty-dest");
        assert_eq!(seed_backgrounds_from(&missing, &empty_dest).unwrap(), 0);
        assert!(!empty_dest.exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn settings_path_comes_from_the_env_override() {
        let _g = lock();
        clear_env();
        env::set_var("CIVICAVATAR_SETTINGS", "C:/custom/settings.json");
        assert_eq!(settings_path(), PathBuf::from("C:/custom/settings.json"));
        clear_env();
        env::set_var("LOCALAPPDATA", "C:/Users/example/AppData/Local");
        assert_eq!(
            settings_path(),
            PathBuf::from("C:/Users/example/AppData/Local/CivicAvatar/settings.json")
        );
        clear_env();
    }
}

/// The FFmpeg path rule: env dir wins, then `<tools>/ffmpeg/bin`, then bare.
#[cfg(test)]
mod ffmpeg_path_tests {
    use super::*;

    fn temp_tools(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("ca-ffmpeg-path-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("ffmpeg").join("bin")).unwrap();
        dir
    }

    #[test]
    fn env_dir_wins_over_tools_dir() {
        let sealed = temp_tools("sealed");
        let tools = temp_tools("tools");
        let got = resolve_tool(Some(&sealed), Some(&tools), "ffmpeg.exe", "ffmpeg");
        assert_eq!(got, sealed.join("ffmpeg.exe"));
        let _ = fs::remove_dir_all(&sealed);
        let _ = fs::remove_dir_all(&tools);
    }

    #[test]
    fn tools_dir_bin_used_when_env_dir_absent() {
        let tools = temp_tools("tools-probe");
        let exe = tools.join("ffmpeg").join("bin").join("ffprobe.exe");
        fs::write(&exe, b"stub").unwrap();
        let got = resolve_tool(None, Some(&tools), "ffprobe.exe", "ffprobe");
        assert_eq!(got, exe);
        let _ = fs::remove_dir_all(&tools);
    }

    #[test]
    fn bare_name_is_last_resort() {
        let tools = temp_tools("missing");
        let got = resolve_tool(None, Some(&tools), "ffmpeg.exe", "ffmpeg");
        assert_eq!(got, PathBuf::from("ffmpeg"));
        let _ = fs::remove_dir_all(&tools);
    }

    #[test]
    fn no_tools_dir_falls_back_to_bare_name() {
        let got = resolve_tool(None, None, "ffprobe.exe", "ffprobe");
        assert_eq!(got, PathBuf::from("ffprobe"));
    }

    #[test]
    fn env_dir_wins_even_when_the_file_is_missing() {
        // An explicit setting must fail loudly at spawn, not silently use PATH.
        let sealed = temp_tools("nowhere");
        let got = resolve_tool(Some(&sealed), None, "ffmpeg.exe", "ffmpeg");
        assert_eq!(got, sealed.join("ffmpeg.exe"));
        let _ = fs::remove_dir_all(&sealed);
    }
}

/// The RVM cutout add-on: available only when the script and a weight file exist.
#[cfg(test)]
mod rvm_addon_tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "ca-rvm-addon-{tag}-{}-{}",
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

    #[test]
    fn missing_addon_is_not_available() {
        let dir = temp_dir("missing");
        assert!(!rvm_addon_ready(&dir));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn script_without_weights_is_not_available() {
        let dir = temp_dir("no-weights");
        fs::write(dir.join("rvm_cutout.py"), b"# stub").unwrap();
        assert!(!rvm_addon_ready(&dir));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn script_plus_a_weight_file_is_available() {
        let dir = temp_dir("ready");
        fs::write(dir.join("rvm_cutout.py"), b"# stub").unwrap();
        fs::write(dir.join("rvm_mobilenetv3.pth"), b"stub").unwrap();
        assert!(rvm_addon_ready(&dir));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_addon_message_is_the_plain_sentence() {
        assert_eq!(
            AppConfig::RVM_MISSING_MSG,
            "Background cutout is not installed. Install it on the Setup page."
        );
    }
}

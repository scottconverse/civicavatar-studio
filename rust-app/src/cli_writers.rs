//! The sign-in Writer engines: they run the user's own signed-in programs.
//!
//! Each one is a small CLI that the user already signed in to. We never look
//! for an API key. Readiness only checks that the program is on this PC; the
//! Test button runs it once to find out whether the sign-in works.
//!
//! Rules (from the plan):
//! - stdin is null, no console window, working dir is a temp folder in the data root.
//! - The test has a 120 s timeout and kills the whole process tree by PID.
//! - The child does not inherit API keys or another tool's Claude env vars, so
//!   the user's own subscription sign-in is used.

use crate::config::AppConfig;
use serde::Serialize;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a sign-in Writer test may run.
pub const CLI_TIMEOUT: Duration = Duration::from_secs(120);

/// The prompt the Test button sends to a sign-in Writer.
pub const TEST_PROMPT: &str =
    "Write one friendly sentence about a town hall meeting. Reply with the sentence only.";

/// The Ollama Cloud engine id (not a CLI program; kept beside the others so
/// the Sign-ins page and the engine list agree on the order).
pub const OLLAMA_CLOUD_ID: &str = "writer.ollama-cloud";

/// One sign-in Writer. `program` is the name looked up on PATH; `env_var`
/// overrides it with a full path.
pub struct CliWriter {
    pub id: &'static str,
    pub label: &'static str,
    pub env_var: &'static str,
    pub program: &'static str,
    pub signin_command: &'static str,
}

pub static CLI_WRITERS: &[CliWriter] = &[
    CliWriter {
        id: "writer.claude-code",
        label: "Claude Code",
        env_var: "CIVICAVATAR_CLAUDE_CMD",
        program: "claude",
        signin_command: "claude",
    },
    CliWriter {
        id: "writer.codex",
        label: "Codex",
        env_var: "CIVICAVATAR_CODEX_CMD",
        program: "codex",
        signin_command: "codex login",
    },
    CliWriter {
        id: "writer.gemini-cli",
        label: "Gemini CLI",
        env_var: "CIVICAVATAR_GEMINI_CMD",
        program: "gemini",
        signin_command: "gemini",
    },
    CliWriter {
        id: "writer.antigravity",
        label: "Antigravity CLI",
        env_var: "CIVICAVATAR_AGY_CMD",
        program: "agy",
        signin_command: "agy",
    },
];

/// Env vars the child must not inherit.
///
/// The owner wants subscription sign-ins used, not API keys (Dec 9 2026). The
/// list is built from the real parent environment so every key and every
/// Claude Code variable (whatever its suffix) is covered.
fn child_env_removals() -> Vec<OsString> {
    const EXACT: [&str; 5] = [
        "CLAUDECODE",
        "CLAUDE_PID",
        "OPENAI_API_KEY",
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
    ];
    const PREFIXES: [&str; 4] = [
        "CLAUDE_CODE_",
        "CLAUDE_AGENT_SDK_",
        "CLAUDE_PREVIEW_",
        "ANTHROPIC_",
    ];
    std::env::vars_os()
        .map(|(key, _)| key)
        .filter(|key| {
            let name = key.to_string_lossy().to_ascii_uppercase();
            EXACT.contains(&name.as_str()) || PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        })
        .collect()
}

pub fn find(id: &str) -> Option<&'static CliWriter> {
    CLI_WRITERS.iter().find(|w| w.id == id)
}

/// The command to run: the env override when set, else the program on PATH.
pub fn resolve(w: &CliWriter) -> Option<PathBuf> {
    if let Ok(v) = std::env::var(w.env_var) {
        let v = v.trim();
        if !v.is_empty() {
            return Some(PathBuf::from(v));
        }
    }
    find_on_path(w.program)
}

#[cfg(windows)]
fn find_on_path(program: &str) -> Option<PathBuf> {
    let out = Command::new("where.exe").arg(program).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let candidates: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    // On Windows, npm installs gemini as a .ps1 and a .cmd; prefer a real
    // .exe, then .cmd, then whatever where.exe listed first.
    let lower = |p: &&str| p.to_ascii_lowercase();
    let pick = candidates
        .iter()
        .find(|p| lower(p).ends_with(".exe"))
        .or_else(|| candidates.iter().find(|p| lower(p).ends_with(".cmd")))
        .or_else(|| candidates.first())?;
    Some(PathBuf::from(pick))
}

#[cfg(not(windows))]
fn find_on_path(program: &str) -> Option<PathBuf> {
    let out = Command::new("which").arg(program).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

/// Plain-words readiness line: installed or not.
pub fn readiness(w: &CliWriter) -> (&'static str, String) {
    match resolve(w) {
        Some(_) => (crate::engines::STATUS_READY, installed_detail().to_string()),
        None => (
            crate::engines::STATUS_NOT_READY,
            format!("{} is not installed.", w.label),
        ),
    }
}

pub fn installed_detail() -> &'static str {
    "Installed. Test it to check the sign-in."
}

fn looks_like_signin_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "sign in",
        "sign-in",
        "signed in",
        "log in",
        "login",
        "not authenticated",
        "unauthenticated",
        "authentication",
        "unauthorized",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Remove ANSI terminal colour codes such as `\u{1b}[33m`.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        // A CSI sequence is ESC [ then bytes up to a final letter.
        if chars.peek() == Some(&'[') {
            chars.next();
            for n in chars.by_ref() {
                if ('@'..='~').contains(&n) {
                    break;
                }
            }
        }
    }
    out
}

/// The first non-blank line, after removing colour codes.
fn first_useful_line(text: &str) -> String {
    strip_ansi(text)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string()
}

fn plan_limit_message(w: &CliWriter, first_error_line: &str) -> String {
    let mut msg = format!("{} says your plan limit is used up.", w.label);
    if !first_error_line.is_empty() {
        msg.push(' ');
        msg.push_str(first_error_line);
    }
    msg
}

/// The plain-words message for a run that did not produce an answer.
fn failure_message(w: &CliWriter, err_text: &str, out_text: &str) -> String {
    let clean_err = strip_ansi(err_text);
    let clean_out = strip_ansi(out_text);
    let line = {
        let from_err = first_useful_line(&clean_err);
        if from_err.is_empty() {
            first_useful_line(&clean_out)
        } else {
            from_err
        }
    };
    let all = format!("{clean_err}\n{clean_out}").to_ascii_lowercase();
    if ["quota", "rate limit", "limit reached", "resets in"]
        .iter()
        .any(|needle| all.contains(needle))
    {
        return plan_limit_message(w, &line);
    }
    if looks_like_signin_error(&clean_err) || looks_like_signin_error(&clean_out) {
        return signin_message(w, &line);
    }
    let mut msg = format!("{} did not finish.", w.label);
    if !line.is_empty() {
        msg.push(' ');
        msg.push_str(&line);
    }
    msg
}

/// Text a signed-out program prints while waiting for the user to press a key.
fn wants_a_human(text: &str) -> bool {
    text.contains("Opening authentication page") || text.contains("[Y/n]")
}

/// The working folder for a sign-in Writer test: a temp folder in the data root.
pub fn work_dir(cfg: &AppConfig) -> Result<PathBuf, String> {
    let dir = cfg.data_root.join("engine-tests").join("_writer_work");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not make the writer work folder: {e}"))?;
    Ok(dir)
}

/// Build the command line for one sign-in Writer.
///
/// Page text can carry instructions, so every program runs with its tools off
/// or in its read-only mode:
/// - Claude Code: `--tools=` (the help says `""` means no built-in tools).
/// - Codex: `-s read-only` (its help lists `read-only` as a sandbox policy).
/// - Gemini CLI: `--approval-mode plan` (its help calls `plan` "read-only mode").
/// - Antigravity CLI: `--mode plan` (its help lists `plan` as a session mode).
fn build_args(w: &CliWriter, prompt: &str, work_dir: &Path) -> (Vec<OsString>, Option<PathBuf>) {
    let mut args: Vec<OsString> = Vec::new();
    match w.id {
        "writer.codex" => {
            let last = work_dir.join(format!(
                "last-message-{}.txt",
                uuid::Uuid::new_v4().simple()
            ));
            args.push("exec".into());
            // The app's work folder is not a git repo, so Codex needs this flag.
            args.push("--skip-git-repo-check".into());
            // No writing and no commands beyond the read-only sandbox.
            args.push("-s".into());
            args.push("read-only".into());
            args.push("-o".into());
            args.push(last.clone().into_os_string());
            args.push(prompt.into());
            (args, Some(last))
        }
        "writer.claude-code" => {
            // The attached `=` form keeps the empty value in one argument,
            // which survives the cmd.exe hop through an npm .cmd shim.
            args.push("--tools=".into());
            args.push("-p".into());
            args.push(prompt.into());
            (args, None)
        }
        "writer.gemini-cli" => {
            args.push("--approval-mode".into());
            args.push("plan".into());
            args.push("-p".into());
            args.push(prompt.into());
            (args, None)
        }
        "writer.antigravity" => {
            args.push("--mode".into());
            args.push("plan".into());
            args.push("-p".into());
            args.push(prompt.into());
            (args, None)
        }
        _ => {
            args.push("-p".into());
            args.push(prompt.into());
            (args, None)
        }
    }
}

#[cfg(windows)]
fn hide_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_window(_cmd: &mut Command) {}

/// Kill the child and its children, by PID only (never by image name).
fn kill_tree(pid: u32) {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("taskkill");
        cmd.args(["/PID", &pid.to_string(), "/T", "/F"]);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        hide_window(&mut cmd);
        let _ = cmd.status();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("kill")
            .args(["-9", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn spawn_command(program: &Path, args: &[OsString]) -> Command {
    let is_script = program
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
        .unwrap_or(false);
    if is_script {
        // A .cmd/.bat file cannot start without cmd.exe.
        let mut cmd = Command::new("cmd");
        cmd.arg("/C").arg(program);
        cmd.args(args);
        cmd
    } else {
        let mut cmd = Command::new(program);
        cmd.args(args);
        cmd
    }
}

/// Run one sign-in Writer with the given prompt and timeout. Returns its words.
pub fn run(
    w: &CliWriter,
    prompt: &str,
    timeout: Duration,
    work_dir: &Path,
) -> Result<String, String> {
    let program = resolve(w).ok_or_else(|| format!("{} is not installed.", w.label))?;
    let (args, last_file) = build_args(w, prompt, work_dir);

    let mut cmd = spawn_command(&program, &args);
    cmd.current_dir(work_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in child_env_removals() {
        cmd.env_remove(key);
    }
    hide_window(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start {}: {e}", w.label))?;
    let pid = child.id();

    // Read both pipes while the program runs, so a sign-in question can be
    // spotted and stopped instead of waiting for the timeout.
    let out_buf = Arc::new(Mutex::new(String::new()));
    let err_buf = Arc::new(Mutex::new(String::new()));
    let (done_out, done_out_rx) = mpsc::channel();
    let (done_err, done_err_rx) = mpsc::channel();
    if let Some(out) = child.stdout.take() {
        read_into(out, Arc::clone(&out_buf), done_out);
    }
    if let Some(err) = child.stderr.take() {
        read_into(err, Arc::clone(&err_buf), done_err);
    }

    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let mut asked_for_human = false;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {}
            Err(e) => {
                kill_tree(pid);
                let _ = child.wait();
                return Err(format!("Could not wait for {}: {e}", w.label));
            }
        }
        if wants_a_human(&out_buf.lock().unwrap()) {
            asked_for_human = true;
            break;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    if asked_for_human {
        kill_tree(pid);
        let _ = child.wait();
        return Err(signin_message(w, ""));
    }

    if timed_out {
        kill_tree(pid);
        let _ = child.wait();
        return Err(format!(
            "{} took longer than {} seconds, so I stopped it.",
            w.label,
            timeout.as_secs()
        ));
    }

    let status = child
        .wait()
        .map_err(|e| format!("Could not wait for {}: {e}", w.label))?;
    let _ = done_out_rx.recv_timeout(Duration::from_secs(5));
    let _ = done_err_rx.recv_timeout(Duration::from_secs(5));
    let out_text = out_buf.lock().unwrap().clone();
    let err_text = err_buf.lock().unwrap().clone();

    // Success means exit code 0 and words back. Stderr is ignored on success:
    // these programs print warnings (for example about a sign-in expiring)
    // that do not mean the run failed.
    if !status.success() {
        return Err(failure_message(w, &err_text, &out_text));
    }

    // Codex writes the last message to a file; the rest print it to stdout.
    let text = match &last_file {
        Some(path) => std::fs::read_to_string(path)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| out_text.clone()),
        None => out_text.clone(),
    };
    let sentence = strip_ansi(&text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if sentence.is_empty() {
        return Err(failure_message(w, &err_text, &out_text));
    }
    Ok(sentence)
}

/// Read a pipe to the end, keeping the text visible to the main loop as it
/// arrives, then signal done.
fn read_into<R: Read + Send + 'static>(
    mut reader: R,
    buf: Arc<Mutex<String>>,
    done: mpsc::Sender<()>,
) {
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => buf
                    .lock()
                    .unwrap()
                    .push_str(&String::from_utf8_lossy(&chunk[..n])),
            }
        }
        let _ = done.send(());
    });
}

fn signin_message(w: &CliWriter, first_error_line: &str) -> String {
    let mut msg = format!(
        "Sign in first: run `{}` once in a terminal.",
        w.signin_command
    );
    if !first_error_line.is_empty() {
        msg.push(' ');
        msg.push_str(first_error_line);
    }
    msg
}

/// One row of `GET /api/signins`.
#[derive(Serialize, Clone)]
pub struct SigninRow {
    pub engine: &'static str,
    pub label: &'static str,
    pub installed: bool,
    /// `None` when we cannot tell without running the program.
    pub signed_in: Option<bool>,
    pub detail: String,
    pub signin_command: &'static str,
}

/// The Sign-ins page data: the 5 cloud Writers, in list order.
pub async fn signins() -> Vec<SigninRow> {
    let mut rows = Vec::new();

    let models = crate::engines::ollama_models().await;
    let (installed, signed_in, detail) = match models {
        Some(models) => {
            let cloud = models.iter().any(|m| crate::engines::is_cloud_model(m));
            (
                true,
                Some(cloud),
                if cloud {
                    "Signed in to Ollama Cloud.".to_string()
                } else {
                    "Not signed in. Run `ollama signin`.".to_string()
                },
            )
        }
        None => (
            false,
            None,
            "Ollama is not running. Start it, then run `ollama signin`.".to_string(),
        ),
    };
    rows.push(SigninRow {
        engine: OLLAMA_CLOUD_ID,
        label: "Ollama Cloud",
        installed,
        signed_in,
        detail,
        signin_command: "ollama signin",
    });

    for w in CLI_WRITERS {
        let installed = resolve(w).is_some();
        rows.push(SigninRow {
            engine: w.id,
            label: w.label,
            installed,
            signed_in: None,
            detail: if installed {
                installed_detail().to_string()
            } else {
                format!("{} is not installed.", w.label)
            },
            signin_command: w.signin_command,
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A scratch folder inside the worktree for fake commands.
    fn scratch() -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join(".scratch")
            .join("cli-writers");
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fake(id: &str, body: &str) -> PathBuf {
        let path = scratch().join(format!("{id}-{}.cmd", uuid::Uuid::new_v4().simple()));
        fs::write(&path, format!("@echo off\r\n{body}\r\n")).unwrap();
        path
    }

    fn work() -> PathBuf {
        let dir = scratch().join("work");
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A spec that reads its command from a one-off env var, so tests never
    /// depend on which programs this PC has.
    fn fake_spec(id: &'static str, var: &'static str) -> CliWriter {
        CliWriter {
            id,
            label: "Test Writer",
            env_var: var,
            program: "no-such-program-xyz",
            signin_command: "test-login",
        }
    }

    #[test]
    fn ok_reads_the_sentence() {
        let w = fake_spec("writer.claude-code", "CIVICAVATAR_CLAUDE_CMD");
        let script = fake("ok", "echo The town hall meeting starts at six.");
        std::env::set_var(w.env_var, &script);
        let text = run(&w, TEST_PROMPT, Duration::from_secs(10), &work()).unwrap();
        assert_eq!(text, "The town hall meeting starts at six.");
        std::env::remove_var(w.env_var);
    }

    #[test]
    fn nonzero_exit_asks_to_sign_in() {
        let w = fake_spec("writer.codex", "CIVICAVATAR_CODEX_CMD");
        let script = fake("fail", "echo You are not signed in. 1>&2\r\nexit /b 3");
        std::env::set_var(w.env_var, &script);
        let err = run(&w, TEST_PROMPT, Duration::from_secs(10), &work()).unwrap_err();
        assert!(err.contains("Sign in first"), "error was {err}");
        assert!(err.contains("test-login"), "error was {err}");
        assert!(err.contains("not signed in"), "error was {err}");
        std::env::remove_var(w.env_var);
    }

    #[test]
    fn timeout_kills_the_process() {
        let w = fake_spec("writer.gemini-cli", "CIVICAVATAR_GEMINI_CMD");
        // ping for about 30 s: far longer than the 1 s timeout used below.
        let script = fake("slow", "ping -n 31 127.0.0.1 >nul");
        std::env::set_var(w.env_var, &script);
        let started = Instant::now();
        let err = run(&w, TEST_PROMPT, Duration::from_secs(1), &work()).unwrap_err();
        assert!(
            err.contains("took longer than 1 seconds"),
            "error was {err}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "kill did not return quickly"
        );
        std::env::remove_var(w.env_var);
    }

    #[test]
    fn not_installed_is_plain_words() {
        let w = fake_spec("writer.antigravity", "CIVICAVATAR_AGY_CMD");
        std::env::set_var(w.env_var, "");
        let err = run(&w, TEST_PROMPT, Duration::from_secs(1), &work()).unwrap_err();
        assert_eq!(err, "Test Writer is not installed.");
        let (status, detail) = readiness(&w);
        assert_eq!(status, "not_ready");
        assert_eq!(detail, "Test Writer is not installed.");
        std::env::remove_var(w.env_var);
    }

    #[test]
    fn signin_commands_match_the_brief() {
        let cmds: Vec<(&str, &str)> = CLI_WRITERS
            .iter()
            .map(|w| (w.id, w.signin_command))
            .collect();
        assert_eq!(
            cmds,
            vec![
                ("writer.claude-code", "claude"),
                ("writer.codex", "codex login"),
                ("writer.gemini-cli", "gemini"),
                ("writer.antigravity", "agy"),
            ]
        );
    }

    #[test]
    fn first_useful_line_skips_blanks_and_colour() {
        assert_eq!(
            first_useful_line("\n  \r\n\u{1b}[33mhello\u{1b}[0m\r\nworld"),
            "hello"
        );
    }

    #[test]
    fn success_ignores_a_stderr_signin_warning() {
        let w = fake_spec("writer.claude-code", "CIVICAVATAR_TEST_WARN_CMD");
        let script = fake(
            "warn",
            "echo The town hall meeting starts at six.\r\n\
             echo Warning: this sign-in ends between now and then. 1>&2",
        );
        std::env::set_var(w.env_var, &script);
        let text = run(&w, TEST_PROMPT, Duration::from_secs(10), &work()).unwrap();
        assert_eq!(text, "The town hall meeting starts at six.");
        std::env::remove_var(w.env_var);
    }

    #[test]
    fn quota_text_is_a_plan_limit_message() {
        let w = fake_spec("writer.antigravity", "CIVICAVATAR_TEST_QUOTA_CMD");
        let script = fake(
            "quota",
            "echo \u{1b}[33merror: Individual quota reached. \
             Please upgrade your subscription to increase your limits.\u{1b}[0m 1>&2\r\n\
             exit /b 1",
        );
        std::env::set_var(w.env_var, &script);
        let err = run(&w, TEST_PROMPT, Duration::from_secs(10), &work()).unwrap_err();
        assert!(
            err.contains("says your plan limit is used up"),
            "error was {err}"
        );
        assert!(err.contains("quota reached"), "error was {err}");
        assert!(!err.contains('\u{1b}'), "colour codes left in {err:?}");
        std::env::remove_var(w.env_var);
    }

    #[test]
    fn signin_prompt_stops_at_once() {
        let w = fake_spec("writer.gemini-cli", "CIVICAVATAR_TEST_PROMPT_CMD");
        let marker = scratch().join(format!("marker-{}.txt", uuid::Uuid::new_v4().simple()));
        let body = format!(
            "echo Opening authentication page in your browser. Do you want to continue? [Y/n]:\r\n\
             ping -n 60 127.0.0.1 >nul\r\n\
             echo done > \"{}\"",
            marker.display()
        );
        let script = fake("signin", &body);
        std::env::set_var(w.env_var, &script);
        let started = Instant::now();
        let err = run(&w, TEST_PROMPT, Duration::from_secs(30), &work()).unwrap_err();
        assert!(err.contains("Sign in first"), "error was {err}");
        assert!(err.contains("test-login"), "error was {err}");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "prompt was not caught quickly"
        );
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!marker.exists(), "the child kept running after the kill");
        std::env::remove_var(w.env_var);
    }

    #[test]
    fn child_env_has_no_api_keys() {
        let w = fake_spec("writer.claude-code", "CIVICAVATAR_TEST_ENV_CMD");
        let script = fake(
            "env",
            "echo ANTHROPIC=%ANTHROPIC_API_KEY%\r\necho OPENAI=%OPENAI_API_KEY%",
        );
        let anthropic = "test-secret-anthropic-123";
        let openai = "test-secret-openai-456";
        std::env::set_var("ANTHROPIC_API_KEY", anthropic);
        std::env::set_var("OPENAI_API_KEY", openai);
        std::env::set_var(w.env_var, &script);
        let text = run(&w, TEST_PROMPT, Duration::from_secs(10), &work()).unwrap();
        assert!(!text.contains(anthropic), "env leaked: {text}");
        assert!(!text.contains(openai), "env leaked: {text}");
        std::env::remove_var(w.env_var);
        std::env::remove_var("ANTHROPIC_API_KEY");
        std::env::remove_var("OPENAI_API_KEY");
    }

    #[test]
    fn codex_args_skip_the_git_repo_check() {
        let w = fake_spec("writer.codex", "CIVICAVATAR_TEST_ARGS_CMD");
        let script = fake("args", "echo %*");
        std::env::set_var(w.env_var, &script);
        let text = run(&w, TEST_PROMPT, Duration::from_secs(10), &work()).unwrap();
        assert!(text.contains("--skip-git-repo-check"), "args were {text}");
        std::env::remove_var(w.env_var);
    }

    #[test]
    fn every_writer_turns_its_tools_off() {
        let dir = work();
        let args = |id: &str| -> Vec<String> {
            let w = CLI_WRITERS.iter().find(|w| w.id == id).unwrap();
            let (args, _) = build_args(w, "a prompt", &dir);
            args.iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };

        let claude = args("writer.claude-code");
        assert!(claude.contains(&"--tools=".to_string()), "{claude:?}");
        assert_eq!(claude[0], "--tools=", "{claude:?}");

        let codex = args("writer.codex");
        assert!(codex.windows(2).any(|p| p == ["-s", "read-only"]), "{codex:?}");

        let gemini = args("writer.gemini-cli");
        assert!(
            gemini.windows(2).any(|p| p == ["--approval-mode", "plan"]),
            "{gemini:?}"
        );

        let agy = args("writer.antigravity");
        assert!(agy.windows(2).any(|p| p == ["--mode", "plan"]), "{agy:?}");
    }
}

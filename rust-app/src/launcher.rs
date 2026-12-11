//! `civic-avatar-launcher.exe`: the shortcut target.
//!
//! Replaces the old `CivicAvatar.vbs` (VBScript is being removed from Windows).
//! It is a GUI-subsystem binary, so no console window ever appears. It:
//! - asks `/api/health` on the configured port;
//! - when nothing answers, starts `civic-avatar.exe` next to it with
//!   CREATE_NO_WINDOW (the app opens its own window — do not open a second);
//! - when the app already answers, opens `http://127.0.0.1:<port>/app/` in the
//!   default browser instead of starting a second copy.

#![cfg_attr(not(test), windows_subsystem = "windows")]

#[path = "config.rs"]
mod config;

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

const HEALTH_TIMEOUT: Duration = Duration::from_millis(1200);

/// What the launcher does, given whether the app already answers.
#[derive(Debug, PartialEq, Eq)]
pub enum LaunchAction {
    /// Nothing answers: start the app (it opens its own window).
    StartApp,
    /// The app is already running: open the page in the default browser.
    OpenBrowser,
}

/// The tested decision: an answering app is never started a second time.
pub fn decide(already_running: bool) -> LaunchAction {
    if already_running {
        LaunchAction::OpenBrowser
    } else {
        LaunchAction::StartApp
    }
}

/// True when `/api/health` on `port` answers `200`.
pub fn health_ok(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut sock) = TcpStream::connect_timeout(&addr, HEALTH_TIMEOUT) else {
        return false;
    };
    let _ = sock.set_read_timeout(Some(HEALTH_TIMEOUT));
    let _ = sock.set_write_timeout(Some(HEALTH_TIMEOUT));
    let request = format!(
        "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    if sock.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 512];
    let n = match sock.read(&mut buf) {
        Ok(n) => n,
        Err(_) => return false,
    };
    let head = String::from_utf8_lossy(&buf[..n]);
    head.lines()
        .next()
        .map(|line| line.contains(" 200"))
        .unwrap_or(false)
}

fn app_exe() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let exe = dir.join("civic-avatar.exe");
    exe.is_file().then_some(exe)
}

fn start_app(exe: &PathBuf) {
    let mut cmd = Command::new(exe);
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let _ = cmd.spawn();
}

/// Opens the URL in the default browser. `explorer.exe` starts no console.
fn open_browser(url: &str) {
    let mut cmd = Command::new("explorer.exe");
    cmd.arg(url);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let _ = cmd.spawn();
}

fn main() {
    let port = config::AppConfig::from_env().port;
    match decide(health_ok(port)) {
        LaunchAction::OpenBrowser => {
            open_browser(&format!("http://127.0.0.1:{port}/app/"));
        }
        LaunchAction::StartApp => match app_exe() {
            Some(exe) => start_app(&exe),
            None => std::process::exit(1),
        },
    }
}

#[cfg(test)]
mod launcher_tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn a_running_app_is_not_started_twice() {
        assert_eq!(decide(true), LaunchAction::OpenBrowser);
        assert_eq!(decide(false), LaunchAction::StartApp);
    }

    #[test]
    fn health_ok_reads_a_200_and_rejects_anything_else() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            for reply in [
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            ] {
                let (mut sock, _) = listener.accept().unwrap();
                let mut buf = [0u8; 256];
                let _ = sock.read(&mut buf);
                let _ = sock.write_all(reply.as_bytes());
            }
        });
        assert!(health_ok(port));
        assert!(!health_ok(port));
        handle.join().unwrap();
        // Nothing listening: false, not a panic.
        assert!(!health_ok(port));
    }
}

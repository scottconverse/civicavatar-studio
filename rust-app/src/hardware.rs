//! Hardware and service check for the Setup page.
//!
//! GPU from nvidia-smi when present, else PowerShell Win32_VideoController.
//! RAM and CPU from PowerShell CIM. Every command has a 5 s timeout. The
//! parsing functions are pure and unit tested with sample text.

use crate::config::AppConfig;
use serde::Serialize;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const CMD_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Gpu {
    pub name: String,
    pub vendor: String,
    pub vram_gb: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Services {
    pub gufo: bool,
    pub ollama: bool,
    pub flashhead_python: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct Hardware {
    pub os: String,
    pub cpu: String,
    pub ram_gb: u64,
    pub gpus: Vec<Gpu>,
    pub services: Services,
}

/// Run a command and return stdout when it exits 0 before the timeout.
/// On timeout, kill only the child we started (never by image name).
fn run_cmd(program: &str, args: &[&str]) -> Option<String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let mut stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        let _ = tx.send(s);
    });

    let deadline = Instant::now() + CMD_TIMEOUT;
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
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn powershell(script: &str) -> Option<String> {
    run_cmd(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", script],
    )
}

/// "NVIDIA GeForce RTX 4090, 24564 MiB" lines -> Gpu list.
pub fn parse_nvidia_smi(text: &str) -> Vec<Gpu> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (name, mem) = match line.rsplit_once(',') {
            Some(p) => p,
            None => continue,
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let mb = mem
            .split_whitespace()
            .next()
            .and_then(|n| n.parse::<f64>().ok());
        out.push(Gpu {
            name: name.to_string(),
            vendor: vendor_of(name),
            vram_gb: mb.map(|m| round1(m / 1024.0)),
            note: None,
        });
    }
    out
}

/// "Name|AdapterRAM" lines from Win32_VideoController.
/// AdapterRAM is a 32-bit value and caps near 4 GB, so a capped value is
/// reported as unknown with a note instead of a wrong number.
pub fn parse_windows_video(text: &str) -> Vec<Gpu> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (name, ram) = match line.rsplit_once('|') {
            Some(p) => p,
            None => continue,
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let bytes = ram.trim().parse::<u64>().unwrap_or(0);
        let capped = bytes == 0 || bytes >= 4_000_000_000;
        let (vram_gb, note) = if capped {
            (
                None,
                Some(
                    "Windows reports at most 4 GB of video memory, so the real size is not shown."
                        .to_string(),
                ),
            )
        } else {
            (Some(round1(bytes as f64 / 1_073_741_824.0)), None)
        };
        out.push(Gpu {
            name: name.to_string(),
            vendor: vendor_of(name),
            vram_gb,
            note,
        });
    }
    out
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn vendor_of(name: &str) -> String {
    let n = name.to_lowercase();
    if n.contains("nvidia") {
        "nvidia".to_string()
    } else if n.contains("amd") || n.contains("radeon") {
        "amd".to_string()
    } else if n.contains("apple") {
        "apple".to_string()
    } else {
        "other".to_string()
    }
}

/// TotalPhysicalMemory bytes -> whole GB.
pub fn parse_ram_gb(text: &str) -> u64 {
    let bytes = text.trim().parse::<u64>().unwrap_or(0);
    ((bytes as f64) / 1_073_741_824.0).round() as u64
}

/// First non-empty line, trimmed.
pub fn parse_cpu(text: &str) -> String {
    text.lines()
        .map(|l| l.trim())
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string()
}

fn gpus() -> Vec<Gpu> {
    if let Some(text) = run_cmd(
        "nvidia-smi",
        &["--query-gpu=name,memory.total", "--format=csv,noheader"],
    ) {
        let parsed = parse_nvidia_smi(&text);
        if !parsed.is_empty() {
            return parsed;
        }
    }
    if let Some(text) = powershell(
        "Get-CimInstance Win32_VideoController | ForEach-Object { $_.Name + '|' + $_.AdapterRAM }",
    ) {
        return parse_windows_video(&text);
    }
    Vec::new()
}

fn os_name() -> String {
    if cfg!(windows) {
        "windows".to_string()
    } else {
        std::env::consts::OS.to_string()
    }
}

/// Collect hardware and service state. Commands run on a blocking thread.
pub async fn collect(cfg: &AppConfig) -> Hardware {
    let cfg2 = cfg.clone();
    let (cpu, ram_gb, gpus) = tokio::task::spawn_blocking(move || {
        let cpu = powershell("(Get-CimInstance Win32_Processor).Name")
            .map(|t| parse_cpu(&t))
            .unwrap_or_default();
        let ram_gb = powershell("(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory")
            .map(|t| parse_ram_gb(&t))
            .unwrap_or(0);
        let gpus = gpus();
        (cpu, ram_gb, gpus)
    })
    .await
    .unwrap_or_else(|_| (String::new(), 0, Vec::new()));

    let ollama = crate::engines::ollama_models().await.is_some();
    Hardware {
        os: os_name(),
        cpu,
        ram_gb,
        gpus,
        services: Services {
            gufo: cfg2.gufo_exe.exists(),
            ollama,
            flashhead_python: cfg2.flashhead_python.exists(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvidia_parse() {
        let text = "NVIDIA GeForce RTX 4090, 24564 MiB\nNVIDIA GeForce RTX 3060, 12288 MiB\n";
        let gpus = parse_nvidia_smi(text);
        assert_eq!(gpus.len(), 2);
        assert_eq!(gpus[0].name, "NVIDIA GeForce RTX 4090");
        assert_eq!(gpus[0].vendor, "nvidia");
        assert_eq!(gpus[0].vram_gb, Some(24.0));
        assert_eq!(gpus[1].vram_gb, Some(12.0));
    }

    #[test]
    fn windows_video_parse_amd_apu_is_null_with_note() {
        let text = "AMD Radeon(TM) 8060S|4293918720\n";
        let gpus = parse_windows_video(text);
        assert_eq!(gpus.len(), 1);
        assert_eq!(gpus[0].vendor, "amd");
        assert_eq!(gpus[0].vram_gb, None);
        assert!(gpus[0].note.is_some());
    }

    #[test]
    fn windows_video_parse_real_vram() {
        let text = "NVIDIA GeForce GTX 1050|2147483648\n";
        let gpus = parse_windows_video(text);
        assert_eq!(gpus[0].vendor, "nvidia");
        assert_eq!(gpus[0].vram_gb, Some(2.0));
        assert!(gpus[0].note.is_none());
    }

    #[test]
    fn ram_and_cpu_parse() {
        assert_eq!(parse_ram_gb("137438953472\n"), 128);
        assert_eq!(parse_ram_gb("garbage"), 0);
        assert_eq!(
            parse_cpu("\r\nAMD Ryzen AI MAX+ 395\r\n"),
            "AMD Ryzen AI MAX+ 395"
        );
    }

    #[test]
    fn empty_inputs_are_empty() {
        assert!(parse_nvidia_smi("").is_empty());
        assert!(parse_windows_video("\n\n").is_empty());
        assert_eq!(parse_cpu(""), "");
    }
}

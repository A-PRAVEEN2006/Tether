use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::Command;

pub const DAEMON_ADDR: &str = "127.0.0.1:4450";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub daemon_connected: bool,
    pub vm_running: bool,
    pub adb_connected: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VmProfile {
    pub name: String,
    pub cpus: u32,
    pub memory_mb: u32,
    pub disk_image: String,
    pub iso_image: Option<String>,
    pub kernel: Option<String>,
    pub initrd: Option<String>,
    pub kernel_cmdline: Option<String>,
    pub adb_port: u16,
    pub qmp_port: u16,
    pub gpu_mode: String,
    pub headless: bool,
}

impl Default for VmProfile {
    fn default() -> Self {
        Self {
            name: "default".to_string(),
            cpus: 4,
            memory_mb: 4096,
            disk_image: "data/profiles/default/android.qcow2".to_string(),
            iso_image: None,
            kernel: None,
            initrd: None,
            kernel_cmdline: None,
            adb_port: 15555,
            qmp_port: 4444,
            gpu_mode: "virgl".to_string(),
            headless: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppEntry {
    pub package: String,
    pub label: String,
    pub version: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApkMetadata {
    pub package_name: String,
    #[serde(default)]
    pub version_name: String,
    #[serde(default)]
    pub version_code: String,
    #[serde(default)]
    pub min_sdk: String,
    #[serde(default)]
    pub target_sdk: String,
    #[serde(default)]
    pub launchable_activity: Option<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub abis: Vec<String>,
    #[serde(default)]
    pub file_size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyBinding {
    pub id: String,
    pub key: String,
    pub action: String,
    pub x: f32,
    pub y: f32,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeymapperConfig {
    pub enabled: bool,
    pub profile_name: String,
    pub mouse_aim_enabled: bool,
    pub mouse_sensitivity: f32,
    pub gamepad_enabled: bool,
    pub bindings: Vec<KeyBinding>,
}

impl Default for KeymapperConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            profile_name: "default".to_string(),
            mouse_aim_enabled: false,
            mouse_sensitivity: 1.0,
            gamepad_enabled: true,
            bindings: vec![
                KeyBinding {
                    id: "wasd-up".into(),
                    key: "W".into(),
                    action: "touch_swipe_up".into(),
                    x: 0.2,
                    y: 0.65,
                    description: "Move Forward / D-Pad Up".into(),
                },
                KeyBinding {
                    id: "wasd-left".into(),
                    key: "A".into(),
                    action: "touch_swipe_left".into(),
                    x: 0.14,
                    y: 0.75,
                    description: "Move Left / D-Pad Left".into(),
                },
                KeyBinding {
                    id: "wasd-down".into(),
                    key: "S".into(),
                    action: "touch_swipe_down".into(),
                    x: 0.2,
                    y: 0.85,
                    description: "Move Backward / D-Pad Down".into(),
                },
                KeyBinding {
                    id: "wasd-right".into(),
                    key: "D".into(),
                    action: "touch_swipe_right".into(),
                    x: 0.26,
                    y: 0.75,
                    description: "Move Right / D-Pad Right".into(),
                },
                KeyBinding {
                    id: "jump".into(),
                    key: "Space".into(),
                    action: "tap".into(),
                    x: 0.85,
                    y: 0.75,
                    description: "Primary Action / Jump".into(),
                },
            ],
        }
    }
}

/// Resolve the Tether data/workspace root (`e:\Tether` when installed, or repo root in dev).
pub fn repo_root() -> PathBuf {
    if let Ok(home) = std::env::var("TETHER_HOME") {
        let p = PathBuf::from(home);
        if p.exists() {
            return p;
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join("crates").exists() || cwd.join("data/profiles").exists() {
            return cwd;
        }
        if let Some(parent) = cwd.parent() {
            if parent.join("crates").exists() {
                return parent.to_path_buf();
            }
            if let Some(grand) = parent.parent() {
                if grand.join("crates").exists() {
                    return grand.to_path_buf();
                }
            }
        }
    }
    let default_data_root = PathBuf::from(r"e:\Tether");
    if default_data_root.join("data").exists() {
        return default_data_root;
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("Tether");
    }
    PathBuf::from(".")
}

/// Send a JSON request to `tetherd` TCP IPC server (`127.0.0.1:4450`).
pub async fn send_ipc(payload: Value) -> Result<Value, String> {
    let stream = tokio::time::timeout(Duration::from_millis(800), TcpStream::connect(DAEMON_ADDR))
        .await
        .map_err(|_| "Timed out connecting to tetherd IPC".to_string())?
        .map_err(|e| format!("tetherd IPC unavailable: {e}"))?;

    let (reader, mut writer) = stream.into_split();
    let mut line = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
    line.push('\n');
    writer
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("IPC write failed: {e}"))?;
    writer.flush().await.map_err(|e| e.to_string())?;

    let mut buf_reader = BufReader::new(reader);
    let mut resp_line = String::new();
    tokio::time::timeout(Duration::from_secs(10), buf_reader.read_line(&mut resp_line))
        .await
        .map_err(|_| "Timed out waiting for tetherd IPC response".to_string())?
        .map_err(|e| format!("IPC read failed: {e}"))?;

    if resp_line.trim().is_empty() {
        return Err("Empty response from tetherd IPC".to_string());
    }

    let val = serde_json::from_str::<Value>(resp_line.trim())
        .map_err(|e| format!("Invalid JSON from tetherd IPC: {e}"))?;

    if val.get("type").and_then(|v| v.as_str()) == Some("error") {
        let msg = val
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("Unknown daemon error")
            .to_string();
        return Err(msg);
    }

    Ok(val)
}

pub fn discover_tetherd() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("resources/tetherd.exe"));
            candidates.push(dir.join("tetherd.exe"));
        }
    }
    let root = repo_root();
    candidates.push(root.join("target/release/tetherd.exe"));
    candidates.push(root.join("target/debug/tetherd.exe"));
    candidates.push(PathBuf::from("tetherd.exe"));

    candidates.into_iter().find(|c| c.exists())
}

pub fn discover_adb() -> Option<PathBuf> {
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let p = PathBuf::from(local_app_data).join("Android/Sdk/platform-tools/adb.exe");
        if p.exists() {
            return Some(p);
        }
    }
    Some(PathBuf::from("adb.exe"))
}

pub fn discover_aapt2() -> Option<PathBuf> {
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let build_tools = PathBuf::from(local_app_data).join("Android/Sdk/build-tools");
        if let Ok(entries) = std::fs::read_dir(&build_tools) {
            let mut versions: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.join("aapt2.exe").exists())
                .collect();
            versions.sort();
            if let Some(latest) = versions.pop() {
                return Some(latest.join("aapt2.exe"));
            }
        }
    }
    None
}

pub async fn run_cli(bin: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new(bin);
    cmd.args(args).current_dir(repo_root());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd
        .output()
        .await
        .map_err(|e| format!("Failed to execute {}: {e}", bin.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if output.status.success() {
        Ok(if stdout.trim().is_empty() { stderr } else { stdout })
    } else {
        Err(format!(
            "{} exited with {}: {}",
            bin.display(),
            output.status,
            if stderr.trim().is_empty() { stdout } else { stderr }
        ))
    }
}

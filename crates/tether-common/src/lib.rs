use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Default local TCP IPC port for `tetherd serve`.
pub const DEFAULT_IPC_PORT: u16 = 4450;

/// Default local TCP port forwarded to guest-agent.
pub const DEFAULT_GUEST_AGENT_PORT: u16 = 16666;

fn default_fps_limit() -> u32 {
    60
}

/// Configuration for a Tether Android VM profile.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VmProfile {
    pub name: String,
    pub cpus: u32,
    pub memory_mb: u32,
    pub disk_image: PathBuf,
    pub iso_image: Option<PathBuf>,
    #[serde(default)]
    pub kernel: Option<PathBuf>,
    #[serde(default)]
    pub initrd: Option<PathBuf>,
    #[serde(default)]
    pub kernel_cmdline: Option<String>,
    pub adb_port: u16,
    pub qmp_port: u16,
    pub gpu_mode: GpuMode,
    pub headless: bool,
    #[serde(default = "default_fps_limit")]
    pub fps_limit: u32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GpuMode {
    /// VirtIO-GPU with virgl/ANGLE hardware acceleration when supported.
    Virgl,
    /// VirtIO-GPU 2D / SwiftShader software fallback.
    SwiftShader,
}

impl Default for VmProfile {
    fn default() -> Self {
        Self {
            name: "default".to_string(),
            cpus: 4,
            memory_mb: 4096,
            disk_image: PathBuf::from("data/profiles/default/android.qcow2"),
            iso_image: None,
            kernel: None,
            initrd: None,
            kernel_cmdline: None,
            adb_port: 15555,
            qmp_port: 4444,
            gpu_mode: GpuMode::Virgl,
            headless: true,
            fps_limit: 60,
        }
    }
}

/// Target location for Windows `.lnk` application shortcuts.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutTarget {
    Desktop,
    StartMenu,
    #[default]
    Both,
}

/// Parsed metadata from an `.apk` or `.xapk` package.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ApkMetadata {
    pub package_name: String,
    pub version_name: Option<String>,
    pub version_code: Option<String>,
    pub app_label: Option<String>,
    pub min_sdk: Option<String>,
    pub target_sdk: Option<String>,
    pub permissions: Vec<String>,
    pub abis: Vec<String>,
}

/// Summary of an installed Android application.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppEntry {
    pub package_name: String,
    pub label: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
}

/// Commands exchanged between Launcher / CLI and `tetherd` over newline-delimited JSON TCP IPC.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DaemonRequest {
    Status,
    BootVm {
        profile: String,
        #[serde(default)]
        no_whpx: bool,
    },
    ShutdownVm {
        profile: String,
    },
    LaunchApp {
        profile: String,
        package: String,
        #[serde(default)]
        width: Option<u32>,
        #[serde(default)]
        height: Option<u32>,
        #[serde(default)]
        dpi: Option<u32>,
    },
    InstallApk {
        #[serde(default)]
        profile: Option<String>,
        path: String,
    },
    UninstallApp {
        #[serde(default)]
        profile: Option<String>,
        package: String,
    },
    InspectApk {
        path: String,
    },
    ListApps {
        #[serde(default)]
        profile: Option<String>,
        #[serde(default)]
        include_system: bool,
    },
    SaveSnapshot {
        #[serde(default)]
        profile: Option<String>,
        name: String,
    },
    LoadSnapshot {
        #[serde(default)]
        profile: Option<String>,
        name: String,
    },
    CreateShortcut {
        package: String,
        name: String,
        #[serde(default)]
        target: ShortcutTarget,
        #[serde(default)]
        profile: Option<String>,
    },
    StreamLogcat {
        #[serde(default)]
        profile: Option<String>,
        #[serde(default)]
        filter: Option<String>,
        #[serde(default)]
        lines: Option<u32>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DaemonResponse {
    Ok {
        message: String,
    },
    Status {
        running: bool,
        adb_connected: bool,
        #[serde(default)]
        active_windows: usize,
    },
    ApkInfo(ApkMetadata),
    Apps {
        packages: Vec<AppEntry>,
    },
    LogcatLine {
        line: String,
    },
    Error {
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_daemon_requests() {
        let req = DaemonRequest::InstallApk {
            profile: Some("default".into()),
            path: "C:\\temp\\app.xapk".into(),
        };
        let json = serde_json::to_string(&req).unwrap();
        assert!(json.contains("\"type\":\"install_apk\""));
        let parsed: DaemonRequest = serde_json::from_str(&json).unwrap();
        match parsed {
            DaemonRequest::InstallApk { profile, path } => {
                assert_eq!(profile.as_deref(), Some("default"));
                assert_eq!(path, "C:\\temp\\app.xapk");
            }
            _ => panic!("unexpected variant"),
        }
    }
}

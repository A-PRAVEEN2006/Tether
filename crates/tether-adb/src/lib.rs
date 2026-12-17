pub mod apk;
pub mod logcat;

pub use apk::{discover_aapt2, extract_xapk, inspect_apk, parse_aapt2_badging};
pub use logcat::LogcatStream;

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use tether_common::AppEntry;
use tokio::process::Command;
use tracing::{debug, info};

/// Async wrapper around the `adb` CLI for VM connectivity, sideloading, forwarding, and logcat.
#[derive(Debug, Clone)]
pub struct AdbClient {
    adb_bin: PathBuf,
}

impl AdbClient {
    /// Locate `adb.exe` from PATH or standard Windows Android SDK / Tether deps paths.
    pub fn discover() -> Result<Self> {
        let candidates = [
            std::env::var_os("TETHER_ADB_PATH").map(PathBuf::from),
            Some(PathBuf::from("deps/platform-tools/adb.exe")),
            std::env::var_os("LOCALAPPDATA")
                .map(|p| PathBuf::from(p).join("Android/Sdk/platform-tools/adb.exe")),
            Some(PathBuf::from("adb")),
        ];

        for candidate in candidates.into_iter().flatten() {
            if candidate == PathBuf::from("adb") || candidate.exists() {
                debug!(path = %candidate.display(), "Selected adb binary");
                return Ok(Self { adb_bin: candidate });
            }
        }

        bail!("Could not locate adb.exe. Set TETHER_ADB_PATH or install Android platform-tools.")
    }

    pub fn from_path(adb_bin: PathBuf) -> Self {
        Self { adb_bin }
    }

    pub fn binary(&self) -> &PathBuf {
        &self.adb_bin
    }

    /// Connect to a guest ADB endpoint (e.g. `127.0.0.1:15555`).
    pub async fn connect(&self, addr: &str) -> Result<String> {
        let _ = Command::new(&self.adb_bin)
            .args(["disconnect", addr])
            .output()
            .await;

        let out = Command::new(&self.adb_bin)
            .args(["connect", addr])
            .output()
            .await
            .with_context(|| format!("Failed to execute {:?}", self.adb_bin))?;

        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !out.status.success() {
            bail!("adb connect {addr} failed: {stderr}");
        }
        info!(%addr, %stdout, "ADB connect result");
        Ok(stdout)
    }

    /// Run an `adb -s <serial> shell <cmd...>` command.
    pub async fn shell(&self, serial: &str, args: &[&str]) -> Result<String> {
        let mut cmd = Command::new(&self.adb_bin);
        cmd.args(["-s", serial, "shell"]);
        cmd.args(args);
        let out = cmd.output().await.context("Failed to execute adb shell")?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            bail!("adb shell failed: {err}");
        }
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    }

    /// List connected ADB devices.
    pub async fn devices(&self) -> Result<String> {
        let out = Command::new(&self.adb_bin)
            .arg("devices")
            .output()
            .await
            .context("Failed to execute adb devices")?;
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    }

    /// Check whether `serial` appears as `device` in `adb devices`.
    pub async fn is_connected(&self, serial: &str) -> bool {
        let Ok(out) = self.devices().await else {
            return false;
        };
        out.lines().any(|line| {
            let mut parts = line.split_whitespace();
            matches!((parts.next(), parts.next()), (Some(s), Some("device")) if s == serial)
        })
    }

    /// Return `true` only when `serial` is connected AND `PackageManagerService`
    /// (`pm path android`) and `StorageManagerService` (`service check mount`) are ready.
    pub async fn is_android_ready(&self, serial: &str) -> bool {
        if !self.is_connected(serial).await {
            return false;
        }
        let Ok(pm_out) = self.shell(serial, &["pm", "path", "android"]).await else {
            return false;
        };
        if !pm_out.contains("package:") || pm_out.contains("Can't find service") {
            return false;
        }
        match self.shell(serial, &["service", "check", "mount"]).await {
            Ok(out) => out.contains("found") && !out.contains("not found"),
            Err(_) => false,
        }
    }

    /// Poll until Android finishes booting (`sys.boot_completed == 1` and `pm path android` succeeds).
    pub async fn wait_until_android_ready(&self, serial: &str, timeout_secs: u64) -> Result<()> {
        let deadline =
            tokio::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
        loop {
            if !self.is_connected(serial).await {
                let _ = self.connect(serial).await;
            }
            if self.is_android_ready(serial).await {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                bail!(
                    "Timed out after {timeout_secs}s waiting for Android PackageManager/StorageManager on {serial}"
                );
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }

    /// Forward a host socket to a guest socket (`adb -s <serial> forward <local> <remote>`).
    pub async fn forward(&self, serial: &str, local: &str, remote: &str) -> Result<()> {
        let out = Command::new(&self.adb_bin)
            .args(["-s", serial, "forward", local, remote])
            .output()
            .await
            .context("Failed to execute adb forward")?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            bail!("adb forward {local} -> {remote} failed: {err}");
        }
        info!(%serial, %local, %remote, "ADB port forward active");
        Ok(())
    }

    /// Remove an ADB port forward.
    pub async fn forward_remove(&self, serial: &str, local: &str) -> Result<()> {
        let _ = Command::new(&self.adb_bin)
            .args(["-s", serial, "forward", "--remove", local])
            .output()
            .await;
        Ok(())
    }

    /// Push a local file onto the guest (`adb -s <serial> push <local> <remote>`).
    pub async fn push(&self, serial: &str, local: &Path, remote: &str) -> Result<String> {
        let out = Command::new(&self.adb_bin)
            .args(["-s", serial, "push"])
            .arg(local)
            .arg(remote)
            .output()
            .await
            .context("Failed to execute adb push")?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            bail!("adb push failed: {err}");
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    /// Sideload an `.apk` or `.xapk` (extracting split APKs and running `install-multiple`).
    pub async fn install_apk(&self, serial: &str, path: &Path) -> Result<String> {
        if !path.exists() {
            bail!("Package file not found: {}", path.display());
        }
        self.wait_until_android_ready(serial, 60).await?;

        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        if ext == "xapk" {
            let temp_dir = std::env::temp_dir().join(format!(
                "tether-xapk-install-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            ));
            let apks = extract_xapk(path, &temp_dir)?;
            let res = self.install_apk_list(serial, &apks).await;
            let _ = std::fs::remove_dir_all(&temp_dir);
            return res;
        }

        self.install_apk_list(serial, &[path.to_path_buf()]).await
    }

    async fn install_apk_list(&self, serial: &str, apks: &[PathBuf]) -> Result<String> {
        let mut cmd = Command::new(&self.adb_bin);
        cmd.args(["-s", serial]);
        if apks.len() > 1 {
            cmd.args(["install-multiple", "-r", "--no-streaming"]);
        } else {
            cmd.args(["install", "-r", "--no-streaming"]);
        }
        for apk in apks {
            cmd.arg(apk);
        }

        let out = cmd.output().await.context("Failed to execute adb install")?;
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !out.status.success() {
            bail!("adb install failed: {stderr} {stdout}");
        }
        info!(%serial, count = apks.len(), %stdout, "Installed APK(s)");
        Ok(stdout)
    }

    /// Uninstall a package from the guest via `adb uninstall <package>`.
    pub async fn uninstall_package(&self, serial: &str, package: &str) -> Result<String> {
        let out = Command::new(&self.adb_bin)
            .args(["-s", serial, "uninstall", package])
            .output()
            .await
            .context("Failed to execute adb uninstall")?;
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !out.status.success() {
            bail!("adb uninstall {package} failed: {stderr} {stdout}");
        }
        info!(%serial, %package, %stdout, "Uninstalled package");
        Ok(stdout)
    }

    /// List installed packages on the guest via `pm list packages`.
    pub async fn list_packages(&self, serial: &str, include_system: bool) -> Result<Vec<AppEntry>> {
        let args: &[&str] = if include_system {
            &["pm", "list", "packages"]
        } else {
            &["pm", "list", "packages", "-3"]
        };
        let raw = self.shell(serial, args).await?;
        Ok(parse_pm_list_packages(&raw))
    }

    /// Start a live `adb logcat` stream.
    pub async fn stream_logcat(&self, serial: &str, filter: Option<&str>) -> Result<LogcatStream> {
        LogcatStream::spawn(&self.adb_bin, serial, filter).await
    }
}

/// Parse `pm list packages` output (`package:com.foo.bar`) into [`AppEntry`] items.
pub fn parse_pm_list_packages(output: &str) -> Vec<AppEntry> {
    let mut packages: Vec<AppEntry> = output
        .lines()
        .filter_map(|line| line.trim().strip_prefix("package:"))
        .map(|pkg| pkg.trim())
        .filter(|pkg| !pkg.is_empty())
        .map(|pkg| AppEntry {
            package_name: pkg.to_string(),
            label: None,
            icon: None,
        })
        .collect();
    packages.sort_by(|a, b| a.package_name.cmp(&b.package_name));
    packages
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pm_list_packages() {
        let raw = "package:com.example.b\npackage:com.example.a\n\n";
        let apps = parse_pm_list_packages(raw);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].package_name, "com.example.a");
        assert_eq!(apps[1].package_name, "com.example.b");
    }
}

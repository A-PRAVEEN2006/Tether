mod tetherd;

use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};
use tetherd::{
    discover_aapt2, discover_adb, discover_tetherd, repo_root, run_cli, send_ipc, ApkMetadata,
    AppEntry, DaemonStatus, KeymapperConfig, VmProfile,
};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

struct AppState {
    logcat_running: Arc<AtomicBool>,
}

#[tauri::command]
async fn get_daemon_status() -> Result<DaemonStatus, String> {
    if let Ok(resp) = send_ipc(json!({ "type": "status" })).await {
        let vm_running = resp
            .get("running")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let adb_connected = resp
            .get("adb_connected")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        return Ok(DaemonStatus {
            daemon_connected: true,
            vm_running,
            adb_connected,
            message: "Connected to tetherd IPC (127.0.0.1:4450)".to_string(),
        });
    }

    // Fallback: check adb devices directly
    let mut adb_connected = false;
    if let Some(adb) = discover_adb() {
        if let Ok(out) = run_cli(&adb, &["devices"]).await {
            adb_connected = out
                .lines()
                .skip(1)
                .any(|l| l.contains("\tdevice") || l.contains("15555"));
        }
    }

    Ok(DaemonStatus {
        daemon_connected: false,
        vm_running: adb_connected,
        adb_connected,
        message: "tetherd IPC offline (using CLI fallback)".to_string(),
    })
}

fn ipc_message(resp: &serde_json::Value, fallback: &str) -> String {
    resp.get("message")
        .and_then(|m| m.as_str())
        .map(String::from)
        .unwrap_or_else(|| fallback.to_string())
}

#[tauri::command]
async fn boot_vm(profile_name: String) -> Result<String, String> {
    match send_ipc(json!({ "type": "boot_vm", "profile": profile_name })).await {
        Ok(resp) => return Ok(ipc_message(&resp, "VM boot started")),
        Err(e) if !e.contains("unavailable") && !e.contains("Timed out") => return Err(e),
        Err(_) => {}
    }
    let tetherd = discover_tetherd()
        .ok_or_else(|| "tetherd.exe not found and IPC offline. Build tetherd first.".to_string())?;
    let profile_path = repo_root()
        .join("data/profiles")
        .join(&profile_name)
        .join("profile.json");
    let mut cmd = Command::new(&tetherd);
    cmd.arg("boot")
        .arg("--profile")
        .arg(profile_path)
        .current_dir(repo_root());
    cmd.spawn()
        .map_err(|e| format!("Failed to spawn tetherd boot: {e}"))?;
    Ok(format!("Spawned tetherd boot for profile '{profile_name}'"))
}

#[tauri::command]
async fn shutdown_vm(profile_name: String) -> Result<String, String> {
    match send_ipc(json!({ "type": "shutdown_vm", "profile": profile_name })).await {
        Ok(resp) => return Ok(ipc_message(&resp, "VM shutdown requested")),
        Err(e) if !e.contains("unavailable") && !e.contains("Timed out") => return Err(e),
        Err(_) => {}
    }
    let tetherd = discover_tetherd()
        .ok_or_else(|| "tetherd.exe not found and IPC offline.".to_string())?;
    run_cli(&tetherd, &["stop"]).await
}

#[tauri::command]
async fn get_vm_profile(profile_name: String) -> Result<VmProfile, String> {
    let path = repo_root()
        .join("data/profiles")
        .join(&profile_name)
        .join("profile.json");
    if path.exists() {
        let raw = tokio::fs::read_to_string(&path)
            .await
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        serde_json::from_str::<VmProfile>(&raw)
            .map_err(|e| format!("Invalid profile JSON: {e}"))
    } else {
        Ok(VmProfile {
            name: profile_name,
            ..VmProfile::default()
        })
    }
}

#[tauri::command]
async fn save_vm_profile(profile: VmProfile) -> Result<String, String> {
    let dir = repo_root().join("data/profiles").join(&profile.name);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("Failed to create profile dir: {e}"))?;
    let path = dir.join("profile.json");
    let json = serde_json::to_string_pretty(&profile).map_err(|e| e.to_string())?;
    tokio::fs::write(&path, json)
        .await
        .map_err(|e| format!("Failed to write profile: {e}"))?;
    Ok(format!("Saved profile to {}", path.display()))
}

#[tauri::command]
async fn save_snapshot(tag: String) -> Result<String, String> {
    let resp = send_ipc(json!({ "type": "save_snapshot", "name": tag })).await?;
    Ok(ipc_message(&resp, "Snapshot saved"))
}

#[tauri::command]
async fn load_snapshot(tag: String) -> Result<String, String> {
    let resp = send_ipc(json!({ "type": "load_snapshot", "name": tag })).await?;
    Ok(ipc_message(&resp, "Snapshot loaded"))
}

#[tauri::command]
async fn list_apps(include_system: Option<bool>) -> Result<Vec<AppEntry>, String> {
    let include_sys = include_system.unwrap_or(false);
    match send_ipc(json!({ "type": "list_apps", "include_system": include_sys })).await {
        Ok(resp) => {
            if let Some(arr) = resp.get("packages").and_then(|v| v.as_array()) {
                let apps: Vec<AppEntry> = arr
                    .iter()
                    .filter_map(|v| {
                        let package = v.get("package_name")?.as_str()?.to_string();
                        let label = v
                            .get("label")
                            .and_then(|l| l.as_str())
                            .unwrap_or(&package)
                            .to_string();
                        let version = v.get("version").and_then(|x| x.as_str()).map(String::from);
                        let icon = v.get("icon").and_then(|x| x.as_str()).map(String::from);
                        Some(AppEntry {
                            package,
                            label,
                            version,
                            icon,
                        })
                    })
                    .collect();
                return Ok(apps);
            }
        }
        Err(e) if !e.contains("unavailable") && !e.contains("Timed out") => return Err(e),
        Err(_) => {}
    }

    // Fallback: query adb pm list packages (-3 unless include_system is true)
    if let Some(adb) = discover_adb() {
        let args: &[&str] = if include_sys {
            &["shell", "pm", "list", "packages"]
        } else {
            &["shell", "pm", "list", "packages", "-3"]
        };
        if let Ok(out) = run_cli(&adb, args).await {
            let apps = out
                .lines()
                .filter_map(|line| line.strip_prefix("package:"))
                .map(|pkg| {
                    let pkg = pkg.trim().to_string();
                    let label = pkg.split('.').last().unwrap_or(&pkg).to_string();
                    AppEntry {
                        package: pkg,
                        label,
                        version: None,
                        icon: None,
                    }
                })
                .collect();
            return Ok(apps);
        }
    }

    Ok(vec![])
}

#[tauri::command]
async fn uninstall_app(package: String) -> Result<String, String> {
    match send_ipc(json!({ "type": "uninstall_app", "package": package })).await {
        Ok(resp) => return Ok(ipc_message(&resp, &format!("Uninstalled {package}"))),
        Err(e) if !e.contains("unavailable") && !e.contains("Timed out") => return Err(e),
        Err(_) => {}
    }
    let adb = discover_adb().ok_or_else(|| "adb.exe not found.".to_string())?;
    run_cli(&adb, &["uninstall", &package]).await
}

#[tauri::command]
async fn launch_app(package: String) -> Result<String, String> {
    match send_ipc(json!({ "type": "launch_app", "profile": "default", "package": package })).await
    {
        Ok(resp) => return Ok(ipc_message(&resp, &format!("Launched {package}"))),
        Err(e) if !e.contains("unavailable") && !e.contains("Timed out") => return Err(e),
        Err(_) => {}
    }
    let tetherd = discover_tetherd()
        .ok_or_else(|| "tetherd.exe not found and IPC offline.".to_string())?;
    let mut cmd = Command::new(&tetherd);
    cmd.arg("launch")
        .arg(&package)
        .current_dir(repo_root());
    cmd.spawn()
        .map_err(|e| format!("Failed to spawn tetherd launch: {e}"))?;
    Ok(format!("Launched {package} in native window"))
}

#[tauri::command]
async fn install_apk(path: String) -> Result<String, String> {
    match send_ipc(json!({ "type": "install_apk", "path": path })).await {
        Ok(resp) => return Ok(ipc_message(&resp, "APK installed successfully")),
        Err(e) if !e.contains("unavailable") && !e.contains("Timed out") => return Err(e),
        Err(_) => {}
    }
    let adb = discover_adb().ok_or_else(|| "adb.exe not found".to_string())?;
    run_cli(&adb, &["install", "-r", "--no-streaming", &path]).await
}

#[tauri::command]
async fn inspect_apk(path: String) -> Result<ApkMetadata, String> {
    let file_size_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    match send_ipc(json!({ "type": "inspect_apk", "path": path })).await {
        Ok(resp) => {
            if let Ok(mut meta) = serde_json::from_value::<ApkMetadata>(resp.clone()) {
                if meta.file_size_bytes == 0 {
                    meta.file_size_bytes = file_size_bytes;
                }
                return Ok(meta);
            }
            if let Some(data) = resp.get("metadata") {
                if let Ok(mut meta) = serde_json::from_value::<ApkMetadata>(data.clone()) {
                    if meta.file_size_bytes == 0 {
                        meta.file_size_bytes = file_size_bytes;
                    }
                    return Ok(meta);
                }
            }
        }
        Err(e) if !e.contains("unavailable") && !e.contains("Timed out") => return Err(e),
        Err(_) => {}
    }

    // Fallback: aapt2 dump badging
    let aapt2 = discover_aapt2().ok_or_else(|| {
        "tetherd IPC offline and aapt2.exe not found in %LOCALAPPDATA%\\Android\\Sdk\\build-tools"
            .to_string()
    })?;
    let file_size_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let out = run_cli(&aapt2, &["dump", "badging", &path]).await?;

    let mut package_name = String::new();
    let mut version_code = String::new();
    let mut version_name = String::new();
    let mut min_sdk = String::new();
    let mut target_sdk = String::new();
    let mut launchable_activity = None;
    let mut permissions = Vec::new();
    let mut abis = Vec::new();

    for line in out.lines() {
        if line.starts_with("package:") {
            package_name = extract_attr(line, "name='");
            version_code = extract_attr(line, "versionCode='");
            version_name = extract_attr(line, "versionName='");
        } else if line.starts_with("sdkVersion:") {
            min_sdk = extract_quoted(line);
        } else if line.starts_with("targetSdkVersion:") {
            target_sdk = extract_quoted(line);
        } else if line.starts_with("launchable-activity:") {
            let act = extract_attr(line, "name='");
            if !act.is_empty() {
                launchable_activity = Some(act);
            }
        } else if line.starts_with("uses-permission:") {
            let perm = extract_attr(line, "name='");
            if !perm.is_empty() {
                permissions.push(perm);
            }
        } else if line.starts_with("native-code:") {
            for part in line.split('\'').skip(1).step_by(2) {
                if !part.is_empty() {
                    abis.push(part.to_string());
                }
            }
        }
    }

    Ok(ApkMetadata {
        package_name,
        version_name,
        version_code,
        min_sdk,
        target_sdk,
        launchable_activity,
        permissions,
        abis,
        file_size_bytes,
    })
}

fn extract_attr(line: &str, prefix: &str) -> String {
    if let Some(idx) = line.find(prefix) {
        let rest = &line[idx + prefix.len()..];
        if let Some(end) = rest.find('\'') {
            return rest[..end].to_string();
        }
    }
    String::new()
}

fn extract_quoted(line: &str) -> String {
    if let Some(start) = line.find('\'') {
        let rest = &line[start + 1..];
        if let Some(end) = rest.find('\'') {
            return rest[..end].to_string();
        }
    }
    String::new()
}

#[tauri::command]
async fn create_shortcut(
    package: String,
    app_name: String,
    target: String,
) -> Result<String, String> {
    match send_ipc(json!({
        "type": "create_shortcut",
        "package": package,
        "name": app_name,
        "target": target
    }))
    .await
    {
        Ok(resp) => return Ok(ipc_message(&resp, &format!("Created {target} shortcut for {app_name}"))),
        Err(e) if !e.contains("unavailable") && !e.contains("Timed out") => return Err(e),
        Err(_) => {}
    }

    // Fallback: create .lnk via PowerShell WScript.Shell
    let tetherd = discover_tetherd().unwrap_or_else(|| repo_root().join("target/debug/tetherd.exe"));
    let target_exe = tetherd.display().to_string();
    let ps_script = format!(
        r#"
$ws = New-Object -ComObject WScript.Shell
$targets = @()
if ('{target}' -eq 'desktop' -or '{target}' -eq 'both') {{
    $targets += [Environment]::GetFolderPath('Desktop')
}}
if ('{target}' -eq 'start_menu' -or '{target}' -eq 'both') {{
    $sm = Join-Path ([Environment]::GetFolderPath('Programs')) 'Tether'
    New-Item -ItemType Directory -Force -Path $sm | Out-Null
    $targets += $sm
}}
foreach ($dir in $targets) {{
    $lnk = $ws.CreateShortcut((Join-Path $dir '{app_name}.lnk'))
    $lnk.TargetPath = '{target_exe}'
    $lnk.Arguments = 'launch {package}'
    $lnk.Description = 'Launch {app_name} via Tether'
    $lnk.Save()
}}
"#,
        target = target,
        app_name = app_name.replace('\'', ""),
        target_exe = target_exe.replace('\'', "''"),
        package = package.replace('\'', "")
    );

    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-Command", &ps_script]);
    #[cfg(windows)]
    {
        cmd.creation_flags(0x08000000);
    }
    let out = cmd.output().await.map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(format!("Created {target} shortcut for {app_name}"))
    } else {
        Err(String::from_utf8_lossy(&out.stderr).to_string())
    }
}

#[tauri::command]
async fn start_logcat(app: AppHandle, state: State<'_, AppState>) -> Result<String, String> {
    if state.logcat_running.load(Ordering::SeqCst) {
        return Ok("Logcat already streaming".to_string());
    }
    state.logcat_running.store(true, Ordering::SeqCst);
    let running = state.logcat_running.clone();

    tokio::spawn(async move {
        let adb = discover_adb().unwrap_or_else(|| "adb.exe".into());
        let mut cmd = Command::new(&adb);
        cmd.args(["logcat", "-v", "threadtime"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        #[cfg(windows)]
        {
            cmd.creation_flags(0x08000000);
        }

        match cmd.spawn() {
            Ok(mut child) => {
                if let Some(stdout) = child.stdout.take() {
                    let mut reader = BufReader::new(stdout).lines();
                    while running.load(Ordering::SeqCst) {
                        match reader.next_line().await {
                            Ok(Some(line)) => {
                                let _ = app.emit("logcat-line", line);
                            }
                            Ok(None) => break,
                            Err(_) => break,
                        }
                    }
                }
                let _ = child.kill().await;
            }
            Err(e) => {
                let _ = app.emit("logcat-line", format!("[tether] Failed to start adb logcat: {e}"));
            }
        }
        running.store(false, Ordering::SeqCst);
    });

    Ok("Started live logcat stream".to_string())
}

#[tauri::command]
async fn stop_logcat(state: State<'_, AppState>) -> Result<String, String> {
    state.logcat_running.store(false, Ordering::SeqCst);
    Ok("Stopped logcat stream".to_string())
}

#[tauri::command]
async fn get_keymapper_config() -> Result<KeymapperConfig, String> {
    let path = repo_root().join("data/keymapper/default.json");
    if path.exists() {
        let raw = tokio::fs::read_to_string(&path)
            .await
            .map_err(|e| e.to_string())?;
        serde_json::from_str::<KeymapperConfig>(&raw).map_err(|e| e.to_string())
    } else {
        Ok(KeymapperConfig::default())
    }
}

#[tauri::command]
async fn save_keymapper_config(config: KeymapperConfig) -> Result<String, String> {
    let dir = repo_root().join("data/keymapper");
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| e.to_string())?;
    let path = dir.join("default.json");
    let json = serde_json::to_string_pretty(&config).map_err(|e| e.to_string())?;
    tokio::fs::write(&path, json)
        .await
        .map_err(|e| e.to_string())?;
    Ok(format!("Saved keymapper config to {}", path.display()))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .manage(AppState {
            logcat_running: Arc::new(AtomicBool::new(false)),
        })
        .setup(|_app| {
            // Auto-start `tetherd serve --port 4450` in the background if not already listening
            if std::net::TcpStream::connect_timeout(
                &tetherd::DAEMON_ADDR.parse().unwrap(),
                std::time::Duration::from_millis(150),
            )
            .is_err()
            {
                if let Some(tetherd_bin) = discover_tetherd() {
                    let mut cmd = std::process::Command::new(tetherd_bin);
                    cmd.args(["serve", "--port", "4450"])
                        .current_dir(repo_root());
                    #[cfg(windows)]
                    {
                        use std::os::windows::process::CommandExt;
                        const CREATE_NO_WINDOW: u32 = 0x08000000;
                        cmd.creation_flags(CREATE_NO_WINDOW);
                    }
                    let _ = cmd.spawn();
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_daemon_status,
            boot_vm,
            shutdown_vm,
            get_vm_profile,
            save_vm_profile,
            save_snapshot,
            load_snapshot,
            list_apps,
            launch_app,
            uninstall_app,
            install_apk,
            inspect_apk,
            create_shortcut,
            start_logcat,
            stop_logcat,
            get_keymapper_config,
            save_keymapper_config,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

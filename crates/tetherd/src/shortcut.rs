use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use tether_common::ShortcutTarget;
use tokio::process::Command;

/// Create Windows `.lnk` shortcut(s) on Desktop and/or Start Menu launching `package` via `tetherd`.
pub async fn create_shortcut(
    package: &str,
    name: &str,
    target: ShortcutTarget,
    profile: Option<&str>,
) -> Result<Vec<PathBuf>> {
    let exe_path = std::env::current_exe().context("Failed to resolve current tetherd.exe path")?;
    let safe_name = sanitize_filename(name);
    if safe_name.is_empty() {
        bail!("Shortcut name cannot be empty");
    }

    let mut args = format!("launch {package}");
    if let Some(p) = profile.map(str::trim).filter(|s| !s.is_empty()) {
        args.push_str(&format!(" --profile \"{p}\""));
    }

    let mut dirs = Vec::new();
    match target {
        ShortcutTarget::Desktop => {
            dirs.push(desktop_dir()?);
        }
        ShortcutTarget::StartMenu => {
            dirs.push(start_menu_dir()?);
        }
        ShortcutTarget::Both => {
            dirs.push(desktop_dir()?);
            dirs.push(start_menu_dir()?);
        }
    }

    let mut created = Vec::new();
    for dir in dirs {
        tokio::fs::create_dir_all(&dir).await?;
        let lnk_path = dir.join(format!("{safe_name}.lnk"));
        write_lnk_via_powershell(&lnk_path, &exe_path, &args, name).await?;
        created.push(lnk_path);
    }

    Ok(created)
}

/// Register `.apk` file association in HKCU so double-clicking an APK invokes `tetherd install`.
pub async fn register_apk_association() -> Result<()> {
    let exe_path = std::env::current_exe().context("Failed to resolve current tetherd.exe path")?;
    let cmd_value = format!("\"{}\" install \"%1\"", exe_path.display());

    run_reg_add(r"HKCU\Software\Classes\.apk", None, "Tether.ApkFile").await?;
    run_reg_add(
        r"HKCU\Software\Classes\Tether.ApkFile",
        None,
        "Android Application Package (Tether)",
    )
    .await?;
    run_reg_add(
        r"HKCU\Software\Classes\Tether.ApkFile\shell\open\command",
        None,
        &cmd_value,
    )
    .await?;

    Ok(())
}

async fn run_reg_add(key: &str, value_name: Option<&str>, data: &str) -> Result<()> {
    let mut cmd = Command::new("reg.exe");
    cmd.args(["add", key]);
    match value_name {
        Some(name) => {
            cmd.args(["/v", name]);
        }
        None => {
            cmd.arg("/ve");
        }
    }
    cmd.args(["/t", "REG_SZ", "/d", data, "/f"]);

    let out = cmd.output().await.context("Failed to execute reg.exe")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("reg.exe add {key} failed: {stderr}");
    }
    Ok(())
}

async fn write_lnk_via_powershell(
    lnk_path: &Path,
    target_exe: &Path,
    arguments: &str,
    description: &str,
) -> Result<()> {
    let esc = |s: &str| s.replace('\'', "''");
    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         $sc = $ws.CreateShortcut('{}'); \
         $sc.TargetPath = '{}'; \
         $sc.Arguments = '{}'; \
         $sc.Description = '{}'; \
         $sc.WorkingDirectory = '{}'; \
         $sc.Save()",
        esc(&lnk_path.display().to_string()),
        esc(&target_exe.display().to_string()),
        esc(arguments),
        esc(description),
        esc(target_exe
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_string_lossy()
            .as_ref()),
    );

    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .await
        .context("Failed to execute powershell for .lnk creation")?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("Failed to create shortcut {}: {stderr}", lnk_path.display());
    }
    Ok(())
}

fn desktop_dir() -> Result<PathBuf> {
    let home = std::env::var_os("USERPROFILE").context("USERPROFILE not set")?;
    Ok(PathBuf::from(home).join("Desktop"))
}

fn start_menu_dir() -> Result<PathBuf> {
    let appdata = std::env::var_os("APPDATA").context("APPDATA not set")?;
    Ok(PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs\Tether"))
}

pub fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            _ => c,
        })
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_shortcut_names() {
        assert_eq!(sanitize_filename("My App: v1/2"), "My App_ v1_2");
        assert_eq!(sanitize_filename("  Calculator  "), "Calculator");
    }
}

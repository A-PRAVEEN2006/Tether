use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use tether_common::ApkMetadata;
use tokio::process::Command;
use tracing::{debug, warn};
use zip::ZipArchive;

/// Locate `aapt2.exe` from `TETHER_AAPT2_PATH`, `$LOCALAPPDATA/Android/Sdk/build-tools`, or `PATH`.
pub fn discover_aapt2() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("TETHER_AAPT2_PATH").map(PathBuf::from) {
        if p.exists() {
            return Some(p);
        }
    }

    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        let build_tools = PathBuf::from(local_app_data).join("Android/Sdk/build-tools");
        if let Ok(entries) = std::fs::read_dir(&build_tools) {
            let mut versions: Vec<PathBuf> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            versions.sort();
            versions.reverse();
            for ver_dir in versions {
                let candidate = ver_dir.join("aapt2.exe");
                if candidate.exists() {
                    debug!(path = %candidate.display(), "Selected aapt2.exe");
                    return Some(candidate);
                }
                let unix_candidate = ver_dir.join("aapt2");
                if unix_candidate.exists() {
                    return Some(unix_candidate);
                }
            }
        }
    }

    None
}

#[derive(Debug, Deserialize)]
struct XapkManifest {
    package_name: Option<String>,
    name: Option<String>,
    version_code: Option<serde_json::Value>,
    version_name: Option<String>,
    min_sdk_version: Option<String>,
    target_sdk_version: Option<String>,
    permissions: Option<Vec<String>>,
    split_apks: Option<Vec<XapkSplit>>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct XapkSplit {
    file: String,
    id: Option<String>,
}

/// Extract all `.apk` entries from an `.xapk` archive into `dest_dir`.
/// Returns the paths to the extracted APK files (base APK first when identifiable).
pub fn extract_xapk(xapk_path: &Path, dest_dir: &Path) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dest_dir)
        .with_context(|| format!("Failed to create XAPK extract dir {}", dest_dir.display()))?;

    let file = File::open(xapk_path)
        .with_context(|| format!("Failed to open XAPK {}", xapk_path.display()))?;
    let mut archive = ZipArchive::new(file)
        .with_context(|| format!("Invalid XAPK zip archive {}", xapk_path.display()))?;

    let mut apks = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let Some(rel_path) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        let is_apk = rel_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("apk"))
            .unwrap_or(false);
        if !is_apk {
            continue;
        }

        let file_name = rel_path
            .file_name()
            .context("APK entry in XAPK missing filename")?;
        let out_path = dest_dir.join(file_name);
        let mut out_file = File::create(&out_path)
            .with_context(|| format!("Failed to create extracted APK {}", out_path.display()))?;
        std::io::copy(&mut entry, &mut out_file)?;
        apks.push(out_path);
    }

    if apks.is_empty() {
        bail!("No .apk files found inside XAPK {}", xapk_path.display());
    }

    // Place base.apk (or non-config apk) first so adb install-multiple has a predictable order.
    apks.sort_by_key(|p| {
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_base = name == "base.apk" || !name.starts_with("config.");
        (!is_base, name)
    });

    Ok(apks)
}

/// Inspect an `.apk` or `.xapk` file to extract package name, version, permissions, and ABIs.
pub async fn inspect_apk(path: &Path) -> Result<ApkMetadata> {
    if !path.exists() {
        bail!("Package file not found: {}", path.display());
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if ext == "xapk" {
        return inspect_xapk(path).await;
    }

    inspect_single_apk(path).await
}

async fn inspect_single_apk(apk_path: &Path) -> Result<ApkMetadata> {
    if let Some(aapt2) = discover_aapt2() {
        let out = Command::new(&aapt2)
            .args(["dump", "badging"])
            .arg(apk_path)
            .output()
            .await;

        match out {
            Ok(o) if o.status.success() => {
                let stdout = String::from_utf8_lossy(&o.stdout);
                let mut meta = parse_aapt2_badging(&stdout);
                if meta.abis.is_empty() {
                    meta.abis = scan_apk_zip_abis(apk_path).unwrap_or_default();
                }
                return Ok(meta);
            }
            Ok(o) => {
                let stderr = String::from_utf8_lossy(&o.stderr);
                warn!(%stderr, "aapt2 dump badging failed; falling back to zip inspection");
            }
            Err(e) => {
                warn!(error = %e, "Failed to invoke aapt2; falling back to zip inspection");
            }
        }
    }

    // Fallback: inspect zip entries for ABIs and verify AndroidManifest.xml exists
    let abis = scan_apk_zip_abis(apk_path)?;
    let fallback_name = apk_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_string();

    Ok(ApkMetadata {
        package_name: fallback_name,
        abis,
        ..Default::default()
    })
}

async fn inspect_xapk(xapk_path: &Path) -> Result<ApkMetadata> {
    let manifest_meta = read_xapk_manifest(xapk_path).ok();

    let temp_dir = std::env::temp_dir().join(format!(
        "tether-xapk-inspect-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));

    let extracted = extract_xapk(xapk_path, &temp_dir);
    let result = match extracted {
        Ok(apks) => {
            let mut merged = inspect_single_apk(&apks[0]).await.unwrap_or_default();
            let mut abis: BTreeSet<String> = merged.abis.iter().cloned().collect();
            for split in &apks[1..] {
                if let Ok(split_abis) = scan_apk_zip_abis(split) {
                    abis.extend(split_abis);
                }
            }
            merged.abis = abis.into_iter().collect();
            if let Some(xm) = manifest_meta {
                if merged.package_name.is_empty() {
                    merged.package_name = xm.package_name;
                }
                if merged.app_label.is_none() {
                    merged.app_label = xm.app_label;
                }
                if merged.version_name.is_none() {
                    merged.version_name = xm.version_name;
                }
                if merged.version_code.is_none() {
                    merged.version_code = xm.version_code;
                }
                if merged.min_sdk.is_none() {
                    merged.min_sdk = xm.min_sdk;
                }
                if merged.target_sdk.is_none() {
                    merged.target_sdk = xm.target_sdk;
                }
                if merged.permissions.is_empty() {
                    merged.permissions = xm.permissions;
                }
            }
            Ok(merged)
        }
        Err(e) => {
            if let Some(xm) = manifest_meta {
                Ok(xm)
            } else {
                Err(e)
            }
        }
    };

    let _ = std::fs::remove_dir_all(&temp_dir);
    result
}

fn read_xapk_manifest(xapk_path: &Path) -> Result<ApkMetadata> {
    let file = File::open(xapk_path)?;
    let mut archive = ZipArchive::new(file)?;
    let mut entry = archive.by_name("manifest.json")?;
    let mut raw = String::new();
    entry.read_to_string(&mut raw)?;
    let parsed: XapkManifest = serde_json::from_str(&raw)?;

    let mut abis = BTreeSet::new();
    if let Some(splits) = parsed.split_apks {
        for s in splits {
            if let Some(id) = s.id {
                if id.contains("arm64") {
                    abis.insert("arm64-v8a".to_string());
                } else if id.contains("armeabi") {
                    abis.insert("armeabi-v7a".to_string());
                } else if id.contains("x86_64") {
                    abis.insert("x86_64".to_string());
                } else if id.contains("x86") {
                    abis.insert("x86".to_string());
                }
            }
        }
    }

    let version_code = parsed.version_code.map(|v| match v {
        serde_json::Value::String(s) => s,
        other => other.to_string(),
    });

    Ok(ApkMetadata {
        package_name: parsed.package_name.unwrap_or_default(),
        version_name: parsed.version_name,
        version_code,
        app_label: parsed.name,
        min_sdk: parsed.min_sdk_version,
        target_sdk: parsed.target_sdk_version,
        permissions: parsed.permissions.unwrap_or_default(),
        abis: abis.into_iter().collect(),
    })
}

fn scan_apk_zip_abis(apk_path: &Path) -> Result<Vec<String>> {
    let file = File::open(apk_path)?;
    let mut archive = ZipArchive::new(file)?;
    let mut abis = BTreeSet::new();
    let mut has_manifest = false;

    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let name = entry.name();
        if name == "AndroidManifest.xml" {
            has_manifest = true;
        }
        if let Some(rest) = name.strip_prefix("lib/") {
            if let Some(abi) = rest.split('/').next() {
                if !abi.is_empty() {
                    abis.insert(abi.to_string());
                }
            }
        }
    }

    if !has_manifest {
        bail!("{} does not appear to be a valid APK (missing AndroidManifest.xml)", apk_path.display());
    }

    Ok(abis.into_iter().collect())
}

/// Parse `aapt2 dump badging` output into [`ApkMetadata`].
pub fn parse_aapt2_badging(output: &str) -> ApkMetadata {
    let mut meta = ApkMetadata::default();
    let mut permissions = BTreeSet::new();
    let mut abis = BTreeSet::new();

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("package:") {
            if let Some(name) = extract_attr(trimmed, "name='") {
                meta.package_name = name;
            }
            if let Some(vc) = extract_attr(trimmed, "versionCode='") {
                meta.version_code = Some(vc);
            }
            if let Some(vn) = extract_attr(trimmed, "versionName='") {
                meta.version_name = Some(vn);
            }
        } else if let Some(rest) = trimmed.strip_prefix("sdkVersion:'") {
            if let Some(val) = rest.strip_suffix('\'') {
                meta.min_sdk = Some(val.to_string());
            }
        } else if let Some(rest) = trimmed.strip_prefix("targetSdkVersion:'") {
            if let Some(val) = rest.strip_suffix('\'') {
                meta.target_sdk = Some(val.to_string());
            }
        } else if let Some(rest) = trimmed.strip_prefix("application-label:'") {
            if let Some(val) = rest.strip_suffix('\'') {
                meta.app_label = Some(val.to_string());
            }
        } else if trimmed.starts_with("uses-permission:") {
            if let Some(perm) = extract_attr(trimmed, "name='") {
                permissions.insert(perm);
            }
        } else if trimmed.starts_with("native-code:") || trimmed.starts_with("alt-native-code:") {
            for part in trimmed.split('\'').skip(1).step_by(2) {
                if !part.is_empty() {
                    abis.insert(part.to_string());
                }
            }
        }
    }

    meta.permissions = permissions.into_iter().collect();
    meta.abis = abis.into_iter().collect();
    meta
}

fn extract_attr(line: &str, key_prefix: &str) -> Option<String> {
    let start = line.find(key_prefix)? + key_prefix.len();
    let rest = &line[start..];
    let end = rest.find('\'')?;
    Some(rest[..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_aapt2_badging_output() {
        let sample = r#"
package: name='com.example.game' versionCode='42' versionName='2.1.0' compileSdkVersion='34'
sdkVersion:'24'
targetSdkVersion:'34'
uses-permission: name='android.permission.INTERNET'
uses-permission: name='android.permission.VIBRATE'
application-label:'Example Game'
native-code: 'x86_64' 'arm64-v8a'
"#;
        let meta = parse_aapt2_badging(sample);
        assert_eq!(meta.package_name, "com.example.game");
        assert_eq!(meta.version_code.as_deref(), Some("42"));
        assert_eq!(meta.version_name.as_deref(), Some("2.1.0"));
        assert_eq!(meta.min_sdk.as_deref(), Some("24"));
        assert_eq!(meta.target_sdk.as_deref(), Some("34"));
        assert_eq!(meta.app_label.as_deref(), Some("Example Game"));
        assert_eq!(
            meta.permissions,
            vec![
                "android.permission.INTERNET".to_string(),
                "android.permission.VIBRATE".to_string()
            ]
        );
        assert_eq!(
            meta.abis,
            vec!["arm64-v8a".to_string(), "x86_64".to_string()]
        );
    }
}

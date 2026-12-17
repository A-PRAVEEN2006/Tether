use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use tether_common::VmProfile;
use tokio::process::{Child, Command};
use tracing::info;

/// Locate `qemu-system-x86_64.exe` from env, local `deps/`, or standard Windows install path.
pub fn discover_qemu() -> Result<PathBuf> {
    let candidates = [
        std::env::var_os("TETHER_QEMU_PATH").map(PathBuf::from),
        Some(PathBuf::from("deps/qemu/qemu-system-x86_64.exe")),
        Some(PathBuf::from(r"C:\Program Files\qemu\qemu-system-x86_64.exe")),
        Some(PathBuf::from("qemu-system-x86_64")),
    ];

    for candidate in candidates.into_iter().flatten() {
        if candidate == PathBuf::from("qemu-system-x86_64") || candidate.exists() {
            return Ok(candidate);
        }
    }

    bail!("Could not locate qemu-system-x86_64.exe. Install QEMU or set TETHER_QEMU_PATH.")
}

/// Build QEMU arguments for a headless Android-x86_64 VM using WHPX + VirtIO.
pub fn build_qemu_args(profile: &VmProfile, use_whpx: bool) -> Vec<String> {
    let mut args = vec![
        "-name".into(),
        format!("tether-{}", profile.name),
        "-machine".into(),
        if use_whpx {
            "q35,accel=whpx,kernel-irqchip=off".into()
        } else {
            "q35,accel=tcg".into()
        },
        "-cpu".into(),
        if use_whpx {
            "qemu64,+ssse3,+sse4.1,+sse4.2,+popcnt,-xsave".into()
        } else {
            "qemu64,+ssse3,+sse4.1,+sse4.2,+popcnt".into()
        },
        "-smp".into(),
        profile.cpus.to_string(),
        "-m".into(),
        profile.memory_mb.to_string(),
        // VirtIO disk
        "-drive".into(),
        format!(
            "file={},if=virtio,format=qcow2,cache=writeback",
            profile.disk_image.display()
        ),
        // VirtIO networking with ADB port forwarding
        "-netdev".into(),
        format!(
            "user,id=net0,hostfwd=tcp:127.0.0.1:{}-:5555",
            profile.adb_port
        ),
        "-device".into(),
        "virtio-net-pci,netdev=net0".into(),
        // VirtIO-GPU: use `virtio-gpu-pci` so both headless (`-display none`) and Display #0 modes
        // work reliably with BlissOS `HWACCEL=0` / SwiftShader.
        "-device".into(),
        "virtio-gpu-pci".into(),
        // QMP control socket
        "-qmp".into(),
        format!("tcp:127.0.0.1:{},server=on,wait=off", profile.qmp_port),
        // VirtIO serial for future guest-agent control channel (Milestone 2+)
        "-device".into(),
        "virtio-serial-pci".into(),
        // Bidirectional audio (Windows DirectSound <-> Intel HDA duplex)
        "-audiodev".into(),
        "dsound,id=snd0".into(),
        "-device".into(),
        "ich9-intel-hda".into(),
        "-device".into(),
        "hda-duplex,audiodev=snd0".into(),
    ];

    if let Some(iso) = &profile.iso_image {
        args.push("-cdrom".into());
        args.push(iso.display().to_string());
    }

    if let Some(kernel) = &profile.kernel {
        args.push("-kernel".into());
        args.push(kernel.display().to_string());
    }

    if let Some(initrd) = &profile.initrd {
        args.push("-initrd".into());
        args.push(initrd.display().to_string());
    }

    if let Some(cmdline) = &profile.kernel_cmdline {
        args.push("-append".into());
        args.push(cmdline.clone());
    }

    args.push("-chardev".into());
    args.push(format!(
        "socket,id=ser0,host=127.0.0.1,port={},server=on,wait=off,logfile=data/profiles/{}/serial.log",
        profile.qmp_port + 1,
        profile.name
    ));
    args.push("-serial".into());
    args.push("chardev:ser0".into());

    if profile.headless {
        args.push("-display".into());
        args.push("none".into());
    }

    args
}

/// Spawn QEMU as a managed child process.
pub fn spawn_qemu(qemu_bin: &Path, profile: &VmProfile, use_whpx: bool) -> Result<Child> {
    let args = build_qemu_args(profile, use_whpx);
    info!(bin = %qemu_bin.display(), ?args, "Spawning QEMU VM");
    let child = Command::new(qemu_bin)
        .args(&args)
        .spawn()
        .with_context(|| format!("Failed to spawn QEMU at {}", qemu_bin.display()))?;
    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_whpx_args_with_adb_forward() {
        let profile = VmProfile::default();
        let args = build_qemu_args(&profile, true);
        let joined = args.join(" ");
        assert!(joined.contains("accel=whpx"));
        assert!(joined.contains("hostfwd=tcp:127.0.0.1:15555-:5555"));
        assert!(joined.contains("-display none"));
    }
}

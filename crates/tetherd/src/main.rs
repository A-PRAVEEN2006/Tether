mod ipc;
mod launch;
mod qmp;
mod qemu;
mod shortcut;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use std::path::PathBuf;
use tether_adb::AdbClient;
use tether_common::{ShortcutTarget, VmProfile, DEFAULT_IPC_PORT};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tracing::info;

#[derive(Parser)]
#[command(name = "tetherd", about = "Tether headless Android VM orchestrator")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Clone, Copy, ValueEnum)]
enum ShortcutTargetArg {
    Desktop,
    StartMenu,
    Both,
}

impl From<ShortcutTargetArg> for ShortcutTarget {
    fn from(v: ShortcutTargetArg) -> Self {
        match v {
            ShortcutTargetArg::Desktop => ShortcutTarget::Desktop,
            ShortcutTargetArg::StartMenu => ShortcutTarget::StartMenu,
            ShortcutTargetArg::Both => ShortcutTarget::Both,
        }
    }
}

#[derive(Subcommand)]
enum Commands {
    /// Check host prerequisites (QEMU, WHPX, ADB, aapt2).
    Doctor,
    /// Write a default VM profile JSON file.
    InitProfile {
        #[arg(short, long, default_value = "data/profiles/default/profile.json")]
        out: PathBuf,
    },
    /// Boot the headless Android VM via QEMU + WHPX and wait for ADB.
    Boot {
        #[arg(short, long, default_value = "data/profiles/default/profile.json")]
        profile: PathBuf,
        /// Disable WHPX and fall back to TCG software emulation.
        #[arg(long)]
        no_whpx: bool,
    },
    /// Query running VM status over QMP.
    Status {
        #[arg(long, default_value_t = 4444)]
        qmp_port: u16,
    },
    /// Gracefully stop the running VM over QMP.
    Stop {
        #[arg(long, default_value_t = 4444)]
        qmp_port: u16,
    },
    /// Connect host ADB to the VM's forwarded ADB port.
    AdbConnect {
        #[arg(long, default_value_t = 15555)]
        adb_port: u16,
    },
    /// Start the local TCP JSON IPC server for the Tether Launcher.
    Serve {
        #[arg(long, default_value_t = DEFAULT_IPC_PORT)]
        port: u16,
        #[arg(short, long, default_value = "data/profiles/default/profile.json")]
        profile: PathBuf,
    },
    /// Sideload an .apk or .xapk package into the running VM.
    Install {
        path: PathBuf,
        #[arg(long, default_value_t = 15555)]
        adb_port: u16,
    },
    /// Inspect an .apk or .xapk manifest, permissions, and ABIs.
    Inspect { path: PathBuf },
    /// List installed Android packages in the running VM.
    ListApps {
        #[arg(long, default_value_t = 15555)]
        adb_port: u16,
        #[arg(long)]
        include_system: bool,
    },
    /// Save a live VM + disk snapshot via QEMU QMP.
    SaveSnapshot {
        name: String,
        #[arg(long, default_value_t = 4444)]
        qmp_port: u16,
    },
    /// Restore a live VM + disk snapshot via QEMU QMP.
    LoadSnapshot {
        name: String,
        #[arg(long, default_value_t = 4444)]
        qmp_port: u16,
    },
    /// Create a Windows Desktop / Start Menu .lnk shortcut for an Android app.
    CreateShortcut {
        package: String,
        name: String,
        #[arg(long, value_enum, default_value_t = ShortcutTargetArg::Both)]
        target: ShortcutTargetArg,
        #[arg(long)]
        profile: Option<String>,
    },
    /// Register .apk file association in HKCU so double-clicking installs via tetherd.
    RegisterApk,
    /// Stream live Android logcat output.
    Logcat {
        #[arg(long, default_value_t = 15555)]
        adb_port: u16,
        #[arg(long)]
        filter: Option<String>,
    },
    /// Launch an Android app in a standalone native Win32 D3D11 window.
    Launch {
        package: String,
        #[arg(long, default_value_t = 15555)]
        adb_port: u16,
        #[arg(long, default_value_t = 480)]
        width: u32,
        #[arg(long, default_value_t = 854)]
        height: u32,
        #[arg(long, default_value_t = 240)]
        dpi: u32,
        #[arg(long, default_value = "guest-agent/build/tether-guest-agent.jar")]
        agent_dex: PathBuf,
        #[arg(long)]
        profile: Option<String>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "tetherd=info,tether_adb=info,tether_compositor=info".into()),
        )
        .init();

    let cli = Cli::parse();

    match cli.command {
        Commands::Doctor => {
            println!("=== Tether Host Doctor ===");
            match qemu::discover_qemu() {
                Ok(p) => println!("[OK] QEMU: {}", p.display()),
                Err(e) => println!("[MISSING] QEMU: {e}"),
            }
            match AdbClient::discover() {
                Ok(c) => println!("[OK] ADB: {}", c.binary().display()),
                Err(e) => println!("[MISSING] ADB: {e}"),
            }
            match tether_adb::discover_aapt2() {
                Some(p) => println!("[OK] aapt2: {}", p.display()),
                None => println!("[MISSING] aapt2: not found in Android SDK build-tools"),
            }
        }
        Commands::InitProfile { out } => {
            if let Some(parent) = out.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let profile = VmProfile::default();
            let json = serde_json::to_string_pretty(&profile)?;
            tokio::fs::write(&out, json).await?;
            println!("Wrote default profile to {}", out.display());
        }
        Commands::Boot { profile, no_whpx } => {
            let raw = tokio::fs::read_to_string(&profile)
                .await
                .with_context(|| format!("Failed to read profile {}", profile.display()))?;
            let vm: VmProfile = serde_json::from_str(&raw)?;
            if !vm.disk_image.exists() {
                anyhow::bail!(
                    "Disk image not found at {}. Run scripts/fetch-android-image.ps1 first.",
                    vm.disk_image.display()
                );
            }
            let qemu_bin = qemu::discover_qemu()?;
            let mut child = qemu::spawn_qemu(&qemu_bin, &vm, !no_whpx)?;
            info!(
                qmp_port = vm.qmp_port,
                adb_port = vm.adb_port,
                "VM spawned; waiting for Ctrl+C or VM exit"
            );

            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            let qmp_addr = format!("127.0.0.1:{}", vm.qmp_port);
            match qmp::QmpClient::connect(&qmp_addr).await {
                Ok(mut client) => {
                    let st = client.query_status().await?;
                    info!(?st, "QMP connected");
                }
                Err(e) => {
                    tracing::warn!("QMP not yet ready: {e}");
                }
            }

            if vm.headless {
                let serial_port = vm.qmp_port + 1;
                tokio::spawn(async move {
                    if let Err(e) = enable_guest_adb_over_serial(serial_port).await {
                        tracing::warn!("Serial ADB bootstrapper ended: {e}");
                    }
                });
            }

            let status = child.wait().await?;
            info!(?status, "QEMU exited");
        }
        Commands::Status { qmp_port } => {
            let mut client = qmp::QmpClient::connect(&format!("127.0.0.1:{qmp_port}")).await?;
            let st = client.query_status().await?;
            println!("{}", serde_json::to_string_pretty(&st)?);
        }
        Commands::Stop { qmp_port } => {
            let mut client = qmp::QmpClient::connect(&format!("127.0.0.1:{qmp_port}")).await?;
            client.quit().await?;
            println!("Sent QMP quit command.");
        }
        Commands::AdbConnect { adb_port } => {
            let adb = AdbClient::discover()?;
            let out = adb.connect(&format!("127.0.0.1:{adb_port}")).await?;
            println!("{out}");
            let devices = adb.devices().await?;
            println!("{devices}");
        }
        Commands::Serve { port, profile } => {
            ipc::serve(port, profile).await?;
        }
        Commands::Install { path, adb_port } => {
            let adb = AdbClient::discover()?;
            let serial = format!("127.0.0.1:{adb_port}");
            if !adb.is_connected(&serial).await {
                let _ = adb.connect(&serial).await;
            }
            let out = adb.install_apk(&serial, &path).await?;
            println!("{out}");
        }
        Commands::Inspect { path } => {
            let meta = tether_adb::inspect_apk(&path).await?;
            println!("{}", serde_json::to_string_pretty(&meta)?);
        }
        Commands::ListApps {
            adb_port,
            include_system,
        } => {
            let adb = AdbClient::discover()?;
            let serial = format!("127.0.0.1:{adb_port}");
            if !adb.is_connected(&serial).await {
                let _ = adb.connect(&serial).await;
            }
            let apps = adb.list_packages(&serial, include_system).await?;
            println!("{}", serde_json::to_string_pretty(&apps)?);
        }
        Commands::SaveSnapshot { name, qmp_port } => {
            let mut client = qmp::QmpClient::connect(&format!("127.0.0.1:{qmp_port}")).await?;
            let out = client.save_vm(&name).await?;
            println!("Saved snapshot '{name}'. {out}");
        }
        Commands::LoadSnapshot { name, qmp_port } => {
            let mut client = qmp::QmpClient::connect(&format!("127.0.0.1:{qmp_port}")).await?;
            let out = client.load_vm(&name).await?;
            println!("Loaded snapshot '{name}'. {out}");
        }
        Commands::CreateShortcut {
            package,
            name,
            target,
            profile,
        } => {
            let paths =
                shortcut::create_shortcut(&package, &name, target.into(), profile.as_deref())
                    .await?;
            for p in paths {
                println!("Created shortcut: {}", p.display());
            }
        }
        Commands::RegisterApk => {
            shortcut::register_apk_association().await?;
            println!("Registered .apk file association in HKCU.");
        }
        Commands::Logcat { adb_port, filter } => {
            let adb = AdbClient::discover()?;
            let serial = format!("127.0.0.1:{adb_port}");
            if !adb.is_connected(&serial).await {
                let _ = adb.connect(&serial).await;
            }
            let mut stream = adb.stream_logcat(&serial, filter.as_deref()).await?;
            while let Some(line) = stream.next_line().await? {
                println!("{line}");
            }
        }
        Commands::Launch {
            package,
            adb_port,
            width,
            height,
            dpi,
            agent_dex,
            profile: _,
        } => {
            launch::run_launch(launch::LaunchConfig {
                package: &package,
                adb_port,
                width,
                height,
                dpi,
                agent_dex: &agent_dex,
            })
            .await?;
        }
    }

    Ok(())
}

pub async fn enable_guest_adb_over_serial(serial_port: u16) -> Result<()> {
    let mut stream = TcpStream::connect(format!("127.0.0.1:{serial_port}")).await?;
    let mut buf = [0u8; 4096];
    let mut acc = String::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);

    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(std::time::Duration::from_secs(5), stream.read(&mut buf)).await
        {
            Ok(Ok(0)) => break,
            Ok(Ok(n)) => {
                acc.push_str(&String::from_utf8_lossy(&buf[..n]));
                if acc.contains("console:/ #") || acc.contains(":/ #") {
                    info!("Guest root console detected; waiting for netd and configuring wifi_eth IPv4 + adbd:5555");
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    let mut cmds = vec![
                        "while [ \"$(getprop init.svc.netd)\" != \"running\" ]; do sleep 1; done"
                            .to_string(),
                        "sleep 2".to_string(),
                        "ip rule del from all lookup main 2>/dev/null; ip rule add from all lookup main pref 100"
                            .to_string(),
                        "for iface in eth0 wifi_eth; do ifconfig $iface 10.0.2.15 netmask 255.255.255.0 up 2>/dev/null; done"
                            .to_string(),
                        "ip route add default via 10.0.2.2 2>/dev/null".to_string(),
                        "setprop service.adb.tcp.port 5555".to_string(),
                    ];
                    if let Some(pub_key) = read_host_adb_pubkey() {
                        cmds.push("mkdir -p /data/misc/adb && : > /data/misc/adb/adb_keys".to_string());
                        for chunk in pub_key.as_bytes().chunks(80) {
                            let s = String::from_utf8_lossy(chunk).replace('\'', "'\\''");
                            cmds.push(format!("printf '%s' '{s}' >> /data/misc/adb/adb_keys"));
                        }
                        cmds.push("printf '\\n' >> /data/misc/adb/adb_keys".to_string());
                        cmds.push(
                            "chmod 0644 /data/misc/adb/adb_keys && chown system:shell /data/misc/adb/adb_keys"
                                .to_string(),
                        );
                    }
                    cmds.push("stop adbd".to_string());
                    cmds.push("start adbd".to_string());
                    for c in cmds {
                        stream.write_all(c.as_bytes()).await?;
                        stream.write_all(b"\n").await?;
                        stream.flush().await?;
                        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    info!("Guest network and adbd:5555 ready; run `tetherd adb-connect`");
                    break;
                }
                if acc.len() > 16384 {
                    let tail = acc.split_off(acc.len() - 4096);
                    acc = tail;
                }
            }
            Ok(Err(e)) => return Err(e.into()),
            Err(_) => {
                let _ = stream.write_all(b"\n").await;
            }
        }
    }
    Ok(())
}

fn read_host_adb_pubkey() -> Option<String> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let path = PathBuf::from(home).join(".android").join("adbkey.pub");
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

use crate::launch::AppSession;
use crate::{enable_guest_adb_over_serial, qemu, qmp, shortcut};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tether_adb::AdbClient;
use tether_common::{DaemonRequest, DaemonResponse, VmProfile};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Child;
use tokio::sync::Mutex;
use tracing::{info, warn};

fn resolve_agent_jar() -> PathBuf {
    let dev_path = PathBuf::from("guest-agent/build/tether-guest-agent.jar");
    if dev_path.exists() {
        return dev_path;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let next_to_exe = dir.join("tether-guest-agent.jar");
            if next_to_exe.exists() {
                return next_to_exe;
            }
            let in_resources = dir.join("resources/tether-guest-agent.jar");
            if in_resources.exists() {
                return in_resources;
            }
        }
    }
    dev_path
}

struct DaemonState {
    default_profile_path: PathBuf,
    vm_child: Option<Child>,
    active_windows: Arc<AtomicUsize>,
    app_session: Arc<Mutex<Option<AppSession>>>,
}

pub async fn serve(port: u16, default_profile_path: PathBuf) -> Result<()> {
    let addr = format!("127.0.0.1:{port}");
    let listener = TcpListener::bind(&addr)
        .await
        .with_context(|| format!("Failed to bind IPC server on {addr}"))?;
    info!(%addr, "tetherd IPC server listening");

    let state = Arc::new(Mutex::new(DaemonState {
        default_profile_path,
        vm_child: None,
        active_windows: Arc::new(AtomicUsize::new(0)),
        app_session: Arc::new(Mutex::new(None)),
    }));

    loop {
        let (stream, peer) = listener.accept().await?;
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream, state).await {
                warn!(%peer, error = %e, "IPC client disconnected with error");
            }
        });
    }
}

async fn handle_client(stream: TcpStream, state: Arc<Mutex<DaemonState>>) -> Result<()> {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req: DaemonRequest = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(e) => {
                send_response(
                    &mut write_half,
                    &DaemonResponse::Error {
                        message: format!("Invalid request JSON: {e}"),
                    },
                )
                .await?;
                continue;
            }
        };

        // StreamLogcat is a streaming response until client disconnects or `lines` limit is reached.
        if let DaemonRequest::StreamLogcat {
            profile,
            filter,
            lines,
        } = req
        {
            if let Err(e) = handle_stream_logcat(
                &mut write_half,
                &state,
                profile.as_deref(),
                filter.as_deref(),
                lines,
            )
            .await
            {
                let _ = send_response(
                    &mut write_half,
                    &DaemonResponse::Error {
                        message: e.to_string(),
                    },
                )
                .await;
            }
            continue;
        }

        let resp = match dispatch_request(req, &state).await {
            Ok(r) => r,
            Err(e) => DaemonResponse::Error {
                message: e.to_string(),
            },
        };
        send_response(&mut write_half, &resp).await?;
    }

    Ok(())
}

async fn send_response(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    resp: &DaemonResponse,
) -> Result<()> {
    let mut json = serde_json::to_string(resp)?;
    json.push('\n');
    writer.write_all(json.as_bytes()).await?;
    writer.flush().await?;
    Ok(())
}

async fn resolve_profile(profile_arg: Option<&str>, state: &Arc<Mutex<DaemonState>>) -> Result<VmProfile> {
    let default_path = {
        let guard = state.lock().await;
        guard.default_profile_path.clone()
    };

    let candidate = match profile_arg {
        None => default_path,
        Some(p) => {
            let direct = PathBuf::from(p);
            if direct.exists() {
                direct
            } else {
                PathBuf::from(format!("data/profiles/{p}/profile.json"))
            }
        }
    };

    if candidate.exists() {
        let raw = tokio::fs::read_to_string(&candidate)
            .await
            .with_context(|| format!("Failed to read profile {}", candidate.display()))?;
        let vm: VmProfile = serde_json::from_str(&raw)?;
        Ok(vm)
    } else if profile_arg.is_none() || profile_arg == Some("default") {
        Ok(VmProfile::default())
    } else {
        anyhow::bail!("Profile not found: {}", candidate.display())
    }
}

async fn handle_stream_logcat(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    state: &Arc<Mutex<DaemonState>>,
    profile: Option<&str>,
    filter: Option<&str>,
    max_lines: Option<u32>,
) -> Result<()> {
    let vm = resolve_profile(profile, state).await?;
    let adb = AdbClient::discover()?;
    let serial = format!("127.0.0.1:{}", vm.adb_port);
    if !adb.is_connected(&serial).await {
        let _ = adb.connect(&serial).await;
    }
    let mut stream = adb.stream_logcat(&serial, filter).await?;
    let mut count = 0u32;

    while let Some(line) = stream.next_line().await? {
        send_response(writer, &DaemonResponse::LogcatLine { line }).await?;
        count += 1;
        if let Some(limit) = max_lines {
            if count >= limit {
                break;
            }
        }
    }
    Ok(())
}

async fn dispatch_request(
    req: DaemonRequest,
    state: &Arc<Mutex<DaemonState>>,
) -> Result<DaemonResponse> {
    match req {
        DaemonRequest::Status => {
            let vm = resolve_profile(None, state).await?;
            let qmp_ok = qmp::QmpClient::connect(&format!("127.0.0.1:{}", vm.qmp_port))
                .await
                .is_ok();
            let adb_ok = match AdbClient::discover() {
                Ok(adb) => adb.is_android_ready(&format!("127.0.0.1:{}", vm.adb_port)).await,
                Err(_) => false,
            };
            let active_windows = {
                let guard = state.lock().await;
                guard.active_windows.load(Ordering::SeqCst)
            };
            Ok(DaemonResponse::Status {
                running: qmp_ok,
                adb_connected: adb_ok,
                active_windows,
            })
        }
        DaemonRequest::BootVm { profile, no_whpx } => {
            let vm = resolve_profile(Some(&profile), state).await?;
            if !vm.disk_image.exists() {
                anyhow::bail!("Disk image not found at {}", vm.disk_image.display());
            }
            {
                let mut guard = state.lock().await;
                if let Some(child) = guard.vm_child.as_mut() {
                    if child.try_wait()?.is_none() {
                        return Ok(DaemonResponse::Ok {
                            message: format!("VM '{}' is already running", vm.name),
                        });
                    }
                }
                let qemu_bin = qemu::discover_qemu()?;
                let child = qemu::spawn_qemu(&qemu_bin, &vm, !no_whpx)?;
                guard.vm_child = Some(child);
            }

            let adb_port = vm.adb_port;
            let serial_port = vm.qmp_port + 1;
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                if let Err(e) = enable_guest_adb_over_serial(serial_port).await {
                    warn!("Serial ADB bootstrapper ended: {e}");
                }
                if let Ok(adb) = AdbClient::discover() {
                    let serial = format!("127.0.0.1:{adb_port}");
                    let _ = adb.wait_until_android_ready(&serial, 60).await;
                    info!(%serial, "Auto-connected ADB and verified Android is ready");
                }
            });

            Ok(DaemonResponse::Ok {
                message: format!("Booted VM '{}' (QMP {}, ADB {})", vm.name, vm.qmp_port, vm.adb_port),
            })
        }
        DaemonRequest::ShutdownVm { profile } => {
            let vm = resolve_profile(Some(&profile), state).await?;
            let session_arc = {
                let guard = state.lock().await;
                Arc::clone(&guard.app_session)
            };
            if let Some(session) = session_arc.lock().await.take() {
                session.shutdown().await;
            }
            let mut client = qmp::QmpClient::connect(&format!("127.0.0.1:{}", vm.qmp_port)).await?;
            client.quit().await?;
            let mut guard = state.lock().await;
            guard.vm_child = None;
            Ok(DaemonResponse::Ok {
                message: format!("Sent QMP quit to VM '{}'", vm.name),
            })
        }
        DaemonRequest::LaunchApp {
            profile,
            package,
            width,
            height,
            dpi,
        } => {
            let vm = resolve_profile(Some(&profile), state).await?;
            let serial = format!("127.0.0.1:{}", vm.adb_port);
            if !vm.headless {
                let adb = AdbClient::discover()?;
                if !adb.is_connected(&serial).await {
                    let _ = adb.connect(&serial).await;
                }
                adb.wait_until_android_ready(&serial, 60).await?;
                let _ = adb
                    .shell(
                        &serial,
                        &[
                            "monkey",
                            "-p",
                            &package,
                            "-c",
                            "android.intent.category.LAUNCHER",
                            "1",
                        ],
                    )
                    .await?;
                return Ok(DaemonResponse::Ok {
                    message: format!("Launched {package} on QEMU Display #0"),
                });
            }
            let (session_arc, active_windows) = {
                let guard = state.lock().await;
                (
                    Arc::clone(&guard.app_session),
                    Arc::clone(&guard.active_windows),
                )
            };

            let mut session_guard = session_arc.lock().await;
            let needs_new = match session_guard.as_ref() {
                Some(s) => !s.is_alive() || s.serial() != serial,
                None => true,
            };
            if needs_new {
                if let Some(old) = session_guard.take() {
                    old.shutdown().await;
                }
                let adb = AdbClient::discover()?;
                let agent_jar = resolve_agent_jar();
                let new_session = AppSession::start(
                    adb,
                    serial,
                    &agent_jar,
                    active_windows,
                )
                .await?;
                *session_guard = Some(new_session);
            }

            let session = session_guard
                .as_ref()
                .expect("session initialized");
            let _ = session.set_fps(vm.fps_limit).await;
            let display_id = session
                .launch_app(
                    &package,
                    width.unwrap_or(480),
                    height.unwrap_or(854),
                    dpi.unwrap_or(240),
                )
                .await?;

            Ok(DaemonResponse::Ok {
                message: format!("Launched {package} (display {display_id})"),
            })
        }
        DaemonRequest::InstallApk { profile, path } => {
            let vm = resolve_profile(profile.as_deref(), state).await?;
            let adb = AdbClient::discover()?;
            let serial = format!("127.0.0.1:{}", vm.adb_port);
            if !adb.is_connected(&serial).await {
                let _ = adb.connect(&serial).await;
            }
            let out = adb.install_apk(&serial, Path::new(&path)).await?;
            Ok(DaemonResponse::Ok {
                message: if out.is_empty() {
                    format!("Installed {path}")
                } else {
                    out
                },
            })
        }
        DaemonRequest::UninstallApp { profile, package } => {
            let vm = resolve_profile(profile.as_deref(), state).await?;
            let adb = AdbClient::discover()?;
            let serial = format!("127.0.0.1:{}", vm.adb_port);
            if !adb.is_connected(&serial).await {
                let _ = adb.connect(&serial).await;
            }
            let out = adb.uninstall_package(&serial, &package).await?;
            Ok(DaemonResponse::Ok {
                message: if out.is_empty() {
                    format!("Uninstalled {package}")
                } else {
                    out
                },
            })
        }
        DaemonRequest::InspectApk { path } => {
            let meta = tether_adb::inspect_apk(Path::new(&path)).await?;
            Ok(DaemonResponse::ApkInfo(meta))
        }
        DaemonRequest::ListApps {
            profile,
            include_system,
        } => {
            let vm = resolve_profile(profile.as_deref(), state).await?;
            let adb = AdbClient::discover()?;
            let serial = format!("127.0.0.1:{}", vm.adb_port);
            if !adb.is_connected(&serial).await {
                let _ = adb.connect(&serial).await;
            }
            let agent_jar = resolve_agent_jar();
            let packages = match crate::launch::list_apps_with_labels(
                &adb,
                &serial,
                &agent_jar,
                include_system,
            )
            .await
            {
                Ok(list) if !list.is_empty() => list,
                _ => adb.list_packages(&serial, include_system).await?,
            };
            Ok(DaemonResponse::Apps { packages })
        }
        DaemonRequest::SaveSnapshot { profile, name } => {
            let vm = resolve_profile(profile.as_deref(), state).await?;
            let mut client = qmp::QmpClient::connect(&format!("127.0.0.1:{}", vm.qmp_port)).await?;
            let msg = client.save_vm(&name).await?;
            Ok(DaemonResponse::Ok {
                message: if msg.is_empty() {
                    format!("Saved snapshot '{name}'")
                } else {
                    msg
                },
            })
        }
        DaemonRequest::LoadSnapshot { profile, name } => {
            let vm = resolve_profile(profile.as_deref(), state).await?;
            let mut client = qmp::QmpClient::connect(&format!("127.0.0.1:{}", vm.qmp_port)).await?;
            let msg = client.load_vm(&name).await?;
            Ok(DaemonResponse::Ok {
                message: if msg.is_empty() {
                    format!("Loaded snapshot '{name}'")
                } else {
                    msg
                },
            })
        }
        DaemonRequest::CreateShortcut {
            package,
            name,
            target,
            profile,
        } => {
            let paths =
                shortcut::create_shortcut(&package, &name, target, profile.as_deref()).await?;
            let joined = paths
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            Ok(DaemonResponse::Ok {
                message: format!("Created shortcut(s): {joined}"),
            })
        }
        DaemonRequest::StreamLogcat { .. } => unreachable!("handled in handle_client"),
    }
}

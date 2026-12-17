use anyhow::{Context, Result};
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use tether_adb::AdbClient;
use tether_common::DEFAULT_GUEST_AGENT_PORT;
use tether_compositor::{
    Compositor, CompositorEvent, KeyAction, MouseButton, NavAction, RgbaFrame, TouchAction,
    WindowSurfaceSpec,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

const GUEST_AGENT_FRAME_PORT: u16 = DEFAULT_GUEST_AGENT_PORT + 1;
const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;

pub struct LaunchConfig<'a> {
    pub package: &'a str,
    pub adb_port: u16,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub agent_dex: &'a Path,
}

/// Shared multi-window session managing one `guest-agent` process, one `adb forward` pair
/// (`:16666` control + `:16667` frames), and one `Compositor` instance across multiple apps.
pub struct AppSession {
    serial: String,
    adb: AdbClient,
    compositor: Arc<Compositor>,
    ctrl_writer: Arc<Mutex<tokio::net::tcp::OwnedWriteHalf>>,
    next_display_id: AtomicU32,
    active_displays: Arc<Mutex<HashSet<u32>>>,
    active_windows_count: Arc<AtomicUsize>,
    frame_task: JoinHandle<()>,
    event_task: JoinHandle<()>,
}

impl AppSession {
    pub fn serial(&self) -> &str {
        &self.serial
    }

    pub fn is_alive(&self) -> bool {
        !self.event_task.is_finished()
    }

    pub async fn active_window_count(&self) -> usize {
        self.active_displays.lock().await.len()
    }

    /// Start a shared guest-agent + compositor session for `serial`.
    pub async fn start(
        adb: AdbClient,
        serial: String,
        agent_jar: &Path,
        active_windows_count: Arc<AtomicUsize>,
    ) -> Result<Self> {
        adb.wait_until_android_ready(&serial, 60).await?;

        let ctrl_fwd = format!("tcp:{DEFAULT_GUEST_AGENT_PORT}");
        adb.forward(&serial, &ctrl_fwd, &ctrl_fwd).await?;
        let frame_fwd = format!("tcp:{GUEST_AGENT_FRAME_PORT}");
        let _ = adb.forward(&serial, &frame_fwd, &frame_fwd).await;

        // Ensure a fresh guest-agent so hostDisplayId starts at 1 in sync with next_display_id.
        let _ = adb
            .shell(&serial, &["pkill", "-f", "com.tether.guestagent.Main"])
            .await;

        if agent_jar.exists() {
            let remote = "/data/local/tmp/tether-guest-agent.jar";
            adb.push(&serial, agent_jar, remote).await?;
            info!(remote, "Pushed guest-agent binary");
        }

        spawn_guest_agent(&adb, &serial);
        let stream = connect_control_with_retry(DEFAULT_GUEST_AGENT_PORT, 30).await?;
        let (read_half, write_half) = stream.into_split();

        let mut compositor = Compositor::new()?;
        let mut event_rx = compositor
            .take_event_receiver()
            .context("Failed to acquire Compositor event receiver")?;

        let compositor = Arc::new(compositor);
        let comp_for_frames = Arc::clone(&compositor);
        let ctrl_writer = Arc::new(Mutex::new(write_half));
        let active_displays = Arc::new(Mutex::new(HashSet::new()));

        let frame_task = tokio::spawn(async move {
            let mut connected = false;
            for _ in 0..15 {
                if let Ok(frame_stream) =
                    TcpStream::connect(format!("127.0.0.1:{GUEST_AGENT_FRAME_PORT}")).await
                {
                    match read_frame_loop(frame_stream, Arc::clone(&comp_for_frames)).await {
                        Ok(true) => {
                            connected = true;
                            break;
                        }
                        Ok(false) | Err(_) => {
                            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                        }
                    }
                } else {
                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                }
            }
            if !connected {
                if let Err(e) = read_frame_loop(read_half, comp_for_frames).await {
                    debug!(error = %e, "Control/frame stream ended");
                }
            }
        });

        let writer_for_events = Arc::clone(&ctrl_writer);
        let displays_for_events = Arc::clone(&active_displays);
        let count_for_events = Arc::clone(&active_windows_count);
        let adb_for_events = adb.clone();
        let serial_for_events = serial.clone();

        let event_task = tokio::spawn(async move {
            let mut focused_display_id: u32 = 1;
            while let Some(ev) = event_rx.recv().await {
                match ev {
                    CompositorEvent::WindowFocused {
                        display_id,
                        focused: true,
                    } => {
                        focused_display_id = display_id;
                    }
                    CompositorEvent::ClipboardText { text, .. } => {
                        let clean = text.replace(['\r', '\n'], " ");
                        let mut w = writer_for_events.lock().await;
                        let _ = w
                            .write_all(format!("CLIPBOARD_SET {clean}\n").as_bytes())
                            .await;
                        let _ = w.flush().await;
                    }
                    CompositorEvent::FilesDropped { paths, .. } => {
                        let adb_drop = adb_for_events.clone();
                        let ser_drop = serial_for_events.clone();
                        tokio::spawn(async move {
                            for p in paths {
                                let path = std::path::PathBuf::from(&p);
                                let ext = path
                                    .extension()
                                    .and_then(|e| e.to_str())
                                    .unwrap_or("")
                                    .to_ascii_lowercase();
                                if ext == "apk" || ext == "xapk" {
                                    match adb_drop.install_apk(&ser_drop, &path).await {
                                        Ok(msg) => info!(path = %p, %msg, "Installed dropped APK"),
                                        Err(e) => warn!(path = %p, error = %e, "Dropped APK install failed"),
                                    }
                                } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                                    let remote = format!("/sdcard/Download/{name}");
                                    match adb_drop.push(&ser_drop, &path, &remote).await {
                                        Ok(_) => info!(path = %p, %remote, "Transferred dropped file to Android"),
                                        Err(e) => warn!(path = %p, error = %e, "Dropped file transfer failed"),
                                    }
                                }
                            }
                        });
                    }
                    CompositorEvent::WindowClosed { display_id: did } => {
                        {
                            let mut w = writer_for_events.lock().await;
                            let _ = w.write_all(format!("CLOSE {did}\n").as_bytes()).await;
                            let _ = w.flush().await;
                        }
                        let mut set = displays_for_events.lock().await;
                        set.remove(&did);
                        count_for_events.store(set.len(), Ordering::SeqCst);
                        info!(display_id = did, remaining = set.len(), "Closed app window");
                    }
                    other => {
                        if let Some(cmd) = format_input_command(&other, focused_display_id) {
                            let mut w = writer_for_events.lock().await;
                            if let Err(e) = w.write_all(cmd.as_bytes()).await {
                                warn!(error = %e, "Failed writing event to guest-agent");
                                break;
                            }
                        }
                    }
                }
            }
        });

        Ok(Self {
            serial,
            adb,
            compositor,
            ctrl_writer,
            next_display_id: AtomicU32::new(1),
            active_displays,
            active_windows_count,
            frame_task,
            event_task,
        })
    }

    /// Update the guest-agent FPS limiter (`0` = unlimited).
    pub async fn set_fps(&self, fps: u32) -> Result<()> {
        let cmd = format!("SET_FPS {fps}\n");
        let mut w = self.ctrl_writer.lock().await;
        w.write_all(cmd.as_bytes()).await?;
        w.flush().await?;
        Ok(())
    }

    /// Launch an Android package on a new virtual display and open its native compositor window.
    pub async fn launch_app(
        &self,
        package: &str,
        width: u32,
        height: u32,
        dpi: u32,
    ) -> Result<u32> {
        let display_id = self.next_display_id.fetch_add(1, Ordering::SeqCst);
        let launch_cmd = format!("LAUNCH {package} {width} {height} {dpi}\n");
        {
            let mut w = self.ctrl_writer.lock().await;
            w.write_all(launch_cmd.as_bytes()).await?;
            w.flush().await?;
        }
        info!(%package, display_id, width, height, dpi, "Sent LAUNCH to guest-agent");

        let mut spec = WindowSurfaceSpec::new(display_id, package, width, height);
        spec.dpi = dpi;
        self.compositor.open_window(&spec)?;

        let mut set = self.active_displays.lock().await;
        set.insert(display_id);
        self.active_windows_count.store(set.len(), Ordering::SeqCst);

        // Detect FLAG_SECURE on the launched app window and surface a clear notice in the title.
        let adb_check = self.adb.clone();
        let serial_check = self.serial.clone();
        let pkg_check = package.to_string();
        let comp_check = Arc::clone(&self.compositor);
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(4)).await;
            if let Ok(out) = adb_check
                .shell(&serial_check, &["dumpsys", "window", "windows"])
                .await
            {
                let mut in_pkg_window = false;
                for line in out.lines() {
                    if line.contains("Window #") {
                        in_pkg_window = line.contains(&pkg_check);
                    } else if in_pkg_window && line.contains("fl=") && line.contains("SECURE") {
                        warn!(
                            package = %pkg_check,
                            display_id,
                            "App sets FLAG_SECURE; VirtualDisplay output is blacked out by Android"
                        );
                        let _ = comp_check.set_window_title(
                            display_id,
                            format!(
                                "Tether — {pkg_check} [FLAG_SECURE: Uncheck Headless in VM & Settings for Display #0]"
                            ),
                        );
                        break;
                    }
                }
            }
        });

        Ok(display_id)
    }

    /// Cleanly stop background tasks and remove ADB port forwards.
    pub async fn shutdown(self) {
        self.frame_task.abort();
        self.event_task.abort();
        self.active_windows_count.store(0, Ordering::SeqCst);
        let ctrl_fwd = format!("tcp:{DEFAULT_GUEST_AGENT_PORT}");
        let frame_fwd = format!("tcp:{GUEST_AGENT_FRAME_PORT}");
        let _ = self.adb.forward_remove(&self.serial, &ctrl_fwd).await;
        let _ = self.adb.forward_remove(&self.serial, &frame_fwd).await;
    }
}

/// Standalone CLI `tetherd launch <pkg>`: starts an `AppSession`, launches one app,
/// and waits until its window closes.
pub async fn run_launch(cfg: LaunchConfig<'_>) -> Result<()> {
    let adb = AdbClient::discover()?;
    let serial = format!("127.0.0.1:{}", cfg.adb_port);
    let count = Arc::new(AtomicUsize::new(0));
    let session = AppSession::start(adb, serial, cfg.agent_dex, count).await?;
    session
        .launch_app(cfg.package, cfg.width, cfg.height, cfg.dpi)
        .await?;

    while session.is_alive() && session.active_window_count().await > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }

    session.shutdown().await;
    Ok(())
}

fn spawn_guest_agent(adb: &AdbClient, serial: &str) {
    let adb_bin = adb.binary().clone();
    let serial = serial.to_string();
    tokio::spawn(async move {
        let status = tokio::process::Command::new(&adb_bin)
            .args([
                "-s",
                &serial,
                "shell",
                "CLASSPATH=/data/local/tmp/tether-guest-agent.jar app_process /data/local/tmp com.tether.guestagent.Main",
            ])
            .status()
            .await;
        debug!(?status, "guest-agent app_process exited");
    });
}

/// Query launchable apps with human-readable labels via `guest-agent` `LIST_APPS`.
pub async fn list_apps_with_labels(
    adb: &AdbClient,
    serial: &str,
    agent_jar: &Path,
    include_system: bool,
) -> Result<Vec<tether_common::AppEntry>> {
    adb.wait_until_android_ready(serial, 30).await?;
    let ctrl_fwd = format!("tcp:{DEFAULT_GUEST_AGENT_PORT}");
    adb.forward(serial, &ctrl_fwd, &ctrl_fwd).await?;

    let mut stream = match connect_control_with_retry(DEFAULT_GUEST_AGENT_PORT, 3).await {
        Ok(s) => s,
        Err(_) => {
            if agent_jar.exists() {
                let _ = adb
                    .push(serial, agent_jar, "/data/local/tmp/tether-guest-agent.jar")
                    .await;
            }
            spawn_guest_agent(adb, serial);
            connect_control_with_retry(DEFAULT_GUEST_AGENT_PORT, 20).await?
        }
    };

    let mode = if include_system { "all" } else { "third_party" };
    stream
        .write_all(format!("LIST_APPS {mode}\n").as_bytes())
        .await?;
    stream.flush().await?;

    let mut reader = tokio::io::BufReader::new(stream);
    let mut line = String::new();
    let mut apps = Vec::new();
    loop {
        line.clear();
        let n = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            tokio::io::AsyncBufReadExt::read_line(&mut reader, &mut line),
        )
        .await
        .context("Timed out waiting for LIST_APPS response")??;
        if n == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed == "END_APPS" {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("APP\t") {
            let mut parts = rest.splitn(3, '\t');
            let pkg = parts.next().unwrap_or("").trim();
            let label = parts.next().unwrap_or(pkg).trim();
            let icon_b64 = parts.next().unwrap_or("").trim();
            let icon = if icon_b64.is_empty() {
                None
            } else {
                Some(format!("data:image/png;base64,{icon_b64}"))
            };
            if !pkg.is_empty() {
                apps.push(tether_common::AppEntry {
                    package_name: pkg.to_string(),
                    label: Some(if label.is_empty() {
                        pkg.to_string()
                    } else {
                        label.to_string()
                    }),
                    icon,
                });
            }
        }
    }
    apps.sort_by(|a, b| {
        let la = a.label.as_deref().unwrap_or(&a.package_name);
        let lb = b.label.as_deref().unwrap_or(&b.package_name);
        la.to_ascii_lowercase().cmp(&lb.to_ascii_lowercase())
    });
    Ok(apps)
}

async fn connect_control_with_retry(port: u16, attempts: u32) -> Result<TcpStream> {
    let addr = format!("127.0.0.1:{port}");
    let mut last_err = anyhow::anyhow!("Timed out waiting for guest-agent on {addr}");

    for _ in 0..attempts {
        match TcpStream::connect(&addr).await {
            Ok(mut stream) => {
                // Send a harmless empty line and check whether adb forward immediately drops EOF
                // (which happens when guest :16666 is not listening yet).
                if let Err(e) = stream.write_all(b"\n").await {
                    last_err = e.into();
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    continue;
                }
                let _ = stream.flush().await;

                let mut probe = [0u8; 1];
                match tokio::time::timeout(
                    std::time::Duration::from_millis(250),
                    stream.read(&mut probe),
                )
                .await
                {
                    Ok(Ok(0)) => {
                        last_err =
                            anyhow::anyhow!("adb forward closed before guest-agent was ready");
                    }
                    Ok(Err(e)) => {
                        last_err = e.into();
                    }
                    Ok(Ok(_)) | Err(_) => {
                        info!(%addr, "Connected to guest-agent control port");
                        return Ok(stream);
                    }
                }
            }
            Err(e) => {
                last_err = e.into();
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }

    Err(last_err)
}

async fn read_frame_loop<R: AsyncReadExt + Unpin>(
    mut reader: R,
    compositor: Arc<Compositor>,
) -> Result<bool> {
    let mut header = [0u8; 16];
    let mut received_any = false;
    loop {
        match reader.read_exact(&mut header).await {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                return Ok(received_any);
            }
            Err(e) => return Err(e.into()),
        }
        let display_id = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        let width = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);
        let height = u32::from_be_bytes([header[8], header[9], header[10], header[11]]);
        let len = u32::from_be_bytes([header[12], header[13], header[14], header[15]]) as usize;

        if len == 0 || len > MAX_FRAME_BYTES {
            anyhow::bail!("Invalid frame length from guest-agent: {len}");
        }

        let mut data = vec![0u8; len];
        reader.read_exact(&mut data).await?;
        if !received_any {
            info!(
                display_id,
                width, height, "First frame received from guest-agent"
            );
            received_any = true;
        }
        let frame = RgbaFrame::new(display_id, width, height, data)?;
        if let Err(e) = compositor.submit_frame(frame) {
            warn!(error = %e, "Compositor submit_frame failed");
        }
    }
}

/// Format a [`CompositorEvent`] into a guest-agent text command line.
pub fn format_input_command(ev: &CompositorEvent, default_display_id: u32) -> Option<String> {
    match ev {
        CompositorEvent::WindowResized {
            display_id,
            width,
            height,
            dpi,
        } => {
            let scaled_dpi = (*dpi).max(160);
            Some(format!("RESIZE {display_id} {width} {height} {scaled_dpi}\n"))
        }
        CompositorEvent::Navigate { display_id, action } => {
            let nav = match action {
                NavAction::Back => "BACK",
                NavAction::Home => "HOME",
                NavAction::Recents => "RECENTS",
            };
            Some(format!("INPUT {display_id} NAV {nav}\n"))
        }
        CompositorEvent::MouseMove { display_id, x, y } => {
            Some(format!("INPUT {display_id} MOUSE_MOVE {x:.1} {y:.1}\n"))
        }
        CompositorEvent::MouseButton {
            display_id,
            button,
            action,
            x,
            y,
        } => {
            let btn = match button {
                MouseButton::Left => "LEFT",
                MouseButton::Right => "RIGHT",
                MouseButton::Middle => "MIDDLE",
                MouseButton::X1 => "X1",
                MouseButton::X2 => "X2",
            };
            let act = key_action_str(*action);
            Some(format!(
                "INPUT {display_id} MOUSE_BTN {btn} {act} {x:.1} {y:.1}\n"
            ))
        }
        CompositorEvent::MouseWheel {
            display_id,
            delta_x,
            delta_y,
            x,
            y,
        } => Some(format!(
            "INPUT {display_id} SCROLL {delta_x:.2} {delta_y:.2} {x:.1} {y:.1}\n"
        )),
        CompositorEvent::Key {
            display_id,
            vk_code,
            scan_code,
            action,
            repeat,
        } => {
            let act = key_action_str(*action);
            Some(format!(
                "INPUT {display_id} KEY {vk_code} {scan_code} {act} {repeat}\n"
            ))
        }
        CompositorEvent::Touch {
            display_id,
            pointer_id,
            action,
            x,
            y,
        } => {
            let act = match action {
                TouchAction::Down => "DOWN",
                TouchAction::Move => "MOVE",
                TouchAction::Up => "UP",
            };
            Some(format!(
                "INPUT {display_id} TOUCH {pointer_id} {act} {x:.1} {y:.1}\n"
            ))
        }
        CompositorEvent::Gamepad {
            display_id,
            controller_index,
            buttons,
            left_trigger,
            right_trigger,
            thumb_lx,
            thumb_ly,
            thumb_rx,
            thumb_ry,
        } => {
            let did = display_id.unwrap_or(default_display_id);
            Some(format!(
                "INPUT {did} GAMEPAD {controller_index} {buttons} {left_trigger} {right_trigger} {thumb_lx} {thumb_ly} {thumb_rx} {thumb_ry}\n"
            ))
        }
        CompositorEvent::WindowClosed { .. }
        | CompositorEvent::WindowFocused { .. }
        | CompositorEvent::KeymapperToggled { .. }
        | CompositorEvent::FilesDropped { .. }
        | CompositorEvent::ClipboardText { .. } => None,
    }
}

fn key_action_str(action: KeyAction) -> &'static str {
    match action {
        KeyAction::Down => "DOWN",
        KeyAction::Up => "UP",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_resize_and_input_commands() {
        let resize = CompositorEvent::WindowResized {
            display_id: 2,
            width: 1920,
            height: 1080,
            dpi: 320,
        };
        assert_eq!(
            format_input_command(&resize, 1).as_deref(),
            Some("RESIZE 2 1920 1080 320\n")
        );

        let key = CompositorEvent::Key {
            display_id: 1,
            vk_code: 65,
            scan_code: 30,
            action: KeyAction::Down,
            repeat: false,
        };
        assert_eq!(
            format_input_command(&key, 1).as_deref(),
            Some("INPUT 1 KEY 65 30 DOWN false\n")
        );
    }
}

//! Win32 multi-window manager, message loop, DPI handling, and input capture.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use tokio::sync::mpsc::UnboundedSender;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    KillTimer, LoadCursorW, LoadIconW, PostMessageW, PostQuitMessage, RegisterClassExW, SetTimer,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage, CREATESTRUCTW,
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, GWLP_USERDATA, HWND_MESSAGE, IDC_ARROW, IDI_APPLICATION,
    MSG, SIZE_MINIMIZED, SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOW, WHEEL_DELTA, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_APP, WM_CLOSE, WM_CREATE, WM_DESTROY, WM_DPICHANGED, WM_DROPFILES,
    WM_ERASEBKGND, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SETFOCUS, WM_SIZE, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER, WM_XBUTTONDOWN,
    WM_XBUTTONUP, WNDCLASSEXW, WS_EX_APPWINDOW, WS_EX_NOREDIRECTIONBITMAP, WS_OVERLAPPEDWINDOW,
};

use crate::d3d11::{D3DContext, WindowRenderTarget, NAV_BAR_HEIGHT, TOP_BAR_HEIGHT};
use crate::events::{CompositorEvent, KeyAction, MouseButton, NavAction};
use crate::framebuffer::RgbaFrame;
use crate::gamepad::GamepadPoller;
use crate::keymapper::{Keymapper, KeymapperConfig};
use crate::WindowSurfaceSpec;

const WM_COMPOSITOR_CMD: u32 = WM_APP + 1;
const TIMER_XINPUT: usize = 1;
const XINPUT_POLL_MS: u32 = 16;

const APP_WINDOW_CLASS: PCWSTR = w!("TetherCompositorWindow");
const MSG_WINDOW_CLASS: PCWSTR = w!("TetherCompositorMsgWindow");

/// Commands sent from [`crate::Compositor`] to the Win32 UI thread.
pub enum CompositorCommand {
    OpenWindow {
        spec: WindowSurfaceSpec,
        reply: std::sync::mpsc::Sender<Result<()>>,
    },
    SubmitFrame(RgbaFrame),
    CloseWindow {
        display_id: u32,
    },
    SetKeymapperEnabled {
        display_id: u32,
        enabled: bool,
    },
    SetTitle {
        display_id: u32,
        title: String,
    },
    Shutdown,
}

/// Shared wakeup handle used by [`crate::Compositor`] to post commands to the Win32 thread.
#[derive(Clone)]
pub struct CommandQueue {
    queue: Arc<Mutex<VecDeque<CompositorCommand>>>,
    msg_hwnd: isize,
}

impl CommandQueue {
    pub fn push(&self, cmd: CompositorCommand) {
        if let Ok(mut q) = self.queue.lock() {
            q.push_back(cmd);
        }
        unsafe {
            let _ = PostMessageW(
                HWND(self.msg_hwnd as *mut _),
                WM_COMPOSITOR_CMD,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

struct WindowEntry {
    hwnd: HWND,
    package_name: String,
    width: u32,
    height: u32,
    dpi: u32,
    auto_sized: bool,
    last_mouse_pos: (f32, f32),
    last_frame: Option<RgbaFrame>,
    render_target: WindowRenderTarget,
    keymapper: Keymapper,
}

struct ThreadState {
    d3d: D3DContext,
    event_tx: UnboundedSender<CompositorEvent>,
    queue: Arc<Mutex<VecDeque<CompositorCommand>>>,
    windows: HashMap<u32, WindowEntry>,
    hwnd_to_display: HashMap<isize, u32>,
    focused_display: Option<u32>,
    last_clipboard_text: String,
    gamepad: GamepadPoller,
    msg_hwnd: HWND,
}

/// Starts the dedicated Win32 + D3D11 + DirectComposition UI thread.
pub fn spawn_ui_thread(
    event_tx: UnboundedSender<CompositorEvent>,
) -> Result<(CommandQueue, std::thread::JoinHandle<()>)> {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<CommandQueue>>();

    let handle = std::thread::Builder::new()
        .name("tether-compositor-ui".to_string())
        .spawn(move || {
            let init = init_thread_state(event_tx);
            match init {
                Ok((mut state, cmd_queue)) => {
                    let _ = ready_tx.send(Ok(cmd_queue));
                    run_message_loop(&mut state);
                }
                Err(err) => {
                    let _ = ready_tx.send(Err(err));
                }
            }
        })
        .context("failed to spawn tether-compositor-ui thread")?;

    let cmd_queue = ready_rx
        .recv()
        .context("compositor UI thread exited before initialization")??;

    Ok((cmd_queue, handle))
}

fn init_thread_state(
    event_tx: UnboundedSender<CompositorEvent>,
) -> Result<(Box<ThreadState>, CommandQueue)> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let hinstance = unsafe { GetModuleHandleW(None) }.context("GetModuleHandleW")?;
    let d3d = D3DContext::new()?;

    // Register main app window class.
    let app_wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(app_wnd_proc),
        hInstance: hinstance.into(),
        hIcon: unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        lpszClassName: APP_WINDOW_CLASS,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&app_wc) } == 0 {
        // Class may already be registered if multiple Compositor instances are created in one process.
        tracing::debug!("RegisterClassExW(APP_WINDOW_CLASS) returned 0 (may already exist)");
    }

    // Register hidden message-only window class for cross-thread command wakeup.
    let msg_wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(msg_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: MSG_WINDOW_CLASS,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&msg_wc) } == 0 {
        tracing::debug!("RegisterClassExW(MSG_WINDOW_CLASS) returned 0 (may already exist)");
    }

    let queue = Arc::new(Mutex::new(VecDeque::new()));
    let mut state = Box::new(ThreadState {
        d3d,
        event_tx,
        queue: Arc::clone(&queue),
        windows: HashMap::new(),
        hwnd_to_display: HashMap::new(),
        focused_display: None,
        last_clipboard_text: String::new(),
        gamepad: GamepadPoller::new(),
        msg_hwnd: HWND::default(),
    });

    let state_ptr = (&mut *state) as *mut ThreadState;
    let msg_hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            MSG_WINDOW_CLASS,
            w!("TetherCompositorMsg"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            None,
            hinstance,
            Some(state_ptr.cast()),
        )
    }
    .context("CreateWindowExW(HWND_MESSAGE)")?;

    state.msg_hwnd = msg_hwnd;
    unsafe {
        SetTimer(msg_hwnd, TIMER_XINPUT, XINPUT_POLL_MS, None);
    }

    let cmd_queue = CommandQueue {
        queue,
        msg_hwnd: msg_hwnd.0 as isize,
    };
    Ok((state, cmd_queue))
}

fn run_message_loop(state: &mut Box<ThreadState>) {
    let mut msg = MSG::default();
    loop {
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe {
        let _ = KillTimer(state.msg_hwnd, TIMER_XINPUT);
        let _ = DestroyWindow(state.msg_hwnd);
    }
}

impl ThreadState {
    fn drain_commands(&mut self) {
        loop {
            let cmd = {
                let Ok(mut q) = self.queue.lock() else {
                    break;
                };
                q.pop_front()
            };
            let Some(cmd) = cmd else {
                break;
            };

            match cmd {
                CompositorCommand::OpenWindow { spec, reply } => {
                    let res = self.open_window(spec);
                    let _ = reply.send(res);
                }
                CompositorCommand::SubmitFrame(frame) => {
                    if let Some(entry) = self.windows.get_mut(&frame.display_id) {
                        if !entry.auto_sized && frame.width > 0 && frame.height > 0 {
                            entry.auto_sized = true;
                            if frame.width != entry.width || frame.height != entry.height {
                                let target_w = frame.width;
                                let target_h = frame.height + TOP_BAR_HEIGHT + NAV_BAR_HEIGHT;
                                resize_window_client(entry.hwnd, target_w, target_h, entry.dpi);
                                entry.width = frame.width;
                                entry.height = frame.height;
                                let _ = entry.render_target.resize(&self.d3d, target_w, target_h);
                            }
                        }
                        let km_enabled = entry.keymapper.config().enabled;
                        if let Err(err) = entry.render_target.render_frame(&self.d3d, &frame, km_enabled) {
                            tracing::warn!(
                                display_id = frame.display_id,
                                error = %err,
                                "failed to render frame"
                            );
                        } else {
                            entry.last_frame = Some(frame);
                        }
                    }
                }
                CompositorCommand::CloseWindow { display_id } => {
                    if let Some(entry) = self.windows.get(&display_id) {
                        unsafe {
                            let _ = DestroyWindow(entry.hwnd);
                        }
                    }
                }
                CompositorCommand::SetKeymapperEnabled {
                    display_id,
                    enabled,
                } => {
                    if let Some(entry) = self.windows.get_mut(&display_id) {
                        let events = entry.keymapper.set_enabled(
                            display_id,
                            enabled,
                            (entry.width, entry.height),
                        );
                        let _ = entry.render_target.refresh_chrome(&self.d3d, enabled);
                        self.emit_all(events);
                    }
                }
                CompositorCommand::SetTitle { display_id, title } => {
                    if let Some(entry) = self.windows.get(&display_id) {
                        let wide = to_wide(&title);
                        unsafe {
                            let _ = SetWindowTextW(entry.hwnd, PCWSTR(wide.as_ptr()));
                        }
                    }
                }
                CompositorCommand::Shutdown => {
                    let hwnds: Vec<HWND> = self.windows.values().map(|e| e.hwnd).collect();
                    for hwnd in hwnds {
                        unsafe {
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                    unsafe {
                        PostQuitMessage(0);
                    }
                    break;
                }
            }
        }
    }

    fn open_window(&mut self, spec: WindowSurfaceSpec) -> Result<()> {
        if self.windows.contains_key(&spec.display_id) {
            anyhow::bail!("window for display_id {} is already open", spec.display_id);
        }

        let hinstance = unsafe { GetModuleHandleW(None) }.context("GetModuleHandleW")?;
        // Create hidden first so we can register the HWND in maps and initialize D3D11
        // before WM_SIZE / WM_SETFOCUS fire on ShowWindow.
        let style = WS_OVERLAPPEDWINDOW;
        let ex_style = WS_EX_APPWINDOW | WS_EX_NOREDIRECTIONBITMAP;

        let req_w = spec.width.max(1);
        let req_h = spec.height.max(1);
        let total_req_h = req_h + TOP_BAR_HEIGHT + NAV_BAR_HEIGHT;
        let dpi = spec.dpi.max(96);
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: req_w as i32,
            bottom: total_req_h as i32,
        };
        unsafe {
            let _ = AdjustWindowRectExForDpi(&mut rect, style, false, ex_style, dpi);
        }

        let title = spec
            .title
            .clone()
            .unwrap_or_else(|| format!("Tether — {}", spec.package_name));
        let wide_title = to_wide(&title);

        let state_ptr = (self as *mut ThreadState).cast();
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                APP_WINDOW_CLASS,
                PCWSTR(wide_title.as_ptr()),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                rect.right - rect.left,
                rect.bottom - rect.top,
                None,
                None,
                hinstance,
                Some(state_ptr),
            )
        }
        .context("CreateWindowExW for app window")?;

        let actual_dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
        if actual_dpi != dpi {
            let mut dpi_rect = RECT {
                left: 0,
                top: 0,
                right: req_w as i32,
                bottom: total_req_h as i32,
            };
            unsafe {
                let _ = AdjustWindowRectExForDpi(&mut dpi_rect, style, false, ex_style, actual_dpi);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    dpi_rect.right - dpi_rect.left,
                    dpi_rect.bottom - dpi_rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE | windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE,
                );
            }
        }

        let mut client_rect = RECT::default();
        let (client_w, client_h) = if unsafe { GetClientRect(hwnd, &mut client_rect) }.is_ok() {
            (
                (client_rect.right - client_rect.left).max(1) as u32,
                (client_rect.bottom - client_rect.top).max(1) as u32,
            )
        } else {
            (req_w, req_h)
        };

        let render_target = match self.d3d.create_window_target(hwnd, client_w, client_h) {
            Ok(rt) => rt,
            Err(err) => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return Err(err);
            }
        };

        let km_config = KeymapperConfig {
            enabled: spec.keymapper_enabled,
            ..Default::default()
        };

        let content_h = client_h
            .saturating_sub(TOP_BAR_HEIGHT + NAV_BAR_HEIGHT)
            .max(1);
        let entry = WindowEntry {
            hwnd,
            package_name: spec.package_name.clone(),
            width: client_w,
            height: content_h,
            dpi: actual_dpi,
            auto_sized: false,
            last_mouse_pos: (0.0, 0.0),
            last_frame: None,
            render_target,
            keymapper: Keymapper::new(km_config),
        };

        unsafe {
            DragAcceptFiles(hwnd, true);
        }

        self.hwnd_to_display.insert(hwnd.0 as isize, spec.display_id);
        self.windows.insert(spec.display_id, entry);

        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        Ok(())
    }

    fn emit(&self, ev: CompositorEvent) {
        let _ = self.event_tx.send(ev);
    }

    fn emit_all(&self, events: Vec<CompositorEvent>) {
        for ev in events {
            let _ = self.event_tx.send(ev);
        }
    }
}

unsafe extern "system" fn msg_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return LRESULT(0);
    }

    let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA)
        as *mut ThreadState;
    if !ptr.is_null() {
        let state = &mut *ptr;
        match msg {
            WM_COMPOSITOR_CMD => {
                state.drain_commands();
                return LRESULT(0);
            }
            WM_TIMER if wparam.0 == TIMER_XINPUT => {
                if !state.windows.is_empty() {
                    let events = state.gamepad.poll(state.focused_display);
                    state.emit_all(events);
                }
                return LRESULT(0);
            }
            _ => {}
        }
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn app_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return LRESULT(0);
    }

    let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA)
        as *mut ThreadState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state = &mut *ptr;

    let Some(&display_id) = state.hwnd_to_display.get(&(hwnd.0 as isize)) else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };

    match msg {
        WM_ERASEBKGND => LRESULT(1),

        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }

        WM_DESTROY => {
            if GetCapture() == hwnd {
                let _ = ReleaseCapture();
            }
            state.hwnd_to_display.remove(&(hwnd.0 as isize));
            state.windows.remove(&display_id);
            if state.focused_display == Some(display_id) {
                state.focused_display = None;
            }
            state.emit(CompositorEvent::WindowClosed { display_id });
            LRESULT(0)
        }

        WM_SETFOCUS => {
            state.focused_display = Some(display_id);
            state.emit(CompositorEvent::WindowFocused {
                display_id,
                focused: true,
            });
            if let Some(clip) = read_clipboard_unicode(hwnd) {
                if !clip.is_empty() && clip != state.last_clipboard_text {
                    state.last_clipboard_text = clip.clone();
                    state.emit(CompositorEvent::ClipboardText {
                        display_id,
                        text: clip,
                    });
                }
            }
            LRESULT(0)
        }

        WM_DROPFILES => {
            let hdrop = HDROP(wparam.0 as *mut _);
            let count = unsafe { DragQueryFileW(hdrop, 0xFFFF_FFFF, None) };
            let mut paths = Vec::with_capacity(count as usize);
            for i in 0..count {
                let len = unsafe { DragQueryFileW(hdrop, i, None) };
                if len > 0 {
                    let mut buf = vec![0u16; (len + 1) as usize];
                    let copied = unsafe { DragQueryFileW(hdrop, i, Some(&mut buf)) };
                    if copied > 0 {
                        paths.push(String::from_utf16_lossy(&buf[..copied as usize]));
                    }
                }
            }
            unsafe {
                DragFinish(hdrop);
            }
            if !paths.is_empty() {
                state.emit(CompositorEvent::FilesDropped { display_id, paths });
            }
            LRESULT(0)
        }

        WM_KILLFOCUS => {
            if GetCapture() == hwnd {
                let _ = ReleaseCapture();
            }
            if state.focused_display == Some(display_id) {
                state.focused_display = None;
            }
            if let Some(entry) = state.windows.get_mut(&display_id) {
                let events = entry
                    .keymapper
                    .release_all(display_id, (entry.width, entry.height));
                state.emit_all(events);
            }
            state.emit(CompositorEvent::WindowFocused {
                display_id,
                focused: false,
            });
            LRESULT(0)
        }

        WM_SIZE => {
            if wparam.0 as u32 == SIZE_MINIMIZED {
                return LRESULT(0);
            }
            let width = (lparam.0 & 0xFFFF) as u32;
            let height = ((lparam.0 >> 16) & 0xFFFF) as u32;
            if width > 0 && height > 0 {
                let content_h = height
                    .saturating_sub(TOP_BAR_HEIGHT + NAV_BAR_HEIGHT)
                    .max(1);
                if let Some(entry) = state.windows.get_mut(&display_id) {
                    if (entry.width, entry.height) != (width, content_h) {
                        entry.width = width;
                        entry.height = content_h;
                        let dpi = entry.dpi;
                        if let Err(err) = entry.render_target.resize(&state.d3d, width, height) {
                            tracing::warn!(display_id, error = %err, "swapchain resize failed");
                        }
                        state.emit(CompositorEvent::WindowResized {
                            display_id,
                            width,
                            height: content_h,
                            dpi,
                        });
                    }
                }
            }
            LRESULT(0)
        }

        WM_DPICHANGED => {
            let new_dpi = ((wparam.0 & 0xFFFF) as u32).max(96);
            let prev_size = state
                .windows
                .get_mut(&display_id)
                .map(|entry| {
                    entry.dpi = new_dpi;
                    (entry.width, entry.height)
                });
            let suggested = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                suggested.left,
                suggested.top,
                suggested.right - suggested.left,
                suggested.bottom - suggested.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            // If SetWindowPos did not trigger a client size change, WM_SIZE won't have emitted
            // the updated DPI yet; emit WindowResized once here.
            if let Some(entry) = state.windows.get(&display_id) {
                if prev_size == Some((entry.width, entry.height)) {
                    state.emit(CompositorEvent::WindowResized {
                        display_id,
                        width: entry.width,
                        height: entry.height,
                        dpi: new_dpi,
                    });
                }
            }
            LRESULT(0)
        }

        WM_MOUSEMOVE => {
            let (x, raw_y) = client_coords(lparam);
            let content_y = (raw_y - TOP_BAR_HEIGHT as f32).max(0.0);
            if let Some(entry) = state.windows.get_mut(&display_id) {
                entry.last_mouse_pos = (x, content_y);
                let events = entry.keymapper.handle_mouse_move(display_id, x, content_y);
                state.emit_all(events);
            }
            LRESULT(0)
        }

        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN
        | WM_MBUTTONUP | WM_XBUTTONDOWN | WM_XBUTTONUP => {
            let (x, y) = client_coords(lparam);
            let (button, action) = match msg {
                WM_LBUTTONDOWN => (MouseButton::Left, KeyAction::Down),
                WM_LBUTTONUP => (MouseButton::Left, KeyAction::Up),
                WM_RBUTTONDOWN => (MouseButton::Right, KeyAction::Down),
                WM_RBUTTONUP => (MouseButton::Right, KeyAction::Up),
                WM_MBUTTONDOWN => (MouseButton::Middle, KeyAction::Down),
                WM_MBUTTONUP => (MouseButton::Middle, KeyAction::Up),
                WM_XBUTTONDOWN => {
                    let xbtn = ((wparam.0 >> 16) & 0xFFFF) as u16;
                    let btn = if xbtn == 1 {
                        MouseButton::X1
                    } else {
                        MouseButton::X2
                    };
                    (btn, KeyAction::Down)
                }
                WM_XBUTTONUP => {
                    let xbtn = ((wparam.0 >> 16) & 0xFFFF) as u16;
                    let btn = if xbtn == 1 {
                        MouseButton::X1
                    } else {
                        MouseButton::X2
                    };
                    (btn, KeyAction::Up)
                }
                _ => unreachable!(),
            };

            if action == KeyAction::Down {
                SetCapture(hwnd);
            } else {
                let _ = ReleaseCapture();
            }

            if let Some(entry) = state.windows.get_mut(&display_id) {
                if y < TOP_BAR_HEIGHT as f32 {
                    if button == MouseButton::Left && action == KeyAction::Down {
                        let w = entry.width.max(1) as f32;
                        if x < w / 3.0 {
                            // Rotate Portrait <-> Landscape
                            let new_w = entry.height.max(240);
                            let new_h = entry.width.max(240);
                            let total_h = new_h + TOP_BAR_HEIGHT + NAV_BAR_HEIGHT;
                            resize_window_client(entry.hwnd, new_w, total_h, entry.dpi);
                        } else if x < (w * 2.0) / 3.0 {
                            // Screenshot
                            if let Some(ref frame) = entry.last_frame {
                                if let Ok(path) = save_frame_bmp(&entry.package_name, frame) {
                                    tracing::info!(path = %path.display(), "Saved screenshot");
                                    let wide = to_wide(&format!(
                                        "Tether — {} (Saved screenshot)",
                                        entry.package_name
                                    ));
                                    let _ = SetWindowTextW(entry.hwnd, PCWSTR(wide.as_ptr()));
                                }
                            }
                        } else {
                            // Toggle Keymapper
                            let next = !entry.keymapper.config().enabled;
                            let events = entry.keymapper.set_enabled(
                                display_id,
                                next,
                                (entry.width, entry.height),
                            );
                            let _ = entry.render_target.refresh_chrome(&state.d3d, next);
                            state.emit_all(events);
                        }
                    }
                    return LRESULT(0);
                }
                if y >= (TOP_BAR_HEIGHT + entry.height) as f32 {
                    if button == MouseButton::Left && action == KeyAction::Down {
                        let w = entry.width.max(1) as f32;
                        let nav = if x < w / 3.0 {
                            NavAction::Back
                        } else if x < (w * 2.0) / 3.0 {
                            NavAction::Home
                        } else {
                            NavAction::Recents
                        };
                        state.emit(CompositorEvent::Navigate {
                            display_id,
                            action: nav,
                        });
                    }
                    return LRESULT(0);
                }
                let content_y = y - TOP_BAR_HEIGHT as f32;
                entry.last_mouse_pos = (x, content_y);
                let events = entry
                    .keymapper
                    .handle_mouse_button(display_id, button, action, x, content_y);
                state.emit_all(events);
            }
            LRESULT(0)
        }

        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as f32 / WHEEL_DELTA as f32;
            if let Some(entry) = state.windows.get(&display_id) {
                let (x, y) = entry.last_mouse_pos;
                state.emit(CompositorEvent::MouseWheel {
                    display_id,
                    delta_x: 0.0,
                    delta_y: delta,
                    x,
                    y,
                });
            }
            LRESULT(0)
        }

        WM_MOUSEHWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as f32 / WHEEL_DELTA as f32;
            if let Some(entry) = state.windows.get(&display_id) {
                let (x, y) = entry.last_mouse_pos;
                state.emit(CompositorEvent::MouseWheel {
                    display_id,
                    delta_x: delta,
                    delta_y: 0.0,
                    x,
                    y,
                });
            }
            LRESULT(0)
        }

        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
            let vk_code = (wparam.0 & 0xFFFF) as u16;
            let scan_code = ((lparam.0 >> 16) & 0xFF) as u16;
            let repeat = (lparam.0 & (1 << 30)) != 0;
            let action = match msg {
                WM_KEYDOWN | WM_SYSKEYDOWN => KeyAction::Down,
                _ => KeyAction::Up,
            };

            if let Some(entry) = state.windows.get_mut(&display_id) {
                let events = entry.keymapper.handle_key(
                    display_id,
                    vk_code,
                    scan_code,
                    action,
                    repeat,
                    (entry.width, entry.height),
                );
                state.emit_all(events);
            }
            LRESULT(0)
        }

        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn client_coords(lparam: LPARAM) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    (x, y)
}

fn resize_window_client(hwnd: HWND, client_w: u32, client_h: u32, dpi: u32) {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: client_w as i32,
        bottom: client_h as i32,
    };
    let style = WS_OVERLAPPEDWINDOW;
    let ex_style = WS_EX_APPWINDOW | WS_EX_NOREDIRECTIONBITMAP;
    unsafe {
        let _ = AdjustWindowRectExForDpi(&mut rect, style, false, ex_style, dpi.max(96));
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOZORDER
                | SWP_NOACTIVATE
                | windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE,
        );
    }
}

fn read_clipboard_unicode(hwnd: HWND) -> Option<String> {
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_err() {
            return None;
        }
        if OpenClipboard(hwnd).is_err() {
            return None;
        }
        let result = (|| {
            let handle: HANDLE = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
            let hglobal = HGLOBAL(handle.0);
            let ptr = GlobalLock(hglobal) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 {
                len += 1;
                if len > 65536 {
                    break;
                }
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let text = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(hglobal);
            Some(text)
        })();
        let _ = CloseClipboard();
        result
    }
}

fn save_frame_bmp(package_name: &str, frame: &RgbaFrame) -> Result<std::path::PathBuf> {
    let base_dir = std::env::var_os("USERPROFILE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("Pictures")
        .join("Tether");
    std::fs::create_dir_all(&base_dir)?;
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let safe_pkg: String = package_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' { c } else { '_' })
        .collect();
    let path = base_dir.join(format!("{safe_pkg}_{ts}.bmp"));

    let w = frame.width;
    let h = frame.height;
    let row_bytes = (w * 3) as usize;
    let pad = (4 - (row_bytes % 4)) % 4;
    let stride = row_bytes + pad;
    let pixel_bytes = stride * (h as usize);
    let file_size = 54 + pixel_bytes;

    let mut bmp = Vec::with_capacity(file_size);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&(file_size as u32).to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&54u32.to_le_bytes());
    bmp.extend_from_slice(&40u32.to_le_bytes());
    bmp.extend_from_slice(&(w as i32).to_le_bytes());
    bmp.extend_from_slice(&(h as i32).to_le_bytes());
    bmp.extend_from_slice(&1u16.to_le_bytes());
    bmp.extend_from_slice(&24u16.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    bmp.extend_from_slice(&2835u32.to_le_bytes());
    bmp.extend_from_slice(&2835u32.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());

    for y in (0..h as usize).rev() {
        for x in 0..w as usize {
            let off = (y * (w as usize) + x) * 4;
            bmp.push(frame.data[off + 2]); // B
            bmp.push(frame.data[off + 1]); // G
            bmp.push(frame.data[off]);     // R
        }
        for _ in 0..pad {
            bmp.push(0);
        }
    }
    std::fs::write(&path, bmp)?;
    Ok(path)
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

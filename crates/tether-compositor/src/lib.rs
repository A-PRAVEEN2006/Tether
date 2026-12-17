//! Direct3D 11 + DirectComposition multi-window compositor (Milestones 2 & 3).
//!
//! Each Android `VirtualDisplay` / task surface maps to an independent Win32 HWND
//! backed by a D3D11 texture -> DXGI swapchain -> DirectComposition visual tree.

pub mod d3d11;
pub mod events;
pub mod framebuffer;
pub mod gamepad;
pub mod keymapper;
pub mod window;

use anyhow::{Context, Result};
use tokio::sync::mpsc::{self, UnboundedReceiver};

pub use events::{CompositorEvent, KeyAction, MouseButton, NavAction, TouchAction};
pub use framebuffer::{FrameError, RgbaFrame};
pub use keymapper::{KeyTouchBinding, Keymapper, KeymapperConfig};
use window::{spawn_ui_thread, CommandQueue, CompositorCommand};

/// Specification for opening a standalone native Win32 window for an Android display.
#[derive(Debug, Clone)]
pub struct WindowSurfaceSpec {
    pub display_id: u32,
    pub package_name: String,
    pub title: Option<String>,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub keymapper_enabled: bool,
}

impl WindowSurfaceSpec {
    /// Creates a default window specification for the given Android display and package.
    pub fn new(
        display_id: u32,
        package_name: impl Into<String>,
        width: u32,
        height: u32,
    ) -> Self {
        Self {
            display_id,
            package_name: package_name.into(),
            title: None,
            width,
            height,
            dpi: 96,
            keymapper_enabled: false,
        }
    }
}

/// Multi-window Win32 + D3D11 + DirectComposition compositor handle.
pub struct Compositor {
    cmd_queue: CommandQueue,
    event_rx: Option<UnboundedReceiver<CompositorEvent>>,
    ui_thread: Option<std::thread::JoinHandle<()>>,
}

impl Compositor {
    /// Starts the dedicated Win32 + D3D11 + DirectComposition UI thread.
    pub fn new() -> Result<Self> {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (cmd_queue, ui_thread) = spawn_ui_thread(event_tx)?;
        Ok(Self {
            cmd_queue,
            event_rx: Some(event_rx),
            ui_thread: Some(ui_thread),
        })
    }

    /// Takes the async/std-compatible event receiver for [`CompositorEvent`]s.
    pub fn take_event_receiver(&mut self) -> Option<UnboundedReceiver<CompositorEvent>> {
        self.event_rx.take()
    }

    /// Opens an independent, resizable native Win32 window for an Android display.
    pub fn open_window(&self, spec: &WindowSurfaceSpec) -> Result<()> {
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        self.cmd_queue.push(CompositorCommand::OpenWindow {
            spec: spec.clone(),
            reply: reply_tx,
        });
        reply_rx
            .recv()
            .context("compositor UI thread closed before open_window reply")?
    }

    /// Validates and submits an RGBA8 framebuffer to the window's D3D11/DirectComposition surface.
    pub fn submit_frame(&self, frame: RgbaFrame) -> Result<()> {
        if !frame.is_valid() {
            anyhow::bail!(
                "invalid RgbaFrame for display {}: {}x{} ({} bytes)",
                frame.display_id,
                frame.width,
                frame.height,
                frame.data.len()
            );
        }
        self.cmd_queue.push(CompositorCommand::SubmitFrame(frame));
        Ok(())
    }

    /// Closes the native window for `display_id`.
    pub fn close_window(&self, display_id: u32) {
        self.cmd_queue
            .push(CompositorCommand::CloseWindow { display_id });
    }

    /// Enables or disables the WASD/mouse-to-touch keymapper for `display_id`.
    pub fn set_keymapper_enabled(&self, display_id: u32, enabled: bool) {
        self.cmd_queue
            .push(CompositorCommand::SetKeymapperEnabled {
                display_id,
                enabled,
            });
    }

    /// Updates the native Win32 window title for `display_id`.
    pub fn set_window_title(&self, display_id: u32, title: impl Into<String>) {
        self.cmd_queue.push(CompositorCommand::SetTitle {
            display_id,
            title: title.into(),
        });
    }
}

impl Drop for Compositor {
    fn drop(&mut self) {
        self.cmd_queue.push(CompositorCommand::Shutdown);
        if let Some(handle) = self.ui_thread.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_frame_validation_and_solid() {
        let frame = RgbaFrame::solid(1, 4, 3, [255, 0, 128, 255]).unwrap();
        assert!(frame.is_valid());
        assert_eq!(frame.stride(), 16);
        assert_eq!(frame.data.len(), 48);

        let err_zero = RgbaFrame::new(1, 0, 10, vec![]).unwrap_err();
        assert_eq!(
            err_zero,
            FrameError::ZeroDimensions {
                width: 0,
                height: 10
            }
        );

        let err_size = RgbaFrame::new(1, 2, 2, vec![0; 12]).unwrap_err();
        assert_eq!(
            err_size,
            FrameError::SizeMismatch {
                expected: 16,
                actual: 12
            }
        );
    }

    #[test]
    fn keymapper_passthrough_when_disabled() {
        let mut km = Keymapper::new(KeymapperConfig::default());
        assert!(!km.is_enabled());

        let evs = km.handle_key(7, 0x57, 17, KeyAction::Down, false, (1280, 720));
        assert_eq!(
            evs,
            vec![CompositorEvent::Key {
                display_id: 7,
                vk_code: 0x57,
                scan_code: 17,
                action: KeyAction::Down,
                repeat: false,
            }]
        );

        let mouse_evs = km.handle_mouse_button(7, MouseButton::Left, KeyAction::Down, 100.0, 200.0);
        assert_eq!(
            mouse_evs,
            vec![CompositorEvent::MouseButton {
                display_id: 7,
                button: MouseButton::Left,
                action: KeyAction::Down,
                x: 100.0,
                y: 200.0,
            }]
        );
    }

    #[test]
    fn keymapper_wasd_and_mouse_to_touch() {
        let mut km = Keymapper::new(KeymapperConfig {
            enabled: true,
            ..Default::default()
        });
        let viewport = (1000, 1000);

        // Press 'W' -> Down at stick center (200, 750), Move up to (200, 630).
        let evs = km.handle_key(1, 0x57, 17, KeyAction::Down, false, viewport);
        assert_eq!(evs.len(), 2);
        assert_eq!(
            evs[0],
            CompositorEvent::Touch {
                display_id: 1,
                pointer_id: 0,
                action: TouchAction::Down,
                x: 200.0,
                y: 750.0,
            }
        );
        assert_eq!(
            evs[1],
            CompositorEvent::Touch {
                display_id: 1,
                pointer_id: 0,
                action: TouchAction::Move,
                x: 200.0,
                y: 630.0,
            }
        );

        // Release 'W' -> Up at stick center.
        let release = km.handle_key(1, 0x57, 17, KeyAction::Up, false, viewport);
        assert_eq!(
            release,
            vec![CompositorEvent::Touch {
                display_id: 1,
                pointer_id: 0,
                action: TouchAction::Up,
                x: 200.0,
                y: 750.0,
            }]
        );

        // Left mouse down/move/up -> Touch pointer 1.
        let m_down = km.handle_mouse_button(1, MouseButton::Left, KeyAction::Down, 500.0, 400.0);
        assert_eq!(
            m_down,
            vec![CompositorEvent::Touch {
                display_id: 1,
                pointer_id: 1,
                action: TouchAction::Down,
                x: 500.0,
                y: 400.0,
            }]
        );
        let m_move = km.handle_mouse_move(1, 520.0, 410.0);
        assert_eq!(
            m_move,
            vec![CompositorEvent::Touch {
                display_id: 1,
                pointer_id: 1,
                action: TouchAction::Move,
                x: 520.0,
                y: 410.0,
            }]
        );

        // Disabling keymapper while mouse touch is active emits TouchAction::Up + KeymapperToggled.
        let toggled = km.set_enabled(1, false, viewport);
        assert_eq!(
            toggled,
            vec![
                CompositorEvent::Touch {
                    display_id: 1,
                    pointer_id: 1,
                    action: TouchAction::Up,
                    x: 520.0,
                    y: 410.0,
                },
                CompositorEvent::KeymapperToggled {
                    display_id: 1,
                    enabled: false,
                },
            ]
        );
    }

    #[test]
    fn keymapper_hotkey_toggle_and_action_binding() {
        let mut km = Keymapper::new(KeymapperConfig {
            enabled: false,
            action_bindings: vec![KeyTouchBinding {
                vk_code: 0x20, // VK_SPACE
                pointer_id: 2,
                norm_x: 0.8,
                norm_y: 0.9,
            }],
            ..Default::default()
        });

        // F8 toggles keymapper ON.
        let toggled = km.handle_key(2, 0x77, 0, KeyAction::Down, false, (1000, 500));
        assert_eq!(
            toggled,
            vec![CompositorEvent::KeymapperToggled {
                display_id: 2,
                enabled: true,
            }]
        );

        // Space triggers bound touch at (800, 450).
        let tap = km.handle_key(2, 0x20, 0, KeyAction::Down, false, (1000, 500));
        assert_eq!(
            tap,
            vec![CompositorEvent::Touch {
                display_id: 2,
                pointer_id: 2,
                action: TouchAction::Down,
                x: 800.0,
                y: 450.0,
            }]
        );
    }

    #[test]
    fn window_surface_spec_defaults() {
        let spec = WindowSurfaceSpec::new(3, "com.example.app", 1280, 720);
        assert_eq!(spec.display_id, 3);
        assert_eq!(spec.package_name, "com.example.app");
        assert_eq!(spec.width, 1280);
        assert_eq!(spec.height, 720);
        assert_eq!(spec.dpi, 96);
        assert!(!spec.keymapper_enabled);
        assert!(spec.title.is_none());
    }

    #[test]
    fn keymapper_release_all_on_focus_loss() {
        let mut km = Keymapper::new(KeymapperConfig {
            enabled: true,
            ..Default::default()
        });
        let viewport = (1000, 1000);
        let _ = km.handle_key(4, 0x57, 17, KeyAction::Down, false, viewport);
        let _ = km.handle_mouse_button(4, MouseButton::Left, KeyAction::Down, 300.0, 400.0);

        let released = km.release_all(4, viewport);
        assert_eq!(
            released,
            vec![
                CompositorEvent::Touch {
                    display_id: 4,
                    pointer_id: 0,
                    action: TouchAction::Up,
                    x: 200.0,
                    y: 750.0,
                },
                CompositorEvent::Touch {
                    display_id: 4,
                    pointer_id: 1,
                    action: TouchAction::Up,
                    x: 300.0,
                    y: 400.0,
                },
            ]
        );
    }
}

//! Toggleable WASD / mouse-to-touch keymapper for Android games and touch-first apps.

use crate::events::{CompositorEvent, KeyAction, MouseButton, TouchAction};

/// Maps a single keyboard virtual-key code to a normalized screen tap point.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyTouchBinding {
    pub vk_code: u16,
    pub pointer_id: u32,
    /// Normalized X in `[0.0, 1.0]`.
    pub norm_x: f32,
    /// Normalized Y in `[0.0, 1.0]`.
    pub norm_y: f32,
}

/// Configuration for the per-window keymapper.
#[derive(Debug, Clone, PartialEq)]
pub struct KeymapperConfig {
    pub enabled: bool,
    /// Normalized center `(x, y)` of the virtual WASD analog stick.
    pub stick_center_norm: (f32, f32),
    /// Normalized radius of the virtual stick (scaled by `min(width, height)`).
    pub stick_radius_norm: f32,
    /// Whether left mouse button + drag maps to touch pointer 1.
    pub mouse_to_touch: bool,
    /// Virtual-key code for Up (default `'W'`, `0x57`).
    pub key_up_vk: u16,
    /// Virtual-key code for Down (default `'S'`, `0x53`).
    pub key_down_vk: u16,
    /// Virtual-key code for Left (default `'A'`, `0x41`).
    pub key_left_vk: u16,
    /// Virtual-key code for Right (default `'D'`, `0x44`).
    pub key_right_vk: u16,
    /// Virtual-key code to toggle keymapper at runtime (default `VK_F8`, `0x77`).
    pub toggle_vk: u16,
    /// Additional key-to-tap bindings.
    pub action_bindings: Vec<KeyTouchBinding>,
}

impl Default for KeymapperConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            stick_center_norm: (0.20, 0.75),
            stick_radius_norm: 0.12,
            mouse_to_touch: true,
            key_up_vk: 0x57,    // 'W'
            key_down_vk: 0x53,  // 'S'
            key_left_vk: 0x41,  // 'A'
            key_right_vk: 0x44, // 'D'
            toggle_vk: 0x77,    // VK_F8
            action_bindings: Vec::new(),
        }
    }
}

/// Stateful per-window keymapper translating Win32 keyboard/mouse events into [`CompositorEvent::Touch`].
#[derive(Debug, Clone)]
pub struct Keymapper {
    config: KeymapperConfig,
    /// `[up, down, left, right]` pressed state.
    wasd_state: [bool; 4],
    stick_active: bool,
    mouse_touch_active: bool,
    last_mouse_pos: (f32, f32),
}

impl Keymapper {
    const STICK_POINTER_ID: u32 = 0;
    const MOUSE_POINTER_ID: u32 = 1;

    pub fn new(config: KeymapperConfig) -> Self {
        Self {
            config,
            wasd_state: [false; 4],
            stick_active: false,
            mouse_touch_active: false,
            last_mouse_pos: (0.0, 0.0),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.config.enabled
    }

    pub fn config(&self) -> &KeymapperConfig {
        &self.config
    }

    /// Enables or disables the keymapper, releasing any active virtual touches if disabled.
    pub fn set_enabled(
        &mut self,
        display_id: u32,
        enabled: bool,
        viewport: (u32, u32),
    ) -> Vec<CompositorEvent> {
        if self.config.enabled == enabled {
            return Vec::new();
        }
        self.config.enabled = enabled;
        let mut events = Vec::new();
        if !enabled {
            self.release_active_touches(display_id, viewport, &mut events);
        }
        events.push(CompositorEvent::KeymapperToggled {
            display_id,
            enabled,
        });
        events
    }

    /// Releases any active virtual touches (e.g. when a window loses focus).
    pub fn release_all(&mut self, display_id: u32, viewport: (u32, u32)) -> Vec<CompositorEvent> {
        let mut events = Vec::new();
        self.release_active_touches(display_id, viewport, &mut events);
        events
    }

    /// Processes a Win32 key event, returning one or more [`CompositorEvent`]s.
    pub fn handle_key(
        &mut self,
        display_id: u32,
        vk_code: u16,
        scan_code: u16,
        action: KeyAction,
        repeat: bool,
        viewport: (u32, u32),
    ) -> Vec<CompositorEvent> {
        if vk_code == self.config.toggle_vk && action == KeyAction::Down && !repeat {
            return self.set_enabled(display_id, !self.config.enabled, viewport);
        }

        if !self.config.enabled {
            return vec![CompositorEvent::Key {
                display_id,
                vk_code,
                scan_code,
                action,
                repeat,
            }];
        }

        let pressed = action == KeyAction::Down;
        let wasd_idx = if vk_code == self.config.key_up_vk {
            Some(0)
        } else if vk_code == self.config.key_down_vk {
            Some(1)
        } else if vk_code == self.config.key_left_vk {
            Some(2)
        } else if vk_code == self.config.key_right_vk {
            Some(3)
        } else {
            None
        };

        if let Some(idx) = wasd_idx {
            if self.wasd_state[idx] == pressed {
                return Vec::new();
            }
            self.wasd_state[idx] = pressed;
            return self.emit_stick_events(display_id, viewport);
        }

        if let Some(binding) = self
            .config
            .action_bindings
            .iter()
            .find(|b| b.vk_code == vk_code)
        {
            if repeat && pressed {
                return Vec::new();
            }
            let (w, h) = (viewport.0.max(1) as f32, viewport.1.max(1) as f32);
            return vec![CompositorEvent::Touch {
                display_id,
                pointer_id: binding.pointer_id,
                action: if pressed {
                    TouchAction::Down
                } else {
                    TouchAction::Up
                },
                x: binding.norm_x * w,
                y: binding.norm_y * h,
            }];
        }

        vec![CompositorEvent::Key {
            display_id,
            vk_code,
            scan_code,
            action,
            repeat,
        }]
    }

    /// Processes a Win32 mouse button event.
    pub fn handle_mouse_button(
        &mut self,
        display_id: u32,
        button: MouseButton,
        action: KeyAction,
        x: f32,
        y: f32,
    ) -> Vec<CompositorEvent> {
        self.last_mouse_pos = (x, y);
        if self.config.enabled && self.config.mouse_to_touch && button == MouseButton::Left {
            let touch_action = match action {
                KeyAction::Down => {
                    self.mouse_touch_active = true;
                    TouchAction::Down
                }
                KeyAction::Up => {
                    self.mouse_touch_active = false;
                    TouchAction::Up
                }
            };
            return vec![CompositorEvent::Touch {
                display_id,
                pointer_id: Self::MOUSE_POINTER_ID,
                action: touch_action,
                x,
                y,
            }];
        }

        vec![CompositorEvent::MouseButton {
            display_id,
            button,
            action,
            x,
            y,
        }]
    }

    /// Processes a Win32 mouse move event.
    pub fn handle_mouse_move(
        &mut self,
        display_id: u32,
        x: f32,
        y: f32,
    ) -> Vec<CompositorEvent> {
        self.last_mouse_pos = (x, y);
        if self.config.enabled && self.config.mouse_to_touch && self.mouse_touch_active {
            return vec![CompositorEvent::Touch {
                display_id,
                pointer_id: Self::MOUSE_POINTER_ID,
                action: TouchAction::Move,
                x,
                y,
            }];
        }

        vec![CompositorEvent::MouseMove { display_id, x, y }]
    }

    fn stick_center(&self, viewport: (u32, u32)) -> (f32, f32) {
        let w = viewport.0.max(1) as f32;
        let h = viewport.1.max(1) as f32;
        (
            self.config.stick_center_norm.0 * w,
            self.config.stick_center_norm.1 * h,
        )
    }

    fn emit_stick_events(&mut self, display_id: u32, viewport: (u32, u32)) -> Vec<CompositorEvent> {
        let (cx, cy) = self.stick_center(viewport);
        let min_dim = viewport.0.min(viewport.1).max(1) as f32;
        let radius = self.config.stick_radius_norm * min_dim;

        let mut dx: f32 = 0.0;
        let mut dy: f32 = 0.0;
        if self.wasd_state[0] {
            dy -= 1.0;
        }
        if self.wasd_state[1] {
            dy += 1.0;
        }
        if self.wasd_state[2] {
            dx -= 1.0;
        }
        if self.wasd_state[3] {
            dx += 1.0;
        }

        let mag = (dx * dx + dy * dy).sqrt();
        if mag == 0.0 {
            if self.stick_active {
                self.stick_active = false;
                return vec![CompositorEvent::Touch {
                    display_id,
                    pointer_id: Self::STICK_POINTER_ID,
                    action: TouchAction::Up,
                    x: cx,
                    y: cy,
                }];
            }
            return Vec::new();
        }

        let target_x = cx + (dx / mag) * radius;
        let target_y = cy + (dy / mag) * radius;

        let mut events = Vec::new();
        if !self.stick_active {
            self.stick_active = true;
            events.push(CompositorEvent::Touch {
                display_id,
                pointer_id: Self::STICK_POINTER_ID,
                action: TouchAction::Down,
                x: cx,
                y: cy,
            });
        }
        events.push(CompositorEvent::Touch {
            display_id,
            pointer_id: Self::STICK_POINTER_ID,
            action: TouchAction::Move,
            x: target_x,
            y: target_y,
        });
        events
    }

    fn release_active_touches(
        &mut self,
        display_id: u32,
        viewport: (u32, u32),
        out: &mut Vec<CompositorEvent>,
    ) {
        self.wasd_state = [false; 4];
        if self.stick_active {
            self.stick_active = false;
            let (cx, cy) = self.stick_center(viewport);
            out.push(CompositorEvent::Touch {
                display_id,
                pointer_id: Self::STICK_POINTER_ID,
                action: TouchAction::Up,
                x: cx,
                y: cy,
            });
        }
        if self.mouse_touch_active {
            self.mouse_touch_active = false;
            out.push(CompositorEvent::Touch {
                display_id,
                pointer_id: Self::MOUSE_POINTER_ID,
                action: TouchAction::Up,
                x: self.last_mouse_pos.0,
                y: self.last_mouse_pos.1,
            });
        }
    }
}

//! Typed input, window lifecycle, and gamepad events emitted by the compositor.

/// Mouse button identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

/// Key or mouse button press/release action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyAction {
    Down,
    Up,
}

/// Touch pointer lifecycle action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TouchAction {
    Down,
    Move,
    Up,
}

/// Android system navigation bar action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavAction {
    Back,
    Home,
    Recents,
}

/// Events emitted by [`crate::Compositor`] over its event channel.
#[derive(Debug, Clone, PartialEq)]
pub enum CompositorEvent {
    /// Window client area or DPI changed.
    WindowResized {
        display_id: u32,
        width: u32,
        height: u32,
        dpi: u32,
    },
    /// User closed the native window.
    WindowClosed { display_id: u32 },
    /// User clicked a system navigation button (Back / Home / Recents).
    Navigate { display_id: u32, action: NavAction },
    /// User dropped local files onto the app window (APK/XAPK install or transfer to /sdcard/Download/).
    FilesDropped { display_id: u32, paths: Vec<String> },
    /// Windows clipboard text captured on window focus for guest clipboard sync.
    ClipboardText { display_id: u32, text: String },
    /// Window gained or lost keyboard focus.
    WindowFocused { display_id: u32, focused: bool },
    /// Mouse cursor moved inside the window client area (when not mapped to touch).
    MouseMove { display_id: u32, x: f32, y: f32 },
    /// Mouse button pressed or released (when not mapped to touch).
    MouseButton {
        display_id: u32,
        button: MouseButton,
        action: KeyAction,
        x: f32,
        y: f32,
    },
    /// Mouse wheel scrolled.
    MouseWheel {
        display_id: u32,
        delta_x: f32,
        delta_y: f32,
        x: f32,
        y: f32,
    },
    /// Keyboard key pressed or released (when not consumed by keymapper).
    Key {
        display_id: u32,
        vk_code: u16,
        scan_code: u16,
        action: KeyAction,
        repeat: bool,
    },
    /// Synthesized touch event from the keymapper.
    Touch {
        display_id: u32,
        pointer_id: u32,
        action: TouchAction,
        x: f32,
        y: f32,
    },
    /// XInput gamepad state snapshot (emitted on state change).
    Gamepad {
        display_id: Option<u32>,
        controller_index: u32,
        buttons: u16,
        left_trigger: u8,
        right_trigger: u8,
        thumb_lx: i16,
        thumb_ly: i16,
        thumb_rx: i16,
        thumb_ry: i16,
    },
    /// Keymapper was toggled on or off for a window.
    KeymapperToggled { display_id: u32, enabled: bool },
}

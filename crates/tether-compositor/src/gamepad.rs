//! XInput gamepad polling for up to 4 connected Xbox controllers.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::UI::Input::XboxController::{XInputGetState, XINPUT_STATE, XUSER_MAX_COUNT};

use crate::events::CompositorEvent;

/// Polls XInput controllers `0..4` and emits [`CompositorEvent::Gamepad`] on state changes.
#[derive(Debug, Default)]
pub struct GamepadPoller {
    last_packets: [Option<u32>; 4],
}

impl GamepadPoller {
    pub fn new() -> Self {
        Self::default()
    }

    /// Polls all 4 XInput slots, attributing events to `focused_display_id`.
    pub fn poll(&mut self, focused_display_id: Option<u32>) -> Vec<CompositorEvent> {
        let mut events = Vec::new();
        for idx in 0..XUSER_MAX_COUNT {
            let mut state = XINPUT_STATE::default();
            let res = unsafe { XInputGetState(idx, &mut state) };
            if res == ERROR_SUCCESS.0 {
                let slot = &mut self.last_packets[idx as usize];
                if *slot != Some(state.dwPacketNumber) {
                    *slot = Some(state.dwPacketNumber);
                    let gp = state.Gamepad;
                    events.push(CompositorEvent::Gamepad {
                        display_id: focused_display_id,
                        controller_index: idx,
                        buttons: gp.wButtons.0,
                        left_trigger: gp.bLeftTrigger,
                        right_trigger: gp.bRightTrigger,
                        thumb_lx: gp.sThumbLX,
                        thumb_ly: gp.sThumbLY,
                        thumb_rx: gp.sThumbRX,
                        thumb_ry: gp.sThumbRY,
                    });
                }
            } else {
                self.last_packets[idx as usize] = None;
            }
        }
        events
    }
}

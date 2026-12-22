//! Standard XInput layout, independent of the system calls for portable tests.
use std::collections::{BTreeMap, BTreeSet};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Gamepad {
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub left_x: i16,
    pub left_y: i16,
    pub right_x: i16,
    pub right_y: i16,
}

#[derive(Debug, Default)]
pub(super) struct Controller {
    index: Option<u32>,
}

impl Controller {
    pub fn index(&self) -> Option<u32> {
        self.index
    }

    pub fn poll(
        &mut self,
        buttons: &mut BTreeSet<String>,
        axes: &mut BTreeMap<String, f32>,
        mut read: impl FnMut(u32) -> Option<Gamepad>,
    ) {
        let snapshot = if let Some(index) = self.index {
            read(index)
        } else {
            (0..4).find_map(|index| {
                let state = read(index)?;
                self.index = Some(index);
                Some(state)
            })
        };
        // XInput returns complete snapshots, including released controls.
        buttons.clear();
        axes.clear();
        let Some(pad) = snapshot else {
            self.index = None;
            return;
        };
        for (mask, name) in [
            (0x0001, "GamepadDPadUp"),
            (0x0002, "GamepadDPadDown"),
            (0x0004, "GamepadDPadLeft"),
            (0x0008, "GamepadDPadRight"),
            (0x0010, "GamepadStart"),
            (0x0020, "GamepadBack"),
            (0x0040, "GamepadL3"),
            (0x0080, "GamepadR3"),
            (0x0100, "GamepadLB"),
            (0x0200, "GamepadRB"),
            (0x1000, "GamepadSouth"),
            (0x2000, "GamepadEast"),
            (0x4000, "GamepadWest"),
            (0x8000, "GamepadNorth"),
        ] {
            if pad.buttons & mask != 0 {
                buttons.insert(name.into());
            }
        }
        for (name, raw) in [
            ("gamepad_lx", pad.left_x),
            ("gamepad_ly", pad.left_y),
            ("gamepad_rx", pad.right_x),
            ("gamepad_ry", pad.right_y),
        ] {
            let norm = (raw as f32 / i16::MAX as f32).clamp(-1., 1.);
            // XInput Y is already positive upward, matching normalized Linux Y.
            axes.insert(name.into(), if norm.abs() < 0.15 { 0. } else { norm });
        }
        axes.insert("gamepad_lt".into(), pad.left_trigger as f32 / 255.);
        axes.insert("gamepad_rt".into(), pad.right_trigger as f32 / 255.);
    }
}

#[cfg(target_os = "windows")]
mod native {
    use super::Gamepad;

    #[repr(C)]
    #[derive(Default)]
    struct State {
        packet_number: u32,
        gamepad: Gamepad,
    }

    #[repr(C)]
    struct Vibration {
        left_motor: u16,
        right_motor: u16,
    }

    // This system DLL is available from Windows Vista onward and supports the
    // standard state and vibration calls without an extra redistributable.
    #[link(name = "xinput9_1_0")]
    unsafe extern "system" {
        fn XInputGetState(index: u32, state: *mut State) -> u32;
        fn XInputSetState(index: u32, vibration: *mut Vibration) -> u32;
    }

    pub(crate) fn read(index: u32) -> Option<Gamepad> {
        let mut state = State::default();
        // SAFETY: State matches XINPUT_STATE and remains writable for the call.
        (unsafe { XInputGetState(index, &mut state) } == 0).then_some(state.gamepad)
    }

    pub(crate) fn set_rumble(index: u32, magnitude: u16) -> bool {
        let mut vibration = Vibration {
            left_motor: magnitude,
            right_motor: magnitude,
        };
        // SAFETY: Vibration matches XINPUT_VIBRATION; no pointer is retained.
        unsafe { XInputSetState(index, &mut vibration) == 0 }
    }
}

#[cfg(target_os = "windows")]
pub(super) use native::{read, set_rumble};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gamepad_ffi_layout_matches_xinput() {
        assert_eq!(std::mem::size_of::<Gamepad>(), 12);
        assert_eq!(std::mem::align_of::<Gamepad>(), 2);
        assert_eq!(std::mem::offset_of!(Gamepad, buttons), 0);
        assert_eq!(std::mem::offset_of!(Gamepad, left_trigger), 2);
        assert_eq!(std::mem::offset_of!(Gamepad, right_trigger), 3);
        assert_eq!(std::mem::offset_of!(Gamepad, left_x), 4);
        assert_eq!(std::mem::offset_of!(Gamepad, left_y), 6);
        assert_eq!(std::mem::offset_of!(Gamepad, right_x), 8);
        assert_eq!(std::mem::offset_of!(Gamepad, right_y), 10);
    }

    #[test]
    fn maps_every_standard_button_and_replaces_snapshots() {
        let mut pad = Controller::default();
        let mut buttons = BTreeSet::new();
        let mut axes = BTreeMap::new();
        for (bit, expected) in [
            (0, "GamepadDPadUp"),
            (1, "GamepadDPadDown"),
            (2, "GamepadDPadLeft"),
            (3, "GamepadDPadRight"),
            (4, "GamepadStart"),
            (5, "GamepadBack"),
            (6, "GamepadL3"),
            (7, "GamepadR3"),
            (8, "GamepadLB"),
            (9, "GamepadRB"),
            (12, "GamepadSouth"),
            (13, "GamepadEast"),
            (14, "GamepadWest"),
            (15, "GamepadNorth"),
        ] {
            pad.poll(&mut buttons, &mut axes, |_| {
                Some(Gamepad {
                    buttons: 1 << bit,
                    ..Default::default()
                })
            });
            assert_eq!(buttons, BTreeSet::from([expected.into()]));
        }
        pad.poll(&mut buttons, &mut axes, |_| Some(Gamepad::default()));
        assert!(buttons.is_empty());
        assert_eq!(axes.len(), 6);
        assert!(axes.values().all(|v| *v == 0.));
    }

    #[test]
    fn axes_match_linux_ranges_deadzone_and_upward_y() {
        let mut pad = Controller::default();
        let mut buttons = BTreeSet::new();
        let mut axes = BTreeMap::new();
        pad.poll(&mut buttons, &mut axes, |_| {
            Some(Gamepad {
                left_x: i16::MIN,
                left_y: i16::MAX,
                right_x: 1000,
                right_y: -1000,
                left_trigger: 0,
                right_trigger: 255,
                ..Default::default()
            })
        });
        assert_eq!(axes["gamepad_lx"], -1.);
        assert_eq!(axes["gamepad_ly"], 1.);
        assert_eq!(axes["gamepad_rx"], 0.);
        assert_eq!(axes["gamepad_ry"], 0.);
        assert_eq!(axes["gamepad_lt"], 0.);
        assert_eq!(axes["gamepad_rt"], 1.);
        pad.poll(&mut buttons, &mut axes, |_| {
            Some(Gamepad {
                right_x: i16::MAX,
                right_y: i16::MIN,
                left_trigger: 128,
                ..Default::default()
            })
        });
        assert_eq!(axes["gamepad_rx"], 1.);
        assert_eq!(axes["gamepad_ry"], -1.);
        assert_eq!(axes["gamepad_lt"], 128. / 255.);
    }

    #[test]
    fn keeps_selected_slot_then_clears_and_reconnects_cleanly() {
        let mut pad = Controller::default();
        let mut buttons = BTreeSet::new();
        let mut axes = BTreeMap::new();
        let mut probed = Vec::new();
        pad.poll(&mut buttons, &mut axes, |index| {
            probed.push(index);
            (index == 2).then_some(Gamepad {
                buttons: 0x1000,
                left_x: 32767,
                ..Default::default()
            })
        });
        assert_eq!(probed, [0, 1, 2]);
        assert_eq!(pad.index(), Some(2));
        pad.poll(&mut buttons, &mut axes, |index| {
            assert_eq!(index, 2);
            None
        });
        assert_eq!(pad.index(), None);
        assert!(buttons.is_empty());
        assert!(axes.is_empty());
        pad.poll(&mut buttons, &mut axes, |index| {
            (index == 1).then_some(Gamepad {
                buttons: 0x2000,
                ..Default::default()
            })
        });
        assert_eq!(pad.index(), Some(1));
        assert_eq!(buttons, BTreeSet::from(["GamepadEast".into()]));
        assert_eq!(axes["gamepad_lx"], 0.);
        pad.poll(&mut buttons, &mut axes, |_| None);
        pad.poll(&mut buttons, &mut axes, |_| None);
        assert!(buttons.is_empty());
        assert!(axes.is_empty());
    }
}

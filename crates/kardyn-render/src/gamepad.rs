//! Native non-blocking gamepad poller for interactive windows.
//!
//! On Linux, reads standard 8-byte joystick events from `/dev/input/js*` using `O_NONBLOCK`.
//! On Windows, polls one XInput controller.
//! On macOS, polls one IOKit HID joystick or gamepad (rumble remains a no-op).
//! Other platforms degrade to a no-op.

#[cfg(any(target_os = "macos", test))]
mod macos;
#[cfg(any(target_os = "linux", target_os = "windows"))]
mod rumble;
#[cfg(any(target_os = "windows", test))]
mod xinput;

use std::collections::{BTreeMap, BTreeSet};

#[cfg(target_os = "linux")]
fn capabilities(index: usize, kind: &str) -> String {
    std::fs::read_to_string(format!(
        "/sys/class/input/js{index}/device/capabilities/{kind}"
    ))
    .unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn has_bits(mask: &str, bits: std::ops::Range<usize>) -> bool {
    // sysfs prints hexadecimal words most significant first.
    let words: Vec<_> = mask.split_whitespace().rev().collect();
    let width = usize::BITS as usize;
    let mut bits = bits;
    bits.any(|bit| {
        words
            .get(bit / width)
            .and_then(|w| usize::from_str_radix(w, 16).ok())
            .is_some_and(|w| w & (1 << (bit % width)) != 0)
    })
}

#[cfg(target_os = "linux")]
fn controller_priority(keys: &str) -> Option<u8> {
    if has_bits(keys, 0x120..0x140) {
        Some(0)
    } else if has_bits(keys, 0x110..0x120) {
        // A mouse exposed as js0 would otherwise prevent a later pad from connecting.
        None
    } else {
        Some(1)
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn recognizes_gamepad_mouse_and_rumble_masks() {
    let mask = |bit: usize| {
        let width = usize::BITS as usize;
        format!("{:x}{}", 1usize << (bit % width), " 0".repeat(bit / width))
    };
    assert_eq!(controller_priority(&mask(0x130)), Some(0));
    assert_eq!(controller_priority(&mask(0x110)), None);
    assert_eq!(controller_priority(""), Some(1));
    assert!(has_bits(&mask(0x50), 0x50..0x51));
    assert!(!has_bits(&mask(0x51), 0x50..0x51));
}

/// Live polled controller button and analog axis state.
#[derive(Debug, Default)]
pub struct GamepadPoller {
    buttons_down: BTreeSet<String>,
    axes: BTreeMap<String, f32>,
    #[cfg(target_os = "linux")]
    file: Option<std::fs::File>,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    feedback: Option<rumble::Worker>,
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    last_probe: Option<std::time::Instant>,
    #[cfg(target_os = "linux")]
    event: [u8; 8],
    #[cfg(target_os = "linux")]
    event_len: usize,
    #[cfg(target_os = "windows")]
    controller: xinput::Controller,
    #[cfg(target_os = "macos")]
    controller: macos::Controller,
    #[cfg(target_os = "macos")]
    hid: Option<macos::HidBackend>,
}

impl GamepadPoller {
    pub fn new() -> Self {
        let mut poller = Self::default();
        poller.try_connect();
        poller
    }

    /// Trigger controller rumble when supported by the active platform backend.
    ///
    /// Supported on Linux and Windows. On macOS, IOKit HID input is supported
    /// while haptics and rumble remain a no-op.
    pub fn rumble(&self, strength: f32, seconds: f32) {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        if let Some(worker) = &self.feedback {
            worker.send(strength, seconds);
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        let _ = (strength, seconds);
    }

    pub fn buttons_down(&self) -> &BTreeSet<String> {
        &self.buttons_down
    }

    pub fn axes(&self) -> &BTreeMap<String, f32> {
        &self.axes
    }

    #[cfg(target_os = "linux")]
    fn try_connect(&mut self) {
        use std::os::unix::fs::OpenOptionsExt;

        self.last_probe = Some(std::time::Instant::now());
        // Some virtual mice also expose js0. Prefer a device advertising
        // joystick or gamepad buttons, retaining the fallback for older pads.
        let mut candidates: Vec<_> = std::fs::read_dir("/dev/input")
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|entry| {
                entry
                    .file_name()
                    .to_str()?
                    .strip_prefix("js")?
                    .parse::<usize>()
                    .ok()
            })
            .filter_map(|idx| controller_priority(&capabilities(idx, "key")).map(|p| (p, idx)))
            .collect();
        candidates.sort_unstable();
        for (_, idx) in candidates {
            let path = format!("/dev/input/js{idx}");
            if let Ok(file) = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path)
            {
                self.file = Some(file);
                if has_bits(&capabilities(idx, "ff"), 0x50..0x51) {
                    self.feedback = rumble::Worker::connect(idx);
                }
                return;
            }
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    fn try_connect(&mut self) {}

    #[cfg(target_os = "windows")]
    fn try_connect(&mut self) {
        self.poll();
    }

    #[cfg(target_os = "macos")]
    fn try_connect(&mut self) {
        self.poll();
    }

    /// Drain pending non-blocking controller events and update button/axis state.
    #[cfg(target_os = "linux")]
    pub fn poll(&mut self) {
        if self.file.is_none() {
            let should_retry = self
                .last_probe
                .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(2));
            if should_retry {
                self.try_connect();
            }
        }

        let Some(file) = self.file.as_mut() else {
            return;
        };

        let disconnected = drain_events(
            file,
            &mut self.buttons_down,
            &mut self.axes,
            &mut self.event,
            &mut self.event_len,
        );
        if disconnected {
            self.file = None;
            self.feedback = None;
            self.buttons_down.clear();
            self.axes.clear();
            self.event = [0; 8];
            self.event_len = 0;
            self.last_probe = Some(std::time::Instant::now());
        }
    }

    #[cfg(target_os = "windows")]
    pub fn poll(&mut self) {
        if self.controller.index().is_none() {
            if self
                .last_probe
                .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(2))
            {
                return;
            }
            self.last_probe = Some(std::time::Instant::now());
        }
        let previous = self.controller.index();
        self.controller
            .poll(&mut self.buttons_down, &mut self.axes, xinput::read);
        let current = self.controller.index();
        if current != previous {
            // Finish stopping the old slot before a later connection can reuse it.
            self.feedback = None;
            self.last_probe = Some(std::time::Instant::now());
            if let Some(index) = current {
                self.feedback = rumble::Worker::connect(index as usize);
            }
        }
    }

    #[cfg(target_os = "macos")]
    pub fn poll(&mut self) {
        if self.controller.device_id().is_none() {
            if self
                .last_probe
                .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(2))
            {
                return;
            }
            self.last_probe = Some(std::time::Instant::now());
            self.hid = macos::HidBackend::open();
        }
        let previous = self.controller.device_id();
        let hid = &self.hid;
        self.controller
            .poll(&mut self.buttons_down, &mut self.axes, |expected_id| {
                hid.as_ref()?.read(expected_id)
            });
        let current = self.controller.device_id();
        if current.is_none() {
            self.hid = None;
        }
        if current != previous {
            self.last_probe = Some(std::time::Instant::now());
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    pub fn poll(&mut self) {}
}

/// Keep partial events across polls and retry signals without dropping a live device.
#[cfg(any(target_os = "linux", test))]
fn drain_events(
    reader: &mut impl std::io::Read,
    buttons: &mut BTreeSet<String>,
    axes: &mut BTreeMap<String, f32>,
    event: &mut [u8; 8],
    event_len: &mut usize,
) -> bool {
    use std::io::ErrorKind;
    loop {
        match reader.read(&mut event[*event_len..]) {
            Ok(0) => return true,
            Ok(n) => {
                *event_len += n;
                if *event_len < event.len() {
                    continue;
                }
                let value = i16::from_le_bytes([event[4], event[5]]);
                match event[6] & !0x80 {
                    1 => apply_button(buttons, event[7], value != 0),
                    2 => apply_axis(buttons, axes, event[7], value),
                    _ => {}
                }
                *event_len = 0;
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => return false,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return true,
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn apply_button(buttons: &mut BTreeSet<String>, number: u8, pressed: bool) {
    let name = match number {
        0 => "GamepadSouth",
        1 => "GamepadEast",
        2 => "GamepadWest",
        3 => "GamepadNorth",
        4 => "GamepadLB",
        5 => "GamepadRB",
        6 => "GamepadBack",
        7 => "GamepadStart",
        8 => "GamepadHome",
        9 => "GamepadL3",
        10 => "GamepadR3",
        _ => return,
    };
    if pressed {
        buttons.insert(name.to_string());
    } else {
        buttons.remove(name);
    }
}

#[cfg(any(target_os = "linux", test))]
fn apply_axis(
    buttons: &mut BTreeSet<String>,
    axes: &mut BTreeMap<String, f32>,
    number: u8,
    raw: i16,
) {
    let norm = (raw as f32 / i16::MAX as f32).clamp(-1.0, 1.0);
    let deadzoned = if norm.abs() < 0.15 { 0.0 } else { norm };
    match number {
        0 => {
            axes.insert("gamepad_lx".into(), deadzoned);
        }
        1 => {
            axes.insert("gamepad_ly".into(), -deadzoned);
        }
        2 => {
            axes.insert("gamepad_lt".into(), ((norm + 1.0) * 0.5).clamp(0.0, 1.0));
        }
        3 => {
            axes.insert("gamepad_rx".into(), deadzoned);
        }
        4 => {
            axes.insert("gamepad_ry".into(), -deadzoned);
        }
        5 => {
            axes.insert("gamepad_rt".into(), ((norm + 1.0) * 0.5).clamp(0.0, 1.0));
        }
        6 => {
            if norm < -0.5 {
                buttons.insert("GamepadDPadLeft".into());
                buttons.remove("GamepadDPadRight");
            } else if norm > 0.5 {
                buttons.insert("GamepadDPadRight".into());
                buttons.remove("GamepadDPadLeft");
            } else {
                buttons.remove("GamepadDPadLeft");
                buttons.remove("GamepadDPadRight");
            }
        }
        7 => {
            if norm < -0.5 {
                buttons.insert("GamepadDPadUp".into());
                buttons.remove("GamepadDPadDown");
            } else if norm > 0.5 {
                buttons.insert("GamepadDPadDown".into());
                buttons.remove("GamepadDPadUp");
            } else {
                buttons.remove("GamepadDPadUp");
                buttons.remove("GamepadDPadDown");
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_events_and_signals_preserve_a_live_controller() {
        use std::io::{Error, ErrorKind, Read};
        struct Chunks(Vec<Result<Vec<u8>, ErrorKind>>);
        impl Read for Chunks {
            fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
                match self.0.remove(0) {
                    Ok(bytes) => {
                        output[..bytes.len()].copy_from_slice(&bytes);
                        Ok(bytes.len())
                    }
                    Err(kind) => Err(Error::from(kind)),
                }
            }
        }
        let mut buttons = BTreeSet::new();
        let mut axes = BTreeMap::new();
        let mut event = [0; 8];
        let mut len = 0;
        let mut reader = Chunks(vec![
            Err(ErrorKind::Interrupted),
            Ok(vec![0, 0, 0]),
            Err(ErrorKind::WouldBlock),
        ]);
        assert!(!drain_events(
            &mut reader,
            &mut buttons,
            &mut axes,
            &mut event,
            &mut len
        ));
        assert_eq!(len, 3);
        let mut reader = Chunks(vec![Ok(vec![0, 1, 0, 0x81, 0]), Err(ErrorKind::WouldBlock)]);
        assert!(!drain_events(
            &mut reader,
            &mut buttons,
            &mut axes,
            &mut event,
            &mut len
        ));
        assert!(buttons.contains("GamepadSouth"));
        assert_eq!(len, 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn hot_unplug_clears_all_state_and_reconnection_starts_clean() {
        use std::io::Write;
        use std::os::{fd::OwnedFd, unix::net::UnixStream};
        fn connect(pad: &mut GamepadPoller) -> UnixStream {
            let (reader, writer) = UnixStream::pair().unwrap();
            reader.set_nonblocking(true).unwrap();
            pad.file = Some(std::fs::File::from(OwnedFd::from(reader)));
            pad.last_probe = Some(std::time::Instant::now());
            writer
        }
        let mut pad = GamepadPoller::default();
        let mut device = connect(&mut pad);
        device
            .write_all(&[0, 0, 0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 255, 127, 2, 0])
            .unwrap();
        pad.poll();
        assert!(pad.buttons_down().contains("GamepadSouth"));
        assert_eq!(pad.axes()["gamepad_lx"], 1.0);
        device.write_all(&[0, 0, 0]).unwrap();
        pad.poll();
        assert_eq!(pad.event_len, 3);
        drop(device);
        pad.poll();
        assert!(pad.file.is_none());
        assert!(pad.buttons_down().is_empty());
        assert!(pad.axes().is_empty());
        assert_eq!(pad.event_len, 0);
        let mut device = connect(&mut pad);
        device.write_all(&[0, 0, 0, 0, 1, 0, 0x81, 1]).unwrap();
        pad.poll();
        assert!(pad.buttons_down().contains("GamepadEast"));
        assert!(!pad.buttons_down().contains("GamepadSouth"));
        assert!(pad.axes().is_empty());
    }

    #[test]
    fn gamepad_mapping_applies_deadzone_and_dpad_buttons() {
        let mut buttons = BTreeSet::new();
        let mut axes = BTreeMap::new();
        apply_button(&mut buttons, 0, true);
        assert!(buttons.contains("GamepadSouth"));
        apply_button(&mut buttons, 0, false);
        assert!(!buttons.contains("GamepadSouth"));

        apply_axis(&mut buttons, &mut axes, 0, 1000);
        assert_eq!(axes["gamepad_lx"], 0.0);
        apply_axis(&mut buttons, &mut axes, 0, 20_000);
        assert!(axes["gamepad_lx"] > 0.5);

        apply_axis(&mut buttons, &mut axes, 6, -32_767);
        assert!(buttons.contains("GamepadDPadLeft"));
        apply_axis(&mut buttons, &mut axes, 6, 0);
        assert!(!buttons.contains("GamepadDPadLeft"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_poller_new_poll_and_rumble_do_not_crash() {
        let mut pad = GamepadPoller::new();
        pad.poll();
        pad.rumble(0.5, 0.25);
        pad.poll();
    }
}

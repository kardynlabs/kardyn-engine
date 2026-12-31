//! Deterministic input state, mouse/gamepad support, recording, and replay logs.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum InputError {
    #[error("failed to read input log {path}: {source}")]
    Read {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to write input log {path}: {source}")]
    Write {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse input log JSON: {0}")]
    Json(#[from] serde_json::Error),
}

/// Maximum committed UTF-8 bytes delivered in one simulation tick.
pub const MAX_TEXT_INPUT_BYTES: usize = 4096;

/// Append printable committed text without splitting UTF-8 code points.
pub fn append_text_input(target: &mut String, text: &str) {
    for ch in text.chars().filter(|ch| !ch.is_control()) {
        if target.len() + ch.len_utf8() > MAX_TEXT_INPUT_BYTES {
            break;
        }
        target.push(ch);
    }
}

fn default_mouse_pos() -> [f32; 2] {
    [0.5, 0.5]
}

fn is_default_mouse_pos(pos: &[f32; 2]) -> bool {
    pos[0].to_bits() == 0.5f32.to_bits() && pos[1].to_bits() == 0.5f32.to_bits()
}

fn is_zero_scroll(scroll: &[f32; 2]) -> bool {
    scroll[0] == 0.0 && scroll[1] == 0.0
}

/// Snapshot of held keys, analog axes, mouse coordinates, and wheel scroll active starting at `tick`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputFrame {
    pub tick: u64,
    #[serde(default)]
    pub keys_down: BTreeSet<String>,
    #[serde(default)]
    pub axes: BTreeMap<String, f32>,
    #[serde(
        default = "default_mouse_pos",
        skip_serializing_if = "is_default_mouse_pos"
    )]
    pub mouse_pos: [f32; 2],
    #[serde(default, skip_serializing_if = "is_zero_scroll")]
    pub scroll_delta: [f32; 2],
}

mod profiles;
pub use profiles::InputProfiles;

pub type ActionBindings = BTreeMap<String, Vec<String>>;

/// Sparse keyframe-based input log for deterministic replay.
///
/// Each frame stays active from `frame.tick` until the next frame's tick.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputLog {
    pub scene: String,
    pub seed: u64,
    pub fixed_dt: f32,
    #[serde(default)]
    pub frames: Vec<InputFrame>,
    /// Resolved controls only. Older logs use the scene's default bindings.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bindings: BTreeMap<u64, ActionBindings>,
    /// Committed text events at exact ticks, never held across sparse keyframes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub text: BTreeMap<u64, String>,
}

impl InputLog {
    pub fn new(scene: impl Into<String>, seed: u64, fixed_dt: f32) -> Self {
        Self {
            scene: scene.into(),
            seed,
            fixed_dt,
            frames: Vec::new(),
            bindings: BTreeMap::new(),
            text: BTreeMap::new(),
        }
    }

    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, InputError> {
        let path = path.as_ref();
        let raw = std::fs::read_to_string(path).map_err(|source| InputError::Read {
            path: path.display().to_string(),
            source,
        })?;
        let mut log: Self = serde_json::from_str(&raw)?;
        log.frames.sort_by_key(|f| f.tick);
        Ok(log)
    }

    pub fn to_file(&self, path: impl AsRef<Path>) -> Result<(), InputError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|source| InputError::Write {
                path: path.display().to_string(),
                source,
            })?;
        }
        let body = serde_json::to_string_pretty(self)?;
        std::fs::write(path, body).map_err(|source| InputError::Write {
            path: path.display().to_string(),
            source,
        })
    }

    /// Record a keyframe if keys or axes changed since the previous keyframe.
    pub fn record_if_changed(
        &mut self,
        tick: u64,
        keys_down: &BTreeSet<String>,
        axes: &BTreeMap<String, f32>,
    ) {
        self.record_full_if_changed(tick, keys_down, axes, default_mouse_pos(), [0.0, 0.0]);
    }

    /// Record a keyframe if keys, axes, mouse position, or wheel scroll changed since the previous keyframe.
    pub fn record_full_if_changed(
        &mut self,
        tick: u64,
        keys_down: &BTreeSet<String>,
        axes: &BTreeMap<String, f32>,
        mouse_pos: [f32; 2],
        scroll_delta: [f32; 2],
    ) {
        if let Some(last) = self.frames.last()
            && &last.keys_down == keys_down
            && &last.axes == axes
            && last.mouse_pos[0].to_bits() == mouse_pos[0].to_bits()
            && last.mouse_pos[1].to_bits() == mouse_pos[1].to_bits()
            && last.scroll_delta[0].to_bits() == scroll_delta[0].to_bits()
            && last.scroll_delta[1].to_bits() == scroll_delta[1].to_bits()
        {
            return;
        }
        self.frames.push(InputFrame {
            tick,
            keys_down: keys_down.clone(),
            axes: axes.clone(),
            mouse_pos,
            scroll_delta,
        });
    }

    /// Store only changes. Avoid copying unrelated settings into shareable logs.
    pub fn record_bindings(&mut self, tick: u64, input: &InputState) {
        let changed = match self.bindings.last_key_value() {
            None => !input.bindings.is_empty(),
            Some((_, last)) => *last != input.bindings,
        };
        if changed {
            self.bindings.insert(tick, input.bindings.clone());
        }
    }

    /// Reapply the active map after a scene transition or a change in local preferences.
    pub fn apply_bindings(&self, tick: u64, input: &mut InputState) -> bool {
        let Some((_, active)) = self.bindings.range(..=tick).next_back() else {
            return true;
        };
        if *active != input.bindings {
            if active.len() > 256
                || active.iter().any(|(action, keys)| {
                    keys.is_empty() || !InputState::valid_binding(action, keys)
                })
            {
                return false;
            }
            input.bindings.clone_from(active);
        }
        true
    }

    /// Record a tick's accepted text, including identical text on adjacent ticks.
    pub fn record_text(&mut self, tick: u64, text: &str) {
        let mut accepted = String::new();
        append_text_input(&mut accepted, text);
        if accepted.is_empty() {
            self.text.remove(&tick);
        } else {
            self.text.insert(tick, accepted);
        }
    }

    pub fn sample_text(&self, tick: u64) -> &str {
        self.text.get(&tick).map(String::as_str).unwrap_or("")
    }

    /// Return the active keyframe at `tick` (latest frame with `frame.tick <= tick`).
    pub fn sample(&self, tick: u64) -> Option<&InputFrame> {
        let idx = self.frames.partition_point(|f| f.tick <= tick);
        idx.checked_sub(1).map(|i| &self.frames[i])
    }
}

/// Normalize a mouse button name (`"left"`, `"right"`, `"middle"`, or raw `"MouseLeft"`).
pub fn normalize_mouse_button(button: &str) -> &str {
    match button {
        "left" | "MouseLeft" => "MouseLeft",
        "right" | "MouseRight" => "MouseRight",
        "middle" | "MouseMiddle" => "MouseMiddle",
        other => other,
    }
}

/// Per-tick input state with edge detection (`pressed`, `released`), mouse state, and virtual axes.
#[derive(Debug, Clone, PartialEq)]
pub struct InputState {
    bindings: ActionBindings,
    profiles: BTreeMap<String, ActionBindings>,
    active_profile: String,
    resynced_actions: BTreeSet<String>,
    current_keys: BTreeSet<String>,
    previous_keys: BTreeSet<String>,
    axes: BTreeMap<String, f32>,
    current_mouse_pos: [f32; 2],
    previous_mouse_pos: [f32; 2],
    scroll_delta: [f32; 2],
    text_input: String,
    gameplay_suppressed: bool,
    gameplay_prepared: bool,
    gameplay_keys: Option<BTreeSet<String>>,
    previous_gameplay_keys: Option<BTreeSet<String>>,
    captured_keys: BTreeSet<String>,
}

impl Default for InputState {
    fn default() -> Self {
        Self {
            bindings: BTreeMap::new(),
            profiles: [("default".into(), BTreeMap::new())].into(),
            active_profile: "default".into(),
            resynced_actions: BTreeSet::new(),
            current_keys: BTreeSet::new(),
            previous_keys: BTreeSet::new(),
            axes: BTreeMap::new(),
            current_mouse_pos: default_mouse_pos(),
            previous_mouse_pos: default_mouse_pos(),
            scroll_delta: [0.0, 0.0],
            text_input: String::new(),
            gameplay_suppressed: false,
            gameplay_prepared: false,
            gameplay_keys: None,
            previous_gameplay_keys: None,
            captured_keys: BTreeSet::new(),
        }
    }
}

impl InputState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Start a scene with held controls, without replaying the source tick's
    /// edges, text or motion. Editor captures last until physical release.
    pub fn for_scene_transition(&self) -> Self {
        Self {
            current_keys: self.current_keys.clone(),
            previous_keys: self.current_keys.clone(),
            current_mouse_pos: self.current_mouse_pos,
            previous_mouse_pos: self.current_mouse_pos,
            gameplay_prepared: true,
            gameplay_keys: self.gameplay_keys.clone(),
            previous_gameplay_keys: self.gameplay_keys.clone(),
            captured_keys: self.captured_keys.clone(),
            ..Self::default()
        }
    }

    /// Advance input state by one simulation tick with newly active keys and axes.
    pub fn advance(&mut self, keys_down: BTreeSet<String>, axes: BTreeMap<String, f32>) {
        self.advance_full(keys_down, axes, self.current_mouse_pos, [0.0, 0.0]);
    }

    /// Advance input state including normalized mouse position `[0..1, 0..1]` and scroll delta.
    pub fn advance_full(
        &mut self,
        keys_down: BTreeSet<String>,
        axes: BTreeMap<String, f32>,
        mouse_pos: [f32; 2],
        scroll_delta: [f32; 2],
    ) {
        self.text_input.clear();
        self.gameplay_suppressed = false;
        self.gameplay_prepared = false;
        let next_gameplay_keys = if self.captured_keys.is_empty() {
            None
        } else {
            self.captured_keys.retain(|key| keys_down.contains(key));
            if self.captured_keys.is_empty() {
                None
            } else if keys_down.len() == self.captured_keys.len() {
                Some(BTreeSet::new())
            } else {
                Some(keys_down.difference(&self.captured_keys).cloned().collect())
            }
        };
        self.previous_gameplay_keys =
            std::mem::replace(&mut self.gameplay_keys, next_gameplay_keys);
        self.resynced_actions.clear();
        self.previous_keys = std::mem::replace(&mut self.current_keys, keys_down);
        self.axes = axes;
        self.previous_mouse_pos = self.current_mouse_pos;
        self.current_mouse_pos = [
            if mouse_pos[0].is_finite() {
                mouse_pos[0].clamp(0.0, 1.0)
            } else {
                self.current_mouse_pos[0]
            },
            if mouse_pos[1].is_finite() {
                mouse_pos[1].clamp(0.0, 1.0)
            } else {
                self.current_mouse_pos[1]
            },
        ];
        self.scroll_delta = [
            if scroll_delta[0].is_finite() {
                scroll_delta[0]
            } else {
                0.0
            },
            if scroll_delta[1].is_finite() {
                scroll_delta[1]
            } else {
                0.0
            },
        ];
    }

    /// Committed text accepted during this tick. Cleared on every advance.
    pub fn text_input(&self) -> &str {
        &self.text_input
    }

    /// Set this tick's text after advancing input, applying the native input bound.
    pub fn set_text_input(&mut self, text: &str) {
        self.text_input.clear();
        append_text_input(&mut self.text_input, text);
    }

    /// Consume editor controls before gameplay scripts inspect input.
    pub fn suppress_gameplay_input(&mut self) {
        self.gameplay_suppressed = true;
        for key in &self.current_keys {
            if !self.captured_keys.contains(key) {
                self.captured_keys.insert(key.clone());
            }
        }
        self.gameplay_keys = Some(BTreeSet::new());
        self.previous_gameplay_keys = Some(BTreeSet::new());
        self.axes.retain(|name, _| {
            matches!(
                name.as_str(),
                "uiWidth"
                    | "uiHeight"
                    | "uiScale"
                    | "uiInsetLeft"
                    | "uiInsetTop"
                    | "uiInsetRight"
                    | "uiInsetBottom"
            )
        });
    }

    /// Switch from physical menu input to gameplay history after menu processing.
    /// Controls consumed by an editor remain captured until physically released.
    pub fn prepare_gameplay_input(&mut self) {
        self.gameplay_prepared = true;
    }

    fn active_keys(&self) -> &BTreeSet<String> {
        if self.gameplay_prepared {
            self.gameplay_keys.as_ref().unwrap_or(&self.current_keys)
        } else {
            &self.current_keys
        }
    }

    fn prior_keys(&self) -> &BTreeSet<String> {
        if self.gameplay_prepared {
            self.previous_gameplay_keys
                .as_ref()
                .unwrap_or(&self.previous_keys)
        } else {
            &self.previous_keys
        }
    }

    fn valid_binding(action: &str, keys: &[String]) -> bool {
        !action.is_empty()
            && action.len() <= 64
            && keys.len() <= 16
            && keys.iter().all(|k| !k.is_empty() && k.len() <= 64)
    }

    /// Replace a binding and resynchronize its edges for this tick.
    /// Empty bindings remove the action. Invalid changes leave state intact.
    pub fn bind_action(&mut self, action: String, keys: Vec<String>) -> bool {
        if !Self::valid_binding(&action, &keys) {
            return false;
        }
        if !keys.is_empty() && self.bindings.len() >= 256 && !self.bindings.contains_key(&action) {
            return false;
        }
        let changed = self.bindings.get(&action).map(Vec::as_slice).unwrap_or(&[]) != keys;
        if changed {
            self.resynced_actions.insert(action.clone());
        }
        if keys.is_empty() {
            self.bindings.remove(&action);
        } else {
            self.bindings.insert(action, keys);
        }
        true
    }

    /// Held now and on the preceding tick, aggregated over all bound devices.
    pub fn action_state(&self, action: &str) -> (bool, bool) {
        if self.gameplay_suppressed {
            return (false, false);
        }
        let Some(keys) = self.bindings.get(action) else {
            return (false, false);
        };
        let now = keys.iter().any(|k| self.active_keys().contains(k));
        let previous = if self.resynced_actions.contains(action) {
            now
        } else {
            keys.iter().any(|k| self.prior_keys().contains(k))
        };
        (now, previous)
    }

    pub fn is_key_down(&self, key: &str) -> bool {
        !self.gameplay_suppressed && self.active_keys().contains(key)
    }

    pub fn was_key_pressed(&self, key: &str) -> bool {
        !self.gameplay_suppressed
            && self.active_keys().contains(key)
            && !self.prior_keys().contains(key)
    }

    pub fn was_key_released(&self, key: &str) -> bool {
        !self.gameplay_suppressed
            && !self.active_keys().contains(key)
            && self.prior_keys().contains(key)
    }

    pub fn is_mouse_down(&self, button: &str) -> bool {
        self.is_key_down(normalize_mouse_button(button))
    }

    pub fn was_mouse_pressed(&self, button: &str) -> bool {
        self.was_key_pressed(normalize_mouse_button(button))
    }

    pub fn was_mouse_released(&self, button: &str) -> bool {
        self.was_key_released(normalize_mouse_button(button))
    }

    pub fn mouse_position(&self) -> [f32; 2] {
        self.current_mouse_pos
    }

    pub fn mouse_delta(&self) -> [f32; 2] {
        if self.gameplay_suppressed {
            return [0.0; 2];
        }
        [
            self.current_mouse_pos[0] - self.previous_mouse_pos[0],
            self.current_mouse_pos[1] - self.previous_mouse_pos[1],
        ]
    }

    pub fn scroll_delta(&self) -> [f32; 2] {
        if self.gameplay_suppressed {
            [0.0; 2]
        } else {
            self.scroll_delta
        }
    }

    pub fn keys_down(&self) -> &BTreeSet<String> {
        static EMPTY: BTreeSet<String> = BTreeSet::new();
        if self.gameplay_suppressed {
            &EMPTY
        } else {
            self.active_keys()
        }
    }

    pub fn axes(&self) -> &BTreeMap<String, f32> {
        &self.axes
    }

    /// Read a named axis, falling back to virtual WASD/Arrow/Gamepad axes for `"horizontal"` and `"vertical"`.
    pub fn axis(&self, name: &str) -> f32 {
        if self.gameplay_suppressed {
            return 0.0;
        }
        if let Some(&v) = self.axes.get(name) {
            return v.clamp(-1.0, 1.0);
        }
        match name {
            "horizontal" => {
                let right = self.is_key_down("KeyD")
                    || self.is_key_down("ArrowRight")
                    || self.is_key_down("GamepadDPadRight");
                let left = self.is_key_down("KeyA")
                    || self.is_key_down("ArrowLeft")
                    || self.is_key_down("GamepadDPadLeft");
                (right as i32 - left as i32) as f32
            }
            "vertical" => {
                let up = self.is_key_down("KeyW")
                    || self.is_key_down("ArrowUp")
                    || self.is_key_down("GamepadDPadUp");
                let down = self.is_key_down("KeyS")
                    || self.is_key_down("ArrowDown")
                    || self.is_key_down("GamepadDPadDown");
                (up as i32 - down as i32) as f32
            }
            _ => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_input_is_bounded_unicode_filtered_and_never_sticky() {
        let mut input = InputState::new();
        input.set_text_input("a\n\r\t\u{7f}é🙂漢");
        assert_eq!(input.text_input(), "aé🙂漢");
        input.set_text_input(&"🙂".repeat(MAX_TEXT_INPUT_BYTES));
        assert_eq!(input.text_input().len(), MAX_TEXT_INPUT_BYTES);
        input.advance(BTreeSet::new(), BTreeMap::new());
        assert!(input.text_input().is_empty());
        let mut log: InputLog =
            serde_json::from_str(r#"{"scene":"old","seed":1,"fixed_dt":0.02,"frames":[]}"#)
                .unwrap();
        assert_eq!(log.sample_text(1), "");
        assert!(!serde_json::to_string(&log).unwrap().contains("text"));
        log.record_text(1, "é");
        log.record_text(2, "é");
        assert_eq!(log.text.len(), 2);
        assert_eq!(log.sample_text(3), "");
    }

    #[test]
    fn text_input_gameplay_mask_preserves_physical_edges() {
        let mut input = InputState::new();
        input.advance(
            ["Tab".into()].into(),
            [("uiInsetLeft".into(), 20.), ("horizontal".into(), 1.)].into(),
        );
        assert!(input.was_key_pressed("Tab"));
        input.suppress_gameplay_input();
        assert!(!input.was_key_pressed("Tab"));
        assert!(input.keys_down().is_empty());
        assert_eq!(input.axes().get("uiInsetLeft"), Some(&20.));
        assert!(!input.axes().contains_key("horizontal"));
        input.advance(["Tab".into()].into(), BTreeMap::new());
        assert!(input.is_key_down("Tab"));
        assert!(!input.was_key_pressed("Tab"));
        input.advance(BTreeSet::new(), BTreeMap::new());
        assert!(input.was_key_released("Tab"));
    }

    #[test]
    fn text_input_capture_preserves_menu_edges_and_blocks_gameplay_until_release() {
        let mut input = InputState::new();
        input.bind_action("jump".into(), vec!["Space".into(), "GamepadSouth".into()]);
        for keys in [
            vec!["Space", "MouseLeft"],
            vec!["Space", "MouseLeft", "Tab"],
        ] {
            input.advance(
                keys.into_iter().map(str::to_owned).collect(),
                BTreeMap::new(),
            );
            input.suppress_gameplay_input();
            input.prepare_gameplay_input();
            assert_eq!(input.action_state("jump"), (false, false));
        }
        input.advance(
            ["Space".into(), "MouseLeft".into(), "Tab".into()].into(),
            BTreeMap::new(),
        );
        assert!(input.is_key_down("Tab"));
        assert!(!input.was_key_pressed("Tab"));
        input.prepare_gameplay_input();
        assert!(input.keys_down().is_empty());
        assert_eq!(input.action_state("jump"), (false, false));
        assert!(!input.is_mouse_down("left"));
        input.advance(BTreeSet::new(), BTreeMap::new());
        input.prepare_gameplay_input();
        assert!(!input.was_key_released("Space"));
        assert!(!input.was_mouse_released("left"));
        assert_eq!(input.action_state("jump"), (false, false));
        input.advance(["GamepadSouth".into()].into(), BTreeMap::new());
        input.prepare_gameplay_input();
        assert_eq!(input.action_state("jump"), (true, false));
    }

    #[test]
    fn mixed_captured_and_uncaptured_keys_preserve_edges_independently() {
        let mut input = InputState::new();
        input.bind_action("jump".into(), vec!["Space".into()]);
        input.bind_action("dash".into(), vec!["KeyD".into()]);

        // Space is held during editing and becomes captured.
        input.advance(["Space".into()].into(), BTreeMap::new());
        input.suppress_gameplay_input();
        input.prepare_gameplay_input();
        assert_eq!(input.action_state("jump"), (false, false));

        // Editing ends while Space stays held and KeyD is newly pressed.
        input.advance(["Space".into(), "KeyD".into()].into(), BTreeMap::new());
        assert!(input.is_key_down("Space"));
        assert!(!input.was_key_pressed("Space"));
        assert!(input.was_key_pressed("KeyD"));
        input.prepare_gameplay_input();
        assert_eq!(input.action_state("jump"), (false, false));
        assert_eq!(input.action_state("dash"), (true, false));

        // Both Space (captured) and KeyD (uncaptured) are released together.
        input.advance(BTreeSet::new(), BTreeMap::new());
        assert!(input.was_key_released("Space"));
        assert!(input.was_key_released("KeyD"));
        input.prepare_gameplay_input();
        assert!(!input.was_key_released("Space"));
        assert!(input.was_key_released("KeyD"));
        assert_eq!(input.action_state("jump"), (false, false));
        assert_eq!(input.action_state("dash"), (false, true));

        // Normal gameplay resumes cleanly once all captured keys are released.
        input.advance(["Space".into()].into(), BTreeMap::new());
        input.prepare_gameplay_input();
        assert_eq!(input.action_state("jump"), (true, false));
        input.advance(BTreeSet::new(), BTreeMap::new());
        input.prepare_gameplay_input();
        assert!(input.was_key_released("Space"));
        assert_eq!(input.action_state("jump"), (false, true));
    }

    #[test]
    fn recorded_bindings_are_sparse_and_invalid_replacements_leave_controls_intact() {
        let mut input = InputState::new();
        let mut log = InputLog::new("demo", 1, 1. / 60.);
        log.record_bindings(1, &input);
        assert!(!serde_json::to_string(&log).unwrap().contains("bindings"));
        assert!(input.bind_action("jump".into(), vec!["KeyJ".into()]));
        log.record_bindings(2, &input);
        log.record_bindings(3, &input);
        assert!(input.bind_action("jump".into(), vec![]));
        log.record_bindings(4, &input);
        assert_eq!(log.bindings.len(), 2);
        let mut restored: InputLog =
            serde_json::from_str(&serde_json::to_string(&log).unwrap()).unwrap();
        input.advance(["KeyJ".into()].into(), BTreeMap::new());
        assert!(restored.apply_bindings(3, &mut input));
        assert_eq!(input.action_state("jump"), (true, false));
        restored
            .bindings
            .insert(5, [("jump".into(), vec!["".into()])].into());
        assert!(!restored.apply_bindings(5, &mut input));
        assert_eq!(input.action_state("jump"), (true, false));
        assert!(restored.apply_bindings(4, &mut input));
        assert_eq!(input.action_state("jump"), (false, false));
    }

    #[test]
    fn scene_transition_keeps_editor_capture_until_release() {
        let mut input = InputState::new();
        let held = || ["GamepadSouth".to_owned()].into();
        input.advance(held(), BTreeMap::new());
        input.set_text_input("abc");
        input.suppress_gameplay_input();
        input.prepare_gameplay_input();

        let mut next = input.for_scene_transition();
        assert!(next.text_input().is_empty());
        assert!(!next.is_key_down("GamepadSouth"));
        next.advance(held(), BTreeMap::new());
        next.prepare_gameplay_input();
        assert!(!next.is_key_down("GamepadSouth"));
        next.advance(BTreeSet::new(), BTreeMap::new());
        next.prepare_gameplay_input();
        assert!(!next.was_key_released("GamepadSouth"));
        next.advance(held(), BTreeMap::new());
        next.prepare_gameplay_input();
        assert!(next.was_key_pressed("GamepadSouth"));
    }

    #[test]
    fn actions_aggregate_edges_across_devices_and_rebinding() {
        let mut input = InputState::new();
        assert!(input.bind_action("jump".into(), vec!["Space".into(), "GamepadSouth".into()]));
        for (key, state) in [
            ("Space", (true, false)),
            ("GamepadSouth", (true, true)),
            ("MouseLeft", (false, true)),
        ] {
            input.advance([key.to_string()].into(), BTreeMap::new());
            assert_eq!(input.action_state("jump"), state);
        }
        input.advance(["MouseLeft".to_string()].into(), BTreeMap::new());
        assert!(input.bind_action("jump".into(), vec!["MouseLeft".into()]));
        assert!(!input.bind_action("jump".into(), vec!["".into()]));
        assert_eq!(input.action_state("jump"), (true, true));
        assert!(input.bind_action("jump".into(), vec![]));
        assert_eq!(input.action_state("jump"), (false, false));
    }

    #[test]
    fn keyframe_recording_and_edge_detection() {
        let mut log = InputLog::new("demo", 1, 1.0 / 60.0);
        let mut keys = BTreeSet::new();
        let axes = BTreeMap::new();

        keys.insert("KeyD".to_string());
        log.record_if_changed(5, &keys, &axes);
        log.record_if_changed(6, &keys, &axes); // unchanged -> skipped
        assert_eq!(log.frames.len(), 1);

        keys.insert("Space".to_string());
        keys.insert("MouseLeft".to_string());
        log.record_full_if_changed(10, &keys, &axes, [0.25, 0.75], [0.0, 1.0]);
        keys.clear();
        log.record_full_if_changed(20, &keys, &axes, [0.5, 0.75], [0.0, 0.0]);
        assert_eq!(log.frames.len(), 3);

        let mut state = InputState::new();
        for tick in 1..=22 {
            let (k, a, mp, sc) = log
                .sample(tick)
                .map(|f| {
                    (
                        f.keys_down.clone(),
                        f.axes.clone(),
                        f.mouse_pos,
                        f.scroll_delta,
                    )
                })
                .unwrap_or_else(|| (BTreeSet::new(), BTreeMap::new(), [0.5, 0.5], [0.0, 0.0]));
            state.advance_full(k, a, mp, sc);
            if tick == 4 {
                assert!(!state.is_key_down("KeyD"));
                assert_eq!(state.axis("horizontal"), 0.0);
            } else if tick == 5 {
                assert!(state.was_key_pressed("KeyD"));
                assert_eq!(state.axis("horizontal"), 1.0);
            } else if tick == 6 {
                assert!(!state.was_key_pressed("KeyD"));
                assert!(state.is_key_down("KeyD"));
            } else if tick == 10 {
                assert!(state.was_key_pressed("Space"));
                assert!(state.was_mouse_pressed("left"));
                assert_eq!(state.mouse_position(), [0.25, 0.75]);
                assert_eq!(state.mouse_delta(), [-0.25, 0.25]);
                assert_eq!(state.scroll_delta(), [0.0, 1.0]);
            } else if tick == 20 {
                assert!(state.was_key_released("KeyD"));
                assert!(state.was_key_released("Space"));
                assert!(state.was_mouse_released("left"));
                assert_eq!(state.mouse_delta(), [0.25, 0.0]);
            }
        }
    }
}

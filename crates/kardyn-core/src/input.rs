//! Deterministic input state, recording, and replay logs.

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

/// Snapshot of held keys and analog axes active starting at `tick`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputFrame {
    pub tick: u64,
    #[serde(default)]
    pub keys_down: BTreeSet<String>,
    #[serde(default)]
    pub axes: BTreeMap<String, f32>,
}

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
}

impl InputLog {
    pub fn new(scene: impl Into<String>, seed: u64, fixed_dt: f32) -> Self {
        Self {
            scene: scene.into(),
            seed,
            fixed_dt,
            frames: Vec::new(),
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

    /// Record a keyframe if the input state changed since the previous keyframe.
    pub fn record_if_changed(
        &mut self,
        tick: u64,
        keys_down: &BTreeSet<String>,
        axes: &BTreeMap<String, f32>,
    ) {
        if let Some(last) = self.frames.last()
            && &last.keys_down == keys_down
            && &last.axes == axes
        {
            return;
        }
        self.frames.push(InputFrame {
            tick,
            keys_down: keys_down.clone(),
            axes: axes.clone(),
        });
    }

    /// Return the active keyframe at `tick` (latest frame with `frame.tick <= tick`).
    pub fn sample(&self, tick: u64) -> Option<&InputFrame> {
        let idx = self.frames.partition_point(|f| f.tick <= tick);
        idx.checked_sub(1).map(|i| &self.frames[i])
    }
}

/// Per-tick input state with edge detection (`pressed`, `released`) and virtual axes.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct InputState {
    current_keys: BTreeSet<String>,
    previous_keys: BTreeSet<String>,
    axes: BTreeMap<String, f32>,
}

impl InputState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Advance input state by one simulation tick with the newly active keys and axes.
    pub fn advance(&mut self, keys_down: BTreeSet<String>, axes: BTreeMap<String, f32>) {
        self.previous_keys = std::mem::replace(&mut self.current_keys, keys_down);
        self.axes = axes;
    }

    pub fn is_key_down(&self, key: &str) -> bool {
        self.current_keys.contains(key)
    }

    pub fn was_key_pressed(&self, key: &str) -> bool {
        self.current_keys.contains(key) && !self.previous_keys.contains(key)
    }

    pub fn was_key_released(&self, key: &str) -> bool {
        !self.current_keys.contains(key) && self.previous_keys.contains(key)
    }

    pub fn keys_down(&self) -> &BTreeSet<String> {
        &self.current_keys
    }

    pub fn axes(&self) -> &BTreeMap<String, f32> {
        &self.axes
    }

    /// Read a named axis, falling back to virtual WASD/Arrow axes for `"horizontal"` and `"vertical"`.
    pub fn axis(&self, name: &str) -> f32 {
        if let Some(&v) = self.axes.get(name) {
            return v.clamp(-1.0, 1.0);
        }
        match name {
            "horizontal" => {
                let right = self.is_key_down("KeyD") || self.is_key_down("ArrowRight");
                let left = self.is_key_down("KeyA") || self.is_key_down("ArrowLeft");
                (right as i32 - left as i32) as f32
            }
            "vertical" => {
                let up = self.is_key_down("KeyW") || self.is_key_down("ArrowUp");
                let down = self.is_key_down("KeyS") || self.is_key_down("ArrowDown");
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
    fn keyframe_recording_and_edge_detection() {
        let mut log = InputLog::new("demo", 1, 1.0 / 60.0);
        let mut keys = BTreeSet::new();
        let axes = BTreeMap::new();

        keys.insert("KeyD".to_string());
        log.record_if_changed(5, &keys, &axes);
        log.record_if_changed(6, &keys, &axes); // unchanged -> skipped
        assert_eq!(log.frames.len(), 1);

        keys.insert("Space".to_string());
        log.record_if_changed(10, &keys, &axes);
        keys.clear();
        log.record_if_changed(20, &keys, &axes);
        assert_eq!(log.frames.len(), 3);

        let mut state = InputState::new();
        for tick in 1..=22 {
            let (k, a) = log
                .sample(tick)
                .map(|f| (f.keys_down.clone(), f.axes.clone()))
                .unwrap_or_default();
            state.advance(k, a);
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
            } else if tick == 20 {
                assert!(state.was_key_released("KeyD"));
                assert!(state.was_key_released("Space"));
            }
        }
    }
}

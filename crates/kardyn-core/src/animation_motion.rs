//! Per-entity animation cues, looping sync markers and extracted translation.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cue {
    pub name: String,
    pub time: f32,
}

impl PartialEq for Cue {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.time.to_bits() == other.time.to_bits()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timeline {
    #[serde(default)]
    pub events: Vec<Cue>,
    #[serde(default)]
    pub markers: Vec<Cue>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootTrack {
    pub node: String,
    #[serde(default)]
    pub vertical: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionSpec {
    pub root: Option<RootTrack>,
    #[serde(default)]
    pub clips: BTreeMap<String, Timeline>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimationEvent {
    pub clip: String,
    #[serde(flatten)]
    pub cue: Cue,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MotionState {
    pub spec: MotionSpec,
    pub events: Vec<AnimationEvent>,
    /// World-space movement after collision constraints.
    pub delta: [f32; 3],
    /// Manual playback uses the same compensated accumulation as machines.
    pub time_remainder: f32,
}

impl PartialEq for MotionState {
    fn eq(&self, other: &Self) -> bool {
        self.spec == other.spec
            && self.events == other.events
            && self.delta.map(f32::to_bits) == other.delta.map(f32::to_bits)
            && self.time_remainder.to_bits() == other.time_remainder.to_bits()
    }
}

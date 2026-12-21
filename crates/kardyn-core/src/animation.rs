//! Declarative clip selection. Transition order is part of the scene format.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Parameter {
    Flag(bool),
    Number(f32),
}

// Snapshots compare every numeric input by its exact representation.
impl PartialEq for Parameter {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Flag(a), Self::Flag(b)) => a == b,
            (Self::Number(a), Self::Number(b)) => a.to_bits() == b.to_bits(),
            _ => false,
        }
    }
}

impl Parameter {
    fn valid(self) -> bool {
        !matches!(self, Self::Number(v) if !v.is_finite())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MachineDesc {
    pub initial: String,
    #[serde(default)]
    pub parameters: BTreeMap<String, Parameter>,
    pub states: BTreeMap<String, ClipState>,
    pub transitions: Vec<Transition>,
    #[serde(default)]
    pub blend_duration: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipState {
    pub clip: String,
    #[serde(default = "looping")]
    pub looping: bool,
    #[serde(default = "speed")]
    pub speed: f32,
}

fn looping() -> bool {
    true
}
fn speed() -> f32 {
    1.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    #[serde(default)]
    pub from: Option<String>,
    pub to: String,
    #[serde(default)]
    pub when: BTreeMap<String, Condition>,
    #[serde(default)]
    pub on_finish: bool,
    /// Match the normalized phase of two looping clips at the transition.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sync_phase: bool,
    #[serde(default)]
    pub blend_duration: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Condition {
    Flag(bool),
    Range { min: Option<f32>, max: Option<f32> },
}

impl Condition {
    fn matches(&self, value: Parameter) -> bool {
        match (self, value) {
            (Self::Flag(expected), Parameter::Flag(v)) => *expected == v,
            (Self::Range { min, max }, Parameter::Number(v)) => {
                min.is_none_or(|lo| v >= lo) && max.is_none_or(|hi| v < hi)
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MachineState {
    pub state: String,
    pub parameters: BTreeMap<String, Parameter>,
    /// Fraction of clip time lost to rounding at the previous fixed tick.
    #[serde(default)]
    pub time_remainder: f32,
}

impl MachineState {
    pub fn set(&mut self, key: &str, value: Parameter) -> bool {
        let Some(slot) = self.parameters.get_mut(key) else {
            return false;
        };
        if !value.valid() || std::mem::discriminant(slot) != std::mem::discriminant(&value) {
            return false;
        }
        *slot = value;
        true
    }
}

impl MachineDesc {
    pub fn validate(&self) -> Result<(), String> {
        let duration = |v: f32| v.is_finite() && v >= 0.;
        if !self.states.contains_key(&self.initial) {
            return Err(format!("unknown initial state '{}'", self.initial));
        }
        if !duration(self.blend_duration) {
            return Err("blend_duration must be finite and nonnegative".into());
        }
        for (name, state) in &self.states {
            if name.trim().is_empty()
                || state.clip.trim().is_empty()
                || !state.speed.is_finite()
                || state.speed <= 0.
            {
                return Err(format!(
                    "invalid state '{name}', expected a named clip and positive speed"
                ));
            }
        }
        for (name, value) in &self.parameters {
            if name.trim().is_empty() || !value.valid() {
                return Err(format!("invalid parameter '{name}'"));
            }
        }
        for (i, t) in self.transitions.iter().enumerate() {
            if !self.states.contains_key(&t.to)
                || t.from
                    .as_ref()
                    .is_some_and(|s| !self.states.contains_key(s))
            {
                return Err(format!("transitions[{i}] references an unknown state"));
            }
            if t.on_finish && t.from.as_ref().is_none_or(|s| self.states[s].looping) {
                return Err(format!(
                    "transitions[{i}] on_finish requires a non-looping source state"
                ));
            }
            if t.blend_duration.is_some_and(|v| !duration(v)) {
                return Err(format!("transitions[{i}] has invalid blend_duration"));
            }
            for (key, condition) in &t.when {
                let valid = match (condition, self.parameters.get(key)) {
                    (Condition::Flag(_), Some(Parameter::Flag(_))) => true,
                    (Condition::Range { min, max }, Some(Parameter::Number(_))) => {
                        (min.is_some() || max.is_some())
                            && min.is_none_or(f32::is_finite)
                            && max.is_none_or(f32::is_finite)
                            && min.zip(*max).is_none_or(|(lo, hi)| lo < hi)
                    }
                    _ => false,
                };
                if !valid {
                    return Err(format!("transitions[{i}] has invalid condition on '{key}'"));
                }
            }
        }
        Ok(())
    }

    pub fn select(&self, current: &MachineState, finished: bool) -> Option<&Transition> {
        self.transitions
            .iter()
            .find(|t| {
                t.from.as_ref().is_none_or(|s| s == &current.state)
                    && (!t.on_finish || finished)
                    && t.when
                        .iter()
                        .all(|(key, c)| current.parameters.get(key).is_some_and(|v| c.matches(*v)))
            })
            .filter(|t| t.to != current.state)
    }
}

//! Gameplay requests for fixed-tick abilities.
use kardyn_core::abilities::{AbilitySpec, ActiveEffect, EffectSpec};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    Define { id: String, spec: AbilitySpec },
    Cast { id: String },
    Cooldown { id: String },
    Apply { effect: EffectSpec },
    Remove { id: String },
    Status { id: String },
    Modifier { key: String },
}

#[derive(Default, Serialize)]
#[serde(untagged)]
pub enum Reply {
    Success(bool),
    Target(String),
    Ticks(u16),
    Status(ActiveEffect),
    Modifier(i32),
    #[default]
    Unavailable,
}

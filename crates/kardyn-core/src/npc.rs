//! Fixed-tick behavior visible in scripts and replay snapshots.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    Idle,
    Patrol,
    Follow,
    Chase,
    Search,
    Attack,
    Guard,
    Retreat,
    Return,
    Defeated,
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NpcState {
    pub mode: Mode,
    pub target: Option<String>,
    pub waypoint: usize,
    pub cooldown_ticks: u16,
    pub memory_ticks: u16,
    pub last_seen: Option<[f32; 3]>,
}

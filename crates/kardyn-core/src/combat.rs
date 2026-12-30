//! Shared data for native interaction queries and fixed-tick melee attacks.
use crate::EntityId;
use crate::abilities::AbilityState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TargetArc {
    pub range: f32,
    #[serde(default = "default_angle")]
    pub half_angle_deg: f32,
    pub direction: Option<[f32; 3]>,
    pub tag: Option<String>,
    #[serde(default = "all_layers")]
    pub layers: u32,
    #[serde(default = "all_layers")]
    pub occluders: u32,
}

fn all_layers() -> u32 {
    u32::MAX
}
fn default_angle() -> f32 {
    60.
}

impl TargetArc {
    pub(crate) fn bit_eq(&self, other: &Self) -> bool {
        self.range.to_bits() == other.range.to_bits()
            && self.half_angle_deg.to_bits() == other.half_angle_deg.to_bits()
            && self.direction.map(|v| v.map(f32::to_bits))
                == other.direction.map(|v| v.map(f32::to_bits))
            && self.tag == other.tag
            && self.layers == other.layers
            && self.occluders == other.occluders
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MeleeSpec {
    pub hitbox: TargetArc,
    pub damage: u32,
    #[serde(default)]
    pub knockback: f32,
    #[serde(default)]
    pub windup_ticks: u16,
    #[serde(default = "one_tick")]
    pub active_ticks: u16,
    #[serde(default)]
    pub recovery_ticks: u16,
}

fn one_tick() -> u16 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Swing {
    pub spec: MeleeSpec,
    pub elapsed: u32,
    pub struck: BTreeSet<EntityId>,
}

impl Swing {
    fn bit_eq(&self, other: &Self) -> bool {
        self.elapsed == other.elapsed
            && self.struck == other.struck
            && self.spec.hitbox.bit_eq(&other.spec.hitbox)
            && self.spec.damage == other.spec.damage
            && self.spec.knockback.to_bits() == other.spec.knockback.to_bits()
            && self.spec.windup_ticks == other.spec.windup_ticks
            && self.spec.active_ticks == other.spec.active_ticks
            && self.spec.recovery_ticks == other.spec.recovery_ticks
    }

    pub fn phase(&self) -> &'static str {
        let start = u32::from(self.spec.windup_ticks);
        let end = start + u32::from(self.spec.active_ticks);
        if self.elapsed < start {
            "windup"
        } else if self.elapsed < end {
            "active"
        } else if self.elapsed < end + u32::from(self.spec.recovery_ticks) {
            "recovery"
        } else {
            "idle"
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeleeHit {
    pub target: String,
    pub damage: u32,
    pub remaining: u32,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CombatState {
    #[serde(default, skip_serializing_if = "AbilityState::is_empty")]
    pub abilities: AbilityState,
    pub health: Option<u32>,
    pub swing: Option<Swing>,
    pub hits: Vec<MeleeHit>,
    pub recoil: [f32; 3],
}

impl CombatState {
    pub(crate) fn bit_eq(&self, other: &Self) -> bool {
        self.health == other.health
            && self.hits == other.hits
            && self.recoil.map(f32::to_bits) == other.recoil.map(f32::to_bits)
            && self.abilities.bit_eq(&other.abilities)
            && match (&self.swing, &other.swing) {
                (None, None) => true,
                (Some(a), Some(b)) => a.bit_eq(b),
                _ => false,
            }
    }

    pub fn phase(&self) -> &'static str {
        self.swing.as_ref().map_or("idle", Swing::phase)
    }

    pub fn set_health(&mut self, points: u32) {
        self.health = Some(points);
        if points == 0 {
            self.swing = None;
            self.abilities.reset();
        }
    }

    pub fn damage(&mut self, amount: u32) -> Option<u32> {
        let current = self.health?;
        let applied = current.min(amount);
        self.set_health(current - applied);
        Some(applied)
    }
}

//! Fixed-tick abilities and temporary effects owned by a single combatant.
use crate::combat::TargetArc;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_ABILITIES: usize = 64;
const MAX_EFFECTS: usize = 64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AbilitySpec {
    pub cooldown_ticks: u16,
    pub target: Option<TargetArc>,
    #[serde(default)]
    pub damage: u32,
    pub effect: Option<EffectSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pulse {
    pub interval_ticks: u16,
    pub damage: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EffectSpec {
    pub id: String,
    pub duration_ticks: u16,
    #[serde(default = "one")]
    pub max_stacks: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pulse: Option<Pulse>,
    #[serde(default)]
    pub silence: bool,
    #[serde(default)]
    pub modifiers: BTreeMap<String, i32>,
}

fn one() -> u8 {
    1
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 128 && !id.chars().any(char::is_control)
}

impl AbilitySpec {
    fn valid(&self) -> bool {
        (self.damage > 0 || self.effect.is_some())
            && self.effect.as_ref().is_none_or(EffectSpec::valid)
    }
}

impl EffectSpec {
    fn valid(&self) -> bool {
        valid_id(&self.id)
            && self.duration_ticks > 0
            && self.max_stacks > 0
            && self.pulse.as_ref().is_none_or(|p| {
                (1..=self.duration_ticks).contains(&p.interval_ticks) && p.damage > 0
            })
            && self.modifiers.len() <= 32
            && self
                .modifiers
                .iter()
                .all(|(key, value)| valid_id(key) && value.unsigned_abs() <= 100_000)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Ability {
    spec: AbilitySpec,
    cooldown: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveEffect {
    pub spec: EffectSpec,
    pub remaining_ticks: u16,
    pub stacks: u8,
    pub next_pulse_ticks: Option<u16>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize)]
pub struct AbilityState {
    learned: BTreeMap<String, Ability>,
    effects: BTreeMap<String, ActiveEffect>,
}

impl<'de> Deserialize<'de> for AbilityState {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Snapshot {
            learned: BTreeMap<String, Ability>,
            effects: BTreeMap<String, ActiveEffect>,
        }

        let Snapshot { learned, effects } = Snapshot::deserialize(deserializer)?;
        if learned.len() > MAX_ABILITIES || effects.len() > MAX_EFFECTS {
            return Err(serde::de::Error::custom("ability or effect limit exceeded"));
        }
        for (id, ability) in &learned {
            if !valid_id(id)
                || !ability.spec.valid()
                || ability.cooldown > ability.spec.cooldown_ticks
            {
                return Err(serde::de::Error::custom(
                    "invalid learned ability or cooldown",
                ));
            }
        }
        for (id, active) in &effects {
            let spec = &active.spec;
            let valid_pulse = match (&spec.pulse, active.next_pulse_ticks) {
                (None, None) => true,
                (Some(pulse), Some(next)) => (1..=pulse.interval_ticks).contains(&next),
                _ => false,
            };
            if id != &spec.id
                || !spec.valid()
                || !valid_pulse
                || !(1..=spec.duration_ticks).contains(&active.remaining_ticks)
                || !(1..=spec.max_stacks).contains(&active.stacks)
            {
                return Err(serde::de::Error::custom("invalid active effect or timer"));
            }
        }
        Ok(Self { learned, effects })
    }
}

impl AbilityState {
    pub(crate) fn bit_eq(&self, other: &Self) -> bool {
        self.effects == other.effects
            && self.learned.len() == other.learned.len()
            && self
                .learned
                .iter()
                .zip(&other.learned)
                .all(|((id, a), (other_id, b))| {
                    id == other_id
                        && a.cooldown == b.cooldown
                        && a.spec.cooldown_ticks == b.spec.cooldown_ticks
                        && a.spec.damage == b.spec.damage
                        && a.spec.effect == b.spec.effect
                        && match (&a.spec.target, &b.spec.target) {
                            (None, None) => true,
                            (Some(a), Some(b)) => a.bit_eq(b),
                            _ => false,
                        }
                })
    }

    pub fn is_empty(&self) -> bool {
        self.learned.is_empty() && self.effects.is_empty()
    }

    pub fn define(&mut self, id: String, spec: AbilitySpec) -> bool {
        if let Some(old) = self.learned.get(&id) {
            return old.spec == spec;
        }
        if self.learned.len() >= MAX_ABILITIES || !valid_id(&id) || !spec.valid() {
            return false;
        }
        self.learned.insert(id, Ability { spec, cooldown: 0 });
        true
    }

    pub fn cooldown(&self, id: &str) -> Option<u16> {
        Some(self.learned.get(id)?.cooldown)
    }

    pub fn ready(&self, id: &str) -> Option<&AbilitySpec> {
        let ability = self.learned.get(id)?;
        (ability.cooldown == 0 && !self.effects.values().any(|e| e.spec.silence))
            .then_some(&ability.spec)
    }

    pub fn start_cooldown(&mut self, id: &str) {
        if let Some(ability) = self.learned.get_mut(id) {
            ability.cooldown = ability.spec.cooldown_ticks;
        }
    }

    pub fn status(&self, id: &str) -> Option<&ActiveEffect> {
        self.effects.get(id)
    }

    pub fn remove(&mut self, id: &str) -> bool {
        self.effects.remove(id).is_some()
    }

    pub fn apply(&mut self, spec: EffectSpec) -> bool {
        if !spec.valid() {
            return false;
        }
        if let Some(active) = self.effects.get_mut(&spec.id) {
            if active.spec != spec {
                return false;
            }
            active.remaining_ticks = spec.duration_ticks;
            active.stacks = active.stacks.saturating_add(1).min(spec.max_stacks);
            // Refreshing a burn must never postpone an already scheduled pulse.
            return true;
        }
        if self.effects.len() >= MAX_EFFECTS {
            return false;
        }
        self.effects.insert(
            spec.id.clone(),
            ActiveEffect {
                remaining_ticks: spec.duration_ticks,
                next_pulse_ticks: spec.pulse.as_ref().map(|p| p.interval_ticks),
                stacks: 1,
                spec,
            },
        );
        true
    }

    pub fn modifier(&self, key: &str) -> i32 {
        // 64 effects * 255 stacks * 100000 fits in a signed 32-bit integer.
        self.effects
            .values()
            .filter_map(|e| Some(*e.spec.modifiers.get(key)? * i32::from(e.stacks)))
            .sum()
    }

    /// Complete one unpaused tick and return damage due on this tick, including expiry.
    pub fn advance(&mut self) -> u32 {
        for ability in self.learned.values_mut() {
            ability.cooldown = ability.cooldown.saturating_sub(1);
        }
        let mut damage = 0u32;
        self.effects.retain(|_, active| {
            if let (Some(next), Some(pulse)) = (&mut active.next_pulse_ticks, &active.spec.pulse) {
                *next = next.saturating_sub(1);
                if *next == 0 {
                    damage =
                        damage.saturating_add(pulse.damage.saturating_mul(active.stacks.into()));
                    *next = pulse.interval_ticks;
                }
            }
            active.remaining_ticks = active.remaining_ticks.saturating_sub(1);
            active.remaining_ticks > 0
        });
        damage
    }

    pub fn reset(&mut self) {
        self.effects.clear();
        for ability in self.learned.values_mut() {
            ability.cooldown = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn burn() -> EffectSpec {
        serde_json::from_value(json!({"id":"burn","durationTicks":4,"maxStacks":2,
            "pulse":{"intervalTicks":2,"damage":3},"modifiers":{"guard":-2}}))
        .unwrap()
    }

    #[test]
    fn refresh_preserves_pulse_schedule_and_caps_stacks() {
        let mut state = AbilityState::default();
        assert!(state.apply(burn()));
        assert_eq!(state.advance(), 0);
        assert!(state.apply(burn()));
        assert!(state.apply(burn()));
        assert_eq!(state.modifier("guard"), -4);
        let effect = state.status("burn").unwrap();
        assert_eq!(
            (
                effect.stacks,
                effect.remaining_ticks,
                effect.next_pulse_ticks
            ),
            (2, 4, Some(1))
        );
        assert_eq!(
            [
                state.advance(),
                state.advance(),
                state.advance(),
                state.advance()
            ],
            [6, 0, 6, 0]
        );
        assert!(state.status("burn").is_none());
        assert_eq!(state.modifier("guard"), 0);
    }

    #[test]
    fn invalid_or_conflicting_effects_leave_timers_intact() {
        let mut state = AbilityState::default();
        for bad in [
            EffectSpec {
                id: " ".into(),
                ..burn()
            },
            EffectSpec {
                max_stacks: 0,
                ..burn()
            },
            EffectSpec {
                duration_ticks: 0,
                ..burn()
            },
            EffectSpec {
                pulse: Some(Pulse {
                    interval_ticks: 0,
                    damage: 3,
                }),
                ..burn()
            },
            EffectSpec {
                pulse: Some(Pulse {
                    interval_ticks: 5,
                    damage: 3,
                }),
                ..burn()
            },
            EffectSpec {
                modifiers: BTreeMap::from([("damage".into(), i32::MIN)]),
                ..burn()
            },
        ] {
            assert!(!state.apply(bad));
        }
        assert!(state.is_empty());
        assert!(state.apply(burn()));
        state.advance();
        let before = state.clone();
        assert!(!state.apply(EffectSpec {
            duration_ticks: 6,
            ..burn()
        }));
        assert_eq!(state, before);
        assert_eq!(state.advance(), 3);
        assert!(state.remove("burn"));
        assert!(!state.remove("burn"));
        assert_eq!(state.advance(), 0);
    }

    #[test]
    fn final_tick_pulses_and_combined_damage_saturates() {
        let mut state = AbilityState::default();
        for id in ["one", "two"] {
            let effect = EffectSpec {
                id: id.into(),
                pulse: Some(Pulse {
                    interval_ticks: 4,
                    damage: u32::MAX,
                }),
                ..burn()
            };
            assert!(state.apply(effect.clone()));
            assert!(state.apply(effect));
        }
        assert_eq!(
            [
                state.advance(),
                state.advance(),
                state.advance(),
                state.advance()
            ],
            [0, 0, 0, u32::MAX]
        );
        assert!(state.is_empty());
    }

    #[test]
    fn zero_and_maximum_cooldowns_progress_independently() {
        let mut state = AbilityState::default();
        for (id, cooldown_ticks) in [("instant", 0), ("slow", u16::MAX)] {
            assert!(state.define(
                id.into(),
                AbilitySpec {
                    cooldown_ticks,
                    damage: 1,
                    target: None,
                    effect: None,
                }
            ));
            state.start_cooldown(id);
        }
        assert!(state.ready("instant").is_some());
        assert_eq!(state.cooldown("slow"), Some(u16::MAX));
        for _ in 1..u16::MAX {
            state.advance();
        }
        assert_eq!(state.cooldown("instant"), Some(0));
        assert_eq!(state.cooldown("slow"), Some(1));
        assert!(state.ready("slow").is_none());
        state.advance();
        assert!(state.ready("slow").is_some());
    }

    #[test]
    fn snapshot_preserves_active_timers_and_rejects_impossible_state() {
        let mut state = AbilityState::default();
        assert!(state.define(
            "ignite".into(),
            AbilitySpec {
                cooldown_ticks: 3,
                damage: 0,
                target: None,
                effect: Some(burn()),
            }
        ));
        state.start_cooldown("ignite");
        assert!(state.apply(burn()));
        assert!(state.apply(burn()));
        state.advance();

        let snapshot = serde_json::to_value(&state).unwrap();
        let mut restored: AbilityState = serde_json::from_value(snapshot.clone()).unwrap();
        assert_eq!(restored, state);
        assert_eq!(restored.advance(), 6);
        assert_eq!(restored.cooldown("ignite"), Some(1));

        for (path, value) in [
            ("/learned/ignite/cooldown", json!(4)),
            ("/effects/burn/stacks", json!(3)),
            ("/effects/burn/remainingTicks", json!(0)),
            ("/effects/burn/spec/id", json!("other")),
            ("/effects/burn/spec/modifiers/guard", json!(i32::MAX)),
            ("/effects/burn/nextPulseTicks", json!(null)),
            ("/effects/burn/nextPulseTicks", json!(3)),
        ] {
            let mut invalid = snapshot.clone();
            *invalid.pointer_mut(path).unwrap() = value;
            assert!(
                serde_json::from_value::<AbilityState>(invalid).is_err(),
                "{path}"
            );
        }
    }

    #[test]
    fn redefining_an_ability_cannot_bypass_its_timer_or_silence() {
        let mut state = AbilityState::default();
        let spec = AbilitySpec {
            cooldown_ticks: 2,
            damage: 3,
            target: None,
            effect: None,
        };
        assert!(state.define("bolt".into(), spec.clone()));
        state.start_cooldown("bolt");
        assert!(state.define("bolt".into(), spec.clone()));
        assert!(!state.define(
            "bolt".into(),
            AbilitySpec {
                cooldown_ticks: 0,
                ..spec
            }
        ));
        assert_eq!(state.cooldown("bolt"), Some(2));
        state.advance();
        assert!(state.ready("bolt").is_none());
        state.advance();
        assert!(state.ready("bolt").is_some());
        assert!(state.apply(EffectSpec {
            silence: true,
            ..burn()
        }));
        assert!(state.ready("bolt").is_none());
        state.reset();
        assert!(state.ready("bolt").is_some());
    }
}

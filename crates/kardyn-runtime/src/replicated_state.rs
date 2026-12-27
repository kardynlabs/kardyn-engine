//! Opt-in synchronization of selected gameplay components and manual animation playback.
//!
//! Construct the same layout from trusted local names and clip allowlists on each peer,
//! capture on the sender, and pass decoded frames to a receiver's [`StateReplication::apply`].
//! Frames are complete samples, not deltas. Transport authentication, ordering between
//! different senders, and limiting input bytes before deserialization are the caller's job.
//! Example (after constructing matching layouts from trusted local configuration):
//!
//! ```no_run
//! # use anyhow::Result;
//! # use kardyn_runtime::{Simulation, replicated_state::{StateReplication, StateTemplate, StateFrame}};
//! # fn sync(sender: &Simulation, receiver: &mut Simulation) -> Result<()> {
//! let templates = vec![StateTemplate { name: "player".into(), components: vec!["health".into()], clips: Some(vec!["idle".into(), "run".into()]) }];
//! let source = StateReplication::new(sender, templates.clone())?;
//! let mut target = StateReplication::new(receiver, templates)?;
//! let wire = serde_json::to_vec(&source.capture(sender)?)?;
//! // Check the transport byte limit before decoding an untrusted frame.
//! let frame: StateFrame = serde_json::from_slice(&wire)?;
//! target.apply(receiver, &frame)?;
//! # Ok(()) }
//! ```
//!
//! This does not spawn or despawn local templates, synchronize transforms, animation
//! machines, crossfades, events, or load assets. Local machines and blends may override
//! or affect playback; use manually controlled templates for synchronized playback.
//! Missing remote entities clear selected
//! component keys; applications control local visibility/lifecycle separately.

use crate::Simulation;
use anyhow::{Result, ensure};
use kardyn_core::{PhysicsMode, components::Components};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_ENTITIES: usize = 128;
const MAX_KEYS: usize = 32;
const MAX_CLIPS: usize = 128;
const MAX_NAME: usize = 128;
const MAX_FRAME_BYTES: usize = 512 * 1024;

fn valid_name(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= MAX_NAME && !s.chars().any(char::is_control)
}

/// Trusted configuration for one locally available entity template.
/// `clips = None` leaves animation entirely local. `Some` enables manual playback
/// and restricts incoming clip names to the supplied local allowlist.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StateTemplate {
    pub name: String,
    pub components: Vec<String>,
    pub clips: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Playback {
    clip: Option<String>,
    playing: bool,
    looping: bool,
    speed: f32,
    time: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct EntityState {
    generation: u64,
    components: Vec<Option<Value>>,
    animation: Option<Playback>,
}

/// A complete, bounded sample. Decode only after enforcing a transport byte limit.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StateFrame {
    scene: String,
    mode: PhysicsMode,
    fixed_dt: f32,
    tick: u64,
    layout: Vec<StateTemplate>,
    entities: Vec<(String, Option<EntityState>)>,
}

impl StateFrame {
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// Read the sender's opaque generation for a configured name. `None` means
    /// the name is absent from the frame; `Some(None)` means it was despawned.
    /// Treat this as untrusted until `apply` succeeds, and never use it as a
    /// local entity handle. Different generations identify replacements.
    pub fn entity_generation(&self, name: &str) -> Option<Option<u64>> {
        self.entities
            .iter()
            .find(|(entity, _)| entity == name)
            .map(|(_, state)| state.as_ref().map(|state| state.generation))
    }
}

/// A layout and receiver cursor. Use a separate instance per remote authority;
/// create a fresh instance when establishing a new session or resetting its tick.
pub struct StateReplication {
    scene: String,
    mode: PhysicsMode,
    fixed_dt: f32,
    templates: Vec<StateTemplate>,
    last_tick: Option<u64>,
}

impl StateReplication {
    pub fn new(sim: &Simulation, mut templates: Vec<StateTemplate>) -> Result<Self> {
        ensure!(
            !templates.is_empty() && templates.len() <= MAX_ENTITIES,
            "Invalid template count"
        );
        templates.sort_by(|a, b| a.name.cmp(&b.name));
        ensure!(
            templates.windows(2).all(|w| w[0].name != w[1].name),
            "Duplicate template"
        );
        let core = sim.core.borrow();
        for template in &mut templates {
            ensure!(
                valid_name(&template.name) && core.name_to_idx.contains_key(&template.name),
                "Invalid or missing template"
            );
            template.components.sort();
            ensure!(
                template.components.len() <= MAX_KEYS
                    && template.components.iter().all(|x| valid_name(x))
                    && template.components.windows(2).all(|w| w[0] != w[1]),
                "Invalid component keys"
            );
            if let Some(clips) = &mut template.clips {
                clips.sort();
                ensure!(
                    clips.len() <= MAX_CLIPS
                        && clips.iter().all(|x| valid_name(x))
                        && clips.windows(2).all(|w| w[0] != w[1]),
                    "Invalid clip allowlist"
                );
            }
        }
        Ok(Self {
            scene: core.scene.scene.name.clone(),
            mode: core.scene.scene.mode,
            fixed_dt: core.clock.fixed_dt(),
            templates,
            last_tick: None,
        })
    }

    /// Capture only configured fields. The entity handle detects sender replacements;
    /// it is never used as a local handle.
    pub fn capture(&self, sim: &Simulation) -> Result<StateFrame> {
        let core = sim.core.borrow();
        ensure!(
            core.scene.scene.name == self.scene
                && core.scene.scene.mode == self.mode
                && core.clock.fixed_dt() == self.fixed_dt,
            "Replication scene changed"
        );
        let entities = self
            .templates
            .iter()
            .map(|template| {
                let state = core.name_to_idx.get(&template.name).map(|&i| {
                    let entity = &core.entities[i];
                    let components = template
                        .components
                        .iter()
                        .map(|key| core.components.get(entity.id, key).cloned())
                        .collect();
                    let animation =
                        template
                            .clips
                            .as_ref()
                            .and(entity.animation.as_ref())
                            .map(|a| Playback {
                                clip: a.clip.clone(),
                                playing: a.playing,
                                looping: a.looping,
                                speed: a.speed,
                                time: a.time,
                            });
                    EntityState {
                        generation: entity.id.to_u64(),
                        components,
                        animation,
                    }
                });
                (template.name.clone(), state)
            })
            .collect();
        let frame = StateFrame {
            scene: self.scene.clone(),
            mode: self.mode,
            fixed_dt: self.fixed_dt,
            tick: core.clock.tick(),
            layout: self.templates.clone(),
            entities,
        };
        self.validate(&frame)?;
        Ok(frame)
    }

    fn validate(&self, frame: &StateFrame) -> Result<()> {
        ensure!(
            frame.scene == self.scene
                && frame.mode == self.mode
                && frame.fixed_dt == self.fixed_dt
                && frame.fixed_dt.is_finite()
                && frame.fixed_dt > 0.0,
            "Replication scene mismatch"
        );
        ensure!(
            frame.layout == self.templates && frame.entities.len() == self.templates.len(),
            "Replication layout mismatch"
        );
        // Validate component payloads using the same bounds as the simulation store.
        let mut validation = Components::default();
        for (i, ((name, state), template)) in frame.entities.iter().zip(&self.templates).enumerate()
        {
            ensure!(name == &template.name, "Replication layout mismatch");
            if let Some(state) = state {
                ensure!(
                    state.components.len() == template.components.len(),
                    "Replication component layout mismatch"
                );
                for (key, value) in template.components.iter().zip(&state.components) {
                    if let Some(value) = value {
                        ensure!(
                            validation.set(
                                kardyn_core::EntityId::new(i as u32, 0),
                                key.clone(),
                                value.clone()
                            ),
                            "Invalid component value"
                        );
                    }
                }
                if let Some(a) = &state.animation {
                    let clips = template
                        .clips
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("Animation not enabled"))?;
                    ensure!(
                        a.clip
                            .as_ref()
                            .is_none_or(|clip| clips.binary_search(clip).is_ok())
                            && a.speed.is_finite()
                            && a.speed >= 0.0
                            && a.time.is_finite()
                            && a.time >= 0.0,
                        "Invalid playback"
                    );
                }
            }
        }
        ensure!(
            serde_json::to_vec(frame)?.len() <= MAX_FRAME_BYTES,
            "Frame too large"
        );
        Ok(())
    }

    /// Apply a newer complete sample atomically. An absent selected component is
    /// removed; all unselected local components and animation configuration survive.
    /// Animation requires an existing local animation template. Missing remote entities
    /// clear selected keys but do not mutate local animation or entity lifetime.
    pub fn apply(&mut self, sim: &mut Simulation, frame: &StateFrame) -> Result<()> {
        self.validate(frame)?;
        ensure!(
            self.last_tick.is_none_or(|last| frame.tick > last),
            "Stale state frame"
        );
        let mut core = sim.core.borrow_mut();
        ensure!(
            core.scene.scene.name == self.scene
                && core.scene.scene.mode == self.mode
                && core.clock.fixed_dt() == self.fixed_dt,
            "Replication scene changed"
        );
        let mut components = core.components.clone();
        for ((name, state), template) in frame.entities.iter().zip(&self.templates) {
            let Some(&index) = core.name_to_idx.get(name) else {
                ensure!(state.is_none(), "Missing local template");
                continue;
            };
            let entity = &core.entities[index];
            if state.as_ref().is_some_and(|s| s.animation.is_some()) {
                ensure!(
                    entity.animation.is_some(),
                    "Missing local animation template"
                );
            }
            // Remove all selected keys first, so replacing at store capacity works.
            for key in &template.components {
                components.remove(entity.id, key);
            }
        }
        for ((name, state), template) in frame.entities.iter().zip(&self.templates) {
            if let Some(state) = state {
                let id = core.entities[core.name_to_idx[name]].id;
                for (key, value) in template.components.iter().zip(&state.components) {
                    if let Some(value) = value {
                        ensure!(
                            components.set(id, key.clone(), value.clone()),
                            "Component storage full"
                        );
                    }
                }
            }
        }
        core.components = components;
        for ((name, state), _) in frame.entities.iter().zip(&self.templates) {
            if let Some(playback) = state.as_ref().and_then(|s| s.animation.as_ref()) {
                let index = core.name_to_idx[name];
                let animation = core.entities[index].animation.as_mut().unwrap();
                animation.clip = playback.clip.clone();
                animation.playing = playback.playing;
                animation.looping = playback.looping;
                animation.speed = playback.speed;
                animation.time = playback.time;
                core.entities[index].anim_epoch = core.entities[index].anim_epoch.wrapping_add(1);
            }
        }
        self.last_tick = Some(frame.tick);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kardyn_core::{AnimationState, Scene};
    use serde_json::json;
    use std::path::Path;

    fn simulation() -> Result<Simulation> {
        let scene = Scene::from_toml_str(
            "[scene]\nname='state'\nmode='3d'\n[[entities]]\nname='actor'\n[[entities]]\nname='other'\n",
        )?;
        let sim = Simulation::from_scene(scene, Path::new("."))?;
        sim.core.borrow_mut().entities[0].animation = Some(AnimationState::default());
        Ok(sim)
    }

    fn layout(sim: &Simulation) -> Result<StateReplication> {
        StateReplication::new(
            sim,
            vec![StateTemplate {
                name: "actor".into(),
                components: vec!["hp".into(), "team".into()],
                clips: Some(vec!["idle".into(), "run".into()]),
            }],
        )
    }

    #[test]
    fn roundtrip_and_apply_preserve_local_data_and_reject_stale() -> Result<()> {
        let mut sender = simulation()?;
        let mut receiver = simulation()?;
        assert!(sender.set_component("actor", "hp", json!({"value": 5})));
        assert!(sender.set_component("actor", "secret", json!("private")));
        assert!(receiver.set_component("actor", "local", json!(42)));
        assert!(receiver.set_component("actor", "team", json!("old")));
        {
            let mut core = sender.core.borrow_mut();
            let anim = core.entities[0].animation.as_mut().unwrap();
            anim.clip = Some("run".into());
            anim.time = 1.25;
            anim.speed = 2.;
        }
        let source = layout(&sender)?;
        let mut target = layout(&receiver)?;
        let wire = serde_json::to_string(&source.capture(&sender)?)?;
        assert!(!wire.contains("private") && !wire.contains("secret"));
        let frame: StateFrame = serde_json::from_str(&wire)?;
        target.apply(&mut receiver, &frame)?;
        assert_eq!(receiver.component("actor", "hp"), Some(json!({"value":5})));
        assert_eq!(receiver.component("actor", "local"), Some(json!(42)));
        assert_eq!(receiver.component("actor", "team"), None);
        assert_eq!(
            receiver.core.borrow().entities[0]
                .animation
                .as_ref()
                .unwrap()
                .time,
            1.25
        );
        assert!(target.apply(&mut receiver, &frame).is_err());
        Ok(())
    }

    #[test]
    fn invalid_frames_are_atomic_and_cursor_is_unchanged() -> Result<()> {
        let mut sender = simulation()?;
        let mut receiver = simulation()?;
        assert!(sender.set_component("actor", "hp", json!(3)));
        assert!(receiver.set_component("actor", "hp", json!(9)));
        let source = layout(&sender)?;
        let mut target = layout(&receiver)?;
        let good = source.capture(&sender)?;
        let mut bad = good.clone();
        bad.entities[0].1.as_mut().unwrap().components[0] = Some(Value::Null);
        assert!(target.apply(&mut receiver, &bad).is_err());
        assert_eq!(receiver.component("actor", "hp"), Some(json!(9)));
        let mut bad = good.clone();
        bad.entities[0]
            .1
            .as_mut()
            .unwrap()
            .animation
            .as_mut()
            .unwrap()
            .clip = Some("untrusted".into());
        assert!(target.apply(&mut receiver, &bad).is_err());
        let mut bad = good.clone();
        bad.layout[0].components[0] = "other".into();
        assert!(target.apply(&mut receiver, &bad).is_err());
        target.apply(&mut receiver, &good)?;
        Ok(())
    }

    #[test]
    fn despawn_and_replacement_use_complete_samples() -> Result<()> {
        let mut sender = simulation()?;
        let mut receiver = simulation()?;
        let source = layout(&sender)?;
        let mut target = layout(&receiver)?;
        assert!(sender.set_component("actor", "hp", json!(1)));
        target.apply(&mut receiver, &source.capture(&sender)?)?;
        assert!(sender.despawn_entity("actor"));
        sender.step_once()?;
        let absent = source.capture(&sender)?;
        target.apply(&mut receiver, &absent)?;
        assert_eq!(receiver.component("actor", "hp"), None);
        assert!(sender.spawn_entity(serde_json::from_value(json!({"name":"actor"}))?));
        assert!(sender.set_component("actor", "team", json!("new")));
        sender.step_once()?;
        let replacement = source.capture(&sender)?;
        target.apply(&mut receiver, &replacement)?;
        assert_eq!(receiver.component("actor", "team"), Some(json!("new")));
        assert!(target.apply(&mut receiver, &absent).is_err());
        Ok(())
    }
}

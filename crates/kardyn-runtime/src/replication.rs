//! Opt-in replication of named, world-space transforms for native 2D and 3D scenes.
//! The receiving side always supplies the local artwork and render entities.
use crate::Simulation;
use anyhow::{Result, ensure};
use glam::{Quat, Vec3};
use kardyn_core::{PhysicsMode, WorldSnapshot};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

mod wire;

/// The generational handle is only used to detect replacements on the sender.
/// It must never be used to look up an entity on the receiving machine.
#[derive(Debug, Clone, PartialEq)]
struct Pose {
    id: u64,
    position: Vec3,
    rotation: Quat,
    scale: Vec3,
}

impl Pose {
    fn valid(&self) -> bool {
        self.position.is_finite()
            && self.scale.is_finite()
            && self.scale.min_element() > 0.0
            && self.rotation.is_normalized()
    }

    fn blend(&self, next: &Self, t: f32) -> Self {
        Self {
            id: self.id,
            position: self.position.lerp(next.position, t),
            rotation: self.rotation.slerp(next.rotation, t),
            scale: self.scale.lerp(next.scale, t),
        }
    }
}

/// Complete sample for one replication layout. A missing entity has an explicit
/// absent entry, so a dropped packet cannot permanently lose a despawn.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneFrame {
    scene: String,
    mode: PhysicsMode,
    fixed_dt: f32,
    tick: u64,
    entities: Vec<(String, Option<Pose>)>,
}

impl Serialize for SceneFrame {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        wire::serialize_frame(self, serializer)
    }
}

impl<'de> Deserialize<'de> for SceneFrame {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        wire::deserialize_frame(deserializer)
    }
}

impl SceneFrame {
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// Structural validation for a network snapshot's admission check.
    pub fn valid(&self) -> bool {
        self.fixed_dt.is_finite()
            && self.fixed_dt > 0.
            && !self.entities.is_empty()
            && self.entities.windows(2).all(|pair| pair[0].0 < pair[1].0)
            && self
                .entities
                .iter()
                .all(|(name, pose)| !name.is_empty() && pose.as_ref().is_none_or(Pose::valid))
    }
}

/// A shared list of entities to replicate. Build this from a trusted local
/// scene on each peer. Neither entity indices nor scene file order need match.
pub struct SceneReplication {
    scene: String,
    mode: PhysicsMode,
    fixed_dt: f32,
    names: Vec<String>,
}

impl SceneReplication {
    pub fn new(sim: &Simulation, names: &[&str]) -> Result<Self> {
        let core = sim.core.borrow();
        let mut names: Vec<_> = names.iter().map(|s| s.to_string()).collect();
        names.sort_unstable();
        ensure!(!names.is_empty(), "Empty replication layout");
        ensure!(
            names.windows(2).all(|p| p[0] != p[1]),
            "Duplicate replica name"
        );
        for name in &names {
            ensure!(
                core.name_to_idx.contains_key(name),
                "Missing replica template {name}"
            );
        }
        Ok(Self {
            scene: core.scene.scene.name.clone(),
            mode: core.scene.scene.mode,
            fixed_dt: core.clock.fixed_dt(),
            names,
        })
    }

    /// Read selected transforms directly. Never serialize scripts, private game
    /// state, asset paths, local input or the rest of the render snapshot.
    pub fn capture(&self, sim: &Simulation) -> Result<SceneFrame> {
        let core = sim.core.borrow();
        ensure!(
            core.scene.scene.name == self.scene
                && core.scene.scene.mode == self.mode
                && core.clock.fixed_dt() == self.fixed_dt,
            "Replication scene changed"
        );
        let entities = self
            .names
            .iter()
            .map(|name| {
                let pose = core.name_to_idx.get(name).map(|&index| {
                    let rec = &core.entities[index];
                    let motion = core.motion(rec);
                    Pose {
                        id: rec.id.to_u64(),
                        position: motion.position,
                        rotation: motion.rotation,
                        scale: rec.scale,
                    }
                });
                (name.clone(), pose)
            })
            .collect();
        let frame = SceneFrame {
            scene: self.scene.clone(),
            mode: self.mode,
            fixed_dt: self.fixed_dt,
            tick: core.clock.tick(),
            entities,
        };
        ensure!(frame.valid(), "Invalid replicated transform");
        Ok(frame)
    }

    pub fn accepts(&self, frame: &SceneFrame) -> bool {
        frame.scene == self.scene
            && frame.mode == self.mode
            && frame.fixed_dt == self.fixed_dt
            && frame.valid()
            && frame.entities.iter().map(|(name, _)| name).eq(&self.names)
    }

    /// Apply a received sample to a fresh copy of a local render snapshot.
    /// Keep the original template for subsequent samples, including respawns.
    pub fn render(&self, template: &WorldSnapshot, frame: &SceneFrame) -> Result<WorldSnapshot> {
        self.interpolate(template, frame, frame, 1.0)
    }

    /// Use the two samples and fraction from the transport's interpolation buffer.
    /// Spawn, removal and generation changes take effect at the newer tick.
    pub fn interpolate(
        &self,
        template: &WorldSnapshot,
        a: &SceneFrame,
        b: &SceneFrame,
        t: f32,
    ) -> Result<WorldSnapshot> {
        ensure!(
            self.accepts(a) && self.accepts(b),
            "Mismatched replication layout or invalid pose"
        );
        ensure!(
            template.scene_name == self.scene && template.mode == self.mode,
            "Wrong local scene"
        );
        ensure!(
            a.tick <= b.tick && (0.0..=1.0).contains(&t),
            "Invalid interpolation interval"
        );
        let mut out = template.clone();
        let mut matched = 0;
        out.entities.retain_mut(|entity| {
            let Ok(i) = self.names.binary_search(&entity.name) else {
                return true;
            };
            matched += 1;
            let old = &a.entities[i].1;
            let new = &b.entities[i].1;
            let blended;
            let pose = match (old, new) {
                (_, next) if t == 1.0 => next.as_ref(),
                (Some(x), Some(y)) if x.id == y.id && t > 0.0 => {
                    blended = x.blend(y, t);
                    Some(&blended)
                }
                _ => old.as_ref(),
            };
            let Some(pose) = pose else {
                return false;
            };
            entity.position = pose.position.to_array();
            entity.rotation = pose.rotation.to_array();
            entity.scale = pose.scale.to_array();
            true
        });
        ensure!(
            matched == self.names.len(),
            "Missing local replica template"
        );
        let delta = (b.tick - a.tick) as f64 * f64::from(t);
        out.tick = if t == 1.0 {
            b.tick
        } else {
            a.tick.saturating_add(delta as u64)
        };
        out.elapsed_secs = (a.tick as f64 + delta) * f64::from(self.fixed_dt);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kardyn_core::{Scene, TransformDesc};
    use std::path::Path;

    fn scene() -> Result<Simulation> {
        let scene = Scene::from_toml_str(
            r#"
[scene]
name = "replica"
mode = "3d"
gravity = [0,0,0]
[[entities]]
name = "actor"
tags = ["private_tag"]
[[entities]]
name = "private_marker"
"#,
        )?;
        Simulation::from_scene(scene, Path::new("."))
    }

    #[test]
    fn only_transforms_cross_the_wire_and_rendering_preserves_local_handles() -> Result<()> {
        let mut sim = scene()?;
        let layout = SceneReplication::new(&sim, &["actor"])?;
        let mut template = sim.render_snapshot();
        template.entities[0].id = kardyn_core::EntityId::new(30, 9);
        let before = layout.capture(&sim)?;
        sim.preview_transform(
            "actor",
            &TransformDesc {
                position: [4., 2., 8.],
                rotation_deg: [0., 90., 0.],
                scale: [3., 1., 2.],
            },
        )?;
        sim.step_ticks(2)?;
        let wire = serde_json::to_string(&layout.capture(&sim)?)?;
        assert!(!wire.contains("private_marker") && !wire.contains("private_tag"));
        let after: SceneFrame = serde_json::from_str(&wire)?;
        let view = layout.interpolate(&template, &before, &after, 0.5)?;
        assert_eq!(view.tick, 1);
        let actor = &view.entities[0];
        assert_eq!(actor.id, template.entities[0].id);
        assert_eq!(actor.position, [2., 1., 4.]);
        assert_eq!(actor.scale, [2., 1., 1.5]);
        let half = Quat::from_rotation_y(std::f32::consts::FRAC_PI_4);
        assert!(Quat::from_array(actor.rotation).dot(half).abs() > 0.99999);
        assert_eq!(template.entities[0].position, [0.; 3]);
        assert_eq!(template.entities[1], view.entities[1]);
        assert!(layout.interpolate(&template, &after, &before, 0.5).is_err());
        assert!(
            layout
                .interpolate(&template, &before, &after, f32::NAN)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn reused_name_never_blends_across_generations_even_if_removal_was_lost() -> Result<()> {
        let mut sim = scene()?;
        let layout = SceneReplication::new(&sim, &["actor"])?;
        let template = sim.render_snapshot();
        let original = layout.capture(&sim)?;
        assert!(sim.despawn_entity("actor"));
        sim.step_once()?;
        let absent = layout.capture(&sim)?;
        assert_eq!(layout.render(&template, &absent)?.entities.len(), 1);
        let spec = serde_json::from_str(r#"{"name":"actor","position":[20,0,0]}"#)?;
        assert!(sim.spawn_entity(spec));
        sim.step_once()?;
        let replacement = layout.capture(&sim)?;
        let view = layout.interpolate(&template, &original, &replacement, 0.75)?;
        assert_eq!(view.entities[0].position, [0.; 3]);
        let view = layout.render(&template, &replacement)?;
        assert_eq!(view.entities[0].position, [20., 0., 0.]);
        assert_eq!(view.entities[0].id, template.entities[0].id);
        Ok(())
    }

    #[test]
    fn rejects_incompatible_layouts_and_malformed_samples() -> Result<()> {
        let sim = scene()?;
        for names in [&[][..], &["actor", "actor"], &["unknown"]] {
            assert!(SceneReplication::new(&sim, names).is_err());
        }
        let layout = SceneReplication::new(&sim, &["actor"])?;
        let template = sim.render_snapshot();
        let frame = layout.capture(&sim)?;
        let reject = |mutate: fn(&mut SceneFrame)| {
            let mut bad = frame.clone();
            mutate(&mut bad);
            assert!(layout.render(&template, &bad).is_err());
        };
        reject(|s| s.scene = "other".into());
        reject(|s| s.mode = PhysicsMode::Mode2D);
        reject(|s| s.fixed_dt *= 2.);
        reject(|s| s.entities.clear());
        reject(|s| s.entities.push(s.entities[0].clone()));
        reject(|s| s.entities[0].0 = "private_marker".into());
        reject(|s| s.entities[0].1.as_mut().unwrap().scale.y = 0.);
        reject(|s| s.entities[0].1.as_mut().unwrap().rotation = Quat::from_array([0.; 4]));
        reject(|s| s.entities[0].1.as_mut().unwrap().position.x = f32::INFINITY);
        Ok(())
    }

    fn assert_frame_bits_eq(actual: &SceneFrame, expected: &SceneFrame) {
        assert_eq!(actual.scene, expected.scene);
        assert_eq!(actual.mode, expected.mode);
        assert_eq!(actual.fixed_dt.to_bits(), expected.fixed_dt.to_bits());
        assert_eq!(actual.tick, expected.tick);
        assert_eq!(actual.entities.len(), expected.entities.len());
        for ((a_name, a_pose), (e_name, e_pose)) in actual.entities.iter().zip(&expected.entities) {
            assert_eq!(a_name, e_name);
            match (a_pose, e_pose) {
                (None, None) => {}
                (Some(a), Some(e)) => {
                    assert_eq!(a.id, e.id);
                    for i in 0..3 {
                        assert_eq!(a.position[i].to_bits(), e.position[i].to_bits());
                        assert_eq!(a.scale[i].to_bits(), e.scale[i].to_bits());
                    }
                    let aa = a.rotation.to_array();
                    let ea = e.rotation.to_array();
                    for i in 0..4 {
                        assert_eq!(aa[i].to_bits(), ea[i].to_bits());
                    }
                }
                _ => panic!("pose presence mismatch for {e_name}"),
            }
        }
    }

    #[test]
    fn round_trips_all_pose_encodings_and_ids_bit_exact() -> Result<()> {
        for len in 0..=64 {
            let raw: Vec<u8> = (0..len).map(|i| (i * 37 + 13) as u8).collect();
            let encoded = wire::base64_encode(&raw);
            assert_eq!(wire::base64_decode(&encoded).unwrap(), raw);
        }

        let entities = vec![
            ("a_absent".into(), None),
            (
                "b_zero_id_unit".into(),
                Some(Pose {
                    id: kardyn_core::EntityId::new(0, 1).to_u64(),
                    position: Vec3::ZERO,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                }),
            ),
            (
                "c_2d_xy_zrot_uniform".into(),
                Some(Pose {
                    id: kardyn_core::EntityId::new(127, 1).to_u64(),
                    position: Vec3::new(12.345678, -3.456789, 0.0),
                    rotation: Quat::from_rotation_z(0.731_234_5),
                    scale: Vec3::splat(1.375),
                }),
            ),
            (
                "d_3d_xz_yaw_xyscale".into(),
                Some(Pose {
                    id: kardyn_core::EntityId::new(128, 1).to_u64(),
                    position: Vec3::new(-41.257_813, 0.0, 19.876_543),
                    rotation: Quat::from_rotation_y(-2.145_678),
                    scale: Vec3::new(0.625, 2.125, 1.0),
                }),
            ),
            (
                "e_3d_full_arbitrary".into(),
                Some(Pose {
                    id: kardyn_core::EntityId::new(16_384, 1).to_u64(),
                    position: Vec3::new(123.456_79, -0.004_321_987, 89.012_344),
                    rotation: Quat::from_euler(glam::EulerRot::XYZ, 0.37, 1.23, -0.51).normalize(),
                    scale: Vec3::new(1.234_567_9, 0.876_543_2, 2.345_678_8),
                }),
            ),
            (
                "f_neg_w_respawn".into(),
                Some(Pose {
                    id: kardyn_core::EntityId::new(5, 2).to_u64(),
                    position: Vec3::new(1.0, 2.0, -0.0),
                    rotation: Quat::from_xyzw(0.0, 0.0, 0.0, -1.0),
                    scale: Vec3::ONE,
                }),
            ),
            (
                "g_neg_zero_subnormal_gen0".into(),
                Some(Pose {
                    id: 0,
                    position: Vec3::new(-0.0, 1e-40_f32, -987_654.3),
                    rotation: Quat::from_xyzw(-0.0, 0.0, 0.0, 1.0),
                    scale: Vec3::splat(f32::MIN_POSITIVE),
                }),
            ),
            (
                "h_max_gen1".into(),
                Some(Pose {
                    id: kardyn_core::EntityId::new(u32::MAX, 1).to_u64(),
                    position: Vec3::new(0.0, -0.0, 3.5),
                    rotation: Quat::from_xyzw(0.0, -0.0, 0.0, 1.0),
                    scale: Vec3::new(1.0, 1.0, 0.5),
                }),
            ),
            (
                "i_max_u64_utf8_ζ".into(),
                Some(Pose {
                    id: u64::MAX,
                    position: Vec3::new(0.5, -0.25, 0.125),
                    rotation: -Quat::from_rotation_y(1.111_111),
                    scale: Vec3::new(3.0, 4.0, 5.0),
                }),
            ),
        ];

        for mode in [PhysicsMode::Mode2D, PhysicsMode::Mode3D] {
            let frame = SceneFrame {
                scene: "arena_é_日本語".into(),
                mode,
                fixed_dt: 1.0 / 60.0,
                tick: 9_876_543_210,
                entities: entities.clone(),
            };
            assert!(frame.valid());
            let wire = serde_json::to_string(&frame)?;
            let decoded: SceneFrame = serde_json::from_str(&wire)?;
            assert_eq!(decoded, frame);
            assert_frame_bits_eq(&decoded, &frame);
            let value = serde_json::to_value(&frame)?;
            let from_val: SceneFrame = serde_json::from_value(value)?;
            assert_frame_bits_eq(&from_val, &frame);
        }
        Ok(())
    }

    #[test]
    fn rejects_malformed_wire_payloads_and_invalid_frames() -> Result<()> {
        let sim = scene()?;
        let layout = SceneReplication::new(&sim, &["actor"])?;
        let valid = layout.capture(&sim)?;
        let valid_wire = serde_json::to_string(&valid)?;
        let parsed: serde_json::Value = serde_json::from_str(&valid_wire)?;
        let valid_b64 = parsed[4].as_str().unwrap();
        let valid_bytes = wire::base64_decode(valid_b64).unwrap();

        let make_wire = |version: u8, names: &[&str], payload: &[u8]| -> String {
            serde_json::to_string(&(
                version,
                "replica",
                0u64,
                names,
                wire::base64_encode(payload),
            ))
            .unwrap()
        };

        // Legacy v1 JSON object shape and wrong outer structure.
        let legacy = r#"{"scene":"replica","mode":"3d","fixed_dt":0.016666668,"tick":0,"entities":[["actor",{"id":4294967296,"position":[0.0,0.0,0.0],"rotation":[0.0,0.0,0.0,1.0],"scale":[1.0,1.0,1.0]}]]}"#;
        assert!(serde_json::from_str::<SceneFrame>(legacy).is_err());
        for bad_version in [0u8, 1, 3, 255] {
            assert!(
                serde_json::from_str::<SceneFrame>(&make_wire(
                    bad_version,
                    &["actor"],
                    &valid_bytes
                ))
                .is_err()
            );
        }
        assert!(serde_json::from_str::<SceneFrame>(r#"[2,"replica",0,["actor"]]"#).is_err());
        assert!(
            serde_json::from_str::<SceneFrame>(&format!(
                r#"[2,"replica",0,["actor"],"{valid_b64}",99]"#
            ))
            .is_err()
        );
        assert!(
            serde_json::from_str::<SceneFrame>(&format!(
                r#"[2,"replica",0,["actor"],{:?}]"#,
                valid_bytes
            ))
            .is_err()
        );

        // Invalid Base64 characters, lengths, and non-canonical trailing bits.
        for bad_b64 in ["!", "A", "AAAA=", "AA+A", "AA/A", "AB", "AAB", "AAAA "] {
            let s = serde_json::to_string(&(2u8, "replica", 0u64, ["actor"], bad_b64))?;
            assert!(serde_json::from_str::<SceneFrame>(&s).is_err(), "{bad_b64}");
        }

        // Truncated binary payloads (every strict prefix of a valid payload).
        for cut in 0..valid_bytes.len() {
            assert!(
                serde_json::from_str::<SceneFrame>(&make_wire(2, &["actor"], &valid_bytes[..cut]))
                    .is_err()
            );
        }

        // Trailing extra byte.
        let mut with_trailing = valid_bytes.clone();
        with_trailing.push(0);
        assert!(
            serde_json::from_str::<SceneFrame>(&make_wire(2, &["actor"], &with_trailing)).is_err()
        );

        // Reserved header flag bits.
        for bad_hdr in [0x02u8, 0x04, 0x80, 0xff] {
            let mut bytes = valid_bytes.clone();
            bytes[0] = bad_hdr;
            assert!(serde_json::from_str::<SceneFrame>(&make_wire(2, &["actor"], &bytes)).is_err());
        }

        // Non-finite or non-positive fixed_dt in binary header.
        for bad_dt in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, -0.016] {
            let mut bytes = valid_bytes.clone();
            bytes[1..5].copy_from_slice(&bad_dt.to_le_bytes());
            assert!(serde_json::from_str::<SceneFrame>(&make_wire(2, &["actor"], &bytes)).is_err());
        }

        // Absent pose with nonzero reserved bits.
        for bad_absent in [0x02u8, 0x10, 0x80, 0xfe] {
            let mut bytes = valid_bytes[..5].to_vec();
            bytes.push(bad_absent);
            assert!(serde_json::from_str::<SceneFrame>(&make_wire(2, &["actor"], &bytes)).is_err());
        }

        // Non-canonical generation == 1 with FLAG_GEN_ONE clear.
        {
            let mut bytes = valid_bytes[..5].to_vec();
            bytes.extend_from_slice(&[0x01, 0x00, 0x01]); // present, gen!=1 flag, idx=0, gen=1
            assert!(serde_json::from_str::<SceneFrame>(&make_wire(2, &["actor"], &bytes)).is_err());
        }

        // Malformed varints (truncated, non-canonical, overflow, 6-byte).
        for bad_varint in [
            &[0x80u8][..],
            &[0x80, 0x00][..],
            &[0x80, 0x80, 0x80, 0x80, 0x10][..],
            &[0x80, 0x80, 0x80, 0x80, 0x80, 0x01][..],
        ] {
            let mut bytes = valid_bytes[..5].to_vec();
            bytes.push(0x81); // present + gen==1 + zero/id/unit
            bytes.extend_from_slice(bad_varint);
            assert!(serde_json::from_str::<SceneFrame>(&make_wire(2, &["actor"], &bytes)).is_err());
        }

        // Non-finite float injected into binary position, rotation, and scale.
        for bad_float in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            // Position XY with bad X.
            let mut bytes = valid_bytes[..5].to_vec();
            bytes.extend_from_slice(&[0x83, 0x00]); // present | POS_XY | gen==1, idx=0
            bytes.extend_from_slice(&bad_float.to_le_bytes());
            bytes.extend_from_slice(&0.0_f32.to_le_bytes());
            assert!(serde_json::from_str::<SceneFrame>(&make_wire(2, &["actor"], &bytes)).is_err());

            // Rotation Z with bad Z.
            let mut bytes = valid_bytes[..5].to_vec();
            bytes.extend_from_slice(&[0x89, 0x00]); // present | ROT_Z | gen==1, idx=0
            bytes.extend_from_slice(&bad_float.to_le_bytes());
            bytes.extend_from_slice(&1.0_f32.to_le_bytes());
            assert!(serde_json::from_str::<SceneFrame>(&make_wire(2, &["actor"], &bytes)).is_err());

            // Scale uniform with bad S.
            let mut bytes = valid_bytes[..5].to_vec();
            bytes.extend_from_slice(&[0xa1, 0x00]); // present | SCALE_UNIFORM | gen==1, idx=0
            bytes.extend_from_slice(&bad_float.to_le_bytes());
            assert!(serde_json::from_str::<SceneFrame>(&make_wire(2, &["actor"], &bytes)).is_err());
        }

        // Semantic SceneFrame invariants rejected on deserialize.
        let reject_wire = |mutate: fn(&mut SceneFrame)| {
            let mut bad = valid.clone();
            mutate(&mut bad);
            let encoded = serde_json::to_string(&bad).expect("finite fields encode");
            assert!(serde_json::from_str::<SceneFrame>(&encoded).is_err());
        };
        reject_wire(|f| f.fixed_dt = 0.0);
        reject_wire(|f| f.entities.clear());
        reject_wire(|f| f.entities[0].0.clear());
        reject_wire(|f| {
            let dup = f.entities[0].clone();
            f.entities.push(dup);
        });
        reject_wire(|f| {
            let first = f.entities[0].clone();
            f.entities[0].0 = "z_actor".into();
            f.entities.push(("a_actor".into(), first.1));
        });
        reject_wire(|f| f.entities[0].1.as_mut().unwrap().scale.y = 0.0);
        reject_wire(|f| f.entities[0].1.as_mut().unwrap().scale.z = -1.0);
        reject_wire(|f| f.entities[0].1.as_mut().unwrap().rotation = Quat::from_array([0.0; 4]));
        reject_wire(|f| {
            f.entities[0].1.as_mut().unwrap().rotation = Quat::from_array([2.0, 0.0, 0.0, 0.0]);
        });

        // Non-finite floats rejected at serialize time.
        for mutate in [
            (|f: &mut SceneFrame| f.fixed_dt = f32::NAN) as fn(&mut SceneFrame),
            |f| f.entities[0].1.as_mut().unwrap().position.x = f32::INFINITY,
            |f| {
                f.entities[0].1.as_mut().unwrap().rotation =
                    Quat::from_xyzw(0.0, 0.0, 0.0, f32::NAN)
            },
            |f| f.entities[0].1.as_mut().unwrap().scale = Vec3::splat(f32::NEG_INFINITY),
        ] {
            let mut bad = valid.clone();
            mutate(&mut bad);
            assert!(serde_json::to_string(&bad).is_err());
        }

        Ok(())
    }

    // Exact pre-optimization wire representation for reproducible before/after sizing.
    #[derive(Serialize)]
    struct LegacyPose {
        id: u64,
        position: Vec3,
        rotation: Quat,
        scale: Vec3,
    }

    #[derive(Serialize)]
    struct LegacySceneFrame<'a> {
        scene: &'a str,
        mode: PhysicsMode,
        fixed_dt: f32,
        tick: u64,
        entities: Vec<(&'a str, Option<LegacyPose>)>,
    }

    fn legacy_json_bytes(frame: &SceneFrame) -> usize {
        let legacy = LegacySceneFrame {
            scene: &frame.scene,
            mode: frame.mode,
            fixed_dt: frame.fixed_dt,
            tick: frame.tick,
            entities: frame
                .entities
                .iter()
                .map(|(name, pose)| {
                    (
                        name.as_str(),
                        pose.as_ref().map(|p| LegacyPose {
                            id: p.id,
                            position: p.position,
                            rotation: p.rotation,
                            scale: p.scale,
                        }),
                    )
                })
                .collect(),
        };
        serde_json::to_vec(&legacy).unwrap().len()
    }

    // Matches kardyn_net::send("KDN1", ID, Reply::State { ... }) datagram framing.
    fn kardyn_net_datagram_bytes<T: Serialize>(game: &T, tick: u64) -> usize {
        #[derive(Serialize)]
        enum ReplyEnvelope<'a, G> {
            State {
                token: &'a str,
                tick: u64,
                round: u64,
                ack: u64,
                playing: bool,
                game: &'a G,
            },
        }
        let packet = (
            "KDN1",
            0x5245_0002u32,
            ReplyEnvelope::State {
                token: "12345678-1234-4123-8123-123456789abc",
                tick,
                round: 1,
                ack: tick.saturating_sub(2),
                playing: true,
                game,
            },
        );
        serde_json::to_vec(&packet).unwrap().len()
    }

    fn legacy_datagram_bytes(frame: &SceneFrame) -> usize {
        let legacy = LegacySceneFrame {
            scene: &frame.scene,
            mode: frame.mode,
            fixed_dt: frame.fixed_dt,
            tick: frame.tick,
            entities: frame
                .entities
                .iter()
                .map(|(name, pose)| {
                    (
                        name.as_str(),
                        pose.as_ref().map(|p| LegacyPose {
                            id: p.id,
                            position: p.position,
                            rotation: p.rotation,
                            scale: p.scale,
                        }),
                    )
                })
                .collect(),
        };
        kardyn_net_datagram_bytes(&legacy, frame.tick)
    }

    fn physics_batch_sim(mode: PhysicsMode, count: usize) -> Result<(Simulation, Vec<String>)> {
        let mode_str = match mode {
            PhysicsMode::Mode2D => "2d",
            PhysicsMode::Mode3D => "3d",
        };
        let mut toml =
            format!("[scene]\nname = \"arena\"\nmode = \"{mode_str}\"\ngravity = [0, 0, 0]\n");
        let mut names = Vec::with_capacity(count);
        for i in 0..count {
            let name = format!("actor_{i:02}");
            let x = (i as f32) * 3.17 - 12.43;
            let y = ((i % 5) as f32) * 2.31 - 4.19;
            let z = if mode == PhysicsMode::Mode3D {
                ((i % 3) as f32) * 1.73 - 1.11
            } else {
                0.0
            };
            let k = (i as f32) + 1.0;
            let vx = (k * 0.73).sin() * 3.1;
            let vy = (k * 1.19).cos() * 2.7;
            let vz = if mode == PhysicsMode::Mode3D {
                (k * 0.53).sin() * 2.3
            } else {
                0.0
            };
            let (ax, ay, az) = if mode == PhysicsMode::Mode3D {
                (0.41 * k, -0.63 * k, 0.29 * k)
            } else {
                (0.0, 0.0, 0.57 * k)
            };
            toml.push_str(&format!(
                "\n[[entities]]\nname = \"{name}\"\ntransform = {{ position = [{x}, {y}, {z}] }}\nbody = {{ body_type = \"dynamic\", linear_velocity = [{vx}, {vy}, {vz}], angular_velocity = [{ax}, {ay}, {az}] }}\ncollider = {{ shape = \"box\", half_extents = [0.25, 0.25, 0.25] }}\n"
            ));
            names.push(name);
        }
        toml.push_str("\n[[entities]]\nname = \"local_marker\"\n");
        let scene = Scene::from_toml_str(&toml)?;
        let mut sim = Simulation::from_scene(scene, Path::new("."))?;
        sim.step_ticks(37)?;
        Ok((sim, names))
    }

    fn realistic_entity_name(index: usize) -> String {
        const PREFIXES: [&str; 8] = [
            "ball", "crate", "drone", "guard", "hero", "item", "rover", "turret",
        ];
        format!("{}_{:02}", PREFIXES[index % PREFIXES.len()], index)
    }

    fn synthetic_frame(
        mode: PhysicsMode,
        count: usize,
        make_pose: impl Fn(usize) -> Option<Pose>,
    ) -> SceneFrame {
        let mut entities: Vec<(String, Option<Pose>)> = (0..count)
            .map(|i| (realistic_entity_name(i), make_pose(i)))
            .collect();
        entities.sort_by(|a, b| a.0.cmp(&b.0));
        SceneFrame {
            scene: "arena".into(),
            mode,
            fixed_dt: 1.0 / 60.0,
            tick: 1234,
            entities,
        }
    }

    fn max_entities_within_1200(
        mode: PhysicsMode,
        make_pose: impl Fn(usize) -> Option<Pose>,
        use_legacy: bool,
    ) -> usize {
        let mut best = 0;
        for count in 1..=64 {
            let frame = synthetic_frame(mode, count, &make_pose);
            let bytes = if use_legacy {
                legacy_datagram_bytes(&frame)
            } else {
                kardyn_net_datagram_bytes(&frame, frame.tick)
            };
            if bytes <= 1200 {
                best = count;
            } else {
                break;
            }
        }
        best
    }

    #[test]
    fn realistic_batches_reduce_json_bytes_and_raise_1200_byte_capacity() -> Result<()> {
        const NET_CAP: usize = 1200;

        // 0. Small 2-entity 2D/3D physics frames (same scale as examples/replication).
        let (sim_2d_pair, names_2d_pair) = physics_batch_sim(PhysicsMode::Mode2D, 2)?;
        let refs_2d_pair: Vec<&str> = names_2d_pair.iter().map(String::as_str).collect();
        let frame_2d_pair =
            SceneReplication::new(&sim_2d_pair, &refs_2d_pair)?.capture(&sim_2d_pair)?;
        let wire_2d_pair = serde_json::to_vec(&frame_2d_pair)?;
        assert_frame_bits_eq(&serde_json::from_slice(&wire_2d_pair)?, &frame_2d_pair);
        let legacy_2d_pair_frame = legacy_json_bytes(&frame_2d_pair);
        let legacy_2d_pair_dgram = legacy_datagram_bytes(&frame_2d_pair);
        let compact_2d_pair_dgram = kardyn_net_datagram_bytes(&frame_2d_pair, frame_2d_pair.tick);
        assert!(wire_2d_pair.len() * 100 <= legacy_2d_pair_frame * 35);

        let (sim_3d_pair, names_3d_pair) = physics_batch_sim(PhysicsMode::Mode3D, 2)?;
        let refs_3d_pair: Vec<&str> = names_3d_pair.iter().map(String::as_str).collect();
        let frame_3d_pair =
            SceneReplication::new(&sim_3d_pair, &refs_3d_pair)?.capture(&sim_3d_pair)?;
        let wire_3d_pair = serde_json::to_vec(&frame_3d_pair)?;
        assert_frame_bits_eq(&serde_json::from_slice(&wire_3d_pair)?, &frame_3d_pair);
        let legacy_3d_pair_frame = legacy_json_bytes(&frame_3d_pair);
        let legacy_3d_pair_dgram = legacy_datagram_bytes(&frame_3d_pair);
        let compact_3d_pair_dgram = kardyn_net_datagram_bytes(&frame_3d_pair, frame_3d_pair.tick);
        assert!(wire_3d_pair.len() * 100 <= legacy_3d_pair_frame * 40);

        // 1. Real Box2D 2D physics batch (12 moving, rotating bodies).
        let (sim_2d, names_2d) = physics_batch_sim(PhysicsMode::Mode2D, 12)?;
        let refs_2d: Vec<&str> = names_2d.iter().map(String::as_str).collect();
        let layout_2d = SceneReplication::new(&sim_2d, &refs_2d)?;
        let frame_2d = layout_2d.capture(&sim_2d)?;
        let wire_2d = serde_json::to_vec(&frame_2d)?;
        let decoded_2d: SceneFrame = serde_json::from_slice(&wire_2d)?;
        assert_frame_bits_eq(&decoded_2d, &frame_2d);
        let legacy_2d_frame = legacy_json_bytes(&frame_2d);
        let legacy_2d_dgram = legacy_datagram_bytes(&frame_2d);
        let compact_2d_dgram = kardyn_net_datagram_bytes(&frame_2d, frame_2d.tick);
        assert!(legacy_2d_dgram > NET_CAP);
        assert!(compact_2d_dgram <= NET_CAP);
        assert!(wire_2d.len() * 100 <= legacy_2d_frame * 35); // >= 65% frame reduction

        // 2. Real Jolt 3D physics batch (12 tumbling bodies with full 3D rotations).
        let (sim_3d, names_3d) = physics_batch_sim(PhysicsMode::Mode3D, 12)?;
        let refs_3d: Vec<&str> = names_3d.iter().map(String::as_str).collect();
        let layout_3d = SceneReplication::new(&sim_3d, &refs_3d)?;
        let frame_3d = layout_3d.capture(&sim_3d)?;
        let wire_3d = serde_json::to_vec(&frame_3d)?;
        let decoded_3d: SceneFrame = serde_json::from_slice(&wire_3d)?;
        assert_frame_bits_eq(&decoded_3d, &frame_3d);
        let legacy_3d_frame = legacy_json_bytes(&frame_3d);
        let legacy_3d_dgram = legacy_datagram_bytes(&frame_3d);
        let compact_3d_dgram = kardyn_net_datagram_bytes(&frame_3d, frame_3d.tick);
        assert!(legacy_3d_dgram > NET_CAP);
        assert!(compact_3d_dgram <= NET_CAP);
        assert!(wire_3d.len() * 100 <= legacy_3d_frame * 40); // >= 60% frame reduction

        // 3. Worst-case 3D batch: 12 entities with fractional pos, full 3D rot,
        //    non-uniform fractional scale, and respawned generations.
        let worst_3d = synthetic_frame(PhysicsMode::Mode3D, 12, |i| {
            let k = (i as f32) + 1.13;
            Some(Pose {
                id: kardyn_core::EntityId::new(i as u32, 2 + (i % 3) as u32).to_u64(),
                position: Vec3::new(k * 7.318_421, -k * 2.917_311, k * 4.561_923),
                rotation: Quat::from_euler(glam::EulerRot::XYZ, k * 0.37, k * 0.71, -k * 0.53)
                    .normalize(),
                scale: Vec3::new(0.75 + k * 0.13, 1.15 + k * 0.07, 0.85 + k * 0.11),
            })
        });
        let worst_wire = serde_json::to_vec(&worst_3d)?;
        assert_frame_bits_eq(&serde_json::from_slice(&worst_wire)?, &worst_3d);
        let legacy_worst_frame = legacy_json_bytes(&worst_3d);
        let legacy_worst_dgram = legacy_datagram_bytes(&worst_3d);
        let compact_worst_dgram = kardyn_net_datagram_bytes(&worst_3d, worst_3d.tick);
        assert!(legacy_worst_dgram > NET_CAP);
        assert!(compact_worst_dgram <= NET_CAP);
        assert!(worst_wire.len() * 100 <= legacy_worst_frame * 45); // >= 55% frame reduction

        // 4. Capacity limits under the 1200-byte kardyn-net UDP datagram cap.
        let make_2d_rot = |i: usize| {
            let k = (i as f32) + 1.13;
            Some(Pose {
                id: kardyn_core::EntityId::new(i as u32, 1).to_u64(),
                position: Vec3::new(k * 7.318_421, -k * 2.917_311, 0.0),
                rotation: Quat::from_rotation_z(k * 0.413_729),
                scale: Vec3::ONE,
            })
        };
        let make_2d_pos = |i: usize| {
            let k = (i as f32) + 1.13;
            Some(Pose {
                id: kardyn_core::EntityId::new(i as u32, 1).to_u64(),
                position: Vec3::new(k * 7.318_421, -k * 2.917_311, 0.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            })
        };
        let make_3d_yaw = |i: usize| {
            let k = (i as f32) + 1.13;
            Some(Pose {
                id: kardyn_core::EntityId::new(i as u32, 1).to_u64(),
                position: Vec3::new(k * 7.318_421, k * 0.812_345, -k * 4.561_923),
                rotation: Quat::from_rotation_y(k * 0.617_283),
                scale: Vec3::ONE,
            })
        };
        let make_3d_full = |i: usize| {
            let k = (i as f32) + 1.13;
            Some(Pose {
                id: kardyn_core::EntityId::new(i as u32, 1).to_u64(),
                position: Vec3::new(k * 7.318_421, -k * 2.917_311, k * 4.561_923),
                rotation: Quat::from_euler(glam::EulerRot::XYZ, k * 0.37, k * 0.71, -k * 0.53)
                    .normalize(),
                scale: Vec3::ONE,
            })
        };
        let make_3d_scaled = |i: usize| {
            let k = (i as f32) + 1.13;
            Some(Pose {
                id: kardyn_core::EntityId::new(i as u32, 2).to_u64(),
                position: Vec3::new(k * 7.318_421, -k * 2.917_311, k * 4.561_923),
                rotation: Quat::from_euler(glam::EulerRot::XYZ, k * 0.37, k * 0.71, -k * 0.53)
                    .normalize(),
                scale: Vec3::new(0.75 + k * 0.13, 1.15 + k * 0.07, 0.85 + k * 0.11),
            })
        };

        let cap_2d_rot_old = max_entities_within_1200(PhysicsMode::Mode2D, make_2d_rot, true);
        let cap_2d_rot_new = max_entities_within_1200(PhysicsMode::Mode2D, make_2d_rot, false);
        let cap_2d_pos_old = max_entities_within_1200(PhysicsMode::Mode2D, make_2d_pos, true);
        let cap_2d_pos_new = max_entities_within_1200(PhysicsMode::Mode2D, make_2d_pos, false);
        let cap_3d_yaw_old = max_entities_within_1200(PhysicsMode::Mode3D, make_3d_yaw, true);
        let cap_3d_yaw_new = max_entities_within_1200(PhysicsMode::Mode3D, make_3d_yaw, false);
        let cap_3d_full_old = max_entities_within_1200(PhysicsMode::Mode3D, make_3d_full, true);
        let cap_3d_full_new = max_entities_within_1200(PhysicsMode::Mode3D, make_3d_full, false);
        let cap_3d_scaled_old = max_entities_within_1200(PhysicsMode::Mode3D, make_3d_scaled, true);
        let cap_3d_scaled_new =
            max_entities_within_1200(PhysicsMode::Mode3D, make_3d_scaled, false);

        assert!(cap_2d_rot_new >= cap_2d_rot_old * 3);
        assert!(cap_2d_pos_new >= cap_2d_pos_old * 4);
        assert!(cap_3d_yaw_new >= cap_3d_yaw_old * 3);
        assert!(cap_3d_full_new >= cap_3d_full_old * 3);
        assert!(cap_3d_scaled_new >= cap_3d_scaled_old * 2 + 2);

        eprintln!(
            "SceneFrame bytes (before -> after) | datagram bytes (1200B cap):\n\
             - 2x  2D Box2D moving+rot:   frame {legacy_2d_pair_frame}B -> {}B | dgram {legacy_2d_pair_dgram}B -> {compact_2d_pair_dgram}B\n\
             - 2x  3D Jolt tumbling:      frame {legacy_3d_pair_frame}B -> {}B | dgram {legacy_3d_pair_dgram}B -> {compact_3d_pair_dgram}B\n\
             - 12x 2D Box2D moving+rot:   frame {legacy_2d_frame}B -> {}B | dgram {legacy_2d_dgram}B -> {compact_2d_dgram}B\n\
             - 12x 3D Jolt tumbling:      frame {legacy_3d_frame}B -> {}B | dgram {legacy_3d_dgram}B -> {compact_3d_dgram}B\n\
             - 12x 3D full+scale+respawn: frame {legacy_worst_frame}B -> {}B | dgram {legacy_worst_dgram}B -> {compact_worst_dgram}B\n\
             Max entities in 1200B UDP datagram (before -> after):\n\
             - 2D moving+Z-rot (unit scale):  {cap_2d_rot_old} -> {cap_2d_rot_new}\n\
             - 2D moving only (unit scale):   {cap_2d_pos_old} -> {cap_2d_pos_new}\n\
             - 3D moving+Y-yaw (unit scale):  {cap_3d_yaw_old} -> {cap_3d_yaw_new}\n\
             - 3D moving+full rot (unit):     {cap_3d_full_old} -> {cap_3d_full_new}\n\
             - 3D full rot+non-uniform scale: {cap_3d_scaled_old} -> {cap_3d_scaled_new}",
            wire_2d_pair.len(),
            wire_3d_pair.len(),
            wire_2d.len(),
            wire_3d.len(),
            worst_wire.len(),
        );
        Ok(())
    }

    #[test]
    fn realistic_2d_and_3d_batches_fit_live_kardyn_net_udp_cap() -> Result<()> {
        use kardyn_net::{Authority, Client, Server, Snapshot, Status};
        use std::{borrow::Cow, io};

        #[derive(Clone, Serialize, Deserialize)]
        struct FrameSnapshot(SceneFrame);

        impl Snapshot for FrameSnapshot {
            type Input = i8;
            const ID: u32 = 0x5245_0002;

            fn valid(&self) -> bool {
                self.0.valid()
            }
        }

        struct BatchAuthority {
            mode: PhysicsMode,
            count: usize,
            sim: Simulation,
            layout: SceneReplication,
            names: Vec<String>,
        }

        impl BatchAuthority {
            fn load(mode: PhysicsMode, count: usize) -> Result<Self> {
                let (sim, names) = physics_batch_sim(mode, count)?;
                let refs: Vec<&str> = names.iter().map(String::as_str).collect();
                let layout = SceneReplication::new(&sim, &refs)?;
                Ok(Self {
                    mode,
                    count,
                    sim,
                    layout,
                    names,
                })
            }
        }

        impl Authority for BatchAuthority {
            type State = FrameSnapshot;

            fn reset(&mut self) -> io::Result<()> {
                *self = Self::load(self.mode, self.count).map_err(io::Error::other)?;
                Ok(())
            }

            fn tick(&mut self, inputs: [i8; 2]) -> io::Result<()> {
                let impulse = f32::from(inputs[0].signum()) * 0.5;
                if let Some(first) = self.names.first() {
                    self.sim
                        .set_velocity(first, [1.5 + impulse, -0.75, 0.25])
                        .map_err(io::Error::other)?;
                }
                self.sim.step_once().map_err(io::Error::other)?;
                Ok(())
            }

            fn snapshot(&self) -> io::Result<Cow<'_, FrameSnapshot>> {
                let frame = self.layout.capture(&self.sim).map_err(io::Error::other)?;
                Ok(Cow::Owned(FrameSnapshot(frame)))
            }
        }

        for (mode, count) in [(PhysicsMode::Mode2D, 16), (PhysicsMode::Mode3D, 12)] {
            let auth = BatchAuthority::load(mode, count)?;
            let baseline = auth.layout.capture(&auth.sim)?;
            assert!(
                legacy_datagram_bytes(&baseline) > 1200,
                "legacy encoding should exceed 1200B cap for {count} {mode:?} entities"
            );

            let local = BatchAuthority::load(mode, count)?;
            let template = local.sim.render_snapshot();
            let mut server = Server::bind_with("127.0.0.1:0".parse()?, auth)?;
            let mut clients = [
                Client::<FrameSnapshot>::connect(server.address()?)?,
                Client::<FrameSnapshot>::connect(server.address()?)?,
            ];

            for step in 0..40 {
                for client in &mut clients {
                    client.step(if step < 24 { 1 } else { 0 })?;
                }
                server.step()?;
            }
            // Drain the final server broadcast emitted on the even tick above.
            for client in &mut clients {
                client.step(0)?;
            }

            let expected_frame = server.state().layout.capture(&server.state().sim)?;
            for client in &clients {
                assert_eq!(client.status(), Status::Playing);
                let (_, latest) = client.latest().expect("received snapshot");
                assert_frame_bits_eq(&latest.0, &expected_frame);
                let (a, b, t) = client.interpolate(2).expect("interpolation samples");
                let rendered = local.layout.interpolate(&template, &a.0, &b.0, t)?;
                assert_eq!(rendered.entities.len(), template.entities.len());
            }
        }

        // Oversized batch beyond 1200-byte cap still fails cleanly with InvalidInput.
        let oversized = BatchAuthority::load(PhysicsMode::Mode3D, 40)?;
        let mut server = Server::bind_with("127.0.0.1:0".parse()?, oversized)?;
        let mut a = Client::<FrameSnapshot>::connect(server.address()?)?;
        let mut b = Client::<FrameSnapshot>::connect(server.address()?)?;
        let mut saw_oversize = false;
        for _ in 0..30 {
            a.step(0)?;
            b.step(0)?;
            match server.step() {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::InvalidInput => {
                    saw_oversize = true;
                    break;
                }
                Err(err) => return Err(err.into()),
            }
        }
        assert!(saw_oversize);
        Ok(())
    }
}

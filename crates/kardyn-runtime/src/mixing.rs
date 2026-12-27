//! Validate against the live mesh before installing new animation controls.
use super::*;
use kardyn_core::mixing::AnimationMix;
use kardyn_script::MixControl;

impl SimCore {
    pub(super) fn control_mix(&mut self, name: &str, command: MixControl) -> bool {
        let Some(&idx) = self.name_to_idx.get(name) else {
            return false;
        };
        let record = &mut self.entities[idx];
        match command {
            MixControl::Configure(Some(mix)) => {
                let Some(path) = &record.mesh_path else {
                    return false;
                };
                let Ok((_, mesh)) = self.assets.load_gltf(&self.base_dir.join(path)) else {
                    return false;
                };
                let clip = record.animation.as_ref().and_then(|a| a.clip.as_deref());
                if !mesh.supports_animation_mix(clip, &mix) {
                    return false;
                }
                record
                    .animation
                    .get_or_insert_with(AnimationState::default)
                    .mix = Some(Box::new(mix));
            }
            MixControl::Configure(None) => {
                let Some(anim) = &mut record.animation else {
                    return false;
                };
                anim.mix = None;
            }
            MixControl::Blend(value) => {
                if !value.is_finite() {
                    return false;
                }
                let Some(tree) = record
                    .animation
                    .as_mut()
                    .and_then(|anim| anim.mix.as_mut())
                    .and_then(|mix| mix.tree.as_mut())
                else {
                    return false;
                };
                tree.value = value;
            }
            MixControl::Layer { index, weight } => {
                if !(0.0..=1.0).contains(&weight) {
                    return false;
                }
                let Some(layer) = record
                    .animation
                    .as_mut()
                    .and_then(|anim| anim.mix.as_mut())
                    .and_then(|mix| mix.layers.get_mut(index))
                else {
                    return false;
                };
                layer.weight = weight;
            }
        }
        record.anim_epoch = record.anim_epoch.wrapping_add(1);
        true
    }
}

impl Simulation {
    /// Install a complete mix, or pass None to resume the underlying clip.
    pub fn set_animation_mix(&mut self, name: &str, mix: Option<AnimationMix>) -> bool {
        self.core
            .borrow_mut()
            .control_mix(name, MixControl::Configure(mix))
    }

    pub fn set_animation_blend_value(&mut self, name: &str, value: f32) -> bool {
        self.core
            .borrow_mut()
            .control_mix(name, MixControl::Blend(value))
    }

    pub fn set_animation_layer_weight(&mut self, name: &str, index: usize, weight: f32) -> bool {
        self.core
            .borrow_mut()
            .control_mix(name, MixControl::Layer { index, weight })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn controls_are_atomic_and_update_mixed_socket_transforms_after_reload() {
        let dir = tempfile::tempdir().unwrap();
        let asset = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/third-person-3d/assets/courier.glb");
        std::fs::copy(asset, dir.path().join("actor.glb")).unwrap();
        let path = dir.path().join("scene.toml");
        std::fs::write(
            &path,
            r#"
[scene]
mode = "3d"
name = "mix"
[[scripts]]
path = "pose.ts"
[[entities]]
name = "actor"
render = { primitive = "mesh", mesh = "actor.glb" }
animation = {clip = "walk", playing = false, time = 0.2}
[[entities]]
name = "glove"
parent = "actor"
parent_bone = "fistR"
[[entities]]
name = "boot"
parent = "actor"
parent_bone = "ankleL"
"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("pose.ts"),
            r#"
export function onInit(w) {
    const tree = { value: 2, points: [{at:0, clip:"idle"},{at:2, clip:"walk"},{at:6, clip:"run"}] };
    const layer = {clip:"strike", bones:["shoulderR"], descendants:true, weight:0};
    if (!w.setAnimationMix("actor",{tree, layers:[layer]})) throw Error("valid mix");
    if (w.setAnimationMix("actor",{layers:[{...layer,bones:["bad"]}]})
        || w.setAnimationMix("actor",{layers:[{...layer,bones:["fistR"]}]})
        || w.setAnimationMix("actor",{tree:{...tree,value:NaN}})
        || w.setAnimationMix("actor",{tree:{...tree,points:[{at:0,clip:"idle"},{at:0,clip:"run"}]}})
        || w.setAnimationMix("actor",{layers:[{...layer,clip:"absent"}]})
        || w.setAnimationMix("glove",{tree}) || w.setAnimationMix("missing",{tree})
        || w.setAnimationLayerWeight("actor",1,1) || w.setAnimationLayerWeight("actor",0,1.1))
        throw Error("accepted invalid mix");
}
export function onFixedUpdate(w) {
    if (w.tick === 2 && !w.setAnimationLayerWeight("actor",0,1)) throw Error("weight");
    if (w.tick === 3 && !w.setAnimationBlendValue("actor",4)) throw Error("blend");
    if (w.tick === 4 && !w.setAnimationMix("actor",null)) throw Error("clear");
}
"#,
        )
        .unwrap();
        let mut sim = Simulation::from_scene_file_with_options(path, true, None).unwrap();
        let positions = |sim: &Simulation| {
            let snap = sim.snapshot();
            ["glove", "boot"].map(|name| {
                Vec3::from(
                    snap.entities
                        .iter()
                        .find(|e| e.name == name)
                        .unwrap()
                        .position,
                )
            })
        };
        sim.step_once().unwrap();
        let original = positions(&sim);
        let snapshot = sim.snapshot();
        let copy: WorldSnapshot =
            serde_json::from_slice(&serde_json::to_vec(&snapshot).unwrap()).unwrap();
        assert_eq!(snapshot.first_bit_diff(&copy), None);
        assert!(sim.set_animation_layer_weight("actor", 0, -0.0));
        assert!(snapshot.first_bit_diff(&sim.snapshot()).is_some());
        sim.reload_scripts().unwrap();
        sim.step_once().unwrap();
        let masked = positions(&sim);
        assert!(original[0].distance(masked[0]) > 1e-3);
        assert_eq!(original[1], masked[1]);
        sim.step_once().unwrap();
        assert!(masked[1].distance(positions(&sim)[1]) > 1e-3);
        sim.step_once().unwrap();
        assert!(original[0].distance(positions(&sim)[0]) < 1e-5);
        assert!(!sim.set_animation_blend_value("actor", 1.0));
        let mix: AnimationMix = serde_json::from_value(json!({
            "layers":[{"clip":"walk","bones":["ankleL"],"weight":1}]
        }))
        .unwrap();
        assert!(sim.set_animation_mix("actor", Some(mix)));
        assert!(sim.core.borrow_mut().set_animation_control(
            "actor",
            AnimationControlSpec {
                clip: Some("run".into()),
                blend_duration: Some(0.5),
                ..Default::default()
            }
        ));
        let changed = sim.core.borrow().entities[0].animation.clone().unwrap();
        assert!(changed.mix.is_none() && changed.previous_state.unwrap().mix.is_some());
    }
}

//! Prepare scene descriptions and module graphs off-thread. Only a fixed tick
//! can install the result, so worker timing cannot choose a gameplay branch.
use super::*;
use anyhow::ensure;
use kardyn_core::components::ComponentMap;
use std::thread::{Builder, JoinHandle};

type Prepared = (PathBuf, Scene, ScriptSnapshot);

pub(super) struct Preload {
    path: String,
    // On journal replay the recorded visit supplies the scene and module graph.
    worker: Option<JoinHandle<Result<Prepared>>>,
}

impl Preload {
    pub(super) fn matches(&self, path: &str) -> bool {
        self.path == path
    }

    pub(super) fn has_worker(&self) -> bool {
        self.worker.is_some()
    }

    pub(super) fn finish(self) -> Result<Prepared> {
        self.worker
            .context("missing recorded scene visit")?
            .join()
            .map_err(|_| anyhow::anyhow!("scene preparation worker panicked"))?
            .with_context(|| format!("could not preload {}", self.path))
    }
}

impl Simulation {
    /// Start a background load for a declared link. Only one link can be pending.
    pub fn preload_scene(&mut self, path: &str) -> bool {
        self.core.borrow_mut().preload_scene(path.to_owned())
    }

    /// Host-only progress indicator. Loading can finish with an error, which is
    /// reported when the simulation activates the scene.
    pub fn preload_finished(&self) -> Option<bool> {
        self.core
            .borrow()
            .preload
            .as_ref()
            .map(|p| p.worker.as_ref().is_none_or(JoinHandle::is_finished))
    }

    /// Queue activation at the end of the next step.
    pub fn load_scene(&mut self, path: &str) -> bool {
        self.core.borrow_mut().load_scene(path.to_owned())
    }

    pub fn set_persistent(&mut self, name: &str, enabled: bool) -> bool {
        self.core.borrow_mut().set_persistent(name, enabled)
    }
}

impl SimCore {
    pub(super) fn prepare_scene(&mut self, path: String) -> bool {
        if let Some(p) = &self.preload {
            return p.matches(&path);
        }
        if Path::new(&path).is_absolute() || !self.scene.scene.scenes.contains(&path) {
            return false;
        }
        let raw = self.base_dir.join(&path);
        if !self
            .scene_history
            .as_ref()
            .map_or_else(|| raw.is_file(), |h| h.request(&raw))
        {
            return false;
        }
        let worker = if self
            .scene_history
            .as_ref()
            .is_some_and(SceneHistory::is_replaying)
        {
            None
        } else {
            let job = Builder::new().name("kardyn-scene".into()).spawn(move || {
                let path = std::fs::canonicalize(raw)?;
                let scene = Scene::from_file(&path)?;
                let base = path.parent().context("missing scene directory")?;
                let scripts =
                    ScriptRuntime::inspect_files(scene.scripts.iter().map(|s| base.join(&s.path)))?;
                Ok((path, scene, scripts))
            });
            let Ok(job) = job else { return false };
            Some(job)
        };
        self.preload = Some(Preload { path, worker });
        true
    }

    pub(super) fn mark_persistent(&mut self, name: &str, enabled: bool) -> bool {
        let Some(&idx) = self.name_to_idx.get(name) else {
            return false;
        };
        let rec = &self.entities[idx];
        if !enabled {
            self.persistent.remove(&rec.id);
            return true;
        }
        // Runtime spawns (including pool leases) have no scene descriptor to rebuild.
        if rec.source_index.is_none()
            || rec.parent.is_some()
            || self
                .scene
                .joints
                .iter()
                .any(|j| j.entity_a == name || j.entity_b == name)
        {
            return false;
        }
        self.persistent.insert(rec.id);
        true
    }

    pub(super) fn persistent_names(&self) -> Vec<String> {
        self.persistent
            .iter()
            .map(|id| self.entities[self.id_to_idx[id]].name.clone())
            .collect()
    }

    pub(super) fn carry_into(&self, next: &mut Scene, destination: &Path) -> Result<Carried> {
        let mut carried = Carried::default();
        if self.persistent.is_empty() {
            return Ok(carried);
        }
        ensure!(
            self.scene.scene.mode == next.scene.mode,
            "persistent entities require the same physics mode"
        );
        for id in &self.persistent {
            let rec = &self.entities[self.id_to_idx[id]];
            let mut desc = self.scene.entities
                [rec.source_index.context("missing persistent descriptor")?]
            .clone();
            ensure!(
                !next.entities.iter().any(|e| e.name == rec.name),
                "persistent entity '{}' already exists in the destination scene",
                rec.name
            );
            let view = self.entity_view(rec);
            let (x, y, z) = Quat::from_array(view.rotation).to_euler(glam::EulerRot::XYZ);
            desc.transform = TransformDesc {
                position: view.position,
                rotation_deg: [x, y, z].map(f32::to_degrees),
                scale: rec.scale.to_array(),
            };
            desc.prefab = None;
            desc.parent = None;
            desc.parent_bone = None;
            desc.health = rec.combat.as_ref().and_then(|c| c.health);
            if let Some(body) = &mut desc.body {
                body.linear_velocity = view.linear_velocity;
                body.angular_velocity = view.angular_velocity;
            }
            // Asset paths must continue to refer to the source level.
            let resolve = |asset: &mut String| {
                *asset = rebase_asset(&self.base_dir, destination, asset);
            };
            if let Some(render) = &mut desc.render {
                render.color = rec.color;
                render.emissive = rec.emissive;
                for path in [
                    &mut render.mesh,
                    &mut render.texture,
                    &mut render.normal_texture,
                    &mut render.metallic_roughness_texture,
                ]
                .into_iter()
                .flatten()
                {
                    resolve(path);
                }
            }
            if let Some(c) = &mut desc.collider
                && let ColliderShape::ConvexHull { mesh } | ColliderShape::TriMesh { mesh } =
                    &mut c.shape
            {
                resolve(mesh);
            }
            carried
                .0
                .push((desc.name.clone(), self.components.values(*id).cloned()));
            next.entities.push(desc);
        }
        next.validate()?;
        Ok(carried)
    }
}

// Keep asset references portable when a packaged game moves between folders.
// Collapse only the common directory prefix. Files may be unloaded or absent during replay.
fn rebase_asset(source: &Path, destination: &Path, asset: &str) -> String {
    if source == destination || Path::new(asset).is_absolute() {
        return asset.to_owned();
    }
    let from = std::fs::canonicalize(source)
        .or_else(|_| std::path::absolute(source))
        .unwrap_or_else(|_| source.to_owned());
    let to = std::path::absolute(destination).unwrap_or_else(|_| destination.to_owned());
    let mut path = from;
    for part in Path::new(asset).components() {
        match part {
            std::path::Component::ParentDir => {
                path.pop();
            }
            std::path::Component::CurDir => {}
            _ => path.push(part),
        }
    }
    let mut relative = PathBuf::new();
    for ancestor in to.ancestors() {
        if let Ok(tail) = path.strip_prefix(ancestor) {
            return relative.join(tail).to_string_lossy().into_owned();
        }
        relative.push("..");
    }
    path.to_string_lossy().into_owned()
}

#[derive(Default)]
pub(super) struct Carried(Vec<(String, Option<ComponentMap>)>);

impl Carried {
    pub(super) fn install(self, core: &mut SimCore) -> Result<()> {
        for (name, values) in self.0 {
            let id = core.entities[core.name_to_idx[&name]].id;
            if let Some(values) = values {
                ensure!(
                    core.components.restore(id, values),
                    "invalid components for '{name}'"
                );
            }
            core.persistent.insert(id);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn stages(dir: &Path, mode: &str) -> Scene {
        fs::write(
            dir.join("gate.ts"),
            r#"
            export function onInit(w) {
                w.assert(w.setPersistent("pilot", true), "mark pilot");
                w.assert(w.components.set("pilot", "pass", { door: 7 }), "issue pass");
                w.assert(w.preloadScene("next.toml"), "preload");
                w.assert(w.preloadScene("next.toml"), "duplicate preload");
                w.assert(!w.preloadScene("other.toml"), "second worker");
                w.damage("pilot", 2);
            }
            export function onFixedUpdate(w) {
                if (w.tick === 3) w.assert(w.loadScene("next.toml"), "activate");
            }
        "#,
        )
        .unwrap();
        fs::write(dir.join("code.ts"), "export const door = 7;").unwrap();
        fs::write(
            dir.join("arrival.ts"),
            r#"
            import {door} from "./code.ts";
            export function onInit(w) {
                if (w.components.get("pilot", "pass").door !== door ||
                    w.combatState("pilot").health !== 8 || w.getEntity("old") !== null) {
                    throw Error("lost actor");
                }
                w.log("arrived " + w.tick);
            }
        "#,
        )
        .unwrap();
        fs::write(
            dir.join("next.toml"),
            format!(
                r#"
            [scene]
            name = "arrival"
            mode = "{mode}"
            gravity = [0,0,0]
            [[entities]]
            name = "gate"
            [[scripts]]
            path = "arrival.ts"
        "#
            ),
        )
        .unwrap();
        Scene::from_toml_str(&format!(
            r#"
            [scene]
            name = "start"
            mode = "{mode}"
            gravity = [0,0,0]
            scenes = ["next.toml","other.toml"]
            [[scripts]]
            path = "gate.ts"
            [[entities]]
            name = "pilot"
            health = 10
            body = {{ body_type="dynamic",linear_velocity=[2,0,0] }}
            collider = {{ shape="box",half_extents=[0.5,0.5,0.5] }}
            [[entities]]
            name = "old"
        "#
        ))
        .unwrap()
    }

    #[test]
    fn preload_carries_live_actor_before_init_and_rollback_needs_no_destination_files() {
        for mode in ["2d", "3d"] {
            let dir = tempfile::tempdir().unwrap();
            let scene = stages(dir.path(), mode);
            let journal = SceneHistory::default();
            let start = || {
                Simulation::from_scene_with_history(
                    scene.clone(),
                    dir.path(),
                    SimulationConfig::default(),
                    SaveStorage::Memory,
                    Some(journal.clone()),
                )
            };
            let mut sim = start().unwrap();
            assert!(!sim.preload_scene("missing.toml"));
            assert_eq!(sim.snapshot().persistent_entities, ["pilot"]);
            assert_eq!(sim.snapshot().entities[0].name, "pilot");
            sim.step_ticks(2).unwrap();
            assert_eq!(sim.snapshot().scene_name, "start");
            sim.step_once().unwrap();
            let arrived = sim.snapshot();
            assert_eq!(arrived.scene_name, "arrival");
            assert_eq!(arrived.tick, 3);
            assert_eq!(arrived.entities[1].name, "pilot");
            assert!(arrived.entities[1].position[0] > 0.09);
            assert!(arrived.entities[1].linear_velocity[0] > 1.9);
            assert_eq!(arrived.persistent_entities, ["pilot"]);
            assert_eq!(arrived.logs, ["arrived 3"]);
            assert_eq!(sim.preload_finished(), None);
            journal.commit();
            for f in ["next.toml", "arrival.ts", "code.ts"] {
                fs::remove_file(dir.path().join(f)).unwrap();
            }
            let rebuilt = journal
                .replay(|| {
                    let mut replay = start()?;
                    replay.step_ticks(3)?;
                    Ok(replay.snapshot())
                })
                .unwrap();
            assert_eq!(arrived.first_bit_diff(&rebuilt), None);
        }
    }

    #[test]
    fn bad_preload_and_name_conflict_leave_the_live_world_usable() {
        let dir = tempfile::tempdir().unwrap();
        let scene = Scene::from_toml_str(
            "[scene]\nname='here'\nmode='2d'\nscenes=['there.toml']\n[[entities]]\nname='hero'",
        )
        .unwrap();
        let path = dir.path().join("there.toml");
        fs::write(&path, "oops").unwrap();
        let mut sim = Simulation::from_scene(scene, dir.path()).unwrap();
        assert!(!sim.preload_scene("not-declared.toml"));
        assert!(sim.preload_scene("there.toml"));
        assert!(sim.set_persistent("hero", true));
        assert!(sim.load_scene("there.toml"));
        assert!(sim.step_once().is_err());
        assert_eq!(sim.snapshot().scene_name, "here");
        fs::write(
            &path,
            "[scene]\nname='there'\nmode='2d'\n[[entities]]\nname='hero'",
        )
        .unwrap();
        assert!(sim.load_scene("there.toml"));
        assert!(
            sim.step_once()
                .unwrap_err()
                .to_string()
                .contains("already exists")
        );
        assert_eq!(sim.snapshot().persistent_entities, ["hero"]);
        assert!(sim.set_persistent("hero", false));
        assert!(sim.load_scene("there.toml"));
        sim.step_once().unwrap();
        assert_eq!(sim.snapshot().scene_name, "there");
        assert!(sim.snapshot().persistent_entities.is_empty());
    }

    #[test]
    fn despawn_clears_the_marker_and_spawn_cannot_reuse_an_authored_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let scene = Scene::from_toml_str("[scene]\nname='here'\nmode='3d'\n[[entities]]\nname='root'\n[[entities]]\nname='child'\nparent='root'").unwrap();
        let mut sim = Simulation::from_scene(scene, dir.path()).unwrap();
        assert!(!sim.set_persistent("absent", true));
        assert!(!sim.set_persistent("child", true));
        assert!(sim.set_persistent("root", true));
        assert!(sim.despawn_entity("root"));
        assert!(sim.snapshot().persistent_entities.is_empty());
        let spec = serde_json::from_value(
            serde_json::json!({"name":"root","shape":"box","position":[1,2,3]}),
        )
        .unwrap();
        assert!(sim.spawn_entity(spec));
        assert!(!sim.set_persistent("root", true));
    }
    #[test]
    fn restored_pending_load_can_activate_after_journal_replay_ends() {
        let dir = tempfile::tempdir().unwrap();
        let scene = stages(dir.path(), "3d");
        let history = SceneHistory::default();
        let start = || {
            Simulation::from_scene_with_history(
                scene.clone(),
                dir.path(),
                SimulationConfig::default(),
                SaveStorage::Memory,
                Some(history.clone()),
            )
        };
        let mut original = start().unwrap();
        original.step_once().unwrap();
        history.commit();
        let mut resumed = history
            .replay(|| {
                let mut sim = start()?;
                sim.step_once()?;
                Ok(sim)
            })
            .unwrap();
        original.step_ticks(2).unwrap();
        resumed.step_ticks(2).unwrap();
        assert_eq!(resumed.snapshot().scene_name, "arrival");
        assert_eq!(
            original.snapshot().first_bit_diff(&resumed.snapshot()),
            None
        );
    }

    #[test]
    fn preloaded_imports_are_frozen_and_activation_handles_init_errors() {
        let dir = tempfile::tempdir().unwrap();
        let scene = stages(dir.path(), "3d");
        let mut sim = Simulation::from_scene(scene.clone(), dir.path()).unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while sim.preload_finished() == Some(false) {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(sim.preload_finished(), Some(true));
        fs::write(dir.path().join("code.ts"), "export const door = 88;").unwrap();
        sim.step_ticks(3).unwrap();
        assert_eq!(sim.snapshot().scene_name, "arrival");

        let mut invalid = Simulation::from_scene(scene, dir.path()).unwrap();
        let error = invalid.step_ticks(3).unwrap_err();
        assert!(format!("{error:#}").contains("lost actor"));
        assert_eq!(invalid.snapshot().scene_name, "start");
        assert_eq!(invalid.snapshot().persistent_entities, ["pilot"]);
    }

    #[test]
    fn persistent_assets_keep_their_source_after_multiple_level_changes() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("levels");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("two.toml"), "[scene]\nname='second'\nmode='2d'").unwrap();
        fs::write(
            dir.path().join("three.toml"),
            "[scene]\nname='third'\nmode='2d'",
        )
        .unwrap();
        fs::write(
            dir.path().join("four.toml"),
            "[scene]\nname='other'\nmode='3d'",
        )
        .unwrap();
        let scene = Scene::from_toml_str(
            r#"
            [scene]
            name = "first"
            mode = "2d"
            [[entities]]
            name = "pilot"
            render = {primitive="sprite",texture="pilot.png"}
        "#,
        )
        .unwrap();
        let mut sim = Simulation::from_scene(scene, dir.path()).unwrap();
        assert!(sim.set_persistent("pilot", true));
        sim.apply_scene_transition("levels/two.toml").unwrap();
        let texture = sim.snapshot().entities[0].texture_path.clone().unwrap();
        assert_eq!(Path::new(&texture), Path::new("../pilot.png"));
        sim.apply_scene_transition("../three.toml").unwrap();
        assert_eq!(
            sim.snapshot().entities[0].texture_path.as_deref(),
            Some("pilot.png")
        );
        assert!(sim.apply_scene_transition("four.toml").is_err());
        assert_eq!(sim.snapshot().scene_name, "third");
    }

    #[test]
    fn pooled_leases_stay_in_the_source_scene_while_a_persistent_actor_moves_on() {
        for mode in ["2d", "3d"] {
            let dir = tempfile::tempdir().unwrap();
            let scene = stages(dir.path(), mode);
            let mut sim = Simulation::from_scene(scene, dir.path()).unwrap();
            let spec = serde_json::from_value(serde_json::json!({
                "capacity": 2, "prewarm": 2, "template": {"tags": ["effect"], "shape":"box"}
            }))
            .unwrap();
            assert!(sim.create_pool("effects", spec));
            let first = sim.acquire_pooled("effects", Default::default()).unwrap();
            let last = sim.acquire_pooled("effects", Default::default()).unwrap();
            assert!(sim.set_component(&first, "color", serde_json::json!("red")));
            assert!(sim.set_component(&last, "color", serde_json::json!("blue")));
            assert!(!sim.set_persistent(&last, true));
            assert!(sim.release_pooled(&first));
            assert_eq!(
                sim.component(&last, "color"),
                Some(serde_json::json!("blue"))
            );
            let fresh = sim.acquire_pooled("effects", Default::default()).unwrap();
            assert_ne!(fresh, first);
            assert_eq!(sim.component(&fresh, "color"), None);
            assert!(!sim.set_persistent(&fresh, true));
            sim.step_ticks(3).unwrap();
            assert!(sim.list_pools().is_empty());
            assert_eq!(sim.query_components(&["pass"]), ["pilot"]);
            assert!(sim.query_components(&["color"]).is_empty());
            assert_eq!(sim.snapshot().entities.len(), 2);
        }
    }
}

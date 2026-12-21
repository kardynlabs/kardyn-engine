//! Resolve names against live entities and share the same operations across Rust and scripts.
use super::*;
use kardyn_core::components::{ComponentMap, GameEvent};
use kardyn_script::components::{Reply, Request};
use serde_json::Value;

impl SimCore {
    fn component_owner(&self, name: &str) -> Option<EntityId> {
        Some(self.entities[*self.name_to_idx.get(name)?].id)
    }

    fn component(&self, name: &str, key: &str) -> Option<&Value> {
        self.components.get(self.component_owner(name)?, key)
    }

    fn set_component(&mut self, name: &str, key: String, value: Value) -> bool {
        self.component_owner(name)
            .is_some_and(|id| self.components.set(id, key, value))
    }

    fn remove_component(&mut self, name: &str, key: &str) -> bool {
        self.component_owner(name)
            .is_some_and(|id| self.components.remove(id, key))
    }

    fn component_rows(&self) -> impl Iterator<Item = (&str, &ComponentMap)> {
        self.components.iter().filter_map(|(id, row)| {
            Some((self.entities[*self.id_to_idx.get(&id)?].name.as_str(), row))
        })
    }

    fn query_components(&self, keys: &[impl AsRef<str>]) -> Vec<String> {
        if keys.is_empty() || keys.len() > 16 {
            return Vec::new();
        }
        let mut names: Vec<_> = self
            .component_rows()
            .filter(|(_, row)| keys.iter().all(|key| row.contains_key(key.as_ref())))
            .map(|(name, _)| name.to_owned())
            .collect();
        names.sort_unstable();
        names
    }

    pub(super) fn component_snapshot(&self) -> BTreeMap<String, ComponentMap> {
        self.component_rows()
            .map(|(name, row)| (name.to_owned(), row.clone()))
            .collect()
    }

    pub(super) fn component_request(&mut self, request: Request) -> Reply {
        use Request::*;
        match request {
            WatchImpacts { entity, spec } => Reply::Success(self.watch_impacts(&entity, spec)),
            StopImpacts { entity } => Reply::Success(self.stop_impacts(&entity)),
            Impact { entity } => {
                Reply::Impact(self.impacts.get(&entity).and_then(|w| w.current.clone()))
            }
            Set { entity, key, value } => Reply::Success(self.set_component(&entity, key, value)),
            Get { entity, key } => Reply::Data(self.component(&entity, &key).cloned()),
            Has { entity, key } => Reply::Success(self.component(&entity, &key).is_some()),
            Remove { entity, key } => Reply::Success(self.remove_component(&entity, &key)),
            Keys { entity } => Reply::Names(
                self.component_owner(&entity)
                    .and_then(|id| self.components.values(id))
                    .map(|row| row.keys().cloned().collect())
                    .unwrap_or_default(),
            ),
            Query { keys } => Reply::Names(self.query_components(&keys)),
            Emit { topic, payload } => {
                Reply::Success(self.events.emit(self.clock.tick(), topic, payload))
            }
            Read { topic } => Reply::Events(self.events.read(topic.as_deref()).cloned().collect()),
        }
    }
}

impl Simulation {
    /// Read a detached JSON value from a live entity.
    pub fn component(&self, name: &str, key: &str) -> Option<Value> {
        self.core.borrow().component(name, key).cloned()
    }

    pub fn set_component(&mut self, name: &str, key: &str, value: Value) -> bool {
        self.core
            .borrow_mut()
            .set_component(name, key.to_owned(), value)
    }

    pub fn remove_component(&mut self, name: &str, key: &str) -> bool {
        self.core.borrow_mut().remove_component(name, key)
    }

    /// Find live entities with every requested key, sorted by name.
    pub fn query_components(&self, keys: &[&str]) -> Vec<String> {
        self.core.borrow().query_components(keys)
    }

    /// Queue a gameplay event for the next simulation tick.
    pub fn emit_event(&mut self, topic: &str, payload: Value) -> bool {
        let mut core = self.core.borrow_mut();
        let tick = core.clock.tick();
        core.events.emit(tick, topic.to_owned(), payload)
    }

    /// Read this tick's events in emission order without consuming them.
    pub fn events(&self, topic: Option<&str>) -> Vec<GameEvent> {
        self.core.borrow().events.read(topic).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn project(mode: &str, source: &str) -> (tempfile::TempDir, Simulation) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("scene.toml");
        std::fs::write(
            &path,
            format!(
                r#"[scene]
name = "components"
mode = "{mode}"
[[entities]]
name = "zebra"
[[entities]]
name = "ant"
[[scripts]]
path = "test.ts"
"#
            ),
        )
        .unwrap();
        std::fs::write(dir.path().join("test.ts"), source).unwrap();
        let sim = Simulation::from_scene_file_with_options(path, true, None).unwrap();
        (dir, sim)
    }

    #[test]
    fn scripts_and_rust_share_typed_data_without_aliases_or_stale_handles() {
        for mode in ["2d", "3d"] {
            let (_dir, mut sim) = project(
                mode,
                r#"
export function onInit(w) {
    const c = w.components;
    const data = { hp: 5, flags: [true, null] };
    if (!c.set("zebra", "stats", data) || !c.set("ant","stats", {hp: 1})
        || !c.set("zebra", "active", false)) throw Error("create");
    data.hp = 2;
    c.get("zebra", "stats").hp = 4;
    const cycle = {};
    cycle.self = cycle;
    if (c.set("missing", "stats", data) || c.set("zebra", "stats", cycle)
        || c.set("zebra", "stats", [Infinity]) || c.set("zebra","stats", null)
        || c.set("zebra","stats", {bad: undefined}) || c.set("zebra"," ", 1)
        || c.set("zebra","stats", "a".repeat(4097)) || c.has("zebra","missing")
        || !c.has("zebra","active") || c.get("zebra","active") !== false
        || c.get("zebra","stats").hp !== 5) throw Error("validation");
    if (c.query("stats").join() !== "ant,zebra" || c.query("active","stats").join() !== "zebra"
        || c.query().length || c.keys("zebra").join() !== "active,stats"
        || !c.remove("zebra","active") || c.remove("zebra","active")) throw Error("query");
}
export function onFixedUpdate(w) {
    if (w.components.get("ant","speed") !== 7) throw Error("host data");
}
"#,
            );
            assert_eq!(sim.component("zebra", "stats").unwrap()["hp"], 5);
            assert!(sim.set_component("ant", "speed", json!(7)));
            sim.reload_scripts().unwrap();
            sim.step_once().unwrap();
            assert_eq!(sim.query_components(&["stats", "speed"]), ["ant"]);
            let old = sim
                .snapshot()
                .entities
                .into_iter()
                .find(|e| e.name == "zebra")
                .unwrap()
                .id;
            assert!(sim.despawn_entity("zebra"));
            assert!(sim.spawn_entity(serde_json::from_value(json!({"name":"zebra"})).unwrap()));
            let new = sim
                .snapshot()
                .entities
                .into_iter()
                .find(|e| e.name == "zebra")
                .unwrap()
                .id;
            assert_eq!(old.index, new.index);
            assert_ne!(old.generation, new.generation);
            assert!(sim.component("zebra", "stats").is_none());
            assert!(sim.core.borrow().components.values(old).is_none());
            assert!(sim.remove_component("ant", "speed"));
            assert_eq!(sim.query_components(&["stats"]), ["ant"]);
        }
    }

    #[test]
    fn broadcasts_reach_each_reader_once_per_tick_across_reload() {
        for mode in ["2d", "3d"] {
            let (_dir, mut sim) = project(
                mode,
                r#"
export function onInit(w) {
    if (!w.events.emit("init", {x:1}) || w.events.read().length
        || w.events.emit("bad", {x:NaN}) || w.events.emit("","a")) throw Error("init");
}
export function onFixedUpdate(w) {
    if (w.tick === 1) {
        const ev = w.events.read();
        if (ev.length !== 2 || ev[0].topic !== "init" || ev[1].payload !== true
            || ev[0].tick !== 0) throw Error("order");
        ev[0].payload.x = 2;
        if (!w.events.emit("reply", 1) || w.events.read("reply").length) throw Error("visibility");
    }
}
export function onAfterFixedUpdate(w) {
    if (w.tick === 1) {
        if (w.events.read("init")[0].payload.x !== 1) throw Error("mutation leaked");
        w.events.emit("reply", 2);
    }
}
"#,
            );
            assert!(sim.emit_event("host", json!(true)));
            assert!(sim.events(None).is_empty());
            sim.step_once().unwrap();
            assert_eq!(sim.events(None).len(), 2);
            sim.reload_scripts().unwrap();
            sim.step_once().unwrap();
            let replies = sim.events(Some("reply"));
            assert_eq!(replies.len(), 2);
            assert_eq!(replies[0].tick, 1);
            assert_eq!(replies[0].payload, 1);
            assert_eq!(replies[1].payload, 2);
            sim.step_once().unwrap();
            assert!(sim.events(None).is_empty());
        }
    }

    #[test]
    fn replay_preserves_pending_and_delivered_events_across_independent_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("scene.toml");
        std::fs::write(
            &path,
            r#"
[scene]
name = "event-replay"
mode = "2d"
[[entities]]
name = "pilot"
[[scripts]]
path = "first.ts"
[[scripts]]
path = "sender.ts"
[[scripts]]
path = "last.ts"
"#,
        )
        .unwrap();
        for name in ["first", "last"] {
            std::fs::write(
                dir.path().join(format!("{name}.ts")),
                format!(
                    r#"
export function onFixedUpdate(w) {{
    for (const ev of w.events.read("tap")) {{
        if (ev.tick + 1 !== w.tick) throw Error("tick mismatch");
        const n = w.components.get("pilot","{name}") ?? 0;
        w.components.set("pilot","{name}", n + ev.payload);
    }}
}}
"#
                ),
            )
            .unwrap();
        }
        std::fs::write(
            dir.path().join("sender.ts"),
            r#"
export function onFixedUpdate(w) {
    if (w.input.wasKeyPressed("Space")) w.events.emit("tap", 1);
}
"#,
        )
        .unwrap();
        let mut sim = Simulation::from_scene_file_with_options(&path, true, None).unwrap();
        sim.enable_recording();
        let mut frames = Vec::new();
        for tick in 1..=5 {
            let input = if tick == 1 || tick == 3 {
                BTreeSet::from(["Space".into()])
            } else {
                BTreeSet::new()
            };
            sim.step_once_with_input(input, BTreeMap::new()).unwrap();
            frames.push(sim.snapshot());
        }
        for key in ["first", "last"] {
            assert_eq!(sim.component("pilot", key), Some(json!(2)));
        }
        let replay = sim.take_recorded_log().unwrap();
        let mut playback =
            Simulation::from_scene_file_with_options(&path, true, Some(replay)).unwrap();
        for expected in frames {
            playback.step_once().unwrap();
            assert_eq!(playback.snapshot().first_bit_diff(&expected), None);
        }
    }

    #[test]
    fn snapshots_compare_components_pending_events_and_persistence_without_empty_fields() {
        let (_dir, mut sim) = project("2d", "export function onInit(w) {}");
        let initial = sim.snapshot();
        let legacy = serde_json::to_value(&initial).unwrap();
        for field in ["components", "events", "persistent_entities"] {
            assert!(legacy.get(field).is_none());
        }
        let old: WorldSnapshot = serde_json::from_value(legacy).unwrap();
        assert_eq!(old.first_bit_diff(&initial), None);
        assert!(sim.set_component("ant", "hp", json!(2)));
        let data = sim.snapshot();
        assert_eq!(
            initial.first_bit_diff(&data).unwrap().field,
            "components.ant"
        );
        assert!(sim.emit_event("ready", Value::Null));
        let pending = sim.snapshot();
        assert_eq!(pending.first_bit_diff(&data).unwrap().field, "events");
        let mut encoded = serde_json::to_value(&pending).unwrap();
        let copy: WorldSnapshot = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(pending.first_bit_diff(&copy), None);
        encoded["components"]["ant"]["hp"] = Value::Null;
        assert!(serde_json::from_value::<WorldSnapshot>(encoded).is_err());
        let mut changed = copy;
        changed.persistent_entities.push("ant".into());
        assert_eq!(
            pending.first_bit_diff(&changed).unwrap().field,
            "persistent_entities"
        );
        let render = sim.render_snapshot();
        assert!(render.components.is_empty() && render.events.is_empty());
    }
}

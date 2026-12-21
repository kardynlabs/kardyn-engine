use super::*;
use kardyn_core::inventory::Contents;
use kardyn_script::inventory::{Reply, Request};

#[derive(Clone, Serialize, serde::Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum SavedProgress {
    WithInventories {
        state: BTreeMap<String, String>,
        inventories: BTreeMap<String, Contents>,
    },
    Legacy(BTreeMap<String, String>),
}

impl SimCore {
    pub(super) fn progress(&self) -> SavedProgress {
        let state = self.persistent_state.clone();
        if self.inventories.contents().is_empty() {
            SavedProgress::Legacy(state)
        } else {
            SavedProgress::WithInventories {
                state,
                inventories: self.inventories.contents().clone(),
            }
        }
    }

    pub(super) fn restore_progress(&mut self, saved: &SavedProgress) -> bool {
        let (state, inventories) = match saved {
            SavedProgress::WithInventories { state, inventories } => (state, inventories),
            SavedProgress::Legacy(state) => (state, &BTreeMap::new()),
        };
        // Each state value is itself JSON. Check it before committing either part.
        if state.len() > 1024
            || state.iter().any(|(key, value)| {
                key.is_empty() || serde_json::from_str::<serde::de::IgnoredAny>(value).is_err()
            })
            || !self.inventories.restore(inventories)
        {
            return false;
        }
        self.persistent_state.clone_from(state);
        true
    }
}

pub(super) fn dispatch(bags: &mut Inventories, request: Request) -> Reply {
    use Request::*;
    match request {
        Configure { owner, catalog } => Reply::Success(bags.configure(owner, catalog)),
        Add { owner, item, count } => Reply::Success(bags.add(&owner, &item, count)),
        Remove { owner, item, count } => Reply::Success(bags.remove(&owner, &item, count)),
        Transfer {
            from,
            to,
            item,
            count,
        } => Reply::Success(bags.transfer(&from, &to, &item, count)),
        Equip { owner, slot, item } => Reply::Success(bags.equip(&owner, &slot, Some(&item))),
        Unequip { owner, slot } => Reply::Success(bags.equip(&owner, &slot, None)),
        Inspect { owner } => Reply::View(bags.inspect(&owner)),
        Count { owner, item } => Reply::Count(bags.count(&owner, &item)),
        Equipped { owner, slot } => {
            Reply::Equipped(bags.equipped(&owner, &slot).map(str::to_owned))
        }
        Modifier { owner, key } => Reply::Modifier(bags.modifier(&owner, &key)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn course() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/third-person-3d")
    }

    fn press(sim: &mut Simulation, key: &str) {
        sim.step_once_with_input(BTreeSet::from([key.to_owned()]), BTreeMap::new())
            .unwrap();
        sim.step_once().unwrap();
    }

    #[test]
    fn kit_survives_restarts_reload_and_dropping_without_duplication() {
        let dir = tempfile::tempdir().unwrap();
        let restart = || {
            Simulation::from_scene_file_with_storage(
                course().join("scene.toml"),
                SimulationConfig::default(),
                SaveStorage::Directory(dir.path().into()),
            )
            .unwrap()
        };
        let mut sim = restart();
        press(&mut sim, "KeyG");
        press(&mut sim, "KeyG");
        press(&mut sim, "KeyH");
        press(&mut sim, "KeyV");
        press(&mut sim, "KeyX");
        let kit = sim.snapshot().inventories;
        assert_eq!(kit["courier"].equipped["hand"], "pulse");
        assert_eq!(kit["courier"].equipped["armor"], "vest");
        assert!(kit["courier"].counts.is_empty() && kit["ground"].counts.is_empty());
        drop(sim);
        let mut sim = restart();
        assert_eq!(sim.snapshot().inventories, kit);
        assert_eq!(sim.core.borrow().inventories.modifier("courier", "jump"), 1);
        sim.reload_scripts().unwrap();
        press(&mut sim, "KeyH");
        press(&mut sim, "KeyX");
        assert_eq!(sim.snapshot().inventories["ground"].counts["pulse"], 1);
        let pos = sim.core.borrow().get_entity("pulse").unwrap().position;
        drop(sim);
        let mut sim = restart();
        assert_eq!(sim.core.borrow().get_entity("pulse").unwrap().position, pos);
        sim.set_position("courier", [0., 0.87, 1.]).unwrap();
        press(&mut sim, "KeyG");
        assert_eq!(sim.snapshot().inventories["ground"].counts["pulse"], 1);
        sim.set_position("courier", [0., 0.87, 6.]).unwrap();
        press(&mut sim, "KeyG");
        assert_eq!(sim.snapshot().inventories["courier"].counts["pulse"], 1);
        assert!(sim.snapshot().inventories["ground"].counts.is_empty());
    }

    #[test]
    fn lift_vest_increases_jump_height_and_unequipping_restores_it() {
        fn height(toggles: usize) -> f32 {
            let mut sim =
                Simulation::from_scene_file_with_options(course().join("scene.toml"), true, None)
                    .unwrap();
            for _ in 0..toggles {
                press(&mut sim, "KeyV");
            }
            sim.step_ticks(10).unwrap();
            press(&mut sim, "Space");
            sim.step_ticks(20).unwrap();
            sim.core.borrow().get_entity("courier").unwrap().position[1]
        }
        let base = height(0);
        assert!(height(1) > base + 0.25);
        assert!((height(2) - base).abs() < 0.01);
    }

    #[test]
    fn equipped_replay_clears_drone_in_two_hits_without_touching_live_save() {
        let dir = tempfile::tempdir().unwrap();
        let save = dir.path().join("beacon-kit.json");
        std::fs::write(&save, r#"{"kit":"true"}"#).unwrap();
        let replay = InputLog::from_file(course().join("equipment.json")).unwrap();
        let mut sim = Simulation::from_scene_file_with_storage(
            course().join("scene.toml"),
            SimulationConfig {
                replay: Some(replay),
                ..Default::default()
            },
            SaveStorage::Directory(dir.path().into()),
        )
        .unwrap();
        let mut hits = vec![];
        for tick in 1..=240 {
            sim.step_once().unwrap();
            for hit in sim.core.borrow().combat_state("courier").unwrap().hits {
                hits.push((tick, hit.remaining));
            }
        }
        assert_eq!(hits, [(187, 1), (220, 0)]);
        assert_eq!(std::fs::read_to_string(save).unwrap(), r#"{"kit":"true"}"#);
    }

    #[test]
    fn native_2d_scripts_can_stack_transfer_and_restore_across_scenes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("scene.toml");
        std::fs::write(
            &path,
            "[scene]\nname='store'\nmode='2d'\n[[scripts]]\npath='store.ts'",
        )
        .unwrap();
        std::fs::write(dir.path().join("store.ts"),r#"
export function onInit(w) {
  const b = w.inventory;
  const catalog = { capacity: 2, items: { key: { maxStack: 3 }, hat: {slot:"head",modifiers:{luck:2}} }};
  if (!b.configure("hero",catalog) || !b.configure("shop",catalog)) throw Error("catalog");
  if (w.state.get("visited")) return;
  w.state.set("visited", true);
  if (b.add("hero","key",-1) || b.add("hero","key",0.5) || b.add("hero","key",4294967296)
      || b.inspect("missing") !== null || b.equipped("hero","head") !== null) throw Error("validation");
  if (!b.add("shop","key",5) || !b.transfer("shop","hero","key",4)
      || b.inspect("hero").stacks[1].count !== 1 || !b.remove("hero","key")
      || !b.add("hero","hat") || !b.equip("hero","head","hat")
      || b.modifier("hero","luck") !== 2 || b.equipped("hero","head") !== "hat"
      || b.count("hero","key") !== 3 || !w.saveSlot("a") || !b.unequip("hero","head")) throw Error("shop");
}"#).unwrap();
        let mut sim = Simulation::from_scene_file_with_options(path, true, None).unwrap();
        let before = sim.snapshot();
        sim.apply_scene_transition("scene.toml").unwrap();
        assert_eq!(sim.snapshot().inventories, before.inventories);
        assert!(sim.core.borrow_mut().load_slot("a"));
        let after = sim.snapshot();
        assert_eq!(after.inventories["hero"].equipped["head"], "hat");
        assert_eq!(
            before.first_bit_diff(&after).unwrap().field,
            "inventories.hero"
        );
        assert!(sim.render_snapshot().inventories.is_empty());
        let script = dir.path().join("store.ts");
        std::fs::write(&script, "export function onFixedUpdate(").unwrap();
        assert!(sim.reload_scripts().is_err());
        assert_eq!(sim.snapshot().inventories, after.inventories);
        std::fs::write(
            &script,
            r#"
export function onFixedUpdate(w) {
  const b = w.inventory;
  const view = b.inspect("hero");
  view.equipped.head = "changed";
  view.stacks[0].count = 0;
  if (b.equipped("hero","head") !== "hat" || b.count("hero","key") !== 3)
    throw Error("reload lost progress or inspect returned mutable data");
  if (!b.transfer("shop","hero","key")) throw Error("transfer failed after reload");
}"#,
        )
        .unwrap();
        sim.reload_scripts().unwrap();
        sim.step_once().unwrap();
        assert_eq!(sim.snapshot().inventories["hero"].counts["key"], 4);
        assert!(sim.core.borrow_mut().load_slot("a"));
        assert_eq!(sim.snapshot().inventories, after.inventories);
    }

    #[test]
    fn automatic_equipment_saves_preserve_an_unreadable_slot_across_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("beacon-kit.json");
        std::fs::write(&path, b"{").unwrap();
        let mut sim = Simulation::from_scene_file_with_storage(
            course().join("scene.toml"),
            SimulationConfig::default(),
            SaveStorage::Directory(dir.path().into()),
        )
        .unwrap();
        {
            let mut core = sim.core.borrow_mut();
            assert_eq!(core.load_slot_status("new"), SlotLoad::Missing);
            assert_eq!(core.load_slot_status("../invalid"), SlotLoad::Invalid);
            assert_eq!(core.load_slot_status("beacon-kit"), SlotLoad::Invalid);
            std::fs::create_dir(dir.path().join("folder.json")).unwrap();
            assert_eq!(core.load_slot_status("folder"), SlotLoad::Unavailable);
        }
        press(&mut sim, "KeyG");
        sim.reload_scripts().unwrap();
        press(&mut sim, "KeyH");
        assert_eq!(
            sim.snapshot().inventories["courier"].equipped["hand"],
            "pulse"
        );
        assert_eq!(std::fs::read(path).unwrap(), b"{");
    }

    #[test]
    fn full_state_can_still_update_and_save_existing_keys() {
        let sim = Simulation::from_scene_file_with_options(course().join("scene.toml"), true, None)
            .unwrap();
        let mut c = sim.core.borrow_mut();
        c.persistent_state.clear();
        for i in 0..1024 {
            c.state_set(i.to_string(), "0".into());
        }
        c.state_set("extra".into(), "1".into());
        c.state_set("0".into(), "42".into());
        assert!(c.save_slot("full"));
        c.persistent_state.clear();
        assert!(c.load_slot("full"));
        assert_eq!(c.persistent_state.len(), 1024);
        assert_eq!(c.persistent_state["0"], "42");
        assert!(!c.persistent_state.contains_key("extra"));
    }

    #[test]
    fn disk_slots_reject_corruption_without_rolling_back_live_progress() {
        let dir = tempfile::tempdir().unwrap();
        let mut sim = Simulation::from_scene_file_with_storage(
            course().join("scene.toml"),
            SimulationConfig::default(),
            SaveStorage::Directory(dir.path().into()),
        )
        .unwrap();
        press(&mut sim, "KeyG");
        press(&mut sim, "KeyH");
        let mut c = sim.core.borrow_mut();
        assert!(c.save_slot("checkpoint"));
        let path = dir.path().join("checkpoint.json");
        let valid = std::fs::read(&path).unwrap();
        let saved = c.inventories.contents().clone();
        assert!(c.inventories.equip("courier", "hand", None));
        assert!(c.inventories.transfer("courier", "ground", "pulse", 1));
        c.state_set("checkpoint".into(), "42".into());
        let live = c.inventories.contents().clone();
        let state = c.persistent_state.clone();
        for damaged in [
            &valid[..valid.len() - 1],
            b"",
            b"\xff",
            br#"{"state":{"a":"1"},"inventories":{"unknown":{"counts":{},"equipped":{}}}}"#,
            br#"{"state":{"a":"1"},"inventories":{"ground":{"counts":{"pulse":2},"equipped":{}}}}"#,
            br#"{"state":{"a":"1"},"inventories":{"ground":{"counts":{}}}}"#,
            br#"{"state":{"a":"1"},"inventories":{},"unsupported":true}"#,
            br#"{"state":{"a":"[1,"},"inventories":{}}"#,
            br#"{"checkpoint":"broken"}"#,
            br#"{"":"1"}"#,
        ] {
            std::fs::write(&path, damaged).unwrap();
            assert!(
                !c.load_slot("checkpoint"),
                "{}",
                String::from_utf8_lossy(damaged)
            );
            assert_eq!(live, *c.inventories.contents());
            assert_eq!(state, c.persistent_state);
            assert_eq!(std::fs::read(&path).unwrap(), damaged);
        }
        std::fs::write(path, valid).unwrap();
        assert!(c.load_slot("checkpoint"));
        assert_eq!(saved, *c.inventories.contents());
        assert_eq!(c.state_get("checkpoint"), None);
    }

    #[test]
    fn replays_isolate_script_save_and_load_even_without_game_side_guards() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("scene.toml");
        std::fs::write(
            &path,
            "[scene]\nname='store'\nmode='2d'\n[[scripts]]\npath='store.ts'",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("store.ts"),
            r#"
export function onInit(w) {
  const b = w.inventory;
  if (!b.configure("hero", {capacity: 1, items: {key: {}}})) throw Error("catalog");
  if (w.loadSlot("live")) throw Error("player save was read");
  if (!b.add("hero","key") || !w.saveSlot("live") || !b.remove("hero","key")
      || !w.loadSlot("live") || b.count("hero","key") !== 1) throw Error("replay save");
}"#,
        )
        .unwrap();
        let slot = dir.path().join("live.json");
        let original = r#"{"checkpoint":"17"}"#;
        std::fs::write(&slot, original).unwrap();
        let scene = Scene::from_file(&path).unwrap().scene;
        let sim = Simulation::from_scene_file_with_storage(
            path,
            SimulationConfig {
                replay: Some(InputLog::new(scene.name, scene.seed, scene.fixed_dt)),
                ..Default::default()
            },
            SaveStorage::Directory(dir.path().into()),
        )
        .unwrap();
        assert_eq!(sim.snapshot().inventories["hero"].counts["key"], 1);
        assert_eq!(std::fs::read_to_string(slot).unwrap(), original);
    }

    #[test]
    fn invalid_disk_slot_rejects_state_and_gear_together_and_legacy_slots_reset_bags() {
        let dir = tempfile::tempdir().unwrap();
        let sim = Simulation::from_scene_file_with_storage(
            course().join("scene.toml"),
            SimulationConfig::default(),
            SaveStorage::Directory(dir.path().into()),
        )
        .unwrap();
        let mut c = sim.core.borrow_mut();
        let prior = c.inventories.contents().clone();
        std::fs::write(
            dir.path().join("bad.json"),
            r#"{"state":{"kit":"false"},"inventories":{"courier":{"counts":{},"equipped":{"hand":"vest"}}}}"#,
        )
        .unwrap();
        assert!(!c.load_slot("bad"));
        assert_eq!(c.state_get("kit").as_deref(), Some("true"));
        assert_eq!(&prior, c.inventories.contents());
        std::fs::write(
            dir.path().join("old.json"),
            r#"{"state":"1","inventories":"2","spawn":"{\"position\":[2,3]}"}"#,
        )
        .unwrap();
        assert!(c.load_slot("old"));
        assert_eq!(c.state_get("inventories").as_deref(), Some("2"));
        assert!(
            c.inventories
                .contents()
                .values()
                .all(|b| *b == Contents::default())
        );
        assert!(c.inventories.add("courier", "vest", 1));
        assert!(c.inventories.equip("courier", "armor", Some("vest")));
        assert!(c.save_slot("old"));
        c.state_clear();
        assert!(c.inventories.equip("courier", "armor", None));
        assert!(c.load_slot("old"));
        assert_eq!(
            c.state_get("spawn").as_deref(),
            Some(r#"{"position":[2,3]}"#)
        );
        assert_eq!(c.inventories.equipped("courier", "armor"), Some("vest"));
    }
}

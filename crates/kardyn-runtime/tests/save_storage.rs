use kardyn_runtime::{SaveStorage, Simulation, SimulationConfig};
use std::fs;
use std::path::{Path, PathBuf};

fn scene(dir: &Path, name: &str, script: &str) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join("scene.toml");
    fs::write(
        &path,
        format!("[scene]\nname='{name}'\nmode='2d'\n[[entities]]\nname='hero'\n[[scripts]]\npath='game.ts'"),
    )
    .unwrap();
    fs::write(dir.join("game.ts"), script).unwrap();
    path
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[test]
fn recording_and_replay_start_clean_even_after_scene_reload_and_reset() {
    use kardyn_core::InputLog;
    use kardyn_render::WindowHost;
    use kardyn_runtime::InteractiveHost;
    use std::time::{Duration, SystemTime};

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let path = scene(
        root,
        "record",
        r#"
export function onInit(w) {
  const b = w.inventory;
  b.configure("hero", {capacity: 2, items: {blade: {slot: "hand"}, wand: {slot: "hand"}}});
  if (w.loadSlotStatus("kit") !== "missing" || w.settings.get("button") !== null)
    throw Error("read player files");
  if (!w.settings.set("button", "KeyE") || !b.add("hero", "wand") || !w.saveSlot("kit"))
    throw Error("in-memory setup");
}
export function onFixedUpdate(w) {
  if (w.input.wasKeyPressed("KeyE")) {
    if (!w.loadSlot("kit") || !w.inventory.equip("hero", "hand", "wand") || !w.saveSlot("kit"))
      throw Error("equip");
    w.setPosition("hero", 3, 0, 0);
  }
}
"#,
    );
    let saves = root.join(".kardyn-saves");
    fs::create_dir_all(saves.join("preferences")).unwrap();
    let slot = saves.join("kit.json");
    let prefs = saves.join("preferences/settings.json");
    let equipped =
        r#"{"state":{},"inventories":{"hero":{"counts":{},"equipped":{"hand":"blade"}}}}"#;
    let settings = r#"{"button":"KeyF"}"#;
    fs::write(&slot, equipped).unwrap();
    fs::write(&prefs, settings).unwrap();
    let journal = saves.join(".kardyn-init");
    fs::create_dir(&journal).unwrap();
    fs::write(journal.join("decision"), [1]).unwrap();
    fs::write(journal.join("plan.json"), "{").unwrap();
    let recording = root.join("input.json");
    let mut sim = Simulation::from_scene_file_for_recording(&path).unwrap();
    let initial = sim.snapshot();
    assert_eq!(initial.inventories["hero"].counts["wand"], 1);
    assert!(initial.inventories["hero"].equipped.is_empty());
    let equip = ["KeyE".to_owned()].into();
    sim.step_once_with_input(equip, Default::default()).unwrap();
    let expected = sim.snapshot();
    assert_eq!(expected.inventories["hero"].equipped["hand"], "wand");

    let mut host = InteractiveHost::new(path.clone(), sim, None, Some(recording.clone()));
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(5))
        .unwrap();
    assert!(host.check_hot_reload().unwrap());
    assert_eq!(host.snapshot().tick, 0);
    host.step_tick(&Default::default()).unwrap();
    host.on_reset().unwrap();
    host.step_tick(&["KeyE".to_owned()].into()).unwrap();
    assert_eq!(host.snapshot().entities[0].position[0], 3.);
    host.on_exit().unwrap();

    let log = InputLog::from_file(&recording).unwrap();
    let mut replay = Simulation::from_scene_file_with_options(&path, false, Some(log)).unwrap();
    assert_eq!(initial.first_bit_diff(&replay.snapshot()), None);
    replay.step_once().unwrap();
    assert_eq!(expected.first_bit_diff(&replay.snapshot()), None);
    assert_eq!(fs::read_to_string(slot).unwrap(), equipped);
    assert_eq!(fs::read_to_string(prefs).unwrap(), settings);
    assert_eq!(fs::read(journal.join("decision")).unwrap(), [1]);
    assert_eq!(fs::read_to_string(journal.join("plan.json")).unwrap(), "{");
}

#[test]
fn scene_local_slots_follow_the_active_directory_and_shared_slots_stay_put() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let entry = scene(
        root,
        "entry",
        r#"
export function onInit(w) {
  w.inventory.configure("hero", {capacity: 1, items: {wand: {slot: "hand"}}});
  w.inventory.add("hero", "wand");
  w.inventory.equip("hero", "hand", "wand");
  w.state.set("level", 1);
  if (!w.saveSlot("kit") || !w.loadScene("next/scene.toml")) throw Error("entry");
}
"#,
    );
    scene(
        &root.join("next"),
        "next",
        r#"
export function onInit(w) {
  if (w.inventory.equipped("hero", "hand") !== "wand") throw Error("lost equipment");
  w.inventory.unequip("hero", "hand");
  w.state.set("level", 2);
  const status = w.loadSlotStatus("kit");
  w.state.set("status", status);
  if (!w.saveSlot("arrival")) throw Error("arrival");
}
"#,
    );
    let mut local = Simulation::from_scene_file(&entry).unwrap();
    local.step_once().unwrap();
    let arrived = local.snapshot();
    assert_eq!(arrived.scene_name, "next");
    assert_eq!(arrived.state["status"], r#""missing""#);
    assert_eq!(arrived.state["level"], "2");
    assert_eq!(arrived.inventories["hero"].counts["wand"], 1);
    assert!(root.join(".kardyn-saves/kit.json").is_file());
    assert!(!root.join(".kardyn-saves/arrival.json").exists());
    assert!(root.join("next/.kardyn-saves/arrival.json").is_file());

    let shared = root.join("shared");
    let mut sim = Simulation::from_scene_file_with_storage(
        &entry,
        SimulationConfig::default(),
        SaveStorage::Directory(shared.clone()),
    )
    .unwrap();
    sim.step_once().unwrap();
    let arrived = sim.snapshot();
    assert_eq!(arrived.state["status"], r#""loaded""#);
    assert_eq!(arrived.state["level"], "1");
    assert_eq!(arrived.inventories["hero"].equipped["hand"], "wand");
    assert!(shared.join("kit.json").is_file());
    assert!(shared.join("arrival.json").is_file());
}

use kardyn_core::InputLog;
use kardyn_runtime::Simulation;
use std::fs;
use std::path::{Path, PathBuf};

// Produced by the shipped v0.15.0 Linux CLI, including equipped inventory.
const SAVE_V015: &str = r#"{
  "schema_version": 1,
  "state": {
    "checkpoint": "{\"zone\":\"citadel\",\"doors\":[true,false]}",
    "level": "7"
  },
  "inventories": {
    "hero": {
      "counts": {"potion": 3},
      "equipped": {"hand": "wand"}
    }
  }
}"#;

fn scene(root: &Path, script: &str) -> PathBuf {
    fs::write(root.join("script.ts"), script).unwrap();
    let path = root.join("scene.toml");
    fs::write(
        &path,
        "[scene]\nname='v015-compat'\nmode='2d'\nseed=311\nfixed_dt=0.016666668\n[[entities]]\nname='hero'\n[[scripts]]\npath='script.ts'\n",
    )
    .unwrap();
    path
}

#[test]
fn v015_save_and_preferences_load_without_rewriting_and_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let saves = root.join(".kardyn-saves");
    fs::create_dir_all(saves.join("preferences")).unwrap();
    fs::write(saves.join("kit.json"), SAVE_V015).unwrap();
    let preferences = r#"{"button":"KeyE"}"#;
    fs::write(saves.join("preferences/settings.json"), preferences).unwrap();
    let path = scene(
        root,
        r#"
export function onInit(w) {
  w.inventory.configure("hero", {capacity: 5, items: {potion: {maxStack: 5}, wand: {slot: "hand"}}});
  if (w.loadSlotStatus("kit") !== "loaded") throw Error("v015 save rejected");
  if (w.settings.get("button") !== "KeyE") throw Error("v015 preference rejected");
}
export function onFixedUpdate(w) {
  w.state.set("level", 99);
  w.inventory.unequip("hero", "hand");
  w.inventory.remove("hero", "potion", 3);
  if (!w.loadSlot("kit") || !w.saveSlot("roundtrip")) throw Error("roundtrip failed");
}
"#,
    );
    let mut sim = Simulation::from_scene_file(&path).unwrap();
    assert_eq!(
        fs::read_to_string(saves.join("kit.json")).unwrap(),
        SAVE_V015
    );
    sim.step_once().unwrap();
    let snapshot = sim.snapshot();
    assert_eq!(snapshot.state["level"], "7");
    assert_eq!(
        snapshot.state["checkpoint"],
        r#"{"zone":"citadel","doors":[true,false]}"#
    );
    assert_eq!(snapshot.inventories["hero"].counts["potion"], 3);
    assert_eq!(snapshot.inventories["hero"].equipped["hand"], "wand");
    let expected: serde_json::Value = serde_json::from_str(SAVE_V015).unwrap();
    let actual: serde_json::Value =
        serde_json::from_slice(&fs::read(saves.join("roundtrip.json")).unwrap()).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(
        fs::read_to_string(saves.join("preferences/settings.json")).unwrap(),
        preferences
    );
}

#[test]
fn v015_sparse_replay_retains_key_edges_and_axes_and_ignores_player_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let saves = root.join(".kardyn-saves");
    fs::create_dir_all(saves.join("preferences")).unwrap();
    fs::write(saves.join("kit.json"), SAVE_V015).unwrap();
    let preferences = r#"{"button":"KeyF"}"#;
    fs::write(saves.join("preferences/settings.json"), preferences).unwrap();
    let path = scene(
        root,
        r#"
let presses = 0;
let held = 0;
let sum = 0;
export function onInit(w) {
  if (w.loadSlotStatus("kit") !== "missing" || w.settings.get("button") !== null)
    throw Error("replay read player files");
  if (!w.settings.set("button", "KeyE")) throw Error("memory settings");
}
export function onFixedUpdate(w) {
  if (w.input.wasKeyPressed("KeyE")) presses++;
  if (w.input.isKeyDown("KeyE")) held++;
  sum += w.input.axis("MoveX");
  w.setPosition("hero", presses, held, sum);
  if (!w.saveSlot("kit")) throw Error("memory save");
}
"#,
    );
    let replay = root.join("replay.json");
    // v0.15 logs can omit bindings, text, mouse position, scroll and empty axes.
    fs::write(
        &replay,
        r#"{"scene":"v015-compat","seed":311,"fixed_dt":0.016666668,"frames":[
          {"tick":0,"keys_down":["KeyE"],"axes":{"MoveX":0.5}},
          {"tick":2,"keys_down":[]},
          {"tick":5,"keys_down":["KeyE"],"axes":{"MoveX":-1}}
        ]}"#,
    )
    .unwrap();
    let mut sim = Simulation::from_scene_file_with_options(
        &path,
        false,
        Some(InputLog::from_file(&replay).unwrap()),
    )
    .unwrap();
    for expected in [
        [1., 1., 0.5],
        [1., 1., 0.5],
        [1., 1., 0.5],
        [1., 1., 0.5],
        [2., 2., -0.5],
        [2., 3., -1.5],
        [2., 4., -2.5],
    ] {
        sim.step_once().unwrap();
        assert_eq!(sim.snapshot().entities[0].position, expected);
    }
    assert_eq!(
        fs::read_to_string(saves.join("kit.json")).unwrap(),
        SAVE_V015
    );
    assert_eq!(
        fs::read_to_string(saves.join("preferences/settings.json")).unwrap(),
        preferences
    );
}

use super::*;

#[test]
fn named_input_profiles_are_typed_atomic_persistent_and_replayable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scene.toml");
    std::fs::write(
        &path,
        r#"
[scene]
name = "profiles"
mode = "2d"
seed = 41
[[scripts]]
path = "game.ts"
"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("game.ts"), r#"
import type { WorldApi, InputBindings, InputProfiles } from "kardyn";
export function onInit(w: WorldApi) {
  const bindings: InputBindings = { jump: ["Space"] };
  w.assert(w.input.defineProfile("keyboard", bindings), "define keyboard");
  w.assert(w.input.defineProfile("pad", { jump: ["GamepadSouth"] }), "define pad");
  w.assert(w.input.switchProfile("keyboard"), "switch keyboard");
  const saved = w.settings.get("inputProfiles.v1");
  if (saved !== null) w.assert(w.input.importProfiles(saved), "load preferences");
  w.assert(w.input.profiles().join(",") === "default,keyboard,pad", "sorted profiles");
}
export function onFixedUpdate(w: WorldApi) {
  if (w.tick === 1) {
    w.assert(w.input.wasActionPressed("jump"), "physical edge");
    w.assert(w.input.rebindProfile("keyboard", "jump", ["KeyJ"]), "rebind active");
    w.assert(w.input.isActionDown("jump") && !w.input.wasActionPressed("jump"), "no phantom edge");
    const before = w.input.exportProfiles();
    const document: InputProfiles = JSON.parse(before);
    w.assert(document.version === 1 && document.active === "keyboard", "typed document");
    w.assert(!w.input.defineProfile("keyboard", { jump: [""] }), "invalid map");
    w.assert(!w.input.defineProfile("keyboard", { jump: undefined } as any), "no lossy serialization");
    w.assert(!w.input.switchProfile("absent"), "unknown profile");
    w.assert(!w.input.importProfiles("{}"), "invalid import");
    w.assert(w.input.exportProfiles() === before, "atomic rollback");
    w.assert(w.settings.set("inputProfiles.v1", before), "save preferences");
  } else if (w.tick === 2) {
    w.assert(w.input.isActionDown("jump") && !w.input.wasActionPressed("jump"), "held after rebind");
    w.assert(w.input.switchProfile("pad"), "switch pad");
    w.assert(!w.input.isActionDown("jump") && !w.input.wasActionReleased("jump"), "resync switch");
  } else if (w.tick === 3) {
    w.assert(w.input.wasActionPressed("jump"), "controller press");
  } else if (w.tick === 4) {
    w.assert(w.input.wasActionReleased("jump"), "disconnect releases action");
  } else if (w.tick === 5) {
    w.assert(!w.input.wasActionReleased("jump"), "release occurs once");
  }
}
"#).unwrap();
    let mut sim = Simulation::from_scene_file(&path).unwrap();
    sim.enable_recording();
    for keys in [
        vec!["Space", "KeyJ"],
        vec!["KeyJ"],
        vec!["GamepadSouth"],
        vec![],
        vec![],
    ] {
        sim.step_once_with_input(
            keys.into_iter().map(str::to_owned).collect(),
            BTreeMap::new(),
        )
        .unwrap();
    }
    let fresh = Simulation::from_scene_file(&path).unwrap();
    assert_eq!(fresh.core.borrow().input.active_profile(), "keyboard");
    let mut restored = fresh.core.borrow().input.clone();
    restored.advance(["KeyJ".into()].into(), BTreeMap::new());
    assert_eq!(restored.action_state("jump"), (true, false));
    let replay = sim.take_recorded_log().unwrap();
    let mut isolated = Simulation::from_scene_file_with_options(&path, true, Some(replay)).unwrap();
    isolated.step_ticks(5).unwrap();
}

use kardyn_runtime::Simulation;
use std::fs;

#[test]
fn init_transition_commits_after_one_tick_without_replaying_input() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    for name in ["source", "destination"] {
        fs::write(
            dir.path().join(format!("{name}.toml")),
            format!(
                "[scene]\nname='{name}'\nmode='2d'\nscenes=['destination.toml']\n[[scripts]]\npath='{name}.ts'\n"
            ),
        )?;
    }
    fs::write(
        dir.path().join("source.ts"),
        r#"
export function onInit(w) { w.assert(w.loadScene("destination.toml"), "queue"); }
export function onFixedUpdate(w) {
  w.assert(w.input.wasKeyPressed("KeyD"), "source press");
  w.state.set("source", "fixed");
}
export function onAfterFixedUpdate(w) {
  w.assert(w.state.get("source") === "fixed", "fixed before after");
  w.state.set("source", "done");
}
"#,
    )?;
    fs::write(
        dir.path().join("destination.ts"),
        r#"
export function onInit(w) {
  w.assert(w.tick === 1 && w.state.get("source") === "done", "source must complete");
  w.assert(w.input.bindAction("move", ["KeyD"]), "bind");
  w.assert(w.input.mousePosition().x === 0.75, "position");
  w.assert(w.input.mouseDelta().x === 0 && w.input.scrollDelta().y === 0, "no stale motion");
  check(w);
}
function check(w) {
  const i = w.input;
  w.assert(i.isKeyDown("KeyD") === (w.tick !== 3), "key held");
  w.assert(i.wasKeyPressed("KeyD") === (w.tick === 4), "press");
  w.assert(i.wasActionPressed("move") === (w.tick === 4), "action press");
  w.assert(i.wasKeyReleased("KeyD") === (w.tick === 3), "release");
  w.assert(i.wasActionReleased("move") === (w.tick === 3), "action release");
  w.assert(i.wasMousePressed("left") === (w.tick === 4), "mouse press");
  w.assert(i.wasMouseReleased("left") === (w.tick === 3), "mouse release");
}
export function onFixedUpdate(w) { check(w); }
"#,
    )?;
    let mut sim = Simulation::from_scene_file(dir.path().join("source.toml"))?;
    assert_eq!(sim.snapshot().scene_name, "source");
    let down = || ["KeyD".to_string(), "MouseLeft".to_string()].into();
    sim.step_once_with_full_input(down(), Default::default(), [0.75, 0.25], [0.0, 1.0])?;
    assert_eq!(sim.snapshot().scene_name, "destination");
    sim.step_once_with_input(down(), Default::default())?;
    sim.step_once_with_input(Default::default(), Default::default())?;
    sim.step_once_with_input(down(), Default::default())?;
    Ok(())
}

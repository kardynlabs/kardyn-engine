use super::*;

fn text_menu() -> kardyn_core::menu::Menu {
    kardyn_core::menu::Menu::new(
        serde_json::from_value(serde_json::json!({
            "width":400, "height":300,
            "root": {"kind":"flex", "children":[
                {"kind":"input", "id":"name", "text":"Name", "value":"", "maxLength":100},
                {"kind":"input", "id":"second", "text":"Second", "value":""},
                {"kind":"input", "id":"third", "text":"Third", "value":""}
            ]}
        }))
        .unwrap(),
    )
    .unwrap()
}

#[test]
fn text_input_records_only_focused_commits_and_replays_exact_ticks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scene.toml");
    std::fs::write(
        &path,
        "[scene]\nname = \"text\"\nmode = \"2d\"\nseed = 41\n",
    )
    .unwrap();
    let mut sim = Simulation::from_scene_file(&path).unwrap();
    sim.core.borrow_mut().menu = Some(text_menu());
    sim.enable_recording();
    for text in ["é🙂漢", "é🙂漢", "", "z"] {
        sim.step_once_with_text_input(
            ["KeyW".into()].into(),
            [("horizontal".into(), 1.)].into(),
            [0.5; 2],
            [0.; 2],
            text,
        )
        .unwrap();
        let core = sim.core.borrow();
        assert!(!core.input.is_key_down("KeyW"));
        assert!(!core.input.was_key_pressed("KeyW"));
        assert_eq!(core.input.axis("horizontal"), 0.);
    }
    assert_eq!(
        sim.core
            .borrow()
            .menu
            .as_ref()
            .unwrap()
            .text_value("name", ""),
        "é🙂漢é🙂漢z"
    );
    let expected = sim.core.borrow().menu.clone();
    sim.core.borrow_mut().menu = None;
    sim.step_once_with_text_input(
        BTreeSet::new(),
        BTreeMap::new(),
        [0.5; 2],
        [0.; 2],
        "unrelated private typing",
    )
    .unwrap();
    let log = sim.take_recorded_log().unwrap();
    assert_eq!(log.text.len(), 3);
    assert_eq!(log.sample_text(1), "é🙂漢");
    assert_eq!(log.sample_text(2), "é🙂漢");
    assert_eq!(log.sample_text(3), "");
    assert_eq!(log.sample_text(5), "");
    assert!(!serde_json::to_string(&log).unwrap().contains("private"));
    let mut replay = Simulation::from_scene_file_with_options(&path, true, Some(log)).unwrap();
    replay.core.borrow_mut().menu = Some(text_menu());
    replay.step_ticks(4).unwrap();
    assert_eq!(replay.core.borrow().menu, expected);
    replay.step_once().unwrap();
    assert_eq!(replay.core.borrow().input.text_input(), "");
}

#[test]
fn text_input_held_tab_advances_focus_only_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scene.toml");
    std::fs::write(&path, "[scene]\nname = \"text-edges\"\nmode = \"2d\"\n").unwrap();
    let mut sim = Simulation::from_scene_file(&path).unwrap();
    sim.core.borrow_mut().menu = Some(text_menu());
    for _ in 0..2 {
        sim.step_once_with_input(["Tab".into()].into(), BTreeMap::new())
            .unwrap();
        assert_eq!(
            sim.core.borrow().menu.as_ref().unwrap().focus.as_deref(),
            Some("second")
        );
    }
    sim.step_once().unwrap();
    sim.step_once_with_input(["Tab".into()].into(), BTreeMap::new())
        .unwrap();
    assert_eq!(
        sim.core.borrow().menu.as_ref().unwrap().focus.as_deref(),
        Some("third")
    );
}

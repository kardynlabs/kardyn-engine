use kardyn_core::{
    HudItem, WorldSnapshot,
    menu::{Menu, Theme, Widget},
};
use kardyn_runtime::{SaveStorage, Simulation, SimulationConfig};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn scene() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/soundcheck-2d/profile.toml")
}

fn menu(snapshot: &WorldSnapshot) -> &Menu {
    let Some(HudItem::Menu { state }) = snapshot.hud.last() else {
        panic!("expected a listener profile");
    };
    state
}

fn has_text(snapshot: &WorldSnapshot, expected: &str) -> bool {
    snapshot
        .hud
        .iter()
        .any(|item| matches!(item, HudItem::Text { text, .. } if text == expected))
}

fn press(sim: &mut Simulation, key: &str) {
    sim.step_once_with_input([key.to_owned()].into(), Default::default())
        .unwrap();
    sim.step_once().unwrap();
}

#[test]
fn profile_replay_scrolls_to_hidden_controls_and_applies_accessibility_options() {
    let log =
        serde_json::from_str(include_str!("../../../examples/soundcheck-2d/profile.json")).unwrap();
    let mut sim = Simulation::from_scene_file_with_options(scene(), true, Some(log)).unwrap();
    sim.step_ticks(3).unwrap();
    let snap = sim.snapshot();
    let state = menu(&snap);
    assert!(state.accepts_text());
    assert_eq!(state.text_value("name", ""), "Renée");
    let visible_height = |state: &Menu, id: &str| {
        let layout = state.layout(800, 600);
        layout
            .cells
            .iter()
            .find(|c| c.widget.id() == Some(id))
            .unwrap()
            .clip
            .h
    };
    assert_eq!(visible_height(state, "large"), 0.0);
    sim.step_ticks(16).unwrap();
    let snap = sim.snapshot();
    let state = menu(&snap);
    assert_eq!(state.focus.as_deref(), Some("large"));
    assert!(visible_height(state, "large") > 40.);
    assert_eq!(visible_height(state, "name"), 0.);
    sim.step_ticks(6).unwrap();
    let applied = sim.snapshot();
    assert!(has_text(&applied, "Hola, Renée"));
    assert!(has_text(&applied, "[Campanilla]"));
    assert!(applied.hud.iter().any(
        |h| matches!(h,HudItem::Text { text, scale, .. } if text == "Hola, Renée" && *scale > 1.5)
    ));
    assert!(
        applied
            .audio_events
            .iter()
            .any(|e| e.clip == "ready" && e.bus == Some(kardyn_core::AudioBus::Ui))
    );
    // The level bars remain still while the caption is visible.
    sim.step_ticks(12).unwrap();
    assert_eq!(applied.hud, sim.snapshot().hud);
    sim.step_ticks(63).unwrap();
    assert!(!has_text(&sim.snapshot(), "[Campanilla]"));
    press(&mut sim, "KeyP");
    let snap = sim.snapshot();
    let reopened = menu(&snap);
    assert_eq!(reopened.theme(), Theme::Contrast);
    assert!(
        reopened
            .layout(800, 600)
            .cells
            .iter()
            .any(|c| matches!(c.widget, Widget::Label {text,..} if text=="Perfil de oyente"))
    );
}

#[test]
fn a_saved_unicode_name_survives_restart_and_discarded_edits() {
    let dir = tempfile::tempdir().unwrap();
    let load = || {
        Simulation::from_scene_file_with_storage(
            scene(),
            SimulationConfig::default(),
            SaveStorage::Directory(dir.path().to_owned()),
        )
        .unwrap()
    };
    let mut sim = load();
    sim.step_once_with_text_input(
        Default::default(),
        Default::default(),
        [0.5; 2],
        [0.; 2],
        "François",
    )
    .unwrap();
    for _ in 0..6 {
        press(&mut sim, "Tab");
    }
    press(&mut sim, "Enter");
    let before = sim.snapshot();
    assert!(has_text(&before, "Hello, François"));
    sim.step_once().unwrap();
    assert_ne!(before.hud, sim.snapshot().hud);
    let prefs = dir.path().join("preferences/settings.json");
    let original = fs::read(&prefs).unwrap();
    let mut fresh = load();
    press(&mut fresh, "Backspace");
    assert_eq!(menu(&fresh.snapshot()).text_value("name", ""), "Françoi");
    press(&mut fresh, "ArrowUp");
    press(&mut fresh, "Enter");
    assert!(has_text(&fresh.snapshot(), "Hello, François"));
    assert_eq!(fs::read(prefs).unwrap(), original);
}

#[test]
fn invalid_profile_and_failed_save_preserve_preferences_and_the_draft() {
    let dir = tempfile::tempdir().unwrap();
    let prefs = dir.path().join("preferences");
    fs::create_dir(&prefs).unwrap();
    let path = prefs.join("settings.json");
    let invalid = serde_json::json!({
        "soundcheck.listener.v1": r#"{"name":"\ud800","language":"es","contrast":true,"motion":false,"captions":true,"large":false}"#,
        "unrelated": "untouched"
    });
    let original = serde_json::to_vec(&invalid).unwrap();
    fs::write(&path, &original).unwrap();
    let mut sim = Simulation::from_scene_file_with_storage(
        scene(),
        SimulationConfig::default(),
        SaveStorage::Directory(dir.path().to_owned()),
    )
    .unwrap();
    sim.step_once_with_text_input(
        Default::default(),
        Default::default(),
        [0.5; 2],
        [0.; 2],
        "María",
    )
    .unwrap();
    assert_eq!(menu(&sim.snapshot()).theme(), Theme::Dark);
    assert_eq!(fs::read(&path).unwrap(), original);

    // Simulate an unwritable destination without relying on permission bits.
    let backup = dir.path().join("backup");
    fs::rename(&prefs, &backup).unwrap();
    fs::write(&prefs, b"blocked").unwrap();
    for _ in 0..6 {
        press(&mut sim, "Tab");
    }
    press(&mut sim, "Enter");
    let failed = sim.snapshot();
    let state = menu(&failed);
    assert!(
        state
            .layout(800, 600)
            .cells
            .iter()
            .any(|c| matches!(c.widget, Widget::Input { value, .. } if value == "María"))
    );
    assert!(state.layout(800, 600).cells.iter().any(
        |c| matches!(c.widget, Widget::Label { text, .. } if text.starts_with("Save failed"))
    ));
    assert_eq!(fs::read(backup.join("settings.json")).unwrap(), original);
    fs::remove_file(&prefs).unwrap();
    fs::rename(&backup, &prefs).unwrap();
    for _ in 0..6 {
        press(&mut sim, "Tab");
    }
    press(&mut sim, "Enter");
    assert!(has_text(&sim.snapshot(), "Hello, María"));
    let stored: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(stored["unrelated"], "untouched");
}

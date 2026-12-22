use kardyn_core::{
    HudItem, WorldSnapshot,
    menu::{Menu, Widget},
    touch::{Phase, Touch, TouchInput, Viewport},
};
use kardyn_runtime::{SaveStorage, Simulation, SimulationConfig};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn scene() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/soundcheck-2d/scene.toml")
}

fn menu(snapshot: &WorldSnapshot) -> &Menu {
    assert!(
        matches!(snapshot.hud.first(), Some(HudItem::Text { text, .. }) if text.starts_with("AUDIO"))
    );
    let Some(HudItem::Menu { state }) = snapshot.hud.last() else {
        panic!("expected settings above HUD");
    };
    state
}

fn center(state: &Menu, view: Viewport, id: &str) -> [f32; 2] {
    let layout = state.layout(view.width, view.height);
    let panel = layout.panel;
    let [l, t, r, b] = view.insets;
    assert!(panel.x >= l && panel.y >= t);
    assert!(panel.x + panel.w <= view.width as f32 - r);
    assert!(panel.y + panel.h <= view.height as f32 - b);
    let bounds = layout
        .cells
        .iter()
        .find(|c| c.widget.id() == Some(id))
        .unwrap()
        .bounds;
    [bounds.x + bounds.w / 2., bounds.y + bounds.h / 2.]
}

fn touch_step(sim: &mut Simulation, touch: &mut TouchInput) -> WorldSnapshot {
    let frame = touch.frame(sim.snapshot().tick + 1);
    sim.step_once_with_full_input(
        frame.keys_down,
        frame.axes,
        frame.mouse_pos,
        frame.scroll_delta,
    )
    .unwrap();
    sim.snapshot()
}

fn bars(snap: &WorldSnapshot) -> Vec<f32> {
    snap.hud
        .iter()
        .filter_map(|item| match item {
            HudItem::Bar { value, .. } => Some(*value),
            _ => None,
        })
        .collect()
}

#[test]
fn rotation_cancels_drag_and_replays_the_new_hit_regions() {
    let mut sim = Simulation::from_scene_file_for_recording(scene()).unwrap();
    let portrait = Viewport {
        width: 720,
        height: 1440,
        scale: 2.,
        insets: [8., 88., 0., 48.],
    };
    let landscape = Viewport {
        width: 1440,
        height: 720,
        scale: 2.,
        insets: [88., 8., 16., 42.],
    };
    let mut input = TouchInput::default();
    input.set_menu(true);
    input.resize(portrait);
    let start = touch_step(&mut sim, &mut input);
    input.event(Touch {
        id: 1,
        phase: Phase::Down,
        position: center(menu(&start), portrait, "master"),
    });
    let drag = touch_step(&mut sim, &mut input);
    assert_eq!(menu(&drag).value("master", 80), 50);

    input.resize(landscape);
    input.event(Touch {
        id: 1,
        phase: Phase::Move,
        position: [0., 0.],
    });
    let rotated = touch_step(&mut sim, &mut input);
    assert_eq!(menu(&rotated).value("master", 80), 50);
    let position = center(menu(&rotated), landscape, "apply");
    for phase in [Phase::Down, Phase::Up] {
        input.event(Touch {
            id: 2,
            phase,
            position,
        });
    }
    let applied = touch_step(&mut sim, &mut input);
    assert_eq!(bars(&applied), [0.5, 0.6, 0.7]);

    let bytes = serde_json::to_vec(&sim.take_recorded_log().unwrap()).unwrap();
    let mut replay = Simulation::from_scene_file_with_options(
        scene(),
        true,
        Some(serde_json::from_slice(&bytes).unwrap()),
    )
    .unwrap();
    for expected in [start, drag, rotated, applied] {
        replay.step_once().unwrap();
        assert_eq!(replay.snapshot(), expected);
    }
}

fn launch(root: &Path) -> Simulation {
    Simulation::from_scene_file_with_storage(
        scene(),
        SimulationConfig::default(),
        SaveStorage::Directory(root.to_owned()),
    )
    .unwrap()
}

fn press(sim: &mut Simulation, key: &str) {
    sim.step_once_with_input([key.to_owned()].into(), Default::default())
        .unwrap();
    sim.step_once().unwrap();
}

fn apply(sim: &mut Simulation) {
    for _ in 0..5 {
        press(sim, "Tab");
    }
    press(sim, "Enter");
}

#[test]
fn failed_apply_can_retry_and_cancel_preserves_the_saved_levels() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("preferences/settings.json");
    fs::create_dir_all(&path).unwrap();
    let mut sim = launch(dir.path());
    press(&mut sim, "ArrowLeft");
    apply(&mut sim);
    let snapshot = sim.snapshot();
    assert!(
        menu(&snapshot).layout(1280, 720).cells.iter().any(
            |cell| matches!(cell.widget, Widget::Label{text,..} if text.contains("Save failed"))
        )
    );
    fs::remove_dir(&path).unwrap();
    apply(&mut sim);
    assert_eq!(bars(&sim.snapshot()), [0.75, 0.6, 0.7]);
    let saved = fs::read(&path).unwrap();
    let mut fresh = launch(dir.path());
    press(&mut fresh, "ArrowRight");
    press(&mut fresh, "GamepadStart");
    assert_eq!(bars(&fresh.snapshot()), [0.75, 0.6, 0.7]);
    assert_eq!(fs::read(&path).unwrap(), saved);
}

#[test]
fn keyboard_and_controller_sample_replay_applies_the_mix() {
    let log =
        serde_json::from_str(include_str!("../../../examples/soundcheck-2d/replay.json")).unwrap();
    let mut sim = Simulation::from_scene_file_with_options(scene(), true, Some(log)).unwrap();
    for _ in 0..40 {
        sim.step_once().unwrap();
    }
    assert_eq!(bars(&sim.snapshot()), [0.75, 0.65, 0.65]);
    press(&mut sim, "KeyP");
    let snap = sim.snapshot();
    let layout = menu(&snap).layout(1280, 720);
    assert!(
        layout
            .cells
            .iter()
            .any(|c| matches!(c.widget, Widget::Toggle { value: false, .. }))
    );
    assert!(
        layout
            .cells
            .iter()
            .any(|c| matches!(c.widget, Widget::Choice{ value,.. } if value == "bass"))
    );
}

#[test]
fn preview_toggle_controls_rendered_sound_without_muting_the_mix() {
    for preview in [true, false] {
        let mut sim = Simulation::from_scene_file_for_recording(scene()).unwrap();
        sim.enable_audio_recording();
        for _ in 0..3 {
            press(&mut sim, "Tab");
        }
        if !preview {
            press(&mut sim, "Enter");
        }
        press(&mut sim, "ArrowUp");
        press(&mut sim, "ArrowLeft");
        sim.step_ticks(30).unwrap();
        assert_eq!(menu(&sim.snapshot()).value("sfx", 70), 65);
        let pcm = kardyn_core::mix_events_stereo_pcm(
            22_050,
            sim.fixed_dt(),
            sim.snapshot().tick,
            &sim.audio_clips(),
            &sim.recorded_audio_events(),
            None,
        )
        .unwrap();
        assert!(!pcm.is_empty());
        assert_eq!(pcm.iter().any(|&sample| sample != 0), preview);
        assert!(
            pcm.as_chunks::<2>()
                .0
                .iter()
                .all(|frame| frame[0] == frame[1])
        );
    }
}

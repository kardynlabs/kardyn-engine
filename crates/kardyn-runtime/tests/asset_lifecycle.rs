#![cfg(not(any(target_os = "android", target_os = "ios")))]

use kardyn_render::WindowHost;
use kardyn_runtime::{InteractiveHost, Simulation};
use std::fs;

#[test]
fn only_committed_replacements_reset_the_desktop_asset_cache() {
    let dir = tempfile::tempdir().unwrap();
    let start = dir.path().join("scene.toml");
    let next = dir.path().join("next.toml");
    let source = "[scene]\nname='first'\nmode='2d'\nscenes=['next.toml']";
    fs::write(&start, source).unwrap();
    fs::write(&next, "[scene]\nname='second'\nmode='2d'").unwrap();
    let mut sim = Simulation::from_scene_file(&start).unwrap();
    assert!(sim.preload_scene("next.toml"));
    assert!(sim.load_scene("next.toml"));
    let mut host = InteractiveHost::new(start.clone(), sim, None, None);
    assert!(!host.take_asset_reset());
    host.step_tick(&Default::default()).unwrap();
    assert_eq!(host.snapshot().scene_name, "second");
    assert!(host.take_asset_reset());
    assert!(!host.take_asset_reset());
    fs::write(&start, "invalid").unwrap();
    assert!(host.on_reset().is_err());
    assert_eq!(host.snapshot().scene_name, "second");
    assert!(!host.take_asset_reset());
    fs::write(&start, source).unwrap();
    host.on_reset().unwrap();
    assert!(host.take_asset_reset());
    assert!(!host.take_asset_reset());

    fs::write(&next, "invalid").unwrap();
    let mut sim = Simulation::from_scene_file(&start).unwrap();
    assert!(sim.load_scene("next.toml"));
    let mut host = InteractiveHost::new(start, sim, None, None);
    assert!(host.step_tick(&Default::default()).is_err());
    assert_eq!(host.snapshot().scene_name, "first");
    assert!(!host.take_asset_reset());
}

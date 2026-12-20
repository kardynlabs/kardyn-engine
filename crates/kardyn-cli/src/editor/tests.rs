use super::*;

fn sample(mode: &str, extra: &str) -> (tempfile::TempDir, Editor) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scene.toml");
    fs::write(&path,format!("[scene]\nname='edit'\nmode='{mode}'\n[camera]\nposition=[0.0,0.0,10.0]\northo_height=7.2\n[[scripts]]\npath='missing.ts'\n[[entities]]\nname='crate' # my label\n{extra}")).unwrap();
    let host = Editor::load(path, 1280, 720).unwrap();
    (dir, host)
}
fn frame(host: &mut Editor, keys: &[&str], x: f32, y: f32) {
    host.step_tick_with_input(
        &keys.iter().map(|k| k.to_string()).collect(),
        &BTreeMap::new(),
        [x / 1280., y / 720.],
        [0., 0.],
    )
    .unwrap();
}

#[test]
fn drag_preview_undo_redo_and_explicit_save() {
    let (_dir, mut host) = sample(
        "2d",
        "[entities.transform]\r\nposition = [0.0, # x\r\n   0.00, 0.00] # keep\r\n",
    );
    let before = host.original.clone();
    frame(&mut host, &["MouseLeft"], 717., 360.);
    frame(&mut host, &["MouseLeft", "Shift"], 819., 360.);
    frame(&mut host, &[], 819., 360.);
    assert_eq!(host.entries[0].current.position, [1., 0., 0.]);
    assert_eq!(host.snapshot().entities[0].position, [1., 0., 0.]);
    assert_eq!(host.snapshot().tick, 0);
    assert_eq!(fs::read_to_string(&host.path).unwrap(), before);
    assert!(!host.allow_close());
    frame(&mut host, &["KeyU"], 0., 0.);
    assert!(!host.dirty());
    frame(&mut host, &["KeyY"], 0., 0.);
    assert!(host.dirty());
    frame(&mut host, &["KeyS"], 0., 0.);
    assert!(host.allow_close());
    assert_eq!(
        fs::read_to_string(&host.path).unwrap(),
        before.replace("[0.0, # x", "[1.0, # x")
    );
}

#[test]
fn absent_inline_and_table_transforms_keep_unrelated_text() {
    for source in [
        "",
        "transform = { position = [1.0, 0.0, 0.0] } # keep\n",
        "[entities.transform] # keep\nposition = [0.0,0.0,0.0]\n",
    ] {
        let (_dir, mut host) = sample("3d", source);
        frame(&mut host, &["Digit2"], 0., 0.);
        frame(&mut host, &["MouseLeft"], 1100., 148.);
        frame(&mut host, &["MouseLeft"], 1145., 148.);
        frame(&mut host, &[], 1145., 148.);
        assert_eq!(host.entries[0].current.rotation_deg[1], 45.);
        host.action(Action::Save).unwrap();
        assert!(host.original.contains("# my label"));
        if !source.is_empty() {
            assert!(host.original.contains("# keep"));
        }
        let parsed = Scene::from_file(&host.path).unwrap();
        assert_eq!(parsed.entities[0].transform.rotation_deg, [0., 45., 0.]);
        host.action(Action::Mode(Tool::Scale)).unwrap();
        frame(&mut host, &["MouseLeft"], 1100., 111.);
        frame(&mut host, &["MouseLeft"], 1150., 111.);
        frame(&mut host, &[], 1150., 111.);
        host.action(Action::Save).unwrap();
        assert_eq!(
            Scene::from_file(&host.path).unwrap().entities[0]
                .transform
                .scale,
            [1.5, 1., 1.]
        );
    }
}

#[test]
fn external_edits_survive_and_parent_moves_update_children() {
    let (_dir, mut host) = sample(
        "3d",
        "[[entities]]\nname='lid'\nparent='crate'\n[entities.transform]\nposition=[1.0,0.0,0.0]\n",
    );
    host.apply(
        0,
        TransformDesc {
            position: [2., 0., 0.],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(host.snapshot().entities[1].position, [3., 0., 0.]);
    let external = format!("{}# someone else\n", host.original);
    fs::write(&host.path, &external).unwrap();
    assert!(host.action(Action::Save).is_err());
    assert!(host.dirty());
    assert_eq!(fs::read_to_string(&host.path).unwrap(), external);
    assert!(!host.allow_close());
    assert!(host.allow_close());
}

#[test]
fn editor_renders_a_real_scene_and_selects_from_the_list() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/gltf-3d/scene.toml");
    let mut host = Editor::load(path, 1280, 720).unwrap();
    frame(&mut host, &["MouseLeft"], 80., 150.);
    assert_eq!(host.entries[host.selected].name, "crystal_beacon");
    let snap = host.snapshot();
    let mut renderer = kardyn_render::HeadlessRenderer::new().unwrap();
    let pixels = renderer
        .render_to_rgba(&snap, &snap.camera, 1280, 720, host.path.parent())
        .unwrap();
    // Selected row, away from text and the rendered mesh.
    let pixel = &pixels[(160 * 1280 + 202) * 4..][..4];
    assert!(pixel[1] > pixel[0] && pixel[2] > pixel[0] && pixel[1] > 150);
}

#[test]
fn orbit_and_focus_only_affect_the_preview() {
    let (_dir, mut host) = sample("3d", "[entities.transform]\nposition=[1.0,2.0,3.0]\n");
    let before = host.cam.position;
    frame(&mut host, &["MouseRight"], 400., 400.);
    frame(&mut host, &["MouseRight"], 460., 470.);
    assert_ne!(host.cam.position, before);
    frame(&mut host, &["KeyF"], 0., 0.);
    assert_eq!(host.cam.target, [1., 2., 3.]);
    assert!(!host.dirty());
    assert_eq!(host.snapshot().tick, 0);
    assert_eq!(host.original, fs::read_to_string(&host.path).unwrap());
}

#[test]
fn prefab_override_leaves_source_and_unrelated_fields_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let scene = dir.path().join("scene.toml");
    let prefab = dir.path().join("crate.toml");
    let source = "[entity]\n[entity.transform]\nposition=[2.0,1.0,0.0]\nscale=[1.0,2.0,1.0]\n";
    fs::write(&prefab, source).unwrap();
    fs::write(
        &scene,
        "[scene]\nname='edit'\nmode='3d'\n[[entities]]\nname='box'\nprefab='crate.toml'\n",
    )
    .unwrap();
    let mut host = Editor::load(scene.clone(), 1280, 720).unwrap();
    assert_eq!(host.entries[0].current.position, [2., 1., 0.]);
    host.entries[0].current.position[0] = 7.;
    host.action(Action::Save).unwrap();
    let t = Scene::from_file(scene).unwrap().entities[0]
        .transform
        .clone();
    assert_eq!(t.position, [7., 1., 0.]);
    assert_eq!(t.scale, [1., 2., 1.]);
    assert_eq!(fs::read_to_string(prefab).unwrap(), source);
}

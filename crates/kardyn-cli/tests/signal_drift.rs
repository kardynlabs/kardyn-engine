use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Output};

fn cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kardyn"))
        .current_dir(cwd)
        .env("KARDYN_TELEMETRY", "0")
        .args(args)
        .output()
        .unwrap()
}

fn success(cwd: &Path, args: &[&str]) -> String {
    let out = cli(cwd, args);
    assert!(
        out.status.success(),
        "{args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn signal_drift_end_to_end_validate_replay_package_and_exports() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let project = repo.join("examples/signal-drift");
    let replay = project.join("replay.json");
    let temp = tempfile::tempdir().unwrap();

    // 1. Validate dependency graph and transitive consumers of shared.ts.
    let report: Value = serde_json::from_str(&success(
        &repo,
        &[
            "validate",
            project.to_str().unwrap(),
            "--json",
            "--affected-by",
            "shared.ts",
        ],
    ))
    .unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["entry_scene"], "scene.toml");
    assert_eq!(
        report["affected"],
        json!([
            "arena.toml",
            "arena.ts",
            "scene.toml",
            "summary.toml",
            "summary.ts",
            "title.ts"
        ])
    );

    // 2. Deterministic headless replay across title -> arena -> summary.
    let test_out = success(
        &repo,
        &[
            "test",
            "--headless",
            project.join("scene.toml").to_str().unwrap(),
            "--replay",
            replay.to_str().unwrap(),
        ],
    );
    assert!(test_out.contains("PASS"));
    assert!(test_out.contains("deterministic=true"));
    assert!(test_out.contains("signal-drift-summary"));

    // 3. Inspect final state on summary scene.
    let inspected: Value = serde_json::from_str(&success(
        &repo,
        &[
            "inspect",
            project.join("scene.toml").to_str().unwrap(),
            "--ticks",
            "420",
            "--replay",
            replay.to_str().unwrap(),
        ],
    ))
    .unwrap();
    let hud_texts: Vec<&str> = inspected["hud"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["text"].as_str())
        .collect();
    assert!(
        hud_texts.contains(&"SIGNAL LOCKED"),
        "expected SIGNAL LOCKED in HUD: {hud_texts:?}"
    );
    assert!(
        hud_texts
            .iter()
            .any(|text| text.starts_with("Score: ") && *text != "Score: 0"),
        "expected nonzero Score in HUD: {hud_texts:?}"
    );

    // 4. Package with determinism check and verify manifest.
    let bundle = temp.path().join("bundle");
    success(
        &repo,
        &[
            "package",
            project.to_str().unwrap(),
            "--out",
            bundle.to_str().unwrap(),
            "--replay",
            replay.to_str().unwrap(),
            "--verify",
        ],
    );
    success(&repo, &["verify", bundle.to_str().unwrap()]);

    // 5. Export standalone native binary and run the full replay headlessly.
    let native_dir = temp.path().join("native");
    success(
        &repo,
        &[
            "export",
            "--native",
            project.to_str().unwrap(),
            "--out",
            native_dir.to_str().unwrap(),
            "--name",
            "signal-drift",
        ],
    );
    let binary = native_dir.join(if cfg!(windows) {
        "signal-drift.exe"
    } else {
        "signal-drift"
    });
    let native_run = Command::new(&binary)
        .env("KARDYN_TELEMETRY", "0")
        .env("KARDYN_GAME_DATA_HOME", temp.path().join("data-home"))
        .args([
            "--headless",
            "--ticks",
            "420",
            "--replay",
            replay.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        native_run.status.success(),
        "native run failed: {}",
        String::from_utf8_lossy(&native_run.stderr)
    );

    // 6. Export browser bundle and verify all scenes and transpiled scripts are present.
    let web_dir = temp.path().join("web");
    success(
        &repo,
        &[
            "export",
            "--web",
            project.to_str().unwrap(),
            "--out",
            web_dir.to_str().unwrap(),
        ],
    );
    for expected in [
        "index.html",
        "manifest.json",
        "scene.json",
        "kardyn.js",
        "assets/scene.json",
        "assets/arena.json",
        "assets/summary.json",
        "assets/title.js",
        "assets/arena.js",
        "assets/summary.js",
        "assets/shared.js",
    ] {
        assert!(
            web_dir.join(expected).is_file(),
            "missing exported web file: {expected}"
        );
    }
}

#[test]
fn signal_drift_init_template_scaffolds_validates_tests_packages_and_exports() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("my-signal-drift");

    // 1. Reject --mode 3d without creating the target directory.
    let invalid = temp.path().join("invalid-3d");
    let invalid_out = cli(
        temp.path(),
        &[
            "init",
            invalid.to_str().unwrap(),
            "--template",
            "signal-drift",
            "--mode",
            "3d",
        ],
    );
    assert!(!invalid_out.status.success());
    assert!(
        String::from_utf8_lossy(&invalid_out.stderr)
            .contains("--template signal-drift requires --mode 2d (or omit --mode)")
    );
    assert!(!invalid.exists());

    // 2. Refuse partial overwrite when any template file already exists without --force.
    let guarded = temp.path().join("guarded");
    std::fs::create_dir_all(&guarded).unwrap();
    std::fs::write(guarded.join("README.md"), "existing notes").unwrap();
    let guarded_out = cli(
        temp.path(),
        &[
            "init",
            guarded.to_str().unwrap(),
            "--template",
            "signal-drift",
        ],
    );
    assert!(!guarded_out.status.success());
    assert_eq!(
        std::fs::read_to_string(guarded.join("README.md")).unwrap(),
        "existing notes"
    );
    assert!(!guarded.join("scene.toml").exists());
    assert!(!guarded.join("arena.toml").exists());

    // 3. Scaffold without --mode and verify standalone layout and imports.
    success(
        temp.path(),
        &[
            "init",
            project.to_str().unwrap(),
            "--template",
            "signal-drift",
        ],
    );
    for expected in [
        "scene.toml",
        "arena.toml",
        "summary.toml",
        "title.ts",
        "arena.ts",
        "summary.ts",
        "shared.ts",
        "replay.json",
        "README.md",
        "tsconfig.json",
        "sdk/kardyn.d.ts",
        "AGENTS.md",
        ".mcp.json",
        ".agents/skills/kardyn-game-dev/SKILL.md",
        ".agents/skills/kardyn-mcp-testing/SKILL.md",
    ] {
        assert!(
            project.join(expected).is_file(),
            "missing scaffolded file: {expected}"
        );
    }
    assert!(!project.join("script.ts").exists());

    for script in ["title.ts", "arena.ts", "summary.ts", "shared.ts"] {
        let src = std::fs::read_to_string(project.join(script)).unwrap();
        assert!(
            src.contains("from \"./sdk/kardyn\""),
            "expected standalone sdk import in {script}"
        );
        assert!(
            !src.contains("../../sdk/kardyn"),
            "unexpected repo-relative sdk import in {script}"
        );
    }

    let scene = kardyn_core::Scene::from_file(project.join("scene.toml")).unwrap();
    assert_eq!(scene.scene.name, "my-signal-drift");
    let replay_log = kardyn_core::InputLog::from_file(project.join("replay.json")).unwrap();
    assert_eq!(replay_log.scene, "my-signal-drift");

    // 4. Refuse overwrite without --force and allow overwrite with --force.
    let no_force = cli(
        temp.path(),
        &[
            "init",
            project.to_str().unwrap(),
            "--template",
            "signal-drift",
        ],
    );
    assert!(!no_force.status.success());
    success(
        temp.path(),
        &[
            "init",
            project.to_str().unwrap(),
            "--template",
            "signal-drift",
            "--force",
        ],
    );

    // 5. Validate standalone project and affected-by shared.ts.
    success(temp.path(), &["validate", project.to_str().unwrap()]);
    let report: Value = serde_json::from_str(&success(
        temp.path(),
        &[
            "validate",
            project.to_str().unwrap(),
            "--affected-by",
            "shared.ts",
            "--json",
        ],
    ))
    .unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["entry_scene"], "scene.toml");
    assert_eq!(
        report["affected"],
        json!([
            "arena.toml",
            "arena.ts",
            "scene.toml",
            "summary.toml",
            "summary.ts",
            "title.ts"
        ])
    );

    // 6. Run deterministic 420-tick headless replay and inspect final HUD.
    let replay = project.join("replay.json");
    let scene_path = project.join("scene.toml");
    let test_out = success(
        temp.path(),
        &[
            "test",
            "--headless",
            scene_path.to_str().unwrap(),
            "--replay",
            replay.to_str().unwrap(),
        ],
    );
    assert!(test_out.contains("PASS"));
    assert!(test_out.contains("420 ticks"));
    assert!(test_out.contains("deterministic=true"));
    assert!(test_out.contains("signal-drift-summary"));

    let inspected: Value = serde_json::from_str(&success(
        temp.path(),
        &[
            "inspect",
            scene_path.to_str().unwrap(),
            "--ticks",
            "420",
            "--replay",
            replay.to_str().unwrap(),
        ],
    ))
    .unwrap();
    let hud_texts: Vec<&str> = inspected["hud"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["text"].as_str())
        .collect();
    assert!(
        hud_texts.contains(&"SIGNAL LOCKED"),
        "expected SIGNAL LOCKED in HUD: {hud_texts:?}"
    );
    assert!(
        hud_texts.contains(&"Score: 878"),
        "expected Score: 878 in HUD: {hud_texts:?}"
    );

    // 7. Package, verify, native export, and web export all succeed.
    let bundle = temp.path().join("bundle");
    success(
        temp.path(),
        &[
            "package",
            project.to_str().unwrap(),
            "--replay",
            replay.to_str().unwrap(),
            "--verify",
            "--out",
            bundle.to_str().unwrap(),
        ],
    );
    success(temp.path(), &["verify", bundle.to_str().unwrap()]);

    let native_dir = temp.path().join("native");
    success(
        temp.path(),
        &[
            "export",
            "--native",
            project.to_str().unwrap(),
            "--out",
            native_dir.to_str().unwrap(),
        ],
    );
    let web_dir = temp.path().join("web");
    success(
        temp.path(),
        &[
            "export",
            "--web",
            project.to_str().unwrap(),
            "--out",
            web_dir.to_str().unwrap(),
            "--force",
        ],
    );
    for expected in [
        "index.html",
        "manifest.json",
        "scene.json",
        "kardyn.js",
        "assets/scene.json",
        "assets/arena.json",
        "assets/summary.json",
        "assets/title.js",
        "assets/arena.js",
        "assets/summary.js",
        "assets/shared.js",
    ] {
        assert!(
            web_dir.join(expected).is_file(),
            "missing exported web file: {expected}"
        );
    }

    // 8. Customizing title.ts and shared.ts keeps validate and web export green.
    let title_path = project.join("title.ts");
    let custom_title = std::fs::read_to_string(&title_path)
        .unwrap()
        .replace("SIGNAL DRIFT", "ORBIT RELAY");
    std::fs::write(&title_path, custom_title).unwrap();
    let shared_path = project.join("shared.ts");
    let custom_shared = std::fs::read_to_string(&shared_path)
        .unwrap()
        .replace("[0.16, 1, 0.86, 1]", "[0.22, 0.94, 0.78, 1]");
    std::fs::write(&shared_path, custom_shared).unwrap();

    success(temp.path(), &["validate", project.to_str().unwrap()]);
    success(
        temp.path(),
        &[
            "export",
            "--web",
            project.to_str().unwrap(),
            "--out",
            web_dir.to_str().unwrap(),
            "--force",
        ],
    );
    assert!(
        std::fs::read_to_string(web_dir.join("assets/title.js"))
            .unwrap()
            .contains("ORBIT RELAY")
    );
}

#[test]
fn signal_drift_fifteen_minute_cold_start_tutorial() {
    let temp = tempfile::tempdir().unwrap();
    let isolated_home = temp.path().join("home");
    std::fs::create_dir_all(&isolated_home).unwrap();

    let run = |cwd: &Path, args: &[&str]| -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_kardyn"))
            .current_dir(cwd)
            .env("KARDYN_TELEMETRY", "0")
            .env("HOME", &isolated_home)
            .env("XDG_CONFIG_HOME", isolated_home.join(".config"))
            .env("XDG_DATA_HOME", isolated_home.join(".local/share"))
            .args(args)
            .output()
            .expect("run standalone kardyn");
        assert!(
            output.status.success(),
            "kardyn {:?} failed:\nstdout:\n{}\nstderr:\n{}",
            args,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("utf8 stdout")
    };

    // Step 2: scaffold standalone project outside the engine checkout.
    run(
        temp.path(),
        &["init", "my-game", "--template", "signal-drift"],
    );
    let project = temp.path().join("my-game");

    // Verify generated README aligns with the safe starter workflow and custom replay guidance.
    let generated_readme = std::fs::read_to_string(project.join("README.md")).unwrap();
    for expected in [
        "NEON RELAY",
        "RGBA color palette",
        "dashCooldown",
        "54",
        "kardyn validate . --affected-by shared.ts --json",
        "kardyn inspect scene.toml --ticks 420 --replay replay.json",
        "SIGNAL LOCKED",
        "Score: 878",
        "custom-replay.json",
        "kardyn test --headless scene.toml --ticks 900 --replay custom-replay.json",
        "kardyn inspect scene.toml --ticks 900 --replay custom-replay.json",
    ] {
        assert!(
            generated_readme.contains(expected),
            "generated README missing '{expected}':\n{generated_readme}"
        );
    }
    let replay_step_idx = generated_readme
        .find("kardyn test --headless scene.toml --replay replay.json")
        .expect("bundled replay step");
    let optional_idx = generated_readme
        .find("Optional physics and layout tuning")
        .expect("optional tuning step");
    assert!(
        optional_idx > replay_step_idx,
        "optional physics/layout tuning must come after bundled replay verification"
    );

    // Step 4: apply the guide's exact default edits (title, palette, dashCooldown).
    let title_path = project.join("title.ts");
    let title = std::fs::read_to_string(&title_path).unwrap();
    let edited_title = title.replace(
        "backdrop(w, \"SIGNAL DRIFT\", false);",
        "backdrop(w, \"NEON RELAY\", false);",
    );
    assert_ne!(
        title, edited_title,
        "title.ts must contain SIGNAL DRIFT heading"
    );
    std::fs::write(&title_path, edited_title).unwrap();

    let shared_path = project.join("shared.ts");
    let shared = std::fs::read_to_string(&shared_path).unwrap();
    let edited_shared = shared
        .replace(
            "export const mint: Color = [0.16, 1, 0.86, 1];",
            "export const mint: Color = [0.22, 0.95, 1, 1];",
        )
        .replace(
            "export const gold: Color = [1, 0.78, 0.18, 1];",
            "export const gold: Color = [1, 0.68, 0.14, 1];",
        );
    assert_ne!(
        shared, edited_shared,
        "shared.ts must contain stock palette"
    );
    std::fs::write(&shared_path, edited_shared).unwrap();

    let arena_path = project.join("arena.ts");
    let arena = std::fs::read_to_string(&arena_path).unwrap();
    let edited_arena = arena.replace("const dashCooldown = 72;", "const dashCooldown = 54;");
    assert_ne!(
        arena, edited_arena,
        "arena.ts must contain dashCooldown = 72"
    );
    std::fs::write(&arena_path, edited_arena).unwrap();

    // Step 4 Edit 3: validate --affected-by shared.ts --json lists all 6 files.
    let val_stdout = run(
        &project,
        &["validate", ".", "--affected-by", "shared.ts", "--json"],
    );
    let val_json: Value = serde_json::from_str(&val_stdout).expect("validate json");
    let affected: Vec<&str> = val_json["affected"]
        .as_array()
        .expect("affected array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(
        affected.len(),
        6,
        "expected 6 affected files, got {affected:?}"
    );
    for expected in [
        "arena.toml",
        "arena.ts",
        "scene.toml",
        "summary.toml",
        "summary.ts",
        "title.ts",
    ] {
        assert!(
            affected.contains(&expected),
            "missing affected file '{expected}' in {affected:?}"
        );
    }

    // Step 5: deterministic headless replay + inspect confirms victory and exact score.
    let test_stdout = run(
        &project,
        &[
            "test",
            "--headless",
            "scene.toml",
            "--replay",
            "replay.json",
        ],
    );
    assert!(
        test_stdout.contains("deterministic=true"),
        "stdout: {test_stdout}"
    );

    let inspect_stdout = run(
        &project,
        &[
            "inspect",
            "scene.toml",
            "--ticks",
            "420",
            "--replay",
            "replay.json",
        ],
    );
    let inspect: Value = serde_json::from_str(&inspect_stdout).expect("inspect json");
    assert_eq!(inspect["scene_name"], "signal-drift-summary");
    let hud_texts: Vec<&str> = inspect["hud"]
        .as_array()
        .expect("hud array")
        .iter()
        .filter_map(|item| item["text"].as_str())
        .collect();
    assert!(
        hud_texts.contains(&"SIGNAL LOCKED"),
        "expected SIGNAL LOCKED in {hud_texts:?}"
    );
    assert!(
        hud_texts.contains(&"Score: 878"),
        "expected Score: 878 in {hud_texts:?}"
    );

    // Step 6: export into the project's own dist/ directory.
    run(
        &project,
        &["export", "--web", ".", "--out", "dist", "--force"],
    );
    let dist = project.join("dist");
    for expected in [
        "index.html",
        "manifest.json",
        "scene.json",
        "kardyn.js",
        "audio_stream.mjs",
        "assets/title.js",
        "assets/arena.js",
        "assets/shared.js",
    ] {
        assert!(dist.join(expected).is_file(), "missing dist/{expected}");
    }
    assert!(
        std::fs::read_to_string(dist.join("assets/title.js"))
            .unwrap()
            .contains("NEON RELAY")
    );
    let exported_shared = std::fs::read_to_string(dist.join("assets/shared.js")).unwrap();
    assert!(exported_shared.contains("0.22") && exported_shared.contains("0.95"));
    assert!(
        std::fs::read_to_string(dist.join("assets/arena.js"))
            .unwrap()
            .contains("dashCooldown")
    );
}

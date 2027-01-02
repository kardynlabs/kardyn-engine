use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn invoke(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_kardyn"))
        .current_dir(dir)
        .env("KARDYN_TELEMETRY", "0")
        .args(args)
        .output()
        .unwrap()
}

fn success(dir: &Path, args: &[&str]) -> String {
    let out = invoke(dir, args);
    assert!(
        out.status.success(),
        "{args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn omitted_target_preserves_exact_text_and_json_output() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let signal_drift = repo.join("examples/signal-drift");
    let third_person = repo.join("examples/third-person-3d");

    for dir in [&signal_drift, &third_person] {
        let plain = success(dir, &["validate", "."]);
        assert!(plain.starts_with("PASS scene.toml ("));
        assert!(!plain.contains("target="));

        let raw_json = success(dir, &["validate", ".", "--json"]);
        let parsed: Value = serde_json::from_str(&raw_json).unwrap();
        assert_eq!(parsed["schema_version"], 1);
        assert!(parsed.get("target").is_none());
        assert!(parsed.get("target_validation").is_none());
    }
}

#[test]
fn signal_drift_example_and_template_pass_desktop_and_web_targets() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let example = repo.join("examples/signal-drift");

    for target in ["desktop", "web"] {
        let text = success(&example, &["validate", ".", "--target", target]);
        assert!(
            text.contains(&format!("target={target})")),
            "unexpected text for {target}: {text}"
        );

        let report: Value = serde_json::from_str(&success(
            &example,
            &[
                "validate",
                ".",
                "--target",
                target,
                "--affected-by",
                "shared.ts",
                "--json",
            ],
        ))
        .unwrap();
        assert_eq!(report["target"], target);
        assert_eq!(report["target_validation"]["target"], target);
        assert_eq!(report["target_validation"]["compatible"], true);
        assert_eq!(report["target_validation"]["error_count"], 0);
        assert_eq!(report["target_validation"]["diagnostics"], json!([]));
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
    }

    let temp = tempfile::tempdir().unwrap();
    let scaffold = temp.path().join("drift-starter");
    success(
        temp.path(),
        &[
            "init",
            scaffold.to_str().unwrap(),
            "--template",
            "signal-drift",
        ],
    );
    for target in ["desktop", "web"] {
        let out = success(&scaffold, &["validate", ".", "--target", target]);
        assert!(out.contains(&format!("target={target})")));
    }
}

#[test]
fn third_person_passes_desktop_and_is_refused_on_web_with_actionable_diagnostics_and_json() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let example = repo.join("examples/third-person-3d");

    let temp = tempfile::tempdir().unwrap();
    let scaffold = temp.path().join("tp-starter");
    success(
        temp.path(),
        &[
            "init",
            scaffold.to_str().unwrap(),
            "--template",
            "third-person-3d",
        ],
    );

    for dir in [&example, &scaffold] {
        // Desktop validation succeeds in both text and JSON modes.
        let desktop_text = success(dir, &["validate", ".", "--target", "desktop"]);
        assert!(desktop_text.contains("target=desktop)"));
        let desktop_json: Value = serde_json::from_str(&success(
            dir,
            &["validate", ".", "--target", "desktop", "--json"],
        ))
        .unwrap();
        assert_eq!(desktop_json["target"], "desktop");
        assert_eq!(desktop_json["target_validation"]["compatible"], true);
        assert_eq!(desktop_json["target_validation"]["error_count"], 0);

        // Plain web validation refuses with empty stdout and actionable stderr diagnostics.
        let web_plain = invoke(dir, &["validate", ".", "--target", "web"]);
        assert!(!web_plain.status.success());
        assert!(web_plain.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&web_plain.stderr);
        assert!(
            stderr.contains("target validation failed for 'web'"),
            "{stderr}"
        );
        assert!(stderr.contains("script.ts:"), "{stderr}");
        assert!(stderr.contains("[motion_trail]"), "{stderr}");
        assert!(stderr.contains("world.setTrail"), "{stderr}");
        assert!(stderr.contains("help:"), "{stderr}");

        // JSON web validation refuses (nonzero exit) and emits structured diagnostics on stdout.
        let web_json_out = invoke(dir, &["validate", ".", "--target", "web", "--json"]);
        assert!(!web_json_out.status.success());
        let report: Value = serde_json::from_slice(&web_json_out.stdout).unwrap();
        assert_eq!(report["schema_version"], 1);
        assert_eq!(report["target"], "web");
        assert_eq!(report["target_validation"]["target"], "web");
        assert_eq!(report["target_validation"]["compatible"], false);
        let diags = report["target_validation"]["diagnostics"]
            .as_array()
            .unwrap();
        assert_eq!(
            diags.len(),
            2,
            "expected 2 unguarded setTrail calls: {diags:#?}"
        );
        for diag in diags {
            assert_eq!(diag["file"], "script.ts");
            assert_eq!(diag["capability"], "motion_trail");
            assert_eq!(diag["symbol"], "world.setTrail");
            assert!(diag["line"].as_u64().unwrap() > 0);
            assert!(diag["column"].as_u64().unwrap() > 0);
            assert!(diag["help"].as_str().unwrap().contains("setTrail"));
        }
    }

    // Guarding setTrail makes the third-person starter pass `--target web` because
    // `moveThirdPerson` and `orbitCamera` are implemented in `web/physics.mjs`.
    let script_path = scaffold.join("script.ts");
    let guarded = fs::read_to_string(&script_path)
        .unwrap()
        .replace("w.setTrail(", "w.setTrail?.(");
    fs::write(&script_path, guarded).unwrap();
    let web_after_guard = success(&scaffold, &["validate", ".", "--target", "web"]);
    assert!(web_after_guard.contains("target=web)"));
}

#[test]
fn supported_browser_apis_and_guarded_visual_hooks_pass_web_target() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // `impact.toml` exercises `setIK`, `setAnimationMix`, `setAnimationMotion`, and `impacts.watch`.
    success(
        &repo,
        &[
            "validate",
            "examples/third-person-3d/impact.toml",
            "--target",
            "web",
        ],
    );
    // `fps-3d` guards `w.setPostProcess` with `typeof w.setPostProcess === "function"`.
    success(
        &repo,
        &["validate", "examples/fps-3d/scene.toml", "--target", "web"],
    );
}

#[test]
fn parsed_dependency_graph_catches_unsupported_web_features_without_comment_or_string_false_positives()
 {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("sub")).unwrap();

    // Unreferenced file with unguarded unsupported calls must NOT be scanned.
    fs::write(
        root.join("unused.ts"),
        "export function dead(w: any) { w.setTrail('a', null); w.setEmitter('b', null); w.setPostProcess({}); }",
    )
    .unwrap();

    // Entry script has comments, strings, templates, regexes, TypeScript types,
    // supported browser APIs (`moveThirdPerson`, `orbitCamera`, `setIK`, `setAudioAuxEffect`),
    // and guarded visual calls: none of these may trigger false positives.
    fs::write(
        root.join("entry.ts"),
        r#"import { helper } from "./sub/helper";
// w.setTrail("x", null); w.setEmitter("y", null); w.setPostProcess({});
/* w.setTrail("block", null); */
type PostHook = { setPostProcess: (s: unknown) => void; setTrail: boolean };
const note = "w.setEmitter('lamp', null) and w.setTrail('fist', null)";
const tpl = `do not flag w.setPostProcess({}) or ${"w.setTrail('a', null)"}`;
const pat = /w\.setTrail|w\.setEmitter|w\.setPostProcess/g;

export function onFixedUpdate(w: any) {
  helper(w);
  w.orbitCamera("hero", { distance: 4 });
  w.moveThirdPerson("hero", { forward: 1 });
  w.setIK("hero", []);
  w.setAudioAuxEffect({ mode: "delay", delaySeconds: 0.2 });
  if (typeof w.setPostProcess === "function") {
    w.setPostProcess({ tonemap: true });
  }
  w.setEmitter?.("hero", null);
  w.log(note + tpl + String(pat) + String(undefined as unknown as PostHook));
}
"#,
    )
    .unwrap();

    fs::write(
        root.join("sub/helper.ts"),
        "export function helper(_w: any) {}\n",
    )
    .unwrap();

    fs::write(
        root.join("scene.toml"),
        r#"[scene]
name = "clean"
mode = "3d"
[[scripts]]
path = "entry.ts"
[[entities]]
name = "hero"
"#,
    )
    .unwrap();

    // Clean module graph passes `--target web` despite comments, strings, types, and `unused.ts`.
    success(root, &["validate", ".", "--target", "web"]);

    // Now add an unguarded `setEmitter` in transitive module `sub/helper.ts` plus unsupported
    // scene capabilities (`heightfield`, `cone` joint, `reflection_probe`, `decals`, and `.mjs` collision).
    fs::write(
        root.join("sub/helper.ts"),
        "export function helper(w: any) {\n  w.setEmitter('hero', { rate: 10 });\n  w.setCameraFov(42);\n}\n",
    )
    .unwrap();
    fs::write(root.join("entry.mjs"), "export const extra = 1;\n").unwrap();
    fs::write(
        root.join("scene.toml"),
        r#"[scene]
name = "unsupported"
mode = "3d"

[lighting]
sky_top = [0.1, 0.2, 0.4]
planar_reflection = {center = [0, 0, 0], half_extents = [4, 0.1, 4], strength = 0.7}
reflection_probe = { center = [0, 1, 0], half_extents = [4, 2, 4] }

[post_process]
decals = [{ position = [0, 0, 0], normal = [0, 1, 0], radius = 0.2, depth = 0.2, color = [1, 0, 0, 1] }]

[[scripts]]
path = "entry.ts"
[[scripts]]
path = "entry.mjs"

[[entities]]
name = "terrain"
body = { body_type = "static" }
collider = { shape = "heightfield", rows = 2, cols = 2, heights = [0, 0, 0, 0], scale = [1, 1, 1] }
render = { primitive = "heightfield" }

[[entities]]
name = "a"
transform = { position = [0, 2, 0] }
body = { body_type = "static" }
collider = { shape = "box", half_extents = [0.2, 0.2, 0.2] }
emitter = { rate = 12 }

[[entities]]
name = "b"
transform = { position = [0, 1, 0] }
body = { body_type = "dynamic" }
collider = { shape = "box", half_extents = [0.2, 0.2, 0.2] }
trail = { width = 0.1, lifetime = 0.3 }

[[joints]]
name = "ragdoll"
kind = "cone"
entity_a = "a"
entity_b = "b"
anchor_a = [0, 1.5, 0]
swing_deg = [30, 30]
"#,
    )
    .unwrap();

    // Desktop target accepts all native capabilities (`.ts` + `.mjs` only collide in web export).
    success(root, &["validate", ".", "--target", "desktop"]);

    // Web target refuses and reports every unsupported capability in structured JSON.
    let failed = invoke(root, &["validate", ".", "--target", "web", "--json"]);
    assert!(!failed.status.success());
    let report: Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(report["target_validation"]["compatible"], false);
    let diags = report["target_validation"]["diagnostics"]
        .as_array()
        .unwrap();
    let capabilities: Vec<&str> = diags
        .iter()
        .map(|d| d["capability"].as_str().unwrap())
        .collect();
    for expected in [
        "web_output_collision",
        "reflection_probe",
        "planar_reflection",
        "camera_fov",
        "projected_decals",
        "heightfield_terrain",
        "particle_emitter",
        "motion_trail",
        "articulated_joint",
    ] {
        assert!(
            capabilities.contains(&expected),
            "missing capability '{expected}' in {diags:#?}"
        );
    }
    assert!(
        diags.iter().any(|d| d["file"] == "sub/helper.ts"
            && d["capability"] == "particle_emitter"
            && d["line"] == 2),
        "expected transitive script diagnostic in sub/helper.ts: {diags:#?}"
    );
    assert!(
        !diags.iter().any(|d| d["file"] == "unused.ts"),
        "unreferenced module must not appear in diagnostics: {diags:#?}"
    );
}

#[test]
fn planar_reflection_in_linked_scene_blocks_non_desktop_exports_before_replacement() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(
        root.join("scene.toml"),
        "[scene]\nname='start'\nmode='3d'\nscenes=['lake.json']\n",
    )
    .unwrap();
    fs::write(
        root.join("lake.json"),
        json!({
            "scene": {"name":"lake", "mode":"3d"},
            "lighting": {"planar_reflection": {
                "center": [0, 0, 0], "half_extents": [4, 0.1, 4], "strength": 1,
                "water": true, "ripple": 0.01
            }}
        })
        .to_string(),
    )
    .unwrap();
    success(root, &["validate", ".", "--target", "desktop"]);
    let check = invoke(root, &["validate", ".", "--target", "web", "--json"]);
    assert!(!check.status.success());
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    let result = &report["target_validation"];
    assert_eq!(result["error_count"], 1);
    assert_eq!(result["diagnostics"][0]["file"], "lake.json");
    assert_eq!(
        result["diagnostics"][0]["location"],
        "lighting.planar_reflection"
    );

    fs::create_dir(root.join("dist")).unwrap();
    fs::write(root.join("dist/keep"), "previous").unwrap();
    for target in ["--web", "--android", "--ios"] {
        let attempt = invoke(root, &["export", target, ".", "--out", "dist", "--force"]);
        assert!(!attempt.status.success(), "{target}");
        let err = String::from_utf8_lossy(&attempt.stderr);
        assert!(
            err.contains("lake.json") && err.contains("lighting.planar_reflection"),
            "{target}: {err}"
        );
        assert_eq!(
            fs::read_to_string(root.join("dist/keep")).unwrap(),
            "previous"
        );
    }
}

#[test]
fn web_export_checks_camera_fov_in_imports_and_preserves_existing_fallbacks() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(
        root.join("scene.toml"),
        "[scene]\nname='start'\nmode='3d'\n[[scripts]]\npath='main.ts'\n",
    )
    .unwrap();
    fs::write(
        root.join("main.ts"),
        "import { zoom } from './camera'; export function onInit(w: any) { zoom(w); }",
    )
    .unwrap();
    let camera = root.join("camera.ts");
    fs::write(
        &camera,
        "export function zoom(w: any) { w.setCameraFov(45); }",
    )
    .unwrap();
    let attempt = invoke(root, &["export", "--web", ".", "--out", "dist"]);
    assert!(!attempt.status.success());
    let err = String::from_utf8_lossy(&attempt.stderr);
    assert!(
        err.contains("camera.ts:1:") && err.contains("world.setCameraFov"),
        "{err}"
    );
    assert!(!root.join("dist").exists());

    fs::write(
        &camera,
        r#"export function zoom(w: any) {
        w.setCameraFov?.(45);
        if (typeof w.setCameraFov === "function") w.setCameraFov(60);
    }"#,
    )
    .unwrap();
    success(root, &["validate", ".", "--target", "web"]);
    // Existing optional target diagnostics must not become mandatory at export.
    fs::write(
        &camera,
        "export function zoom(w: any) { w.setCameraFov?.(45); w.setTrail('hero', null); }",
    )
    .unwrap();
    success(root, &["export", "--web", ".", "--out", "dist"]);
}

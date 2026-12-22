use kardyn_runtime::{SaveStorage, Simulation, SimulationConfig};
use std::fs;
use std::path::{Path, PathBuf};

fn scene(root: &Path, name: &str, scripts: &[&str]) -> PathBuf {
    let path = root.join(format!("{name}.toml"));
    let mut text = format!("[scene]\nname='{name}'\nmode='2d'\nscenes=['candidate.toml']\n");
    for script in scripts {
        text.push_str(&format!("[[scripts]]\npath='{script}'\n"));
    }
    fs::write(&path, text).unwrap();
    path
}

fn start(scene: &Path, storage: &Path) -> anyhow::Result<Simulation> {
    Simulation::from_scene_file_with_storage(
        scene,
        SimulationConfig::default(),
        SaveStorage::Directory(storage.to_owned()),
    )
}

fn seed(storage: &Path) {
    fs::create_dir_all(storage.join("preferences")).unwrap();
    fs::write(storage.join("run.json"), br#"{"level":"1"}"#).unwrap();
    fs::write(
        storage.join("preferences/settings.json"),
        br#"{"stage":"source"}"#,
    )
    .unwrap();
}

fn files(storage: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn visit(dir: &Path, all: &mut Vec<(PathBuf, Vec<u8>)>) {
        if !dir.exists() {
            return;
        }
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(&path, all);
            } else {
                all.push((path.clone(), fs::read(path).unwrap()));
            }
        }
    }
    let mut all = vec![];
    visit(storage, &mut all);
    all.sort();
    all
}

const WRITE: &str = r#"
export function onInit(w) {
  const b = w.inventory;
  if (!b.configure("hero", {capacity: 2, items: {key: {maxStack: 3}}})) throw Error("catalog");
  w.state.set("level", 2);
  if (!b.add("hero", "key") || !w.saveSlot("run")) throw Error("save first");
  w.state.set("level", 3);
  if (!b.add("hero", "key") || !w.saveSlot("run")) throw Error("save again");
  w.state.set("level", 99);
  b.remove("hero", "key", 2);
  if (!w.loadSlot("run") || w.state.get("level") !== 3 || b.count("hero", "key") !== 2)
    throw Error("staged read");
  if (!w.saveSlot("new") || !w.settings.set("stage", "intermediate") ||
      !w.settings.set("stage", "destination") || w.settings.get("stage") !== "destination")
    throw Error("preferences");
}
"#;

// A later script must see earlier candidate writes, and can still reject them all.
const CHECK: &str = r#"
export function onInit(w) {
  if (!w.loadSlot("new") || w.state.get("level") !== 3 ||
      w.settings.get("stage") !== "destination") throw Error("second script cannot read candidate");
}
"#;

fn fresh_read(root: &Path, storage: &Path, committed: bool, existed: bool) {
    fs::write(
        root.join("reader.ts"),
        r#"
export function onInit(w) {
  w.inventory.configure("hero", {capacity: 2, items: {key: {maxStack: 3}}});
  const status = w.loadSlotStatus("run");
  w.state.set("status", status);
  w.state.set("preference", w.settings.get("stage"));
}
"#,
    )
    .unwrap();
    let path = scene(root, "reader", &["reader.ts"]);
    let sim = start(&path, storage).unwrap();
    let view = sim.snapshot();
    if committed {
        assert_eq!(view.state["level"], "3");
        assert_eq!(view.inventories["hero"].counts["key"], 2);
        assert_eq!(view.state["preference"], r#""destination""#);
    } else if existed {
        assert_eq!(view.state["level"], "1");
        assert_eq!(view.state["preference"], r#""source""#);
    } else {
        assert_eq!(view.state["status"], r#""missing""#);
        assert_eq!(view.state["preference"], "null");
    }
}

#[test]
fn startup_commits_only_after_every_init_with_existing_and_missing_files() {
    for existed in [false, true] {
        for outcome in ["success", "before", "after", "second"] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            let storage = root.join("saves");
            if existed {
                seed(&storage);
            }
            let before = files(&storage);
            let script = match outcome {
                "before" => {
                    "export function onInit(w) { throw Error('before writes'); }".to_owned()
                }
                "after" => WRITE.replace("\n}\n", "\nthrow Error('after writes');\n}\n"),
                _ => WRITE.to_owned(),
            };
            fs::write(root.join("writer.ts"), script).unwrap();
            fs::write(
                root.join("second.ts"),
                if outcome == "second" {
                    CHECK.replace("\n}\n", "\nthrow Error('second script');\n}\n")
                } else {
                    CHECK.to_owned()
                },
            )
            .unwrap();
            let scripts = if outcome == "before" || outcome == "after" {
                vec!["writer.ts"]
            } else {
                vec!["writer.ts", "second.ts"]
            };
            let path = scene(root, "candidate", &scripts);
            let result = start(&path, &storage);
            assert_eq!(
                result.is_ok(),
                outcome == "success",
                "{outcome}: {:?}",
                result.err()
            );
            if outcome != "success" {
                assert_eq!(files(&storage), before, "{outcome}");
            } else {
                assert_eq!(files(&storage).len(), 3);
            }
            fresh_read(root, &storage, outcome == "success", existed);
        }
    }
}

#[test]
fn activation_commits_or_preserves_source_and_disk_including_second_init_failure() {
    for existed in [false, true] {
        for outcome in ["success", "before", "after", "second"] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            let storage = root.join("saves");
            if existed {
                seed(&storage);
            }
            let before = files(&storage);
            let source = scene(root, "source", &[]);
            fs::write(
                root.join("writer.ts"),
                match outcome {
                    "before" => {
                        "export function onInit(w) { throw Error('before writes'); }".to_owned()
                    }
                    "after" => WRITE.replace("\n}\n", "\nthrow Error('after writes');\n}\n"),
                    _ => WRITE.to_owned(),
                },
            )
            .unwrap();
            fs::write(
                root.join("second.ts"),
                if outcome == "second" {
                    CHECK.replace("\n}\n", "\nthrow Error('second script');\n}\n")
                } else {
                    CHECK.to_owned()
                },
            )
            .unwrap();
            scene(root, "candidate", &["writer.ts", "second.ts"]);
            let mut sim = start(&source, &storage).unwrap();
            assert!(sim.load_scene("candidate.toml"));
            let result = sim.step_once();
            assert_eq!(
                result.is_ok(),
                outcome == "success",
                "{outcome}: {result:?}"
            );
            assert_eq!(
                sim.snapshot().scene_name,
                if outcome == "success" {
                    "candidate"
                } else {
                    "source"
                }
            );
            if outcome != "success" {
                assert!(sim.snapshot().state.is_empty());
                assert_eq!(files(&storage), before);
            }
            drop(sim);
            fresh_read(root, &storage, outcome == "success", existed);
        }
    }
}

#[test]
fn rejected_existing_slots_remain_protected_during_initialization() {
    for bad in [
        "{",
        r#"{"schema_version":2,"state":{},"inventories":{}}"#,
        r#"{"bad":"["}"#,
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join("saves");
        seed(&storage);
        fs::write(storage.join("run.json"), bad).unwrap();
        let before = files(&storage);
        fs::write(
            root.join("guard.ts"),
            r#"
export function onInit(w) {
  if (w.loadSlotStatus("run") !== "invalid") throw Error("accepted corrupt slot");
  w.state.set("level", 7);
  if (w.saveSlot("run")) throw Error("overwrote corrupt slot");
}
"#,
        )
        .unwrap();
        let path = scene(root, "candidate", &["guard.ts"]);
        start(&path, &storage).unwrap();
        assert_eq!(files(&storage), before);
    }
}

#[test]
fn commit_errors_propagate_and_clean_prepared_files_without_installing_candidate() {
    for transition in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let storage = root.join("saves");
        // Loading preferences falls back to empty. Preflight must catch the directory.
        fs::create_dir_all(storage.join("preferences/settings.json")).unwrap();
        fs::write(root.join("writer.ts"), WRITE).unwrap();
        let candidate = scene(root, "candidate", &["writer.ts"]);
        if transition {
            let source = scene(root, "source", &[]);
            let mut sim = start(&source, &storage).unwrap();
            assert!(sim.load_scene("candidate.toml"));
            let err = sim.step_once().unwrap_err();
            assert!(format!("{err:#}").contains("failed to commit initialized storage"));
            assert_eq!(sim.snapshot().scene_name, "source");
            sim.step_once().unwrap();
        } else {
            let err = start(&candidate, &storage).err().unwrap();
            assert!(format!("{err:#}").contains("failed to commit initialized storage"));
        }
        assert!(files(&storage).is_empty());
        assert!(storage.join("preferences/settings.json").is_dir());
    }
}

#[test]
fn failed_write_controls_discard_other_candidate_writes() {
    for blocked in ["slot", "settings"] {
        for transition in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            let storage = root.join("saves");
            fs::create_dir_all(&storage).unwrap();
            let script = if blocked == "slot" {
                fs::create_dir(storage.join("run.json")).unwrap();
                r#"export function onInit(w) {
                    if (!w.settings.set("stage", "candidate")) throw Error("setup");
                    w.state.set("level", 2);
                    if (w.saveSlot("run")) throw Error("accepted unavailable slot");
                    throw Error("slot write rejected");
                }"#
            } else {
                fs::write(storage.join("preferences"), "blocked").unwrap();
                r#"export function onInit(w) {
                    w.state.set("level", 2);
                    if (!w.saveSlot("run")) throw Error("setup");
                    if (w.settings.set("stage", "candidate")) throw Error("accepted blocked preferences");
                    throw Error("settings write rejected");
                }"#
            };
            let before = files(&storage);
            fs::write(root.join("blocked.ts"), script).unwrap();
            let candidate = scene(root, "candidate", &["blocked.ts"]);
            let error = if transition {
                let source = scene(root, "source", &[]);
                let mut sim = start(&source, &storage).unwrap();
                assert!(sim.load_scene("candidate.toml"));
                let error = sim.step_once().unwrap_err();
                assert_eq!(sim.snapshot().scene_name, "source");
                error
            } else {
                start(&candidate, &storage).err().unwrap()
            };
            assert!(format!("{error:#}").contains(&format!("{blocked} write rejected")));
            assert_eq!(files(&storage), before);
        }
    }
}

#[test]
fn scene_local_preferences_share_the_initial_path_only_after_successful_activation() {
    for fail in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let next = root.join("next");
        fs::create_dir(&next).unwrap();
        seed(&root.join(".kardyn-saves"));
        seed(&next.join(".kardyn-saves"));
        let destination_preferences = next.join(".kardyn-saves/preferences/settings.json");
        fs::write(&destination_preferences, r#"{"stage":"other"}"#).unwrap();
        let source = scene(root, "source", &[]);
        // Include the nested destination in the source's declaration.
        fs::write(
            &source,
            "[scene]\nname='source'\nmode='2d'\nscenes=['next/candidate.toml']",
        )
        .unwrap();
        let mut writer = r#"export function onInit(w) {
            if (w.settings.get("stage") !== "source") throw Error("settings not shared");
            if (!w.settings.set("stage", "destination")) throw Error("set preference");
        }"#
        .to_owned();
        if fail {
            writer = writer.replace("\n        }", "\nthrow Error('arrival failed');\n}");
        }
        fs::write(next.join("writer.ts"), writer).unwrap();
        scene(&next, "candidate", &["writer.ts"]);
        let mut sim = Simulation::from_scene_file(&source).unwrap();
        assert!(sim.load_scene("next/candidate.toml"));
        assert_eq!(sim.step_once().is_err(), fail);
        assert_eq!(
            fs::read_to_string(&destination_preferences).unwrap(),
            r#"{"stage":"other"}"#
        );
        let initial: serde_json::Value = serde_json::from_slice(
            &fs::read(root.join(".kardyn-saves/preferences/settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            initial["stage"],
            if fail { "source" } else { "destination" }
        );
        assert_eq!(files(&root.join(".kardyn-saves")).len(), 2);
        assert_eq!(files(&next.join(".kardyn-saves")).len(), 2);
    }
}

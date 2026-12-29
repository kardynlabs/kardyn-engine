use super::*;
use crate::Simulation;

const OLD_SLOT: &str = r#"{"level":"1"}"#;
const NEW_SLOT: &str = r#"{"level":"2"}"#;
const OLD_PREFS: &str = r#"{"volume":"high"}"#;
const NEW_PREFS: &str = r#"{"volume":"low"}"#;

fn entry(target: Target, before: Option<&str>, after: &str) -> Entry {
    Entry {
        target,
        before: before.map(str::to_owned),
        after: after.to_owned(),
    }
}

fn slot(name: &str, before: Option<&str>, after: &str) -> Entry {
    entry(Target::Slot(name.to_owned()), before, after)
}

fn plan(entries: Vec<Entry>) -> Plan {
    Plan {
        version: VERSION,
        entries,
    }
}

fn mark_committed(mut decision: File) {
    decision.write_all(&[1]).unwrap();
    decision.sync_all().unwrap();
}

#[test]
fn initialized_storage_validates_all_destinations_before_committing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let seed = root.join("seed.json");
    fs::write(&seed, NEW_SLOT).unwrap();
    let mut writes = PendingWrites::default();
    writes
        .stage_preferences(root, NEW_PREFS.to_owned(), None)
        .unwrap();
    writes
        .stage_slot(
            root,
            Target::Slot("run".to_owned()),
            SavedProgress::read(&seed).unwrap(),
            false,
        )
        .unwrap();
    let run = root.join("run.json");
    fs::write(&run, OLD_SLOT).unwrap();

    assert!(writes.commit(|_| Ok(())).is_err());
    assert_eq!(fs::read_to_string(run).unwrap(), OLD_SLOT);
    assert!(!Target::Preferences.path(root).unwrap().exists());
    assert!(!root.join(JOURNAL).exists());
}

#[test]
fn initialization_never_replaces_newer_progress_or_recreates_a_deleted_slot() {
    for external in [Some(r#"{"level":"3"}"#), None] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("run.json");
        fs::write(&path, OLD_SLOT).unwrap();
        let mut writes = PendingWrites::default();
        let stage = |writes: &mut PendingWrites| {
            writes
                .stage_slot(
                    root,
                    Target::Slot("run".into()),
                    SavedProgress::decode(NEW_SLOT.as_bytes()).unwrap(),
                    true,
                )
                .unwrap();
        };
        stage(&mut writes);
        writes
            .stage_preferences(root, NEW_PREFS.into(), None)
            .unwrap();
        match external {
            Some(contents) => fs::write(&path, contents).unwrap(),
            None => fs::remove_file(&path).unwrap(),
        }
        stage(&mut writes);
        assert!(writes.commit(|_| Ok(())).is_err());
        assert_eq!(read_text(&path, 256).unwrap().as_deref(), external);
        assert!(!Target::Preferences.path(root).unwrap().exists());
        assert!(!root.join(JOURNAL).exists());
    }
}

#[test]
fn storage_recovery_discards_an_interrupted_preparation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    fs::write(root.join("run.json"), OLD_SLOT).unwrap();
    let plans = BTreeMap::from([(
        root.clone(),
        plan(vec![
            slot("run", Some(OLD_SLOT), NEW_SLOT),
            slot("new", None, NEW_SLOT),
        ]),
    )]);
    drop(prepare_journals(&plans).unwrap());

    recover(&root).unwrap();
    recover(&root).unwrap();
    assert_eq!(fs::read_to_string(root.join("run.json")).unwrap(), OLD_SLOT);
    assert!(!root.join("new.json").exists());
    assert!(!root.join(JOURNAL).exists());

    // The process can also stop before a plan or decision has been fully written.
    fs::create_dir(root.join(JOURNAL)).unwrap();
    fs::write(root.join(JOURNAL).join(PLAN), b"{").unwrap();
    recover(&root).unwrap();
    assert!(!root.join(JOURNAL).exists());
}

#[test]
fn storage_recovery_finishes_partial_publication_before_on_init() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path();
    let root = game.join(".kardyn-saves");
    fs::create_dir_all(root.join("preferences")).unwrap();
    fs::write(root.join("run.json"), OLD_SLOT).unwrap();
    let prefs = Target::Preferences.path(&root).unwrap();
    fs::write(&prefs, OLD_PREFS).unwrap();
    let plans = BTreeMap::from([(
        root.clone(),
        plan(vec![
            slot("new", None, NEW_SLOT),
            entry(Target::Preferences, Some(OLD_PREFS), NEW_PREFS),
            slot("run", Some(OLD_SLOT), NEW_SLOT),
        ]),
    )]);
    mark_committed(prepare_journals(&plans).unwrap());
    // The new slot has reached its destination. The scratch copy and journal remain.
    let scratch = root.join(JOURNAL).join(SCRATCH);
    drop(write_new(&scratch, NEW_SLOT.as_bytes()).unwrap());
    fs::hard_link(&scratch, root.join("new.json")).unwrap();

    fs::write(
        game.join("reader.ts"),
        r#"
export function onInit(w) {
    if (!w.loadSlot("run") || w.state.get("level") !== 2 ||
        !w.loadSlot("new") || w.settings.get("volume") !== "low")
        throw Error("initialization saw incomplete storage");
}
"#,
    )
    .unwrap();
    let scene = game.join("reader.toml");
    fs::write(
        &scene,
        "[scene]\nname='reader'\nmode='2d'\n[[scripts]]\npath='reader.ts'",
    )
    .unwrap();
    Simulation::from_scene_file(&scene).unwrap();

    assert_eq!(fs::read_to_string(&prefs).unwrap(), NEW_PREFS);
    assert_eq!(fs::read_to_string(root.join("run.json")).unwrap(), NEW_SLOT);
    assert_eq!(fs::read_to_string(root.join("new.json")).unwrap(), NEW_SLOT);
    recover(&root).unwrap();
    assert!(!root.join(JOURNAL).exists());
}

#[test]
fn storage_recovery_uses_the_same_decision_in_both_scene_local_roots() {
    for committed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::create_dir_all(a.join("preferences")).unwrap();
        fs::create_dir(&b).unwrap();
        let prefs = Target::Preferences.path(&a).unwrap();
        fs::write(&prefs, OLD_PREFS).unwrap();
        let plans = BTreeMap::from([
            (
                a.clone(),
                plan(vec![entry(Target::Preferences, Some(OLD_PREFS), NEW_PREFS)]),
            ),
            (b.clone(), plan(vec![slot("run", None, NEW_SLOT)])),
        ]);
        let decision = prepare_journals(&plans).unwrap();
        if committed {
            mark_committed(decision);
        } else {
            drop(decision);
        }

        // Recovering the first directory removes its link. The second still has the decision.
        recover(&a).unwrap();
        recover(&b).unwrap();
        assert_eq!(
            fs::read_to_string(prefs).unwrap(),
            if committed { NEW_PREFS } else { OLD_PREFS }
        );
        assert_eq!(
            read_text(&b.join("run.json"), 1024).unwrap().as_deref(),
            committed.then_some(NEW_SLOT)
        );
        assert!(!a.join(JOURNAL).exists());
        assert!(!b.join(JOURNAL).exists());
    }
}

#[test]
fn storage_recovery_preserves_unexpected_destinations_and_can_retry() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    fs::create_dir(root.join("preferences")).unwrap();
    let prefs = Target::Preferences.path(&root).unwrap();
    fs::write(&prefs, "{").unwrap();
    let slot_path = root.join("run.json");
    fs::write(&slot_path, OLD_SLOT).unwrap();
    let plans = BTreeMap::from([(
        root.clone(),
        plan(vec![
            slot("run", Some(OLD_SLOT), NEW_SLOT),
            entry(Target::Preferences, Some(OLD_PREFS), NEW_PREFS),
        ]),
    )]);
    mark_committed(prepare_journals(&plans).unwrap());

    assert!(recover(&root).is_err());
    assert_eq!(fs::read_to_string(&prefs).unwrap(), "{");
    assert_eq!(fs::read_to_string(&slot_path).unwrap(), OLD_SLOT);
    assert!(root.join(JOURNAL).join(DECISION).exists());

    fs::write(&prefs, OLD_PREFS).unwrap();
    recover(&root).unwrap();
    assert_eq!(fs::read_to_string(prefs).unwrap(), NEW_PREFS);
    assert_eq!(fs::read_to_string(slot_path).unwrap(), NEW_SLOT);
}

#[test]
fn storage_recovery_rejects_unsafe_and_oversized_plans() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("storage");
    fs::create_dir(&root).unwrap();
    let outside = dir.path().join("outside.json");
    fs::write(&outside, OLD_SLOT).unwrap();
    let plans = BTreeMap::from([(
        root.clone(),
        plan(vec![
            slot("run", None, NEW_SLOT),
            slot("../outside", Some(OLD_SLOT), NEW_SLOT),
        ]),
    )]);
    mark_committed(prepare_journals(&plans).unwrap());
    assert!(recover(&root).is_err());
    assert_eq!(fs::read_to_string(outside).unwrap(), OLD_SLOT);
    assert!(!root.join("run.json").exists());

    let journal_plan = root.join(JOURNAL).join(PLAN);
    File::options()
        .write(true)
        .open(journal_plan)
        .unwrap()
        .set_len(MAX_JOURNAL_BYTES as u64 + 1)
        .unwrap();
    let error = recover(&root).unwrap_err();
    assert!(format!("{error:#}").contains("size limit"));
    assert!(root.join(JOURNAL).join(DECISION).exists());
    assert!(!root.join("run.json").exists());
}

#[cfg(unix)]
#[test]
fn storage_recovery_refuses_symlinked_preference_parents() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("storage");
    let outside = dir.path().join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    let prefs = outside.join("settings.json");
    fs::write(&prefs, OLD_PREFS).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("preferences")).unwrap();
    let plans = BTreeMap::from([(
        root.clone(),
        plan(vec![entry(Target::Preferences, Some(OLD_PREFS), NEW_PREFS)]),
    )]);
    mark_committed(prepare_journals(&plans).unwrap());

    assert!(recover(&root).is_err());
    assert_eq!(fs::read_to_string(prefs).unwrap(), OLD_PREFS);
    assert!(root.join(JOURNAL).join(DECISION).exists());
}

#[test]
fn invalid_committed_slot_never_overwrites_the_last_good_save() {
    for broken in [
        "{",
        r#"{"level":"2","level":"3"}"#,
        r#"{"state":{},"inventories":{"hero":{"counts":{"key":0},"equipped":{}}}}"#,
        r#"{"level":"oops"}"#,
        r#"{"schema_version":2,"state":{},"inventories":{}}"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("run.json"), OLD_SLOT).unwrap();
        let plans = BTreeMap::from([(
            root.to_owned(),
            plan(vec![
                slot("first", None, NEW_SLOT),
                slot("run", Some(OLD_SLOT), broken),
            ]),
        )]);
        mark_committed(prepare_journals(&plans).unwrap());
        assert!(recover(root).is_err());
        assert!(!root.join("first.json").exists());
        assert_eq!(fs::read_to_string(root.join("run.json")).unwrap(), OLD_SLOT);
        assert!(root.join(JOURNAL).join(PLAN).is_file());
        assert!(root.join(JOURNAL).join(DECISION).is_file());

        // A second launch must still refuse the bad plan. After restoring
        // the journal from backup, recovery can complete the whole write.
        assert!(recover(root).is_err());
        fs::write(
            root.join(JOURNAL).join(PLAN),
            serde_json::to_vec(&plan(vec![
                slot("first", None, NEW_SLOT),
                slot("run", Some(OLD_SLOT), NEW_SLOT),
            ]))
            .unwrap(),
        )
        .unwrap();
        recover(root).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("first.json")).unwrap(),
            NEW_SLOT
        );
        assert_eq!(fs::read_to_string(root.join("run.json")).unwrap(), NEW_SLOT);
        assert!(!root.join(JOURNAL).exists());
    }
}

thread_local! {
    static STOP: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

pub(super) fn interrupt_at(point: &str) {
    if STOP.get() == Some(point) {
        // Do not unwind. Leave the actual journals, locks and destinations as they are.
        std::process::exit(79);
    }
}

#[test]
fn interrupted_process_recovers_slots_at_each_commit_boundary() {
    const MARKER: &str = "KARDYN_TEST_INTERRUPTED_INIT";
    let points = ["prepared", "committed", "published_one", "retired_decision"];
    if let Ok(point) = std::env::var(MARKER) {
        let root = std::env::current_dir().unwrap();
        let mut writes = PendingWrites::default();
        for name in ["first", "second"] {
            writes
                .stage_slot(
                    &root,
                    Target::Slot(name.into()),
                    SavedProgress::decode(NEW_SLOT.as_bytes()).unwrap(),
                    true,
                )
                .unwrap();
        }
        writes
            .stage_preferences(
                &root.join("settings"),
                NEW_PREFS.into(),
                Some(OLD_PREFS.into()),
            )
            .unwrap();
        STOP.set(Some(points.into_iter().find(|p| *p == point).unwrap()));
        writes.commit(|_| Ok(())).unwrap();
        panic!("did not stop during commit");
    }
    for point in points {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let first = root.join("first.json");
        let second = root.join("second.json");
        fs::write(&first, OLD_SLOT).unwrap();
        fs::write(&second, OLD_SLOT).unwrap();
        let other = root.join("settings");
        fs::create_dir_all(other.join("preferences")).unwrap();
        let prefs = Target::Preferences.path(&other).unwrap();
        fs::write(&prefs, OLD_PREFS).unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "storage::tests::interrupted_process_recovers_slots_at_each_commit_boundary",
            ])
            .env(MARKER, point)
            .current_dir(root)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(79), "{point}");
        assert_eq!(
            fs::read_to_string(&first).unwrap() != OLD_SLOT,
            matches!(point, "published_one" | "retired_decision")
        );
        assert_eq!(
            fs::read_to_string(&second).unwrap() != OLD_SLOT,
            point == "retired_decision"
        );
        assert_eq!(fs::read_to_string(&prefs).unwrap(), OLD_PREFS);
        if point == "retired_decision" {
            assert!(!root.join(JOURNAL).join(DECISION).exists());
            assert!(other.join(JOURNAL).join(DECISION).exists());
        }
        // Reopen the other participant first, including when only its link remains.
        for participant in [other.as_path(), root] {
            recover(participant).unwrap();
            recover(participant).unwrap();
            assert!(!participant.join(JOURNAL).exists());
        }
        assert_eq!(
            fs::read_to_string(&prefs).unwrap(),
            if point == "prepared" {
                OLD_PREFS
            } else {
                NEW_PREFS
            }
        );
        for path in [first, second] {
            let data: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            if point == "prepared" {
                assert_eq!(data["level"], "1");
            } else {
                assert_eq!(data["state"]["level"], "2");
            }
        }
    }
}

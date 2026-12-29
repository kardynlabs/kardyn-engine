//! Native storage and recovery for writes made during scene initialization.
use super::SavedProgress;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

const LOCK: &str = ".kardyn-storage.lock";
const JOURNAL: &str = ".kardyn-init";
const PLAN: &str = "plan.json";
const DECISION: &str = "decision";
const SCRATCH: &str = "next";
const VERSION: u32 = 1;
const MAX_ENTRIES: usize = 128;
const MAX_JOURNAL_BYTES: usize = 16 * 1024 * 1024;

// BTreeMap normally keeps only the last occurrence of a JSON key. A damaged
// save must remain recoverable instead of silently discarding earlier values.
pub(super) struct UniqueMap<T>(pub(super) BTreeMap<String, T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for UniqueMap<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(Self(BTreeMap::new()))
    }
}

impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for UniqueMap<T> {
    type Value = Self;

    fn expecting(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.write_str("an object with unique keys")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(mut self, mut map: A) -> Result<Self, A::Error> {
        while let Some((key, value)) = map.next_entry()? {
            if self.0.insert(key, value).is_some() {
                return Err(serde::de::Error::custom("duplicate key in stored data"));
            }
        }
        Ok(self)
    }
}

#[derive(Deserialize, Serialize)]
pub(super) enum Target {
    Slot(String),
    Preferences,
}

impl Target {
    pub fn path(&self, root: &Path) -> Result<PathBuf> {
        directory_exists(root)?;
        match self {
            Self::Slot(name) => {
                ensure!(
                    super::sanitize_slot_name(name).as_ref() == Some(name),
                    "invalid journal slot name"
                );
                // Windows interprets these as devices even with a JSON extension.
                #[cfg(windows)]
                {
                    let upper = name.to_ascii_uppercase();
                    ensure!(
                        !matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                            && !matches!(
                                upper.as_bytes(),
                                [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
                            ),
                        "reserved Windows slot name"
                    );
                }
                Ok(root.join(format!("{name}.json")))
            }
            Self::Preferences => {
                let parent = root.join("preferences");
                directory_exists(&parent)?;
                Ok(parent.join("settings.json"))
            }
        }
    }
}

struct PendingFile {
    root: PathBuf,
    target: Target,
    after: String,
    slot: Option<SavedProgress>,
    replace: bool,
    original: Option<String>,
}

#[derive(Default)]
pub(super) struct PendingWrites(BTreeMap<PathBuf, PendingFile>);

impl PendingWrites {
    pub fn slot(&self, path: &Path) -> Option<&SavedProgress> {
        self.0.get(path)?.slot.as_ref()
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.0.contains_key(path)
    }

    pub fn stage_slot(
        &mut self,
        root: &Path,
        target: Target,
        slot: SavedProgress,
        replace: bool,
    ) -> Result<()> {
        self.stage(PendingFile {
            root: root.to_owned(),
            target,
            after: serde_json::to_string_pretty(&slot)?,
            slot: Some(slot),
            replace,
            original: None,
        })
    }

    pub fn stage_preferences(
        &mut self,
        root: &Path,
        after: String,
        original: Option<String>,
    ) -> Result<()> {
        self.stage(PendingFile {
            root: root.to_owned(),
            target: Target::Preferences,
            after,
            slot: None,
            replace: true,
            original,
        })
    }

    fn stage(&mut self, mut pending: PendingFile) -> Result<()> {
        let path = pending.target.path(&pending.root)?;
        regular_file_exists(&path)?;
        let previous = self.0.get(&path);
        ensure!(
            previous.is_some() || self.0.len() < MAX_ENTRIES,
            "too many initialized storage writes"
        );
        // Preserve the first snapshot even if the script stages the same slot again.
        if let Some(previous) = previous {
            pending.original = previous.original.clone();
        } else if pending.slot.is_some() {
            pending.original = read_text(&path, MAX_JOURNAL_BYTES)?;
            ensure!(
                pending.original.is_some() == pending.replace,
                "slot changed before staging: {}",
                path.display()
            );
        }
        let size =
            |file: &PendingFile| file.after.len() + file.original.as_ref().map_or(0, String::len);
        let staged_bytes = self.0.values().map(size).sum::<usize>() - previous.map_or(0, size);
        ensure!(
            size(&pending) <= MAX_JOURNAL_BYTES - staged_bytes,
            "initialized storage writes exceed the size limit"
        );
        self.0.insert(path, pending);
        Ok(())
    }

    pub fn commit(self, validate_slot: impl Fn(&Path) -> Result<()>) -> Result<()> {
        if self.0.is_empty() {
            return Ok(());
        }

        let mut roots = BTreeMap::new();
        for pending in self.0.values() {
            if let std::collections::btree_map::Entry::Vacant(entry) =
                roots.entry(pending.root.clone())
            {
                create_root(&pending.root)?;
                entry.insert(fs::canonicalize(&pending.root)?);
            }
        }
        // Sort by canonical path to acquire shared roots in the same order.
        let mut plans: BTreeMap<PathBuf, Plan> = roots
            .values()
            .map(|root| (root.clone(), Plan::default()))
            .collect();
        let _locks = plans
            .keys()
            .map(|root| lock(root))
            .collect::<Result<Vec<_>>>()?;
        for root in plans.keys() {
            recover_locked(root)?;
        }

        for pending in self.0.into_values() {
            let root = &roots[&pending.root];
            let path = pending.target.path(root)?;
            let before = pending.original;
            ensure!(
                read_text(&path, MAX_JOURNAL_BYTES)? == before,
                "storage file changed during initialization: {}",
                path.display()
            );
            if matches!(pending.target, Target::Slot(_)) && before.is_some() {
                validate_slot(&path)?;
            }
            let plan = plans.get_mut(root).context("missing storage root")?;
            plan.entries.push(Entry {
                target: pending.target,
                before,
                after: pending.after,
            });
        }

        for (root, plan) in &plans {
            plan.validate(root)?;
            for entry in &plan.entries {
                prepare_parent(root, &entry.target)?;
                // The journal scratch file must be publishable by a same-volume rename.
                #[cfg(unix)]
                if let Target::Preferences = entry.target {
                    use std::os::unix::fs::MetadataExt;
                    ensure!(
                        fs::metadata(root.join("preferences"))?.dev() == fs::metadata(root)?.dev(),
                        "preferences must share a filesystem with their storage journal"
                    );
                }
            }
        }

        let mut decision = match prepare_journals(&plans) {
            Ok(decision) => decision,
            Err(error) => {
                for root in plans.keys() {
                    // A failed cleanup is retried by recovery. No decision has been written.
                    let _ = recover_locked(root);
                }
                return Err(error);
            }
        };
        // The decision is one inode with a link in each participant. Every link and
        // complete plan is durable before any participant can observe a commit.
        #[cfg(test)]
        tests::interrupt_at("prepared");
        decision.write_all(&[1])?;
        decision.sync_all()?;
        drop(decision);
        #[cfg(test)]
        tests::interrupt_at("committed");
        for root in plans.keys() {
            recover_locked(root)?;
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    version: u32,
    entries: Vec<Entry>,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            version: VERSION,
            entries: Vec::new(),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    target: Target,
    before: Option<String>,
    after: String,
}

impl Plan {
    fn validate(&self, root: &Path) -> Result<()> {
        ensure!(
            self.version == VERSION,
            "unsupported storage journal version"
        );
        ensure!(
            !self.entries.is_empty() && self.entries.len() <= MAX_ENTRIES,
            "invalid storage journal entry count"
        );
        let mut targets = BTreeSet::new();
        for entry in &self.entries {
            entry.target.path(root)?;
            match &entry.target {
                Target::Slot(name) => {
                    ensure!(
                        targets.insert(name.to_ascii_lowercase()),
                        "duplicate slot in storage journal"
                    );
                    for data in entry.before.iter().chain(std::iter::once(&entry.after)) {
                        ensure!(
                            SavedProgress::decode(data.as_bytes())
                                .is_ok_and(|save| save.valid_state()),
                            "invalid save in storage journal"
                        );
                    }
                }
                Target::Preferences => {
                    // This sentinel cannot be a slot name.
                    ensure!(
                        targets.insert(String::new()),
                        "duplicate preferences in storage journal"
                    );
                    if let Some(before) = &entry.before {
                        super::settings::decode(before)?;
                    }
                    super::settings::decode(&entry.after)?;
                }
            }
        }
        Ok(())
    }
}

fn prepare_journals(plans: &BTreeMap<PathBuf, Plan>) -> Result<File> {
    for (root, plan) in plans {
        let data = serde_json::to_vec(plan)?;
        ensure!(
            data.len() <= MAX_JOURNAL_BYTES,
            "storage journal exceeds the size limit"
        );
        let journal = root.join(JOURNAL);
        fs::create_dir(&journal)?;
        write_new(&journal.join(PLAN), &data)?;
        sync_dir(&journal)?;
        sync_dir(root)?;
    }

    let first = plans
        .keys()
        .next()
        .context("missing storage participants")?;
    let source = first.join(JOURNAL).join(DECISION);
    let decision = write_new(&source, &[])?;
    for root in plans.keys() {
        let journal = root.join(JOURNAL);
        if root != first {
            fs::hard_link(&source, journal.join(DECISION))
                .context("initialized saves and preferences must share a filesystem")?;
        }
        sync_dir(&journal)?;
    }
    Ok(decision)
}

pub(super) fn recover(root: &Path) -> Result<()> {
    directory_exists(root)?;
    if directory_exists(&root.join(JOURNAL))? {
        let _lock = lock(root)?;
        recover_locked(root)
            .with_context(|| format!("failed to recover storage {}", root.display()))?;
    }
    Ok(())
}

fn recover_locked(root: &Path) -> Result<()> {
    let journal = root.join(JOURNAL);
    if !directory_exists(&journal)? {
        return Ok(());
    }
    let decision_path = journal.join(DECISION);
    if regular_file_exists(&decision_path)? {
        let mut decision = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&decision_path)?;
        let mut marker = [0; 2];
        match decision.read(&mut marker)? {
            0 => {}
            1 if marker[0] == 1 && decision.metadata()?.len() == 1 => {
                // Recovery also flushes a decision seen after an interrupted sync.
                decision.sync_all()?;
                let plan = read_text(&journal.join(PLAN), MAX_JOURNAL_BYTES)?
                    .context("committed storage journal is missing its plan")?;
                let plan: Plan = serde_json::from_str(&plan)?;
                plan.validate(root)?;
                apply_plan(root, &journal, plan)?;
            }
            _ => anyhow::bail!("invalid storage journal decision"),
        }
    }
    // The destinations are durable. Retire the marker before removing its plan.
    // A crash during cleanup leaves an undecided directory that can be removed.
    remove_file(&decision_path)?;
    sync_dir(&journal)?;
    #[cfg(test)]
    tests::interrupt_at("retired_decision");
    remove_file(&journal.join(PLAN))?;
    remove_file(&journal.join(SCRATCH))?;
    fs::remove_dir(&journal)?;
    sync_dir(root)
}

fn apply_plan(root: &Path, journal: &Path, plan: Plan) -> Result<()> {
    let mut writes = Vec::new();
    for entry in plan.entries {
        let path = entry.target.path(root)?;
        let current = read_text(&path, MAX_JOURNAL_BYTES)?;
        if current.as_deref() == Some(entry.after.as_str()) {
            // A previous attempt may have renamed the file before syncing its directory.
            sync_dir(path.parent().context("storage path has no parent")?)?;
            continue;
        }
        ensure!(
            current == entry.before,
            "storage changed before recovery: {}",
            path.display()
        );
        writes.push((path, entry));
    }
    let scratch = journal.join(SCRATCH);
    for (path, entry) in writes {
        remove_file(&scratch)?;
        drop(write_new(&scratch, entry.after.as_bytes())?);
        if entry.before.is_some() {
            fs::rename(&scratch, &path)?;
        } else {
            tempfile::TempPath::try_from_path(&scratch)?.persist_noclobber(&path)?;
        }
        sync_dir(path.parent().context("storage path has no parent")?)?;
        #[cfg(test)]
        tests::interrupt_at("published_one");
    }
    Ok(())
}

pub(super) fn write(
    root: &Path,
    target: Target,
    data: &[u8],
    replace: bool,
    validate_existing: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    create_root(root)?;
    let _lock = lock(root)?;
    recover_locked(root)?;
    let path = target.path(root)?;
    let exists = regular_file_exists(&path)?;
    ensure!(
        replace || !exists,
        "storage file already exists: {}",
        path.display()
    );
    validate_existing(&path)?;
    prepare_parent(root, &target)?;
    let parent = path.parent().context("storage path has no parent")?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    if exists {
        file.persist(&path)?;
    } else {
        file.persist_noclobber(&path)?;
    }
    sync_dir(parent)
}

fn prepare_parent(root: &Path, target: &Target) -> Result<()> {
    if let Target::Preferences = target {
        let path = root.join("preferences");
        if !directory_exists(&path)? {
            fs::create_dir(&path)?;
            sync_dir(root)?;
        }
    }
    Ok(())
}

fn create_root(root: &Path) -> Result<()> {
    if !directory_exists(root)? {
        let root = std::path::absolute(root)?;
        let missing: Vec<_> = root.ancestors().take_while(|path| !path.is_dir()).collect();
        fs::create_dir_all(&root)?;
        for path in missing.into_iter().rev() {
            sync_dir(path.parent().context("storage root has no parent")?)?;
        }
        directory_exists(&root)?;
    }
    Ok(())
}

fn lock(root: &Path) -> Result<File> {
    let path = root.join(LOCK);
    regular_file_exists(&path)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    file.lock()?;
    Ok(file)
}

pub(super) fn read_text(path: &Path, limit: usize) -> Result<Option<String>> {
    if !regular_file_exists(path)? {
        return Ok(None);
    }
    let file = File::open(path)?;
    ensure!(
        file.metadata()?.len() <= limit as u64,
        "storage file exceeds the size limit"
    );
    let mut data = String::new();
    file.take(limit as u64 + 1).read_to_string(&mut data)?;
    ensure!(data.len() <= limit, "storage file exceeds the size limit");
    Ok(Some(data))
}

fn write_new(path: &Path, data: &[u8]) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(file)
}

fn remove_file(path: &Path) -> Result<()> {
    if regular_file_exists(path)? {
        fs::remove_file(path)?;
    }
    Ok(())
}

pub(super) fn regular_file_exists(path: &Path) -> Result<bool> {
    checked_exists(path, Metadata::is_file)
}

fn directory_exists(path: &Path) -> Result<bool> {
    checked_exists(path, Metadata::is_dir)
}

fn checked_exists(path: &Path, kind: impl FnOnce(&Metadata) -> bool) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(
                    metadata.file_attributes() & 0x400 == 0,
                    "storage path is a reparse point: {}",
                    path.display()
                );
            }
            ensure!(
                kind(&metadata) && !metadata.is_symlink(),
                "unexpected storage path type at {}",
                path.display()
            );
            Ok(true)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => {
            Err(error).with_context(|| format!("cannot inspect storage {}", path.display()))
        }
    }
}

fn sync_dir(path: &Path) -> Result<()> {
    // std does not expose a durable directory flush on Windows.
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
#[path = "storage_tests.rs"]
mod tests;

//! Session-local storage for committed TypeScript generations.
use anyhow::{Context, Result, ensure};
use kardyn_script::ScriptSnapshot;
use ring::digest::{SHA256, digest};
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

type SourceId = [u8; 32];

fn source_id(bytes: &[u8]) -> SourceId {
    digest(&SHA256, bytes).as_ref().try_into().unwrap()
}

struct Generation {
    entry_paths: Vec<PathBuf>,
    resolved_imports: BTreeMap<(String, String), PathBuf>,
    sources: Vec<(PathBuf, SourceId)>,
}

#[derive(Default)]
pub(super) struct ReloadHistory {
    generations: Vec<Generation>,
    locations: HashMap<SourceId, (u64, usize)>,
    file: Option<File>,
    latest: Option<ScriptSnapshot>,
}

impl ReloadHistory {
    // Complete all fallible writes before replacing the running VM. On failure the
    // previous snapshot is still intact, even if some sources were already stored.
    pub(super) fn prepare(&mut self) -> Result<()> {
        let Some(snapshot) = &self.latest else {
            return Ok(());
        };
        let mut sources = Vec::with_capacity(snapshot.sources.len());
        for (path, source) in &snapshot.sources {
            let bytes = source.as_bytes();
            let id = source_id(bytes);
            if let std::collections::hash_map::Entry::Vacant(slot) = self.locations.entry(id) {
                if self.file.is_none() {
                    self.file = Some(tempfile::tempfile().context("create reload archive")?);
                }
                let file = self.file.as_mut().unwrap();
                let offset = file.seek(SeekFrom::End(0))?;
                file.write_all(bytes).context("archive script source")?;
                slot.insert((offset, bytes.len()));
            }
            sources.push((path.clone(), id));
        }
        let snapshot = self.latest.take().unwrap();
        self.generations.push(Generation {
            entry_paths: snapshot.entry_paths,
            resolved_imports: snapshot.resolved_imports,
            sources,
        });
        Ok(())
    }

    pub(super) fn commit(&mut self, snapshot: ScriptSnapshot) -> usize {
        debug_assert!(self.latest.is_none());
        self.latest = Some(snapshot);
        self.generations.len()
    }

    pub(super) fn load(&self, index: usize) -> Result<ScriptSnapshot> {
        if index == self.generations.len() {
            return self
                .latest
                .clone()
                .context("missing latest reload snapshot");
        }
        let generation = self
            .generations
            .get(index)
            .context("missing reload snapshot")?;
        let mut sources = BTreeMap::new();
        for (path, id) in &generation.sources {
            let &(offset, len) = self.locations.get(id).context("missing archived source")?;
            let mut file = self.file.as_ref().context("missing reload archive")?;
            file.seek(SeekFrom::Start(offset))?;
            let mut bytes = vec![0; len];
            file.read_exact(&mut bytes)
                .context("read archived source")?;
            ensure!(source_id(&bytes) == *id, "corrupt archived script source");
            sources.insert(path.clone(), String::from_utf8(bytes)?);
        }
        Ok(ScriptSnapshot {
            entry_paths: generation.entry_paths.clone(),
            resolved_imports: generation.resolved_imports.clone(),
            sources,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_archive_write_keeps_the_pending_generation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("read-only");
        std::fs::write(&path, []).unwrap();
        let mut history = ReloadHistory {
            file: Some(File::open(&path).unwrap()),
            ..Default::default()
        };
        let mut snapshot = ScriptSnapshot::default();
        snapshot
            .sources
            .insert("a.ts".into(), "export const a = 1;".into());
        let index = history.commit(snapshot.clone());
        assert!(history.prepare().is_err());
        assert_eq!(history.load(index).unwrap().sources, snapshot.sources);
        history.file = None;
        history.prepare().unwrap();
        assert_eq!(history.load(index).unwrap().sources, snapshot.sources);
    }

    #[test]
    fn shares_sources_and_detects_corruption() {
        let mut history = ReloadHistory::default();
        let mut snapshot = ScriptSnapshot::default();
        snapshot
            .sources
            .insert("shared.ts".into(), "x".repeat(131072));
        for i in 0..100 {
            history.prepare().unwrap();
            snapshot.sources.insert("game.ts".into(), format!("// {i}"));
            assert_eq!(history.commit(snapshot.clone()), i);
        }
        assert_eq!(history.locations.len(), 100);
        assert!(history.file.as_ref().unwrap().metadata().unwrap().len() < 132000);
        for i in [0, 98, 99, 1] {
            let loaded = history.load(i).unwrap();
            assert_eq!(loaded.sources[&PathBuf::from("game.ts")], format!("// {i}"));
        }
        let file = history.file.as_mut().unwrap();
        file.rewind().unwrap();
        file.write_all(b"!").unwrap();
        assert!(history.load(0).is_err());
        assert_eq!(history.load(99).unwrap().sources, snapshot.sources);
    }
}

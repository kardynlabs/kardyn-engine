//! Writes prepared during candidate construction and published after initialization.
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

struct PendingFile {
    file: tempfile::NamedTempFile,
    replace: bool,
    slot: bool,
}

#[derive(Default)]
pub(super) struct PendingWrites(BTreeMap<PathBuf, PendingFile>);

impl PendingWrites {
    pub fn path<'a>(&'a self, path: &'a Path) -> &'a Path {
        self.0.get(path).map_or(path, |pending| pending.file.path())
    }

    pub fn stage(&mut self, path: &Path, data: &[u8], replace: bool, slot: bool) -> Result<()> {
        let file = prepare(path, data)?;
        // Repeated writes keep the original destination's replacement policy.
        let replace = self.0.get(path).map_or(replace, |pending| pending.replace);
        self.0.insert(
            path.to_owned(),
            PendingFile {
                file,
                replace,
                slot,
            },
        );
        Ok(())
    }

    pub fn commit(self, validate_slot: impl Fn(&Path) -> Result<()>) -> Result<()> {
        // Check all destinations before publishing any prepared file.
        for (path, pending) in &self.0 {
            anyhow::ensure!(
                !path.is_dir(),
                "failed to commit initialized storage at directory {}",
                path.display()
            );
            if pending.slot {
                validate_slot(path)?;
                anyhow::ensure!(
                    pending.replace || !path.exists(),
                    "save appeared during initialization: {}",
                    path.display()
                );
            }
        }
        for (path, pending) in self.0 {
            publish(pending.file, &path, pending.replace).with_context(|| {
                format!("failed to commit initialized storage {}", path.display())
            })?;
        }
        Ok(())
    }
}

fn prepare(path: &Path, data: &[u8]) -> Result<tempfile::NamedTempFile> {
    let parent = path.parent().context("storage path has no parent")?;
    std::fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    Ok(file)
}

fn publish(file: tempfile::NamedTempFile, path: &Path, replace: bool) -> Result<()> {
    if replace {
        file.persist(path)?;
    } else {
        file.persist_noclobber(path)?;
    }
    Ok(())
}

pub(super) fn write(path: &Path, data: &[u8], replace: bool) -> Result<()> {
    publish(prepare(path, data)?, path, replace)
}

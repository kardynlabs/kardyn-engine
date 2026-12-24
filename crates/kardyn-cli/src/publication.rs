//! Publish complete directories on the destination filesystem.
use anyhow::{Context, Result, bail, ensure};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

fn parent(out: &Path) -> &Path {
    out.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

pub fn check_directory(out: &Path) -> Result<()> {
    // Strip trailing separators and "." before lstat so a directory symlink stays visible.
    let leaf: PathBuf = out.components().collect();
    ensure!(!leaf.is_symlink(), "output must not be a symlink");
    ensure!(
        !out.try_exists()? || out.is_dir(),
        "output path '{}' exists and is not a directory",
        out.display()
    );
    Ok(())
}

/// Check the destination before staging and reject source trees even with --force.
pub fn check_output(out: &Path, entry: &Path, force: bool) -> Result<()> {
    check_directory(out)?;
    recover(out)?;
    if out.try_exists()? {
        ensure!(
            !entry.starts_with(out.canonicalize()?),
            "--out directory '{}' cannot be the source scene directory or one of its ancestors",
            out.display()
        );
        ensure!(
            force || fs::read_dir(out)?.next().is_none(),
            "output directory '{}' is not empty (pass --force to overwrite)",
            out.display()
        );
    }
    Ok(())
}

pub fn protect_sources<'a>(
    out: &Path,
    mut sources: impl Iterator<Item = &'a PathBuf>,
) -> Result<()> {
    if out.try_exists()? {
        let out = out.canonicalize()?;
        ensure!(
            !sources.any(|source| source.starts_with(&out)),
            "output contains a source asset or replay"
        );
    }
    Ok(())
}

pub fn staging_for(out: &Path) -> Result<tempfile::TempDir> {
    fs::create_dir_all(parent(out))?;
    let staging = tempfile::Builder::new()
        .prefix(".kardyn-package-")
        .tempdir_in(parent(out))?;
    fs::create_dir(staging.path().join("ready"))?;
    Ok(staging)
}

pub fn write_new(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut file = File::create_new(path)?;
    file.write_all(data)?;
    file.sync_all()
}

fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub fn publish(staging: tempfile::TempDir, out: &Path, force: bool) -> Result<()> {
    let ready = staging.path().join("ready");
    for entry in walkdir::WalkDir::new(&ready).contents_first(true) {
        let entry = entry?;
        if entry.file_type().is_dir() {
            sync_dir(entry.path())?;
        }
    }
    // A different process could have started a portable replacement during staging.
    ensure!(
        !recovery_path(out)?.try_exists()?,
        "output has a pending replacement"
    );
    check_directory(out)?;
    if !out.try_exists()? {
        fs::rename(ready, out).context("cannot publish bundle")?;
        return sync_dir(parent(out));
    }
    ensure!(
        out.symlink_metadata()?.is_dir(),
        "expected an output directory"
    );
    ensure!(
        force || fs::read_dir(out)?.next().is_none(),
        "output directory is no longer empty"
    );

    // Swap the two complete trees in one operation wherever the filesystem supports it.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        use rustix::io::Errno;
        match renameat_with(CWD, &ready, CWD, out, RenameFlags::EXCHANGE) {
            Ok(()) => {
                if let Err(error) = sync_dir(parent(out)) {
                    if let Err(restore) =
                        renameat_with(CWD, &ready, CWD, out, RenameFlags::EXCHANGE)
                    {
                        let saved = staging.keep().join("ready");
                        bail!(
                            "cannot sync publication: {error}. Restore failed: {restore}. Previous bundle preserved at {}",
                            saved.display()
                        );
                    }
                    return Err(error);
                }
                return Ok(());
            }
            Err(e)
                if [Errno::NOSYS, Errno::INVAL, Errno::NOTSUP, Errno::OPNOTSUPP].contains(&e) => {}
            Err(e) => return Err(e).context("cannot exchange package directories"),
        }
    }
    publish_portable(&staging, out)
}

// On systems without a directory swap, keep the old tree outside TempDir until
// the new name is durable. A process exit releases the lock for the next run.
fn recovery_path(out: &Path) -> Result<PathBuf> {
    let mut name = std::ffi::OsString::from(".");
    name.push(out.file_name().context("output needs a directory name")?);
    name.push(".kardyn-recovery");
    Ok(out.with_file_name(name))
}

const MARKER: &str = "kardyn-package-v1.lock";

fn lock_marker(marker: &Path) -> Result<File> {
    let lock = File::options().read(true).write(true).open(marker)?;
    lock.try_lock().context("package replacement is busy")?;
    Ok(lock)
}

fn begin_replace(out: &Path) -> Result<(PathBuf, File)> {
    let dir = recovery_path(out)?;
    ensure!(!dir.try_exists()?, "recovery directory already exists");
    let pending = tempfile::tempdir_in(parent(out))?;
    File::create_new(pending.path().join(MARKER))?.sync_all()?;
    sync_dir(pending.path())?;
    fs::rename(pending.path(), &dir)
        .with_context(|| format!("cannot reserve {}", dir.display()))?;
    let lock = lock_marker(&dir.join(MARKER))?;
    sync_dir(parent(out))?;
    fs::rename(out, dir.join("previous")).context("cannot move previous bundle")?;
    Ok((dir, lock))
}

fn finish(dir: &Path, lock: File) -> Result<()> {
    // Never recursively delete a recovery directory. Even a concurrent change
    // or a dangling link must not cause unrelated files to disappear.
    fs::remove_file(dir.join(MARKER))?;
    drop(lock);
    fs::remove_dir(dir)?;
    Ok(())
}

pub fn recover(out: &Path) -> Result<()> {
    let dir = recovery_path(out)?;
    if !dir.try_exists()? {
        return Ok(());
    }
    ensure!(
        dir.symlink_metadata()?.is_dir(),
        "invalid recovery directory {}",
        dir.display()
    );
    let marker = dir.join(MARKER);
    if fs::read_dir(&dir)?.next().is_none() {
        // Interrupted after unlinking the marker. remove_dir only accepts empty directories.
        fs::remove_dir(&dir)?;
        return Ok(());
    }
    for entry in fs::read_dir(&dir)? {
        let name = entry?.file_name();
        ensure!(
            name == MARKER || name == "previous",
            "unexpected file in {}",
            dir.display()
        );
    }
    ensure!(
        marker.symlink_metadata()?.is_file(),
        "invalid package recovery marker"
    );
    let lock = lock_marker(&marker)?;
    let previous = dir.join("previous");
    if previous.try_exists()? || previous.is_symlink() {
        ensure!(
            previous.symlink_metadata()?.is_dir(),
            "invalid previous bundle"
        );
        ensure!(
            !out.try_exists()? && !out.is_symlink(),
            "both {} and {} exist after interrupted publication. Preserve the desired copy before retrying",
            out.display(),
            previous.display()
        );
        fs::rename(&previous, out).context("cannot restore previous package")?;
        sync_dir(parent(out))?;
        eprintln!("Restored previous package at {}", out.display());
    }
    finish(&dir, lock)
}

fn publish_portable(staging: &tempfile::TempDir, out: &Path) -> Result<()> {
    let (dir, lock) = begin_replace(out)?;
    let previous = dir.join("previous");
    let publish = || -> Result<()> {
        sync_dir(&dir)?;
        sync_dir(parent(out))?;
        let ready = staging.path().join("ready");
        fs::rename(&ready, out)?;
        if let Err(error) = sync_dir(parent(out)) {
            fs::rename(out, ready).context("cannot move unsynced publication aside")?;
            return Err(error);
        }
        Ok(())
    };
    if let Err(error) = publish() {
        if let Err(restore) = fs::rename(&previous, out) {
            bail!(
                "cannot publish bundle: {error}. Restore failed: {restore}. Previous bundle preserved at {}",
                previous.display()
            );
        }
        finish(&dir, lock)?;
        return Err(error).context("cannot publish bundle");
    }
    // The new output is durable. A cleanup error cannot undo that publication.
    let cleanup = fs::rename(previous, staging.path().join("obsolete"))
        .map_err(anyhow::Error::from)
        .and_then(|()| finish(&dir, lock));
    if let Err(error) = cleanup {
        eprintln!(
            "Published output, but could not clean up {}: {error}",
            dir.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_portable_publish_recovers_only_after_lock_release() {
        let root = tempfile::tempdir().unwrap();
        let out = root.path().join("game");
        fs::create_dir(&out).unwrap();
        fs::write(out.join("last-good"), "original").unwrap();
        let (dir, lock) = begin_replace(&out).unwrap();
        assert!(recover(&out).is_err());
        assert!(!out.exists());
        drop(lock);
        recover(&out).unwrap();
        assert_eq!(
            fs::read_to_string(out.join("last-good")).unwrap(),
            "original"
        );
        assert!(!dir.exists());
        recover(&out).unwrap();
    }

    #[test]
    fn recovery_never_discards_unrelated_files() {
        let root = tempfile::tempdir().unwrap();
        let out = root.path().join("game");
        let recovery = recovery_path(&out).unwrap();
        fs::create_dir(&recovery).unwrap();
        fs::write(recovery.join(MARKER), "").unwrap();
        fs::write(recovery.join("notes.txt"), "keep").unwrap();
        assert!(recover(&out).is_err());
        assert_eq!(
            fs::read_to_string(recovery.join("notes.txt")).unwrap(),
            "keep"
        );
    }

    #[test]
    fn interrupted_cleanup_preserves_both_copies() {
        let root = tempfile::tempdir().unwrap();
        let out = root.path().join("game");
        fs::create_dir(&out).unwrap();
        fs::write(out.join("last-good"), "original").unwrap();
        let (dir, lock) = begin_replace(&out).unwrap();
        fs::create_dir(&out).unwrap();
        fs::write(out.join("new"), "replacement").unwrap();
        drop(lock);
        assert!(recover(&out).is_err());
        assert!(out.join("new").is_file());
        assert!(dir.join("previous/last-good").is_file());
    }

    #[test]
    fn portable_publish_restores_on_failure_and_replaces_on_success() {
        let root = tempfile::tempdir().unwrap();
        let out = root.path().join("out");
        fs::create_dir(&out).unwrap();
        fs::write(out.join("last-good"), "original").unwrap();
        let staging = tempfile::tempdir_in(root.path()).unwrap();
        assert!(publish_portable(&staging, &out).is_err());
        assert_eq!(
            fs::read_to_string(out.join("last-good")).unwrap(),
            "original"
        );
        fs::create_dir(staging.path().join("ready")).unwrap();
        fs::write(staging.path().join("ready/new"), "done").unwrap();
        publish_portable(&staging, &out).unwrap();
        assert!(out.join("new").is_file());
        assert!(!recovery_path(&out).unwrap().exists());
    }
}

//! Publish only validated scenes, checking the original text again before replacing it.
use anyhow::{Result, ensure};
use std::{fs, io::Write, path::Path};

pub(crate) fn publish(path: &Path, original: Option<&str>, text: &str) -> Result<()> {
    publish_checked(path, original, text, |_| Ok(()))
}

pub(crate) fn publish_checked(
    path: &Path,
    original: Option<&str>,
    text: &str,
    check: impl FnOnce(&kardyn_core::Scene) -> Result<()>,
) -> Result<()> {
    let mut staged = tempfile::Builder::new()
        .suffix(".toml")
        .tempfile_in(path.parent().unwrap_or(Path::new(".")))?;
    staged.write_all(text.as_bytes())?;
    staged.as_file().sync_all()?;
    // Resolve prefabs beside the real scene. Never run scripts from an edited project.
    check(&kardyn_core::Scene::from_file(staged.path())?)?;
    if let Some(old) = original {
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.is_file() && !meta.permissions().readonly(),
            "expected a writable scene file"
        );
        staged.as_file().set_permissions(meta.permissions())?;
        ensure!(
            fs::read_to_string(path)? == old,
            "scene changed on disk, reopen before saving"
        );
        if old != text {
            staged.persist(path)?;
        }
    } else {
        staged.persist_noclobber(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_stale_invalid_and_unowned_writes() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("scene.toml");
        let text = "[scene]\nname='scene'\nmode='3d'\n[[entities]]\nname='box'\n";
        publish(&path, None, text).unwrap();
        let edited = format!("{text}# moved\n");
        fs::write(&path, &edited).unwrap();
        assert!(publish(&path, None, text).is_err());
        assert!(publish(&path, Some(text), text).is_err());
        assert!(publish(&path, Some(&edited), "[invalid").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), edited);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }
}

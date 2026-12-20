//! Export a standalone, version-matched engine and the transitive game files.
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};

const SOURCES: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/mobile.rs"));

pub(crate) fn export(scene: &Path, out: &Path) -> Result<()> {
    crate::publication::recover(out)?;
    ensure!(
        !out.exists() || (out.is_dir() && fs::read_dir(out)?.next().is_none()),
        "output directory must be empty"
    );
    let scene = scene.canonicalize()?;
    let entry = scene
        .file_name()
        .and_then(|n| n.to_str())
        .context("invalid scene name")?;
    let (files, _) = crate::package::collect_dependencies(&scene, None)?;
    let staging = crate::publication::staging_for(out)?;
    let ready = staging.path().join("ready");
    let write = |name: &Path, bytes: &[u8]| -> Result<()> {
        let path = ready.join(name);
        fs::create_dir_all(path.parent().context("missing parent")?)?;
        crate::publication::write_new(&path, bytes)?;
        #[cfg(unix)]
        if name.ends_with("gradlew") || name.extension().is_some_and(|ext| ext == "sh") {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
        }
        Ok(())
    };
    let prefix = "android/";
    for &(name, bytes) in SOURCES {
        if name.starts_with("engine/") {
            write(Path::new(name), bytes)?;
        } else if let Some(rel) = name.strip_prefix(prefix) {
            write(Path::new(rel), bytes)?;
        }
    }
    // Preserve workspace membership so Cargo can use the original lockfile.
    write(
        Path::new("engine/crates/kardyn-cli/src/main.rs"),
        b"fn main() {}\n",
    )?;
    write(
        Path::new("engine/crates/kardyn-cli/build.rs"),
        b"fn main() {}\n",
    )?;
    let assets = Path::new("app/src/main/assets");
    write(&assets.join("entry.txt"), entry.as_bytes())?;
    for (rel, source) in files {
        write(&assets.join("game").join(rel), &fs::read(source)?)?;
    }
    crate::publication::publish(staging, out, false)?;
    println!(
        "Exported {} to {}",
        prefix.trim_end_matches('/'),
        out.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_export_includes_platformer_files_and_locked_runtime() {
        let temp = tempfile::tempdir().unwrap();
        let game = Path::new("../../examples/platformer-2d");
        let scene = game.join("scene.toml");
        let root = temp.path().join("android");
        export(&scene, &root).unwrap();
        assert!(export(&scene, &root).is_err());
        let assets = root.join("app/src/main/assets");
        assert_eq!(
            fs::read_to_string(assets.join("entry.txt")).unwrap(),
            "scene.toml"
        );
        assert!(assets.join("LiberationSans-OFL.txt").is_file());
        for file in [
            "scene.toml",
            "assets/atlas.png",
            "script.ts",
            "constants.ts",
            "prefabs/coin.toml",
        ] {
            assert_eq!(
                fs::read(assets.join("game").join(file)).unwrap(),
                fs::read(game.join(file)).unwrap()
            );
        }
        assert_eq!(
            fs::read(root.join("engine/Cargo.lock")).unwrap(),
            include_bytes!("../../../Cargo.lock")
        );
        assert!(root.join("engine/crates/kardyn-mobile/build.rs").is_file());
        assert!(!root.join("engine/crates/kardyn-cli/src/mobile").exists());
        assert!(root.join("gradle/wrapper/gradle-wrapper.jar").is_file());
        assert!(root.join("engine/THIRD-PARTY-LICENSES.md").is_file());
        assert!(
            root.join("engine/crates/kardyn-render/assets/LiberationSans-Regular.ttf")
                .is_file()
        );
    }
}

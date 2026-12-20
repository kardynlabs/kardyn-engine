//! Export a standalone, version-matched engine and the transitive game files.
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};

const SOURCES: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/mobile.rs"));

pub(crate) fn export(scene: &Path, out: &Path, android: bool) -> Result<()> {
    write_project(scene, out, android)?;
    if !android {
        #[cfg(target_os = "macos")]
        ensure!(
            std::process::Command::new("bash")
                .current_dir(out)
                .arg("build-ios.sh")
                .status()?
                .success(),
            "XCFramework build failed. Check Xcode, CMake and Rust targets, then rerun build-ios.sh in the export."
        );
        #[cfg(not(target_os = "macos"))]
        println!(
            "Build the XCFramework on macOS with bash build-ios.sh inside the exported project."
        );
    }
    Ok(())
}

fn write_project(scene: &Path, out: &Path, android: bool) -> Result<()> {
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
    let prefix = if android { "android/" } else { "ios/" };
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
    let assets = if android {
        Path::new("app/src/main/assets")
    } else {
        // A top-level Resources folder is reserved by the iOS bundle loader.
        write(
            Path::new("GameData/LiberationSans-OFL.txt"),
            include_bytes!("mobile/android/app/src/main/assets/LiberationSans-OFL.txt"),
        )?;
        Path::new("GameData")
    };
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
    fn both_hosts_include_identical_platformer_files_and_locked_runtime() {
        let temp = tempfile::tempdir().unwrap();
        let scene = Path::new("../../examples/platformer-2d/scene.toml");
        let android = temp.path().join("android");
        let ios = temp.path().join("ios");
        write_project(scene, &android, true).unwrap();
        write_project(scene, &ios, false).unwrap();
        assert!(write_project(scene, &android, true).is_err());
        let android_root = android.join("app/src/main/assets");
        assert!(android_root.join("LiberationSans-OFL.txt").is_file());
        assert_eq!(
            fs::read_to_string(android_root.join("entry.txt")).unwrap(),
            "scene.toml"
        );
        assert!(write_project(scene, &ios, false).is_err());
        assert!(
            !ios.join("Resources").exists(),
            "iOS reserves the Resources folder"
        );
        for file in [
            "entry.txt",
            "LiberationSans-OFL.txt",
            "game/scene.toml",
            "game/assets/atlas.png",
            "game/script.ts",
            "game/constants.ts",
            "game/prefabs/coin.toml",
        ] {
            let exported = fs::read(android_root.join(file)).unwrap();
            if let Some(path) = file.strip_prefix("game/") {
                assert_eq!(
                    exported,
                    fs::read(scene.parent().unwrap().join(path)).unwrap()
                );
            }
            assert_eq!(exported, fs::read(ios.join("GameData").join(file)).unwrap());
        }
        for root in [&ios, &android] {
            assert!(root.join("engine/THIRD-PARTY-LICENSES.md").is_file());
            assert!(
                root.join("engine/crates/kardyn-render/assets/LiberationSans-Regular.ttf")
                    .is_file()
            );
            assert_eq!(
                fs::read(root.join("engine/Cargo.lock")).unwrap(),
                include_bytes!("../../../Cargo.lock")
            );
            assert!(root.join("engine/crates/kardyn-mobile/build.rs").is_file());
            assert!(!root.join("engine/crates/kardyn-cli/src/mobile").exists());
        }
        assert!(android.join("gradle/wrapper/gradle-wrapper.jar").is_file());
        assert!(ios.join("Kardyn.xcodeproj/project.pbxproj").is_file());
        let build_ios = fs::read_to_string(ios.join("build-ios.sh")).unwrap();
        assert!(
            build_ios
                .contains(r#"export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/build/target}""#),
            "build-ios.sh must honor a preconfigured CARGO_TARGET_DIR for CI caching"
        );
        // Xcode discovers the module map through the selected XCFramework slice.
        assert!(ios.join("include/module.modulemap").is_file());
        let config = fs::read_to_string(ios.join("Game.xcconfig")).unwrap();
        assert!(
            !config.lines().any(|line| {
                line.trim_start().starts_with("SWIFT_INCLUDE_PATHS")
                    && line.contains("$(SRCROOT)/include")
            }),
            "Swift must not import a second copy of KardynMobile from the source headers"
        );
        assert!(!android.join("Game.swift").exists());
        assert!(!ios.join("gradlew").exists());
    }
}

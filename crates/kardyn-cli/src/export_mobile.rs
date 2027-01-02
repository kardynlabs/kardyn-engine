//! Export a standalone, version-matched engine and the transitive game files.
use anyhow::{Context, Result};
use std::{fs, path::Path};

const SOURCES: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/mobile.rs"));

pub(crate) fn export(scene: &Path, out: &Path, android: bool, force: bool) -> Result<()> {
    let staging = stage_project(scene, out, android, force)?;
    #[cfg(target_os = "macos")]
    if !android {
        anyhow::ensure!(
            std::process::Command::new("bash")
                .current_dir(staging.path().join("ready"))
                .arg("build-ios.sh")
                .status()?
                .success(),
            "XCFramework build failed. Check Xcode, CMake and Rust targets, then retry the export."
        );
    }
    crate::publication::publish(staging, out, force)?;
    println!(
        "Exported {} to {}",
        if android { "android" } else { "ios" },
        out.display()
    );
    #[cfg(not(target_os = "macos"))]
    if !android {
        println!(
            "Build the XCFramework on macOS with bash build-ios.sh inside the exported project."
        );
    }
    Ok(())
}

fn stage_project(
    scene: &Path,
    out: &Path,
    android: bool,
    force: bool,
) -> Result<tempfile::TempDir> {
    let scene = crate::project::entry_path(scene)?;
    crate::publication::check_output(out, &scene, force)?;
    let entry = scene
        .file_name()
        .and_then(|n| n.to_str())
        .context("invalid scene name")?;
    let graph = crate::project::Graph::discover(&scene, Some(out), true)?;
    graph.check_mobile_export(if android { "Android" } else { "iOS" })?;
    let (files, _) = crate::package::collect_from_graph(graph, &scene, None)?;
    crate::publication::protect_sources(out, files.values())?;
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
    Ok(staging)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_project(scene: &Path, out: &Path, android: bool) -> Result<()> {
        let staging = stage_project(scene, out, android, false)?;
        crate::publication::publish(staging, out, false)
    }

    #[test]
    fn mobile_replacement_stages_checks_before_replacing_either_host() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("game");
        fs::create_dir(&project).unwrap();
        let entry = project.join("scene.toml");
        let valid = "[scene]\nname='game'\nmode='2d'\n";
        for android in [true, false] {
            let out = temp.path().join(if android { "android" } else { "ios" });
            fs::create_dir(&out).unwrap();
            fs::write(out.join("keep"), "previous").unwrap();
            fs::write(&entry, format!("{valid}font='missing.ttf'")).unwrap();
            assert!(stage_project(&project, &out, android, true).is_err());
            assert_eq!(fs::read_to_string(out.join("keep")).unwrap(), "previous");
            fs::write(&entry, valid).unwrap();
            assert!(stage_project(&project, &project, android, true).is_err());
            assert!(stage_project(&project, &out, android, false).is_err());
            let staging = stage_project(&project, &out, android, true).unwrap();
            assert!(out.join("keep").is_file());
            crate::publication::publish(staging, &out, true).unwrap();
            assert!(!out.join("keep").exists());
            let assets = if android {
                "app/src/main/assets"
            } else {
                "GameData"
            };
            assert_eq!(
                fs::read_to_string(out.join(assets).join("game/scene.toml")).unwrap(),
                valid
            );
        }
    }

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

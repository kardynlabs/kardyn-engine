use ring::digest::{Context, SHA256};
use std::{fs, path::Path};

fn main() {
    let root = Path::new("../..");
    let mut files = Vec::new();
    for entry in ["Cargo.lock", "Cargo.toml", "crates", "sdk"] {
        let path = root.join(entry);
        println!("cargo:rerun-if-changed={}", path.display());
        for file in walkdir::WalkDir::new(path) {
            let file = file.unwrap();
            let path = file.path();
            if file.file_type().is_file()
                && (path.components().any(|c| c.as_os_str() == "src")
                    || matches!(
                        file.file_name().to_str(),
                        Some("Cargo.lock" | "Cargo.toml" | "build.rs" | "kardyn.d.ts")
                    ))
            {
                files.push(path.to_owned());
            }
        }
    }
    let mut hash = Context::new(&SHA256);
    for entry in [
        "LICENSE",
        "THIRD-PARTY-LICENSES.md",
        "crates/kardyn-render/assets/LiberationSans-Regular.ttf",
    ] {
        files.push(root.join(entry));
        println!(
            "cargo:rerun-if-changed={entry}",
            entry = root.join(entry).display()
        );
    }
    files.sort();
    let mut sources = String::from("&[");
    for path in files {
        let name = path
            .strip_prefix(root)
            .unwrap()
            .to_str()
            .unwrap()
            .replace('\\', "/");
        // Embed only build inputs. Exclude the CLI itself and all generated output.
        let template = name
            .strip_prefix("crates/kardyn-cli/src/mobile/")
            .filter(|path| {
                matches!(
                    *path,
                    "android/app/build.gradle"
                        | "android/app/src/androidTest/java/dev/kardyn/GameTest.java"
                        | "android/app/src/main/AndroidManifest.xml"
                        | "android/app/src/main/assets/LiberationSans-OFL.txt"
                        | "android/app/src/main/java/dev/kardyn/Game.java"
                        | "android/build-rust.sh"
                        | "android/gradle/wrapper/LICENSE"
                        | "android/gradle/wrapper/NOTICE"
                        | "android/gradle/wrapper/gradle-wrapper.jar"
                        | "android/gradle/wrapper/gradle-wrapper.properties"
                        | "android/gradle.properties"
                        | "android/gradlew"
                        | "android/settings.gradle"
                        | "ios/Game.swift"
                        | "ios/Game.xcconfig"
                        | "ios/Kardyn.xcodeproj/project.pbxproj"
                        | "ios/build-ios.sh"
                        | "ios/include/kardyn.h"
                        | "ios/include/module.modulemap"
                        | "ios/prepare.py"
                )
            });
        let runtime = (!name.starts_with("crates/kardyn-cli/")
            || name == "crates/kardyn-cli/Cargo.toml")
            && (matches!(name.as_str(), "LICENSE" | "THIRD-PARTY-LICENSES.md")
                || name.ends_with("Cargo.toml")
                || name == "Cargo.lock"
                || name.ends_with(".rs")
                || name.ends_with(".wgsl")
                || name.ends_with(".ttf"));
        if runtime || template.is_some() {
            let dest = template
                .map(str::to_owned)
                .unwrap_or_else(|| format!("engine/{name}"));
            // Cargo can reuse OUT_DIR after the source tree moves. Resolve the
            // workspace relative to the crate being compiled, even on a cache hit.
            sources.push_str(&format!(
                r#"({dest:?},include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../", {name:?}))),"#
            ));
        }
        if matches!(name.as_str(), "LICENSE" | "THIRD-PARTY-LICENSES.md") || name.ends_with(".ttf")
        {
            continue;
        }
        for bytes in [name.as_bytes(), &fs::read(&path).unwrap()] {
            hash.update(&(bytes.len() as u64).to_be_bytes());
            hash.update(bytes);
        }
    }
    sources.push(']');
    fs::write(
        Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("mobile.rs"),
        sources,
    )
    .unwrap();
    println!(
        "cargo:rustc-env=KARDYN_SOURCE_HASH={}",
        hex::encode(hash.finish())
    );
    println!("cargo:rerun-if-env-changed=KARDYN_POSTHOG_TOKEN_FILE");
    if let Some(path) = std::env::var_os("KARDYN_POSTHOG_TOKEN_FILE") {
        let path = fs::canonicalize(path).expect("missing PostHog project token file");
        println!("cargo:rerun-if-changed={}", path.display());
        let token = fs::read_to_string(path).unwrap();
        let token = token.trim();
        assert!(
            token.starts_with("phc_")
                && token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "expected a public PostHog project token"
        );
        fs::write(
            Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("project-token"),
            token,
        )
        .unwrap();
    } else {
        fs::write(
            Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("project-token"),
            "",
        )
        .unwrap();
    }
}

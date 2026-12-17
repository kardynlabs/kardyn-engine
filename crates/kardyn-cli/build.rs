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
    files.sort();
    for path in files {
        let name = path
            .strip_prefix(root)
            .unwrap()
            .to_str()
            .unwrap()
            .replace('\\', "/");
        for bytes in [name.as_bytes(), &fs::read(&path).unwrap()] {
            hash.update(&(bytes.len() as u64).to_be_bytes());
            hash.update(bytes);
        }
    }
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

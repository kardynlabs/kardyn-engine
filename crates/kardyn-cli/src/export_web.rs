//! Standalone playable browser exports.
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub fn export_web(source: &Path, out: &Path, title: Option<&str>, force: bool) -> Result<()> {
    let canonical_scene = crate::project::entry_path(source)?;
    crate::publication::check_output(out, &canonical_scene, force)?;
    let base_dir = canonical_scene.parent().context("scene has no parent")?;
    let mut graph = crate::project::Graph::discover(&canonical_scene, Some(out), true)?;
    graph.check_web_export(&canonical_scene)?;
    let entry_name = graph.scenes[&canonical_scene].0.scene.name.clone();
    let mut descriptors = BTreeMap::new();
    let mut snapshots = Vec::new();
    for (path, (scene, scripts)) in std::mem::take(&mut graph.scenes) {
        let source = path.strip_prefix(base_dir)?;
        let descriptor = source.with_extension("json");
        let has_imports = !scripts.resolved_imports.is_empty();
        ensure!(
            descriptors
                .insert(descriptor.clone(), (source.to_owned(), scene, has_imports))
                .is_none(),
            "scene output path collision: {}",
            descriptor.display()
        );
        snapshots.push(scripts);
    }
    let staged = graph.into_sources();
    crate::publication::protect_sources(out, staged.values())?;

    // Prepare every file before touching the destination.
    let mut files: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();
    for (rel, src) in &staged {
        files.insert(Path::new("assets").join(rel), std::fs::read(src)?);
    }
    let mut generated_scripts = BTreeMap::new();
    for snapshot in snapshots {
        for (src, source) in &snapshot.sources {
            let rel = src.strip_prefix(base_dir)?.with_extension("js");
            // Shared dependencies may appear in several scene snapshots.
            // Different modules with one output path would shadow each other.
            if let Some(previous) = generated_scripts.insert(rel.clone(), src.clone()) {
                ensure!(
                    previous == *src,
                    "JavaScript output path collision: {}",
                    rel.display()
                );
                continue;
            }
            let mut js = kardyn_script::transpile_typescript(&src.to_string_lossy(), source)?;
            for ((importer, specifier), target) in &snapshot.resolved_imports {
                if Path::new(importer) != src {
                    continue;
                }
                let parent = src.parent().context("module has no parent")?;
                let target_js = target.with_extension("js");
                let mut common = parent;
                let mut prefix = String::from("./");
                while !target_js.starts_with(common) {
                    common = common.parent().context("module outside project")?;
                    prefix.push_str("../");
                }
                let replacement = format!(
                    "{}{}",
                    prefix,
                    target_js
                        .strip_prefix(common)?
                        .to_string_lossy()
                        .replace('\\', "/")
                );
                for quote in ['\'', '"'] {
                    js = js.replace(
                        &format!("{quote}{specifier}{quote}"),
                        &format!("{quote}{replacement}{quote}"),
                    );
                }
            }
            ensure!(
                !staged.contains_key(&rel) || staged.get(&rel) == Some(src),
                "JavaScript output path collision: {}",
                rel.display()
            );
            files.insert(Path::new("assets").join(rel), js.into_bytes());
        }
    }
    for (rel, (source, mut scene, has_imports)) in descriptors {
        ensure!(
            rel == source || !staged.contains_key(&rel),
            "scene output path collision: {}",
            rel.display()
        );
        for script in &mut scene.scripts {
            script.path = Path::new(&script.path)
                .with_extension("js")
                .to_string_lossy()
                .replace('\\', "/");
        }
        let mut value = serde_json::to_value(&scene)?;
        if has_imports {
            value["isolate_modules"] = json!(true);
        }
        let parent = rel.parent().unwrap_or(Path::new(""));
        // Preserve the full seed even when a JSON reader uses 53-bit integers.
        value["seed_u64"] = json!(scene.scene.seed.to_string());
        value["asset_base"] = json!(
            format!("assets/{}/", parent.to_string_lossy().replace('\\', "/")).replace("//", "/")
        );
        let data = serde_json::to_vec_pretty(&value)?;
        if rel
            == canonical_scene
                .strip_prefix(base_dir)?
                .with_extension("json")
        {
            files.insert(PathBuf::from("scene.json"), data.clone());
        }
        files.insert(Path::new("assets").join(rel), data);
    }
    // Embed browser modules in the CLI so exports also work outside the source tree.
    macro_rules! embed_web {
        ($($file:literal),+ $(,)?) => {
            $(files.insert(
                PathBuf::from($file),
                include_bytes!(concat!("../../../web/", $file)).to_vec(),
            );)+
        };
    }
    embed_web!(
        "kardyn.js",
        "script_loader.js",
        "webgpu.mjs",
        "animation.mjs",
        "physics.mjs",
        "gameplay.mjs",
        "ui_audio_input.mjs",
        "audio_stream.mjs",
        "net.mjs",
    );
    let title = title
        .unwrap_or(&entry_name)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    files.insert(
        PathBuf::from("index.html"),
        include_str!("../../../web/index.html")
            .replace("Kardyn Web Runner", &title)
            .into_bytes(),
    );
    let wasm = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/kardyn_wasm.wasm");
    if wasm.is_file() {
        files.insert(PathBuf::from("kardyn_wasm.wasm"), std::fs::read(wasm)?);
    }
    let manifest_files: Vec<_> = files
        .iter()
        .map(|(path, data)| {
            json!({
                "path": path.to_string_lossy().replace('\\', "/"), "bytes": data.len(),
                "sha256": hex::encode(ring::digest::digest(&ring::digest::SHA256, data))
            })
        })
        .collect();
    let manifest = json!({"format": "kardyn-web-v1", "engine_version": kardyn_core::VERSION,
        "entry_scene": "scene.json", "files": manifest_files});
    files.insert(
        PathBuf::from("manifest.json"),
        serde_json::to_vec_pretty(&manifest)?,
    );
    let staging = crate::publication::staging_for(out)?;
    for (rel, data) in files {
        let dest = staging.path().join("ready").join(rel);
        std::fs::create_dir_all(dest.parent().context("invalid destination")?)?;
        crate::publication::write_new(&dest, &data)?;
    }
    crate::publication::publish(staging, out, force)?;
    println!("Exported {} to {}", entry_name, out.display());
    Ok(())
}

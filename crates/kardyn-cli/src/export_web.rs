//! Standalone playable browser exports.
use anyhow::{Context, Result, ensure};
use kardyn_core::ColliderShape;
use kardyn_render::assets::gltf_external_dependencies;
use kardyn_runtime::Simulation;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub fn export_web(source: &Path, out: &Path, title: Option<&str>) -> Result<()> {
    crate::publication::recover(out)?;
    let canonical_scene = source.canonicalize().context("scene file not found")?;
    let base_dir = canonical_scene
        .parent()
        .context("scene has no parent")?
        .to_path_buf();
    let entry = kardyn_core::load_scene_from_path(&canonical_scene)?;
    ensure!(
        !out.exists() || (out.is_dir() && std::fs::read_dir(out)?.next().is_none()),
        "output directory must be empty"
    );
    let (_, script_snap) = Simulation::inspect_scene_for_packaging(&canonical_scene)?;
    // Map destination relative path (inside out_dir) to canonical source path.
    let mut staged: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    let add_under_root = |staged: &mut BTreeMap<PathBuf, PathBuf>, raw_path: &Path| -> Result<()> {
        let canon = std::fs::canonicalize(raw_path)
            .with_context(|| format!("missing referenced asset '{}'", raw_path.display()))?;
        let rel = canon.strip_prefix(&base_dir).map_err(|_| {
            anyhow::anyhow!(
                "referenced asset '{}' escapes scene project root '{}'",
                canon.display(),
                base_dir.display()
            )
        })?;
        staged.insert(rel.to_path_buf(), canon);
        Ok(())
    };

    let mut descriptors = BTreeMap::new();
    let mut snapshots = Vec::new();
    // Recursively gather entry scene and any linked transition scenes declared in `scene.scenes`.
    let mut pending_scenes = vec![canonical_scene.clone()];
    let mut visited_scenes = std::collections::BTreeSet::new();
    while let Some(cur_scene_path) = pending_scenes.pop() {
        let canon_cur = std::fs::canonicalize(&cur_scene_path)
            .with_context(|| format!("missing linked scene '{}'", cur_scene_path.display()))?;
        if !visited_scenes.insert(canon_cur.clone()) {
            continue;
        }
        add_under_root(&mut staged, &canon_cur)?;
        let cur_base = canon_cur
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| base_dir.clone());
        let (cur_scene, cur_snap) = if canon_cur == canonical_scene {
            (entry.clone(), script_snap.clone())
        } else {
            Simulation::inspect_scene_for_packaging(&canon_cur)?
        };

        let descriptor = canon_cur.strip_prefix(&base_dir)?.with_extension("json");
        ensure!(
            descriptors
                .insert(descriptor.clone(), cur_scene.clone())
                .is_none(),
            "scene output path collision: {}",
            descriptor.display()
        );
        snapshots.push(cur_snap.clone());
        for linked in &cur_scene.scene.scenes {
            pending_scenes.push(cur_base.join(linked));
        }

        for prefab in cur_scene.referenced_prefabs(&cur_base) {
            add_under_root(&mut staged, &prefab)?;
        }

        for s in &cur_scene.scripts {
            add_under_root(&mut staged, &cur_base.join(&s.path))?;
        }
        for src_path in cur_snap.sources.keys() {
            add_under_root(&mut staged, src_path)?;
        }

        for ent in &cur_scene.entities {
            if let Some(collider) = &ent.collider
                && let ColliderShape::ConvexHull { mesh: mesh_rel }
                | ColliderShape::TriMesh { mesh: mesh_rel } = &collider.shape
            {
                let mesh_path = cur_base.join(mesh_rel);
                add_under_root(&mut staged, &mesh_path)?;
                for dep in gltf_external_dependencies(&mesh_path)? {
                    add_under_root(&mut staged, &dep)?;
                }
            }
            if let Some(render) = &ent.render {
                if let Some(mesh_rel) = &render.mesh {
                    let mesh_path = cur_base.join(mesh_rel);
                    add_under_root(&mut staged, &mesh_path)?;
                    for dep in gltf_external_dependencies(&mesh_path)? {
                        add_under_root(&mut staged, &dep)?;
                    }
                }
                for tex_rel in [
                    &render.texture,
                    &render.normal_texture,
                    &render.metallic_roughness_texture,
                ]
                .into_iter()
                .flatten()
                {
                    add_under_root(&mut staged, &cur_base.join(tex_rel))?;
                }
            }
        }

        for tm in &cur_scene.tilemaps {
            if let Some(tex_rel) = &tm.texture {
                add_under_root(&mut staged, &cur_base.join(tex_rel))?;
            }
        }

        if let Some(lighting) = &cur_scene.lighting
            && let Some(skybox_rel) = &lighting.skybox
        {
            add_under_root(&mut staged, &cur_base.join(skybox_rel))?;
        }

        for clip in &cur_scene.audio {
            if let Some(audio_rel) = &clip.path {
                add_under_root(&mut staged, &cur_base.join(audio_rel))?;
            }
        }
    }

    // Prepare every file before touching the destination.
    let mut files: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();
    for (rel, src) in &staged {
        files.insert(Path::new("assets").join(rel), std::fs::read(src)?);
    }
    let mut generated_scripts = BTreeMap::new();
    for snapshot in snapshots {
        for (src, source) in &snapshot.sources {
            let rel = src.strip_prefix(&base_dir)?.with_extension("js");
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
    for (rel, mut scene) in descriptors {
        ensure!(
            !staged.contains_key(&rel),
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
        let parent = rel.parent().unwrap_or(Path::new(""));
        // Preserve the full seed even when a JSON reader uses 53-bit integers.
        value["seed_u64"] = json!(scene.scene.seed.to_string());
        value["asset_base"] = json!(
            format!("assets/{}/", parent.to_string_lossy().replace('\\', "/")).replace("//", "/")
        );
        let data = serde_json::to_vec_pretty(&value)?;
        if rel
            == canonical_scene
                .strip_prefix(&base_dir)?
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
        "webgpu.mjs",
        "animation.mjs",
        "physics.mjs",
        "gameplay.mjs",
        "ui_audio_input.mjs",
        "net.mjs",
    );
    let title = title
        .unwrap_or(&entry.scene.name)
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
    crate::publication::publish(staging, out, false)?;
    println!("Exported {} to {}", entry.scene.name, out.display());
    Ok(())
}

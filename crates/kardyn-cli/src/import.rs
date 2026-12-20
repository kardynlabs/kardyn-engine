//! Keep glTF nodes and material references intact. Each revision has its own asset directory.
use anyhow::{Context, Result, ensure};
use ring::digest::{Context as Digest, SHA256};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const MARKER: &str = "# kardyn-import-v1 ";

fn dependencies(doc: &gltf::Document) -> Result<BTreeSet<PathBuf>> {
    let mut paths = BTreeSet::new();
    let buffers = doc.buffers().filter_map(|b| match b.source() {
        gltf::buffer::Source::Uri(uri) => Some(uri),
        _ => None,
    });
    let images = doc.images().filter_map(|i| match i.source() {
        gltf::image::Source::Uri { uri, .. } => Some(uri),
        _ => None,
    });
    for uri in buffers.chain(images).filter(|u| !u.starts_with("data:")) {
        let decoded = urlencoding::decode(uri)?;
        let mut path = PathBuf::new();
        for part in decoded.split('/') {
            if part == "." {
                continue;
            }
            ensure!(
                !part.is_empty()
                    && part != ".."
                    && !part.ends_with(['.', ' '])
                    && !part.contains([':', '\\', '?', '#', '*', '<', '>', '|', '"'])
                    && !part.chars().any(char::is_control),
                "expected a local relative glTF path: {uri}"
            );
            path.push(part);
        }
        ensure!(!path.as_os_str().is_empty(), "empty glTF dependency");
        paths.insert(path);
    }
    Ok(paths)
}

fn copy_file(from: &Path, to: &Path) -> Result<()> {
    ensure!(from.is_file(), "missing glTF file: {}", from.display());
    fs::create_dir_all(to.parent().context("missing destination folder")?)?;
    let mut target = fs::File::create_new(to)?;
    std::io::copy(&mut fs::File::open(from)?, &mut target)?;
    target.flush()?;
    Ok(())
}

// Hash the complete tree, including relative names, so edited or missing sidecars are detected.
fn revision(root: &Path) -> Result<String> {
    let mut digest = Digest::new(&SHA256);
    for entry in walkdir::WalkDir::new(root)
        .follow_root_links(false)
        .sort_by_file_name()
    {
        let entry = entry?;
        if entry.file_type().is_dir() {
            continue;
        }
        ensure!(
            entry.file_type().is_file(),
            "expected a regular asset: {}",
            entry.path().display()
        );
        let rel = entry
            .path()
            .strip_prefix(root)?
            .to_str()
            .context("invalid asset name")?
            .replace('\\', "/");
        let data = fs::read(entry.path())?;
        for bytes in [rel.as_bytes(), &data] {
            digest.update(&(bytes.len() as u64).to_be_bytes());
            digest.update(bytes);
        }
    }
    Ok(hex::encode(digest.finish()))
}

fn collision_helpers(doc: &gltf::Document) -> Result<usize> {
    let mut roots: Vec<_> = doc
        .default_scene()
        .or_else(|| doc.scenes().next())
        .into_iter()
        .flat_map(|s| s.nodes())
        .collect();
    let mut visited = BTreeSet::new();
    let mut count = 0;
    while let Some(node) = roots.pop() {
        ensure!(visited.insert(node.index()), "repeated glTF scene node");
        if node.name().is_some_and(|s| s.starts_with("UCX_"))
            && let Some(mesh) = node.mesh()
        {
            let points: usize = mesh
                .primitives()
                .filter_map(|p| p.get(&gltf::Semantic::Positions))
                .map(|a| a.count())
                .sum();
            ensure!(points >= 4, "UCX_ hull needs at least four vertices");
            count += 1;
        }
        roots.extend(node.children());
    }
    Ok(count)
}

fn starter(mesh: &kardyn_render::assets::LoadedMesh, path: &str, hull: bool) -> Result<String> {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for vertex in mesh.sections.iter().flat_map(|s| &s.vertices) {
        for (i, p) in vertex.position.into_iter().enumerate() {
            ensure!(p.is_finite(), "non-finite vertex");
            min[i] = min[i].min(p);
            max[i] = max[i].max(p);
        }
    }
    let target: [f32; 3] = std::array::from_fn(|i| (min[i] + max[i]) * 0.5);
    let size = (0..3).map(|i| max[i] - min[i]).fold(0.0, f32::max);
    ensure!(size.is_finite() && size > 0., "no visible geometry");
    let [x, y, z] = target;
    let position = [x + size, y + 0.8 * size, z + 2.0 * size];
    ensure!(
        position.iter().all(|n| n.is_finite()),
        "invalid mesh bounds"
    );
    let mut text = format!(
        r#"{MARKER}{path} {hull}
[scene]
name = "imported"
mode = "3d"
default_ticks = 60

[camera]
position = {position:?}
target = {target:?}

[[entities]]
name = "imported"
[entities.transform]
position = [0.0, 0.0, 0.0]
[entities.render]
primitive = "mesh"
mesh = "{path}"
color = [1.0, 1.0, 1.0, 1.0]
"#
    );
    if hull {
        text.push_str(&format!(
            r#"[entities.body]
body_type = "static"
[entities.collider]
shape = "convex_hull"
mesh = "{path}"
"#
        ));
    }
    Ok(text)
}

// Only replace the string tokens owned by the importer. Keep comments, whitespace and user fields.
fn retarget(root: &Path, text: &str, new: &str, hull: bool) -> Result<String> {
    let (old, had_hull) = text
        .lines()
        .next()
        .and_then(|line| line.strip_prefix(MARKER))
        .and_then(|s| s.split_once(' '))
        .context("destination is not an imported scene")?;
    ensure!(
        had_hull.parse::<bool>()? == hull,
        "collision helpers changed, import to a new folder"
    );
    let hash = old.split('/').nth(1).context("invalid import marker")?;
    ensure!(
        hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && ["glb", "gltf"]
                .iter()
                .any(|ext| old == format!("assets/{hash}/model.{ext}")),
        "invalid import marker"
    );
    ensure!(
        revision(&root.join("assets").join(hash))? == hash,
        "local asset edits detected, import to a new folder"
    );
    let doc = toml_edit::Document::parse(text)?;
    let entities = doc
        .get("entities")
        .and_then(|e| e.as_array_of_tables())
        .context("missing entities")?;
    let entity = entities
        .iter()
        .find(|e| e.get("name").and_then(|n| n.as_str()) == Some("imported"))
        .context("imported entity renamed or removed")?;
    let mut spans = Vec::new();
    for field in ["render", "collider"] {
        if field == "collider" && !hull {
            continue;
        }
        let value = entity
            .get(field)
            .and_then(|t| t.get("mesh"))
            .context("imported mesh reference removed")?;
        ensure!(value.as_str() == Some(old), "edited {field} mesh reference");
        spans.push(value.span().context("missing mesh value span")?);
    }
    if old == new {
        return Ok(text.to_string());
    }
    spans.sort_by_key(|span| span.start);
    let mut updated = text.to_string();
    for span in spans.into_iter().rev() {
        updated.replace_range(span, &format!("\"{new}\""));
    }
    updated.replace_range(MARKER.len()..MARKER.len() + old.len(), new);
    Ok(updated)
}

pub(crate) fn run(source: &Path, out: &Path) -> Result<()> {
    let ext = source
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    ensure!(
        matches!(ext.as_str(), "gltf" | "glb"),
        "expected .gltf or .glb"
    );
    let source = source
        .canonicalize()
        .with_context(|| format!("missing source {}", source.display()))?;
    let base = source.parent().context("source has no parent")?;
    fs::create_dir_all(out)?;
    let out = out.canonicalize()?;
    let scene = out.join("scene.toml");
    let assets = out.join("assets");
    let original = if fs::read_dir(&out)?.next().is_some() {
        ensure!(
            scene.symlink_metadata().is_ok_and(|m| m.is_file())
                && assets.symlink_metadata().is_ok_and(|m| m.is_dir()),
            "destination must be empty or a prior import"
        );
        Some(fs::read_to_string(&scene)?)
    } else {
        None
    };
    let stage = tempfile::tempdir_in(&out)?;
    let files = stage.path().join("data");
    let name = format!("model.{ext}");
    let staged = files.join(&name);
    copy_file(&source, &staged)?;
    let doc = gltf::Gltf::open(&staged)?.document;
    let deps = dependencies(&doc)?;
    for rel in &deps {
        let path = base
            .join(rel)
            .canonicalize()
            .with_context(|| format!("missing glTF dependency: {}", rel.display()))?;
        ensure!(
            path.starts_with(base),
            "dependency outside source folder: {}",
            rel.display()
        );
        copy_file(&path, &files.join(rel))?;
    }
    let helpers = collision_helpers(&doc)?;
    let mesh = kardyn_render::assets::decode_gltf_file(&staged)?;
    let hash = revision(&files)?;
    let path = format!("assets/{hash}/{name}");
    let generated = starter(&mesh, &path, helpers > 0)?;
    let updated = match &original {
        Some(text) => retarget(&out, text, &path, helpers > 0)?,
        None => generated.clone(),
    };
    // Validate the generated collider against staged bytes without running project scripts.
    if helpers > 0 {
        let check = stage.path().join("check.toml");
        fs::write(&check, generated.replace(&path, &format!("data/{name}")))?;
        super::load_sim(&check, true, None)?;
    }
    let dest = assets.join(&hash);
    if dest.symlink_metadata().is_ok() {
        ensure!(
            revision(&dest)? == hash,
            "existing asset revision was modified"
        );
    } else {
        fs::create_dir_all(&assets)?;
        fs::rename(&files, &dest)?;
    }
    super::scene_write::publish(&scene, original.as_deref(), &updated)?;
    println!(
        "{}",
        serde_json::json!({"scene":"scene.toml","mesh":path,
        "generator":doc.as_json().asset.generator, "external_files":deps.len(),
        "images":doc.images().len(), "collision_helpers":helpers, "animations":mesh.animation_names(),
        "changed": original.as_deref()!=Some(&updated)})
    );
    Ok(())
}

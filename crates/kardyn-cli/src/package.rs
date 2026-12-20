//! Standalone deterministic scene bundler (`kardyn package`).

use crate::fingerprint;
use anyhow::{Context, Result, bail, ensure};
use kardyn_core::{ColliderShape, InputLog, PhysicsMode};
use kardyn_render::assets::gltf_external_dependencies;
use kardyn_runtime::Simulation;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct PackageOptions {
    pub scene: PathBuf,
    pub out_dir: PathBuf,
    pub replay: Option<PathBuf>,
    pub verify: bool,
    pub force: bool,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct BundleFileEntry {
    path: String,
    bytes: u64,
    sha256: String,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct BundleManifest {
    format: String,
    engine_version: String,
    project_id: Option<uuid::Uuid>,
    engine_source_sha256: String,
    packager_sha256: String,
    content_sha256: String,
    scene_name: String,
    mode: PhysicsMode,
    entry_scene: String,
    replay: Option<String>,
    verified: bool,
    file_count: usize,
    total_bytes: u64,
    files: Vec<BundleFileEntry>,
}

pub fn package_scene(opts: PackageOptions) -> Result<()> {
    let canonical_scene = std::fs::canonicalize(&opts.scene)
        .with_context(|| format!("scene file not found: {}", opts.scene.display()))?;
    let base_dir = canonical_scene
        .parent()
        .context("scene file has no parent directory")?
        .to_path_buf();

    if opts.out_dir.try_exists()? {
        ensure!(!opts.out_dir.is_symlink(), "output must not be a symlink");
        if !opts.out_dir.is_dir() {
            bail!(
                "output path '{}' exists and is not a directory",
                opts.out_dir.display()
            );
        }
        if base_dir.starts_with(opts.out_dir.canonicalize()?) {
            bail!(
                "--out directory '{}' cannot be the source scene directory or one of its ancestors",
                opts.out_dir.display()
            );
        }
        let non_empty = std::fs::read_dir(&opts.out_dir)?.next().is_some();
        if non_empty && !opts.force {
            bail!(
                "output directory '{}' is not empty (pass --force to overwrite)",
                opts.out_dir.display()
            );
        }
    }

    let replay_log = opts.replay.as_ref().map(InputLog::from_file).transpose()?;

    if opts.verify {
        let probe =
            Simulation::from_scene_file_with_options(&canonical_scene, true, replay_log.clone())?;
        let ticks = probe.default_ticks();
        drop(probe);
        let (_, _, report) =
            Simulation::verify_determinism(&canonical_scene, ticks, replay_log.clone(), true)?;
        if !report.deterministic {
            let diff = report.first_diff.unwrap();
            bail!(
                "packaging aborted: determinism check failed at tick {} on {}: {}",
                diff.tick,
                diff.field,
                diff.detail
            );
        }
    }

    let (mut staged, scene) = collect_dependencies(&canonical_scene, replay_log)?;
    // 6. Optional replay file (preserve relative path if under project root, else place at bundle root).
    let mut replay_entry: Option<String> = None;
    if let Some(rp) = &opts.replay {
        let canon_rp = std::fs::canonicalize(rp)
            .with_context(|| format!("missing replay file '{}'", rp.display()))?;
        let rel = match canon_rp.strip_prefix(&base_dir) {
            Ok(r) => r.to_path_buf(),
            Err(_) => PathBuf::from(
                canon_rp
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("replay.json"),
            ),
        };
        replay_entry = Some(rel.to_string_lossy().replace('\\', "/"));
        ensure!(
            !staged.contains_key(&rel),
            "replay conflicts with bundle file {}",
            rel.display()
        );
        staged.insert(rel, canon_rp);
    }

    let project_id = fingerprint::project(&base_dir)?;
    let packager_sha256 = fingerprint::hash_file(&std::env::current_exe()?)?;
    if opts.out_dir.try_exists()? {
        let out = opts.out_dir.canonicalize()?;
        ensure!(
            !staged.values().any(|source| source.starts_with(&out)),
            "output contains a source asset or replay"
        );
    }
    // Build on the destination filesystem. Keep the last good bundle available through all writes.
    let parent = opts
        .out_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let staging = tempfile::Builder::new()
        .prefix(".kardyn-package-")
        .tempdir_in(parent)?;
    let ready = staging.path().join("ready");
    fs::create_dir(&ready)?;

    let mut manifest_files = Vec::with_capacity(staged.len());
    let mut total_bytes: u64 = 0;

    for (rel, src) in &staged {
        let dst = ready.join(rel);
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let data =
            std::fs::read(src).with_context(|| format!("failed to read {}", src.display()))?;
        write_new(&dst, &data).with_context(|| format!("failed to write {}", dst.display()))?;
        let len = data.len() as u64;
        total_bytes += len;
        manifest_files.push(BundleFileEntry {
            path: rel.to_string_lossy().replace('\\', "/"),
            bytes: len,
            sha256: sha256_hex(&data),
        });
    }

    let entry_scene = canonical_scene
        .strip_prefix(&base_dir)
        .unwrap_or(Path::new("scene.toml"))
        .to_string_lossy()
        .replace('\\', "/");

    let mut manifest = BundleManifest {
        format: "kardyn-bundle-v2".into(),
        engine_version: kardyn_core::VERSION.into(),
        project_id,
        packager_sha256,
        engine_source_sha256: fingerprint::SOURCE.into(),
        content_sha256: String::new(),
        scene_name: scene.scene.name.clone(),
        mode: scene.scene.mode,
        entry_scene,
        replay: replay_entry,
        verified: opts.verify,
        file_count: manifest_files.len(),
        total_bytes,
        files: manifest_files,
    };

    manifest.files.sort_by(|a, b| a.path.cmp(&b.path));
    manifest.content_sha256 = content_hash(&manifest)?;
    let manifest_path = ready.join("kardyn-bundle.json");
    write_new(&manifest_path, &serde_json::to_vec_pretty(&manifest)?)
        .with_context(|| format!("failed to write {}", manifest_path.display()))?;

    publish_bundle(staging, &opts.out_dir, opts.force)?;
    println!(
        "Packaged {} ({} files, {} bytes, verified={}) to {}",
        manifest.scene_name,
        manifest.file_count,
        manifest.total_bytes,
        manifest.verified,
        opts.out_dir.display()
    );
    Ok(())
}

fn write_new(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    fs::File::create_new(path)?.write_all(data)
}

fn publish_bundle(staging: tempfile::TempDir, out: &Path, force: bool) -> Result<()> {
    let ready = staging.path().join("ready");
    let previous = staging.path().join("previous");
    let replace = out.try_exists()?;
    if replace {
        ensure!(
            out.symlink_metadata()?.is_dir(),
            "expected an output directory"
        );
        ensure!(
            force || fs::read_dir(out)?.next().is_none(),
            "output directory is no longer empty"
        );
        fs::rename(out, &previous).context("cannot move previous bundle")?;
    }
    if let Err(error) = fs::rename(ready, out) {
        if replace && let Err(restore) = fs::rename(&previous, out) {
            // Never let TempDir remove the only surviving copy on a failed restore.
            let saved = staging.keep().join("previous");
            bail!(
                "cannot publish bundle: {error}. Restore failed: {restore}. Previous bundle preserved at {}",
                saved.display()
            );
        }
        return Err(error).context("cannot publish bundle");
    }
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(ring::digest::digest(&ring::digest::SHA256, bytes))
}

fn content_hash(m: &BundleManifest) -> Result<String> {
    Ok(sha256_hex(&serde_json::to_vec(&(
        &m.entry_scene,
        &m.replay,
        &m.files,
    ))?))
}

pub fn verify_content(dir: &Path) -> Result<(String, String)> {
    let manifest = dir.join("kardyn-bundle.json");
    ensure!(
        manifest.symlink_metadata()?.is_file(),
        "expected manifest file"
    );
    let m: BundleManifest = serde_json::from_slice(&std::fs::read(&manifest)?)?;
    ensure!(m.format == "kardyn-bundle-v2", "expected a v2 bundle");
    let mut actual = Vec::new();
    let mut bytes = 0;
    // Walk the directory instead of opening untrusted manifest paths.
    for item in walkdir::WalkDir::new(dir).follow_root_links(false) {
        let item = item?;
        if item.file_type().is_dir() || item.path() == manifest {
            continue;
        }
        ensure!(
            item.file_type().is_file(),
            "unexpected symlink or special file"
        );
        let path = item
            .path()
            .strip_prefix(dir)?
            .to_str()
            .context("invalid bundle path")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let len = item.metadata()?.len();
        bytes += len;
        actual.push(BundleFileEntry {
            path,
            bytes: len,
            sha256: fingerprint::hash_file(item.path())?,
        });
    }
    actual.sort_by(|a, b| a.path.cmp(&b.path));
    ensure!(
        actual == m.files && bytes == m.total_bytes && actual.len() == m.file_count,
        "bundle file mismatch"
    );
    ensure!(
        actual.iter().any(|f| f.path == m.entry_scene)
            && m.replay
                .as_ref()
                .is_none_or(|p| actual.iter().any(|f| &f.path == p)),
        "invalid entry or replay"
    );
    ensure!(
        content_hash(&m)? == m.content_sha256,
        "content digest mismatch"
    );
    Ok((m.packager_sha256, m.engine_source_sha256))
}

/// Collect every runtime dependency under the entry scene project root.
pub(crate) fn collect_dependencies(
    canonical_scene: &Path,
    replay: Option<InputLog>,
) -> Result<(BTreeMap<PathBuf, PathBuf>, kardyn_core::Scene)> {
    let base_dir = canonical_scene.parent().context("scene has no parent")?;
    let sim = super::load_sim(canonical_scene, false, replay)?;
    let scene = sim.scene_clone();
    let script_snap = sim.script_snapshot();

    // Map project-relative destinations to canonical source paths.
    let mut staged: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    let add_under_root = |staged: &mut BTreeMap<PathBuf, PathBuf>, raw_path: &Path| -> Result<()> {
        let canon = std::fs::canonicalize(raw_path)
            .with_context(|| format!("missing referenced asset '{}'", raw_path.display()))?;
        ensure!(
            canon.is_file(),
            "expected a regular asset file: {}",
            raw_path.display()
        );
        let rel = canon.strip_prefix(base_dir).map_err(|_| {
            anyhow::anyhow!(
                "referenced asset '{}' escapes scene project root '{}'",
                canon.display(),
                base_dir.display()
            )
        })?;
        staged.insert(rel.to_path_buf(), canon);
        Ok(())
    };

    // 1..5. Recursively gather entry scene and any linked transition scenes declared in `scene.scenes`.
    let mut pending_scenes = vec![canonical_scene.to_path_buf()];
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
            .unwrap_or_else(|| base_dir.to_path_buf());
        let (cur_scene, cur_snap) = if canon_cur == canonical_scene {
            (scene.clone(), script_snap.clone())
        } else {
            Simulation::inspect_scene_for_packaging(&canon_cur)?
        };

        for linked in &cur_scene.scene.scenes {
            pending_scenes.push(cur_base.join(linked));
        }

        if let Some(font) = &cur_scene.scene.font {
            add_under_root(&mut staged, &cur_base.join(font))?;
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

    Ok((staged, scene))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_failure_restores_previous_bundle() {
        let root = tempfile::tempdir().unwrap();
        let out = root.path().join("out");
        fs::create_dir(&out).unwrap();
        fs::write(out.join("last-good"), "original").unwrap();
        let staging = tempfile::tempdir_in(root.path()).unwrap();
        // No ready directory, forcing the final rename to fail.
        assert!(publish_bundle(staging, &out, true).is_err());
        assert_eq!(
            fs::read_to_string(out.join("last-good")).unwrap(),
            "original"
        );
    }

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}

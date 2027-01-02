//! Standalone deterministic scene bundler (`kardyn package`).

use crate::fingerprint;
use crate::publication::{check_output, protect_sources, publish, staging_for, write_new};
use anyhow::{Context, Result, bail, ensure};
use kardyn_core::{InputLog, PhysicsMode};
use kardyn_runtime::Simulation;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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
    let canonical_scene = crate::project::entry_path(&opts.scene)?;
    check_output(&opts.out_dir, &canonical_scene, opts.force)?;
    let base_dir = canonical_scene
        .parent()
        .context("scene file has no parent directory")?
        .to_path_buf();

    let replay_log = opts.replay.as_ref().map(InputLog::from_file).transpose()?;

    let (mut staged, scene) =
        collect_dependencies(&canonical_scene, replay_log.clone(), Some(&opts.out_dir))?;
    if opts.verify {
        let (_, _, report) = Simulation::verify_determinism(
            &canonical_scene,
            scene.scene.default_ticks,
            replay_log,
            true,
        )?;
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

    // Optional replay file (preserve relative path if under project root, else place at bundle root).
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
    protect_sources(&opts.out_dir, staged.values())?;
    // Build on the destination filesystem. Keep the last good bundle available through all writes.
    let staging = staging_for(&opts.out_dir)?;
    let ready = staging.path().join("ready");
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

    publish(staging, &opts.out_dir, opts.force)?;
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
    output: Option<&Path>,
) -> Result<(BTreeMap<PathBuf, PathBuf>, kardyn_core::Scene)> {
    let graph = crate::project::Graph::discover(canonical_scene, output, true)?;
    collect_from_graph(graph, canonical_scene, replay)
}

pub(crate) fn collect_from_graph(
    mut graph: crate::project::Graph<'_>,
    canonical_scene: &Path,
    replay: Option<InputLog>,
) -> Result<(BTreeMap<PathBuf, PathBuf>, kardyn_core::Scene)> {
    let (scene, scripts) = graph
        .scenes
        .remove(canonical_scene)
        .context("missing entry scene")?;
    // Preserve the entry startup and replay checks with the inspected script generation.
    Simulation::from_scene_with_storage(
        scene.clone(),
        canonical_scene.parent().context("missing project root")?,
        kardyn_runtime::SimulationConfig {
            replay,
            script_snapshot: Some(scripts),
            ..Default::default()
        },
        kardyn_runtime::SaveStorage::Memory,
    )?;
    Ok((graph.into_sources(), scene))
}

#[cfg(test)]
mod tests {
    use super::*;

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

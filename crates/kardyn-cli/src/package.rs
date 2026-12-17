//! Standalone deterministic scene bundler (`kardyn package`).

use anyhow::{Context, Result, bail};
use kardyn_core::{ColliderShape, InputLog, PhysicsMode};
use kardyn_render::assets::gltf_external_dependencies;
use kardyn_runtime::Simulation;
use serde::Serialize;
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

#[derive(Debug, Serialize)]
struct BundleFileEntry {
    path: String,
    bytes: u64,
    sha256: String,
}

#[derive(Debug, Serialize)]
struct BundleManifest {
    format: &'static str,
    engine_version: &'static str,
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

    if opts.out_dir.exists() {
        if !opts.out_dir.is_dir() {
            bail!(
                "output path '{}' exists and is not a directory",
                opts.out_dir.display()
            );
        }
        if let Ok(canon_out) = std::fs::canonicalize(&opts.out_dir)
            && base_dir.starts_with(&canon_out)
        {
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

    let sim = Simulation::from_scene_file_with_options(&canonical_scene, false, replay_log)?;
    let scene = sim.scene_clone();
    let script_snap = sim.script_snapshot();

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

    // 1..5. Recursively gather entry scene and any linked transition scenes declared in `scene.scenes`.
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
            (scene.clone(), script_snap.clone())
        } else {
            Simulation::inspect_scene_for_packaging(&canon_cur)?
        };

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
                && let ColliderShape::ConvexHull { mesh: mesh_rel } = &collider.shape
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

        for clip in &cur_scene.audio {
            if let Some(audio_rel) = &clip.path {
                add_under_root(&mut staged, &cur_base.join(audio_rel))?;
            }
        }
    }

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
        staged.insert(rel, canon_rp);
    }

    // All pre-flight checks succeeded; now write the clean bundle directory.
    if opts.out_dir.exists() && opts.force {
        std::fs::remove_dir_all(&opts.out_dir).with_context(|| {
            format!(
                "failed to clean existing output directory {}",
                opts.out_dir.display()
            )
        })?;
    }
    std::fs::create_dir_all(&opts.out_dir)
        .with_context(|| format!("failed to create {}", opts.out_dir.display()))?;

    let mut manifest_files = Vec::with_capacity(staged.len());
    let mut total_bytes: u64 = 0;

    for (rel, src) in &staged {
        let dst = opts.out_dir.join(rel);
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let data =
            std::fs::read(src).with_context(|| format!("failed to read {}", src.display()))?;
        std::fs::write(&dst, &data)
            .with_context(|| format!("failed to write {}", dst.display()))?;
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

    let manifest = BundleManifest {
        format: "kardyn-bundle-v1",
        engine_version: kardyn_core::VERSION,
        scene_name: scene.scene.name.clone(),
        mode: scene.scene.mode,
        entry_scene,
        replay: replay_entry,
        verified: opts.verify,
        file_count: manifest_files.len(),
        total_bytes,
        files: manifest_files,
    };

    let manifest_path = opts.out_dir.join("kardyn-bundle.json");
    std::fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)
        .with_context(|| format!("failed to write {}", manifest_path.display()))?;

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

/// Pure-Rust SHA-256 (FIPS 180-4) hex digest for bundle integrity manifests.
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*chunk);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }

    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write;
        let _ = write!(&mut out, "{word:08x}");
    }
    out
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

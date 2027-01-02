//! Runtime texture (PNG) and 3D mesh (glTF/GLB) asset loader with skeletal animation,
//! PBR texture maps, strict accessor validation, and canonical path + mtime caching.

mod ik;
mod mixing;
mod root_motion;

use crate::RenderError;
use crate::mesh::{SkinnedVertex, Vertex, fallback_tangent};
use glam::{Mat3, Mat4, Quat, Vec2, Vec3, Vec4};
use kardyn_core::{AlphaMode, AnimationState};
use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

/// Decoded RGBA8 image stored in CPU memory.
#[derive(Debug, Clone)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// One material-homogeneous triangle section inside an evaluated glTF asset.
#[derive(Debug, Clone)]
pub struct MeshSection {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub embedded_texture: Option<Arc<RgbaImage>>,
    pub embedded_normal_texture: Option<Arc<RgbaImage>>,
    pub embedded_mr_texture: Option<Arc<RgbaImage>>,
    pub embedded_emissive_texture: Option<Arc<RgbaImage>>,
    pub normal_scale: f32,
    pub emissive_factor: [f32; 3],
    pub alpha_mode: AlphaMode,
    pub alpha_cutoff: f32,
    pub double_sided: bool,
}

/// Bind-pose skinned section cached once in GPU buffers and deformed per frame via joint matrices.
#[derive(Debug, Clone)]
pub struct SkinnedMeshSection {
    pub vertices: Vec<SkinnedVertex>,
    pub indices: Vec<u32>,
    pub skin_idx: usize,
    pub embedded_texture: Option<Arc<RgbaImage>>,
    pub embedded_normal_texture: Option<Arc<RgbaImage>>,
    pub embedded_mr_texture: Option<Arc<RgbaImage>>,
    pub embedded_emissive_texture: Option<Arc<RgbaImage>>,
    pub normal_scale: f32,
    pub emissive_factor: [f32; 3],
    pub alpha_mode: AlphaMode,
    pub alpha_cutoff: f32,
    pub double_sided: bool,
}

#[derive(Debug, Clone)]
struct RawPrimitive {
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
    tangents: Vec<Vec4>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
    joints: Option<Vec<[u16; 4]>>,
    weights: Option<Vec<[f32; 4]>>,
    base_color: [f32; 4],
    material: [f32; 2],
    embedded_texture: Option<Arc<RgbaImage>>,
    embedded_normal_texture: Option<Arc<RgbaImage>>,
    embedded_mr_texture: Option<Arc<RgbaImage>>,
    embedded_emissive_texture: Option<Arc<RgbaImage>>,
    normal_scale: f32,
    emissive_factor: [f32; 3],
    alpha_mode: AlphaMode,
    alpha_cutoff: f32,
    double_sided: bool,
}

#[derive(Debug, Clone)]
struct GltfNodeData {
    name: Option<String>,
    rest_translation: Vec3,
    rest_rotation: Quat,
    rest_scale: Vec3,
    rest_local: Mat4,
    children: Vec<usize>,
    mesh: Option<usize>,
    skin: Option<usize>,
}

#[derive(Debug, Clone)]
struct GltfSkin {
    joints: Vec<usize>,
    inverse_bind_matrices: Vec<Mat4>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnimInterpolation {
    Step,
    Linear,
    CubicSpline,
}

#[derive(Debug, Clone)]
enum AnimChannelOutput {
    Translation(Vec<Vec3>),
    Rotation(Vec<Vec4>),
    Scale(Vec<Vec3>),
}

#[derive(Debug, Clone)]
struct GltfAnimChannel {
    node_idx: usize,
    interpolation: AnimInterpolation,
    times: Vec<f32>,
    output: AnimChannelOutput,
}

#[derive(Debug, Clone)]
struct GltfAnimation {
    name: Option<String>,
    duration: f32,
    channels: Vec<GltfAnimChannel>,
}

#[derive(Debug, Clone)]
struct MeshInstance {
    node_idx: usize,
    mesh_idx: usize,
    skin_idx: Option<usize>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct RigidNodeDraw {
    pub(crate) node_idx: usize,
    pub(crate) section_idx: usize,
}

/// Decoded glTF/GLB asset preserving scene hierarchy, skins, animations, and PBR materials.
#[derive(Debug, Clone)]
pub struct LoadedMesh {
    /// Pre-evaluated bind/rest-pose sections used directly for static un-animated draws.
    pub sections: Vec<MeshSection>,
    pub(crate) reduced: Vec<Option<MeshSection>>,
    /// Rest-pose bounds per rigid section, in mesh coordinates.
    pub(crate) bounds: Vec<(Vec3, f32)>,
    /// Rest-pose axis-aligned bounds `(center, half_extents)` per rigid section.
    pub(crate) aabbs: Vec<(Vec3, Vec3)>,
    /// Bind-pose skinned sections used directly by the GPU skinning pipeline when all instances are skinned.
    pub skinned_sections: Vec<SkinnedMeshSection>,
    /// Per-joint bind-space AABBs `(joint_idx, center, half_extents)` for conservative animated culling.
    /// `None` if a section has negative weights and cannot use convex-hull bounds.
    pub(crate) skinned_joint_bounds: Vec<Option<Vec<(usize, Vec3, Vec3)>>>,
    /// Local-space sections for rigid hierarchical animated glTFs (zero skins, animated node TRS).
    pub(crate) rigid_node_sections: Vec<MeshSection>,
    /// Local-space bounding spheres matching `rigid_node_sections`.
    pub(crate) rigid_node_bounds: Vec<(Vec3, f32)>,
    /// Local-space axis-aligned bounds `(center, half_extents)` matching `rigid_node_sections`.
    pub(crate) rigid_node_aabbs: Vec<(Vec3, Vec3)>,
    /// Node-to-section draws evaluated via GPU instancing when animating rigid hierarchies.
    pub(crate) rigid_node_draws: Vec<RigidNodeDraw>,
    nodes: Vec<GltfNodeData>,
    root_nodes: Vec<usize>,
    instances: Vec<MeshInstance>,
    raw_meshes: Vec<Vec<RawPrimitive>>,
    skins: Vec<GltfSkin>,
    animations: Vec<GltfAnimation>,
}

impl LoadedMesh {
    /// Resolve a unique named clip for playback and completion rules.
    pub fn animation_duration(&self, name: &str) -> Option<f32> {
        let mut matches = self
            .animations
            .iter()
            .filter(|clip| clip.name.as_deref() == Some(name));
        let clip = matches.next()?;
        (matches.next().is_none() && !clip.channels.is_empty()).then_some(clip.duration)
    }

    /// List animation clip names discovered inside this glTF/GLB asset.
    pub fn animation_names(&self) -> Vec<String> {
        self.animations
            .iter()
            .enumerate()
            .map(|(i, a)| a.name.clone().unwrap_or_else(|| format!("clip_{i}")))
            .collect()
    }

    /// Returns true when this asset can use the retained static GPU mesh cache (no active animation).
    pub fn is_static(&self, anim: Option<&AnimationState>) -> bool {
        self.instances.is_empty()
            || anim.is_none_or(|a| self.animations.is_empty() && a.ik.is_empty())
    }

    fn compute_pose_world_matrices(&self, anim: Option<&AnimationState>) -> Vec<Mat4> {
        let locals = self.compute_pose_local_matrices(anim);
        let mut worlds = compute_world_matrices(&self.nodes, &self.root_nodes, &locals);
        if let Some(anim) = anim {
            self.apply_ik(&mut worlds, &anim.ik);
        }
        worlds
    }

    fn compute_pose_local_matrices(&self, anim: Option<&AnimationState>) -> Vec<Mat4> {
        let Some(state) = anim else {
            let local_mats: Vec<Mat4> = self.nodes.iter().map(|n| n.rest_local).collect();
            return local_mats;
        };
        if self.animations.is_empty() {
            let local_mats: Vec<Mat4> = self.nodes.iter().map(|n| n.rest_local).collect();
            return local_mats;
        }
        let clip = match &state.clip {
            Some(name) => self
                .animations
                .iter()
                .find(|a| a.name.as_deref() == Some(name.as_str())),
            None => self.animations.first(),
        };
        let Some(clip) = clip else {
            let local_mats: Vec<Mat4> = self.nodes.iter().map(|n| n.rest_local).collect();
            return local_mats;
        };

        let (mut translations, mut rotations, mut scales, mut modified) = self
            .mixed_pose(state, clip)
            .unwrap_or_else(|| self.sample_clip(clip, state.time, state.looping));

        // Smooth crossfade blending from previous_clip -> clip when blend_duration > 0.
        if state.previous_state.is_none()
            && state.blend_duration > 1e-6
            && state.blend_elapsed < state.blend_duration
            && let Some(prev_name) = &state.previous_clip
            && let Some(prev_clip) = self
                .animations
                .iter()
                .find(|a| a.name.as_deref() == Some(prev_name.as_str()))
        {
            let raw_alpha = (state.blend_elapsed / state.blend_duration).clamp(0.0, 1.0);
            let alpha = raw_alpha * raw_alpha * (3.0 - 2.0 * raw_alpha);
            let (pt, pr, ps, pmod) =
                self.sample_clip(prev_clip, state.previous_time, state.previous_looping);
            for i in 0..self.nodes.len() {
                if pmod[i] || modified[i] {
                    translations[i] = pt[i].lerp(translations[i], alpha);
                    rotations[i] = pr[i].slerp(rotations[i], alpha);
                    scales[i] = ps[i].lerp(scales[i], alpha);
                    modified[i] = true;
                }
            }
        }

        let mut local_mats = Vec::with_capacity(self.nodes.len());
        for i in 0..self.nodes.len() {
            if modified[i] {
                local_mats.push(Mat4::from_scale_rotation_translation(
                    scales[i],
                    rotations[i],
                    translations[i],
                ));
            } else {
                local_mats.push(self.nodes[i].rest_local);
            }
        }
        if state.blend_duration > 1e-6
            && state.blend_elapsed < state.blend_duration
            && let Some(previous) = &state.previous_state
        {
            let outgoing = self.compute_pose_local_matrices(Some(previous));
            let t = (state.blend_elapsed / state.blend_duration).clamp(0.0, 1.0);
            let t = t * t * (3.0 - 2.0 * t);
            for (local, prev) in local_mats.iter_mut().zip(outgoing) {
                let (s, r, p) = local.to_scale_rotation_translation();
                let (ps, pr, pp) = prev.to_scale_rotation_translation();
                *local = Mat4::from_scale_rotation_translation(
                    ps.lerp(s, t),
                    pr.slerp(r, t),
                    pp.lerp(p, t),
                );
            }
        }
        self.strip_root_motion(state, &mut local_mats);
        local_mats
    }

    /// Evaluate the local-to-asset transform `(translation, rotation, scale)` of a named glTF node/bone
    /// for attaching child entities as skeletal sockets.
    pub fn evaluate_node_transform(
        &self,
        bone_name: &str,
        anim: Option<&AnimationState>,
    ) -> Option<(Vec3, Quat, Vec3)> {
        let idx = self
            .nodes
            .iter()
            .position(|n| n.name.as_deref() == Some(bone_name))?;
        let world_mats = self.compute_pose_world_matrices(anim);
        let m = *world_mats.get(idx)?;
        let (scale, rotation, translation) = m.to_scale_rotation_translation();
        if !translation.is_finite() || !rotation.is_finite() || !scale.is_finite() {
            return None;
        }
        Some((translation, rotation.normalize(), scale))
    }

    /// Returns true when this asset is purely skinned and eligible for GPU joint-matrix skinning.
    pub fn supports_gpu_skinning(&self) -> bool {
        !self.skinned_sections.is_empty()
            && self.instances.iter().all(|inst| inst.skin_idx.is_some())
    }

    /// Returns true when this asset is an unskinned hierarchical animated glTF eligible for
    /// per-node GPU instancing without CPU vertex re-transformation.
    pub fn supports_gpu_rigid_hierarchy(&self) -> bool {
        !self.rigid_node_sections.is_empty() && !self.rigid_node_draws.is_empty()
    }

    pub(crate) fn compute_pose_world_matrices_for_render(
        &self,
        anim: Option<&AnimationState>,
    ) -> Vec<Mat4> {
        self.compute_pose_world_matrices(anim)
    }

    /// Compute per-skin joint matrices (`world_joint * inverse_bind_matrix`) for GPU skinning.
    pub fn compute_skin_matrices(&self, anim: Option<&AnimationState>) -> Vec<Vec<[[f32; 4]; 4]>> {
        let world_mats = self.compute_pose_world_matrices(anim);
        self.skins
            .iter()
            .map(|skin| {
                skin.joints
                    .iter()
                    .enumerate()
                    .map(|(j_idx, &joint_node)| {
                        let jw = world_mats
                            .get(joint_node)
                            .copied()
                            .unwrap_or(Mat4::IDENTITY);
                        let ibm = skin
                            .inverse_bind_matrices
                            .get(j_idx)
                            .copied()
                            .unwrap_or(Mat4::IDENTITY);
                        (jw * ibm).to_cols_array_2d()
                    })
                    .collect()
            })
            .collect()
    }

    /// Evaluate mesh sections for an optional [`AnimationState`].
    /// Static assets or missing clips return the cached rest-pose sections without reallocating.
    pub fn evaluate(&self, anim: Option<&AnimationState>) -> Cow<'_, [MeshSection]> {
        if self.is_static(anim) {
            return Cow::Borrowed(&self.sections);
        }
        let world_mats = self.compute_pose_world_matrices(anim);
        let evaluated =
            evaluate_instances(&self.instances, &self.raw_meshes, &self.skins, &world_mats);
        Cow::Owned(evaluated)
    }
}

/// Stable asset fingerprint combining canonical path and modification timestamps
/// (including external glTF buffer/image URIs).
pub type AssetStamp = (PathBuf, u64);

/// In-memory cache of loaded textures and glTF meshes keyed by canonical path.
/// Updated files replace their previous cached generation in place.
#[derive(Debug, Default)]
pub struct AssetCache {
    pub(crate) lod: super::lod::History,
    preloaded: HashMap<String, u64>,
    canonical_paths: HashMap<PathBuf, PathBuf>,
    bc7: HashMap<PathBuf, (u64, Arc<super::compressed::Bc7>)>,
    textures: HashMap<PathBuf, (u64, Arc<RgbaImage>)>,
    meshes: HashMap<PathBuf, (u64, Vec<PathBuf>, Arc<LoadedMesh>)>,
}

impl AssetCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn needs_preload(&mut self, key: &str, stamp: u64) -> bool {
        if self.preloaded.get(key) == Some(&stamp) {
            return false;
        }
        self.preloaded.insert(key.to_owned(), stamp);
        true
    }

    pub(crate) fn load_material(
        &mut self,
        path: &Path,
    ) -> Result<(AssetStamp, super::MaterialImage), RenderError> {
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ktx2"))
        {
            let (stamp, img) = self.load_png(path)?;
            return Ok((stamp, super::MaterialImage::Rgba(img)));
        }
        if let Some(canonical) = self.canonical_paths.get(path)
            && let Some((cached, img)) = self.bc7.get(canonical)
            && *cached == mtime_fingerprint(&[path])
        {
            return Ok((
                (canonical.clone(), *cached),
                super::MaterialImage::Bc7(img.clone()),
            ));
        }
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let stamp = mtime_fingerprint(&[&canonical]);
        if let Some((cached, img)) = self.bc7.get(&canonical)
            && *cached == stamp
        {
            self.canonical_paths
                .insert(path.to_path_buf(), canonical.clone());
            return Ok(((canonical, stamp), super::MaterialImage::Bc7(img.clone())));
        }
        let bytes = std::fs::read(&canonical).map_err(|source| RenderError::AssetIo {
            path: canonical.display().to_string(),
            source,
        })?;
        let img = Arc::new(
            super::compressed::Bc7::parse(&bytes)
                .map_err(|e| RenderError::AssetDecode(format!("{}: {e}", canonical.display())))?,
        );
        self.canonical_paths
            .insert(path.to_path_buf(), canonical.clone());
        self.bc7.insert(canonical.clone(), (stamp, img.clone()));
        Ok(((canonical, stamp), super::MaterialImage::Bc7(img)))
    }

    pub fn load_png(&mut self, path: &Path) -> Result<(AssetStamp, Arc<RgbaImage>), RenderError> {
        if let Some(canonical) = self.canonical_paths.get(path)
            && let Some((cached_stamp, cached_img)) = self.textures.get(canonical)
            && *cached_stamp == mtime_fingerprint(&[path])
        {
            return Ok(((canonical.clone(), *cached_stamp), cached_img.clone()));
        }
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let stamp = mtime_fingerprint(&[canonical.as_path()]);
        if let Some((cached_stamp, cached_img)) = self.textures.get(&canonical)
            && *cached_stamp == stamp
        {
            self.canonical_paths
                .insert(path.to_path_buf(), canonical.clone());
            return Ok(((canonical, stamp), cached_img.clone()));
        }
        let img = Arc::new(decode_png_file(&canonical)?);
        self.canonical_paths
            .insert(path.to_path_buf(), canonical.clone());
        self.textures
            .insert(canonical.clone(), (stamp, img.clone()));
        Ok(((canonical, stamp), img))
    }

    pub fn load_gltf(&mut self, path: &Path) -> Result<(AssetStamp, Arc<LoadedMesh>), RenderError> {
        if let Some(canonical) = self.canonical_paths.get(path)
            && let Some((cached_stamp, deps, cached_mesh)) = self.meshes.get(canonical)
        {
            let cur_stamp = if deps.is_empty() {
                mtime_fingerprint(&[path])
            } else {
                let mut dep_refs: Vec<&Path> = Vec::with_capacity(deps.len() + 1);
                dep_refs.push(path);
                for d in deps {
                    dep_refs.push(d.as_path());
                }
                mtime_fingerprint(&dep_refs)
            };
            if *cached_stamp == cur_stamp {
                return Ok(((canonical.clone(), cur_stamp), cached_mesh.clone()));
            }
        }
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some((cached_stamp, deps, cached_mesh)) = self.meshes.get(&canonical) {
            let cur_stamp = if deps.is_empty() {
                mtime_fingerprint(&[canonical.as_path()])
            } else {
                let mut dep_refs: Vec<&Path> = Vec::with_capacity(deps.len() + 1);
                dep_refs.push(canonical.as_path());
                for d in deps {
                    dep_refs.push(d.as_path());
                }
                mtime_fingerprint(&dep_refs)
            };
            if *cached_stamp == cur_stamp {
                self.canonical_paths
                    .insert(path.to_path_buf(), canonical.clone());
                return Ok(((canonical, cur_stamp), cached_mesh.clone()));
            }
        }
        let (mesh, deps) = decode_gltf_file_with_deps(&canonical)?;
        let stamp = if deps.is_empty() {
            mtime_fingerprint(&[canonical.as_path()])
        } else {
            let mut dep_refs: Vec<&Path> = Vec::with_capacity(deps.len() + 1);
            dep_refs.push(canonical.as_path());
            for d in &deps {
                dep_refs.push(d.as_path());
            }
            mtime_fingerprint(&dep_refs)
        };
        let mesh = Arc::new(mesh);
        self.canonical_paths
            .insert(path.to_path_buf(), canonical.clone());
        self.meshes
            .insert(canonical.clone(), (stamp, deps, mesh.clone()));
        Ok(((canonical, stamp), mesh))
    }

    pub(crate) fn get_cached_material(
        &self,
        canonical: &Path,
    ) -> Option<(u64, super::MaterialImage)> {
        if canonical
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ktx2"))
        {
            self.bc7
                .get(canonical)
                .map(|(stamp, img)| (*stamp, super::MaterialImage::Bc7(img.clone())))
        } else {
            self.textures
                .get(canonical)
                .map(|(stamp, img)| (*stamp, super::MaterialImage::Rgba(img.clone())))
        }
    }

    pub(crate) fn get_cached_png(&self, canonical: &Path) -> Option<(u64, Arc<RgbaImage>)> {
        self.textures
            .get(canonical)
            .map(|(stamp, img)| (*stamp, img.clone()))
    }

    pub(crate) fn get_cached_mesh(
        &self,
        canonical: &Path,
    ) -> Option<(u64, &[PathBuf], Arc<LoadedMesh>)> {
        self.meshes
            .get(canonical)
            .map(|(stamp, deps, mesh)| (*stamp, deps.as_slice(), mesh.clone()))
    }

    pub(crate) fn insert_png(&mut self, canonical: PathBuf, stamp: u64, img: Arc<RgbaImage>) {
        self.textures.insert(canonical, (stamp, img));
    }

    pub(crate) fn insert_bc7(
        &mut self,
        canonical: PathBuf,
        stamp: u64,
        img: Arc<super::compressed::Bc7>,
    ) {
        self.bc7.insert(canonical, (stamp, img));
    }

    pub(crate) fn insert_mesh(
        &mut self,
        canonical: PathBuf,
        stamp: u64,
        deps: Vec<PathBuf>,
        mesh: Arc<LoadedMesh>,
    ) {
        self.meshes.insert(canonical, (stamp, deps, mesh));
    }

    pub(crate) fn remove_texture(&mut self, canonical: &Path) -> bool {
        self.canonical_paths.retain(|_, v| v != canonical);
        self.textures.remove(canonical).is_some() | self.bc7.remove(canonical).is_some()
    }

    pub(crate) fn remove_mesh(&mut self, canonical: &Path) -> bool {
        self.canonical_paths.retain(|_, v| v != canonical);
        let key_str = canonical.display().to_string();
        self.preloaded.remove(&key_str);
        self.meshes.remove(canonical).is_some()
    }

    pub(crate) fn clear_assets(&mut self) {
        self.canonical_paths.clear();
        self.textures.clear();
        self.bc7.clear();
        self.meshes.clear();
        self.preloaded.clear();
    }

    pub(crate) fn cached_counts(&self) -> (usize, usize) {
        (self.textures.len() + self.bc7.len(), self.meshes.len())
    }

    pub(crate) fn cached_texture_entries(&self) -> Vec<(PathBuf, u64)> {
        self.textures
            .iter()
            .map(|(p, (s, _))| (p.clone(), *s))
            .chain(self.bc7.iter().map(|(p, (s, _))| (p.clone(), *s)))
            .collect()
    }

    pub(crate) fn cached_mesh_entries(&self) -> Vec<(PathBuf, u64, Vec<PathBuf>)> {
        self.meshes
            .iter()
            .map(|(p, (s, deps, _))| (p.clone(), *s, deps.clone()))
            .collect()
    }
}

pub(crate) fn mtime_fingerprint(paths: &[&Path]) -> u64 {
    // FNV-1a 64-bit hash over each file's modified nanosecond timestamp + byte length.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for path in paths {
        let (nanos, len) = std::fs::metadata(path)
            .ok()
            .map(|m| {
                let n = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                (n, m.len())
            })
            .unwrap_or((0, 0));
        for b in nanos.to_le_bytes() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        for b in len.to_le_bytes() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

pub fn decode_png_file(path: &Path) -> Result<RgbaImage, RenderError> {
    let file = File::open(path).map_err(|source| RenderError::AssetIo {
        path: path.display().to_string(),
        source,
    })?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let mut reader = decoder
        .read_info()
        .map_err(|e| RenderError::AssetDecode(format!("{}: {e}", path.display())))?;
    let mut buf = vec![0u8; reader.output_buffer_size().unwrap_or(0)];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| RenderError::AssetDecode(format!("{}: {e}", path.display())))?;
    buf.truncate(info.buffer_size());

    let pixels = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for rgb in buf.as_chunks::<3>().0 {
                out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for ga in buf.as_chunks::<2>().0 {
                out.extend_from_slice(&[ga[0], ga[0], ga[0], ga[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for &g in &buf {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        other => {
            return Err(RenderError::AssetDecode(format!(
                "{}: unsupported PNG color type {other:?}",
                path.display()
            )));
        }
    };

    Ok(RgbaImage {
        width: info.width,
        height: info.height,
        pixels,
    })
}

/// Return percent-decoded relative external dependency paths (`.bin` buffers and external images)
/// referenced by a glTF/GLB file, useful for dependency tracking and bundling.
pub fn gltf_external_dependencies(path: &Path) -> Result<Vec<PathBuf>, RenderError> {
    let doc = gltf::Gltf::open(path)
        .map_err(|e| RenderError::AssetDecode(format!("{}: {e}", path.display())))?
        .document;
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut deps = Vec::new();
    for buf in doc.buffers() {
        if let gltf::buffer::Source::Uri(uri) = buf.source()
            && !uri.starts_with("data:")
        {
            deps.push(base_dir.join(percent_decode_uri(uri)));
        }
    }
    for img in doc.images() {
        if let gltf::image::Source::Uri { uri, .. } = img.source()
            && !uri.starts_with("data:")
        {
            deps.push(base_dir.join(percent_decode_uri(uri)));
        }
    }
    Ok(deps)
}

pub fn decode_gltf_file(path: &Path) -> Result<LoadedMesh, RenderError> {
    decode_gltf_file_with_deps(path).map(|(m, _)| m)
}

pub(crate) fn decode_gltf_file_with_deps(
    path: &Path,
) -> Result<(LoadedMesh, Vec<PathBuf>), RenderError> {
    let (doc, buffers, images) = gltf::import(path)
        .map_err(|e| RenderError::AssetDecode(format!("{}: {e}", path.display())))?;

    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut external_deps = Vec::new();
    for buf in doc.buffers() {
        if let gltf::buffer::Source::Uri(uri) = buf.source()
            && !uri.starts_with("data:")
        {
            let decoded = percent_decode_uri(uri);
            let p = base_dir.join(decoded);
            external_deps.push(std::fs::canonicalize(&p).unwrap_or(p));
        }
    }
    for img in doc.images() {
        if let gltf::image::Source::Uri { uri, .. } = img.source()
            && !uri.starts_with("data:")
        {
            let decoded = percent_decode_uri(uri);
            let p = base_dir.join(decoded);
            external_deps.push(std::fs::canonicalize(&p).unwrap_or(p));
        }
    }

    let label = path.display().to_string();
    let mut decoded_images = Vec::with_capacity(images.len());
    for img in &images {
        decoded_images.push(Arc::new(gltf_image_to_rgba(img, &label)?));
    }

    // Parse nodes.
    let mut nodes = Vec::new();
    for node in doc.nodes() {
        let (t, r, s) = node.transform().decomposed();
        let rest_local = Mat4::from_cols_array_2d(&node.transform().matrix());
        let rot = safe_quat(r);
        nodes.push(GltfNodeData {
            name: node.name().map(str::to_string),
            rest_translation: Vec3::from_array(t),
            rest_rotation: rot,
            rest_scale: Vec3::from_array(s),
            rest_local,
            children: node.children().map(|c| c.index()).collect(),
            mesh: node.mesh().map(|m| m.index()),
            skin: node.skin().map(|sk| sk.index()),
        });
    }

    // Parse skins with strict accessor validation.
    let mut skins = Vec::new();
    for skin in doc.skins() {
        let joints: Vec<usize> = skin.joints().map(|j| j.index()).collect();
        if joints.is_empty() {
            return Err(RenderError::AssetDecode(format!(
                "{label}: glTF skin {} has no joints",
                skin.index()
            )));
        }
        for &j_node in &joints {
            if j_node >= nodes.len() {
                return Err(RenderError::AssetDecode(format!(
                    "{label}: glTF skin {} joint node {j_node} out of bounds",
                    skin.index()
                )));
            }
        }
        let inverse_bind_matrices = if let Some(ibm_acc) = skin.inverse_bind_matrices() {
            let count = validate_gltf_accessor(
                &ibm_acc,
                &buffers,
                &label,
                "inverseBindMatrices",
                gltf::accessor::Dimensions::Mat4,
                &[gltf::accessor::DataType::F32],
            )?;
            if count != joints.len() {
                return Err(RenderError::AssetDecode(format!(
                    "{label}: glTF skin {} inverseBindMatrices count ({count}) does not match joint count ({})",
                    skin.index(),
                    joints.len()
                )));
            }
            let reader = skin.reader(|buf| buffers.get(buf.index()).map(|d| d.0.as_slice()));
            let mats: Vec<Mat4> = reader
                .read_inverse_bind_matrices()
                .ok_or_else(|| {
                    RenderError::AssetDecode(format!(
                        "{label}: failed to read skin {} inverseBindMatrices",
                        skin.index()
                    ))
                })?
                .map(|m| Mat4::from_cols_array_2d(&m))
                .collect();
            for m in &mats {
                if !m.is_finite() {
                    return Err(RenderError::AssetDecode(format!(
                        "{label}: glTF skin {} contains non-finite inverseBindMatrix",
                        skin.index()
                    )));
                }
            }
            mats
        } else {
            vec![Mat4::IDENTITY; joints.len()]
        };
        skins.push(GltfSkin {
            joints,
            inverse_bind_matrices,
        });
    }

    // Parse raw meshes (prim geometry in mesh bind space).
    let mut raw_meshes = Vec::new();
    for mesh in doc.meshes() {
        raw_meshes.push(decode_gltf_mesh(&mesh, &buffers, &decoded_images, &label)?);
    }

    // Parse animations with strict accessor and timestamp validation.
    let mut animations = Vec::new();
    for anim in doc.animations() {
        let mut channels = Vec::new();
        let mut duration: f32 = 0.0;
        for ch in anim.channels() {
            let prop = ch.target().property();
            if prop == gltf::animation::Property::MorphTargetWeights {
                continue;
            }
            let node_idx = ch.target().node().index();
            if node_idx >= nodes.len() {
                return Err(RenderError::AssetDecode(format!(
                    "{label}: glTF animation channel target node {node_idx} out of bounds"
                )));
            }
            let sampler = ch.sampler();
            let interpolation = match sampler.interpolation() {
                gltf::animation::Interpolation::Step => AnimInterpolation::Step,
                gltf::animation::Interpolation::Linear => AnimInterpolation::Linear,
                gltf::animation::Interpolation::CubicSpline => AnimInterpolation::CubicSpline,
            };
            let in_acc = sampler.input();
            let in_count = validate_gltf_accessor(
                &in_acc,
                &buffers,
                &label,
                "animation.input",
                gltf::accessor::Dimensions::Scalar,
                &[gltf::accessor::DataType::F32],
            )?;
            let out_acc = sampler.output();
            let expected_out = match interpolation {
                AnimInterpolation::CubicSpline => in_count * 3,
                AnimInterpolation::Step | AnimInterpolation::Linear => in_count,
            };
            let out_count = match prop {
                gltf::animation::Property::Translation | gltf::animation::Property::Scale => {
                    validate_gltf_accessor(
                        &out_acc,
                        &buffers,
                        &label,
                        "animation.output",
                        gltf::accessor::Dimensions::Vec3,
                        &[gltf::accessor::DataType::F32],
                    )?
                }
                gltf::animation::Property::Rotation => validate_gltf_accessor(
                    &out_acc,
                    &buffers,
                    &label,
                    "animation.output",
                    gltf::accessor::Dimensions::Vec4,
                    &[
                        gltf::accessor::DataType::F32,
                        gltf::accessor::DataType::I8,
                        gltf::accessor::DataType::U8,
                        gltf::accessor::DataType::I16,
                        gltf::accessor::DataType::U16,
                    ],
                )?,
                gltf::animation::Property::MorphTargetWeights => continue,
            };
            if out_count != expected_out {
                return Err(RenderError::AssetDecode(format!(
                    "{label}: glTF animation output count ({out_count}) does not match expected count ({expected_out})"
                )));
            }

            let reader = ch.reader(|buf| buffers.get(buf.index()).map(|d| d.0.as_slice()));
            let times: Vec<f32> = reader
                .read_inputs()
                .ok_or_else(|| {
                    RenderError::AssetDecode(format!("{label}: failed to read animation inputs"))
                })?
                .collect();
            for (i, &t) in times.iter().enumerate() {
                if !t.is_finite() || t < 0.0 {
                    return Err(RenderError::AssetDecode(format!(
                        "{label}: glTF animation timestamp {t} must be finite and >= 0"
                    )));
                }
                if i > 0 && t < times[i - 1] {
                    return Err(RenderError::AssetDecode(format!(
                        "{label}: glTF animation timestamps must be non-decreasing"
                    )));
                }
            }
            if let Some(&last_t) = times.last() {
                duration = duration.max(last_t);
            }

            let outputs = reader.read_outputs().ok_or_else(|| {
                RenderError::AssetDecode(format!("{label}: failed to read animation outputs"))
            })?;
            let output = match outputs {
                gltf::animation::util::ReadOutputs::Translations(it) => {
                    let v: Vec<Vec3> = it.map(Vec3::from_array).collect();
                    if !v.iter().all(|p| p.is_finite()) {
                        return Err(RenderError::AssetDecode(format!(
                            "{label}: glTF animation contains non-finite translation"
                        )));
                    }
                    AnimChannelOutput::Translation(v)
                }
                gltf::animation::util::ReadOutputs::Scales(it) => {
                    let v: Vec<Vec3> = it.map(Vec3::from_array).collect();
                    if !v.iter().all(|p| p.is_finite()) {
                        return Err(RenderError::AssetDecode(format!(
                            "{label}: glTF animation contains non-finite scale"
                        )));
                    }
                    AnimChannelOutput::Scale(v)
                }
                gltf::animation::util::ReadOutputs::Rotations(rot) => {
                    let v: Vec<Vec4> = rot.into_f32().map(Vec4::from_array).collect();
                    if !v.iter().all(|q| q.is_finite()) {
                        return Err(RenderError::AssetDecode(format!(
                            "{label}: glTF animation contains non-finite rotation"
                        )));
                    }
                    AnimChannelOutput::Rotation(v)
                }
                gltf::animation::util::ReadOutputs::MorphTargetWeights(_) => continue,
            };

            channels.push(GltfAnimChannel {
                node_idx,
                interpolation,
                times,
                output,
            });
        }
        if !channels.is_empty() {
            animations.push(GltfAnimation {
                name: anim.name().map(str::to_string),
                duration,
                channels,
            });
        }
    }

    // Collect scene roots, validate acyclicity, and gather mesh instances.
    let mut root_nodes = Vec::new();
    let mut instances = Vec::new();
    if let Some(scene) = doc.default_scene().or_else(|| doc.scenes().next()) {
        for root in scene.nodes() {
            root_nodes.push(root.index());
        }
    }

    if !root_nodes.is_empty() {
        let mut active_stack = vec![false; nodes.len()];
        for &root_idx in &root_nodes {
            validate_and_collect_instances(
                root_idx,
                &nodes,
                &mut active_stack,
                &mut instances,
                &label,
            )?;
        }
    } else if !raw_meshes.is_empty() {
        // Fallback for glTF files without a scene graph.
        for mesh_idx in 0..raw_meshes.len() {
            let fake_node = nodes.len();
            nodes.push(GltfNodeData {
                name: None,
                rest_translation: Vec3::ZERO,
                rest_rotation: Quat::IDENTITY,
                rest_scale: Vec3::ONE,
                rest_local: Mat4::IDENTITY,
                children: Vec::new(),
                mesh: Some(mesh_idx),
                skin: None,
            });
            root_nodes.push(fake_node);
            instances.push(MeshInstance {
                node_idx: fake_node,
                mesh_idx,
                skin_idx: None,
            });
        }
    }

    // Validate skinned mesh joint indices against referenced skin joint counts.
    for inst in &instances {
        if let Some(skin_idx) = inst.skin_idx {
            let skin = skins.get(skin_idx).ok_or_else(|| {
                RenderError::AssetDecode(format!(
                    "{label}: glTF node {} references out-of-bounds skin {skin_idx}",
                    inst.node_idx
                ))
            })?;
            let joint_count = skin.joints.len();
            if let Some(prims) = raw_meshes.get(inst.mesh_idx) {
                for prim in prims {
                    if let Some(joints) = &prim.joints {
                        for j4 in joints {
                            for &j in j4 {
                                if (j as usize) >= joint_count {
                                    return Err(RenderError::AssetDecode(format!(
                                        "{label}: glTF JOINTS_0 index {j} out of bounds for skin {skin_idx} ({joint_count} joints)"
                                    )));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let rest_locals: Vec<Mat4> = nodes.iter().map(|n| n.rest_local).collect();
    let rest_worlds = compute_world_matrices(&nodes, &root_nodes, &rest_locals);
    let sections = evaluate_instances(&instances, &raw_meshes, &skins, &rest_worlds);
    let mut skinned_sections = Vec::new();
    let mut skinned_joint_bounds = Vec::new();
    for inst in &instances {
        let Some(skin_idx) = inst.skin_idx else {
            continue;
        };
        if skin_idx >= skins.len() {
            continue;
        }
        let Some(prims) = raw_meshes.get(inst.mesh_idx) else {
            continue;
        };
        let joint_count = skins[skin_idx].joints.len();
        for prim in prims {
            let (Some(joints_arr), Some(weights_arr)) = (&prim.joints, &prim.weights) else {
                continue;
            };
            if prim.indices.is_empty() {
                continue;
            }
            let mut vertices = Vec::with_capacity(prim.positions.len());
            let mut joint_minmax: Vec<Option<(Vec3, Vec3)>> = vec![None; joint_count];
            let mut convex_weights = joint_count > 0;
            for i in 0..prim.positions.len() {
                let j = joints_arr[i];
                let w = weights_arr[i];
                let w_sum = w[0] + w[1] + w[2] + w[3];
                let norm_w = if w_sum > 1e-6 {
                    [w[0] / w_sum, w[1] / w_sum, w[2] / w_sum, w[3] / w_sum]
                } else {
                    [1.0, 0.0, 0.0, 0.0]
                };
                if convex_weights {
                    let p = prim.positions[i];
                    if !p.is_finite() || norm_w.iter().any(|&v| !v.is_finite() || v < 0.0) {
                        convex_weights = false;
                    } else {
                        for k in 0..4 {
                            if norm_w[k] > 0.0 {
                                let ji = j[k] as usize;
                                if let Some(slot) = joint_minmax.get_mut(ji) {
                                    *slot = Some(match *slot {
                                        Some((mn, mx)) => (mn.min(p), mx.max(p)),
                                        None => (p, p),
                                    });
                                } else {
                                    convex_weights = false;
                                    break;
                                }
                            }
                        }
                    }
                }
                vertices.push(SkinnedVertex {
                    position: prim.positions[i].to_array(),
                    normal: prim.normals[i].to_array(),
                    uv: prim.uvs[i],
                    color: prim.base_color,
                    material: prim.material,
                    tangent: prim.tangents[i].to_array(),
                    joints: [j[0] as u32, j[1] as u32, j[2] as u32, j[3] as u32],
                    weights: norm_w,
                });
            }
            let section_joint_bounds = convex_weights.then(|| {
                joint_minmax
                    .into_iter()
                    .enumerate()
                    .filter_map(|(ji, mm)| {
                        let (mn, mx) = mm?;
                        Some((ji, (mn + mx) * 0.5, (mx - mn) * 0.5))
                    })
                    .collect()
            });
            skinned_joint_bounds.push(section_joint_bounds);
            skinned_sections.push(SkinnedMeshSection {
                vertices,
                indices: prim.indices.clone(),
                skin_idx,
                embedded_texture: prim.embedded_texture.clone(),
                embedded_normal_texture: prim.embedded_normal_texture.clone(),
                embedded_mr_texture: prim.embedded_mr_texture.clone(),
                embedded_emissive_texture: prim.embedded_emissive_texture.clone(),
                normal_scale: prim.normal_scale,
                emissive_factor: prim.emissive_factor,
                alpha_mode: prim.alpha_mode,
                alpha_cutoff: prim.alpha_cutoff,
                double_sided: prim.double_sided,
            });
        }
    }

    if sections.is_empty() {
        return Err(RenderError::AssetDecode(format!(
            "{label}: glTF contained no renderable triangle primitives"
        )));
    }

    let section_aabb = |section: &MeshSection| -> (Vec3, Vec3) {
        if section.vertices.is_empty() {
            return (Vec3::ZERO, Vec3::ZERO);
        }
        let mut min = Vec3::splat(f32::MAX);
        let mut max = Vec3::splat(f32::MIN);
        for vertex in &section.vertices {
            let p = Vec3::from_array(vertex.position);
            min = min.min(p);
            max = max.max(p);
        }
        ((min + max) * 0.5, (max - min) * 0.5)
    };

    // Build deduplicated local-space rigid node meshes for unskinned animated glTFs
    // (such as hierarchical character rigs) so they render through GPU instancing.
    let mut rigid_node_sections = Vec::new();
    let mut rigid_node_bounds = Vec::new();
    let mut rigid_node_aabbs = Vec::new();
    let mut rigid_node_draws = Vec::new();
    if skins.is_empty() && !animations.is_empty() && instances.iter().all(|i| i.skin_idx.is_none())
    {
        let mut prim_to_section: HashMap<(usize, usize), usize> = HashMap::new();
        for inst in &instances {
            let Some(prims) = raw_meshes.get(inst.mesh_idx) else {
                continue;
            };
            for (prim_idx, prim) in prims.iter().enumerate() {
                if prim.indices.is_empty() {
                    continue;
                }
                let sec_idx = *prim_to_section
                    .entry((inst.mesh_idx, prim_idx))
                    .or_insert_with(|| {
                        let mut vertices = Vec::with_capacity(prim.positions.len());
                        for i in 0..prim.positions.len() {
                            let n = prim.normals[i].normalize_or(Vec3::Y);
                            let t_in = prim.tangents[i];
                            let t_raw = t_in.truncate();
                            let t_ortho = t_raw - n * n.dot(t_raw);
                            let t = if t_ortho.length_squared() > 1e-8 {
                                t_ortho.normalize()
                            } else {
                                fallback_tangent(n)
                            };
                            let w = if t_in.w < 0.0 { -1.0 } else { 1.0 };
                            vertices.push(Vertex {
                                position: prim.positions[i].to_array(),
                                normal: n.to_array(),
                                uv: prim.uvs[i],
                                color: prim.base_color,
                                material: prim.material,
                                tangent: [t.x, t.y, t.z, w],
                            });
                        }
                        let sec = MeshSection {
                            vertices,
                            indices: prim.indices.clone(),
                            embedded_texture: prim.embedded_texture.clone(),
                            embedded_normal_texture: prim.embedded_normal_texture.clone(),
                            embedded_mr_texture: prim.embedded_mr_texture.clone(),
                            embedded_emissive_texture: prim.embedded_emissive_texture.clone(),
                            normal_scale: prim.normal_scale,
                            emissive_factor: prim.emissive_factor,
                            alpha_mode: prim.alpha_mode,
                            alpha_cutoff: prim.alpha_cutoff,
                            double_sided: prim.double_sided,
                        };
                        let (center, half) = section_aabb(&sec);
                        let idx = rigid_node_sections.len();
                        rigid_node_sections.push(sec);
                        rigid_node_bounds.push((center, half.length()));
                        rigid_node_aabbs.push((center, half));
                        idx
                    });
                rigid_node_draws.push(RigidNodeDraw {
                    node_idx: inst.node_idx,
                    section_idx: sec_idx,
                });
            }
        }
    }

    let aabbs: Vec<(Vec3, Vec3)> = sections.iter().map(section_aabb).collect();
    let bounds: Vec<(Vec3, f32)> = aabbs.iter().map(|&(c, h)| (c, h.length())).collect();
    Ok((
        LoadedMesh {
            reduced: if std::env::var("KARDYN_LOD").as_deref() == Ok("1")
                && skins.is_empty()
                && animations.is_empty()
            {
                sections.iter().map(super::lod::reduce).collect()
            } else {
                Vec::new()
            },
            bounds,
            aabbs,
            sections,
            skinned_sections,
            skinned_joint_bounds,
            rigid_node_sections,
            rigid_node_bounds,
            rigid_node_aabbs,
            rigid_node_draws,
            nodes,
            root_nodes,
            instances,
            raw_meshes,
            skins,
            animations,
        },
        external_deps,
    ))
}

fn validate_and_collect_instances(
    node_idx: usize,
    nodes: &[GltfNodeData],
    active_stack: &mut [bool],
    instances: &mut Vec<MeshInstance>,
    label: &str,
) -> Result<(), RenderError> {
    if node_idx >= nodes.len() {
        return Err(RenderError::AssetDecode(format!(
            "{label}: glTF node index {node_idx} out of bounds"
        )));
    }
    if active_stack[node_idx] {
        return Err(RenderError::AssetDecode(format!(
            "{label}: glTF node graph contains a cycle at node {node_idx}"
        )));
    }
    active_stack[node_idx] = true;
    let node = &nodes[node_idx];
    let is_collision_hull = node.name.as_deref().is_some_and(|n| n.starts_with("UCX_"));
    if !is_collision_hull && let Some(mesh_idx) = node.mesh {
        instances.push(MeshInstance {
            node_idx,
            mesh_idx,
            skin_idx: node.skin,
        });
    }
    for &child in &node.children {
        validate_and_collect_instances(child, nodes, active_stack, instances, label)?;
    }
    active_stack[node_idx] = false;
    Ok(())
}

fn compute_world_matrices(
    nodes: &[GltfNodeData],
    root_nodes: &[usize],
    local_mats: &[Mat4],
) -> Vec<Mat4> {
    let mut worlds = vec![Mat4::IDENTITY; nodes.len()];
    fn walk(
        idx: usize,
        parent: Mat4,
        nodes: &[GltfNodeData],
        locals: &[Mat4],
        worlds: &mut [Mat4],
    ) {
        if idx >= nodes.len() {
            return;
        }
        let w = parent * locals[idx];
        worlds[idx] = w;
        for &child in &nodes[idx].children {
            walk(child, w, nodes, locals, worlds);
        }
    }
    for &root in root_nodes {
        walk(root, Mat4::IDENTITY, nodes, local_mats, &mut worlds);
    }
    worlds
}

fn evaluate_instances(
    instances: &[MeshInstance],
    raw_meshes: &[Vec<RawPrimitive>],
    skins: &[GltfSkin],
    world_mats: &[Mat4],
) -> Vec<MeshSection> {
    let mut sections = Vec::new();
    for inst in instances {
        let Some(prims) = raw_meshes.get(inst.mesh_idx) else {
            continue;
        };
        let node_world = world_mats
            .get(inst.node_idx)
            .copied()
            .unwrap_or(Mat4::IDENTITY);
        let joint_mats: Option<Vec<Mat4>> = inst.skin_idx.and_then(|si| {
            skins.get(si).map(|skin| {
                skin.joints
                    .iter()
                    .zip(&skin.inverse_bind_matrices)
                    .map(|(&j_node, &ibm)| {
                        let jw = world_mats.get(j_node).copied().unwrap_or(Mat4::IDENTITY);
                        jw * ibm
                    })
                    .collect()
            })
        });

        for prim in prims {
            let mut vertices = Vec::with_capacity(prim.positions.len());
            let mut indices = Vec::with_capacity(prim.indices.len());

            if let (Some(jmats), Some(joints), Some(weights)) =
                (&joint_mats, &prim.joints, &prim.weights)
            {
                for i in 0..prim.positions.len() {
                    let j4 = joints[i];
                    let w4 = weights[i];
                    let w_sum = w4[0] + w4[1] + w4[2] + w4[3];
                    let skin_mat = if w_sum > 1e-6 {
                        let inv_w = 1.0 / w_sum;
                        let mut acc = Mat4::ZERO;
                        for k in 0..4 {
                            let wk = w4[k] * inv_w;
                            if wk != 0.0
                                && let Some(&jm) = jmats.get(j4[k] as usize)
                            {
                                acc += jm * wk;
                            }
                        }
                        acc
                    } else {
                        node_world
                    };
                    let normal_mat = normal_matrix_from_mat4(skin_mat);
                    let linear = Mat3::from_mat4(skin_mat);
                    let p = skin_mat.transform_point3(prim.positions[i]);
                    let n = (normal_mat * prim.normals[i]).normalize_or(Vec3::Y);
                    let t_in = prim.tangents[i];
                    let t_raw = linear * t_in.truncate();
                    let t_ortho = t_raw - n * n.dot(t_raw);
                    let t = if t_ortho.length_squared() > 1e-8 {
                        t_ortho.normalize()
                    } else {
                        fallback_tangent(n)
                    };
                    let sign = if t_in.w < 0.0 { -1.0 } else { 1.0 };
                    let w_sign = if skin_mat.determinant() < 0.0 {
                        -sign
                    } else {
                        sign
                    };
                    vertices.push(Vertex {
                        position: p.to_array(),
                        normal: n.to_array(),
                        uv: prim.uvs[i],
                        color: prim.base_color,
                        material: prim.material,
                        tangent: [t.x, t.y, t.z, w_sign],
                    });
                }
                indices.extend_from_slice(&prim.indices);
            } else {
                let normal_mat = normal_matrix_from_mat4(node_world);
                let linear = Mat3::from_mat4(node_world);
                let flip_winding = node_world.determinant() < 0.0;
                for i in 0..prim.positions.len() {
                    let p = node_world.transform_point3(prim.positions[i]);
                    let n = (normal_mat * prim.normals[i]).normalize_or(Vec3::Y);
                    let t_in = prim.tangents[i];
                    let t_raw = linear * t_in.truncate();
                    let t_ortho = t_raw - n * n.dot(t_raw);
                    let t = if t_ortho.length_squared() > 1e-8 {
                        t_ortho.normalize()
                    } else {
                        fallback_tangent(n)
                    };
                    let sign = if t_in.w < 0.0 { -1.0 } else { 1.0 };
                    let w_sign = if flip_winding { -sign } else { sign };
                    vertices.push(Vertex {
                        position: p.to_array(),
                        normal: n.to_array(),
                        uv: prim.uvs[i],
                        color: prim.base_color,
                        material: prim.material,
                        tangent: [t.x, t.y, t.z, w_sign],
                    });
                }
                for tri in prim.indices.as_chunks::<3>().0 {
                    if flip_winding {
                        indices.extend_from_slice(&[tri[0], tri[2], tri[1]]);
                    } else {
                        indices.extend_from_slice(tri);
                    }
                }
            }

            if !indices.is_empty() {
                sections.push(MeshSection {
                    vertices,
                    indices,
                    embedded_texture: prim.embedded_texture.clone(),
                    embedded_normal_texture: prim.embedded_normal_texture.clone(),
                    embedded_mr_texture: prim.embedded_mr_texture.clone(),
                    embedded_emissive_texture: prim.embedded_emissive_texture.clone(),
                    normal_scale: prim.normal_scale,
                    emissive_factor: prim.emissive_factor,
                    alpha_mode: prim.alpha_mode,
                    alpha_cutoff: prim.alpha_cutoff,
                    double_sided: prim.double_sided,
                });
            }
        }
    }
    sections
}

fn decode_gltf_mesh(
    mesh: &gltf::Mesh<'_>,
    buffers: &[gltf::buffer::Data],
    images: &[Arc<RgbaImage>],
    label: &str,
) -> Result<Vec<RawPrimitive>, RenderError> {
    let mut out = Vec::new();
    for prim in mesh.primitives() {
        if prim.mode() != gltf::mesh::Mode::Triangles {
            return Err(RenderError::AssetDecode(format!(
                "{label}: unsupported glTF primitive mode {:?} (only Triangles supported)",
                prim.mode()
            )));
        }

        let mat = prim.material();
        let pbr = mat.pbr_metallic_roughness();
        let base_color = pbr.base_color_factor();
        let metallic = pbr.metallic_factor();
        let roughness = pbr.roughness_factor().clamp(0.04, 1.0);
        let base_color_tex_info = pbr.base_color_texture();
        let normal_tex_info = mat.normal_texture();
        let mr_tex_info = pbr.metallic_roughness_texture();
        let occlusion_tex_info = mat.occlusion_texture();
        let strength = mat.emissive_strength().unwrap_or(1.0);
        let emissive_factor = mat.emissive_factor().map(|v| v * strength);
        let embedded_emissive_texture = mat
            .emissive_texture()
            .and_then(|ti| images.get(ti.texture().source().index()).cloned());
        let alpha_mode = match mat.alpha_mode() {
            gltf::material::AlphaMode::Opaque => AlphaMode::Opaque,
            gltf::material::AlphaMode::Mask => AlphaMode::Mask,
            gltf::material::AlphaMode::Blend => AlphaMode::Blend,
        };
        let alpha_cutoff = mat.alpha_cutoff().unwrap_or(0.5).clamp(0.0, 1.0);
        let double_sided = mat.double_sided();

        let uv_set = base_color_tex_info
            .as_ref()
            .map(|ti| ti.tex_coord())
            .or_else(|| normal_tex_info.as_ref().map(|ti| ti.tex_coord()))
            .or_else(|| mr_tex_info.as_ref().map(|ti| ti.tex_coord()))
            .or_else(|| occlusion_tex_info.as_ref().map(|ti| ti.tex_coord()))
            .or_else(|| mat.emissive_texture().map(|ti| ti.tex_coord()))
            .unwrap_or(0);

        let embedded_texture =
            base_color_tex_info.and_then(|ti| images.get(ti.texture().source().index()).cloned());
        let (embedded_normal_texture, normal_scale) = match normal_tex_info {
            Some(ti) => {
                let scale = ti.scale();
                if !scale.is_finite() || scale < 0.0 {
                    return Err(RenderError::AssetDecode(format!(
                        "{label}: glTF normalTexture.scale must be finite and >= 0"
                    )));
                }
                (images.get(ti.texture().source().index()).cloned(), scale)
            }
            None => (None, 1.0),
        };
        let raw_mr = mr_tex_info.and_then(|ti| images.get(ti.texture().source().index()).cloned());
        let raw_ao = match occlusion_tex_info {
            Some(ti) => {
                let strength = ti.strength();
                if !strength.is_finite() || strength < 0.0 {
                    return Err(RenderError::AssetDecode(format!(
                        "{label}: glTF occlusionTexture.strength must be finite and >= 0"
                    )));
                }
                images
                    .get(ti.texture().source().index())
                    .cloned()
                    .map(|img| (img, strength.clamp(0.0, 1.0)))
            }
            None => None,
        };
        let embedded_mr_texture = combine_orm_texture(raw_ao, raw_mr);

        // Validate all accessor counts and byte bounds BEFORE constructing gltf crate iterators.
        let Some(pos_acc) = prim.get(&gltf::Semantic::Positions) else {
            continue;
        };
        let pos_count = validate_gltf_accessor(
            &pos_acc,
            buffers,
            label,
            "POSITION",
            gltf::accessor::Dimensions::Vec3,
            &[gltf::accessor::DataType::F32],
        )?;
        if let Some(norm_acc) = prim.get(&gltf::Semantic::Normals) {
            let norm_count = validate_gltf_accessor(
                &norm_acc,
                buffers,
                label,
                "NORMAL",
                gltf::accessor::Dimensions::Vec3,
                &[gltf::accessor::DataType::F32],
            )?;
            if norm_count != pos_count {
                return Err(RenderError::AssetDecode(format!(
                    "{label}: glTF NORMAL count ({norm_count}) does not match POSITION count ({pos_count})"
                )));
            }
        }
        if let Some(tan_acc) = prim.get(&gltf::Semantic::Tangents) {
            let tan_count = validate_gltf_accessor(
                &tan_acc,
                buffers,
                label,
                "TANGENT",
                gltf::accessor::Dimensions::Vec4,
                &[gltf::accessor::DataType::F32],
            )?;
            if tan_count != pos_count {
                return Err(RenderError::AssetDecode(format!(
                    "{label}: glTF TANGENT count ({tan_count}) does not match POSITION count ({pos_count})"
                )));
            }
        }
        if let Some(uv_acc) = prim.get(&gltf::Semantic::TexCoords(uv_set)) {
            let uv_name = format!("TEXCOORD_{uv_set}");
            let uv_count = validate_gltf_accessor(
                &uv_acc,
                buffers,
                label,
                &uv_name,
                gltf::accessor::Dimensions::Vec2,
                &[
                    gltf::accessor::DataType::F32,
                    gltf::accessor::DataType::U8,
                    gltf::accessor::DataType::U16,
                ],
            )?;
            if uv_count != pos_count {
                return Err(RenderError::AssetDecode(format!(
                    "{label}: glTF {uv_name} count ({uv_count}) does not match POSITION count ({pos_count})"
                )));
            }
        }
        if let Some(j_acc) = prim.get(&gltf::Semantic::Joints(0)) {
            let j_count = validate_gltf_accessor(
                &j_acc,
                buffers,
                label,
                "JOINTS_0",
                gltf::accessor::Dimensions::Vec4,
                &[gltf::accessor::DataType::U8, gltf::accessor::DataType::U16],
            )?;
            if j_count != pos_count {
                return Err(RenderError::AssetDecode(format!(
                    "{label}: glTF JOINTS_0 count ({j_count}) does not match POSITION count ({pos_count})"
                )));
            }
        }
        if let Some(w_acc) = prim.get(&gltf::Semantic::Weights(0)) {
            let w_count = validate_gltf_accessor(
                &w_acc,
                buffers,
                label,
                "WEIGHTS_0",
                gltf::accessor::Dimensions::Vec4,
                &[
                    gltf::accessor::DataType::F32,
                    gltf::accessor::DataType::U8,
                    gltf::accessor::DataType::U16,
                ],
            )?;
            if w_count != pos_count {
                return Err(RenderError::AssetDecode(format!(
                    "{label}: glTF WEIGHTS_0 count ({w_count}) does not match POSITION count ({pos_count})"
                )));
            }
        }
        if let Some(idx_acc) = prim.indices() {
            let idx_count = validate_gltf_accessor(
                &idx_acc,
                buffers,
                label,
                "indices",
                gltf::accessor::Dimensions::Scalar,
                &[
                    gltf::accessor::DataType::U8,
                    gltf::accessor::DataType::U16,
                    gltf::accessor::DataType::U32,
                ],
            )?;
            if !idx_count.is_multiple_of(3) {
                return Err(RenderError::AssetDecode(format!(
                    "{label}: glTF triangle index count ({idx_count}) is not a multiple of 3"
                )));
            }
        }

        let reader = prim.reader(|buf| buffers.get(buf.index()).map(|d| d.0.as_slice()));
        let Some(pos_iter) = reader.read_positions() else {
            continue;
        };
        let raw_positions: Vec<Vec3> = pos_iter.map(Vec3::from_array).collect();
        let raw_normals: Option<Vec<Vec3>> = reader
            .read_normals()
            .map(|it| it.map(Vec3::from_array).collect());
        let raw_tangents: Option<Vec<Vec4>> = reader
            .read_tangents()
            .map(|it| it.map(Vec4::from_array).collect());
        let raw_uvs: Vec<[f32; 2]> = match reader.read_tex_coords(uv_set) {
            Some(it) => it.into_f32().collect(),
            None => vec![[0.0, 0.0]; raw_positions.len()],
        };
        let raw_joints: Option<Vec<[u16; 4]>> =
            reader.read_joints(0).map(|it| it.into_u16().collect());
        let raw_weights: Option<Vec<[f32; 4]>> =
            reader.read_weights(0).map(|it| it.into_f32().collect());

        let prim_indices: Vec<u32> = match reader.read_indices() {
            Some(it) => it.into_u32().collect(),
            None => (0..raw_positions.len() as u32).collect(),
        };
        if !prim_indices.len().is_multiple_of(3) {
            return Err(RenderError::AssetDecode(format!(
                "{label}: glTF triangle index count ({}) is not a multiple of 3",
                prim_indices.len()
            )));
        }
        if let Some(&oob) = prim_indices
            .iter()
            .find(|&&idx| (idx as usize) >= raw_positions.len())
        {
            return Err(RenderError::AssetDecode(format!(
                "{label}: glTF vertex index {oob} out of bounds for {} positions",
                raw_positions.len()
            )));
        }

        let (positions, normals, uvs, indices, joints, weights, tangents) =
            if let Some(norms) = raw_normals {
                let tans = raw_tangents.unwrap_or_else(|| {
                    compute_tangents(&raw_positions, &norms, &raw_uvs, &prim_indices)
                });
                (
                    raw_positions,
                    norms,
                    raw_uvs,
                    prim_indices,
                    raw_joints,
                    raw_weights,
                    tans,
                )
            } else {
                // Expand per-triangle flat normals while preserving skinning attributes.
                let mut exp_pos = Vec::with_capacity(prim_indices.len());
                let mut exp_norm = Vec::with_capacity(prim_indices.len());
                let mut exp_uv = Vec::with_capacity(prim_indices.len());
                let mut exp_idx = Vec::with_capacity(prim_indices.len());
                let mut exp_joints = raw_joints
                    .as_ref()
                    .map(|_| Vec::with_capacity(prim_indices.len()));
                let mut exp_weights = raw_weights
                    .as_ref()
                    .map(|_| Vec::with_capacity(prim_indices.len()));

                for tri in prim_indices.as_chunks::<3>().0 {
                    let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
                    let p0 = raw_positions[i0];
                    let p1 = raw_positions[i1];
                    let p2 = raw_positions[i2];
                    let n = (p1 - p0).cross(p2 - p0).normalize_or(Vec3::Y);
                    let base = exp_pos.len() as u32;
                    for &k in &[i0, i1, i2] {
                        exp_pos.push(raw_positions[k]);
                        exp_norm.push(n);
                        exp_uv.push(raw_uvs[k]);
                        if let (Some(dst), Some(src)) = (&mut exp_joints, &raw_joints) {
                            dst.push(src[k]);
                        }
                        if let (Some(dst), Some(src)) = (&mut exp_weights, &raw_weights) {
                            dst.push(src[k]);
                        }
                    }
                    exp_idx.extend_from_slice(&[base, base + 1, base + 2]);
                }
                let tans = compute_tangents(&exp_pos, &exp_norm, &exp_uv, &exp_idx);
                (
                    exp_pos,
                    exp_norm,
                    exp_uv,
                    exp_idx,
                    exp_joints,
                    exp_weights,
                    tans,
                )
            };

        if !indices.is_empty() {
            out.push(RawPrimitive {
                positions,
                normals,
                tangents,
                uvs,
                indices,
                joints,
                weights,
                base_color,
                material: [metallic, roughness],
                embedded_texture,
                embedded_normal_texture,
                embedded_mr_texture,
                embedded_emissive_texture,
                normal_scale,
                emissive_factor,
                alpha_mode,
                alpha_cutoff,
                double_sided,
            });
        }
    }
    Ok(out)
}

fn compute_tangents(
    positions: &[Vec3],
    normals: &[Vec3],
    uvs: &[[f32; 2]],
    indices: &[u32],
) -> Vec<Vec4> {
    let mut tan_acc = vec![Vec3::ZERO; positions.len()];
    let mut bitan_acc = vec![Vec3::ZERO; positions.len()];

    for tri in indices.as_chunks::<3>().0 {
        let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        let p0 = positions[i0];
        let p1 = positions[i1];
        let p2 = positions[i2];
        let uv0 = Vec2::from_array(uvs[i0]);
        let uv1 = Vec2::from_array(uvs[i1]);
        let uv2 = Vec2::from_array(uvs[i2]);

        let dp1 = p1 - p0;
        let dp2 = p2 - p0;
        let duv1 = uv1 - uv0;
        let duv2 = uv2 - uv0;
        let det = duv1.x * duv2.y - duv2.x * duv1.y;
        if det.abs() > 1e-8 {
            let r = 1.0 / det;
            let t = (dp1 * duv2.y - dp2 * duv1.y) * r;
            // OpenGL-style normal maps use +G = image up (-dP/dv).
            let b_up = -(dp2 * duv1.x - dp1 * duv2.x) * r;
            for &i in &[i0, i1, i2] {
                tan_acc[i] += t;
                bitan_acc[i] += b_up;
            }
        }
    }

    let mut out = Vec::with_capacity(positions.len());
    for i in 0..positions.len() {
        let n = normals[i].normalize_or(Vec3::Y);
        let t_raw = tan_acc[i];
        let t_ortho = t_raw - n * n.dot(t_raw);
        let t = if t_ortho.length_squared() > 1e-8 {
            t_ortho.normalize()
        } else {
            fallback_tangent(n)
        };
        let w = if n.cross(t).dot(bitan_acc[i]) < 0.0 {
            -1.0
        } else {
            1.0
        };
        out.push(Vec4::new(t.x, t.y, t.z, w));
    }
    out
}

fn find_keyframe_segment(times: &[f32], t: f32) -> (usize, usize, f32, f32) {
    if times.len() <= 1 || t <= times[0] {
        return (0, 0, 0.0, 0.0);
    }
    let last = times.len() - 1;
    if t >= times[last] {
        return (last, last, 0.0, 0.0);
    }
    let next = times.partition_point(|&tk| tk <= t).clamp(1, last);
    let prev = next - 1;
    let dt = times[next] - times[prev];
    let s = if dt > 1e-8 {
        ((t - times[prev]) / dt).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (prev, next, dt, s)
}

fn sample_vec3(times: &[f32], values: &[Vec3], interp: AnimInterpolation, t: f32) -> Vec3 {
    let (k0, k1, dt, s) = find_keyframe_segment(times, t);
    match interp {
        AnimInterpolation::Step => values[k0],
        AnimInterpolation::Linear => {
            if k0 == k1 {
                values[k0]
            } else {
                values[k0].lerp(values[k1], s)
            }
        }
        AnimInterpolation::CubicSpline => {
            if k0 == k1 {
                values[k0 * 3 + 1]
            } else {
                let v0 = values[k0 * 3 + 1];
                let b0 = values[k0 * 3 + 2];
                let a1 = values[k1 * 3];
                let v1 = values[k1 * 3 + 1];
                let s2 = s * s;
                let s3 = s2 * s;
                let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
                let h10 = s3 - 2.0 * s2 + s;
                let h01 = -2.0 * s3 + 3.0 * s2;
                let h11 = s3 - s2;
                v0 * h00 + b0 * (dt * h10) + v1 * h01 + a1 * (dt * h11)
            }
        }
    }
}

fn safe_quat(xyzw: [f32; 4]) -> Quat {
    let v = Vec4::from_array(xyzw);
    if v.length_squared() > 1e-8 {
        Quat::from_vec4(v.normalize())
    } else {
        Quat::IDENTITY
    }
}

fn sample_quat(times: &[f32], values: &[Vec4], interp: AnimInterpolation, t: f32) -> Quat {
    let (k0, k1, dt, s) = find_keyframe_segment(times, t);
    match interp {
        AnimInterpolation::Step => safe_quat(values[k0].to_array()),
        AnimInterpolation::Linear => {
            let q0 = safe_quat(values[k0].to_array());
            if k0 == k1 {
                q0
            } else {
                let q1 = safe_quat(values[k1].to_array());
                q0.slerp(q1, s)
            }
        }
        AnimInterpolation::CubicSpline => {
            if k0 == k1 {
                safe_quat(values[k0 * 3 + 1].to_array())
            } else {
                let v0 = values[k0 * 3 + 1];
                let b0 = values[k0 * 3 + 2];
                let a1 = values[k1 * 3];
                let v1 = values[k1 * 3 + 1];
                let s2 = s * s;
                let s3 = s2 * s;
                let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
                let h10 = s3 - 2.0 * s2 + s;
                let h01 = -2.0 * s3 + 3.0 * s2;
                let h11 = s3 - s2;
                let res = v0 * h00 + b0 * (dt * h10) + v1 * h01 + a1 * (dt * h11);
                safe_quat(res.to_array())
            }
        }
    }
}

fn validate_gltf_accessor(
    acc: &gltf::Accessor<'_>,
    buffers: &[gltf::buffer::Data],
    label: &str,
    name: &str,
    expected_dim: gltf::accessor::Dimensions,
    allowed_types: &[gltf::accessor::DataType],
) -> Result<usize, RenderError> {
    if acc.dimensions() != expected_dim {
        return Err(RenderError::AssetDecode(format!(
            "{label}: glTF {name} accessor has dimension {:?}, expected {expected_dim:?}",
            acc.dimensions()
        )));
    }
    if !allowed_types.contains(&acc.data_type()) {
        return Err(RenderError::AssetDecode(format!(
            "{label}: glTF {name} accessor has unsupported component type {:?}",
            acc.data_type()
        )));
    }
    let count = acc.count();
    if count == 0 {
        return Err(RenderError::AssetDecode(format!(
            "{label}: glTF {name} accessor has zero count"
        )));
    }
    if let Some(view) = acc.view() {
        validate_buffer_view_span(&view, acc.offset(), count, acc.size(), buffers, label, name)?;
    } else if acc.sparse().is_none() {
        return Err(RenderError::AssetDecode(format!(
            "{label}: glTF {name} accessor has no bufferView"
        )));
    }

    if let Some(sparse) = acc.sparse() {
        let scount = sparse.count();
        if scount == 0 {
            return Err(RenderError::AssetDecode(format!(
                "{label}: glTF {name} sparse accessor has zero count"
            )));
        }
        if scount > count {
            return Err(RenderError::AssetDecode(format!(
                "{label}: glTF {name} sparse count ({scount}) exceeds accessor count ({count})"
            )));
        }
        let s_idx = sparse.indices();
        let idx_elem_size = s_idx.index_type().size();
        validate_buffer_view_span(
            &s_idx.view(),
            s_idx.offset(),
            scount,
            idx_elem_size,
            buffers,
            label,
            &format!("{name}.sparse.indices"),
        )?;
        let s_val = sparse.values();
        validate_buffer_view_span(
            &s_val.view(),
            s_val.offset(),
            scount,
            acc.size(),
            buffers,
            label,
            &format!("{name}.sparse.values"),
        )?;
    }

    Ok(count)
}

fn validate_buffer_view_span(
    view: &gltf::buffer::View<'_>,
    offset: usize,
    count: usize,
    elem_size: usize,
    buffers: &[gltf::buffer::Data],
    label: &str,
    name: &str,
) -> Result<(), RenderError> {
    let buf_idx = view.buffer().index();
    let buf = buffers.get(buf_idx).ok_or_else(|| {
        RenderError::AssetDecode(format!(
            "{label}: glTF {name} buffer index {buf_idx} out of bounds"
        ))
    })?;
    let stride = view.stride().unwrap_or(elem_size);
    if stride < elem_size {
        return Err(RenderError::AssetDecode(format!(
            "{label}: glTF {name} stride ({stride}) smaller than element size ({elem_size})"
        )));
    }
    let span = (count - 1)
        .checked_mul(stride)
        .and_then(|s| s.checked_add(elem_size))
        .and_then(|s| s.checked_add(offset))
        .ok_or_else(|| {
            RenderError::AssetDecode(format!("{label}: glTF {name} accessor size overflow"))
        })?;
    if span > view.length() {
        return Err(RenderError::AssetDecode(format!(
            "{label}: glTF {name} accessor exceeds bufferView length ({span} > {})",
            view.length()
        )));
    }
    let buf_end = view.offset().checked_add(view.length()).ok_or_else(|| {
        RenderError::AssetDecode(format!("{label}: glTF {name} bufferView offset overflow"))
    })?;
    if buf_end > buf.0.len() {
        return Err(RenderError::AssetDecode(format!(
            "{label}: glTF {name} bufferView exceeds buffer length ({buf_end} > {})",
            buf.0.len()
        )));
    }
    Ok(())
}

fn percent_decode_uri(uri: &str) -> String {
    let bytes = uri.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| uri.to_string())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn normal_matrix_from_mat4(m: Mat4) -> Mat3 {
    let linear = Mat3::from_mat4(m);
    if linear.determinant().abs() > 1e-8 {
        linear.inverse().transpose()
    } else {
        Mat3::IDENTITY
    }
}

fn combine_orm_texture(
    ao: Option<(Arc<RgbaImage>, f32)>,
    mr: Option<Arc<RgbaImage>>,
) -> Option<Arc<RgbaImage>> {
    match (ao, mr) {
        (None, None) => None,
        (None, Some(mr_img)) => {
            // Ensure unoccluded red channel (255) when no occlusionTexture is declared.
            let mut pixels = mr_img.pixels.clone();
            for px in pixels.as_chunks_mut::<4>().0 {
                px[0] = 255;
            }
            Some(Arc::new(RgbaImage {
                width: mr_img.width,
                height: mr_img.height,
                pixels,
            }))
        }
        (Some((ao_img, strength)), None) => {
            let mut pixels = vec![255u8; (ao_img.width * ao_img.height * 4) as usize];
            for (dst, src) in pixels
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(ao_img.pixels.as_chunks::<4>().0)
            {
                let v = 1.0 + strength * ((src[0] as f32 / 255.0) - 1.0);
                dst[0] = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
            Some(Arc::new(RgbaImage {
                width: ao_img.width,
                height: ao_img.height,
                pixels,
            }))
        }
        (Some((ao_img, strength)), Some(mr_img)) => {
            let w = mr_img.width.max(1);
            let h = mr_img.height.max(1);
            let ao_w = ao_img.width.max(1);
            let ao_h = ao_img.height.max(1);
            let mut pixels = mr_img.pixels.clone();
            for y in 0..h {
                let sy = ((y as u64 * ao_h as u64) / h as u64) as u32;
                for x in 0..w {
                    let sx = ((x as u64 * ao_w as u64) / w as u64) as u32;
                    let src_idx = ((sy * ao_w + sx) * 4) as usize;
                    let dst_idx = ((y * w + x) * 4) as usize;
                    let ao_r = ao_img.pixels.get(src_idx).copied().unwrap_or(255) as f32 / 255.0;
                    let v = 1.0 + strength * (ao_r - 1.0);
                    if let Some(slot) = pixels.get_mut(dst_idx) {
                        *slot = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                    }
                }
            }
            Some(Arc::new(RgbaImage {
                width: mr_img.width,
                height: mr_img.height,
                pixels,
            }))
        }
    }
}

fn gltf_image_to_rgba(img: &gltf::image::Data, label: &str) -> Result<RgbaImage, RenderError> {
    let pixels = match img.format {
        gltf::image::Format::R8G8B8A8 => img.pixels.clone(),
        gltf::image::Format::R8G8B8 => {
            let mut out = Vec::with_capacity((img.width * img.height * 4) as usize);
            for rgb in img.pixels.as_chunks::<3>().0 {
                out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
            out
        }
        gltf::image::Format::R8G8 => {
            let mut out = Vec::with_capacity((img.width * img.height * 4) as usize);
            for rg in img.pixels.as_chunks::<2>().0 {
                out.extend_from_slice(&[rg[0], rg[0], rg[0], rg[1]]);
            }
            out
        }
        gltf::image::Format::R8 => {
            let mut out = Vec::with_capacity((img.width * img.height * 4) as usize);
            for &r in &img.pixels {
                out.extend_from_slice(&[r, r, r, 255]);
            }
            out
        }
        other => {
            return Err(RenderError::AssetDecode(format!(
                "{label}: unsupported glTF image format {other:?}"
            )));
        }
    };
    Ok(RgbaImage {
        width: img.width,
        height: img.height,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_test_gltf(dir: &Path, name: &str, mode: u32, child_scale: [f32; 3]) -> PathBuf {
        // Single triangle in XY plane: (0,0,0), (1,0,0), (0,1,0) with +Z normal.
        let verts: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let norms: [[f32; 3]; 3] = [[0.0, 0.0, 1.0], [0.0, 0.0, 1.0], [0.0, 0.0, 1.0]];
        let idx: [u16; 3] = [0, 1, 2];

        let mut bin = Vec::new();
        for v in verts {
            for f in v {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        let norm_offset = bin.len();
        for n in norms {
            for f in n {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        let idx_offset = bin.len();
        for i in idx {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }

        let bin_name = format!("{name}.bin");
        std::fs::write(dir.join(&bin_name), &bin).unwrap();

        let gltf_json = format!(
            r#"{{
  "asset": {{ "version": "2.0" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0] }}],
  "nodes": [
    {{ "translation": [10.0, 0.0, 0.0], "children": [1] }},
    {{ "scale": [{}, {}, {}], "mesh": 0 }}
  ],
  "meshes": [{{
    "primitives": [{{
      "attributes": {{ "POSITION": 0, "NORMAL": 1 }},
      "indices": 2,
      "mode": {}
    }}]
  }}],
  "buffers": [{{ "uri": "{}", "byteLength": {} }}],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": 0, "byteLength": 36 }},
    {{ "buffer": 0, "byteOffset": {}, "byteLength": 36 }},
    {{ "buffer": 0, "byteOffset": {}, "byteLength": 6 }}
  ],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0] }},
    {{ "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3" }},
    {{ "bufferView": 2, "componentType": 5123, "count": 3, "type": "SCALAR" }}
  ]
}}"#,
            child_scale[0],
            child_scale[1],
            child_scale[2],
            mode,
            bin_name,
            bin.len(),
            norm_offset,
            idx_offset,
        );

        let gltf_path = dir.join(format!("{name}.gltf"));
        std::fs::write(&gltf_path, gltf_json).unwrap();
        gltf_path
    }

    pub(super) fn write_skinned_test_gltf(dir: &Path, name: &str) -> PathBuf {
        // 2-bone skinned triangle: base at (0,0,0), pivot at (0,1,0), tip at (0,2,0).
        // Joint 0 = root at (0,0,0), Joint 1 = child at (0,1,0) rotating 90 deg around Z at t=1.0.
        let positions: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [0.5, 0.0, 0.0], [0.0, 2.0, 0.0]];
        let normals: [[f32; 3]; 3] = [[0.0, 0.0, 1.0]; 3];
        let uvs: [[f32; 2]; 3] = [[0.0, 1.0], [1.0, 1.0], [0.0, 0.0]];
        let joints: [[u8; 4]; 3] = [[0, 0, 0, 0], [0, 0, 0, 0], [1, 0, 0, 0]];
        let weights: [[f32; 4]; 3] = [
            [1.0, 0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
        ];
        let indices: [u16; 3] = [0, 1, 2];
        let ibms: [Mat4; 2] = [
            Mat4::IDENTITY,
            Mat4::from_translation(Vec3::new(0.0, -1.0, 0.0)),
        ];
        let times: [f32; 2] = [0.0, 1.0];
        let q0 = Quat::IDENTITY;
        let q1 = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let rots: [[f32; 4]; 2] = [q0.to_array(), q1.to_array()];

        let mut bin = Vec::new();
        let push_f32s = |bin: &mut Vec<u8>, data: &[f32]| -> (usize, usize) {
            while !bin.len().is_multiple_of(4) {
                bin.push(0);
            }
            let off = bin.len();
            for &f in data {
                bin.extend_from_slice(&f.to_le_bytes());
            }
            (off, bin.len() - off)
        };

        let pos_flat: Vec<f32> = positions.iter().flatten().copied().collect();
        let (pos_off, pos_len) = push_f32s(&mut bin, &pos_flat);
        let norm_flat: Vec<f32> = normals.iter().flatten().copied().collect();
        let (norm_off, norm_len) = push_f32s(&mut bin, &norm_flat);
        let uv_flat: Vec<f32> = uvs.iter().flatten().copied().collect();
        let (uv_off, uv_len) = push_f32s(&mut bin, &uv_flat);

        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let j_off = bin.len();
        for j in joints {
            bin.extend_from_slice(&j);
        }
        let j_len = bin.len() - j_off;

        let w_flat: Vec<f32> = weights.iter().flatten().copied().collect();
        let (w_off, w_len) = push_f32s(&mut bin, &w_flat);

        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let idx_off = bin.len();
        for i in indices {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        let idx_len = bin.len() - idx_off;

        let ibm_flat: Vec<f32> = ibms.iter().flat_map(|m| m.to_cols_array()).collect();
        let (ibm_off, ibm_len) = push_f32s(&mut bin, &ibm_flat);
        let (t_off, t_len) = push_f32s(&mut bin, &times);
        let rot_flat: Vec<f32> = rots.iter().flatten().copied().collect();
        let (r_off, r_len) = push_f32s(&mut bin, &rot_flat);

        let bin_name = format!("{name}.bin");
        std::fs::write(dir.join(&bin_name), &bin).unwrap();

        let json = format!(
            r#"{{
  "asset": {{ "version": "2.0" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0, 1] }}],
  "nodes": [
    {{ "mesh": 0, "skin": 0 }},
    {{ "translation": [0.0, 0.0, 0.0], "children": [2] }},
    {{ "translation": [0.0, 1.0, 0.0] }}
  ],
  "skins": [{{
    "joints": [1, 2],
    "inverseBindMatrices": 6
  }}],
  "animations": [{{
    "name": "wave",
    "channels": [{{
      "sampler": 0,
      "target": {{ "node": 2, "path": "rotation" }}
    }}],
    "samplers": [{{
      "input": 7,
      "interpolation": "LINEAR",
      "output": 8
    }}]
  }}],
  "meshes": [{{
    "primitives": [{{
      "attributes": {{
        "POSITION": 0,
        "NORMAL": 1,
        "TEXCOORD_0": 2,
        "JOINTS_0": 3,
        "WEIGHTS_0": 4
      }},
      "indices": 5,
      "mode": 4
    }}]
  }}],
  "buffers": [{{ "uri": "{bin_name}", "byteLength": {} }}],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": {pos_off}, "byteLength": {pos_len} }},
    {{ "buffer": 0, "byteOffset": {norm_off}, "byteLength": {norm_len} }},
    {{ "buffer": 0, "byteOffset": {uv_off}, "byteLength": {uv_len} }},
    {{ "buffer": 0, "byteOffset": {j_off}, "byteLength": {j_len} }},
    {{ "buffer": 0, "byteOffset": {w_off}, "byteLength": {w_len} }},
    {{ "buffer": 0, "byteOffset": {idx_off}, "byteLength": {idx_len} }},
    {{ "buffer": 0, "byteOffset": {ibm_off}, "byteLength": {ibm_len} }},
    {{ "buffer": 0, "byteOffset": {t_off}, "byteLength": {t_len} }},
    {{ "buffer": 0, "byteOffset": {r_off}, "byteLength": {r_len} }}
  ],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [0.5, 2, 0] }},
    {{ "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3" }},
    {{ "bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC2" }},
    {{ "bufferView": 3, "componentType": 5121, "count": 3, "type": "VEC4" }},
    {{ "bufferView": 4, "componentType": 5126, "count": 3, "type": "VEC4" }},
    {{ "bufferView": 5, "componentType": 5123, "count": 3, "type": "SCALAR" }},
    {{ "bufferView": 6, "componentType": 5126, "count": 2, "type": "MAT4" }},
    {{ "bufferView": 7, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1] }},
    {{ "bufferView": 8, "componentType": 5126, "count": 2, "type": "VEC4" }}
  ]
}}"#,
            bin.len()
        );

        let path = dir.join(format!("{name}.gltf"));
        std::fs::write(&path, json).unwrap();
        path
    }

    #[test]
    fn emissive_strength_scales_linear_radiance_and_shadow_indices_weld_seams() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/fps-3d/assets/helmet.glb");
        let mesh = decode_gltf_file(&path).unwrap();
        assert!(
            mesh.sections
                .iter()
                .any(|s| s.emissive_factor[0] > 3.0 && s.embedded_emissive_texture.is_some())
        );
        let mut welded = false;
        for section in &mesh.sections {
            let (positions, indices) = crate::shadow_geometry(section);
            welded |= positions.len() < section.vertices.len();
            assert_eq!(indices.len(), section.indices.len());
            for (&i, &j) in indices.iter().zip(&section.indices) {
                assert_eq!(positions[i as usize], section.vertices[j as usize].position);
            }
        }
        assert!(welded);
    }

    #[test]
    fn gltf_loader_applies_node_hierarchy_flips_negative_winding_and_rejects_lines() {
        let dir = std::env::temp_dir().join("kardyn_render_gltf_hierarchy_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mirrored = write_test_gltf(&dir, "mirrored", 4, [-1.0, 1.0, 1.0]);
        let mut cache = AssetCache::new();
        let (_, mesh) = cache.load_gltf(&mirrored).unwrap();
        assert_eq!(mesh.sections.len(), 1);
        let sec = &mesh.sections[0];
        assert_eq!(sec.vertices.len(), 3);
        assert_eq!(sec.indices.len(), 3);

        // Parent translated x by +10, child mirrored x by -1: vertex (1,0,0) becomes (9,0,0).
        let p0 = Vec3::from_array(sec.vertices[sec.indices[0] as usize].position);
        let p1 = Vec3::from_array(sec.vertices[sec.indices[1] as usize].position);
        let p2 = Vec3::from_array(sec.vertices[sec.indices[2] as usize].position);
        assert!((p0.x - 10.0).abs() < 1e-4);
        // Winding must have been flipped so geometric normal stays +Z.
        let geo_n = (p1 - p0).cross(p2 - p0);
        assert!(
            geo_n.z > 0.5,
            "expected flipped winding +Z normal, got {geo_n:?}"
        );

        // Modifying the external .bin buffer must invalidate the glTF mesh cache and replace in place.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let bin_path = dir.join("mirrored.bin");
        let mut bin = std::fs::read(&bin_path).unwrap();
        // Change first vertex X from 0.0 to 2.0 so mirrored world X becomes 10 - 2 = 8.0.
        bin[0..4].copy_from_slice(&2.0f32.to_le_bytes());
        std::fs::write(&bin_path, &bin).unwrap();
        let (_, mesh_updated) = cache.load_gltf(&mirrored).unwrap();
        assert_eq!(cache.meshes.len(), 1);
        let p0_new = Vec3::from_array(
            mesh_updated.sections[0].vertices[mesh_updated.sections[0].indices[0] as usize]
                .position,
        );
        assert!(
            (p0_new.x - 8.0).abs() < 1e-4,
            "expected updated x=8.0, got {}",
            p0_new.x
        );

        // Non-Triangles mode (LINES = 1) must be rejected explicitly.
        let lines = write_test_gltf(&dir, "lines", 1, [1.0, 1.0, 1.0]);
        assert!(cache.load_gltf(&lines).is_err());

        // Non-uniform scale normal matrix must be inverse-transpose.
        let nm = normal_matrix_from_mat4(Mat4::from_scale(Vec3::new(2.0, 1.0, 1.0)));
        let n = (nm * Vec3::new(1.0, 1.0, 0.0)).normalize();
        assert!(
            n.y > n.x,
            "inverse-transpose should tilt normal toward Y: {n:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gltf_skinned_animation_deforms_vertices_across_time() {
        let dir = std::env::temp_dir().join("kardyn_render_gltf_skin_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let path = write_skinned_test_gltf(&dir, "arm");
        let loaded = decode_gltf_file(&path).unwrap();
        assert_eq!(loaded.animation_names(), vec!["wave".to_string()]);

        // At t = 0.0, tip vertex (index 2) stays at bind pose (0, 2, 0).
        let s0 = loaded.evaluate(Some(&AnimationState {
            clip: Some("wave".into()),
            playing: true,
            looping: false,
            speed: 1.0,
            time: 0.0,
            ..Default::default()
        }));
        let tip0 = Vec3::from_array(s0[0].vertices[2].position);
        assert!(
            (tip0 - Vec3::new(0.0, 2.0, 0.0)).length() < 1e-4,
            "tip0={tip0:?}"
        );

        // At t = 1.0, bone 1 rotated +90 deg around Z at pivot (0,1,0), moving tip (0,2,0) to (-1,1,0).
        let s1 = loaded.evaluate(Some(&AnimationState {
            clip: Some("wave".into()),
            playing: true,
            looping: false,
            speed: 1.0,
            time: 1.0,
            ..Default::default()
        }));
        let tip1 = Vec3::from_array(s1[0].vertices[2].position);
        assert!(
            (tip1 - Vec3::new(-1.0, 1.0, 0.0)).length() < 1e-4,
            "expected tip at (-1, 1, 0), got {tip1:?}"
        );

        // At t = 0.5, halfway (+45 deg): (-sin45, 1 + cos45, 0).
        let s_mid = loaded.evaluate(Some(&AnimationState {
            clip: Some("wave".into()),
            playing: true,
            looping: true,
            speed: 1.0,
            time: 0.5,
            ..Default::default()
        }));
        let tip_mid = Vec3::from_array(s_mid[0].vertices[2].position);
        let expected_mid = Vec3::new(
            -std::f32::consts::FRAC_1_SQRT_2,
            1.0 + std::f32::consts::FRAC_1_SQRT_2,
            0.0,
        );
        assert!(
            (tip_mid - expected_mid).length() < 1e-4,
            "expected midpoint {expected_mid:?}, got {tip_mid:?}"
        );

        // Crossfade halfway between wave(t=1.0) and wave(t=0.0) lands smoothly at midpoint (+45 deg).
        let s_blend = loaded.evaluate(Some(&AnimationState {
            clip: Some("wave".into()),
            playing: true,
            looping: false,
            speed: 1.0,
            time: 0.0,
            previous_clip: Some("wave".into()),
            previous_time: 1.0,
            previous_looping: false,
            blend_elapsed: 0.25,
            blend_duration: 0.5,
            ..Default::default()
        }));
        let tip_blend = Vec3::from_array(s_blend[0].vertices[2].position);
        assert!(
            (tip_blend - expected_mid).length() < 1e-4,
            "expected smooth crossfade midpoint {expected_mid:?}, got {tip_blend:?}"
        );

        // Base vertices bound to joint 0 remain stationary.
        let base1 = Vec3::from_array(s1[0].vertices[0].position);
        assert!(base1.length() < 1e-5);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crossfade_between_clips_and_interrupted_return_matches_gpu_skinning() {
        let dir = std::env::temp_dir().join("kardyn_crossfade_return_test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = write_skinned_test_gltf(&dir, "arm");
        let mut loaded = decode_gltf_file(&path).unwrap();
        let mut second = loaded.animations[0].clone();
        second.name = Some("idle".into());
        second.channels.clear();
        loaded.animations.push(second);
        let wave = AnimationState {
            clip: Some("wave".into()),
            time: 1.0,
            looping: false,
            ..Default::default()
        };
        let fade = AnimationState {
            clip: Some("idle".into()),
            previous_state: Some(Box::new(wave.clone())),
            blend_duration: 1.0,
            blend_elapsed: 0.5,
            ..Default::default()
        };
        let tip = |state: &AnimationState| {
            Vec3::from_array(loaded.evaluate(Some(state))[0].vertices[2].position)
        };
        let middle = tip(&fade);
        assert!(
            (middle
                - Vec3::new(
                    -std::f32::consts::FRAC_1_SQRT_2,
                    1.0 + std::f32::consts::FRAC_1_SQRT_2,
                    0.0
                ))
            .length()
                < 1e-4
        );
        let mut back = AnimationState {
            previous_state: Some(Box::new(fade)),
            blend_duration: 1.0,
            blend_elapsed: 0.0,
            ..wave
        };
        assert!((tip(&back) - middle).length() < 1e-5);
        for progress in [0.0, 0.25, 0.5, 0.75, 1.0] {
            back.blend_elapsed = progress;
            let cpu = tip(&back);
            let matrices = loaded.compute_skin_matrices(Some(&back));
            let gpu = Mat4::from_cols_array_2d(&matrices[0][1])
                .transform_point3(Vec3::new(0.0, 2.0, 0.0));
            assert!((cpu - gpu).length() < 1e-5);
            assert!(cpu.is_finite());
        }
        assert!((tip(&back) - Vec3::new(-1.0, 1.0, 0.0)).length() < 1e-4);
        let rest = &loaded.nodes[1];
        let expected_translation = rest.rest_translation.lerp(Vec3::new(4.0, 6.0, 8.0), 0.5);
        let expected_scale = rest.rest_scale.lerp(Vec3::new(3.0, 5.0, 7.0), 0.5);
        loaded.animations.push(GltfAnimation {
            name: Some("stretch".into()),
            duration: 1.0,
            channels: vec![
                GltfAnimChannel {
                    node_idx: 1,
                    interpolation: AnimInterpolation::Linear,
                    times: vec![0.0],
                    output: AnimChannelOutput::Translation(vec![Vec3::new(4.0, 6.0, 8.0)]),
                },
                GltfAnimChannel {
                    node_idx: 1,
                    interpolation: AnimInterpolation::Linear,
                    times: vec![0.0],
                    output: AnimChannelOutput::Scale(vec![Vec3::new(3.0, 5.0, 7.0)]),
                },
            ],
        });
        let stretch = AnimationState {
            clip: Some("stretch".into()),
            previous_state: Some(Box::new(AnimationState {
                clip: Some("idle".into()),
                ..Default::default()
            })),
            blend_duration: 1.0,
            blend_elapsed: 0.5,
            ..Default::default()
        };
        let locals = loaded.compute_pose_local_matrices(Some(&stretch));
        let (scale, _, translation) = locals[1].to_scale_rotation_translation();
        assert!((translation - expected_translation).length() < 1e-5);
        assert!((scale - expected_scale).length() < 1e-5);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn gltf_rejects_malformed_skin_and_animation_accessors() {
        let dir = std::env::temp_dir().join("kardyn_render_gltf_bad_anim_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let bin = vec![0u8; 256];
        std::fs::write(dir.join("buf.bin"), &bin).unwrap();

        // Out-of-bounds joint index in JOINTS_0 (joint 5 for a 1-joint skin).
        let mut oob_bin = vec![0u8; 256];
        // Put joint index 5 at byte offset 36 (JOINTS_0).
        oob_bin[36] = 5;
        std::fs::write(dir.join("oob.bin"), &oob_bin).unwrap();
        let oob_gltf = dir.join("oob_joint.gltf");
        std::fs::write(
            &oob_gltf,
            r#"{
  "asset": { "version": "2.0" },
  "scene": 0,
  "scenes": [{ "nodes": [0, 1] }],
  "nodes": [{ "mesh": 0, "skin": 0 }, {}],
  "skins": [{ "joints": [1] }],
  "meshes": [{
    "primitives": [{
      "attributes": { "POSITION": 0, "JOINTS_0": 1, "WEIGHTS_0": 2 },
      "mode": 4
    }]
  }],
  "buffers": [{ "uri": "oob.bin", "byteLength": 256 }],
  "bufferViews": [
    { "buffer": 0, "byteOffset": 0, "byteLength": 36 },
    { "buffer": 0, "byteOffset": 36, "byteLength": 12 },
    { "buffer": 0, "byteOffset": 48, "byteLength": 48 }
  ],
  "accessors": [
    { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [0, 0, 0] },
    { "bufferView": 1, "componentType": 5121, "count": 3, "type": "VEC4" },
    { "bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC4" }
  ]
}"#,
        )
        .unwrap();
        let err = decode_gltf_file(&oob_gltf).unwrap_err();
        assert!(
            err.to_string().contains("JOINTS_0 index 5 out of bounds"),
            "unexpected error: {err}"
        );

        // CubicSpline animation with wrong output count (needs 3 * input_count = 6, given 2).
        let bad_spline = dir.join("bad_spline.gltf");
        std::fs::write(
            &bad_spline,
            r#"{
  "asset": { "version": "2.0" },
  "scene": 0,
  "scenes": [{ "nodes": [0] }],
  "nodes": [{ "mesh": 0 }],
  "animations": [{
    "channels": [{ "sampler": 0, "target": { "node": 0, "path": "translation" } }],
    "samplers": [{ "input": 1, "interpolation": "CUBICSPLINE", "output": 2 }]
  }],
  "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 }, "mode": 4 }] }],
  "buffers": [{ "uri": "buf.bin", "byteLength": 256 }],
  "bufferViews": [
    { "buffer": 0, "byteOffset": 0, "byteLength": 36 },
    { "buffer": 0, "byteOffset": 36, "byteLength": 8 },
    { "buffer": 0, "byteOffset": 44, "byteLength": 24 }
  ],
  "accessors": [
    { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [0, 0, 0] },
    { "bufferView": 1, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1] },
    { "bufferView": 2, "componentType": 5126, "count": 2, "type": "VEC3" }
  ]
}"#,
        )
        .unwrap();
        let spline_err = decode_gltf_file(&bad_spline).unwrap_err();
        assert!(
            spline_err.to_string().contains("animation output count"),
            "unexpected spline error: {spline_err}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gltf_rejects_mismatched_uv_count_and_invalidates_percent_encoded_uri() {
        let dir = std::env::temp_dir().join("kardyn_render_gltf_edge_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 1. Malformed glTF with 3 positions but only 2 TEXCOORD_0 entries must return Err (never panic).
        let mut bad_bin = Vec::new();
        for v in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for f in v {
                bad_bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        let uv_offset = bad_bin.len();
        for uv in [[0.0f32, 0.0], [1.0, 0.0]] {
            for f in uv {
                bad_bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        std::fs::write(dir.join("bad_uv.bin"), &bad_bin).unwrap();
        let bad_gltf = dir.join("bad_uv.gltf");
        std::fs::write(
            &bad_gltf,
            format!(
                r#"{{
  "asset": {{ "version": "2.0" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0] }}],
  "nodes": [{{ "mesh": 0 }}],
  "meshes": [{{
    "primitives": [{{
      "attributes": {{ "POSITION": 0, "TEXCOORD_0": 1 }},
      "mode": 4
    }}]
  }}],
  "buffers": [{{ "uri": "bad_uv.bin", "byteLength": {} }}],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": 0, "byteLength": 36 }},
    {{ "buffer": 0, "byteOffset": {}, "byteLength": 16 }}
  ],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0] }},
    {{ "bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC2" }}
  ]
}}"#,
                bad_bin.len(),
                uv_offset
            ),
        )
        .unwrap();

        let mut cache = AssetCache::new();
        let err = cache.load_gltf(&bad_gltf).unwrap_err();
        assert!(
            err.to_string().contains("TEXCOORD_0 count"),
            "unexpected error: {err}"
        );

        // 2. Zero-count TEXCOORD_0 accessor must return AssetDecode instead of panicking in gltf crate.
        let zero_uv_gltf = dir.join("zero_uv.gltf");
        std::fs::write(
            &zero_uv_gltf,
            format!(
                r#"{{
  "asset": {{ "version": "2.0" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0] }}],
  "nodes": [{{ "mesh": 0 }}],
  "meshes": [{{
    "primitives": [{{
      "attributes": {{ "POSITION": 0, "TEXCOORD_0": 1 }},
      "mode": 4
    }}]
  }}],
  "buffers": [{{ "uri": "bad_uv.bin", "byteLength": {} }}],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": 0, "byteLength": 36 }},
    {{ "buffer": 0, "byteOffset": {}, "byteLength": 16 }}
  ],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0] }},
    {{ "bufferView": 1, "componentType": 5126, "count": 0, "type": "VEC2" }}
  ]
}}"#,
                bad_bin.len(),
                uv_offset
            ),
        )
        .unwrap();
        let zero_err = cache.load_gltf(&zero_uv_gltf).unwrap_err();
        assert!(
            zero_err.to_string().contains("zero count"),
            "expected zero-count error, got: {zero_err}"
        );

        // 2b. Zero-count sparse accessor must return AssetDecode instead of panicking.
        let zero_sparse_gltf = dir.join("zero_sparse.gltf");
        std::fs::write(
            &zero_sparse_gltf,
            format!(
                r#"{{
  "asset": {{ "version": "2.0" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0] }}],
  "nodes": [{{ "mesh": 0 }}],
  "meshes": [{{
    "primitives": [{{
      "attributes": {{ "POSITION": 0 }},
      "mode": 4
    }}]
  }}],
  "buffers": [{{ "uri": "bad_uv.bin", "byteLength": {} }}],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": 0, "byteLength": 36 }},
    {{ "buffer": 0, "byteOffset": 0, "byteLength": 4 }},
    {{ "buffer": 0, "byteOffset": 0, "byteLength": 12 }}
  ],
  "accessors": [
    {{
      "bufferView": 0,
      "componentType": 5126,
      "count": 3,
      "type": "VEC3",
      "min": [0, 0, 0],
      "max": [1, 1, 0],
      "sparse": {{
        "count": 0,
        "indices": {{ "bufferView": 1, "componentType": 5123 }},
        "values": {{ "bufferView": 2 }}
      }}
    }}
  ]
}}"#,
                bad_bin.len()
            ),
        )
        .unwrap();
        let sparse_err = cache.load_gltf(&zero_sparse_gltf).unwrap_err();
        assert!(
            sparse_err
                .to_string()
                .contains("sparse accessor has zero count"),
            "expected sparse zero-count error, got: {sparse_err}"
        );

        // 3. Percent-encoded buffer URI (`my%20mesh.bin` resolves to `my mesh.bin`) must invalidate cache on edit.
        let mut sp_bin = Vec::new();
        for v in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for f in v {
                sp_bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        let sp_bin_path = dir.join("my mesh.bin");
        std::fs::write(&sp_bin_path, &sp_bin).unwrap();
        let sp_gltf = dir.join("spaced.gltf");
        std::fs::write(
            &sp_gltf,
            format!(
                r#"{{
  "asset": {{ "version": "2.0" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0] }}],
  "nodes": [{{ "mesh": 0 }}],
  "meshes": [{{
    "primitives": [{{
      "attributes": {{ "POSITION": 0 }},
      "mode": 4
    }}]
  }}],
  "buffers": [{{ "uri": "my%20mesh.bin", "byteLength": {} }}],
  "bufferViews": [{{ "buffer": 0, "byteOffset": 0, "byteLength": 36 }}],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0] }}
  ]
}}"#,
                sp_bin.len()
            ),
        )
        .unwrap();

        let (_, m1) = cache.load_gltf(&sp_gltf).unwrap();
        assert!((m1.sections[0].vertices[0].position[0] - 0.0).abs() < 1e-4);

        std::thread::sleep(std::time::Duration::from_millis(20));
        sp_bin[0..4].copy_from_slice(&3.5f32.to_le_bytes());
        std::fs::write(&sp_bin_path, &sp_bin).unwrap();
        let (_, m2) = cache.load_gltf(&sp_gltf).unwrap();
        assert!(
            (m2.sections[0].vertices[0].position[0] - 3.5).abs() < 1e-4,
            "percent-encoded external buffer change must invalidate glTF cache"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Runtime texture (PNG) and 3D mesh (glTF/GLB) asset loader with canonical path + mtime caching.

use crate::RenderError;
use crate::mesh::Vertex;
use glam::{Mat3, Mat4, Vec3};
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

/// One material-homogeneous triangle section inside a loaded glTF asset.
#[derive(Debug, Clone)]
pub struct MeshSection {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub embedded_texture: Option<Arc<RgbaImage>>,
}

/// Decoded glTF/GLB asset preserving scene hierarchy transforms and per-primitive materials.
#[derive(Debug, Clone)]
pub struct LoadedMesh {
    pub sections: Vec<MeshSection>,
}

/// Stable asset fingerprint combining canonical path and modification timestamps
/// (including external glTF buffer/image URIs).
pub type AssetStamp = (PathBuf, u64);

/// In-memory cache of loaded textures and glTF meshes keyed by canonical path.
/// Updated files replace their previous cached generation in place.
#[derive(Debug, Default)]
pub struct AssetCache {
    textures: HashMap<PathBuf, (u64, Arc<RgbaImage>)>,
    meshes: HashMap<PathBuf, (u64, Vec<PathBuf>, Arc<LoadedMesh>)>,
}

impl AssetCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn load_png(&mut self, path: &Path) -> Result<(AssetStamp, Arc<RgbaImage>), RenderError> {
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let stamp = mtime_fingerprint(&[canonical.as_path()]);
        if let Some((cached_stamp, cached_img)) = self.textures.get(&canonical)
            && *cached_stamp == stamp
        {
            return Ok(((canonical, stamp), cached_img.clone()));
        }
        let img = Arc::new(decode_png_file(&canonical)?);
        self.textures
            .insert(canonical.clone(), (stamp, img.clone()));
        Ok(((canonical, stamp), img))
    }

    pub fn load_gltf(&mut self, path: &Path) -> Result<(AssetStamp, Arc<LoadedMesh>), RenderError> {
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some((cached_stamp, deps, cached_mesh)) = self.meshes.get(&canonical) {
            let mut dep_refs: Vec<&Path> = Vec::with_capacity(deps.len() + 1);
            dep_refs.push(canonical.as_path());
            for d in deps {
                dep_refs.push(d.as_path());
            }
            let cur_stamp = mtime_fingerprint(&dep_refs);
            if *cached_stamp == cur_stamp {
                return Ok(((canonical, cur_stamp), cached_mesh.clone()));
            }
        }
        let (mesh, deps) = decode_gltf_file_with_deps(&canonical)?;
        let mut dep_refs: Vec<&Path> = Vec::with_capacity(deps.len() + 1);
        dep_refs.push(canonical.as_path());
        for d in &deps {
            dep_refs.push(d.as_path());
        }
        let stamp = mtime_fingerprint(&dep_refs);
        let mesh = Arc::new(mesh);
        self.meshes
            .insert(canonical.clone(), (stamp, deps, mesh.clone()));
        Ok(((canonical, stamp), mesh))
    }
}

fn mtime_fingerprint(paths: &[&Path]) -> u64 {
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
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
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

pub fn decode_gltf_file(path: &Path) -> Result<LoadedMesh, RenderError> {
    decode_gltf_file_with_deps(path).map(|(m, _)| m)
}

fn decode_gltf_file_with_deps(path: &Path) -> Result<(LoadedMesh, Vec<PathBuf>), RenderError> {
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

    let mut sections = Vec::new();

    let mut visited_any_node = false;
    if let Some(scene) = doc.default_scene().or_else(|| doc.scenes().next()) {
        for root_node in scene.nodes() {
            visited_any_node = true;
            collect_gltf_node(
                &root_node,
                Mat4::IDENTITY,
                &buffers,
                &decoded_images,
                &label,
                &mut sections,
            )?;
        }
    }

    if !visited_any_node {
        for mesh in doc.meshes() {
            append_gltf_mesh(
                &mesh,
                Mat4::IDENTITY,
                &buffers,
                &decoded_images,
                &label,
                &mut sections,
            )?;
        }
    }

    if sections.is_empty() {
        return Err(RenderError::AssetDecode(format!(
            "{label}: glTF contained no renderable triangle primitives"
        )));
    }

    Ok((LoadedMesh { sections }, external_deps))
}

fn collect_gltf_node(
    node: &gltf::Node<'_>,
    parent_mat: Mat4,
    buffers: &[gltf::buffer::Data],
    images: &[Arc<RgbaImage>],
    label: &str,
    sections: &mut Vec<MeshSection>,
) -> Result<(), RenderError> {
    let local = Mat4::from_cols_array_2d(&node.transform().matrix());
    let world = parent_mat * local;
    if let Some(mesh) = node.mesh() {
        append_gltf_mesh(&mesh, world, buffers, images, label, sections)?;
    }
    for child in node.children() {
        collect_gltf_node(&child, world, buffers, images, label, sections)?;
    }
    Ok(())
}

fn append_gltf_mesh(
    mesh: &gltf::Mesh<'_>,
    world: Mat4,
    buffers: &[gltf::buffer::Data],
    images: &[Arc<RgbaImage>],
    label: &str,
    sections: &mut Vec<MeshSection>,
) -> Result<(), RenderError> {
    let normal_mat = normal_matrix_from_mat4(world);
    let flip_winding = world.determinant() < 0.0;

    for prim in mesh.primitives() {
        if prim.mode() != gltf::mesh::Mode::Triangles {
            return Err(RenderError::AssetDecode(format!(
                "{label}: unsupported glTF primitive mode {:?} (only Triangles supported)",
                prim.mode()
            )));
        }

        let pbr = prim.material().pbr_metallic_roughness();
        let base_color = pbr.base_color_factor();
        let metallic = pbr.metallic_factor();
        let roughness = pbr.roughness_factor().clamp(0.04, 1.0);
        let base_color_tex_info = pbr.base_color_texture();
        let uv_set = base_color_tex_info
            .as_ref()
            .map(|ti| ti.tex_coord())
            .unwrap_or(0);
        let embedded_texture =
            base_color_tex_info.and_then(|ti| images.get(ti.texture().source().index()).cloned());

        // Validate all accessor counts and byte bounds BEFORE constructing gltf crate iterators,
        // because zero-count or truncated accessors can panic inside the gltf iterator helpers.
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
        let positions: Vec<[f32; 3]> = pos_iter.collect();
        let normals: Option<Vec<[f32; 3]>> = reader.read_normals().map(|it| it.collect());
        if let Some(ref norms) = normals
            && norms.len() != positions.len()
        {
            return Err(RenderError::AssetDecode(format!(
                "{label}: glTF NORMAL count ({}) does not match POSITION count ({})",
                norms.len(),
                positions.len()
            )));
        }
        let uvs: Vec<[f32; 2]> = match reader.read_tex_coords(uv_set) {
            Some(it) => {
                let collected: Vec<[f32; 2]> = it.into_f32().collect();
                if collected.len() != positions.len() {
                    return Err(RenderError::AssetDecode(format!(
                        "{label}: glTF TEXCOORD_{uv_set} count ({}) does not match POSITION count ({})",
                        collected.len(),
                        positions.len()
                    )));
                }
                collected
            }
            None => vec![[0.0, 0.0]; positions.len()],
        };

        let prim_indices: Vec<u32> = match reader.read_indices() {
            Some(it) => it.into_u32().collect(),
            None => (0..positions.len() as u32).collect(),
        };
        if !prim_indices.len().is_multiple_of(3) {
            return Err(RenderError::AssetDecode(format!(
                "{label}: glTF triangle index count ({}) is not a multiple of 3",
                prim_indices.len()
            )));
        }
        if let Some(&oob) = prim_indices
            .iter()
            .find(|&&idx| (idx as usize) >= positions.len())
        {
            return Err(RenderError::AssetDecode(format!(
                "{label}: glTF vertex index {oob} out of bounds for {} positions",
                positions.len()
            )));
        }

        let mut vertices = Vec::new();
        let mut indices = Vec::new();

        if let Some(norms) = normals {
            for i in 0..positions.len() {
                let p = world.transform_point3(Vec3::from_array(positions[i]));
                let n = (normal_mat * Vec3::from_array(norms[i])).normalize_or(Vec3::Y);
                vertices.push(Vertex {
                    position: p.to_array(),
                    normal: n.to_array(),
                    uv: uvs[i],
                    color: base_color,
                    material: [metallic, roughness],
                });
            }
            for tri in prim_indices.as_chunks::<3>().0 {
                if flip_winding {
                    indices.extend_from_slice(&[tri[0], tri[2], tri[1]]);
                } else {
                    indices.extend_from_slice(tri);
                }
            }
        } else {
            for tri in prim_indices.as_chunks::<3>().0 {
                let (i0, i1, i2) = if flip_winding {
                    (tri[0] as usize, tri[2] as usize, tri[1] as usize)
                } else {
                    (tri[0] as usize, tri[1] as usize, tri[2] as usize)
                };
                if i0 >= positions.len() || i1 >= positions.len() || i2 >= positions.len() {
                    continue;
                }
                let p0 = world.transform_point3(Vec3::from_array(positions[i0]));
                let p1 = world.transform_point3(Vec3::from_array(positions[i1]));
                let p2 = world.transform_point3(Vec3::from_array(positions[i2]));
                let n = (p1 - p0).cross(p2 - p0).normalize_or(Vec3::Y).to_array();
                let base = vertices.len() as u32;
                vertices.push(Vertex {
                    position: p0.to_array(),
                    normal: n,
                    uv: uvs[i0],
                    color: base_color,
                    material: [metallic, roughness],
                });
                vertices.push(Vertex {
                    position: p1.to_array(),
                    normal: n,
                    uv: uvs[i1],
                    color: base_color,
                    material: [metallic, roughness],
                });
                vertices.push(Vertex {
                    position: p2.to_array(),
                    normal: n,
                    uv: uvs[i2],
                    color: base_color,
                    material: [metallic, roughness],
                });
                indices.extend_from_slice(&[base, base + 1, base + 2]);
            }
        }

        if !indices.is_empty() {
            sections.push(MeshSection {
                vertices,
                indices,
                embedded_texture,
            });
        }
    }
    Ok(())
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
        while bin.len() % 4 != 0 {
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

        // Parent translated x by +10, child mirrored x by -1: vertex (1,0,0) -> (9,0,0).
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
        // Change first vertex X from 0.0 to 2.0 -> mirrored world X becomes 10 - 2 = 8.0.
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

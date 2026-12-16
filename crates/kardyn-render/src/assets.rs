//! Runtime texture (PNG) and 3D mesh (glTF/GLB) asset loader and cache.

use crate::mesh::Vertex;
use crate::RenderError;
use glam::Vec3;
use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

/// Decoded RGBA8 image stored in CPU memory.
#[derive(Debug, Clone)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Decoded triangle mesh loaded from a `.gltf` or `.glb` file.
#[derive(Debug, Clone)]
pub struct LoadedMesh {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub embedded_texture: Option<RgbaImage>,
}

/// In-memory cache of loaded textures and glTF meshes keyed by resolved path.
#[derive(Debug, Default)]
pub struct AssetCache {
    textures: HashMap<PathBuf, RgbaImage>,
    meshes: HashMap<PathBuf, LoadedMesh>,
}

impl AssetCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn load_png(&mut self, path: &Path) -> Result<&RgbaImage, RenderError> {
        let key = path.to_path_buf();
        if !self.textures.contains_key(&key) {
            let img = decode_png_file(path)?;
            self.textures.insert(key.clone(), img);
        }
        Ok(&self.textures[&key])
    }

    pub fn load_gltf(&mut self, path: &Path) -> Result<&LoadedMesh, RenderError> {
        let key = path.to_path_buf();
        if !self.meshes.contains_key(&key) {
            let mesh = decode_gltf_file(path)?;
            self.meshes.insert(key.clone(), mesh);
        }
        Ok(&self.meshes[&key])
    }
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
    let (doc, buffers, images) = gltf::import(path)
        .map_err(|e| RenderError::AssetDecode(format!("{}: {e}", path.display())))?;

    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut embedded_texture: Option<RgbaImage> = None;

    for mesh in doc.meshes() {
        for prim in mesh.primitives() {
            let reader = prim.reader(|buf| Some(&buffers[buf.index()]));
            let Some(pos_iter) = reader.read_positions() else {
                continue;
            };
            let positions: Vec<[f32; 3]> = pos_iter.collect();
            let normals: Option<Vec<[f32; 3]>> =
                reader.read_normals().map(|it| it.collect());
            let uvs: Vec<[f32; 2]> = reader
                .read_tex_coords(0)
                .map(|it| it.into_f32().collect())
                .unwrap_or_else(|| vec![[0.0, 0.0]; positions.len()]);

            let pbr = prim.material().pbr_metallic_roughness();
            let base_color = pbr.base_color_factor();
            let metallic = pbr.metallic_factor();
            let roughness = pbr.roughness_factor().clamp(0.04, 1.0);

            if embedded_texture.is_none()
                && let Some(tex_info) = pbr.base_color_texture()
            {
                let img_idx = tex_info.texture().source().index();
                if let Some(img) = images.get(img_idx) {
                    embedded_texture = Some(gltf_image_to_rgba(img));
                }
            }

            let prim_indices: Vec<u32> = match reader.read_indices() {
                Some(it) => it.into_u32().collect(),
                None => (0..positions.len() as u32).collect(),
            };

            if let Some(norms) = normals {
                let base = vertices.len() as u32;
                for i in 0..positions.len() {
                    vertices.push(Vertex {
                        position: positions[i],
                        normal: norms[i],
                        uv: uvs[i],
                        color: base_color,
                        material: [metallic, roughness],
                    });
                }
                for idx in prim_indices {
                    indices.push(base + idx);
                }
            } else {
                // Compute flat normals per triangle when the glTF asset omits normals.
                for tri in prim_indices.as_chunks::<3>().0 {
                    let i0 = tri[0] as usize;
                    let i1 = tri[1] as usize;
                    let i2 = tri[2] as usize;
                    if i0 >= positions.len() || i1 >= positions.len() || i2 >= positions.len() {
                        continue;
                    }
                    let p0 = Vec3::from_array(positions[i0]);
                    let p1 = Vec3::from_array(positions[i1]);
                    let p2 = Vec3::from_array(positions[i2]);
                    let n = (p1 - p0).cross(p2 - p0).normalize_or(Vec3::Y).to_array();
                    let base = vertices.len() as u32;
                    vertices.push(Vertex {
                        position: positions[i0],
                        normal: n,
                        uv: uvs[i0],
                        color: base_color,
                        material: [metallic, roughness],
                    });
                    vertices.push(Vertex {
                        position: positions[i1],
                        normal: n,
                        uv: uvs[i1],
                        color: base_color,
                        material: [metallic, roughness],
                    });
                    vertices.push(Vertex {
                        position: positions[i2],
                        normal: n,
                        uv: uvs[i2],
                        color: base_color,
                        material: [metallic, roughness],
                    });
                    indices.extend_from_slice(&[base, base + 1, base + 2]);
                }
            }
        }
    }

    if vertices.is_empty() {
        return Err(RenderError::AssetDecode(format!(
            "{}: glTF contained no renderable mesh primitives",
            path.display()
        )));
    }

    Ok(LoadedMesh {
        vertices,
        indices,
        embedded_texture,
    })
}

fn gltf_image_to_rgba(img: &gltf::image::Data) -> RgbaImage {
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
        _ => vec![255u8; (img.width * img.height * 4) as usize],
    };
    RgbaImage {
        width: img.width,
        height: img.height,
        pixels,
    }
}

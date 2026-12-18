//! External 2D BC7 materials. Preserve the authored mip chain on every adapter.
use super::{RenderError, RgbaImage};
use std::sync::Arc;
use wgpu::util::DeviceExt;

#[derive(Clone)]
pub(crate) enum MaterialImage {
    Rgba(Arc<RgbaImage>),
    Bc7(Arc<Bc7>),
}

#[derive(Debug)]
pub(crate) struct Bc7 {
    width: u32,
    height: u32,
    levels: u32,
    pub srgb: bool,
    blocks: Vec<u8>,
}

impl Bc7 {
    pub fn parse(data: &[u8]) -> Result<Self, String> {
        let reader = ktx2::Reader::new(data).map_err(|e| e.to_string())?;
        let h = reader.header();
        let srgb = match h.format {
            Some(ktx2::Format::BC7_SRGB_BLOCK) => true,
            Some(ktx2::Format::BC7_UNORM_BLOCK) => false,
            _ => return Err("expected BC7 sRGB or UNORM".into()),
        };
        let (width, height) = (h.pixel_width, h.pixel_height);
        if width == 0
            || height == 0
            || h.layer_count != 0
            || h.face_count != 1
            || h.pixel_depth != 0
            || h.type_size != 1
            || h.supercompression_scheme.is_some()
            || h.level_count == 0
            || h.level_count > width.max(height).ilog2() + 1
        {
            return Err("expected a single 2D BC7 texture without supercompression".into());
        }
        let mut blocks = Vec::new();
        for (i, level) in reader.levels().enumerate() {
            let x = (width >> i).max(1).div_ceil(4);
            let y = (height >> i).max(1).div_ceil(4);
            let expected = (u64::from(x) * u64::from(y)).checked_mul(16);
            if expected != Some(level.data.len() as u64)
                || expected != Some(level.uncompressed_byte_length)
            {
                return Err(format!("invalid BC7 mip {i} length"));
            }
            blocks.extend_from_slice(level.data);
        }
        Ok(Self {
            width,
            height,
            levels: h.level_count,
            srgb,
            blocks,
        })
    }

    fn decode(&self) -> Vec<u8> {
        let mut rgba = Vec::new();
        let mut blocks = self.blocks.as_chunks::<16>().0.iter();
        for i in 0..self.levels {
            let w = (self.width >> i).max(1) as usize;
            let h = (self.height >> i).max(1) as usize;
            let start = rgba.len();
            rgba.resize(start + w * h * 4, 0);
            for y in (0..h).step_by(4) {
                for x in (0..w).step_by(4) {
                    let mut tile = [0; 64];
                    bcdec_rs::bc7(blocks.next().unwrap(), &mut tile, 16);
                    let bytes = (w - x).min(4) * 4;
                    for row in 0..(h - y).min(4) {
                        let offset = start + ((y + row) * w + x) * 4;
                        rgba[offset..offset + bytes]
                            .copy_from_slice(&tile[row * 16..row * 16 + bytes]);
                    }
                }
            }
        }
        rgba
    }

    pub fn upload(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: &str,
    ) -> Result<wgpu::TextureView, RenderError> {
        if self.width.max(self.height) > device.limits().max_texture_dimension_2d {
            return Err(RenderError::AssetDecode(format!(
                "{key} exceeds device texture limits"
            )));
        }
        let native = device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
            && self.width.is_multiple_of(4)
            && self.height.is_multiple_of(4);
        let format = match (native, self.srgb) {
            (true, true) => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
            (true, false) => wgpu::TextureFormat::Bc7RgbaUnorm,
            (false, true) => wgpu::TextureFormat::Rgba8UnormSrgb,
            (false, false) => wgpu::TextureFormat::Rgba8Unorm,
        };
        let decoded;
        let data = if native {
            &self.blocks
        } else {
            decoded = self.decode();
            &decoded
        };
        let tex = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some(key),
                size: wgpu::Extent3d {
                    width: self.width,
                    height: self.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: self.levels,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::util::TextureDataOrder::MipMajor,
            data,
        );
        Ok(tex.create_view(&Default::default()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Four mips stored smallest first. Each level has a different solid red value.
    fn fixture(width: u32, srgb: bool) -> Vec<u8> {
        let mut bytes = vec![0; 336];
        bytes[..12].copy_from_slice(b"\xabKTX 20\xbb\r\n\x1a\n");
        for (i, word) in [
            if srgb { 146u32 } else { 145 },
            1,
            width,
            8,
            0,
            0,
            1,
            4,
            0,
            176,
            44,
        ]
        .into_iter()
        .enumerate()
        {
            bytes[12 + i * 4..16 + i * 4].copy_from_slice(&word.to_le_bytes());
        }
        bytes[176..196].copy_from_slice(&[
            44,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            2,
            0,
            40,
            0,
            134,
            1,
            if srgb { 2 } else { 1 },
            0,
            3,
            3,
            0,
            0,
        ]);
        bytes[196] = 16;
        bytes[206] = 127;
        bytes[216..220].fill(255);
        for (i, offset) in [272, 256, 240, 224].into_iter().enumerate() {
            let size = if i == 0 { 64 } else { 16 };
            let index = ktx2::LevelIndex {
                byte_offset: offset as u64,
                byte_length: size as u64,
                uncompressed_byte_length: size as u64,
            };
            bytes[80 + 24 * i..104 + 24 * i].copy_from_slice(&index.as_bytes());
            let red = (i as u128 + 1) * 16;
            let block = 64u128 | red << 7 | red << 14 | 127 << 49 | 127 << 56;
            for chunk in bytes[offset..offset + size].as_chunks_mut::<16>().0 {
                chunk.copy_from_slice(&block.to_le_bytes());
            }
        }
        bytes
    }

    #[test]
    fn preserves_mip_order_crops_edge_blocks_and_rejects_bad_lengths() {
        let mut data = fixture(7, false);
        let tex = Bc7::parse(&data).unwrap();
        let rgba = tex.decode();
        assert_eq!(rgba.len(), (56 + 12 + 2 + 1) * 4);
        for (i, pixel) in [0, 56, 68, 70].into_iter().enumerate() {
            assert_eq!(rgba[pixel * 4], 32 * (i as u8 + 1));
        }
        data[88] = 48;
        assert!(Bc7::parse(&data).is_err());
        assert!(Bc7::parse(&data[..100]).is_err());
    }

    #[test]
    fn uploads_authored_mips_and_counts_physical_blocks() {
        let mut renderer = crate::HeadlessRenderer::new().unwrap();
        let native = renderer
            .core
            .device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
        let mut total = 0;
        for (width, srgb, key) in [(8, true, "albedo"), (7, false, "normal")] {
            let img = MaterialImage::Bc7(Arc::new(Bc7::parse(&fixture(width, srgb)).unwrap()));
            renderer
                .core
                .ensure_gpu_texture(key, srgb, 1, &img)
                .unwrap();
            let map = if srgb {
                &renderer.core.gpu_srgb_textures
            } else {
                &renderer.core.gpu_linear_textures
            };
            let texture = map[key].1.texture();
            assert_eq!(texture.mip_level_count(), 4);
            assert_eq!(
                texture.format(),
                match (srgb, native) {
                    (true, true) => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
                    (true, false) => wgpu::TextureFormat::Rgba8UnormSrgb,
                    _ => wgpu::TextureFormat::Rgba8Unorm,
                }
            );
            assert_eq!(texture.format().is_compressed(), native && width == 8);
            total += match (width, native) {
                (8, true) => 112,
                (8, false) => 340,
                _ => 284,
            };
            assert_eq!(renderer.material_texture_bytes(), total);
            assert!(
                renderer
                    .core
                    .ensure_gpu_texture(key, !srgb, 1, &img)
                    .is_err()
            );
        }
    }
}

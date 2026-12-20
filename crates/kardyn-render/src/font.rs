//! Anti-aliased TrueType font atlas (`fontdue`) and screen-space HUD geometry builders.

mod menu;
use bytemuck::{Pod, Zeroable};
use fontdue::{Font, FontSettings};
use kardyn_core::menu::Bounds;
use kardyn_core::{HudItem, TextAlign};
use std::collections::HashMap;

const EMBEDDED_FONT_BYTES: &[u8] = include_bytes!("../assets/LiberationSans-Regular.ttf");
const ATLAS_SIZE: u32 = 512;
const ATLAS_RASTER_PX: f32 = 40.0;
const SOLID_UV: [f32; 2] = [1.5 / ATLAS_SIZE as f32, 1.5 / ATLAS_SIZE as f32];

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct HudVertex {
    pub pos_ndc: [f32; 2],
    pub color: [f32; 4],
    pub uv: [f32; 2],
}

#[derive(Debug, Clone, Copy)]
struct AtlasGlyph {
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
    width: f32,
    height: f32,
    xmin: f32,
    ymin: f32,
    advance_width: f32,
}

/// Pre-rasterized `R8Unorm` TrueType glyph atlas for crisp anti-aliased HUD text and solid UI shapes.
pub struct FontAtlas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    ascent: f32,
    line_height: f32,
    glyphs: HashMap<char, AtlasGlyph>,
}

impl FontAtlas {
    /// Build the default embedded Liberation Sans TrueType atlas (ASCII 32..=126).
    pub fn embedded_default() -> Self {
        Self::from_ttf_bytes(EMBEDDED_FONT_BYTES).expect("embedded LiberationSans TTF is valid")
    }

    /// Rasterize ASCII printable characters from TTF/OTF font bytes into a single `R8Unorm` atlas.
    pub fn from_ttf_bytes(bytes: &[u8]) -> Result<Self, String> {
        let font = Font::from_bytes(bytes, FontSettings::default())
            .map_err(|e| format!("failed to parse TTF/OTF font: {e}"))?;
        let line_metrics = font.horizontal_line_metrics(ATLAS_RASTER_PX);
        let ascent = line_metrics
            .map(|m| m.ascent)
            .unwrap_or(ATLAS_RASTER_PX * 0.8);
        let line_height = line_metrics
            .map(|m| m.new_line_size)
            .unwrap_or(ATLAS_RASTER_PX * 1.2);

        let size = ATLAS_SIZE as usize;
        let mut pixels = vec![0u8; size * size];
        // Reserve top-left 4x4 texel block as solid white (255) for untextured HUD rects, panels, and bars.
        for y in 0..4 {
            for x in 0..4 {
                pixels[y * size + x] = 255;
            }
        }

        let pad = 2usize;
        let mut pen_x = 6usize;
        let mut pen_y = 2usize;
        let mut row_h = 4usize;
        let mut glyphs = HashMap::with_capacity(96);

        for code in 32u8..=126u8 {
            let ch = code as char;
            let (metrics, bitmap) = font.rasterize(ch, ATLAS_RASTER_PX);
            let gw = metrics.width;
            let gh = metrics.height;

            if gw == 0 || gh == 0 {
                glyphs.insert(
                    ch,
                    AtlasGlyph {
                        u0: 0.0,
                        v0: 0.0,
                        u1: 0.0,
                        v1: 0.0,
                        width: 0.0,
                        height: 0.0,
                        xmin: metrics.xmin as f32,
                        ymin: metrics.ymin as f32,
                        advance_width: metrics.advance_width,
                    },
                );
                continue;
            }

            if pen_x + gw + pad >= size {
                pen_x = pad;
                pen_y += row_h + pad;
                row_h = 0;
            }
            if pen_x + gw + pad >= size || pen_y + gh + pad >= size {
                return Err("ASCII glyphs exceed the 512x512 HUD atlas".into());
            }

            for row in 0..gh {
                let dst = (pen_y + row) * size + pen_x;
                let src = row * gw;
                pixels[dst..dst + gw].copy_from_slice(&bitmap[src..src + gw]);
            }

            let inv = 1.0 / ATLAS_SIZE as f32;
            glyphs.insert(
                ch,
                AtlasGlyph {
                    u0: pen_x as f32 * inv,
                    v0: pen_y as f32 * inv,
                    u1: (pen_x + gw) as f32 * inv,
                    v1: (pen_y + gh) as f32 * inv,
                    width: gw as f32,
                    height: gh as f32,
                    xmin: metrics.xmin as f32,
                    ymin: metrics.ymin as f32,
                    advance_width: metrics.advance_width,
                },
            );

            pen_x += gw + pad;
            row_h = row_h.max(gh);
        }

        Ok(Self {
            width: ATLAS_SIZE,
            height: ATLAS_SIZE,
            pixels,
            ascent,
            line_height,
            glyphs,
        })
    }

    fn line(
        &self,
        text: &str,
        mut x: f32,
        top: f32,
        scale: f32,
        mut emit: impl FnMut(Bounds, &AtlasGlyph),
    ) {
        let baseline = top + self.ascent * scale;
        for ch in text.chars() {
            let Some(g) = self.glyphs.get(&ch).or_else(|| self.glyphs.get(&'?')) else {
                continue;
            };
            if g.width > 0. && g.height > 0. {
                emit(
                    Bounds {
                        x: x + g.xmin * scale,
                        y: baseline - (g.height + g.ymin) * scale,
                        w: g.width * scale,
                        h: g.height * scale,
                    },
                    g,
                );
            }
            x += g.advance_width * scale;
        }
    }

    /// Measure a single line's advance width in pixels at the given scale factor relative to `ATLAS_RASTER_PX`.
    fn measure_line_px(&self, line: &str, glyph_scale: f32) -> f32 {
        let mut width = 0.0f32;
        for ch in line.chars() {
            if let Some(g) = self.glyphs.get(&ch).or_else(|| self.glyphs.get(&'?')) {
                width += g.advance_width * glyph_scale;
            }
        }
        width
    }
}

/// Build a fullscreen NDC quad interpolating smoothly from `horizon` (bottom) to `top` (zenith).
pub fn build_sky_quad(top: [f32; 3], horizon: [f32; 3]) -> ([HudVertex; 4], [u32; 6]) {
    let top_c = [top[0], top[1], top[2], 1.0];
    let hor_c = [horizon[0], horizon[1], horizon[2], 1.0];
    let verts = [
        HudVertex {
            pos_ndc: [-1.0, -1.0],
            color: hor_c,
            uv: SOLID_UV,
        },
        HudVertex {
            pos_ndc: [1.0, -1.0],
            color: hor_c,
            uv: SOLID_UV,
        },
        HudVertex {
            pos_ndc: [1.0, 1.0],
            color: top_c,
            uv: SOLID_UV,
        },
        HudVertex {
            pos_ndc: [-1.0, 1.0],
            color: top_c,
            uv: SOLID_UV,
        },
    ];
    (verts, [0, 1, 2, 0, 2, 3])
}

/// Convert [`HudItem`] overlay commands (normalized `[0..1, 0..1]` top-left coordinates)
/// into screen-space NDC triangle geometry backed by [`FontAtlas`].
pub fn build_hud_geometry(
    items: &[HudItem],
    width: u32,
    height: u32,
    atlas: &FontAtlas,
) -> (Vec<HudVertex>, Vec<u32>) {
    let mut verts = Vec::new();
    let mut indices = Vec::new();
    let w_f = width.max(1) as f32;
    let h_f = height.max(1) as f32;

    let push_quad = |verts: &mut Vec<HudVertex>,
                     indices: &mut Vec<u32>,
                     px: f32,
                     py: f32,
                     pw: f32,
                     ph: f32,
                     color: [f32; 4],
                     uv0: [f32; 2],
                     uv1: [f32; 2]| {
        if pw <= 0.0 || ph <= 0.0 || color[3] <= 0.0 {
            return;
        }
        let x0 = (px / w_f) * 2.0 - 1.0;
        let x1 = ((px + pw) / w_f) * 2.0 - 1.0;
        let y0 = 1.0 - (py / h_f) * 2.0;
        let y1 = 1.0 - ((py + ph) / h_f) * 2.0;
        let base = verts.len() as u32;
        verts.extend_from_slice(&[
            HudVertex {
                pos_ndc: [x0, y1],
                color,
                uv: [uv0[0], uv1[1]],
            },
            HudVertex {
                pos_ndc: [x1, y1],
                color,
                uv: [uv1[0], uv1[1]],
            },
            HudVertex {
                pos_ndc: [x1, y0],
                color,
                uv: [uv1[0], uv0[1]],
            },
            HudVertex {
                pos_ndc: [x0, y0],
                color,
                uv: [uv0[0], uv0[1]],
            },
        ]);
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    };

    let push_solid_rect = |verts: &mut Vec<HudVertex>,
                           indices: &mut Vec<u32>,
                           px: f32,
                           py: f32,
                           pw: f32,
                           ph: f32,
                           color: [f32; 4]| {
        push_quad(verts, indices, px, py, pw, ph, color, SOLID_UV, SOLID_UV);
    };

    for item in items {
        match item {
            HudItem::Menu { state } => {
                menu::paint(state, width, height, atlas, |r, color, uv0, uv1| {
                    push_quad(
                        &mut verts,
                        &mut indices,
                        r.x,
                        r.y,
                        r.w,
                        r.h,
                        color,
                        uv0,
                        uv1,
                    );
                })
            }
            HudItem::Rect { x, y, w, h, color } => {
                push_solid_rect(
                    &mut verts,
                    &mut indices,
                    x * w_f,
                    y * h_f,
                    w * w_f,
                    h * h_f,
                    *color,
                );
            }
            HudItem::Panel {
                x,
                y,
                w,
                h,
                fill_color,
                border_color,
                border_px,
            } => {
                let px = (x * w_f).round();
                let py = (y * h_f).round();
                let pw = (w * w_f).round();
                let ph = (h * h_f).round();
                push_solid_rect(&mut verts, &mut indices, px, py, pw, ph, *fill_color);
                let b = border_px.clamp(0.0, 24.0).round();
                if b > 0.0 && border_color[3] > 0.0 {
                    // Top, bottom, left, right border strips.
                    push_solid_rect(&mut verts, &mut indices, px, py, pw, b, *border_color);
                    push_solid_rect(
                        &mut verts,
                        &mut indices,
                        px,
                        py + ph - b,
                        pw,
                        b,
                        *border_color,
                    );
                    push_solid_rect(
                        &mut verts,
                        &mut indices,
                        px,
                        py + b,
                        b,
                        (ph - 2.0 * b).max(0.0),
                        *border_color,
                    );
                    push_solid_rect(
                        &mut verts,
                        &mut indices,
                        px + pw - b,
                        py + b,
                        b,
                        (ph - 2.0 * b).max(0.0),
                        *border_color,
                    );
                }
            }
            HudItem::Bar {
                x,
                y,
                w,
                h,
                value,
                bg_color,
                fill_color,
            } => {
                let px = x * w_f;
                let py = y * h_f;
                let pw = w * w_f;
                let ph = h * h_f;
                push_solid_rect(&mut verts, &mut indices, px, py, pw, ph, *bg_color);
                let fill_w = pw * value.clamp(0.0, 1.0);
                let pad = (ph * 0.14).clamp(1.0, 3.0);
                let inner_w = (fill_w - pad * 2.0).max(0.0);
                let inner_h = (ph - pad * 2.0).max(1.0);
                push_solid_rect(
                    &mut verts,
                    &mut indices,
                    px + pad,
                    py + pad,
                    inner_w,
                    inner_h,
                    *fill_color,
                );
            }
            HudItem::Text {
                x,
                y,
                text,
                scale,
                color,
                align,
            } => {
                // Size labels by the short edge so rotating a phone cannot
                // enlarge text while reducing the width available for it.
                let target_px = scale.clamp(0.5, 12.0) * (w_f.min(h_f) / 300.0).max(1.0) * 10.5;
                let glyph_scale = target_px / ATLAS_RASTER_PX;
                let base_x = (x * w_f).round();
                let mut line_top = (y * h_f).round();
                let step_y = (atlas.line_height * glyph_scale).max(target_px * 1.15);

                for line in text.split('\n') {
                    let line_w = atlas.measure_line_px(line, glyph_scale);
                    let cursor_x = match align {
                        TextAlign::Left => base_x,
                        TextAlign::Center => (base_x - line_w * 0.5).round(),
                        TextAlign::Right => (base_x - line_w).round(),
                    };
                    atlas.line(line, cursor_x, line_top, glyph_scale, |r, g| {
                        push_quad(
                            &mut verts,
                            &mut indices,
                            r.x,
                            r.y,
                            r.w,
                            r.h,
                            *color,
                            [g.u0, g.v0],
                            [g.u1, g.v1],
                        );
                    });
                    line_top += step_y;
                }
            }
        }
    }

    (verts, indices)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_ttf_atlas_packs_ascii_and_aligns_text_and_panels() {
        let atlas = FontAtlas::embedded_default();
        assert_eq!(atlas.pixels.len(), (ATLAS_SIZE * ATLAS_SIZE) as usize);
        assert_eq!(atlas.pixels[0], 255);
        assert!(atlas.glyphs.contains_key(&'A'));
        assert!(atlas.glyphs.contains_key(&'g'));
        assert!(atlas.glyphs.contains_key(&'0'));

        let left_items = vec![HudItem::Text {
            x: 0.5,
            y: 0.1,
            text: "Hello Kardyn".into(),
            scale: 1.0,
            color: [1.0, 1.0, 1.0, 1.0],
            align: TextAlign::Left,
        }];
        let center_items = vec![HudItem::Text {
            x: 0.5,
            y: 0.1,
            text: "Hello Kardyn".into(),
            scale: 1.0,
            color: [1.0, 1.0, 1.0, 1.0],
            align: TextAlign::Center,
        }];
        let (lv, li) = build_hud_geometry(&left_items, 800, 600, &atlas);
        let (cv, ci) = build_hud_geometry(&center_items, 800, 600, &atlas);
        assert!(!li.is_empty() && li.len() == ci.len());
        let left_min_x = lv
            .iter()
            .map(|v| v.pos_ndc[0])
            .fold(f32::INFINITY, f32::min);
        let center_min_x = cv
            .iter()
            .map(|v| v.pos_ndc[0])
            .fold(f32::INFINITY, f32::min);
        assert!(
            center_min_x < left_min_x,
            "centered text should shift left of x=0.5: center={center_min_x} left={left_min_x}"
        );

        let panel = vec![HudItem::Panel {
            x: 0.05,
            y: 0.05,
            w: 0.3,
            h: 0.2,
            fill_color: [0.05, 0.08, 0.12, 0.85],
            border_color: [0.3, 0.7, 1.0, 1.0],
            border_px: 2.0,
        }];
        let (pv, pi) = build_hud_geometry(&panel, 800, 600, &atlas);
        // 1 fill quad + 4 border quads = 5 quads = 20 verts, 30 indices.
        assert_eq!(pv.len(), 20);
        assert_eq!(pi.len(), 30);
    }
}

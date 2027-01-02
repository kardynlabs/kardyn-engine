//! Anti-aliased TrueType font atlas (`fontdue`) and screen-space HUD geometry builders.

mod menu;
use bytemuck::{Pod, Zeroable};
use fontdue::{Font, FontSettings, Metrics};
use kardyn_core::menu::Bounds;
use kardyn_core::{HudItem, TextAlign};
use std::collections::HashMap;
use std::ops::RangeInclusive;

const EMBEDDED_FONT_BYTES: &[u8] = include_bytes!("../assets/LiberationSans-Regular.ttf");
const ATLAS_RASTER_PX: f32 = 40.0;
const ATLAS_PAD: usize = 2;
const SOLID_BLOCK_PX: usize = 4;
const MAX_ATLAS_DIM: u32 = 2048;
// Power-of-two atlas tiers bounded by the 2048px downlevel texture limit.
const ATLAS_CANDIDATE_DIMS: &[(u32, u32)] = &[
    (512, 512),
    (1024, 512),
    (1024, 1024),
    (1024, 2048),
    (2048, 2048),
];
// Maps to texel 0.5 (512), 1.0 (1024), and 2.0 (2048), staying strictly inside the top-left 4x4
// solid white block under bilinear filtering with ClampToEdge across every atlas tier.
const SOLID_UV: [f32; 2] = [2.0 / MAX_ATLAS_DIM as f32, 2.0 / MAX_ATLAS_DIM as f32];

/// Bounded Unicode ranges pre-rasterized into the static HUD atlas when present in the font.
/// Codepoints missing from the font (glyph index 0 / `.notdef`) are skipped and fall back to `'?'`.
pub const SUPPORTED_UNICODE_RANGES: &[RangeInclusive<char>] = &[
    // Basic Latin (printable ASCII)
    '\u{0020}'..='\u{007E}',
    // Latin-1 Supplement
    '\u{00A0}'..='\u{00FF}',
    // Latin Extended-A
    '\u{0100}'..='\u{017F}',
    // Latin Extended-B
    '\u{0180}'..='\u{024F}',
    // Greek and Coptic
    '\u{0370}'..='\u{03FF}',
    // Cyrillic
    '\u{0400}'..='\u{04FF}',
    // General Punctuation: typographic spaces (zero atlas area)
    '\u{2000}'..='\u{200A}',
    // General Punctuation: dashes, quotation marks, daggers, bullet, ellipsis
    '\u{2010}'..='\u{2026}',
    // General Punctuation: narrow no-break space, per mille, primes, single guillemets
    '\u{202F}'..='\u{203A}',
    // Euro sign
    '\u{20AC}'..='\u{20AC}',
    // Numero sign
    '\u{2116}'..='\u{2116}',
    // Trademark sign
    '\u{2122}'..='\u{2122}',
    // Minus sign
    '\u{2212}'..='\u{2212}',
];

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

struct UniqueGlyph {
    glyph_index: u16,
    metrics: Metrics,
    is_ascii: bool,
}

struct PlacedGlyph {
    unique_idx: usize,
    x: usize,
    y: usize,
}

fn try_pack_shelves(
    unique_glyphs: &[UniqueGlyph],
    pack_order: &[usize],
    atlas_w: usize,
    atlas_h: usize,
    out: &mut Vec<PlacedGlyph>,
) -> bool {
    out.clear();
    let mut pen_x = SOLID_BLOCK_PX + ATLAS_PAD;
    let mut pen_y = ATLAS_PAD;
    let mut row_h = SOLID_BLOCK_PX;

    for &unique_idx in pack_order {
        let m = &unique_glyphs[unique_idx].metrics;
        let gw = m.width;
        let gh = m.height;

        if pen_x + gw + ATLAS_PAD > atlas_w {
            pen_x = ATLAS_PAD;
            pen_y += row_h + ATLAS_PAD;
            row_h = 0;
        }
        if pen_x + gw + ATLAS_PAD > atlas_w || pen_y + gh + ATLAS_PAD > atlas_h {
            return false;
        }
        out.push(PlacedGlyph {
            unique_idx,
            x: pen_x,
            y: pen_y,
        });
        pen_x += gw + ATLAS_PAD;
        row_h = row_h.max(gh);
    }
    true
}

/// Pre-rasterized `R8Unorm` TrueType glyph atlas for crisp anti-aliased HUD text and solid UI shapes.
pub struct FontAtlas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    ascent: f32,
    line_height: f32,
    ascii: [Option<AtlasGlyph>; 95],
    fallback: Option<AtlasGlyph>,
    glyphs: HashMap<char, AtlasGlyph>,
}

impl FontAtlas {
    /// Build the default embedded Liberation Sans TrueType atlas.
    pub fn embedded_default() -> Self {
        Self::from_ttf_bytes(EMBEDDED_FONT_BYTES).expect("embedded LiberationSans TTF is valid")
    }

    /// Rasterize supported characters present in TTF/OTF font bytes into a single `R8Unorm` atlas.
    pub fn from_ttf_bytes(bytes: &[u8]) -> Result<Self, String> {
        let font = Font::from_bytes(
            bytes,
            FontSettings {
                scale: ATLAS_RASTER_PX,
                load_substitutions: false,
                ..FontSettings::default()
            },
        )
        .map_err(|e| format!("failed to parse TTF/OTF font: {e}"))?;
        let line_metrics = font.horizontal_line_metrics(ATLAS_RASTER_PX);
        let ascent = line_metrics
            .map(|m| m.ascent)
            .unwrap_or(ATLAS_RASTER_PX * 0.8);
        let line_height = line_metrics
            .map(|m| m.new_line_size)
            .unwrap_or(ATLAS_RASTER_PX * 1.2);

        let mut char_to_unique: Vec<(char, usize)> = Vec::with_capacity(1024);
        let mut unique_glyphs: Vec<UniqueGlyph> = Vec::with_capacity(1024);
        let mut glyph_index_to_unique: HashMap<u16, usize> = HashMap::with_capacity(1024);

        for range in SUPPORTED_UNICODE_RANGES {
            for ch in range.clone() {
                let glyph_index = font.lookup_glyph_index(ch);
                // Skip codepoints absent from the font so `.notdef` is never rasterized.
                if glyph_index == 0 {
                    continue;
                }
                let is_ascii = ch.is_ascii();
                let unique_idx = match glyph_index_to_unique.get(&glyph_index).copied() {
                    Some(existing) => {
                        if is_ascii {
                            unique_glyphs[existing].is_ascii = true;
                        }
                        existing
                    }
                    None => {
                        let idx = unique_glyphs.len();
                        let metrics = font.metrics_indexed(glyph_index, ATLAS_RASTER_PX);
                        unique_glyphs.push(UniqueGlyph {
                            glyph_index,
                            metrics,
                            is_ascii,
                        });
                        glyph_index_to_unique.insert(glyph_index, idx);
                        idx
                    }
                };
                char_to_unique.push((ch, unique_idx));
            }
        }

        // Pack ASCII glyphs into the top rows for GPU texture cache locality, sorting each tier
        // by descending height for tight shelf packing and deterministic placement.
        let mut pack_order: Vec<usize> = unique_glyphs
            .iter()
            .enumerate()
            .filter(|(_, g)| g.metrics.width > 0 && g.metrics.height > 0)
            .map(|(idx, _)| idx)
            .collect();
        pack_order.sort_unstable_by(|&a, &b| {
            let ga = &unique_glyphs[a];
            let gb = &unique_glyphs[b];
            (!ga.is_ascii)
                .cmp(&(!gb.is_ascii))
                .then_with(|| gb.metrics.height.cmp(&ga.metrics.height))
                .then_with(|| gb.metrics.width.cmp(&ga.metrics.width))
                .then_with(|| ga.glyph_index.cmp(&gb.glyph_index))
        });

        let mut placements = Vec::with_capacity(pack_order.len());
        let mut chosen_dims = None;
        for &(w, h) in ATLAS_CANDIDATE_DIMS {
            if try_pack_shelves(
                &unique_glyphs,
                &pack_order,
                w as usize,
                h as usize,
                &mut placements,
            ) {
                chosen_dims = Some((w, h));
                break;
            }
        }
        let Some((atlas_w, atlas_h)) = chosen_dims else {
            return Err(format!(
                "supported glyphs exceed the {MAX_ATLAS_DIM}x{MAX_ATLAS_DIM} HUD atlas"
            ));
        };

        let w_usize = atlas_w as usize;
        let h_usize = atlas_h as usize;
        let mut pixels = vec![0u8; w_usize * h_usize];
        // Reserve top-left 4x4 texel block as solid white (255) for untextured HUD rects, panels, and bars.
        for y in 0..SOLID_BLOCK_PX {
            for x in 0..SOLID_BLOCK_PX {
                pixels[y * w_usize + x] = 255;
            }
        }

        let inv_w = 1.0 / atlas_w as f32;
        let inv_h = 1.0 / atlas_h as f32;
        let mut unique_atlas: Vec<AtlasGlyph> = unique_glyphs
            .iter()
            .map(|g| AtlasGlyph {
                u0: 0.0,
                v0: 0.0,
                u1: 0.0,
                v1: 0.0,
                width: 0.0,
                height: 0.0,
                xmin: g.metrics.xmin as f32,
                ymin: g.metrics.ymin as f32,
                advance_width: g.metrics.advance_width,
            })
            .collect();

        for placed in &placements {
            let unique = &unique_glyphs[placed.unique_idx];
            let (metrics, bitmap) = font.rasterize_indexed(unique.glyph_index, ATLAS_RASTER_PX);
            let gw = metrics.width;
            let gh = metrics.height;
            debug_assert_eq!((gw, gh), (unique.metrics.width, unique.metrics.height));

            for row in 0..gh {
                let dst = (placed.y + row) * w_usize + placed.x;
                let src = row * gw;
                pixels[dst..dst + gw].copy_from_slice(&bitmap[src..src + gw]);
            }

            unique_atlas[placed.unique_idx] = AtlasGlyph {
                u0: placed.x as f32 * inv_w,
                v0: placed.y as f32 * inv_h,
                u1: (placed.x + gw) as f32 * inv_w,
                v1: (placed.y + gh) as f32 * inv_h,
                width: gw as f32,
                height: gh as f32,
                xmin: metrics.xmin as f32,
                ymin: metrics.ymin as f32,
                advance_width: metrics.advance_width,
            };
        }

        let mut glyphs = HashMap::with_capacity(char_to_unique.len());
        let mut ascii = [None; 95];
        for (ch, unique_idx) in char_to_unique {
            let glyph = unique_atlas[unique_idx];
            glyphs.insert(ch, glyph);
            let code = ch as u32;
            if (0x20..=0x7E).contains(&code) {
                ascii[(code - 0x20) as usize] = Some(glyph);
            }
        }
        let fallback = ascii[(b'?' - 0x20) as usize];

        Ok(Self {
            width: atlas_w,
            height: atlas_h,
            pixels,
            ascent,
            line_height,
            ascii,
            fallback,
            glyphs,
        })
    }

    /// Returns true if `ch` was pre-rasterized from a real glyph in the font.
    pub fn has_glyph(&self, ch: char) -> bool {
        let code = ch as u32;
        if (0x20..=0x7E).contains(&code) {
            self.ascii[(code - 0x20) as usize].is_some()
        } else {
            self.glyphs.contains_key(&ch)
        }
    }

    #[inline]
    fn glyph(&self, ch: char) -> Option<&AtlasGlyph> {
        let code = ch as u32;
        if (0x20..=0x7E).contains(&code) {
            self.ascii[(code - 0x20) as usize]
                .as_ref()
                .or(self.fallback.as_ref())
        } else {
            self.glyphs.get(&ch).or(self.fallback.as_ref())
        }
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
            let Some(g) = self.glyph(ch) else {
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
            if let Some(g) = self.glyph(ch) {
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
                roundness,
            } => {
                let px = (x * w_f).round();
                let py = (y * h_f).round();
                let pw = (w * w_f).round();
                let ph = (h * h_f).round();
                if pw <= 0.
                    || ph <= 0.
                    || !(px + pw).is_finite()
                    || !(py + ph).is_finite()
                    || !roundness.is_finite()
                    || !border_px.is_finite()
                {
                    continue;
                }
                // A triangle fan plus a border strip also covers pills and circular maps.
                // Keep the original quad path for all existing square panels.
                let radius = roundness.clamp(0., 0.5) * pw.min(ph);
                if radius >= 0.5 {
                    let thickness = border_px.clamp(0., 24.).min(pw.min(ph) * 0.5);
                    let draw_border = thickness > 0. && border_color[3] > 0.;
                    if !draw_border && fill_color[3] <= 0. {
                        continue;
                    }
                    let segments = (radius * 0.45).ceil().clamp(4., 24.) as u32;
                    let base = verts.len() as u32;
                    let vertex = |x: f32, y: f32, color| HudVertex {
                        pos_ndc: [x / w_f * 2. - 1., 1. - y / h_f * 2.],
                        color,
                        uv: SOLID_UV,
                    };
                    verts.push(vertex(px + pw * 0.5, py + ph * 0.5, *fill_color));
                    // Once the border exceeds the radius the inner corners
                    // become square, but its straight edges still move inward.
                    let inner_radius = (radius - thickness).max(0.);
                    let inner_offset = radius.max(thickness);
                    for (corner, (x, y, sx, sy)) in [
                        (px + pw, py + ph, -1., -1.),
                        (px, py + ph, 1., -1.),
                        (px, py, 1., 1.),
                        (px + pw, py, -1., 1.),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        for i in 0..=segments {
                            let (dy, dx) = ((corner as f32 + i as f32 / segments as f32)
                                * std::f32::consts::FRAC_PI_2)
                                .sin_cos();
                            let edge = |offset: f32, r: f32, c| {
                                vertex(x + sx * offset + r * dx, y + sy * offset + r * dy, c)
                            };
                            verts.push(edge(radius, radius, *fill_color));
                            verts.push(edge(radius, radius, *border_color));
                            verts.push(edge(inner_offset, inner_radius, *border_color));
                        }
                    }
                    let count = 4 * (segments + 1);
                    let outer = |i: u32| base + 1 + i % count * 3;
                    // Composite the entire fill first. A wide border can
                    // overlap several neighboring triangles of the fan.
                    if fill_color[3] > 0. {
                        for i in 0..count {
                            indices.extend_from_slice(&[base, outer(i + 1), outer(i)]);
                        }
                    }
                    if draw_border {
                        for i in 0..count {
                            let a = outer(i);
                            let b = outer(i + 1);
                            indices.extend_from_slice(&[a + 1, a + 2, b + 1, b + 1, a + 2, b + 2]);
                        }
                    }
                    continue;
                }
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
pub(crate) mod tests {
    use super::*;

    /// Build a valid TTF based on the embedded Liberation Sans outlines, keeping only the requested
    /// BMP characters in `cmap` (with their original non-zero glyph IDs).
    pub(crate) fn embedded_ttf_subset(chars: &[char]) -> Vec<u8> {
        let base_font = Font::from_bytes(
            EMBEDDED_FONT_BYTES,
            FontSettings {
                scale: ATLAS_RASTER_PX,
                load_substitutions: false,
                ..FontSettings::default()
            },
        )
        .unwrap();

        let mut entries: Vec<(u16, u16)> = chars
            .iter()
            .filter_map(|&ch| {
                let code = u16::try_from(ch as u32).ok()?;
                let gid = base_font.lookup_glyph_index(ch);
                (gid != 0).then_some((code, gid))
            })
            .collect();
        entries.sort_unstable_by_key(|&(code, _)| code);
        entries.dedup_by_key(|&mut (code, _)| code);

        let seg_count = entries.len() + 1;
        let seg_count_x2 = (seg_count * 2) as u16;
        let entry_selector = (seg_count as u32).ilog2() as u16;
        let search_range = (1u16 << entry_selector) * 2;
        let range_shift = seg_count_x2 - search_range;
        let subtable_len = (16 + seg_count * 8) as u16;

        let mut cmap = Vec::with_capacity(12 + subtable_len as usize);
        // cmap header + single Windows Unicode BMP encoding record
        cmap.extend_from_slice(&0u16.to_be_bytes());
        cmap.extend_from_slice(&1u16.to_be_bytes());
        cmap.extend_from_slice(&3u16.to_be_bytes());
        cmap.extend_from_slice(&1u16.to_be_bytes());
        cmap.extend_from_slice(&12u32.to_be_bytes());
        // Format 4 header
        cmap.extend_from_slice(&4u16.to_be_bytes());
        cmap.extend_from_slice(&subtable_len.to_be_bytes());
        cmap.extend_from_slice(&0u16.to_be_bytes());
        cmap.extend_from_slice(&seg_count_x2.to_be_bytes());
        cmap.extend_from_slice(&search_range.to_be_bytes());
        cmap.extend_from_slice(&entry_selector.to_be_bytes());
        cmap.extend_from_slice(&range_shift.to_be_bytes());
        // endCode
        for &(code, _) in &entries {
            cmap.extend_from_slice(&code.to_be_bytes());
        }
        cmap.extend_from_slice(&0xFFFFu16.to_be_bytes());
        // reservedPad
        cmap.extend_from_slice(&0u16.to_be_bytes());
        // startCode
        for &(code, _) in &entries {
            cmap.extend_from_slice(&code.to_be_bytes());
        }
        cmap.extend_from_slice(&0xFFFFu16.to_be_bytes());
        // idDelta
        for &(code, gid) in &entries {
            let delta = gid.wrapping_sub(code);
            cmap.extend_from_slice(&delta.to_be_bytes());
        }
        cmap.extend_from_slice(&1u16.to_be_bytes());
        // idRangeOffset
        for _ in 0..seg_count {
            cmap.extend_from_slice(&0u16.to_be_bytes());
        }

        let mut bytes = EMBEDDED_FONT_BYTES.to_vec();
        while !bytes.len().is_multiple_of(4) {
            bytes.push(0);
        }
        let cmap_offset = bytes.len() as u32;
        let cmap_len = cmap.len() as u32;
        bytes.extend_from_slice(&cmap);

        let num_tables = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
        let mut patched = false;
        for i in 0..num_tables {
            let rec = 12 + i * 16;
            if &bytes[rec..rec + 4] == b"cmap" {
                bytes[rec + 8..rec + 12].copy_from_slice(&cmap_offset.to_be_bytes());
                bytes[rec + 12..rec + 16].copy_from_slice(&cmap_len.to_be_bytes());
                patched = true;
                break;
            }
        }
        assert!(patched, "embedded TTF must contain a cmap table");
        bytes
    }

    fn glyph_bitmap_from_atlas(atlas: &FontAtlas, g: &AtlasGlyph) -> Vec<u8> {
        let x0 = (g.u0 * atlas.width as f32).round() as usize;
        let y0 = (g.v0 * atlas.height as f32).round() as usize;
        let gw = g.width as usize;
        let gh = g.height as usize;
        let w = atlas.width as usize;
        let mut out = Vec::with_capacity(gw * gh);
        for row in 0..gh {
            let start = (y0 + row) * w + x0;
            out.extend_from_slice(&atlas.pixels[start..start + gw]);
        }
        out
    }

    #[test]
    fn embedded_ttf_atlas_packs_ascii_and_aligns_text_and_panels() {
        let atlas = FontAtlas::embedded_default();
        assert_eq!(atlas.width, 1024);
        assert_eq!(atlas.height, 1024);
        assert_eq!(atlas.pixels.len(), (atlas.width * atlas.height) as usize);
        assert_eq!(atlas.pixels[0], 255);
        assert!(atlas.glyphs.contains_key(&'A'));
        assert!(atlas.glyphs.contains_key(&'g'));
        assert!(atlas.glyphs.contains_key(&'0'));

        // Verify ASCII metrics match direct fontdue rasterization at ATLAS_RASTER_PX.
        let font = Font::from_bytes(EMBEDDED_FONT_BYTES, FontSettings::default()).unwrap();
        for code in 32u8..=126u8 {
            let ch = code as char;
            assert!(atlas.has_glyph(ch), "ASCII U+{code:04X} must be present");
            let g = atlas.glyphs[&ch];
            let (m, _) = font.rasterize(ch, ATLAS_RASTER_PX);
            assert_eq!(g.width, m.width as f32);
            assert_eq!(g.height, m.height as f32);
            assert_eq!(g.xmin, m.xmin as f32);
            assert_eq!(g.ymin, m.ymin as f32);
            assert_eq!(g.advance_width, m.advance_width);
        }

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
            roundness: 0.0,
        }];
        let (pv, pi) = build_hud_geometry(&panel, 800, 600, &atlas);
        // 1 fill quad + 4 border quads = 5 quads = 20 verts, 30 indices.
        assert_eq!(pv.len(), 20);
        assert_eq!(pi.len(), 30);
        let mut round = panel;
        if let HudItem::Panel { roundness, .. } = &mut round[0] {
            *roundness = 0.5;
        }
        let (v, i) = build_hud_geometry(&round, 800, 600, &atlas);
        assert!(v.len() > 20 && i.iter().all(|j| (*j as usize) < v.len()));
        // The exact upper left corner falls outside the rounded shape.
        assert!(
            v.iter()
                .all(|p| p.pos_ndc[0] > -0.899 || p.pos_ndc[1] < 0.899)
        );
    }

    #[test]
    fn rounded_panels_keep_thick_borders_inside_and_over_the_fill() {
        let atlas = FontAtlas::embedded_default();
        let fill = [0., 0., 1., 0.8];
        let border = [1., 0., 0., 0.5];
        let panel = |w, h, border_px, fill_color, border_color| HudItem::Panel {
            x: 0.,
            y: 0.,
            w,
            h,
            fill_color,
            border_color,
            border_px,
            roundness: 0.04,
        };
        // A 100 by 50 pixel panel has a 2 pixel radius and a 12 pixel border.
        let (verts, indices) =
            build_hud_geometry(&[panel(0.5, 0.5, 12., fill, border)], 200, 100, &atlas);
        let mut saw_border = false;
        let mut saw_inner_corner = false;
        for i in indices {
            let v = verts[i as usize];
            let x = (v.pos_ndc[0] + 1.) * 100.;
            let y = (1. - v.pos_ndc[1]) * 50.;
            assert!((-0.001..=100.001).contains(&x) && (-0.001..=50.001).contains(&y));
            if v.color == border {
                saw_border = true;
                saw_inner_corner |= (x - 12.).abs() < 0.001 && (y - 12.).abs() < 0.001;
            } else {
                assert!(!saw_border, "fill must precede all border triangles");
                assert_eq!(v.color, fill);
            }
        }
        assert!(saw_inner_corner);
        let hidden = [
            panel(0., 0.5, 4., fill, border),
            panel(0.5, -0.5, 4., fill, border),
            panel(0.5, 0.5, 0., [0.; 4], border),
            panel(0.5, 0.5, 4., [0.; 4], [0.; 4]),
        ];
        let (v, i) = build_hud_geometry(&hidden, 200, 100, &atlas);
        assert!(v.is_empty() && i.is_empty());
    }

    #[test]
    fn embedded_atlas_rasterizes_real_unicode_glyphs_across_supported_ranges() {
        let atlas = FontAtlas::embedded_default();
        let font = Font::from_bytes(EMBEDDED_FONT_BYTES, FontSettings::default()).unwrap();
        let (_, notdef_bitmap) = font.rasterize_indexed(0, ATLAS_RASTER_PX);
        let qmark = atlas.glyphs[&'?'];
        let qmark_bitmap = glyph_bitmap_from_atlas(&atlas, &qmark);

        // Latin-1, Latin Extended-A/B, Greek, Cyrillic, and selected punctuation/symbols.
        let samples = [
            'é', 'ñ', 'ç', 'ü', 'ß', '¡', '¿', 'À', 'Ö', '«', '»', 'Ł', 'ł', 'š', 'č', 'ő', 'ğ',
            'œ', 'Ÿ', 'Ș', 'ș', 'Ț', 'ț', 'Ơ', 'ư', 'Ω', 'α', 'Δ', 'π', 'ς', 'ά', 'ώ', 'Ж', 'Д',
            'Б', 'я', 'ё', 'Ї', 'Щ', '\u{2013}', '\u{2014}', '\u{2018}', '\u{2019}', '\u{201C}',
            '\u{201D}', '\u{2022}', '\u{2026}', '\u{2039}', '\u{203A}', '\u{20AC}', '\u{2116}',
            '\u{2122}', '\u{2212}',
        ];

        for ch in samples {
            assert!(
                atlas.has_glyph(ch),
                "expected U+{:04X} ({ch}) to be packed in embedded atlas",
                ch as u32
            );
            let g = atlas.glyphs[&ch];
            assert!(
                g.width > 0.0 && g.height > 0.0,
                "U+{:04X} ({ch}) should have visible bitmap",
                ch as u32
            );
            assert!(
                g.u0 > 0.0 && g.v0 > 0.0 && g.u1 < 1.0 && g.v1 < 1.0 && g.u0 < g.u1 && g.v0 < g.v1,
                "U+{:04X} ({ch}) has out-of-range UVs: {g:?}",
                ch as u32
            );
            let bitmap = glyph_bitmap_from_atlas(&atlas, &g);
            assert!(
                bitmap.iter().any(|&px| px > 0),
                "U+{:04X} ({ch}) bitmap in atlas must contain non-zero coverage",
                ch as u32
            );
            assert_ne!(
                bitmap, qmark_bitmap,
                "U+{:04X} ({ch}) must not alias the '?' fallback bitmap",
                ch as u32
            );
            assert_ne!(
                bitmap, notdef_bitmap,
                "U+{:04X} ({ch}) must not render .notdef",
                ch as u32
            );
        }

        // Typographic spaces present in Liberation Sans should preserve positive advance width
        // without falling back to '?'.
        for space in ['\u{00A0}', '\u{2009}', '\u{202F}'] {
            assert!(
                atlas.has_glyph(space),
                "space U+{:04X} should be present",
                space as u32
            );
            let g = atlas.glyphs[&space];
            assert_eq!(g.width, 0.0);
            assert_eq!(g.height, 0.0);
            assert!(g.advance_width > 0.0);
        }

        // Localized strings should measure and emit quads consistent with their Unicode glyphs.
        for text in [
            "Hola, Renée",
            "Español: niño",
            "François",
            "Ελληνικά Ω",
            "Привет, мир!",
            "100 € \u{2022} \u{2026}",
        ] {
            let scale = 0.5;
            let expected_w = atlas.measure_line_px(text, scale);
            assert!(expected_w > 0.0);
            let mut quads = 0usize;
            atlas.line(text, 0.0, 0.0, scale, |r, g| {
                quads += 1;
                assert!(r.w > 0.0 && r.h > 0.0);
                assert_ne!(
                    [g.u0, g.v0, g.u1, g.v1],
                    [qmark.u0, qmark.v0, qmark.u1, qmark.v1],
                    "supported text {text:?} should not emit '?' fallback UVs"
                );
            });
            assert!(quads > 0);
        }
    }

    #[test]
    fn missing_glyphs_never_rasterize_notdef_and_fall_back_to_question_mark() {
        let atlas = FontAtlas::embedded_default();

        // Both out-of-repertoire characters (emoji, CJK, Arabic, Hangul, U+FFFD) and codepoints
        // inside SUPPORTED_UNICODE_RANGES that are absent from Liberation Sans (e.g. unassigned
        // Greek U+0378 and missing punctuation U+2011, U+2023, U+2031) must be skipped, never
        // packed as .notdef, and resolve identically to '?'.
        for missing in [
            '🦊', '世', 'ع', '한', '\u{FFFD}', '\u{0378}', '\u{038B}', '\u{2011}', '\u{2023}',
            '\u{2031}',
        ] {
            assert!(
                !atlas.has_glyph(missing),
                "missing U+{:04X} must not be packed into the atlas",
                missing as u32
            );
            assert_eq!(
                atlas.measure_line_px(&missing.to_string(), 1.0),
                atlas.measure_line_px("?", 1.0),
                "missing U+{:04X} advance must match '?' fallback",
                missing as u32
            );
        }

        // Mixed Unicode + missing emoji must render the supported accents directly and match '?'
        // strictly for the missing character.
        let with_emoji = vec![HudItem::Text {
            x: 0.1,
            y: 0.2,
            text: "México 🦊".into(),
            scale: 1.0,
            color: [1.0, 1.0, 1.0, 1.0],
            align: TextAlign::Left,
        }];
        let with_qmark = vec![HudItem::Text {
            x: 0.1,
            y: 0.2,
            text: "México ?".into(),
            scale: 1.0,
            color: [1.0, 1.0, 1.0, 1.0],
            align: TextAlign::Left,
        }];
        let (ev, ei) = build_hud_geometry(&with_emoji, 800, 600, &atlas);
        let (qv, qi) = build_hud_geometry(&with_qmark, 800, 600, &atlas);
        assert_eq!(ei, qi);
        assert_eq!(ev.len(), qv.len());
        for (a, b) in ev.iter().zip(qv.iter()) {
            assert_eq!(a.pos_ndc, b.pos_ndc);
            assert_eq!(a.uv, b.uv);
        }
    }

    #[test]
    fn subset_custom_fonts_pack_compactly_and_skip_absent_glyphs_without_notdef() {
        let ascii_chars: Vec<char> = (32u8..=126u8).map(char::from).collect();
        let ascii_ttf = embedded_ttf_subset(&ascii_chars);
        let ascii_atlas = FontAtlas::from_ttf_bytes(&ascii_ttf).unwrap();

        // An ASCII-only custom font stays in the compact 512x512 tier.
        assert_eq!((ascii_atlas.width, ascii_atlas.height), (512, 512));
        assert!(ascii_atlas.has_glyph('A'));
        assert!(ascii_atlas.has_glyph('?'));
        for absent in ['é', 'ñ', 'Ω', 'Ж', '€'] {
            assert!(
                !ascii_atlas.has_glyph(absent),
                "ASCII-only font must not pack absent U+{:04X}",
                absent as u32
            );
            assert_eq!(
                ascii_atlas.measure_line_px(&absent.to_string(), 1.0),
                ascii_atlas.measure_line_px("?", 1.0)
            );
        }

        // A minimal font missing '?' still never renders .notdef for absent characters.
        let digits_ttf = embedded_ttf_subset(&['0', '1', '2', '3', '4', '5', '6', '7', '8', '9']);
        let digits_atlas = FontAtlas::from_ttf_bytes(&digits_ttf).unwrap();
        assert_eq!((digits_atlas.width, digits_atlas.height), (512, 512));
        assert!(digits_atlas.has_glyph('7'));
        assert!(!digits_atlas.has_glyph('?'));
        assert!(!digits_atlas.has_glyph('é'));
        assert_eq!(digits_atlas.measure_line_px("é🦊", 1.0), 0.0);
        let mut emitted = 0;
        digits_atlas.line("é🦊", 0.0, 0.0, 1.0, |_, _| emitted += 1);
        assert_eq!(emitted, 0);
    }

    #[test]
    fn atlas_ranges_packing_padding_solid_uv_and_determinism_hold() {
        // Verify repertoire ranges are strictly ascending and disjoint.
        let mut prev_end: Option<u32> = None;
        for range in SUPPORTED_UNICODE_RANGES {
            let start = *range.start() as u32;
            let end = *range.end() as u32;
            assert!(start <= end);
            if let Some(prev) = prev_end {
                assert!(
                    start > prev,
                    "overlapping or unsorted range U+{start:04X}..=U+{end:04X}"
                );
            }
            prev_end = Some(end);
        }

        // Verify SOLID_UV stays strictly inside the 4x4 white block under bilinear filtering
        // across every candidate atlas dimension.
        for &(w, h) in ATLAS_CANDIDATE_DIMS {
            let sx = SOLID_UV[0] * w as f32;
            let sy = SOLID_UV[1] * h as f32;
            assert!(
                (0.5..=3.5).contains(&sx) && (0.5..=3.5).contains(&sy),
                "SOLID_UV maps to ({sx}, {sy}) on {w}x{h}, outside [0.5, 3.5]"
            );
        }

        // Verify determinism and non-overlapping padded placement.
        let a = FontAtlas::embedded_default();
        let b = FontAtlas::embedded_default();
        assert_eq!((a.width, a.height), (b.width, b.height));
        assert_eq!(a.pixels, b.pixels);

        let mut rects: Vec<(usize, usize, usize, usize)> = Vec::new();
        for g in a.glyphs.values() {
            if g.width <= 0.0 || g.height <= 0.0 {
                continue;
            }
            let x0 = (g.u0 * a.width as f32).round() as usize;
            let y0 = (g.v0 * a.height as f32).round() as usize;
            let x1 = x0 + g.width as usize;
            let y1 = y0 + g.height as usize;
            assert!(x0 >= ATLAS_PAD && y0 >= ATLAS_PAD);
            assert!(x1 + ATLAS_PAD <= a.width as usize);
            assert!(y1 + ATLAS_PAD <= a.height as usize);
            // Must not encroach on the 4x4 solid white block plus padding.
            assert!(
                x0 >= SOLID_BLOCK_PX + ATLAS_PAD || y0 >= SOLID_BLOCK_PX + ATLAS_PAD,
                "glyph rect ({x0},{y0})..({x1},{y1}) overlaps solid block margin"
            );
            rects.push((x0, y0, x1, y1));
        }
        // Deduplicate shared glyph slots (aliased codepoints share one packed rect).
        rects.sort_unstable();
        rects.dedup();
        for i in 0..rects.len() {
            let (ax0, ay0, ax1, ay1) = rects[i];
            for &(bx0, by0, bx1, by1) in &rects[i + 1..] {
                let separated = ax1 + ATLAS_PAD <= bx0
                    || bx1 + ATLAS_PAD <= ax0
                    || ay1 + ATLAS_PAD <= by0
                    || by1 + ATLAS_PAD <= ay0;
                assert!(
                    separated,
                    "glyph rects ({ax0},{ay0})..({ax1},{ay1}) and ({bx0},{by0})..({bx1},{by1}) lack padding"
                );
            }
        }
    }

    #[test]
    #[ignore]
    fn report_atlas_coverage_and_perf() {
        use std::time::Instant;

        let ascii_chars: Vec<char> = (32u8..=126u8).map(char::from).collect();
        let ascii_ttf = embedded_ttf_subset(&ascii_chars);

        // Warm once
        let atlas = FontAtlas::embedded_default();
        let _ = FontAtlas::from_ttf_bytes(&ascii_ttf).unwrap();

        let runs = 20;
        let t0 = Instant::now();
        for _ in 0..runs {
            let a = FontAtlas::embedded_default();
            std::hint::black_box(a.pixels.len());
        }
        let embedded_ms = t0.elapsed().as_secs_f64() * 1000.0 / runs as f64;

        let t1 = Instant::now();
        for _ in 0..runs {
            let a = FontAtlas::from_ttf_bytes(&ascii_ttf).unwrap();
            std::hint::black_box(a.pixels.len());
        }
        let ascii_ms = t1.elapsed().as_secs_f64() * 1000.0 / runs as f64;

        let ascii_items = vec![HudItem::Text {
            x: 0.05,
            y: 0.05,
            text: "SCORE 12345  FPS 60.0  FRAME 16.6ms  HP 100/100".into(),
            scale: 1.0,
            color: [1.0; 4],
            align: TextAlign::Left,
        }];
        let unicode_items = vec![HudItem::Text {
            x: 0.05,
            y: 0.05,
            text: "Hola, Renée • Español: niño • Ελληνικά Ω • Привет, мир! 100 €…".into(),
            scale: 1.0,
            color: [1.0; 4],
            align: TextAlign::Left,
        }];
        let iters = 10_000;
        let t2 = Instant::now();
        for _ in 0..iters {
            let (v, i) = build_hud_geometry(&ascii_items, 1280, 720, &atlas);
            std::hint::black_box((v.len(), i.len()));
        }
        let ascii_hud_us = t2.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let t3 = Instant::now();
        for _ in 0..iters {
            let (v, i) = build_hud_geometry(&unicode_items, 1280, 720, &atlas);
            std::hint::black_box((v.len(), i.len()));
        }
        let unicode_hud_us = t3.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let mut max_y = 0usize;
        for g in atlas.glyphs.values() {
            if g.height > 0.0 {
                let y1 = (g.v1 * atlas.height as f32).round() as usize;
                max_y = max_y.max(y1);
            }
        }
        println!(
            "atlas={}x{} used_h={} total_packed={} embedded_build={:.2}ms ascii_only_build={:.2}ms ascii_hud={:.2}us unicode_hud={:.2}us",
            atlas.width,
            atlas.height,
            max_y,
            atlas.glyphs.len(),
            embedded_ms,
            ascii_ms,
            ascii_hud_us,
            unicode_hud_us
        );
        for range in SUPPORTED_UNICODE_RANGES {
            let s = *range.start() as u32;
            let e = *range.end() as u32;
            let total = e - s + 1;
            let present = range.clone().filter(|&ch| atlas.has_glyph(ch)).count();
            println!("  U+{s:04X}..=U+{e:04X}: {present}/{total} present");
        }
    }
}

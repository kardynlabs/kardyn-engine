//! Menu chrome and single-line labels share the HUD's font atlas.
use super::*;
use kardyn_core::menu::{Bounds, Menu, Widget};

const INK: [f32; 4] = [0.006, 0.014, 0.028, 1.];
const PAPER: [f32; 4] = [0.94, 0.98, 1., 1.];
const PANEL: [f32; 4] = [0.045, 0.082, 0.13, 1.];
const TILE: [f32; 4] = [0.1, 0.17, 0.235, 1.];
const ACCENT: [f32; 4] = [0.16, 0.94, 0.74, 1.];

pub(super) fn paint(
    menu: &Menu,
    width: u32,
    height: u32,
    atlas: &FontAtlas,
    mut emit: impl FnMut(Bounds, [f32; 4], [f32; 2], [f32; 2]),
) {
    let layout = menu.layout(width, height);
    let scale = layout.scale;
    let panel = layout.panel;
    let mut rect = |b: Bounds, c| emit(b, c, SOLID_UV, SOLID_UV);
    rect(
        Bounds {
            x: 0.,
            y: 0.,
            w: width as f32,
            h: height as f32,
        },
        [0., 0.003, 0.01, 0.56],
    );
    rect(panel, PANEL);
    rect(
        Bounds {
            h: (4. * scale).min(panel.h),
            ..panel
        },
        ACCENT,
    );
    for cell in layout.cells {
        let r = cell.bounds;
        let focused = cell
            .widget
            .id()
            .is_some_and(|id| menu.focus.as_deref() == Some(id));
        let mut rect = |b: Bounds, c| emit(b, c, SOLID_UV, SOLID_UV);
        let label =
            |text: &str,
             b: Bounds,
             px: f32,
             color,
             align,
             emit: &mut dyn FnMut(Bounds, [f32; 4], [f32; 2], [f32; 2])| {
                let size = (px * scale).min(b.h * 0.84) / ATLAS_RASTER_PX;
                let line_width = atlas.measure_line_px(text, size);
                let x = match align {
                    TextAlign::Left => b.x,
                    TextAlign::Center => b.x + (b.w - line_width).max(0.) * 0.5,
                    TextAlign::Right => b.x + b.w - line_width,
                };
                let top = b.y + (b.h - atlas.line_height * size) * 0.5;
                atlas.line(text, x.round(), top.round(), size, |q, g| {
                    // Clip glyph positions and UVs together to avoid stretching a partial letter.
                    let x = q.x.max(b.x);
                    let y = q.y.max(b.y);
                    let right = (q.x + q.w).min(b.x + b.w);
                    let bottom = (q.y + q.h).min(b.y + b.h);
                    if right > x && bottom > y {
                        let uv = |u: f32, v: f32| {
                            [
                                g.u0 + (g.u1 - g.u0) * (u - q.x) / q.w,
                                g.v0 + (g.v1 - g.v0) * (v - q.y) / q.h,
                            ]
                        };
                        emit(
                            Bounds {
                                x,
                                y,
                                w: right - x,
                                h: bottom - y,
                            },
                            color,
                            uv(x, y),
                            uv(right, bottom),
                        );
                    }
                });
            };
        match cell.widget {
            Widget::Label { text, size } => {
                let color = if *size <= 15 {
                    [0.47, 0.65, 0.76, 1.]
                } else {
                    PAPER
                };
                label(text, r, *size as f32, color, TextAlign::Left, &mut emit);
            }
            Widget::Button { text, .. } => {
                rect(r, if focused { ACCENT } else { TILE });
                label(
                    text,
                    r.inset(6. * scale),
                    18.,
                    if focused { INK } else { PAPER },
                    TextAlign::Center,
                    &mut emit,
                );
            }
            Widget::Slider {
                id, text, value, ..
            } => {
                let pct = menu.value(id, *value);
                rect(r, if focused { ACCENT } else { TILE });
                if focused {
                    rect(r.inset(2. * scale), TILE);
                }
                let inner = r.inset(16. * scale);
                let track = Bounds {
                    y: inner.y + inner.h * 0.84,
                    h: inner.h * 0.1,
                    ..inner
                };
                let fill = track.w * pct as f32 / 100.;
                rect(track, [0.13, 0.19, 0.27, 1.]);
                rect(Bounds { w: fill, ..track }, ACCENT);
                let half = (4. * scale).min(inner.h * 0.1).min(inner.w * 0.1);
                rect(
                    Bounds {
                        x: track.x + fill - half,
                        y: track.y - half,
                        w: 2. * half,
                        h: track.h + 2. * half,
                    },
                    PAPER,
                );
                let caption = Bounds {
                    w: inner.w * 0.7,
                    h: inner.h * 0.6,
                    ..inner
                };
                label(text, caption, 17., PAPER, TextAlign::Left, &mut emit);
                let number = Bounds {
                    x: inner.x + inner.w * 0.7,
                    w: inner.w * 0.3,
                    ..caption
                };
                label(
                    &format!("{pct}%"),
                    number,
                    17.,
                    ACCENT,
                    TextAlign::Right,
                    &mut emit,
                );
            }
            Widget::Flex { .. } | Widget::Grid { .. } => unreachable!("layout only emits leaves"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kardyn_core::menu::MenuSpec;

    #[test]
    fn narrow_label_clips_glyph_uvs_and_geometry_together() {
        let atlas = FontAtlas::embedded_default();
        let menu = Menu::new(MenuSpec {
            width: 32,
            height: 100,
            pause: false,
            root: Widget::Label {
                text: "WWWW".into(),
                size: 40,
            },
        })
        .unwrap();
        let b = menu.layout(800, 600).cells[0].bounds;
        let glyph = atlas.glyphs[&'W'];
        let mut count = 0;
        paint(&menu, 800, 600, &atlas, |r, _, uv0, uv1| {
            if uv0 == SOLID_UV {
                return;
            }
            count += 1;
            assert!(r.x >= b.x && r.x + r.w <= b.x + b.w);
            assert!(uv0[0] >= glyph.u0 && uv1[0] < glyph.u1);
            let fraction = (uv1[0] - uv0[0]) / (glyph.u1 - glyph.u0);
            assert!((fraction * glyph.width - r.w).abs() < 0.001);
        });
        assert_eq!(count, 1);
    }
}

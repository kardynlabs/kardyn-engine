//! Menu chrome and single-line labels share the HUD's font atlas.
use super::*;
use kardyn_core::menu::{Bounds, Menu, Theme, Widget};

const INK: [f32; 4] = [0.006, 0.014, 0.028, 1.];
const PAPER: [f32; 4] = [0.94, 0.98, 1., 1.];
const PANEL: [f32; 4] = [0.045, 0.082, 0.13, 1.];
const TILE: [f32; 4] = [0.1, 0.17, 0.235, 1.];
const ACCENT: [f32; 4] = [0.16, 0.94, 0.74, 1.];

#[derive(Clone, Copy)]
struct Palette {
    ink: [f32; 4],
    paper: [f32; 4],
    panel: [f32; 4],
    tile: [f32; 4],
    accent: [f32; 4],
    muted: [f32; 4],
    track: [f32; 4],
}
impl Palette {
    fn for_theme(theme: Theme) -> Self {
        match theme {
            Theme::Dark => Self {
                ink: INK,
                paper: PAPER,
                panel: PANEL,
                tile: TILE,
                accent: ACCENT,
                muted: [0.47, 0.65, 0.76, 1.],
                track: [0.13, 0.19, 0.27, 1.],
            },
            Theme::Light => Self {
                ink: [1., 1., 1., 1.],
                paper: [0.02, 0.04, 0.08, 1.],
                panel: [0.96, 0.97, 1., 1.],
                tile: [0.83, 0.88, 0.94, 1.],
                accent: [0.03, 0.25, 0.55, 1.],
                muted: [0.28, 0.34, 0.42, 1.],
                track: [0.6, 0.67, 0.76, 1.],
            },
            Theme::Contrast => Self {
                ink: [0., 0., 0., 1.],
                paper: [1.; 4],
                panel: [0., 0., 0., 1.],
                tile: [0.08, 0.08, 0.08, 1.],
                accent: [1., 1., 0., 1.],
                muted: [0.75, 0.75, 0.75, 1.],
                track: [0.45, 0.45, 0.45, 1.],
            },
        }
    }
}

/// Clip geometry and texture coordinates together, including tiny slider thumbs.
fn clipped(
    clip: Bounds,
    b: Bounds,
    color: [f32; 4],
    uv0: [f32; 2],
    uv1: [f32; 2],
    emit: &mut impl FnMut(Bounds, [f32; 4], [f32; 2], [f32; 2]),
) {
    let x = b.x.max(clip.x);
    let y = b.y.max(clip.y);
    let right = (b.x + b.w).min(clip.x + clip.w);
    let bottom = (b.y + b.h).min(clip.y + clip.h);
    if right <= x || bottom <= y {
        return;
    }
    let uv = |x: f32, y: f32| {
        [
            uv0[0] + (uv1[0] - uv0[0]) * (x - b.x) / b.w,
            uv0[1] + (uv1[1] - uv0[1]) * (y - b.y) / b.h,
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

pub(super) fn paint(
    menu: &Menu,
    width: u32,
    height: u32,
    atlas: &FontAtlas,
    mut emit: impl FnMut(Bounds, [f32; 4], [f32; 2], [f32; 2]),
) {
    let viewport = Bounds {
        x: 0.,
        y: 0.,
        w: width as f32,
        h: height as f32,
    };
    let mut emit = |b, color, uv0, uv1| clipped(viewport, b, color, uv0, uv1, &mut emit);
    let palette = Palette::for_theme(menu.theme());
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
    rect(panel, palette.panel);
    rect(
        Bounds {
            h: (4. * scale).min(panel.h),
            ..panel
        },
        palette.accent,
    );
    for region in &layout.scrolls {
        if region.max <= 0. {
            continue;
        }
        let palette = Palette::for_theme(region.theme);
        let gutter = (8. * scale).min(region.bounds.w * 0.2);
        let track = Bounds {
            x: region.bounds.x + region.bounds.w - gutter * 0.65,
            w: gutter * 0.4,
            ..region.bounds
        };
        let h =
            (track.h * track.h / (track.h + region.max * scale)).max((12. * scale).min(track.h));
        let thumb = Bounds {
            y: track.y + (track.h - h) * region.offset / region.max,
            h,
            ..track
        };
        clipped(
            region.clip,
            track,
            palette.track,
            SOLID_UV,
            SOLID_UV,
            &mut emit,
        );
        clipped(
            region.clip,
            thumb,
            if region.enabled {
                palette.accent
            } else {
                palette.muted
            },
            SOLID_UV,
            SOLID_UV,
            &mut emit,
        );
    }
    for cell in layout.cells {
        let r = cell.bounds;
        let palette = Palette::for_theme(cell.theme);
        let mut emit = |b, mut color: [f32; 4], uv0, uv1| {
            if !cell.enabled {
                for (i, channel) in color.iter_mut().enumerate().take(3) {
                    *channel = (*channel + palette.panel[i]) * 0.5;
                }
            }
            clipped(cell.clip, b, color, uv0, uv1, &mut emit);
        };
        let focused = cell.enabled
            && cell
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
                    palette.muted
                } else {
                    palette.paper
                };
                label(text, r, *size as f32, color, TextAlign::Left, &mut emit);
            }
            Widget::Button { text, .. } => {
                rect(
                    r,
                    if focused {
                        palette.accent
                    } else {
                        palette.tile
                    },
                );
                label(
                    text,
                    r.inset(6. * scale),
                    18.,
                    if focused { palette.ink } else { palette.paper },
                    TextAlign::Center,
                    &mut emit,
                );
            }
            Widget::Input {
                id, text, value, ..
            } => {
                rect(
                    r,
                    if focused {
                        palette.accent
                    } else {
                        palette.tile
                    },
                );
                if focused {
                    rect(r.inset(2. * scale), palette.tile);
                }
                let inner = r.inset(8. * scale);
                let caption = Bounds {
                    w: inner.w * 0.35,
                    ..inner
                };
                label(
                    text,
                    caption,
                    17.,
                    palette.paper,
                    TextAlign::Left,
                    &mut emit,
                );
                let field = Bounds {
                    x: inner.x + inner.w * 0.4,
                    w: inner.w * 0.6,
                    ..inner
                };
                let value = menu.text_value(id, value);
                let caret = menu.caret(id, value);
                let size = (17. * scale).min(field.h * 0.84) / ATLAS_RASTER_PX;
                let caret_width = atlas.measure_line_px(&value[..caret], size);
                let caret_thickness = scale.min(field.w).max(0.);
                let offset = if focused {
                    (caret_width - field.w + caret_thickness + scale).max(0.)
                } else {
                    0.
                };
                let top = field.y + (field.h - atlas.line_height * size) * 0.5;
                atlas.line(value, field.x - offset, top, size, |q, g| {
                    clipped(
                        field,
                        q,
                        palette.paper,
                        [g.u0, g.v0],
                        [g.u1, g.v1],
                        &mut emit,
                    );
                });
                if focused {
                    clipped(
                        field,
                        Bounds {
                            x: field.x + caret_width - offset,
                            y: field.y + field.h * 0.1,
                            w: caret_thickness,
                            h: field.h * 0.8,
                        },
                        palette.accent,
                        SOLID_UV,
                        SOLID_UV,
                        &mut emit,
                    );
                }
            }
            Widget::Slider {
                id, text, value, ..
            } => {
                let pct = menu.value(id, *value);
                rect(
                    r,
                    if focused {
                        palette.accent
                    } else {
                        palette.tile
                    },
                );
                if focused {
                    rect(r.inset(2. * scale), palette.tile);
                }
                let inner = r.inset(16. * scale);
                let track = Bounds {
                    y: inner.y + inner.h * 0.84,
                    h: inner.h * 0.1,
                    ..inner
                };
                let fill = track.w * pct as f32 / 100.;
                rect(track, palette.track);
                rect(Bounds { w: fill, ..track }, palette.accent);
                let half = (4. * scale).min(inner.h * 0.1).min(inner.w * 0.1);
                rect(
                    Bounds {
                        x: track.x + fill - half,
                        y: track.y - half,
                        w: 2. * half,
                        h: track.h + 2. * half,
                    },
                    palette.paper,
                );
                let caption = Bounds {
                    w: inner.w * 0.7,
                    h: inner.h * 0.6,
                    ..inner
                };
                label(
                    text,
                    caption,
                    17.,
                    palette.paper,
                    TextAlign::Left,
                    &mut emit,
                );
                let number = Bounds {
                    x: inner.x + inner.w * 0.7,
                    w: inner.w * 0.3,
                    ..caption
                };
                label(
                    &format!("{pct}%"),
                    number,
                    17.,
                    palette.accent,
                    TextAlign::Right,
                    &mut emit,
                );
            }
            Widget::Toggle {
                id,
                text,
                value,
                on_text,
                off_text,
            } => {
                rect(
                    r,
                    if focused {
                        palette.accent
                    } else {
                        palette.tile
                    },
                );
                if focused {
                    rect(r.inset(2. * scale), palette.tile);
                }
                let inner = r.inset(8. * scale);
                let caption = Bounds {
                    w: inner.w * 0.65,
                    ..inner
                };
                label(
                    text,
                    caption,
                    17.,
                    palette.paper,
                    TextAlign::Left,
                    &mut emit,
                );
                let state = if menu.checked(id, *value) {
                    on_text.as_deref().unwrap_or("ON")
                } else {
                    off_text.as_deref().unwrap_or("OFF")
                };
                let state_bounds = Bounds {
                    x: inner.x + caption.w,
                    w: inner.w - caption.w,
                    ..inner
                };
                label(
                    &format!("[ {state} ]"),
                    state_bounds,
                    17.,
                    palette.accent,
                    TextAlign::Right,
                    &mut emit,
                );
            }
            Widget::Choice {
                id,
                text,
                value,
                options,
            } => {
                rect(
                    r,
                    if focused {
                        palette.accent
                    } else {
                        palette.tile
                    },
                );
                if focused {
                    rect(r.inset(2. * scale), palette.tile);
                }
                let inner = r.inset(8. * scale);
                let caption = Bounds {
                    w: inner.w * 0.42,
                    ..inner
                };
                label(
                    text,
                    caption,
                    17.,
                    palette.paper,
                    TextAlign::Left,
                    &mut emit,
                );
                let selection = format!(
                    "< {} >",
                    options[menu.choice_index(id, value, options)].text
                );
                let state_bounds = Bounds {
                    x: inner.x + inner.w * 0.46,
                    w: inner.w * 0.54,
                    ..inner
                };
                label(
                    &selection,
                    state_bounds,
                    17.,
                    palette.accent,
                    TextAlign::Right,
                    &mut emit,
                );
            }
            Widget::Panel { .. }
            | Widget::Scroll { .. }
            | Widget::Flex { .. }
            | Widget::Grid { .. } => {
                unreachable!("layout only emits leaves")
            }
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

    #[test]
    fn themed_controls_clip_every_primitive_to_their_hit_region() {
        use kardyn_core::{InputState, menu::ChoiceOption};
        use std::collections::{BTreeMap, BTreeSet};
        let atlas = FontAtlas::embedded_default();
        for theme in [Theme::Dark, Theme::Light, Theme::Contrast] {
            for widget in [
                Widget::Input {
                    id: "i".into(),
                    text: "Name".into(),
                    value: "Long text é🦀 to clip".into(),
                    max_length: 256,
                },
                Widget::Slider {
                    id: "s".into(),
                    text: "A long slider caption".into(),
                    value: 0,
                    step: 5,
                },
                Widget::Slider {
                    id: "s".into(),
                    text: "A long slider caption".into(),
                    value: 100,
                    step: 5,
                },
                Widget::Toggle {
                    id: "t".into(),
                    text: "A long toggle caption".into(),
                    value: true,
                    on_text: Some("Sí".into()),
                    off_text: Some("No".into()),
                },
                Widget::Choice {
                    id: "q".into(),
                    text: "A long choice caption".into(),
                    value: "x".into(),
                    options: vec![ChoiceOption {
                        value: "x".into(),
                        text: "An overflowing selection".into(),
                    }],
                },
            ] {
                for (w, h, dpi) in [(120, 300, 1.), (1200, 300, 2.5), (320, 640, 1.5)] {
                    let mut menu = Menu::new(MenuSpec {
                        width: 8,
                        height: 120,
                        pause: false,
                        root: Widget::Panel {
                            theme,
                            disabled: false,
                            child: Box::new(widget.clone()),
                        },
                    })
                    .unwrap();
                    let mut input = InputState::new();
                    input.advance(BTreeSet::new(), BTreeMap::from([("uiScale".into(), dpi)]));
                    menu.sync_scale(&input);
                    let b = menu.layout(w, h).cells[0].bounds;
                    let mut count = 0;
                    paint(&menu, w, h, &atlas, |r, _, uv0, uv1| {
                        count += 1;
                        assert!([r.x, r.y, r.w, r.h].into_iter().all(f32::is_finite));
                        assert!(
                            r.x >= 0.
                                && r.y >= 0.
                                && r.x + r.w <= w as f32
                                && r.y + r.h <= h as f32
                        );
                        assert!(uv0.into_iter().chain(uv1).all(f32::is_finite));
                        if count > 3 {
                            assert!(r.x >= b.x && r.y >= b.y);
                            assert!(r.x + r.w <= b.x + b.w && r.y + r.h <= b.y + b.h);
                        }
                    });
                    assert!(count > 4);
                }
            }
        }
    }

    #[test]
    fn nested_scroll_clips_input_value_and_caret_to_visible_bounds() {
        let menu = Menu::new(MenuSpec {
            width: 200,
            height: 100,
            pause: false,
            root: Widget::Scroll {
                height: 400,
                child: Box::new(Widget::Input {
                    id: "name".into(),
                    text: "Name".into(),
                    value: "WWWé🦀WWWWWWWWWWWWWWWWWW".into(),
                    max_length: 256,
                }),
            },
        })
        .unwrap();
        let atlas = FontAtlas::embedded_default();
        let clip = menu.layout(800, 600).cells[0].clip;
        let mut count = 0;
        paint(&menu, 800, 600, &atlas, |r, _, uv0, uv1| {
            count += 1;
            if count > 5 {
                assert!(r.x >= clip.x && r.y >= clip.y);
                assert!(r.x + r.w <= clip.x + clip.w + 0.001);
                assert!(r.y + r.h <= clip.y + clip.h + 0.001);
                assert!(uv0.into_iter().chain(uv1).all(f32::is_finite));
            }
        });
        assert!(count > 3);
    }

    #[test]
    fn overflow_indicator_stays_in_gutter_and_moves_with_scroll_position() {
        use kardyn_core::InputState;
        use std::collections::{BTreeMap, BTreeSet};
        let mut menu = Menu::new(MenuSpec {
            width: 240,
            height: 180,
            pause: false,
            root: Widget::Scroll {
                height: 600,
                child: Box::new(Widget::Label {
                    text: "Content".into(),
                    size: 18,
                }),
            },
        })
        .unwrap();
        let atlas = FontAtlas::embedded_default();
        let mut positions = Vec::new();
        let mut input = InputState::new();
        for delta in [0., -100.] {
            input.advance_full(BTreeSet::new(), BTreeMap::new(), [0.5, 0.5], [0., delta]);
            menu.update(&input);
            let layout = menu.layout(800, 600);
            let region = &layout.scrolls[0];
            let content_right = layout.cells[0].bounds.x + layout.cells[0].bounds.w;
            let mut count = 0;
            paint(&menu, 800, 600, &atlas, |r, _, _, _| {
                count += 1;
                if (4..=5).contains(&count) {
                    assert!(r.x > content_right);
                    assert!(r.x + r.w <= region.clip.x + region.clip.w + 0.001);
                    assert!(
                        r.y >= region.clip.y && r.y + r.h <= region.clip.y + region.clip.h + 0.001
                    );
                    if count == 5 {
                        positions.push(r.y);
                    }
                }
            });
            assert!(count >= 5);
        }
        assert!(positions[1] > positions[0]);
    }

    #[test]
    fn clipping_preserves_uv_fraction_and_empty_views_emit_nothing() {
        let clip = Bounds {
            x: 10.,
            y: 20.,
            w: 5.,
            h: 5.,
        };
        let b = Bounds {
            x: 5.,
            y: 15.,
            w: 20.,
            h: 20.,
        };
        clipped(clip, b, PAPER, [0., 0.], [1., 1.], &mut |r, _, uv0, uv1| {
            assert_eq!([r.x, r.y, r.w, r.h], [10., 20., 5., 5.]);
            assert_eq!(uv0, [0.25, 0.25]);
            assert_eq!(uv1, [0.5, 0.5]);
        });
        let menu = Menu::new(MenuSpec {
            width: 100,
            height: 100,
            pause: false,
            root: Widget::Label {
                text: "Hidden".into(),
                size: 18,
            },
        })
        .unwrap();
        paint(&menu, 0, 0, &FontAtlas::embedded_default(), |_, _, _, _| {
            panic!("zero viewport")
        });
    }
}

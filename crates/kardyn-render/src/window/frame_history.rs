//! Bounded desktop frame-time ring buffer and F3 performance stats HUD overlay.

use kardyn_core::{HudItem, TextAlign};

/// Maximum number of raw wall-clock frame durations retained for the F3 history graph.
pub(super) const FRAME_HISTORY_CAPACITY: usize = 120;
/// 60 FPS frame budget reference line in milliseconds (`1000 / 60 ~= 16.7 ms`).
pub(super) const REFERENCE_FRAME_MS: f32 = 16.7;
/// 30 FPS secondary guide line in milliseconds (`1000 / 30 ~= 33.3 ms`).
pub(super) const WARN_FRAME_MS: f32 = 33.3;
/// Fixed vertical ceiling of the history bar graph in milliseconds.
/// Frames above this ceiling are clipped to full height and marked as spikes.
pub(super) const GRAPH_SCALE_MAX_MS: f32 = 50.0;

const STATS_TEXT_SCALE: f32 = 0.78;
const GRAPH_LABEL_SCALE: f32 = 0.5;
const MIN_TEXT_SCALE: f32 = 0.5;

const PANEL_FILL: [f32; 4] = [0.05, 0.07, 0.11, 0.84];
const PANEL_BORDER: [f32; 4] = [0.28, 0.72, 0.98, 0.9];
const TEXT_COLOR: [f32; 4] = [0.92, 0.96, 1.0, 1.0];
const MUTED_TEXT_COLOR: [f32; 4] = [0.70, 0.80, 0.92, 0.95];
const REF_LABEL_COLOR: [f32; 4] = [0.48, 0.92, 1.0, 1.0];
const PLOT_BG_COLOR: [f32; 4] = [0.02, 0.03, 0.055, 0.9];
const PLOT_RULE_COLOR: [f32; 4] = [0.30, 0.44, 0.62, 0.55];
const WARN_GUIDE_COLOR: [f32; 4] = [0.98, 0.76, 0.22, 0.22];
const REF_LINE_COLOR: [f32; 4] = [0.85, 0.96, 1.0, 0.88];
const BAR_GOOD_COLOR: [f32; 4] = [0.24, 0.84, 0.58, 0.92];
const BAR_WARN_COLOR: [f32; 4] = [0.98, 0.76, 0.22, 0.94];
const BAR_SLOW_COLOR: [f32; 4] = [0.96, 0.42, 0.22, 0.96];
const BAR_SPIKE_COLOR: [f32; 4] = [1.0, 0.22, 0.36, 1.0];
const BAR_SPIKE_CAP_COLOR: [f32; 4] = [1.0, 0.90, 0.94, 1.0];

/// Fixed-capacity ring buffer storing the latest raw frame durations in milliseconds.
#[derive(Debug, Clone)]
pub(super) struct FrameHistory {
    samples: [f32; FRAME_HISTORY_CAPACITY],
    next: usize,
    len: usize,
}

impl Default for FrameHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameHistory {
    pub(super) const fn new() -> Self {
        Self {
            samples: [0.0; FRAME_HISTORY_CAPACITY],
            next: 0,
            len: 0,
        }
    }

    /// Record a raw frame duration in milliseconds.
    /// Non-finite values are ignored; negative finite values clamp to `0.0`.
    pub(super) fn push(&mut self, duration_ms: f32) {
        if !duration_ms.is_finite() {
            return;
        }
        let ms = duration_ms.max(0.0);
        self.samples[self.next] = ms;
        self.next = (self.next + 1) % FRAME_HISTORY_CAPACITY;
        if self.len < FRAME_HISTORY_CAPACITY {
            self.len += 1;
        }
    }

    pub(super) const fn len(&self) -> usize {
        self.len
    }

    pub(super) const fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[cfg(test)]
    pub(super) const fn capacity(&self) -> usize {
        FRAME_HISTORY_CAPACITY
    }

    /// Iterate over retained samples from oldest to newest.
    pub(super) fn iter_oldest_to_newest(&self) -> impl ExactSizeIterator<Item = f32> + '_ {
        let start = if self.len == FRAME_HISTORY_CAPACITY {
            self.next
        } else {
            0
        };
        (0..self.len).map(move |offset| self.samples[(start + offset) % FRAME_HISTORY_CAPACITY])
    }

    pub(super) fn latest(&self) -> Option<f32> {
        if self.len == 0 {
            return None;
        }
        let idx = (self.next + FRAME_HISTORY_CAPACITY - 1) % FRAME_HISTORY_CAPACITY;
        Some(self.samples[idx])
    }

    pub(super) fn max_ms(&self) -> Option<f32> {
        self.iter_oldest_to_newest().reduce(f32::max)
    }

    pub(super) fn clipped_count(&self, ceiling_ms: f32) -> usize {
        self.iter_oldest_to_newest()
            .filter(|&ms| ms > ceiling_ms)
            .count()
    }

    fn sample_at_oldest_offset(&self, offset: usize) -> f32 {
        debug_assert!(offset < self.len);
        let start = if self.len == FRAME_HISTORY_CAPACITY {
            self.next
        } else {
            0
        };
        self.samples[(start + offset) % FRAME_HISTORY_CAPACITY]
    }
}

/// Toggle the F3 stats and frame-time history overlay flag.
pub(super) fn toggle_stats(show_stats: &mut bool) -> bool {
    *show_stats = !*show_stats;
    *show_stats
}

/// Snapshot of debug HUD flags and viewport metrics for one rendered frame.
#[derive(Debug, Clone, Copy)]
pub(super) struct DebugHudState<'a> {
    pub show_stats: bool,
    pub free_cam: bool,
    pub show_colliders: bool,
    pub user_paused: bool,
    pub ema_frame_ms: f32,
    pub tick: u64,
    pub entity_count: usize,
    pub extra_stats: Option<&'a str>,
    pub viewport_width: u32,
    pub viewport_height: u32,
}

#[derive(Debug, Clone, Copy)]
struct PixelRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl PixelRect {
    fn bottom(&self) -> f32 {
        self.y + self.h
    }

    fn right(&self) -> f32 {
        self.x + self.w
    }

    fn to_norm_rect(self, vw: f32, vh: f32, color: [f32; 4]) -> HudItem {
        let x = (self.x / vw).clamp(0.0, 1.0);
        let y = (self.y / vh).clamp(0.0, 1.0);
        let right = (self.right() / vw).clamp(x, 1.0);
        let bottom = (self.bottom() / vh).clamp(y, 1.0);
        HudItem::Rect {
            x,
            y,
            w: (right - x).max(0.0),
            h: (bottom - y).max(0.0),
            color,
        }
    }
}

#[derive(Debug, Clone)]
struct GraphBar {
    rect: PixelRect,
    ms: f32,
    clipped: bool,
}

#[derive(Debug, Clone)]
struct GraphPlan {
    header: Option<(f32, f32, String)>,
    plot: PixelRect,
    ref_y_px: f32,
    warn_y_px: f32,
    axis_right_x_px: Option<f32>,
    show_footer: bool,
    footer_y_px: f32,
    bars: Vec<GraphBar>,
}

#[derive(Debug, Clone)]
struct DebugHudPlan {
    panel: PixelRect,
    text_right_x_px: f32,
    text_y_px: f32,
    stats_scale: f32,
    #[cfg(test)]
    text_block_bottom_px: f32,
    lines: Vec<String>,
    graph: Option<GraphPlan>,
}

/// Append the desktop debug badges, F3 stats text, and compact frame-time bar graph
/// to the local render snapshot HUD list.
pub(super) fn append_debug_hud(
    hud: &mut Vec<HudItem>,
    state: &DebugHudState<'_>,
    history: &FrameHistory,
) {
    let Some(plan) = plan_debug_hud(state, history, hud) else {
        return;
    };
    emit_debug_hud(hud, &plan, state.viewport_width, state.viewport_height);
}

fn text_target_px(vw: f32, vh: f32, scale: f32) -> f32 {
    scale.clamp(MIN_TEXT_SCALE, 12.0) * (vw.min(vh) / 300.0).max(1.0) * 10.5
}

fn text_line_step_px(vw: f32, vh: f32, scale: f32) -> f32 {
    // LiberationSans line_height / ATLAS_RASTER_PX is ~1.15; keep headroom for descenders.
    text_target_px(vw, vh, scale) * 1.22
}

fn estimate_text_width_px(text: &str, target_px: f32) -> f32 {
    text.chars().count() as f32 * target_px * 0.62
}

fn bar_color(ms: f32) -> [f32; 4] {
    if ms > GRAPH_SCALE_MAX_MS {
        BAR_SPIKE_COLOR
    } else if ms > WARN_FRAME_MS {
        BAR_SLOW_COLOR
    } else if ms > REFERENCE_FRAME_MS {
        BAR_WARN_COLOR
    } else {
        BAR_GOOD_COLOR
    }
}

fn build_graph_header(
    history: &FrameHistory,
    max_w_px: f32,
    label_target_px: f32,
) -> Option<String> {
    let candidates: Vec<String> = if history.is_empty() {
        vec![
            format!("FRAME TIME (0/{FRAME_HISTORY_CAPACITY})  no samples"),
            format!("FRAME MS 0/{FRAME_HISTORY_CAPACITY}"),
            "0f".to_string(),
        ]
    } else {
        let count = history.len();
        let cur = history.latest().unwrap_or(0.0);
        let peak = history.max_ms().unwrap_or(0.0);
        let clipped = history.clipped_count(GRAPH_SCALE_MAX_MS);
        if clipped > 0 {
            vec![
                format!(
                    "FRAME TIME ({count}/{FRAME_HISTORY_CAPACITY})  cur {cur:.1}  max {peak:.1} ms (clip >{:.0})",
                    GRAPH_SCALE_MAX_MS
                ),
                format!("{count}f  cur {cur:.1}  max {peak:.1} ms (clip)"),
                format!("max {peak:.1}ms*"),
            ]
        } else {
            vec![
                format!(
                    "FRAME TIME ({count}/{FRAME_HISTORY_CAPACITY})  cur {cur:.1}  max {peak:.1} ms"
                ),
                format!("{count}f  cur {cur:.1}  max {peak:.1} ms"),
                format!("max {peak:.1}ms"),
            ]
        }
    };

    candidates
        .into_iter()
        .find(|line| estimate_text_width_px(line, label_target_px) <= max_w_px)
}

fn build_bars(history: &FrameHistory, plot: PixelRect) -> Vec<GraphBar> {
    let n = history.len();
    if n == 0 || plot.w <= 0.0 || plot.h <= 0.0 {
        return Vec::new();
    }

    let make_bar = |x: f32, w: f32, ms: f32| -> Option<GraphBar> {
        let clamped_w = w.min(plot.right() - x);
        if clamped_w <= 0.0 {
            return None;
        }
        let clipped = ms > GRAPH_SCALE_MAX_MS;
        let scaled_ms = ms.clamp(0.0, GRAPH_SCALE_MAX_MS);
        let raw_h = (scaled_ms / GRAPH_SCALE_MAX_MS) * plot.h;
        let h = if ms > 0.0 {
            raw_h.max(1.0_f32.min(plot.h)).min(plot.h)
        } else {
            0.0
        };
        if h <= 0.0 {
            return None;
        }
        let y = (plot.bottom() - h).max(plot.y);
        let final_h = (plot.bottom() - y).max(0.0);
        Some(GraphBar {
            rect: PixelRect {
                x,
                y,
                w: clamped_w,
                h: final_h,
            },
            ms,
            clipped,
        })
    };

    let start_slot = FRAME_HISTORY_CAPACITY - n;
    let mut bars = Vec::with_capacity(n);

    if plot.w >= FRAME_HISTORY_CAPACITY as f32 {
        // 1:1 bar per sample, oldest on the left and newest anchored on the right edge.
        let slot_w = plot.w / FRAME_HISTORY_CAPACITY as f32;
        let gap = if slot_w >= 3.0 {
            (slot_w * 0.18).min(1.0)
        } else {
            0.0
        };
        for (idx, ms) in history.iter_oldest_to_newest().enumerate() {
            let slot = start_slot + idx;
            let x0 = plot.x + slot as f32 * slot_w;
            let x1 = plot.x + (slot + 1) as f32 * slot_w - gap;
            let bar_w = (x1 - x0).max(0.5_f32.min(slot_w));
            if let Some(bar) = make_bar(x0, bar_w, ms) {
                bars.push(bar);
            }
        }
    } else {
        // Peak-preserving downsampling when the resized plot is narrower than 120 pixels.
        let cols = (plot.w.floor() as usize).clamp(1, FRAME_HISTORY_CAPACITY);
        let col_w = plot.w / cols as f32;
        for col in 0..cols {
            let slot_lo = col * FRAME_HISTORY_CAPACITY / cols;
            let slot_hi = ((col + 1) * FRAME_HISTORY_CAPACITY / cols).max(slot_lo + 1);
            let mut peak: Option<f32> = None;
            for slot in slot_lo..slot_hi.min(FRAME_HISTORY_CAPACITY) {
                if slot >= start_slot {
                    let ms = history.sample_at_oldest_offset(slot - start_slot);
                    peak = Some(peak.map_or(ms, |cur| cur.max(ms)));
                }
            }
            if let Some(ms) = peak {
                let x = plot.x + col as f32 * col_w;
                if let Some(bar) = make_bar(x, col_w, ms) {
                    bars.push(bar);
                }
            }
        }
    }

    bars
}

fn plan_debug_hud(
    state: &DebugHudState<'_>,
    history: &FrameHistory,
    hud: &[HudItem],
) -> Option<DebugHudPlan> {
    if !state.show_stats && !state.free_cam && !state.show_colliders && !state.user_paused {
        return None;
    }
    if state.viewport_width == 0 || state.viewport_height == 0 {
        return None;
    }

    let vw = state.viewport_width as f32;
    let vh = state.viewport_height as f32;

    let outer_margin_px = (vw.min(vh) * 0.015)
        .clamp(2.0, 20.0)
        .min(vw * 0.1)
        .min(vh * 0.1);
    let panel_right_px = (vw * 0.985).min((vw - outer_margin_px).max(0.0));
    let max_panel_w_px = (panel_right_px - outer_margin_px).max(0.0);
    if max_panel_w_px < 4.0 {
        return None;
    }

    let panel_w_px = (vw * 0.425)
        .max(360.0_f32.min(max_panel_w_px))
        .min(max_panel_w_px);
    let panel_x_px = (panel_right_px - panel_w_px).max(0.0);
    // Leave room for score strips at the top of the viewport. Ignore large
    // backgrounds and centered menus so they cannot push diagnostics offscreen.
    let mut panel_y_px = (vh * 0.015).min((vh - outer_margin_px).max(0.0));
    for item in hud {
        match *item {
            HudItem::Rect { x, y, w, h, .. }
            | HudItem::Bar { x, y, w, h, .. }
            | HudItem::Panel { x, y, w, h, .. }
                if y < 0.1
                    && y + h <= 0.2
                    && x * vw < panel_right_px
                    && (x + w) * vw > panel_x_px =>
            {
                panel_y_px = panel_y_px.max((y + h) * vh + outer_margin_px);
            }
            _ => {}
        }
    }
    let max_panel_h_px = (vh - panel_y_px - outer_margin_px).max(0.0);
    if max_panel_h_px < 4.0 {
        return None;
    }

    let pad_x_px = (panel_w_px * 0.028).clamp(4.0, 14.0).min(panel_w_px * 0.25);
    let pad_y_px = (vh * 0.010).clamp(3.0, 10.0).min(max_panel_h_px * 0.2);
    let inner_x_px = panel_x_px + pad_x_px;
    let inner_w_px = (panel_w_px - 2.0 * pad_x_px).max(0.0);
    let text_right_x_px = panel_x_px + panel_w_px - pad_x_px;
    let text_y_px = panel_y_px + pad_y_px;

    let ema_ms = if state.ema_frame_ms.is_finite() {
        state.ema_frame_ms.max(0.1)
    } else {
        REFERENCE_FRAME_MS
    };
    let fps = (1000.0 / ema_ms).round() as u32;

    let mut raw_stats_lines = Vec::new();
    if state.show_stats {
        let full_stats = format!(
            "{fps} FPS ({ema_ms:.1} ms)  tick {}  entities {}",
            state.tick, state.entity_count
        );
        let min_target_px = text_target_px(vw, vh, MIN_TEXT_SCALE);
        if estimate_text_width_px(&full_stats, min_target_px) <= inner_w_px {
            raw_stats_lines.push(full_stats);
        } else {
            raw_stats_lines.push(format!("{fps} FPS ({ema_ms:.1} ms)"));
        }
        if let Some(extra) = state.extra_stats {
            for line in extra.lines() {
                if !line.is_empty() {
                    raw_stats_lines.push(line.to_string());
                }
            }
        }
    }

    let mut badges = Vec::new();
    if state.user_paused {
        badges.push("PAUSED [F5/F6]");
    }
    if state.free_cam {
        badges.push("FREECAM [F1]");
    }
    if state.show_colliders {
        badges.push("COLLIDERS [F2]");
    }
    if state.show_stats {
        badges.push("STATS [F3]");
    }

    // Choose a readable stats scale that fits inside the panel on narrow windows.
    let base_target_px = text_target_px(vw, vh, STATS_TEXT_SCALE);
    let widest_stats_px = raw_stats_lines
        .iter()
        .map(|line| estimate_text_width_px(line, base_target_px))
        .fold(0.0_f32, f32::max);
    let stats_scale = if widest_stats_px > inner_w_px && widest_stats_px > 0.0 && inner_w_px > 0.0 {
        (STATS_TEXT_SCALE * (inner_w_px / widest_stats_px)).clamp(MIN_TEXT_SCALE, STATS_TEXT_SCALE)
    } else {
        STATS_TEXT_SCALE
    };
    let stats_target_px = text_target_px(vw, vh, stats_scale);
    let stats_line_step_px = text_line_step_px(vw, vh, stats_scale);

    let mut lines = raw_stats_lines;
    if !badges.is_empty() {
        let mut current = String::new();
        for badge in badges {
            if current.is_empty() {
                current.push_str(badge);
            } else {
                let candidate = format!("{current}  |  {badge}");
                if estimate_text_width_px(&candidate, stats_target_px) <= inner_w_px {
                    current = candidate;
                } else {
                    lines.push(current);
                    current = badge.to_string();
                }
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }

    let text_block_h_px = lines.len() as f32 * stats_line_step_px;
    let text_block_bottom_px = text_y_px + text_block_h_px;
    let text_only_panel_h_px = (pad_y_px * 2.0 + text_block_h_px).min(max_panel_h_px);

    let mut panel_h_px = text_only_panel_h_px;
    let mut graph = None;

    if state.show_stats && inner_w_px >= 16.0 {
        let avail_for_graph_px = (max_panel_h_px - text_only_panel_h_px).max(0.0);
        let section_gap_px = (pad_y_px * 0.9).clamp(3.0, 8.0);
        let label_target_px = text_target_px(vw, vh, GRAPH_LABEL_SCALE);
        let label_step_px = text_line_step_px(vw, vh, GRAPH_LABEL_SCALE);
        let header_gap_px = (pad_y_px * 0.45).clamp(2.0, 5.0);
        let footer_gap_px = (pad_y_px * 0.35).clamp(1.0, 4.0);
        let desired_plot_h_px = (vh * 0.11).max(label_step_px * 4.2);

        let header_text = build_graph_header(history, inner_w_px, label_target_px);
        let header_cost = if header_text.is_some() {
            label_step_px + header_gap_px
        } else {
            0.0
        };
        let footer_cost = footer_gap_px + label_step_px;

        let (use_header, use_footer, raw_plot_h_px) =
            if avail_for_graph_px >= section_gap_px + header_cost + 12.0 + footer_cost {
                let h = desired_plot_h_px
                    .min(avail_for_graph_px - section_gap_px - header_cost - footer_cost);
                (header_text.is_some(), true, h)
            } else if avail_for_graph_px >= section_gap_px + header_cost + 10.0 {
                let h = desired_plot_h_px.min(avail_for_graph_px - section_gap_px - header_cost);
                (header_text.is_some(), false, h)
            } else if avail_for_graph_px >= section_gap_px + 8.0 {
                let h = desired_plot_h_px.min(avail_for_graph_px - section_gap_px);
                (false, false, h)
            } else {
                (false, false, 0.0)
            };

        if raw_plot_h_px >= 8.0 {
            let axis_label_w_px = estimate_text_width_px("16.7 ms", label_target_px);
            let axis_gap_px = (label_target_px * 0.45).clamp(3.0, 7.0);
            let gutter_w_px = axis_label_w_px + axis_gap_px;

            let (plot_x_raw, plot_w_raw, axis_right_x_px) = if inner_w_px >= gutter_w_px + 24.0 {
                (
                    inner_x_px + gutter_w_px,
                    inner_w_px - gutter_w_px,
                    Some(inner_x_px + axis_label_w_px),
                )
            } else {
                (inner_x_px, inner_w_px, None)
            };

            let mut cursor_y = text_block_bottom_px + section_gap_px;
            let header = if use_header {
                let y = cursor_y;
                cursor_y += label_step_px + header_gap_px;
                header_text.map(|text| (text_right_x_px, y, text))
            } else {
                None
            };

            let plot_x = plot_x_raw.round().clamp(inner_x_px, text_right_x_px);
            let plot_y = cursor_y.round().max(text_block_bottom_px + 1.0);
            let plot_w = plot_w_raw
                .floor()
                .min((text_right_x_px - plot_x).max(0.0))
                .max(0.0);
            let max_plot_bottom =
                panel_y_px + max_panel_h_px - pad_y_px - if use_footer { footer_cost } else { 0.0 };
            let plot_h = raw_plot_h_px
                .floor()
                .min((max_plot_bottom - plot_y).max(0.0))
                .max(0.0);

            if plot_w >= 8.0 && plot_h >= 8.0 {
                let plot = PixelRect {
                    x: plot_x,
                    y: plot_y,
                    w: plot_w,
                    h: plot_h,
                };
                let ref_frac = (REFERENCE_FRAME_MS / GRAPH_SCALE_MAX_MS).clamp(0.0, 1.0);
                let warn_frac = (WARN_FRAME_MS / GRAPH_SCALE_MAX_MS).clamp(0.0, 1.0);
                let ref_y_px = plot.bottom() - ref_frac * plot.h;
                let warn_y_px = plot.bottom() - warn_frac * plot.h;

                let show_footer = use_footer
                    && plot.w >= estimate_text_width_px("oldest   newest", label_target_px);
                let footer_y_px = plot.bottom() + footer_gap_px;

                let content_bottom = if show_footer {
                    footer_y_px + label_step_px
                } else {
                    plot.bottom()
                };
                panel_h_px = (content_bottom + pad_y_px - panel_y_px)
                    .max(text_only_panel_h_px)
                    .min(max_panel_h_px);

                let bars = build_bars(history, plot);
                graph = Some(GraphPlan {
                    header,
                    plot,
                    ref_y_px,
                    warn_y_px,
                    axis_right_x_px,
                    show_footer,
                    footer_y_px,
                    bars,
                });
            }
        }
    }

    Some(DebugHudPlan {
        panel: PixelRect {
            x: panel_x_px,
            y: panel_y_px,
            w: panel_w_px,
            h: panel_h_px,
        },
        text_right_x_px,
        text_y_px,
        stats_scale,
        #[cfg(test)]
        text_block_bottom_px,
        lines,
        graph,
    })
}

fn emit_debug_hud(hud: &mut Vec<HudItem>, plan: &DebugHudPlan, viewport_w: u32, viewport_h: u32) {
    let vw = viewport_w as f32;
    let vh = viewport_h as f32;

    let px = (plan.panel.x / vw).clamp(0.0, 1.0);
    let py = (plan.panel.y / vh).clamp(0.0, 1.0);
    let pr = (plan.panel.right() / vw).clamp(px, 1.0);
    let pb = (plan.panel.bottom() / vh).clamp(py, 1.0);
    hud.push(HudItem::Panel {
        x: px,
        y: py,
        w: (pr - px).max(0.0),
        h: (pb - py).max(0.0),
        fill_color: PANEL_FILL,
        border_color: PANEL_BORDER,
        border_px: 1.5,
        roundness: 0.0,
    });

    if !plan.lines.is_empty() {
        hud.push(HudItem::Text {
            x: (plan.text_right_x_px / vw).clamp(0.0, 1.0),
            y: (plan.text_y_px / vh).clamp(0.0, 1.0),
            text: plan.lines.join("\n"),
            scale: plan.stats_scale,
            color: TEXT_COLOR,
            align: TextAlign::Right,
        });
    }

    let Some(graph) = &plan.graph else {
        return;
    };

    if let Some((hx, hy, text)) = &graph.header {
        hud.push(HudItem::Text {
            x: (hx / vw).clamp(0.0, 1.0),
            y: (hy / vh).clamp(0.0, 1.0),
            text: text.clone(),
            scale: GRAPH_LABEL_SCALE,
            color: MUTED_TEXT_COLOR,
            align: TextAlign::Right,
        });
    }

    // Plot backdrop and subtle ceiling/baseline rules.
    hud.push(graph.plot.to_norm_rect(vw, vh, PLOT_BG_COLOR));

    let rule_h = 1.0_f32.min(graph.plot.h * 0.15);
    hud.push(
        PixelRect {
            x: graph.plot.x,
            y: graph.plot.y,
            w: graph.plot.w,
            h: rule_h,
        }
        .to_norm_rect(vw, vh, PLOT_RULE_COLOR),
    );
    hud.push(
        PixelRect {
            x: graph.plot.x,
            y: (graph.plot.bottom() - rule_h).max(graph.plot.y),
            w: graph.plot.w,
            h: rule_h,
        }
        .to_norm_rect(vw, vh, PLOT_RULE_COLOR),
    );

    // Subtle 33.3 ms guide behind the bars.
    let warn_y = (graph.warn_y_px - rule_h * 0.5).clamp(
        graph.plot.y,
        (graph.plot.bottom() - rule_h).max(graph.plot.y),
    );
    hud.push(
        PixelRect {
            x: graph.plot.x,
            y: warn_y,
            w: graph.plot.w,
            h: rule_h,
        }
        .to_norm_rect(vw, vh, WARN_GUIDE_COLOR),
    );

    // Raw frame duration bars (oldest to newest) with clipped spike caps.
    let cap_h_base = (graph.plot.h * 0.045).clamp(1.5, 3.0);
    for bar in &graph.bars {
        hud.push(bar.rect.to_norm_rect(vw, vh, bar_color(bar.ms)));
        if bar.clipped {
            let cap_h = cap_h_base.min(bar.rect.h);
            hud.push(
                PixelRect {
                    x: bar.rect.x,
                    y: graph.plot.y,
                    w: bar.rect.w,
                    h: cap_h,
                }
                .to_norm_rect(vw, vh, BAR_SPIKE_CAP_COLOR),
            );
        }
    }

    // Prominent 16.7 ms (60 FPS budget) reference line drawn over the bars.
    let ref_h = (vh / 600.0).clamp(1.0, 2.0).min(graph.plot.h * 0.2);
    let ref_line_y = (graph.ref_y_px - ref_h * 0.5).clamp(
        graph.plot.y,
        (graph.plot.bottom() - ref_h).max(graph.plot.y),
    );
    hud.push(
        PixelRect {
            x: graph.plot.x,
            y: ref_line_y,
            w: graph.plot.w,
            h: ref_h,
        }
        .to_norm_rect(vw, vh, REF_LINE_COLOR),
    );

    // Labeled millisecond scale on the left axis, omitting ticks that would overlap on tiny windows.
    if let Some(axis_right_x) = graph.axis_right_x_px {
        let label_target_px = text_target_px(vw, vh, GRAPH_LABEL_SCALE);
        let glyph_h = label_target_px * 1.05;
        let axis_x_norm = (axis_right_x / vw).clamp(0.0, 1.0);

        if graph.plot.h >= glyph_h {
            let y_top = graph.plot.y;
            let y_bot = (graph.plot.bottom() - glyph_h).max(graph.plot.y);
            let y_ref = (graph.ref_y_px - glyph_h * 0.5).clamp(y_top, y_bot);

            if y_top + glyph_h + 1.0 <= y_ref {
                hud.push(HudItem::Text {
                    x: axis_x_norm,
                    y: (y_top / vh).clamp(0.0, 1.0),
                    text: format!("{:.0} ms", GRAPH_SCALE_MAX_MS),
                    scale: GRAPH_LABEL_SCALE,
                    color: MUTED_TEXT_COLOR,
                    align: TextAlign::Right,
                });
            }

            hud.push(HudItem::Text {
                x: axis_x_norm,
                y: (y_ref / vh).clamp(0.0, 1.0),
                text: format!("{REFERENCE_FRAME_MS:.1} ms"),
                scale: GRAPH_LABEL_SCALE,
                color: REF_LABEL_COLOR,
                align: TextAlign::Right,
            });

            if y_ref + glyph_h + 1.0 <= y_bot {
                hud.push(HudItem::Text {
                    x: axis_x_norm,
                    y: (y_bot / vh).clamp(0.0, 1.0),
                    text: "0 ms".to_string(),
                    scale: GRAPH_LABEL_SCALE,
                    color: MUTED_TEXT_COLOR,
                    align: TextAlign::Right,
                });
            }
        }
    }

    if graph.show_footer {
        let fy = (graph.footer_y_px / vh).clamp(0.0, 1.0);
        hud.push(HudItem::Text {
            x: (graph.plot.x / vw).clamp(0.0, 1.0),
            y: fy,
            text: "oldest".to_string(),
            scale: GRAPH_LABEL_SCALE,
            color: MUTED_TEXT_COLOR,
            align: TextAlign::Left,
        });
        hud.push(HudItem::Text {
            x: (graph.plot.right() / vw).clamp(0.0, 1.0),
            y: fy,
            text: "newest".to_string(),
            scale: GRAPH_LABEL_SCALE,
            color: MUTED_TEXT_COLOR,
            align: TextAlign::Right,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::{FontAtlas, build_hud_geometry};

    fn sample_state<'a>(show_stats: bool, w: u32, h: u32) -> DebugHudState<'a> {
        DebugHudState {
            show_stats,
            free_cam: false,
            show_colliders: false,
            user_paused: false,
            ema_frame_ms: 16.7,
            tick: 120,
            entity_count: 14,
            extra_stats: Some("audio Cpal  voices 2"),
            viewport_width: w,
            viewport_height: h,
        }
    }

    #[test]
    fn stats_clear_the_game_score_strip_after_resize() {
        let mut history = FrameHistory::new();
        history.push(77.);
        for (w, h) in [(1024, 768), (800, 600), (360, 640)] {
            let mut hud = vec![HudItem::Rect {
                x: 0.04,
                y: 0.045,
                w: 0.92,
                h: 0.079,
                color: [1.; 4],
            }];
            append_debug_hud(&mut hud, &sample_state(true, w, h), &history);
            assert!(matches!(hud[1], HudItem::Panel { y, .. } if y > 0.124));
            assert!(hud.iter().any(
                |item| matches!(item, HudItem::Rect { color, .. } if *color == BAR_SPIKE_COLOR)
            ));
            assert_hud_items_in_bounds(&hud);
        }
    }

    fn assert_hud_items_in_bounds(items: &[HudItem]) {
        for item in items {
            match item {
                HudItem::Rect { x, y, w, h, .. } | HudItem::Panel { x, y, w, h, .. } => {
                    assert!(
                        x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite(),
                        "non-finite rect/panel: {item:?}"
                    );
                    assert!(
                        *x >= 0.0 && *y >= 0.0 && *w >= 0.0 && *h >= 0.0,
                        "negative coord or size: {item:?}"
                    );
                    assert!(
                        x + w <= 1.0001 && y + h <= 1.0001,
                        "item exceeds [0,1] bounds: {item:?}"
                    );
                }
                HudItem::Text { x, y, scale, .. } => {
                    assert!(
                        x.is_finite() && y.is_finite() && scale.is_finite(),
                        "non-finite text: {item:?}"
                    );
                    assert!(
                        *x >= 0.0 && *x <= 1.0 && *y >= 0.0 && *y <= 1.0,
                        "text anchor out of bounds: {item:?}"
                    );
                }
                _ => {}
            }
        }
    }

    #[test]
    fn frame_history_wraparound_keeps_latest_120_oldest_to_newest() {
        let mut history = FrameHistory::new();
        assert_eq!(history.capacity(), 120);
        assert!(history.is_empty());
        assert_eq!(history.len(), 0);
        assert_eq!(history.latest(), None);
        assert_eq!(history.max_ms(), None);

        // Partial fill before wraparound.
        for i in 1..=10 {
            history.push(i as f32);
        }
        assert_eq!(history.len(), 10);
        assert_eq!(history.latest(), Some(10.0));
        let partial: Vec<f32> = history.iter_oldest_to_newest().collect();
        assert_eq!(partial, (1..=10).map(|i| i as f32).collect::<Vec<_>>());

        // Fill through multiple wraps (total 305 samples).
        for i in 11..=305 {
            history.push(i as f32);
        }
        assert_eq!(history.len(), 120);
        assert_eq!(history.latest(), Some(305.0));
        assert_eq!(history.max_ms(), Some(305.0));
        let wrapped: Vec<f32> = history.iter_oldest_to_newest().collect();
        assert_eq!(wrapped.len(), 120);
        let expected: Vec<f32> = (186..=305).map(|i| i as f32).collect();
        assert_eq!(wrapped, expected);

        // Non-finite inputs are ignored and negative finite values clamp to 0.
        history.push(f32::NAN);
        history.push(f32::INFINITY);
        history.push(f32::NEG_INFINITY);
        assert_eq!(history.latest(), Some(305.0));
        history.push(-4.5);
        assert_eq!(history.latest(), Some(0.0));
        assert_eq!(history.len(), 120);
    }

    #[test]
    fn graph_scaling_maps_milliseconds_oldest_to_newest_with_16_7_reference() {
        let mut history = FrameHistory::new();
        let samples = [8.35_f32, 16.7, 33.4, 50.0];
        for ms in samples {
            history.push(ms);
        }

        let state = sample_state(true, 1280, 720);
        let plan = plan_debug_hud(&state, &history, &[]).expect("hud plan");
        let graph = plan.graph.as_ref().expect("graph plan");
        assert_eq!(graph.bars.len(), 4);

        // Bars are ordered strictly oldest to newest from left to right and right-aligned.
        for pair in graph.bars.windows(2) {
            assert!(
                pair[0].rect.x < pair[1].rect.x,
                "bars must progress left-to-right: {:?} vs {:?}",
                pair[0].rect,
                pair[1].rect
            );
        }
        let newest = graph.bars.last().unwrap();
        assert!(
            (graph.plot.right() - newest.rect.right()).abs() <= 2.0,
            "newest bar should anchor near plot right edge"
        );

        // Linear scaling checks: 16.7 ms matches reference line, 33.4 is 2x 16.7, 50.0 fills plot.
        let h8 = graph.bars[0].rect.h;
        let h16 = graph.bars[1].rect.h;
        let h33 = graph.bars[2].rect.h;
        let h50 = graph.bars[3].rect.h;
        assert!(
            (h16 - h8 * 2.0).abs() < 0.05,
            "16.7 ms should be 2x 8.35 ms"
        );
        assert!(
            (h33 - h16 * 2.0).abs() < 0.05,
            "33.4 ms should be 2x 16.7 ms"
        );
        assert!(
            (h50 - graph.plot.h).abs() < 0.05,
            "50.0 ms should reach full plot height"
        );
        assert!(
            (graph.bars[1].rect.y - graph.ref_y_px).abs() < 0.05,
            "16.7 ms bar top ({}) must match 16.7 ms reference line ({})",
            graph.bars[1].rect.y,
            graph.ref_y_px
        );
        assert!(graph.bars.iter().all(|b| !b.clipped));

        // Verify emitted HUD labels include millisecond scale and 16.7 ms reference.
        let mut hud = Vec::new();
        append_debug_hud(&mut hud, &state, &history);
        assert_hud_items_in_bounds(&hud);
        let texts: Vec<&str> = hud
            .iter()
            .filter_map(|item| match item {
                HudItem::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            texts.contains(&"50 ms"),
            "missing 50 ms scale label: {texts:?}"
        );
        assert!(
            texts.contains(&"16.7 ms"),
            "missing 16.7 ms reference label: {texts:?}"
        );
        assert!(
            texts.contains(&"0 ms"),
            "missing 0 ms baseline label: {texts:?}"
        );
        assert!(texts.contains(&"oldest") && texts.contains(&"newest"));
    }

    #[test]
    fn spikes_clip_cleanly_at_ceiling_without_compressing_normal_frames() {
        let mut normal_history = FrameHistory::new();
        normal_history.push(16.7);

        let mut spike_history = FrameHistory::new();
        spike_history.push(16.7);
        spike_history.push(142.5);
        spike_history.push(800.0);

        let state = sample_state(true, 1280, 720);
        let normal_plan = plan_debug_hud(&state, &normal_history, &[]).unwrap();
        let spike_plan = plan_debug_hud(&state, &spike_history, &[]).unwrap();
        let normal_graph = normal_plan.graph.as_ref().unwrap();
        let spike_graph = spike_plan.graph.as_ref().unwrap();

        assert_eq!(spike_history.max_ms(), Some(800.0));
        assert_eq!(spike_history.clipped_count(GRAPH_SCALE_MAX_MS), 2);
        assert_eq!(spike_graph.bars.len(), 3);

        // Normal 16.7 ms bar keeps exact height even with 800 ms spikes present.
        assert!(
            (spike_graph.bars[0].rect.h - normal_graph.bars[0].rect.h).abs() < 0.01,
            "spikes must not shrink normal frame bars"
        );
        assert!(!spike_graph.bars[0].clipped);

        // Spikes clip cleanly to the plot top and set clipped flag.
        for spike_bar in &spike_graph.bars[1..] {
            assert!(spike_bar.clipped);
            assert!(
                (spike_bar.rect.y - spike_graph.plot.y).abs() < 0.01,
                "clipped spike must align with plot top"
            );
            assert!(
                (spike_bar.rect.h - spike_graph.plot.h).abs() < 0.01,
                "clipped spike must span full plot height"
            );
        }

        // Header surfaces unclipped raw max and clip indicator, and cap rects are emitted.
        let mut hud = Vec::new();
        append_debug_hud(&mut hud, &state, &spike_history);
        assert_hud_items_in_bounds(&hud);
        let has_peak_and_clip = hud.iter().any(|item| match item {
            HudItem::Text { text, .. } => text.contains("800.0") && text.contains("clip"),
            _ => false,
        });
        assert!(
            has_peak_and_clip,
            "header should report raw peak and clipping"
        );
        let cap_count = hud
            .iter()
            .filter(
                |item| matches!(item, HudItem::Rect { color, .. } if *color == BAR_SPIKE_CAP_COLOR),
            )
            .count();
        assert_eq!(
            cap_count, 2,
            "each clipped spike bar should draw a cap marker"
        );
    }

    #[test]
    fn empty_history_and_resize_dimensions_produce_valid_geometry_without_overlap() {
        let atlas = FontAtlas::embedded_default();
        let empty = FrameHistory::new();
        let mut full = FrameHistory::new();
        for i in 0..160 {
            let ms = if i % 37 == 0 {
                125.0
            } else {
                8.0 + (i % 25) as f32
            };
            full.push(ms);
        }

        let sizes = [
            (0, 0),
            (1, 1),
            (64, 48),
            (120, 90),
            (160, 120),
            (240, 640),
            (320, 240),
            (640, 360),
            (1280, 120),
            (1280, 720),
            (1920, 1080),
            (3840, 2160),
        ];

        for &(w, h) in &sizes {
            for history in [&empty, &full] {
                let mut state = sample_state(true, w, h);
                state.free_cam = true;
                state.show_colliders = true;
                state.user_paused = true;

                let mut hud = Vec::new();
                append_debug_hud(&mut hud, &state, history);
                assert_hud_items_in_bounds(&hud);

                if let Some(plan) = plan_debug_hud(&state, history, &[])
                    && let Some(graph) = &plan.graph
                {
                    // Graph header and plot stay strictly below stats and badge lines.
                    assert!(
                        graph.plot.y > plan.text_block_bottom_px,
                        "plot overlaps stats/badges at {w}x{h}: plot_y={} text_bottom={}",
                        graph.plot.y,
                        plan.text_block_bottom_px
                    );
                    if let Some((_, hy, _)) = &graph.header {
                        assert!(
                            *hy >= plan.text_block_bottom_px,
                            "graph header overlaps stats/badges at {w}x{h}"
                        );
                    }
                    if history.is_empty() {
                        assert!(graph.bars.is_empty());
                    } else {
                        assert!(!graph.bars.is_empty());
                        for bar in &graph.bars {
                            assert!(bar.rect.x >= graph.plot.x - 0.01);
                            assert!(bar.rect.right() <= graph.plot.right() + 0.01);
                            assert!(bar.rect.y >= graph.plot.y - 0.01);
                            assert!(bar.rect.bottom() <= graph.plot.bottom() + 0.01);
                        }
                    }
                }

                // Verify build_hud_geometry produces finite vertices and valid indices at every size.
                if w > 0 && h > 0 {
                    let (verts, indices) = build_hud_geometry(&hud, w, h, &atlas);
                    assert!(
                        verts
                            .iter()
                            .all(|v| v.pos_ndc[0].is_finite() && v.pos_ndc[1].is_finite()),
                        "non-finite HUD vertex at {w}x{h}"
                    );
                    assert!(indices.iter().all(|&i| (i as usize) < verts.len()));
                }
            }
        }
    }

    #[test]
    fn f3_toggle_controls_stats_and_graph_together_while_keeping_badges_readable() {
        let mut history = FrameHistory::new();
        for i in 0..30 {
            history.push(14.0 + (i % 5) as f32);
        }

        let mut show_stats = false;

        // Everything off: nothing is appended to HUD.
        let mut hud = Vec::new();
        append_debug_hud(&mut hud, &sample_state(show_stats, 1280, 720), &history);
        assert!(hud.is_empty());

        // Other debug modes active with F3 off: badges render cleanly with NO graph.
        let mut other_modes = sample_state(show_stats, 1280, 720);
        other_modes.free_cam = true;
        other_modes.show_colliders = true;
        other_modes.user_paused = true;
        let plan_off = plan_debug_hud(&other_modes, &history, &[]).expect("badges panel");
        assert!(
            plan_off.graph.is_none(),
            "graph must stay hidden when F3 is off"
        );
        let joined_off = plan_off.lines.join("\n");
        assert!(joined_off.contains("PAUSED [F5/F6]"));
        assert!(joined_off.contains("FREECAM [F1]"));
        assert!(joined_off.contains("COLLIDERS [F2]"));
        assert!(!joined_off.contains("STATS [F3]"));

        // Press F3 ON: stats, STATS [F3] badge, and graph all appear together.
        assert!(toggle_stats(&mut show_stats));
        let mut all_on = other_modes;
        all_on.show_stats = show_stats;
        let plan_on = plan_debug_hud(&all_on, &history, &[]).expect("stats + graph panel");
        let graph = plan_on
            .graph
            .as_ref()
            .expect("graph should appear with F3 on");
        assert_eq!(graph.bars.len(), 30);
        let joined_on = plan_on.lines.join("\n");
        assert!(joined_on.contains("FPS"));
        assert!(joined_on.contains("PAUSED [F5/F6]"));
        assert!(joined_on.contains("FREECAM [F1]"));
        assert!(joined_on.contains("COLLIDERS [F2]"));
        assert!(joined_on.contains("STATS [F3]"));
        assert!(
            plan_on.lines.len() >= 4,
            "all four badges should wrap onto separate readable lines inside the panel: {:?}",
            plan_on.lines
        );
        assert!(graph.plot.y > plan_on.text_block_bottom_px);

        // Press F3 OFF again: graph and stats disappear while other badges remain intact.
        assert!(!toggle_stats(&mut show_stats));
        let mut back_off = all_on;
        back_off.show_stats = show_stats;
        let plan_back_off = plan_debug_hud(&back_off, &history, &[]).expect("badges remain");
        assert!(plan_back_off.graph.is_none());
        let mut hud_back_off = Vec::new();
        append_debug_hud(&mut hud_back_off, &back_off, &history);
        assert!(
            !hud_back_off
                .iter()
                .any(|item| matches!(item, HudItem::Rect { .. })),
            "no graph rects should be emitted when F3 is toggled off"
        );
    }

    fn item_pixel_bounds(
        item: &HudItem,
        w: u32,
        h: u32,
        atlas: &FontAtlas,
    ) -> Option<(f32, f32, f32, f32)> {
        let (verts, _) = build_hud_geometry(std::slice::from_ref(item), w, h, atlas);
        if verts.is_empty() {
            return None;
        }
        let wf = w as f32;
        let hf = h as f32;
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for v in verts {
            let px = (v.pos_ndc[0] + 1.0) * 0.5 * wf;
            let py = (1.0 - v.pos_ndc[1]) * 0.5 * hf;
            min_x = min_x.min(px);
            max_x = max_x.max(px);
            min_y = min_y.min(py);
            max_y = max_y.max(py);
        }
        Some((min_x, min_y, max_x, max_y))
    }

    #[test]
    fn rendered_glyphs_stay_inside_panel_and_do_not_collide_across_sizes() {
        let atlas = FontAtlas::embedded_default();
        let mut history = FrameHistory::new();
        for i in 0..120 {
            history.push(if i == 90 {
                142.0
            } else {
                14.0 + (i % 8) as f32
            });
        }

        for &(w, h) in &[
            (320, 240),
            (640, 360),
            (800, 600),
            (1280, 720),
            (1920, 1080),
        ] {
            let mut state = sample_state(true, w, h);
            state.free_cam = true;
            state.show_colliders = true;
            state.user_paused = true;

            let plan = plan_debug_hud(&state, &history, &[]).expect("plan");
            let graph = plan.graph.as_ref().expect("graph");
            let mut hud = Vec::new();
            append_debug_hud(&mut hud, &state, &history);

            let panel_bounds = item_pixel_bounds(&hud[0], w, h, &atlas).expect("panel bounds");
            let stats_bounds = item_pixel_bounds(&hud[1], w, h, &atlas).expect("stats bounds");

            // Stats and badges stay inside the panel horizontally and strictly above the graph.
            assert!(
                stats_bounds.0 >= panel_bounds.0 - 1.0 && stats_bounds.2 <= panel_bounds.2 + 1.0,
                "stats/badges overflow panel horizontally at {w}x{h}: stats={stats_bounds:?} panel={panel_bounds:?}"
            );
            assert!(
                stats_bounds.3 <= graph.plot.y,
                "stats/badges overlap plot at {w}x{h}: stats_bottom={} plot_y={}",
                stats_bounds.3,
                graph.plot.y
            );

            // Check every emitted text item stays inside the panel horizontally and vertically.
            let mut axis_boxes = Vec::new();
            let mut footer_boxes = Vec::new();
            for item in &hud[1..] {
                if let HudItem::Text { text, .. } = item
                    && let Some(b) = item_pixel_bounds(item, w, h, &atlas)
                {
                    assert!(
                        b.0 >= panel_bounds.0 - 1.5 && b.2 <= panel_bounds.2 + 1.5,
                        "text {:?} overflows panel X at {w}x{h}: box={b:?} panel={panel_bounds:?}",
                        text
                    );
                    assert!(
                        b.1 >= panel_bounds.1 - 1.5 && b.3 <= panel_bounds.3 + 1.5,
                        "text {:?} overflows panel Y at {w}x{h}: box={b:?} panel={panel_bounds:?}",
                        text
                    );
                    if text == "50 ms" || text == "16.7 ms" || text == "0 ms" {
                        assert!(
                            b.2 <= graph.plot.x + 1.0,
                            "axis label {:?} intrudes into plot at {w}x{h}: box={b:?} plot_x={}",
                            text,
                            graph.plot.x
                        );
                        axis_boxes.push((text.clone(), b));
                    }
                    if text == "oldest" || text == "newest" {
                        footer_boxes.push((text.clone(), b));
                    }
                }
            }

            // Axis labels do not vertically collide with each other.
            for i in 0..axis_boxes.len() {
                for j in (i + 1)..axis_boxes.len() {
                    let (t1, b1) = &axis_boxes[i];
                    let (t2, b2) = &axis_boxes[j];
                    let overlaps_y = b1.1 < b2.3 && b2.1 < b1.3;
                    assert!(
                        !overlaps_y,
                        "axis labels {t1:?} and {t2:?} collide at {w}x{h}: {b1:?} vs {b2:?}"
                    );
                }
            }

            // Footer labels ("oldest", "newest") do not collide horizontally.
            if footer_boxes.len() == 2 {
                assert!(
                    footer_boxes[0].1.2 < footer_boxes[1].1.0,
                    "footer labels overlap at {w}x{h}: {:?}",
                    footer_boxes
                );
            }
        }
    }

    #[test]
    fn narrow_resize_aggregates_columns_preserving_spikes_and_restores_on_expand() {
        let mut history = FrameHistory::new();
        for i in 0..120 {
            history.push(if i == 42 { 150.0 } else { 12.0 });
        }

        // Narrow viewport where plot width < 120 pixels triggers peak-preserving column buckets.
        let narrow_state = sample_state(true, 110, 120);
        let narrow_plan = plan_debug_hud(&narrow_state, &history, &[]).expect("narrow plan");
        let narrow_graph = narrow_plan.graph.as_ref().expect("narrow graph");
        assert!(narrow_graph.plot.w < FRAME_HISTORY_CAPACITY as f32);
        assert!(narrow_graph.bars.len() < FRAME_HISTORY_CAPACITY);
        assert!(
            narrow_graph.bars.iter().all(|b| b.rect.w >= 1.0 - 1e-4),
            "aggregated bars should be at least 1 pixel wide"
        );
        assert!(
            narrow_graph
                .bars
                .iter()
                .any(|b| b.clipped && (b.ms - 150.0).abs() < 0.01),
            "peak-preserving aggregation must retain the 150 ms spike"
        );
        for pair in narrow_graph.bars.windows(2) {
            assert!(pair[0].rect.x < pair[1].rect.x);
        }

        // Expanding back to desktop width restores all 120 individual bars intact.
        let wide_state = sample_state(true, 1280, 720);
        let wide_plan = plan_debug_hud(&wide_state, &history, &[]).expect("wide plan");
        let wide_graph = wide_plan.graph.as_ref().expect("wide graph");
        assert_eq!(wide_graph.bars.len(), 120);
        assert!(wide_graph.bars[42].clipped);
        assert!((wide_graph.bars[42].ms - 150.0).abs() < 0.01);
    }
}

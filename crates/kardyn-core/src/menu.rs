//! Retained controls. Layout and hit testing use the same pixel bounds.
use crate::InputState;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuSpec {
    /// Maximum panel dimensions in logical pixels.
    pub width: u16,
    pub height: u16,
    #[serde(default)]
    pub pause: bool,
    pub root: Widget,
}

fn label_size() -> u16 {
    18
}
fn gap() -> u16 {
    12
}
fn max_length() -> u16 {
    256
}
fn step() -> u8 {
    5
}

/// Built-in palettes. The default preserves the original menu appearance.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Dark,
    Light,
    Contrast,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChoiceOption {
    pub value: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Widget {
    /// A reusable theme and enabled-state scope; it consumes no layout space.
    Panel {
        #[serde(default)]
        theme: Theme,
        #[serde(default)]
        disabled: bool,
        child: Box<Widget>,
    },
    Input {
        id: String,
        text: String,
        value: String,
        #[serde(default = "max_length", rename = "maxLength")]
        max_length: u16,
    },
    Scroll {
        height: u16,
        child: Box<Widget>,
    },
    Toggle {
        id: String,
        text: String,
        value: bool,
        #[serde(default, rename = "onText", skip_serializing_if = "Option::is_none")]
        on_text: Option<String>,
        #[serde(default, rename = "offText", skip_serializing_if = "Option::is_none")]
        off_text: Option<String>,
    },
    Choice {
        id: String,
        text: String,
        value: String,
        options: Vec<ChoiceOption>,
    },
    Flex {
        #[serde(default)]
        row: bool,
        #[serde(default = "gap")]
        gap: u16,
        #[serde(default)]
        weights: Vec<u16>,
        children: Vec<Widget>,
    },
    Grid {
        columns: u16,
        #[serde(default = "gap")]
        gap: u16,
        children: Vec<Widget>,
    },
    Label {
        text: String,
        #[serde(default = "label_size")]
        size: u16,
    },
    Button {
        id: String,
        text: String,
    },
    Slider {
        id: String,
        text: String,
        value: u8,
        #[serde(default = "step")]
        step: u8,
    },
}

impl Widget {
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Button { id, .. }
            | Self::Slider { id, .. }
            | Self::Toggle { id, .. }
            | Self::Choice { id, .. }
            | Self::Input { id, .. } => Some(id),
            _ => None,
        }
    }

    fn validate(&self, depth: u8, remaining: &mut usize, ids: &mut BTreeSet<String>) -> bool {
        if depth > 12 || *remaining == 0 {
            return false;
        }
        *remaining -= 1;
        let text = match self {
            Self::Panel { child, .. } => return child.validate(depth + 1, remaining, ids),
            Self::Scroll { height, child } => {
                return *height > 0 && child.validate(depth + 1, remaining, ids);
            }
            Self::Input {
                text,
                value,
                max_length,
                ..
            } => {
                if !(1..=4096).contains(max_length)
                    || value.chars().count() > usize::from(*max_length)
                    || value.chars().any(char::is_control)
                {
                    return false;
                }
                text
            }
            Self::Toggle {
                text,
                on_text,
                off_text,
                ..
            } => {
                if [on_text, off_text]
                    .into_iter()
                    .flatten()
                    .any(|label| label.len() > 16 || label.chars().any(char::is_control))
                {
                    return false;
                }
                text
            }
            Self::Choice {
                text,
                value,
                options,
                ..
            } => {
                let mut values = BTreeSet::new();
                if options.is_empty()
                    || options.len() > 256
                    || !options.iter().all(|option| {
                        !option.value.trim().is_empty()
                            && option.value.len() <= 64
                            && option.text.len() <= 256
                            && values.insert(&option.value)
                    })
                    || !options.iter().any(|option| option.value == *value)
                {
                    return false;
                }
                text
            }
            Self::Flex {
                children, weights, ..
            } => {
                return !children.is_empty()
                    && (weights.is_empty()
                        || (weights.len() == children.len() && !weights.contains(&0)))
                    && children
                        .iter()
                        .all(|child| child.validate(depth + 1, remaining, ids));
            }
            Self::Grid {
                columns, children, ..
            } => {
                return (1..=children.len()).contains(&usize::from(*columns))
                    && children
                        .iter()
                        .all(|child| child.validate(depth + 1, remaining, ids));
            }
            Self::Label { size, text } if (8..=96).contains(size) => text,
            Self::Button { text, .. } => text,
            Self::Slider {
                text, value, step, ..
            } if *value <= 100 && (1..=100).contains(step) => text,
            _ => return false,
        };
        text.len() <= 256
            && self.id().is_none_or(|id| {
                !id.trim().is_empty() && id.len() <= 64 && ids.insert(id.to_owned())
            })
    }

    fn leaf_count(&self) -> usize {
        match self {
            Self::Panel { child, .. } | Self::Scroll { child, .. } => child.leaf_count(),
            Self::Flex {
                children, weights, ..
            } => {
                if children.is_empty()
                    || (!weights.is_empty()
                        && (weights.len() != children.len() || weights.contains(&0)))
                {
                    0
                } else {
                    children.iter().map(Self::leaf_count).sum()
                }
            }
            Self::Grid { children, .. } => children.iter().map(Self::leaf_count).sum(),
            _ => 1,
        }
    }

    fn has_scroll(&self) -> bool {
        match self {
            Self::Scroll { .. } => true,
            Self::Panel { child, .. } => child.has_scroll(),
            Self::Flex { children, .. } | Self::Grid { children, .. } => {
                children.iter().any(Self::has_scroll)
            }
            _ => false,
        }
    }

    fn visit<'a, V: LayoutVisitor<'a>>(
        &'a self,
        bounds: Bounds,
        style: Placement,
        offsets: &BTreeMap<usize, u32>,
        next_scroll: &mut usize,
        visitor: &mut V,
    ) {
        if visitor.is_done() {
            return;
        }
        let Placement {
            scale,
            theme,
            enabled,
            clip,
        } = style;
        match self {
            Self::Panel {
                theme,
                disabled,
                child,
            } => {
                child.visit(
                    bounds,
                    Placement {
                        theme: *theme,
                        enabled: enabled && !disabled,
                        ..style
                    },
                    offsets,
                    next_scroll,
                    visitor,
                );
            }
            Self::Scroll { height, child } => {
                let index = *next_scroll;
                *next_scroll += 1;
                let content_height = (*height as f32 * scale).max(bounds.h);
                let max = if scale > 0. {
                    (content_height - bounds.h) / scale
                } else {
                    0.
                };
                let offset = (*offsets.get(&index).unwrap_or(&0) as f32).min(max);
                let clip = clip.intersect(bounds);
                visitor.on_scroll_enter(
                    index,
                    ScrollRegion {
                        bounds,
                        clip,
                        max,
                        offset,
                        theme,
                        enabled,
                    },
                );
                child.visit(
                    Bounds {
                        y: bounds.y - offset * scale,
                        h: content_height,
                        w: bounds.w
                            - if max > 0. {
                                (8. * scale).min(bounds.w * 0.2)
                            } else {
                                0.
                            },
                        ..bounds
                    },
                    Placement { clip, ..style },
                    offsets,
                    next_scroll,
                    visitor,
                );
                visitor.on_scroll_exit();
            }
            Self::Flex {
                row,
                gap,
                weights,
                children,
            } => {
                if children.is_empty()
                    || (!weights.is_empty()
                        && (weights.len() != children.len() || weights.contains(&0)))
                {
                    return;
                }
                let extent = if *row { bounds.w } else { bounds.h };
                let gap = spacing(*gap, scale, extent, children.len());
                let space = extent - gap * (children.len() - 1) as f32;
                let total = if weights.is_empty() {
                    children.len() as f32
                } else {
                    weights.iter().map(|v| *v as f32).sum()
                };
                let mut offset = 0.;
                for (i, child) in children.iter().enumerate() {
                    if visitor.is_done() {
                        return;
                    }
                    let length = space * weights.get(i).copied().unwrap_or(1) as f32 / total;
                    let rect = if *row {
                        Bounds {
                            x: bounds.x + offset,
                            w: length,
                            ..bounds
                        }
                    } else {
                        Bounds {
                            y: bounds.y + offset,
                            h: length,
                            ..bounds
                        }
                    };
                    child.visit(rect, style, offsets, next_scroll, visitor);
                    offset += length + gap;
                }
            }
            Self::Grid {
                columns,
                gap,
                children,
            } => {
                let cols = usize::from(*columns).max(1);
                let rows = children.len().div_ceil(cols);
                let gx = spacing(*gap, scale, bounds.w, cols);
                let gy = spacing(*gap, scale, bounds.h, rows);
                let w = (bounds.w + gx) / cols as f32 - gx;
                let h = (bounds.h + gy) / rows as f32 - gy;
                for (i, child) in children.iter().enumerate() {
                    if visitor.is_done() {
                        return;
                    }
                    child.visit(
                        Bounds {
                            x: bounds.x + (i % cols) as f32 * (w + gx),
                            y: bounds.y + (i / cols) as f32 * (h + gy),
                            w,
                            h,
                        },
                        style,
                        offsets,
                        next_scroll,
                        visitor,
                    );
                }
            }
            _ => visitor.on_cell(self, bounds, clip.intersect(bounds), style),
        }
    }
}

fn spacing(gap: u16, scale: f32, extent: f32, count: usize) -> f32 {
    (gap as f32 * scale).min(extent / (2 * count) as f32)
}

#[derive(Debug, Clone, Copy)]
pub struct Bounds {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Bounds {
    pub fn contains(self, x: f32, y: f32) -> bool {
        (self.x..self.x + self.w).contains(&x) && (self.y..self.y + self.h).contains(&y)
    }

    pub fn intersect(self, other: Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        Self {
            x,
            y,
            w: ((self.x + self.w).min(other.x + other.w) - x).max(0.),
            h: ((self.y + self.h).min(other.y + other.h) - y).max(0.),
        }
    }

    pub fn inset(self, padding: f32) -> Self {
        let pad = padding.min(self.w.min(self.h) * 0.2);
        Self {
            x: self.x + pad,
            y: self.y + pad,
            w: self.w - 2. * pad,
            h: self.h - 2. * pad,
        }
    }
}

pub struct Cell<'a> {
    pub theme: Theme,
    pub enabled: bool,
    pub widget: &'a Widget,
    pub bounds: Bounds,
    pub clip: Bounds,
}

/// A scroll viewport and logical position used to paint its reserved gutter.
pub struct ScrollRegion {
    pub bounds: Bounds,
    pub clip: Bounds,
    pub max: f32,
    pub offset: f32,
    pub theme: Theme,
    pub enabled: bool,
}
#[derive(Clone, Copy)]
struct Placement {
    scale: f32,
    theme: Theme,
    enabled: bool,
    clip: Bounds,
}

trait LayoutVisitor<'a> {
    fn is_done(&self) -> bool {
        false
    }
    fn on_scroll_enter(&mut self, _index: usize, _region: ScrollRegion) {}
    fn on_scroll_exit(&mut self) {}
    fn on_cell(&mut self, widget: &'a Widget, bounds: Bounds, clip: Bounds, style: Placement);
}

#[derive(Clone, Copy)]
struct PanelFrame {
    panel: Bounds,
    scale: f32,
}

fn spec_theme(spec: &MenuSpec) -> Theme {
    match spec.root {
        Widget::Panel { theme, .. } => theme,
        _ => Theme::Dark,
    }
}

fn panel_frame(
    spec: &MenuSpec,
    dpi_milli: u16,
    insets: [u32; 4],
    width: u32,
    height: u32,
) -> Result<PanelFrame, Bounds> {
    let [left, top, right, bottom] = insets.map(|n| n as f32);
    let left = left.min(width as f32);
    let top = top.min(height as f32);
    let width = (width as f32 - left - right).max(0.);
    let height = (height as f32 - top - bottom).max(0.);
    if width == 0. || height == 0. {
        return Err(Bounds {
            x: left,
            y: top,
            w: 0.,
            h: 0.,
        });
    }
    let dpi = dpi_milli as f32 / 1000.;
    let scale = dpi
        .min(height / (spec.height as f32 + 32.))
        .min(width / 320.);
    let w = (spec.width as f32 * scale).min(width - 32. * scale);
    let h = spec.height as f32 * scale;
    let panel = Bounds {
        x: left + (width - w) * 0.5,
        y: top + (height - h) * 0.5,
        w,
        h,
    };
    Ok(PanelFrame { panel, scale })
}

fn visit_root<'a, V: LayoutVisitor<'a>>(
    spec: &'a MenuSpec,
    frame: PanelFrame,
    offsets: &BTreeMap<usize, u32>,
    visitor: &mut V,
) {
    let mut next_scroll = 0;
    spec.root.visit(
        frame.panel.inset(24. * frame.scale),
        Placement {
            scale: frame.scale,
            theme: spec_theme(spec),
            enabled: true,
            clip: frame.panel,
        },
        offsets,
        &mut next_scroll,
        visitor,
    );
}

#[derive(Clone, Copy)]
struct ScrollAncestor {
    index: usize,
    bounds: Bounds,
    max: f32,
}

const EMPTY_SCROLL: ScrollAncestor = ScrollAncestor {
    index: 0,
    bounds: Bounds {
        x: 0.,
        y: 0.,
        w: 0.,
        h: 0.,
    },
    max: 0.,
};

struct ScrollStack {
    inline: [ScrollAncestor; 16],
    len: usize,
    overflow: Vec<ScrollAncestor>,
}

impl ScrollStack {
    fn new() -> Self {
        Self {
            inline: [EMPTY_SCROLL; 16],
            len: 0,
            overflow: Vec::new(),
        }
    }

    fn push(&mut self, item: ScrollAncestor) {
        if self.len < self.inline.len() {
            self.inline[self.len] = item;
        } else {
            self.overflow.push(item);
        }
        self.len += 1;
    }

    fn pop(&mut self) {
        if self.len > self.inline.len() {
            self.overflow.pop();
        }
        self.len = self.len.saturating_sub(1);
    }

    fn len(&self) -> usize {
        self.len
    }

    fn last(&self) -> Option<ScrollAncestor> {
        self.len.checked_sub(1).map(|i| self.get(i))
    }

    fn get(&self, index: usize) -> ScrollAncestor {
        if index < self.inline.len() {
            self.inline[index]
        } else {
            self.overflow[index - self.inline.len()]
        }
    }

    fn snapshot(&self) -> Self {
        Self {
            inline: self.inline,
            len: self.len,
            overflow: self.overflow.clone(),
        }
    }
}

struct BuildLayoutVisitor<'a> {
    cells: Vec<Cell<'a>>,
    scrolls: Vec<ScrollRegion>,
}

impl<'a> LayoutVisitor<'a> for BuildLayoutVisitor<'a> {
    fn on_scroll_enter(&mut self, _index: usize, region: ScrollRegion) {
        self.scrolls.push(region);
    }

    fn on_cell(&mut self, widget: &'a Widget, bounds: Bounds, clip: Bounds, style: Placement) {
        self.cells.push(Cell {
            widget,
            bounds,
            clip,
            theme: style.theme,
            enabled: style.enabled,
        });
    }
}

struct WheelVisitor<'a> {
    x: f32,
    y: f32,
    wheel: f32,
    offsets: &'a BTreeMap<usize, u32>,
    target: Option<(usize, u32)>,
}

fn scroll_movement_base(stored: u32, max: f32) -> f32 {
    // A rounded fractional maximum is valid stored state. Only stale offsets
    // beyond that range need to start from the clamped visible position.
    if stored > max.round() as u32 {
        max
    } else {
        stored as f32
    }
}

impl<'a> LayoutVisitor<'a> for WheelVisitor<'_> {
    fn on_scroll_enter(&mut self, index: usize, region: ScrollRegion) {
        if !region.enabled || !region.clip.contains(self.x, self.y) {
            return;
        }
        let old = *self.offsets.get(&index).unwrap_or(&0);
        let next = (scroll_movement_base(old, region.max) - self.wheel * 40.)
            .clamp(0., region.max)
            .round() as u32;
        if old != next {
            self.target = Some((index, next));
        }
    }

    fn on_cell(&mut self, _: &'a Widget, _: Bounds, _: Bounds, _: Placement) {}
}

#[derive(Clone, Copy)]
struct ControlRef<'a> {
    id: &'a str,
    widget: &'a Widget,
    bounds: Bounds,
    inner_scroll: Option<ScrollAncestor>,
    nested_scroll: bool,
}

#[derive(Clone, Copy)]
enum ScanStop {
    FirstOnly,
    ActiveOnly,
    HitOnly,
    NavForward,
    NavBackward,
    Full,
}

struct ControlScanVisitor<'a, 'f> {
    focus: Option<&'f str>,
    hit_point: Option<(f32, f32)>,
    stop: ScanStop,
    scrolls: ScrollStack,
    first: Option<ControlRef<'a>>,
    second: Option<ControlRef<'a>>,
    last: Option<ControlRef<'a>>,
    active: Option<ControlRef<'a>>,
    prev_before_active: Option<ControlRef<'a>>,
    next_after_active: Option<ControlRef<'a>>,
    hit: Option<ControlRef<'a>>,
}

impl<'a, 'f> ControlScanVisitor<'a, 'f> {
    fn new(focus: Option<&'f str>, hit_point: Option<(f32, f32)>, stop: ScanStop) -> Self {
        Self {
            focus,
            hit_point,
            stop,
            scrolls: ScrollStack::new(),
            first: None,
            second: None,
            last: None,
            active: None,
            prev_before_active: None,
            next_after_active: None,
            hit: None,
        }
    }
}

impl<'a> LayoutVisitor<'a> for ControlScanVisitor<'a, '_> {
    fn is_done(&self) -> bool {
        match self.stop {
            ScanStop::FirstOnly => self.first.is_some(),
            ScanStop::ActiveOnly => self.active.is_some(),
            ScanStop::HitOnly => self.hit.is_some(),
            ScanStop::NavForward => self.active.is_some() && self.next_after_active.is_some(),
            ScanStop::NavBackward => self.active.is_some() && self.prev_before_active.is_some(),
            ScanStop::Full => false,
        }
    }

    fn on_scroll_enter(&mut self, index: usize, region: ScrollRegion) {
        self.scrolls.push(ScrollAncestor {
            index,
            bounds: region.bounds,
            max: region.max,
        });
    }

    fn on_scroll_exit(&mut self) {
        self.scrolls.pop();
    }

    fn on_cell(&mut self, widget: &'a Widget, bounds: Bounds, clip: Bounds, style: Placement) {
        if !style.enabled || bounds.w <= 0. || bounds.h <= 0. {
            return;
        }
        let Some(id) = widget.id() else {
            return;
        };
        let ctrl = ControlRef {
            id,
            widget,
            bounds,
            inner_scroll: self.scrolls.last(),
            nested_scroll: self.scrolls.len() > 1,
        };
        if self.first.is_none() {
            self.first = Some(ctrl);
        } else if self.second.is_none() {
            self.second = Some(ctrl);
        }
        if self.active.is_none() {
            if self.focus == Some(id) {
                self.active = Some(ctrl);
            } else {
                self.prev_before_active = Some(ctrl);
            }
        } else if self.next_after_active.is_none() {
            self.next_after_active = Some(ctrl);
        }
        self.last = Some(ctrl);
        if let Some((hx, hy)) = self.hit_point
            && self.hit.is_none()
            && clip.contains(hx, hy)
        {
            self.hit = Some(ctrl);
        }
    }
}

struct RevealVisitor<'a> {
    target_id: &'a str,
    scrolls: ScrollStack,
    found: Option<(Bounds, ScrollStack)>,
}

impl<'a> LayoutVisitor<'a> for RevealVisitor<'a> {
    fn is_done(&self) -> bool {
        self.found.is_some()
    }

    fn on_scroll_enter(&mut self, index: usize, region: ScrollRegion) {
        self.scrolls.push(ScrollAncestor {
            index,
            bounds: region.bounds,
            max: region.max,
        });
    }

    fn on_scroll_exit(&mut self) {
        self.scrolls.pop();
    }

    fn on_cell(&mut self, widget: &'a Widget, bounds: Bounds, _: Bounds, _: Placement) {
        if self.found.is_none() && widget.id() == Some(self.target_id) {
            self.found = Some((bounds, self.scrolls.snapshot()));
        }
    }
}

fn assign_string(slot: &mut Option<String>, value: &str) {
    match slot {
        Some(existing) => {
            existing.clear();
            existing.push_str(value);
        }
        None => *slot = Some(value.to_owned()),
    }
}

fn upsert_str_key<V>(map: &mut BTreeMap<String, V>, key: &str, value: V) {
    if let Some(slot) = map.get_mut(key) {
        *slot = value;
    } else {
        map.insert(key.to_owned(), value);
    }
}

fn caret_for(carets: &BTreeMap<String, usize>, id: &str, value: &str) -> usize {
    let mut index = carets
        .get(id)
        .copied()
        .unwrap_or(value.len())
        .min(value.len());
    while !value.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn choice_index_for(
    values: &BTreeMap<String, u8>,
    id: &str,
    initial: &str,
    options: &[ChoiceOption],
) -> usize {
    let initial = options.iter().position(|o| o.value == initial).unwrap_or(0);
    let raw = values.get(id).copied().unwrap_or(initial as u8);
    usize::from(raw).min(options.len().saturating_sub(1))
}

fn apply_scroll_reveal(
    scroll_offsets: &mut BTreeMap<usize, u32>,
    scale: f32,
    cell_bounds: Bounds,
    region: ScrollAncestor,
) -> bool {
    let delta = if cell_bounds.y < region.bounds.y {
        cell_bounds.y - region.bounds.y
    } else {
        (cell_bounds.y + cell_bounds.h - region.bounds.y - region.bounds.h).max(0.)
    };
    let old = *scroll_offsets.get(&region.index).unwrap_or(&0);
    let offset = (scroll_movement_base(old, region.max) + delta / scale)
        .clamp(0., region.max)
        .round() as u32;
    scroll_offsets.insert(region.index, offset);
    offset != old
}

fn reveal_focus_for(
    spec: &MenuSpec,
    frame: PanelFrame,
    focus: Option<&str>,
    scroll_offsets: &mut BTreeMap<usize, u32>,
) {
    let Some(target_id) = focus else {
        return;
    };
    let mut visitor = RevealVisitor {
        target_id,
        scrolls: ScrollStack::new(),
        found: None,
    };
    visit_root(spec, frame, scroll_offsets, &mut visitor);
    let Some((mut cell_bounds, mut ancestors)) = visitor.found else {
        return;
    };
    let depth = ancestors.len();
    if depth == 0 {
        return;
    }
    let mut changed = apply_scroll_reveal(
        scroll_offsets,
        frame.scale,
        cell_bounds,
        ancestors.get(depth - 1),
    );
    for level in (0..depth - 1).rev() {
        if changed {
            let mut next = RevealVisitor {
                target_id,
                scrolls: ScrollStack::new(),
                found: None,
            };
            visit_root(spec, frame, scroll_offsets, &mut next);
            let Some(updated) = next.found else {
                break;
            };
            cell_bounds = updated.0;
            ancestors = updated.1;
        }
        changed = apply_scroll_reveal(
            scroll_offsets,
            frame.scale,
            cell_bounds,
            ancestors.get(level),
        );
    }
}

fn reveal_control(
    spec: &MenuSpec,
    frame: PanelFrame,
    ctrl: ControlRef<'_>,
    scroll_offsets: &mut BTreeMap<usize, u32>,
) {
    let Some(inner) = ctrl.inner_scroll else {
        return;
    };
    if !ctrl.nested_scroll {
        apply_scroll_reveal(scroll_offsets, frame.scale, ctrl.bounds, inner);
    } else {
        reveal_focus_for(spec, frame, Some(ctrl.id), scroll_offsets);
    }
}

fn apply_text_deletes(buf: &mut String, caret: &mut usize, backspace: bool, delete: bool) {
    if backspace && *caret > 0 {
        let previous = buf[..*caret].char_indices().next_back().unwrap().0;
        buf.replace_range(previous..*caret, "");
        *caret = previous;
    }
    if delete && *caret < buf.len() {
        let end = *caret + buf[*caret..].chars().next().unwrap().len_utf8();
        buf.replace_range(*caret..end, "");
    }
}

/// Returns the non-control prefix slice if the first `available` chars are all non-control,
/// otherwise `None` indicating filtered collection is needed.
fn clean_insert_prefix(text: &str, available: usize) -> Option<&str> {
    if available == 0 || text.is_empty() {
        return Some("");
    }
    for (count, (idx, ch)) in text.char_indices().enumerate() {
        if count == available {
            return Some(&text[..idx]);
        }
        if ch.is_control() {
            return None;
        }
    }
    Some(text)
}

fn insert_bounded_text(buf: &mut String, caret: &mut usize, text_in: &str, available: usize) {
    if available == 0 || text_in.is_empty() {
        return;
    }
    if let Some(prefix) = clean_insert_prefix(text_in, available) {
        buf.insert_str(*caret, prefix);
        *caret += prefix.len();
    } else {
        let inserted: String = text_in
            .chars()
            .filter(|c| !c.is_control())
            .take(available)
            .collect();
        buf.insert_str(*caret, &inserted);
        *caret += inserted.len();
    }
}

pub struct Layout<'a> {
    pub panel: Bounds,
    pub scale: f32,
    pub cells: Vec<Cell<'a>>,
    pub scrolls: Vec<ScrollRegion>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Action {
    Press { id: String },
    Change { id: String, value: u8 },
    Toggle { id: String, value: bool },
    Select { id: String, value: String },
    Edit { id: String, value: String },
    Submit { id: String, value: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Menu {
    spec: MenuSpec,
    pub focus: Option<String>,
    drag: Option<String>,
    values: BTreeMap<String, u8>,
    dpi_milli: u16,
    #[serde(default)]
    insets: [u32; 4],
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    text_values: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    carets: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    scroll_offsets: BTreeMap<usize, u32>,
}

impl Menu {
    pub fn new(spec: MenuSpec) -> Option<Self> {
        let mut budget = 256;
        if spec.width == 0
            || spec.height == 0
            || !spec.root.validate(0, &mut budget, &mut BTreeSet::new())
        {
            return None;
        }
        let mut menu = Self {
            spec,
            focus: None,
            drag: None,
            values: BTreeMap::new(),
            dpi_milli: 1000,
            insets: [0; 4],
            text_values: BTreeMap::new(),
            carets: BTreeMap::new(),
            scroll_offsets: BTreeMap::new(),
        };
        if let Ok(frame) = panel_frame(&menu.spec, menu.dpi_milli, menu.insets, 800, 600) {
            let mut scan = ControlScanVisitor::new(None, None, ScanStop::FirstOnly);
            visit_root(&menu.spec, frame, &menu.scroll_offsets, &mut scan);
            if let Some(ctrl) = scan.first {
                menu.focus = Some(ctrl.id.to_owned());
                reveal_control(&menu.spec, frame, ctrl, &mut menu.scroll_offsets);
            }
        }
        Some(menu)
    }

    pub fn paused(&self) -> bool {
        self.spec.pause
    }

    pub fn layout(&self, width: u32, height: u32) -> Layout<'_> {
        let frame = match panel_frame(&self.spec, self.dpi_milli, self.insets, width, height) {
            Ok(frame) => frame,
            Err(panel) => {
                return Layout {
                    panel,
                    scale: 0.,
                    cells: Vec::new(),
                    scrolls: Vec::new(),
                };
            }
        };
        let mut visitor = BuildLayoutVisitor {
            cells: Vec::with_capacity(self.spec.root.leaf_count()),
            scrolls: Vec::new(),
        };
        visit_root(&self.spec, frame, &self.scroll_offsets, &mut visitor);
        Layout {
            panel: frame.panel,
            scale: frame.scale,
            cells: visitor.cells,
            scrolls: visitor.scrolls,
        }
    }

    pub fn theme(&self) -> Theme {
        spec_theme(&self.spec)
    }

    /// True only while an enabled text field owns focus.
    pub fn accepts_text(&self) -> bool {
        let Some(focus) = self.focus.as_deref() else {
            return false;
        };
        fn accepts(widget: &Widget, focus: &str) -> bool {
            match widget {
                Widget::Panel {
                    disabled, child, ..
                } => !disabled && accepts(child, focus),
                Widget::Scroll { child, .. } => accepts(child, focus),
                Widget::Flex { children, .. } | Widget::Grid { children, .. } => {
                    children.iter().any(|child| accepts(child, focus))
                }
                Widget::Input { id, .. } => id == focus,
                _ => false,
            }
        }
        accepts(&self.spec.root, focus)
    }

    pub fn text_value<'a>(&'a self, id: &str, initial: &'a str) -> &'a str {
        self.text_values
            .get(id)
            .map(String::as_str)
            .unwrap_or(initial)
    }

    pub fn caret(&self, id: &str, value: &str) -> usize {
        caret_for(&self.carets, id, value)
    }

    pub fn checked(&self, id: &str, initial: bool) -> bool {
        self.value(id, u8::from(initial)) != 0
    }

    pub fn choice_index(&self, id: &str, initial: &str, options: &[ChoiceOption]) -> usize {
        choice_index_for(&self.values, id, initial, options)
    }

    pub fn value(&self, id: &str, initial: u8) -> u8 {
        self.values.get(id).copied().unwrap_or(initial)
    }

    /// Apply the current display scale without consuming an opening click or key.
    pub fn sync_scale(&mut self, input: &InputState) {
        let axes = input.axes();
        if axes.is_empty() {
            self.insets = [0; 4];
            self.dpi_milli = 1000;
            return;
        }
        let dpi = axes
            .get("uiScale")
            .copied()
            .filter(|value| value.is_finite() && *value > 0.)
            .unwrap_or(1.);
        self.insets = ["uiInsetLeft", "uiInsetTop", "uiInsetRight", "uiInsetBottom"]
            .map(|name| axes.get(name).copied().unwrap_or_default().round() as u32);
        self.dpi_milli = (dpi.clamp(0.5, 8.) * 1000.).round() as u16;
    }

    pub fn update(&mut self, input: &InputState) -> Option<Action> {
        self.sync_scale(input);
        let keys_down = input.keys_down();
        let mut mouse_left_down = false;
        let mut shift_down = false;
        let mut click = false;
        let mut tab = false;
        let mut down = false;
        let mut up = false;
        let mut left = false;
        let mut right = false;
        let mut enter = false;
        let mut space = false;
        let mut home = false;
        let mut end = false;
        let mut backspace = false;
        let mut delete = false;
        for k in keys_down {
            match k.as_str() {
                "MouseLeft" => {
                    mouse_left_down = true;
                    if input.was_key_pressed("MouseLeft") {
                        click = true;
                    }
                }
                "Shift" | "ShiftLeft" | "ShiftRight" => shift_down = true,
                "Tab" => tab |= input.was_key_pressed("Tab"),
                "ArrowDown" | "GamepadDPadDown" => down |= input.was_key_pressed(k),
                "ArrowUp" | "GamepadDPadUp" => up |= input.was_key_pressed(k),
                "ArrowLeft" | "GamepadDPadLeft" => left |= input.was_key_pressed(k),
                "ArrowRight" | "GamepadDPadRight" => right |= input.was_key_pressed(k),
                "Enter" | "GamepadSouth" => enter |= input.was_key_pressed(k),
                "Space" => space |= input.was_key_pressed("Space"),
                "Home" => home |= input.was_key_pressed("Home"),
                "End" => end |= input.was_key_pressed("End"),
                "Backspace" => backspace |= input.was_key_pressed("Backspace"),
                "Delete" => delete |= input.was_key_pressed("Delete"),
                _ => {}
            }
        }
        if !mouse_left_down {
            self.drag = None;
        }
        let wheel = input.scroll_delta()[1];
        let has_wheel = wheel.is_finite() && wheel != 0.;
        let text_in = input.text_input();
        let has_text = !text_in.is_empty();
        let navigate = tab || down || up;
        let has_control_input = self.drag.is_some()
            || click
            || navigate
            || left
            || right
            || enter
            || space
            || home
            || end
            || backspace
            || delete
            || has_text;
        if !has_wheel && !has_control_input {
            return None;
        }

        let axes = input.axes();
        let axis = |name: &str, default: f32| {
            axes.get(name)
                .copied()
                .filter(|v| v.is_finite() && *v > 0.)
                .unwrap_or(default)
        };
        let (w, h) = if axes.is_empty() {
            (800, 600)
        } else {
            (axis("uiWidth", 800.) as u32, axis("uiHeight", 600.) as u32)
        };
        let Ok(frame) = panel_frame(&self.spec, self.dpi_milli, self.insets, w, h) else {
            return None;
        };
        let [mx, my] = input.mouse_position();
        let x = mx * w as f32;
        let y = my * h as f32;

        if has_wheel && self.spec.root.has_scroll() {
            let mut wheel_visitor = WheelVisitor {
                x,
                y,
                wheel,
                offsets: &self.scroll_offsets,
                target: None,
            };
            visit_root(&self.spec, frame, &self.scroll_offsets, &mut wheel_visitor);
            if let Some((index, offset)) = wheel_visitor.target {
                self.scroll_offsets.insert(index, offset);
            }
        }
        if !has_control_input {
            return None;
        }

        let backwards = navigate && (up || (tab && shift_down));
        let stop = if !navigate && !click {
            ScanStop::ActiveOnly
        } else if !navigate && click && !has_text {
            ScanStop::HitOnly
        } else if navigate && !click {
            if backwards {
                ScanStop::NavBackward
            } else {
                ScanStop::NavForward
            }
        } else {
            ScanStop::Full
        };
        let mut scan =
            ControlScanVisitor::new(self.focus.as_deref(), click.then_some((x, y)), stop);
        visit_root(&self.spec, frame, &self.scroll_offsets, &mut scan);
        let first = scan.first?;
        let active_matched = scan.active.is_some();
        let active = scan.active.unwrap_or(first);

        // A commit belongs to the field that had focus at the start of the tick.
        // Focus may still move, but only one menu action can be delivered.
        let has_text = has_text && active_matched && matches!(active.widget, Widget::Input { .. });
        let committing = has_text;
        let next_ctrl = if navigate {
            Some(if backwards {
                if active_matched {
                    scan.prev_before_active.or(scan.last).unwrap_or(first)
                } else {
                    scan.last.unwrap_or(first)
                }
            } else if active_matched {
                scan.next_after_active.unwrap_or(first)
            } else {
                scan.second.unwrap_or(first)
            })
        } else if click && committing {
            scan.hit
        } else {
            None
        };
        if navigate && !committing {
            let next = next_ctrl.unwrap();
            assign_string(&mut self.focus, next.id);
            reveal_control(&self.spec, frame, next, &mut self.scroll_offsets);
            self.drag = None;
            return None;
        }
        let click = click && !committing;
        let target = if click { scan.hit? } else { active };
        let id = target.id;
        let is_slider = matches!(target.widget, Widget::Slider { .. });
        if let Some(next) = next_ctrl {
            assign_string(&mut self.focus, next.id);
            self.drag = None;
            if navigate {
                reveal_control(&self.spec, frame, next, &mut self.scroll_offsets);
            }
        } else if click {
            assign_string(&mut self.focus, id);
            if is_slider {
                assign_string(&mut self.drag, id);
            } else {
                self.drag = None;
            }
        }
        let activate = click || enter || space;
        let adjust = left || right;
        match target.widget {
            Widget::Input {
                value: initial,
                max_length,
                ..
            } => {
                let current = self
                    .text_values
                    .get(id)
                    .map(String::as_str)
                    .unwrap_or(initial);
                let mut caret = caret_for(&self.carets, id, current);
                if click || end {
                    caret = current.len();
                }
                if home {
                    caret = 0;
                }
                if left && caret > 0 {
                    caret = current[..caret]
                        .char_indices()
                        .next_back()
                        .map(|(i, _)| i)
                        .unwrap_or(0);
                }
                if right && caret < current.len() {
                    caret += current[caret..].chars().next().unwrap().len_utf8();
                }
                let do_del = (backspace && caret > 0) || (delete && caret < current.len());
                let available_without_del = if has_text && !do_del {
                    usize::from(*max_length).saturating_sub(current.chars().count())
                } else {
                    0
                };
                let can_insert = has_text
                    && (do_del || available_without_del > 0)
                    && text_in.chars().any(|c| !c.is_control());
                if !do_del && !can_insert {
                    upsert_str_key(&mut self.carets, id, caret);
                    return enter.then(|| Action::Submit {
                        id: id.to_owned(),
                        value: current.to_owned(),
                    });
                }
                if !(do_del && can_insert) {
                    // Pure delete or pure bounded insert always modifies the buffer.
                    let buf = match self.text_values.get_mut(id) {
                        Some(buf) => buf,
                        None => self
                            .text_values
                            .entry(id.to_owned())
                            .or_insert_with(|| initial.to_owned()),
                    };
                    apply_text_deletes(buf, &mut caret, backspace, delete);
                    if can_insert {
                        insert_bounded_text(buf, &mut caret, text_in, available_without_del);
                    }
                    upsert_str_key(&mut self.carets, id, caret);
                    return Some(Action::Edit {
                        id: id.to_owned(),
                        value: buf.clone(),
                    });
                }
                // Simultaneous delete and insert: check net change before mutating stored text.
                let mut value = current.to_owned();
                apply_text_deletes(&mut value, &mut caret, backspace, delete);
                let available = usize::from(*max_length).saturating_sub(value.chars().count());
                insert_bounded_text(&mut value, &mut caret, text_in, available);
                let changed = value != current;
                upsert_str_key(&mut self.carets, id, caret);
                if changed {
                    upsert_str_key(&mut self.text_values, id, value.clone());
                    return Some(Action::Edit {
                        id: id.to_owned(),
                        value,
                    });
                }
                enter.then(|| Action::Submit {
                    id: id.to_owned(),
                    value,
                })
            }
            Widget::Toggle { value, .. } if activate || adjust => {
                let old = self.values.get(id).copied().unwrap_or(u8::from(*value)) != 0;
                let next = if left {
                    false
                } else if right {
                    true
                } else {
                    !old
                };
                if next == old {
                    return None;
                }
                upsert_str_key(&mut self.values, id, u8::from(next));
                Some(Action::Toggle {
                    id: id.to_owned(),
                    value: next,
                })
            }
            Widget::Choice { value, options, .. } if activate || adjust => {
                let old = choice_index_for(&self.values, id, value, options);
                let next = if left {
                    (old + options.len() - 1) % options.len()
                } else {
                    (old + 1) % options.len()
                };
                if next == old {
                    return None;
                }
                let selected = options[next].value.clone();
                upsert_str_key(&mut self.values, id, next as u8);
                Some(Action::Select {
                    id: id.to_owned(),
                    value: selected,
                })
            }
            Widget::Slider { value, step, .. } => {
                let old = self.values.get(id).copied().unwrap_or(*value);
                let next = if self.drag.as_deref() == Some(id) {
                    let bounds = target.bounds.inset(16. * frame.scale);
                    let frac = ((x - bounds.x) / bounds.w).clamp(0., 1.);
                    (frac * 100.).round() as u8
                } else if left {
                    old.saturating_sub(*step)
                } else if right {
                    old.saturating_add(*step).min(100)
                } else {
                    return None;
                };
                if next == old {
                    return None;
                }
                upsert_str_key(&mut self.values, id, next);
                Some(Action::Change {
                    id: id.to_owned(),
                    value: next,
                })
            }
            Widget::Button { .. } if activate => Some(Action::Press { id: id.to_owned() }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn make(root: Value) -> Option<Menu> {
        let spec = serde_json::from_value(json!({"width":400,"height":280,"root":root})).ok()?;
        Menu::new(spec)
    }

    fn example() -> Menu {
        make(json!({"kind":"flex","weights":[1,2],"children":[
            {"kind":"slider","id":"vol","text":"Sound","value":95,"step":10},
            {"kind":"grid","columns":2,"children":[
                {"kind":"button","id":"start","text":"Start"},
                {"kind":"button","id":"exit","text":"Exit"},
                {"kind":"label","text":"v1"}
            ]}
        ]}))
        .unwrap()
    }

    fn field(value: &str, max: u16) -> Menu {
        make(json!({"kind":"input","id":"name","text":"Name","value":value,"maxLength":max}))
            .unwrap()
    }

    #[test]
    fn unicode_input_edits_at_boundaries_and_bounds_committed_text() {
        let mut menu = field("aé🦀", 4);
        let mut input = InputState::new();
        assert!(menu.accepts_text());
        key(&mut menu, &mut input, &["ArrowLeft"]);
        assert_eq!(menu.caret("name", "aé🦀"), 3);
        assert_eq!(
            key(&mut menu, &mut input, &["Backspace"]),
            Some(Action::Edit {
                id: "name".into(),
                value: "a🦀".into()
            })
        );
        input.advance(BTreeSet::new(), BTreeMap::new());
        input.set_text_input("界\nßz");
        assert_eq!(
            menu.update(&input),
            Some(Action::Edit {
                id: "name".into(),
                value: "a界ß🦀".into()
            })
        );
        assert_eq!(
            key(&mut menu, &mut input, &["Delete"]),
            Some(Action::Edit {
                id: "name".into(),
                value: "a界ß".into()
            })
        );
        key(&mut menu, &mut input, &["Home"]);
        assert_eq!(menu.caret("name", menu.text_value("name", "")), 0);
        key(&mut menu, &mut input, &["End"]);
        assert_eq!(
            key(&mut menu, &mut input, &["Enter"]),
            Some(Action::Submit {
                id: "name".into(),
                value: "a界ß".into()
            })
        );
        assert_eq!(key(&mut menu, &mut input, &["Enter"]), None);
        let restored: Menu = serde_json::from_value(serde_json::to_value(&menu).unwrap()).unwrap();
        assert_eq!(menu, restored);
    }

    #[test]
    fn text_space_is_committed_text_and_disabled_fields_never_accept_it() {
        let mut menu = field("", 2);
        let mut input = InputState::new();
        assert_eq!(key(&mut menu, &mut input, &["Space"]), None);
        input.set_text_input(" ");
        assert_eq!(
            menu.update(&input),
            Some(Action::Edit {
                id: "name".into(),
                value: " ".into()
            })
        );
        let mut disabled = make(json!({"kind":"panel","disabled":true,"child":{
            "kind":"input","id":"name","text":"Name","value":""}}))
        .unwrap();
        disabled.focus = Some("name".into());
        assert!(!disabled.accepts_text());
        assert_eq!(disabled.update(&input), None);
        assert_eq!(disabled.text_value("name", ""), "");
    }

    #[test]
    fn same_tick_text_stays_with_the_field_that_owned_focus() {
        for key in ["Tab", "GamepadDPadDown", "MouseLeft"] {
            let mut menu = make(json!({"kind":"flex","children":[
                {"kind":"input","id":"first","text":"First","value":"Ren"},
                {"kind":"input","id":"second","text":"Second","value":""}
            ]}))
            .unwrap();
            let mut input = InputState::new();
            let target = menu.layout(800, 600).cells[1].bounds;
            input.advance_full(
                BTreeSet::from([key.into()]),
                BTreeMap::new(),
                [(target.x + 10.) / 800., (target.y + 10.) / 600.],
                [0.; 2],
            );
            input.set_text_input("ée");
            assert_eq!(
                menu.update(&input),
                Some(Action::Edit {
                    id: "first".into(),
                    value: "Renée".into(),
                }),
                "{key}"
            );
            assert_eq!(menu.focus.as_deref(), Some("second"));
            assert_eq!(menu.text_value("second", ""), "");
        }
    }

    #[test]
    fn committed_text_requires_valid_focus_before_fallback_navigation() {
        for focus in [None, Some("missing"), Some("disabled")] {
            for key in [None, Some("Tab"), Some("MouseLeft")] {
                let mut menu = make(json!({"kind":"flex","children":[
                    {"kind":"input","id":"first","text":"First","value":""},
                    {"kind":"panel","disabled":true,"child":{
                        "kind":"input","id":"disabled","text":"Disabled","value":""}},
                    {"kind":"input","id":"second","text":"Second","value":""}
                ]}))
                .unwrap();
                menu.focus = focus.map(str::to_owned);
                assert!(!menu.accepts_text());
                let target = menu.layout(800, 600).cells[2].bounds;
                let mut input = InputState::new();
                input.advance_full(
                    key.into_iter().map(str::to_owned).collect(),
                    BTreeMap::new(),
                    [(target.x + 10.) / 800., (target.y + 10.) / 600.],
                    [0.; 2],
                );
                input.set_text_input("x");
                assert_eq!(menu.update(&input), None, "focus={focus:?}, key={key:?}");
                assert!(menu.text_values.is_empty());
                assert_eq!(menu.focus.as_deref(), key.map(|_| "second").or(focus));
                if key.is_some() {
                    assert!(menu.accepts_text());
                    input.advance(BTreeSet::new(), BTreeMap::new());
                    input.set_text_input("y");
                    assert_eq!(
                        menu.update(&input),
                        Some(Action::Edit {
                            id: "second".into(),
                            value: "y".into(),
                        })
                    );
                }
            }
        }
    }

    #[test]
    fn invalid_input_and_scroll_specs_are_rejected() {
        for root in [
            json!({"kind":"input","id":"n","text":"N","value":"a","maxLength":0}),
            json!({"kind":"input","id":"n","text":"N","value":"","maxLength":4097}),
            json!({"kind":"input","id":"n","text":"N","value":"ab","maxLength":1}),
            json!({"kind":"input","id":"n","text":"N","value":"a\nb"}),
            json!({"kind":"scroll","height":0,"child":{"kind":"label","text":"x"}}),
        ] {
            assert!(make(root).is_none());
        }
        assert!(field("é", 1).accepts_text());
    }

    fn scrolling() -> Menu {
        make(
            json!({"kind":"scroll","height":800,"child":{"kind":"flex","gap":0,"children":[
                {"kind":"button","id":"a","text":"A"},
                {"kind":"input","id":"b","text":"B","value":""},
                {"kind":"button","id":"c","text":"C"},
                {"kind":"button","id":"d","text":"D"}
            ]}}),
        )
        .unwrap()
    }

    #[test]
    fn scroll_focus_reveals_keyboard_and_controller_targets_and_wraps() {
        let mut menu = scrolling();
        let mut input = InputState::new();
        assert_eq!(menu.layout(800, 600).cells[3].clip.h, 0.);
        for (keys, id) in [
            (["Tab"], "b"),
            (["GamepadDPadDown"], "c"),
            (["Tab"], "d"),
            (["GamepadDPadDown"], "a"),
        ] {
            key(&mut menu, &mut input, &keys);
            assert_eq!(menu.focus.as_deref(), Some(id));
            let layout = menu.layout(800, 600);
            let cell = layout
                .cells
                .iter()
                .find(|c| c.widget.id() == Some(id))
                .unwrap();
            assert!((cell.clip.h - cell.bounds.h).abs() < 1.);
        }
        assert_eq!(menu.scroll_offsets[&0], 0);
    }

    #[test]
    fn wheel_clips_hits_and_roundtrips_scroll_state() {
        let mut menu = scrolling();
        let mut input = InputState::new();
        let layout = menu.layout(800, 600);
        let b = layout.cells[1].bounds;
        // The second control extends below the viewport; its hidden half is not clickable.
        input.advance_full(
            BTreeSet::from(["MouseLeft".into()]),
            BTreeMap::new(),
            [(b.x + 10.) / 800., (b.y + b.h - 10.) / 600.],
            [0.; 2],
        );
        assert_eq!(menu.update(&input), None);
        assert_eq!(menu.focus.as_deref(), Some("a"));
        input.advance_full(BTreeSet::new(), BTreeMap::new(), [0.5, 0.5], [0., -100.]);
        menu.update(&input);
        let layout = menu.layout(800, 600);
        assert!(layout.cells[0].clip.h == 0.);
        assert!((layout.cells[3].clip.h - layout.cells[3].bounds.h).abs() < 1.);
        let restored: Menu = serde_json::from_value(serde_json::to_value(&menu).unwrap()).unwrap();
        assert_eq!(restored, menu);
    }

    #[test]
    fn wheel_moves_from_visible_offset_after_scroll_viewport_grows() {
        let mut menu = scrolling();
        let mut input = InputState::new();
        input.advance_full(BTreeSet::new(), BTreeMap::new(), [0.5, 0.5], [0., -100.]);
        menu.update(&input);
        let old = menu.scroll_offsets[&0];
        // Grow the menu's logical viewport while retaining its scroll state.
        menu.spec.height = 480;
        let visible = menu.layout(800, 600).scrolls[0].offset;
        assert!(old as f32 > visible + 40.);
        input.advance_full(BTreeSet::new(), BTreeMap::new(), [0.5, 0.5], [0., 1.]);
        menu.update(&input);
        assert_eq!(menu.scroll_offsets[&0], (visible - 40.).round() as u32);
        assert!(menu.layout(800, 600).scrolls[0].offset < visible);
    }

    #[test]
    fn keyboard_reveals_focus_after_scroll_viewport_grows() {
        let mut menu = scrolling();
        let mut input = InputState::new();
        for keys in [["Tab"], ["GamepadDPadDown"], ["Tab"], ["ArrowUp"]] {
            key(&mut menu, &mut input, &keys);
        }
        assert_eq!(menu.focus.as_deref(), Some("c"));
        menu.spec.height = 480;
        assert!(menu.scroll_offsets[&0] as f32 > menu.layout(800, 600).scrolls[0].max);
        key(&mut menu, &mut input, &["Tab", "Shift"]);
        assert_eq!(menu.focus.as_deref(), Some("b"));
        let layout = menu.layout(800, 600);
        let cell = &layout.cells[1];
        assert!((cell.clip.h - cell.bounds.h).abs() < 1.);
        assert_eq!(menu.scroll_offsets[&0], 200);
    }

    #[test]
    fn fractional_scroll_max_preserves_valid_rounding_and_clamps_stale_state() {
        let bounds = Bounds {
            x: 0.,
            y: 0.,
            w: 100.,
            h: 100.,
        };
        for (stored, expected) in [(10, 10), (11, 11), (30, 10)] {
            let mut offsets = BTreeMap::from([(0, stored)]);
            let mut wheel = WheelVisitor {
                x: 50.,
                y: 50.,
                wheel: 0.0125,
                offsets: &offsets,
                target: None,
            };
            wheel.on_scroll_enter(
                0,
                ScrollRegion {
                    bounds,
                    clip: bounds,
                    max: 10.6,
                    offset: (stored as f32).min(10.6),
                    theme: Theme::default(),
                    enabled: true,
                },
            );
            assert_eq!(
                wheel.target.map(|(_, offset)| offset).unwrap_or(stored),
                expected
            );
            apply_scroll_reveal(
                &mut offsets,
                1.,
                Bounds { y: -0.5, ..bounds },
                ScrollAncestor {
                    index: 0,
                    bounds,
                    max: 10.6,
                },
            );
            assert_eq!(offsets[&0], expected);
        }
    }

    #[test]
    fn nested_scroll_focus_and_wheel_obey_ancestor_clip() {
        let mut menu = make(
            json!({"kind":"scroll","height":600,"child":{"kind":"flex","gap":0,"children":[
                {"kind":"button","id":"first","text":"First"},
                {"kind":"scroll","height":800,"child":{"kind":"flex","gap":0,"children":[
                    {"kind":"button","id":"nested","text":"Nested"},
                    {"kind":"button","id":"last","text":"Last"}
                ]}}
            ]}}),
        )
        .unwrap();
        let mut input = InputState::new();
        key(&mut menu, &mut input, &["Tab"]);
        key(&mut menu, &mut input, &["GamepadDPadDown"]);
        let layout = menu.layout(800, 600);
        let cell = &layout.cells[2];
        assert!(cell.clip.h > 0.);
        let outer = layout.scrolls[0].clip;
        assert!(cell.clip.y >= outer.y && cell.clip.y + cell.clip.h <= outer.y + outer.h + 0.01);
        assert!(menu.scroll_offsets[&0] > 0 && menu.scroll_offsets[&1] > 0);
        input.advance_full(BTreeSet::new(), BTreeMap::new(), [0.5, 0.5], [0., 1.]);
        let old_outer = menu.scroll_offsets[&0];
        menu.update(&input);
        assert_eq!(menu.scroll_offsets[&0], old_outer);
    }

    #[test]
    fn scroll_gutter_is_reserved_and_noninteractive() {
        let mut menu = scrolling();
        let mut input = InputState::new();
        let layout = menu.layout(800, 600);
        let scroll = &layout.scrolls[0];
        let right = layout.cells[0].bounds.x + layout.cells[0].bounds.w;
        assert!(right < scroll.bounds.x + scroll.bounds.w);
        let x = (right + scroll.bounds.x + scroll.bounds.w) * 0.5;
        let y = scroll.bounds.y + 10.;
        input.advance_full(
            BTreeSet::from(["MouseLeft".into()]),
            BTreeMap::new(),
            [x / 800., y / 600.],
            [0.; 2],
        );
        assert_eq!(menu.update(&input), None);
        let short = make(json!({"kind":"scroll","height":1,"child":{
            "kind":"button","id":"a","text":"A"}}))
        .unwrap();
        let layout = short.layout(800, 600);
        assert_eq!(layout.cells[0].bounds.w, layout.scrolls[0].bounds.w);
    }

    #[test]
    fn localized_toggle_captions_validate_and_preserve_legacy_serialization() {
        let base = json!({"kind":"toggle","id":"t","text":"Sound","value":true});
        let mut localized = base.clone();
        localized["onText"] = json!("Sí");
        localized["offText"] = json!("No");
        let mut menu = make(localized.clone()).unwrap();
        assert_eq!(serde_json::to_value(&menu.spec.root).unwrap(), localized);
        assert_eq!(
            serde_json::to_value(&make(base.clone()).unwrap().spec.root).unwrap(),
            base
        );
        let mut input = InputState::new();
        assert_eq!(
            key(&mut menu, &mut input, &["Space"]),
            Some(Action::Toggle {
                id: "t".into(),
                value: false
            })
        );
        for invalid in ["12345678901234567", "ééééééééé", "yes\n", "\t"] {
            let mut spec = base.clone();
            spec["onText"] = json!(invalid);
            assert!(make(spec).is_none());
        }
    }

    #[test]
    fn old_menu_snapshots_default_new_state() {
        let old = example();
        let json = serde_json::to_value(&old).unwrap();
        assert!(json.get("text_values").is_none());
        assert!(json.get("carets").is_none());
        assert!(json.get("scroll_offsets").is_none());
        let restored: Menu = serde_json::from_value(json).unwrap();
        assert_eq!(restored, old);
        assert!(!restored.accepts_text());
    }

    #[test]
    fn invalid_controls_cannot_replace_a_menu() {
        let button = json!({"kind":"button","id":"play","text":"Play"});
        for root in [
            json!({"kind":"flex","children":[button,button]}),
            json!({"kind":"grid","columns":0,"children":[button]}),
            json!({"kind":"button","id":" ","text":"Empty"}),
            json!({"kind":"slider","id":"v","text":"V","value":101}),
            json!({"kind":"slider","id":"v","text":"V","value":1,"step":0}),
            json!({"kind":"flex","weights":[0],"children":[button]}),
            json!({"kind":"flex","weights":[1,2],"children":[button]}),
            json!({"kind":"flex","children":vec![json!({"kind":"label","text":"a"});256]}),
            json!({"kind":"label","text":"a","typo":1}),
        ] {
            assert!(make(root).is_none());
        }
        let mut nested = button;
        for _ in 0..13 {
            nested = json!({"kind":"flex","children":[nested]});
        }
        assert!(make(nested).is_none());
    }

    #[test]
    fn resized_controls_match_pointer_hits_at_each_scale() {
        let mut menu = example();
        for (w, h, dpi) in [
            (1280, 720, 1.),
            (2560, 1440, 2.),
            (360, 640, 1.25),
            (560, 240, 2.),
        ] {
            let mut input = InputState::new();
            let axes = BTreeMap::from([
                ("uiWidth".into(), w as f32),
                ("uiHeight".into(), h as f32),
                ("uiScale".into(), dpi),
            ]);
            input.advance(BTreeSet::new(), axes.clone());
            assert_eq!(menu.update(&input), None);
            let layout = menu.layout(w, h);
            assert_eq!(layout.cells.len(), 4);
            if w >= 1280 {
                assert_eq!(layout.panel.w, 400. * dpi);
            }
            let cells = &layout.cells;
            let volume = cells[0].bounds;
            let start = cells[1].bounds;
            let exit = cells[2].bounds;
            assert!(volume.y + volume.h < start.y);
            assert!(start.x + start.w < exit.x && exit.x + exit.w < w as f32);
            assert!(
                cells[3].bounds.y > start.y + start.h
                    && cells[3].bounds.y + cells[3].bounds.h < h as f32
            );
            let pos = [
                (exit.x + exit.w / 2.) / w as f32,
                (exit.y + exit.h / 2.) / h as f32,
            ];
            input.advance_full(
                BTreeSet::from(["MouseLeft".into()]),
                axes.clone(),
                pos,
                [0.; 2],
            );
            assert_eq!(
                menu.update(&input),
                Some(Action::Press { id: "exit".into() })
            );
            input.advance(BTreeSet::from(["MouseLeft".into()]), axes);
            assert_eq!(menu.update(&input), None);
        }
    }

    #[test]
    fn focus_wraps_and_drag_ends_on_release() {
        let mut menu = example();
        let mut input = InputState::new();
        let mut step = |keys: &[&str], x| {
            input.advance_full(
                keys.iter().map(|k| k.to_string()).collect(),
                BTreeMap::new(),
                [x, 0.36],
                [0.; 2],
            );
            menu.update(&input)
        };
        let change = |value| {
            Some(Action::Change {
                id: "vol".into(),
                value,
            })
        };
        assert_eq!(step(&["ArrowRight"], 0.), change(100));
        assert_eq!(step(&["ArrowRight"], 0.), None);
        assert_eq!(step(&["Shift", "Tab"], 0.), None);
        assert_eq!(
            step(&["Space"], 0.),
            Some(Action::Press { id: "exit".into() })
        );
        assert_eq!(step(&["Tab"], 0.), None);
        assert_eq!(step(&["ArrowLeft"], 0.), change(90));
        assert_eq!(step(&["MouseLeft"], 0.5), change(50));
        assert_eq!(step(&["MouseLeft"], 1.), change(100));
        assert_eq!(step(&["MouseLeft"], 0.), change(0));
        assert_eq!(step(&[], 0.5), None);
        assert_eq!(step(&["MouseLeft"], 0.), None);
        assert_eq!(step(&["MouseLeft"], 0.5), None);
        assert_eq!(menu.value("vol", 95), 0);
    }

    fn settings() -> Menu {
        make(json!({"kind":"panel","theme":"contrast","child":{
            "kind":"flex","children":[
                {"kind":"panel","disabled":true,"child":{"kind":"button","id":"locked","text":"Locked"}},
                {"kind":"toggle","id":"sound","text":"Sound","value":false},
                {"kind":"choice","id":"quality","text":"Quality","value":"low","options":[
                    {"value":"low","text":"Low"},{"value":"high","text":"High"}]},
                {"kind":"slider","id":"vol","text":"Volume","value":50},
                {"kind":"button","id":"apply","text":"Apply"}
            ]}})).unwrap()
    }

    fn key(menu: &mut Menu, input: &mut InputState, keys: &[&str]) -> Option<Action> {
        input.advance(
            keys.iter().map(|k| k.to_string()).collect(),
            BTreeMap::new(),
        );
        menu.update(input)
    }

    #[test]
    fn keyboard_toggle_choice_cycle_and_serialized_values() {
        let mut menu = settings();
        let mut input = InputState::new();
        assert_eq!(menu.theme(), Theme::Contrast);
        assert_eq!(menu.focus.as_deref(), Some("sound"));
        assert_eq!(
            key(&mut menu, &mut input, &["Space"]),
            Some(Action::Toggle {
                id: "sound".into(),
                value: true
            })
        );
        assert_eq!(key(&mut menu, &mut input, &["Space"]), None);
        key(&mut menu, &mut input, &["Tab"]);
        assert_eq!(
            key(&mut menu, &mut input, &["ArrowLeft"]),
            Some(Action::Select {
                id: "quality".into(),
                value: "high".into()
            })
        );
        assert_eq!(
            key(&mut menu, &mut input, &["Enter"]),
            Some(Action::Select {
                id: "quality".into(),
                value: "low".into()
            })
        );
        key(&mut menu, &mut input, &["ShiftLeft", "Tab"]);
        assert_eq!(menu.focus.as_deref(), Some("sound"));
        assert_eq!(key(&mut menu, &mut input, &["ArrowRight"]), None);
        assert_eq!(
            key(&mut menu, &mut input, &["ArrowLeft"]),
            Some(Action::Toggle {
                id: "sound".into(),
                value: false
            })
        );
        let restored: Menu = serde_json::from_str(&serde_json::to_string(&menu).unwrap()).unwrap();
        assert_eq!(menu, restored);
        assert_eq!(
            serde_json::to_value(Action::Select {
                id: "q".into(),
                value: "low".into()
            })
            .unwrap(),
            json!({"kind":"select","id":"q","value":"low"})
        );
        assert_eq!(
            serde_json::to_value(Action::Toggle {
                id: "s".into(),
                value: true
            })
            .unwrap(),
            json!({"kind":"toggle","id":"s","value":true})
        );
    }

    #[test]
    fn gamepad_focus_skips_disabled_and_adjusts_all_value_controls() {
        let mut menu = settings();
        let mut input = InputState::new();
        assert_eq!(
            key(&mut menu, &mut input, &["GamepadSouth"]),
            Some(Action::Toggle {
                id: "sound".into(),
                value: true
            })
        );
        assert_eq!(key(&mut menu, &mut input, &["GamepadSouth"]), None);
        key(&mut menu, &mut input, &["GamepadDPadDown"]);
        assert_eq!(menu.focus.as_deref(), Some("quality"));
        assert_eq!(
            key(&mut menu, &mut input, &["GamepadDPadRight"]),
            Some(Action::Select {
                id: "quality".into(),
                value: "high".into()
            })
        );
        key(&mut menu, &mut input, &["GamepadDPadDown"]);
        assert_eq!(
            key(&mut menu, &mut input, &["GamepadDPadLeft"]),
            Some(Action::Change {
                id: "vol".into(),
                value: 45
            })
        );
        key(&mut menu, &mut input, &["GamepadDPadDown"]);
        assert_eq!(
            key(&mut menu, &mut input, &["GamepadSouth"]),
            Some(Action::Press { id: "apply".into() })
        );
        key(&mut menu, &mut input, &["GamepadDPadDown"]);
        assert_eq!(menu.focus.as_deref(), Some("sound"));
        key(&mut menu, &mut input, &["GamepadDPadUp"]);
        assert_eq!(menu.focus.as_deref(), Some("apply"));
    }

    #[test]
    fn pointer_new_controls_and_disabled_regions_follow_resized_layout() {
        for (w, h, dpi) in [
            (800, 600, 1.),
            (180, 120, 2.),
            (2560, 1440, 2.5),
            (320, 800, 1.5),
        ] {
            let mut menu = settings();
            let mut input = InputState::new();
            let axes = BTreeMap::from([
                ("uiWidth".into(), w as f32),
                ("uiHeight".into(), h as f32),
                ("uiScale".into(), dpi),
            ]);
            input.advance(BTreeSet::new(), axes.clone());
            menu.sync_scale(&input);
            let cells: Vec<_> = menu.layout(w, h).cells.iter().map(|c| c.bounds).collect();
            for (i, expected) in [
                (0, None),
                (
                    1,
                    Some(Action::Toggle {
                        id: "sound".into(),
                        value: true,
                    }),
                ),
                (
                    2,
                    Some(Action::Select {
                        id: "quality".into(),
                        value: "high".into(),
                    }),
                ),
            ] {
                input.advance(BTreeSet::new(), axes.clone());
                menu.update(&input);
                let b = cells[i];
                input.advance_full(
                    BTreeSet::from(["MouseLeft".into()]),
                    axes.clone(),
                    [(b.x + b.w * 0.5) / w as f32, (b.y + b.h * 0.5) / h as f32],
                    [0.; 2],
                );
                assert_eq!(menu.update(&input), expected);
                input.advance(BTreeSet::from(["MouseLeft".into()]), axes.clone());
                assert_eq!(menu.update(&input), None);
            }
        }
    }

    #[test]
    fn invalid_choice_and_theme_specs_are_rejected() {
        let base = json!({"kind":"choice","id":"q","text":"Q","value":"a","options":[{"value":"a","text":"A"}]});
        for options in [
            json!([]),
            json!([{"value":"b","text":"B"}]),
            json!([{"value":"a","text":"A"},{"value":"a","text":"Duplicate"}]),
            json!([{"value":" ","text":"Blank"}]),
            json!([{"value":"a","text":"A","typo":true}]),
            json!(
                (0..257)
                    .map(|i| json!({"value":format!("{i}"),"text":"X"}))
                    .collect::<Vec<_>>()
            ),
        ] {
            let mut spec = base.clone();
            spec["options"] = options;
            assert!(make(spec).is_none());
        }
        assert!(make(json!({"kind":"panel","theme":"unknown","child":base})).is_none());
        let menu = make(json!({"kind":"panel","disabled":true,"child":base})).unwrap();
        assert_eq!(menu.focus, None);
    }

    #[test]
    fn touch_toggle_is_edge_triggered_and_cancel_does_not_reactivate() {
        use crate::touch::{Phase, Touch, TouchInput, Viewport};
        let mut menu =
            make(json!({"kind":"toggle","id":"t","text":"Touch","value":false})).unwrap();
        let mut touch = TouchInput::default();
        touch.resize(Viewport {
            width: 800,
            height: 600,
            scale: 1.,
            insets: [0.; 4],
        });
        touch.set_menu(true);
        let mut input = InputState::new();
        let mut update = |touch: &mut TouchInput, menu: &mut Menu| {
            let frame = touch.frame(1);
            input.advance_full(
                frame.keys_down,
                frame.axes,
                frame.mouse_pos,
                frame.scroll_delta,
            );
            menu.update(&input)
        };
        touch.event(Touch {
            id: 1,
            phase: Phase::Down,
            position: [400., 300.],
        });
        assert_eq!(
            update(&mut touch, &mut menu),
            Some(Action::Toggle {
                id: "t".into(),
                value: true
            })
        );
        touch.event(Touch {
            id: 2,
            phase: Phase::Down,
            position: [400., 300.],
        });
        assert_eq!(update(&mut touch, &mut menu), None);
        touch.event(Touch {
            id: 1,
            phase: Phase::Cancel,
            position: [400., 300.],
        });
        assert_eq!(update(&mut touch, &mut menu), None);
        touch.event(Touch {
            id: 2,
            phase: Phase::Move,
            position: [400., 300.],
        });
        assert_eq!(update(&mut touch, &mut menu), None);
        assert!(menu.checked("t", false));
    }

    #[test]
    fn exhausted_safe_area_has_no_visible_or_interactive_controls() {
        let mut menu = settings();
        for (width, height) in [(0, 600), (800, 0), (0, 0)] {
            assert!(menu.layout(width, height).cells.is_empty());
        }
        let mut input = InputState::new();
        input.advance(
            BTreeSet::from(["Enter".into()]),
            BTreeMap::from([("uiInsetLeft".into(), 900.), ("uiInsetBottom".into(), 900.)]),
        );
        assert_eq!(menu.update(&input), None);
        assert!(menu.layout(800, 600).cells.is_empty());
        assert!(menu.layout(800, 600).panel.x <= 800.);
    }

    #[test]
    fn idle_tick_preserves_clean_input_state_and_same_tick_combos_work() {
        // Idle update does not spuriously populate carets on a fresh Input menu.
        let mut menu = field("aé", 8);
        let mut input = InputState::new();
        input.advance(BTreeSet::new(), BTreeMap::new());
        assert_eq!(menu.update(&input), None);
        assert!(menu.carets.is_empty());
        assert!(menu.text_values.is_empty());

        // Simultaneous Backspace + re-typing the same char does not emit a no-op Edit,
        // and Enter still submits on that tick.
        input.advance(
            BTreeSet::from(["Backspace".into(), "Enter".into()]),
            BTreeMap::new(),
        );
        input.set_text_input("é");
        assert_eq!(
            menu.update(&input),
            Some(Action::Submit {
                id: "name".into(),
                value: "aé".into()
            })
        );

        // Simultaneous Backspace + Delete around a multi-byte char.
        key(&mut menu, &mut input, &["ArrowLeft"]);
        assert_eq!(
            key(&mut menu, &mut input, &["Backspace", "Delete"]),
            Some(Action::Edit {
                id: "name".into(),
                value: "".into()
            })
        );
    }

    #[test]
    fn same_tick_wheel_and_click_uses_post_wheel_positions() {
        let mut menu = scrolling();
        let mut input = InputState::new();
        // Scroll all the way down and click control "d" on the same tick.
        let mut expected = scrolling();
        let mut wheel_only = InputState::new();
        wheel_only.advance_full(BTreeSet::new(), BTreeMap::new(), [0.5, 0.5], [0., -100.]);
        expected.update(&wheel_only);
        let d = expected.layout(800, 600).cells[3].clip;
        assert!(d.h > 0.);
        input.advance_full(
            BTreeSet::from(["MouseLeft".into()]),
            BTreeMap::new(),
            [(d.x + d.w * 0.5) / 800., (d.y + d.h * 0.5) / 600.],
            [0., -100.],
        );
        assert_eq!(menu.update(&input), Some(Action::Press { id: "d".into() }));
        assert_eq!(menu.focus.as_deref(), Some("d"));
    }

    #[test]
    fn same_tick_text_commit_with_backward_navigation_moves_focus_and_commits() {
        let mut menu = make(json!({"kind":"flex","children":[
            {"kind":"input","id":"first","text":"First","value":"Ren"},
            {"kind":"button","id":"last","text":"Last"}
        ]}))
        .unwrap();
        let mut input = InputState::new();
        input.advance(
            BTreeSet::from(["ShiftLeft".into(), "Tab".into()]),
            BTreeMap::new(),
        );
        input.set_text_input("ée");
        assert_eq!(
            menu.update(&input),
            Some(Action::Edit {
                id: "first".into(),
                value: "Renée".into()
            })
        );
        assert_eq!(menu.focus.as_deref(), Some("last"));
    }

    #[test]
    fn slider_click_at_current_value_still_starts_drag() {
        let mut menu = example();
        let mut input = InputState::new();
        let vol = menu.layout(800, 600).cells[0].bounds;
        let inner = vol.inset(16.);
        // Initial value is 95 -> click at 95% (no Change yet, but drag must engage).
        let x95 = (inner.x + inner.w * 0.95) / 800.;
        let y = (vol.y + vol.h * 0.5) / 600.;
        input.advance_full(
            BTreeSet::from(["MouseLeft".into()]),
            BTreeMap::new(),
            [x95, y],
            [0.; 2],
        );
        assert_eq!(menu.update(&input), None);
        // Move while MouseLeft stays held -> must drag to 25%.
        let x25 = (inner.x + inner.w * 0.25) / 800.;
        input.advance_full(
            BTreeSet::from(["MouseLeft".into()]),
            BTreeMap::new(),
            [x25, y],
            [0.; 2],
        );
        assert_eq!(
            menu.update(&input),
            Some(Action::Change {
                id: "vol".into(),
                value: 25
            })
        );
    }
}

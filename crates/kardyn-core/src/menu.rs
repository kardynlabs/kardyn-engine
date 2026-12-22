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
    Toggle {
        id: String,
        text: String,
        value: bool,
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
            | Self::Choice { id, .. } => Some(id),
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
            Self::Toggle { text, .. } => text,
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

    fn place<'a>(
        &'a self,
        bounds: Bounds,
        scale: f32,
        theme: Theme,
        enabled: bool,
        cells: &mut Vec<Cell<'a>>,
    ) {
        match self {
            Self::Panel {
                theme,
                disabled,
                child,
            } => {
                child.place(bounds, scale, *theme, enabled && !disabled, cells);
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
                    child.place(rect, scale, theme, enabled, cells);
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
                    child.place(
                        Bounds {
                            x: bounds.x + (i % cols) as f32 * (w + gx),
                            y: bounds.y + (i / cols) as f32 * (h + gy),
                            w,
                            h,
                        },
                        scale,
                        theme,
                        enabled,
                        cells,
                    );
                }
            }
            _ => cells.push(Cell {
                widget: self,
                bounds,
                theme,
                enabled,
            }),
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
}

pub struct Layout<'a> {
    pub panel: Bounds,
    pub scale: f32,
    pub cells: Vec<Cell<'a>>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Action {
    Press { id: String },
    Change { id: String, value: u8 },
    Toggle { id: String, value: bool },
    Select { id: String, value: String },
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
        };
        menu.focus = menu.layout(800, 600).cells.iter().find_map(|cell| {
            cell.enabled
                .then(|| cell.widget.id())
                .flatten()
                .map(str::to_owned)
        });
        Some(menu)
    }

    pub fn paused(&self) -> bool {
        self.spec.pause
    }

    pub fn layout(&self, width: u32, height: u32) -> Layout<'_> {
        let [left, top, right, bottom] = self.insets.map(|n| n as f32);
        let left = left.min(width as f32);
        let top = top.min(height as f32);
        let width = (width as f32 - left - right).max(0.);
        let height = (height as f32 - top - bottom).max(0.);
        if width == 0. || height == 0. {
            return Layout {
                panel: Bounds {
                    x: left,
                    y: top,
                    w: 0.,
                    h: 0.,
                },
                scale: 0.,
                cells: Vec::new(),
            };
        }
        let dpi = self.dpi_milli as f32 / 1000.;
        let scale = dpi
            .min(height / (self.spec.height as f32 + 32.))
            .min(width / 320.);
        let w = (self.spec.width as f32 * scale).min(width - 32. * scale);
        let h = self.spec.height as f32 * scale;
        let panel = Bounds {
            x: left + (width - w) * 0.5,
            y: top + (height - h) * 0.5,
            w,
            h,
        };
        let mut cells = Vec::new();
        self.spec.root.place(
            panel.inset(24. * scale),
            scale,
            self.theme(),
            true,
            &mut cells,
        );
        Layout {
            panel,
            scale,
            cells,
        }
    }

    pub fn theme(&self) -> Theme {
        match self.spec.root {
            Widget::Panel { theme, .. } => theme,
            _ => Theme::Dark,
        }
    }

    pub fn checked(&self, id: &str, initial: bool) -> bool {
        self.value(id, u8::from(initial)) != 0
    }

    pub fn choice_index(&self, id: &str, initial: &str, options: &[ChoiceOption]) -> usize {
        let initial = options.iter().position(|o| o.value == initial).unwrap_or(0);
        usize::from(self.value(id, initial as u8)).min(options.len().saturating_sub(1))
    }

    pub fn value(&self, id: &str, initial: u8) -> u8 {
        self.values.get(id).copied().unwrap_or(initial)
    }

    /// Apply the current display scale without consuming an opening click or key.
    pub fn sync_scale(&mut self, input: &InputState) {
        let dpi = input
            .axes()
            .get("uiScale")
            .copied()
            .filter(|value| value.is_finite() && *value > 0.)
            .unwrap_or(1.);
        self.insets = ["uiInsetLeft", "uiInsetTop", "uiInsetRight", "uiInsetBottom"]
            .map(|name| input.axes().get(name).copied().unwrap_or_default().round() as u32);
        self.dpi_milli = (dpi.clamp(0.5, 8.) * 1000.).round() as u16;
    }

    pub fn update(&mut self, input: &InputState) -> Option<Action> {
        let axis = |name: &str, default: f32| {
            input
                .axes()
                .get(name)
                .copied()
                .filter(|v| v.is_finite() && *v > 0.)
                .unwrap_or(default)
        };
        let w = axis("uiWidth", 800.) as u32;
        let h = axis("uiHeight", 600.) as u32;
        self.sync_scale(input);
        if !input.is_mouse_down("left") {
            self.drag = None;
        }
        let key = |k| {
            input.was_key_pressed(k)
                || match k {
                    "ArrowDown" => input.was_key_pressed("GamepadDPadDown"),
                    "ArrowUp" => input.was_key_pressed("GamepadDPadUp"),
                    "ArrowLeft" => input.was_key_pressed("GamepadDPadLeft"),
                    "ArrowRight" => input.was_key_pressed("GamepadDPadRight"),
                    "Enter" => input.was_key_pressed("GamepadSouth"),
                    _ => false,
                }
        };
        if self.drag.is_none()
            && !input.was_mouse_pressed("left")
            && ![
                "Tab",
                "ArrowDown",
                "ArrowUp",
                "ArrowLeft",
                "ArrowRight",
                "Enter",
                "Space",
            ]
            .into_iter()
            .any(key)
        {
            return None;
        }
        let layout = self.layout(w, h);
        let controls: Vec<_> = layout
            .cells
            .iter()
            .filter(|cell| cell.enabled && cell.bounds.w > 0. && cell.bounds.h > 0.)
            .filter_map(|cell| Some((cell.widget.id()?, cell)))
            .collect();
        if controls.is_empty() {
            return None;
        }
        let [mx, my] = input.mouse_position();
        let x = mx * w as f32;
        let y = my * h as f32;
        let active = controls
            .iter()
            .position(|(id, _)| Some(*id) == self.focus.as_deref())
            .unwrap_or(0);
        if key("Tab") || key("ArrowDown") || key("ArrowUp") {
            let backwards = key("ArrowUp")
                || (key("Tab")
                    && (input.is_key_down("Shift")
                        || input.is_key_down("ShiftLeft")
                        || input.is_key_down("ShiftRight")));
            let next = if backwards {
                active + controls.len() - 1
            } else {
                active + 1
            };
            self.focus = Some(controls[next % controls.len()].0.to_owned());
            self.drag = None;
            return None;
        }
        let click = input.was_mouse_pressed("left");
        let (id, cell) = if click {
            *controls
                .iter()
                .find(|(_, cell)| cell.bounds.contains(x, y))?
        } else {
            controls[active]
        };
        let id = id.to_owned();
        let bounds = cell.bounds.inset(16. * layout.scale);
        let slider = match cell.widget {
            Widget::Slider { value, step, .. } => Some((self.value(&id, *value), *step)),
            _ => None,
        };
        let widget = cell.widget.clone();
        if click {
            self.focus = Some(id.clone());
            self.drag = slider.map(|_| id.clone());
        }
        let activate = click || key("Enter") || key("Space");
        let adjust = key("ArrowLeft") || key("ArrowRight");
        match &widget {
            Widget::Toggle { value, .. } if activate || adjust => {
                let old = self.checked(&id, *value);
                let value = if key("ArrowLeft") {
                    false
                } else if key("ArrowRight") {
                    true
                } else {
                    !old
                };
                if value == old {
                    return None;
                }
                self.values.insert(id.clone(), u8::from(value));
                return Some(Action::Toggle { id, value });
            }
            Widget::Choice { value, options, .. } if activate || adjust => {
                let old = self.choice_index(&id, value, options);
                let next = if key("ArrowLeft") {
                    (old + options.len() - 1) % options.len()
                } else {
                    (old + 1) % options.len()
                };
                if next == old {
                    return None;
                }
                let value = options[next].value.clone();
                self.values.insert(id.clone(), next as u8);
                return Some(Action::Select { id, value });
            }
            Widget::Toggle { .. } | Widget::Choice { .. } => return None,
            _ => {}
        }
        if let Some((old, step)) = slider {
            let value = if self.drag.as_ref() == Some(&id) {
                let frac = ((x - bounds.x) / bounds.w).clamp(0., 1.);
                (frac * 100.).round() as u8
            } else if key("ArrowLeft") {
                old.saturating_sub(step)
            } else if key("ArrowRight") {
                old.saturating_add(step).min(100)
            } else {
                return None;
            };
            if value == old {
                return None;
            }
            self.values.insert(id.clone(), value);
            Some(Action::Change { id, value })
        } else if click || key("Enter") || key("Space") {
            Some(Action::Press { id })
        } else {
            None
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
}

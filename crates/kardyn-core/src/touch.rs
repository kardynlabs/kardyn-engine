//! Mobile hosts send stable contact IDs and physical pixels. Layout and
//! virtual controls are evaluated here before the normal input recorder.
use crate::{HudItem, InputFrame, TextAlign, Vec2};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    /// Insets in physical pixels, left, top, right, bottom.
    pub insets: [f32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    pub stick: Vec2,
    pub button: Vec2,
    pub radius: f32,
    pub pause: Vec2,
}

impl Viewport {
    pub fn controls(self) -> Option<Controls> {
        let [left, top, right, bottom] = self.insets;
        let w = self.width as f32 - left - right;
        let h = self.height as f32 - top - bottom;
        if !self.scale.is_finite()
            || self.scale <= 0.
            || self.insets.iter().any(|v| !v.is_finite() || *v < 0.)
            || w <= 0.
            || h <= 0.
        {
            return None;
        }
        let radius = (48. * self.scale).min(w * 0.155).min(h * 0.21);
        let pad = radius * 1.38;
        Some(Controls {
            stick: Vec2::new(left + pad, top + h - pad),
            button: Vec2::new(left + w - pad, top + h - pad),
            radius,
            pause: Vec2::new(left + w - radius * 0.8, top + radius * 0.8),
        })
    }

    /// Keep a single continuous HUD area between the controls on wide
    /// screens, or between pause and the bottom controls on narrow screens.
    pub fn inset_hud(self, items: &mut [HudItem]) {
        let Some(ui) = self.controls() else { return };
        let [mut l, mut t, mut r, mut b] = self.insets;
        let width = self.width as f32;
        let height = self.height as f32;
        let gap = ui.radius * 0.12;
        // Pick the layout with the larger short edge, including in split screen.
        let left = ui.stick.x + ui.radius + gap;
        let right = ui.button.x - ui.radius - gap;
        let top = ui.pause.y + ui.radius * 0.5 + gap;
        let bottom = ui.button.y - ui.radius - gap;
        if (right - left).min(height - t - b) > (bottom - top).min(width - l - r) {
            l = left;
            r = width - right;
        } else {
            t = top;
            b = height - bottom;
        }
        let sx = (width - l - r) / width;
        let sy = (height - t - b) / height;
        let text_scale = (width - l - r).min(height - t - b) / width.min(height);
        for item in items {
            let (x, y) = match item {
                HudItem::Menu { .. } => continue,
                HudItem::Rect { x, y, w, h, .. }
                | HudItem::Panel { x, y, w, h, .. }
                | HudItem::Bar { x, y, w, h, .. } => {
                    *w *= sx;
                    *h *= sy;
                    (x, y)
                }
                HudItem::Text { x, y, scale, .. } => {
                    *scale *= text_scale;
                    (x, y)
                }
            };
            *x = l / width + *x * sx;
            *y = t / height + *y * sy;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Down,
    Move,
    Up,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Touch {
    pub id: u64,
    pub phase: Phase,
    pub position: [f32; 2],
}

#[derive(Debug, Default)]
pub struct TouchInput {
    viewport: Option<Viewport>,
    stick: Option<u64>,
    axis: Vec2,
    held: BTreeSet<u64>,
    tap: bool,
    menu: bool,
    pointer: Option<u64>,
    cursor: [f32; 2],
    click: bool,
    pause: Option<u64>,
    pause_request: bool,
    contacts: BTreeMap<u64, Vec2>,
}

impl TouchInput {
    pub fn resize(&mut self, viewport: Viewport) {
        if self.viewport != Some(viewport) {
            self.cancel_all();
            self.viewport = viewport.controls().map(|_| viewport);
        }
    }

    pub fn cancel_all(&mut self) {
        self.stick = None;
        self.axis = Vec2::ZERO;
        self.held.clear();
        self.contacts.clear();
        self.tap = false;
        self.pointer = None;
        self.click = false;
        self.pause = None;
        self.pause_request = false;
    }

    pub fn set_menu(&mut self, active: bool) {
        if self.menu != active {
            self.cancel_all();
            self.menu = active;
        }
    }

    pub fn take_pause(&mut self) -> bool {
        std::mem::take(&mut self.pause_request)
    }

    pub fn event(&mut self, event: Touch) {
        let Some(ui) = self.viewport.and_then(Viewport::controls) else {
            return;
        };
        let id = event.id;
        let p = Vec2::from(event.position);
        let over_pause = (p - ui.pause).abs().max_element() <= ui.radius * 0.5;
        if self.menu {
            if event.phase == Phase::Down && self.pointer.is_none() && p.is_finite() {
                self.pointer = Some(id);
                self.click = true;
            }
            if self.pointer == Some(id) {
                if p.is_finite() {
                    self.cursor = event.position;
                }
                if matches!(event.phase, Phase::Cancel | Phase::Up) {
                    self.pointer = None;
                    if event.phase == Phase::Cancel {
                        self.click = false;
                    }
                }
            }
            return;
        }
        match event.phase {
            Phase::Up | Phase::Cancel => {
                self.contacts.remove(&id);
                if self.pause == Some(id) {
                    self.pause = None;
                    self.pause_request = event.phase == Phase::Up && over_pause;
                }
                if self.held.remove(&id) && event.phase == Phase::Cancel && self.held.is_empty() {
                    self.tap = false;
                }
                if self.stick == Some(id) {
                    self.stick = None;
                    self.axis = Vec2::ZERO;
                }
                return;
            }
            Phase::Down => {
                if !p.is_finite() || self.contacts.contains_key(&id) || self.contacts.len() >= 32 {
                    return;
                }
                if over_pause && self.pause.is_none() {
                    self.pause = Some(id);
                } else if (p - ui.stick).abs().max_element() <= ui.radius && self.stick.is_none() {
                    self.stick = Some(id);
                } else if (p - ui.button).abs().max_element() <= ui.radius {
                    self.held.insert(id);
                    self.tap = true;
                }
            }
            Phase::Move => {
                if !p.is_finite() || !self.contacts.contains_key(&id) {
                    return;
                }
            }
        }
        self.contacts.insert(id, p);
        if self.stick == Some(id) {
            let delta = (p - ui.stick) * Vec2::new(1., -1.) / ui.radius;
            let length = delta.length().min(1.);
            self.axis = delta.normalize_or_zero() * ((length - 0.12) / 0.88).max(0.);
        }
    }

    /// Active stick and action contacts, without consuming a quick tap.
    pub fn active(&self) -> (bool, bool) {
        (self.stick.is_some(), !self.held.is_empty())
    }

    pub fn frame(&mut self, tick: u64) -> InputFrame {
        let mut keys_down = BTreeSet::new();
        if std::mem::take(&mut self.tap) || !self.held.is_empty() {
            keys_down.insert("Space".into());
        }
        let mut mouse_pos = [0.5; 2];
        let mut axes = BTreeMap::from([
            ("horizontal".into(), self.axis.x),
            ("vertical".into(), self.axis.y),
        ]);
        if let Some(v) = self.viewport {
            axes.insert("touchControls".into(), 1.);
            axes.insert("uiWidth".into(), v.width as f32);
            axes.insert("uiHeight".into(), v.height as f32);
            axes.insert("uiScale".into(), v.scale);
            for (name, n) in ["uiInsetLeft", "uiInsetTop", "uiInsetRight", "uiInsetBottom"]
                .into_iter()
                .zip(v.insets)
            {
                axes.insert(name.into(), n);
            }
            if self.menu {
                mouse_pos = [
                    self.cursor[0] / v.width as f32,
                    self.cursor[1] / v.height as f32,
                ];
                if std::mem::take(&mut self.click) || self.pointer.is_some() {
                    keys_down.insert("MouseLeft".into());
                }
            }
        }
        InputFrame {
            tick,
            keys_down,
            axes,
            mouse_pos,
            scroll_delta: [0.; 2],
        }
    }

    pub fn draw(&self, hud: &mut Vec<HudItem>) {
        let Some(view) = self.viewport else { return };
        let Some(ui) = view.controls() else { return };
        view.inset_hud(hud);
        if self.menu {
            return;
        }
        let wh = Vec2::new(view.width as f32, view.height as f32);
        let mut panel = |center: Vec2, size: f32, fill_color| {
            let origin = (center - Vec2::splat(size)) / wh;
            let dimensions = Vec2::splat(size * 2.) / wh;
            hud.push(HudItem::Panel {
                x: origin.x,
                y: origin.y,
                w: dimensions.x,
                h: dimensions.y,
                fill_color,
                border_color: [0.45, 0.91, 1., 0.8],
                border_px: view.scale.max(1.),
                roundness: 0.0,
            });
        };
        let dark = [0.01, 0.06, 0.1, 0.60];
        panel(ui.stick, ui.radius, dark);
        panel(
            ui.stick + self.axis * Vec2::new(1., -1.) * ui.radius * 0.65,
            ui.radius * 0.33,
            [0.07, 0.74, 1., 0.9],
        );
        panel(
            ui.button,
            ui.radius,
            if self.held.is_empty() {
                dark
            } else {
                [0.95, 0.31, 0.04, 0.9]
            },
        );
        panel(ui.pause, ui.radius * 0.5, dark);
        for dx in [-0.18, 0.06] {
            hud.push(HudItem::Rect {
                x: (ui.pause.x + dx * ui.radius) / wh.x,
                y: (ui.pause.y - 0.22 * ui.radius) / wh.y,
                w: 0.12 * ui.radius / wh.x,
                h: 0.44 * ui.radius / wh.y,
                color: [1.; 4],
            });
        }
        hud.push(HudItem::Text {
            x: ui.button.x / wh.x,
            y: (ui.button.y - ui.radius * 0.25) / wh.y,
            text: "A".into(),
            color: [1.; 4],
            scale: (ui.radius / wh.min_element() * 11.).clamp(0.45, 1.6),
            align: TextAlign::Center,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn screen() -> Viewport {
        Viewport {
            width: 1800,
            height: 900,
            scale: 2.,
            insets: [100., 30., 60., 40.],
        }
    }
    #[test]
    fn recorded_stick_button_and_cancellation_replay() {
        let mut input = TouchInput::default();
        let view = screen();
        input.resize(view);
        let ui = view.controls().unwrap();
        let event = |id, phase, p: Vec2| Touch {
            id,
            phase,
            position: p.to_array(),
        };
        let events = vec![
            vec![
                event(9, Phase::Down, ui.stick),
                event(3, Phase::Down, ui.button),
            ],
            vec![event(9, Phase::Move, ui.stick + Vec2::new(300., -300.))],
            vec![event(3, Phase::Cancel, ui.button)],
            vec![event(9, Phase::Up, ui.stick)],
        ];
        let data = serde_json::to_vec(&events).unwrap();
        let run = |mut input: TouchInput| {
            let mut log = crate::InputLog::new("touch", 1, 1. / 60.);
            let recorded: Vec<Vec<Touch>> = serde_json::from_slice(&data).unwrap();
            for (i, updates) in recorded.into_iter().enumerate() {
                for update in updates {
                    input.event(update);
                }
                let f = input.frame(i as u64 + 1);
                log.record_if_changed(f.tick, &f.keys_down, &f.axes);
            }
            log
        };
        let log = run(input);
        let mut second = TouchInput::default();
        second.resize(view);
        assert_eq!(run(second), log);
        assert_eq!(log.frames.len(), 4);
        assert!(log.frames[1].keys_down.contains("Space"));
        assert!((log.frames[1].axes["horizontal"] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
        assert!(log.frames[2].keys_down.is_empty() && log.frames[2].axes["vertical"] > 0.7);
        assert_eq!(log.frames[3].axes["horizontal"], 0.);
    }

    #[test]
    fn touch_menu_captures_one_pointer_and_cancels_without_gameplay() {
        use crate::{
            InputState,
            menu::{Action, Menu, MenuSpec, Widget},
        };
        let mut menu = Menu::new(MenuSpec {
            width: 280,
            height: 144,
            pause: false,
            root: Widget::Slider {
                id: "music".into(),
                text: "Music".into(),
                value: 0,
                step: 5,
            },
        })
        .unwrap();
        let mut touch = TouchInput::default();
        let view = screen();
        touch.resize(view);
        let button = view.controls().unwrap().button.to_array();
        touch.event(Touch {
            id: 1,
            phase: Phase::Down,
            position: button,
        });
        touch.set_menu(true);
        let mut input = InputState::new();
        let mut advance = |touch: &mut TouchInput, menu: &mut Menu| {
            let frame = touch.frame(1);
            assert!(!frame.keys_down.contains("Space"));
            input.advance_full(
                frame.keys_down,
                frame.axes,
                frame.mouse_pos,
                frame.scroll_delta,
            );
            menu.update(&input)
        };
        let pointer = |id, phase, x| Touch {
            id,
            phase,
            position: [x, 445.],
        };
        touch.event(pointer(5, Phase::Down, 920.));
        touch.event(pointer(6, Phase::Down, 1000.));
        assert_eq!(
            advance(&mut touch, &mut menu),
            Some(Action::Change {
                id: "music".into(),
                value: 50
            })
        );
        touch.event(pointer(5, Phase::Move, 1020.));
        assert_eq!(
            advance(&mut touch, &mut menu),
            Some(Action::Change {
                id: "music".into(),
                value: 75
            })
        );
        touch.event(pointer(5, Phase::Cancel, 1020.));
        touch.event(pointer(6, Phase::Move, 800.));
        assert_eq!(advance(&mut touch, &mut menu), None);
        touch.event(pointer(7, Phase::Down, 800.));
        touch.cancel_all();
        assert_eq!(advance(&mut touch, &mut menu), None);
        touch.set_menu(false);
        touch.event(Touch {
            id: 1,
            phase: Phase::Move,
            position: button,
        });
        assert!(touch.frame(6).keys_down.is_empty());
    }

    #[test]
    fn insets_rotation_and_short_taps() {
        let view = screen();
        let mut input = TouchInput::default();
        input.resize(view);
        let ui = view.controls().unwrap();
        assert_eq!(ui.radius, 96.);
        assert!(ui.stick.x - ui.radius >= 100. && ui.button.y + ui.radius <= 860.);
        let tap = |phase| Touch {
            id: 99,
            phase,
            position: ui.button.to_array(),
        };
        input.event(tap(Phase::Down));
        input.event(tap(Phase::Up));
        assert!(input.frame(1).keys_down.contains("Space"));
        assert!(input.frame(2).keys_down.is_empty());
        input.event(tap(Phase::Down));
        input.resize(Viewport {
            width: 900,
            height: 1800,
            ..view
        });
        assert!(input.frame(3).keys_down.is_empty());
        assert!(Viewport { width: 0, ..view }.controls().is_none());
    }
}

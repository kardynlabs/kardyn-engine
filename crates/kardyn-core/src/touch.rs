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
        })
    }

    /// Map an edge-to-edge HUD into the visible area on a notched screen.
    pub fn inset_hud(self, items: &mut [HudItem]) {
        if self.controls().is_none() {
            return;
        }
        let [l, t, r, b] = self.insets;
        let sx = 1. - (l + r) / self.width as f32;
        let sy = 1. - (t + b) / self.height as f32;
        for item in items {
            let (x, y) = match item {
                // Retained menus lay out their own pixel bounds during rendering.
                HudItem::Menu { .. } => continue,
                HudItem::Rect { x, y, w, h, .. }
                | HudItem::Panel { x, y, w, h, .. }
                | HudItem::Bar { x, y, w, h, .. } => {
                    *w *= sx;
                    *h *= sy;
                    (x, y)
                }
                HudItem::Text { x, y, scale, .. } => {
                    *scale *= sx.min(sy);
                    (x, y)
                }
            };
            *x = l / self.width as f32 + *x * sx;
            *y = t / self.height as f32 + *y * sy;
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
    }

    pub fn event(&mut self, event: Touch) {
        let Some(ui) = self.viewport.and_then(Viewport::controls) else {
            return;
        };
        let id = event.id;
        let p = Vec2::from(event.position);
        match event.phase {
            Phase::Up | Phase::Cancel => {
                self.contacts.remove(&id);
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
                if (p - ui.stick).abs().max_element() <= ui.radius && self.stick.is_none() {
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
        let axes = BTreeMap::from([
            ("horizontal".into(), self.axis.x),
            ("vertical".into(), self.axis.y),
        ]);
        InputFrame {
            tick,
            keys_down,
            axes,
            mouse_pos: [0.5; 2],
            scroll_delta: [0.; 2],
        }
    }

    pub fn draw(&self, hud: &mut Vec<HudItem>) {
        let Some(view) = self.viewport else { return };
        let Some(ui) = view.controls() else { return };
        view.inset_hud(hud);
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
        hud.push(HudItem::Text {
            x: ui.button.x / wh.x,
            y: (ui.button.y - ui.radius * 0.25) / wh.y,
            text: "A".into(),
            color: [1.; 4],
            scale: (ui.radius / wh.y * 11.).clamp(0.45, 1.6),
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
    fn insets_preserve_menu_layout_and_adjust_adjacent_hud() {
        use crate::menu::{Menu, MenuSpec, Widget};
        let menu = Menu::new(MenuSpec {
            width: 320,
            height: 180,
            pause: true,
            root: Widget::Button {
                id: "resume".into(),
                text: "Resume".into(),
            },
        })
        .unwrap();
        let mut items = [
            HudItem::Menu {
                state: Box::new(menu.clone()),
            },
            HudItem::Rect {
                x: 0.,
                y: 0.,
                w: 1.,
                h: 1.,
                color: [1.; 4],
            },
        ];
        screen().inset_hud(&mut items);
        assert!(matches!(&items[0], HudItem::Menu { state } if **state == menu));
        let HudItem::Rect { x, y, w, h, .. } = items[1] else {
            unreachable!()
        };
        assert_eq!((x, y), (100. / 1800., 30. / 900.));
        assert_eq!((w, h), (1. - 160. / 1800., 1. - 70. / 900.));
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

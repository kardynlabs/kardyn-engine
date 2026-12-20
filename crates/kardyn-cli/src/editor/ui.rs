//! Draw and hit-test the same logical rectangles at any viewport size.
use super::*;
use kardyn_core::{HudItem, TextAlign};

type Color = [f32; 4];
const PANEL: Color = [0.026, 0.041, 0.067, 0.96];
const BUTTON: Color = [0.075, 0.103, 0.15, 1.];
const WHITE: Color = [0.95, 0.97, 1., 1.];
const SOFT: Color = [0.59, 0.69, 0.8, 1.];
const MINT: Color = [0.28, 0.92, 0.76, 1.];
const XYZ: [Color; 3] = [
    [1., 0.42, 0.39, 1.],
    [0.47, 0.93, 0.51, 1.],
    [0.37, 0.68, 1., 1.],
];
const AXIS: [&str; 3] = ["X", "Y", "Z"];

struct Canvas<'a> {
    hud: &'a mut Vec<HudItem>,
    size: Vec2,
    cursor: Vec2,
    hit: Option<Action>,
    font: f32,
}
impl Canvas<'_> {
    fn rect(&mut self, p: Vec2, size: Vec2, color: Color) {
        let [x, y] = (p / self.size).to_array();
        let [w, h] = (size / self.size).to_array();
        self.hud.push(HudItem::Rect { x, y, w, h, color });
    }
    fn label(&mut self, p: Vec2, text: impl Into<String>, color: Color, size: f32) {
        let [x, y] = (p / self.size).to_array();
        self.hud.push(HudItem::Text {
            x,
            y,
            text: text.into(),
            color,
            scale: size * self.font,
            align: TextAlign::Left,
        });
    }
    fn button(&mut self, area: [f32; 4], text: &str, color: Color, active: bool, action: Action) {
        let [x, y, w, h] = area;
        let p = Vec2::new(x, y);
        let size = Vec2::new(w, h);
        let inside = self.cursor.cmpge(p).all() && self.cursor.cmplt(p + size).all();
        if inside {
            self.hit = Some(action);
        }
        self.rect(
            p,
            size,
            if active {
                color
            } else if inside {
                [0.14, 0.2, 0.27, 1.]
            } else {
                BUTTON
            },
        );
        self.label(
            p + Vec2::new(10., h / 2. - 8.),
            text,
            if active { PANEL } else { color },
            14.,
        );
    }
    fn background(&mut self, p: Vec2, size: Vec2) {
        if self.cursor.cmpge(p).all() && self.cursor.cmplt(p + size).all() {
            self.hit = None;
        }
        self.rect(p, size, PANEL);
    }
}

impl Editor {
    pub(super) fn pivot(&self, snap: &WorldSnapshot) -> Option<Vec3> {
        snap.entities
            .iter()
            .find(|e| e.name == self.entries[self.selected].name && !e.camera_space)
            .map(|e| Vec3::from(e.position))
    }
    pub(super) fn draw(&self, snap: &mut WorldSnapshot) -> Option<Action> {
        let factor = (self.viewport.y / 720.)
            .clamp(0.75, 2.0)
            .min(self.viewport.x / 720.)
            .max(0.25);
        let size = self.viewport / factor;
        let (w, h) = (size.x, size.y);
        let vp = kardyn_render::build_view_proj(self.mode, &self.cam, w / h);
        let point = |v: Vec3| {
            let clip = vp * v.extend(1.);
            let ndc = clip.truncate() / clip.w;
            (clip.w > 0. && ndc.z >= 0. && ndc.z <= 1.)
                .then(|| (ndc.truncate() * Vec2::new(0.5, -0.5) + Vec2::splat(0.5)) * size)
        };
        let entry = &self.entries[self.selected];
        let origin = self.pivot(snap);
        let mut canvas = Canvas {
            hud: &mut snap.hud,
            size,
            cursor: self.pointer / factor,
            hit: None,
            font: factor / ((self.viewport.y / 300.).max(1.) * 10.5),
        };
        let mut best = 14.;
        for entity in &snap.entities {
            if entity.camera_space {
                continue;
            }
            if let Some(p) = point(entity.position.into()) {
                let dist = p.distance(canvas.cursor);
                if dist < best
                    && let Some(i) = self.entries.iter().position(|e| e.name == entity.name)
                {
                    best = dist;
                    canvas.hit = Some(Action::Select(i));
                }
                if entity.name != entry.name && entity.primitive.is_some() {
                    canvas.rect(p - Vec2::splat(3.), Vec2::splat(6.), PANEL);
                    canvas.rect(p - Vec2::splat(2.), Vec2::splat(4.), SOFT);
                }
            }
        }
        if let Some(pos) = origin
            && let Some(center) = point(pos)
            && !entry.bone
        {
            let parent = entry
                .parent
                .as_ref()
                .and_then(|name| snap.entities.iter().find(|e| e.name == *name));
            let clip = vp * pos.extend(1.);
            for (i, mut axis) in [Vec3::X, Vec3::Y, Vec3::Z].into_iter().enumerate() {
                if self.mode == PhysicsMode::Mode2D && (i == 2) != (self.tool == Tool::Rotate) {
                    continue;
                }
                if let Some(e) = parent {
                    axis = Quat::from_array(e.rotation) * (axis * Vec3::from(e.scale));
                }
                let d = vp * axis.extend(0.);
                // Project one local unit at the pivot depth, including perspective division.
                let slope = (d - clip * (d.w / clip.w)).truncate().truncate()
                    * Vec2::new(0.5, -0.5)
                    * self.viewport
                    / clip.w;
                let dir = if self.mode == PhysicsMode::Mode2D && i == 2 {
                    Vec2::new(0.707, -0.707)
                } else {
                    slope.normalize_or_zero()
                };
                if dir.length_squared() < 0.5 {
                    continue;
                }
                let rate = match self.tool {
                    Tool::Move => slope / slope.length_squared().max(0.01),
                    Tool::Rotate => dir / factor,
                    Tool::Scale => dir / (80. * factor),
                };
                for j in 1..68 {
                    canvas.rect(center + dir * j as f32 - Vec2::ONE, Vec2::splat(2.), XYZ[i]);
                }
                let end = center + dir * 77.;
                canvas.rect(end - Vec2::splat(11.), Vec2::splat(22.), XYZ[i]);
                canvas.label(end - Vec2::new(5., 8.), AXIS[i], PANEL, 14.);
                if canvas.cursor.distance(end) < 15. {
                    canvas.hit = Some(Action::Drag(i, rate));
                }
            }
            canvas.rect(center - Vec2::splat(4.), Vec2::splat(8.), WHITE);
        }
        let rows = (((h - 168.) / 32.).floor() as usize)
            .clamp(1, 12)
            .min(self.entries.len());
        let start = self
            .selected
            .saturating_sub(rows / 2)
            .min(self.entries.len() - rows);
        canvas.background(
            Vec2::new(16., 16.),
            Vec2::new(206., 82. + rows as f32 * 32.),
        );
        canvas.label(Vec2::new(29., 29.), "KARDYN   /   SCENE", MINT, 15.);
        canvas.label(
            Vec2::new(29., 53.),
            format!(
                "{} of {}     Tab to cycle",
                self.selected + 1,
                self.entries.len()
            ),
            SOFT,
            13.,
        );
        for (idx, e) in self.entries.iter().enumerate().skip(start).take(rows) {
            let mut name: String = e.name.chars().take(20).collect();
            if e.saved != e.current {
                name.insert_str(0, "* ");
            }
            canvas.button(
                [26., 75. + 32. * (idx - start) as f32, 186., 29.],
                &name,
                MINT,
                idx == self.selected,
                Action::Select(idx),
            );
        }
        let x = w - 244.;
        canvas.background(Vec2::new(x - 12., 16.), Vec2::new(240., 278.));
        canvas.label(Vec2::new(x, 29.), "LOCAL TRANSFORM", MINT, 15.);
        for (i, (tool, label)) in [
            (Tool::Move, "Move"),
            (Tool::Rotate, "Rotate"),
            (Tool::Scale, "Scale"),
        ]
        .into_iter()
        .enumerate()
        {
            canvas.button(
                [x + i as f32 * 73., 55., 69., 31.],
                label,
                MINT,
                self.tool == tool,
                Action::Mode(tool),
            );
        }
        let mut t = entry.current.clone();
        for (i, v) in self.tool.values(&mut t).iter().enumerate() {
            let rate = if self.tool == Tool::Rotate { 1. } else { 0.01 };
            let y = 98. + i as f32 * 35.;
            canvas.button(
                [x, y, 215., 31.],
                &format!("{}      {v:.3}", AXIS[i]),
                XYZ[i],
                false,
                Action::Drag(i, Vec2::X * rate / factor),
            );
        }
        canvas.label(
            Vec2::new(x, 208.),
            "Drag values  /  Shift to snap",
            SOFT,
            13.,
        );
        canvas.button([x, 236., 64., 36.], "Undo", WHITE, false, Action::Undo);
        canvas.button(
            [x + 68., 236., 64., 36.],
            "Redo",
            WHITE,
            false,
            Action::Redo,
        );
        canvas.button(
            [x + 136., 236., 79., 36.],
            "Save",
            MINT,
            self.dirty(),
            Action::Save,
        );
        canvas.background(Vec2::new(16., h - 54.), Vec2::new(w - 32., 38.));
        let hint = if self.status.is_empty() {
            "1 2 3  Tool    F  Focus    Wheel  Zoom    Middle  Pan    Right  Orbit    U / Y  Undo / Redo    S  Save"
        } else {
            &self.status
        };
        canvas.label(
            Vec2::new(30., h - 43.),
            hint.chars().take((w / 8.) as usize).collect::<String>(),
            if self.status.is_empty() { SOFT } else { WHITE },
            14.,
        );
        canvas.hit
    }
}

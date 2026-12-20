//! Native transform editing. The window drives input, never the gameplay clock.
mod ui;
mod write;
use anyhow::{Context, Result, ensure};
use kardyn_core::{CameraDesc, PhysicsMode, Quat, Scene, TransformDesc, Vec2, Vec3, WorldSnapshot};
use kardyn_render::{WindowConfig, WindowHost, run_windowed};
use kardyn_runtime::Simulation;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
};

pub(crate) fn open(path: PathBuf, title: Option<String>, width: u32, height: u32) -> Result<()> {
    let host = Editor::load(path, width, height)?;
    let cfg = WindowConfig {
        title: format!(
            "Kardyn Editor / {}",
            host.path.file_name().unwrap_or_default().to_string_lossy()
        ),
        window_title: title,
        width,
        height,
        asset_root: host.path.parent().map(|p| p.to_owned()),
    };
    run_windowed(cfg, host)?;
    Ok(())
}
struct Entry {
    name: String,
    parent: Option<String>,
    bone: bool,
    saved: TransformDesc,
    current: TransformDesc,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Move,
    Rotate,
    Scale,
}
impl Tool {
    fn values(self, t: &mut TransformDesc) -> &mut [f32; 3] {
        match self {
            Self::Move => &mut t.position,
            Self::Rotate => &mut t.rotation_deg,
            Self::Scale => &mut t.scale,
        }
    }
}
#[derive(Clone, Copy)]
enum Action {
    Select(usize),
    Mode(Tool),
    Drag(usize, Vec2),
    Save,
    Undo,
    Redo,
    Focus,
}
struct Drag {
    start: Vec2,
    axis: usize,
    rate: Vec2,
    before: TransformDesc,
}
type Record = (usize, TransformDesc);
struct Editor {
    path: PathBuf,
    original: String,
    sim: Simulation,
    entries: Vec<Entry>,
    selected: usize,
    tool: Tool,
    viewport: Vec2,
    cam: CameraDesc,
    mode: PhysicsMode,
    pointer: Vec2,
    keys: BTreeSet<String>,
    drag: Option<Drag>,
    undo: Vec<Record>,
    redo: Vec<Record>,
    status: String,
    confirm: bool,
}

impl Editor {
    fn load(path: PathBuf, width: u32, height: u32) -> Result<Self> {
        ensure!(
            path.extension().is_some_and(|v| v == "toml") && path.symlink_metadata()?.is_file(),
            "editor requires a regular .toml scene"
        );
        let path = path.canonicalize()?;
        let original = fs::read_to_string(&path)?;
        let mut scene = Scene::from_file(&path)?;
        ensure!(
            fs::read_to_string(&path)? == original,
            "scene changed while loading"
        );
        ensure!(
            !scene.entities.is_empty(),
            "editor requires at least one entity"
        );
        let entries = scene
            .entities
            .iter()
            .map(|e| Entry {
                name: e.name.clone(),
                parent: e.parent.clone(),
                bone: e.parent_bone.is_some(),
                saved: e.transform.clone(),
                current: e.transform.clone(),
            })
            .collect();
        scene.scripts.clear();
        let mode = scene.scene.mode;
        let sim = Simulation::from_scene_with_options(
            scene,
            path.parent().context("scene directory")?,
            true,
            None,
        )?;
        let mut cam = sim.render_snapshot().camera;
        cam.pointer_lock = false;
        cam.follow = None;
        Ok(Self {
            path,
            original,
            sim,
            entries,
            mode,
            selected: 0,
            tool: Tool::Move,
            cam,
            viewport: Vec2::new(width as f32, height as f32).max(Vec2::ONE),
            pointer: Vec2::ZERO,
            keys: BTreeSet::new(),
            drag: None,
            undo: vec![],
            redo: vec![],
            status: String::new(),
            confirm: false,
        })
    }
    fn dirty(&self) -> bool {
        self.entries.iter().any(|e| e.saved != e.current)
    }
    fn apply(&mut self, index: usize, value: TransformDesc) -> Result<Record> {
        let e = &mut self.entries[index];
        self.sim.preview_transform(&e.name, &value)?;
        self.selected = index;
        Ok((index, std::mem::replace(&mut e.current, value)))
    }
    fn action(&mut self, a: Action) -> Result<()> {
        self.confirm = false;
        self.status.clear();
        match a {
            Action::Select(i) => self.selected = i,
            Action::Mode(mode) => self.tool = mode,
            Action::Drag(axis, rate) => {
                self.drag = Some(Drag {
                    axis,
                    rate,
                    start: self.pointer,
                    before: self.entries[self.selected].current.clone(),
                })
            }
            Action::Focus => {
                if let Some(center) = self.pivot(&self.sim.render_snapshot()) {
                    self.cam.position =
                        (Vec3::from(self.cam.position) - Vec3::from(self.cam.target) + center)
                            .to_array();
                    self.cam.target = center.to_array();
                }
            }
            Action::Undo => {
                if let Some((i, t)) = self.undo.pop() {
                    let inverse = self.apply(i, t)?;
                    self.redo.push(inverse);
                }
            }
            Action::Redo => {
                if let Some((i, t)) = self.redo.pop() {
                    let inverse = self.apply(i, t)?;
                    self.undo.push(inverse);
                }
            }
            Action::Save => {
                if self.dirty() {
                    self.original = write::save(&self.path, &self.original, &self.entries)?;
                    for entry in &mut self.entries {
                        entry.saved = entry.current.clone();
                    }
                }
                self.status = "Saved".into();
            }
        }
        Ok(())
    }
    fn input(&mut self, keys: &BTreeSet<String>, mouse: Vec2, scroll: f32) -> Result<()> {
        let delta = mouse - self.pointer;
        self.pointer = mouse;
        if let Some(drag) = &self.drag {
            if keys.contains("MouseLeft") || delta != Vec2::ZERO {
                let mut t = drag.before.clone();
                let v = &mut self.tool.values(&mut t)[drag.axis];
                *v += (mouse - drag.start).dot(drag.rate);
                if keys.contains("Shift") {
                    let step = if self.tool == Tool::Rotate { 15. } else { 0.1 };
                    *v = (*v / step).round() * step;
                }
                if self.tool == Tool::Scale {
                    *v = v.max(0.001);
                }
                self.apply(self.selected, t)?;
                if keys.contains("MouseLeft") {
                    return Ok(());
                }
            }
            let drag = self.drag.take().unwrap();
            if drag.before != self.entries[self.selected].current {
                self.undo.push((self.selected, drag.before));
                self.redo.clear();
            }
        }
        let pressed = |s: &str| keys.contains(s) && !self.keys.contains(s);
        let mut action = None;
        for (key, a) in [
            ("Digit1", Action::Mode(Tool::Move)),
            ("Digit2", Action::Mode(Tool::Rotate)),
            ("Digit3", Action::Mode(Tool::Scale)),
            ("KeyU", Action::Undo),
            ("KeyY", Action::Redo),
            ("KeyS", Action::Save),
            ("KeyF", Action::Focus),
            (
                "Tab",
                Action::Select((self.selected + 1) % self.entries.len()),
            ),
        ] {
            if pressed(key) {
                action = Some(a);
                break;
            }
        }
        if pressed("MouseLeft") {
            let mut snap = self.sim.render_snapshot();
            action = self.draw(&mut snap);
        }
        if let Some(action) = action {
            return self.action(action);
        }
        if self.mode == PhysicsMode::Mode3D && keys.contains("MouseRight") && !pressed("MouseRight")
        {
            let target = Vec3::from(self.cam.target);
            let arm = Vec3::from(self.cam.position) - target;
            let up = Vec3::from(self.cam.up).normalize_or(Vec3::Y);
            let arm = Quat::from_axis_angle(up, -delta.x * 0.007) * arm;
            let axis = up.cross(arm).normalize_or(Vec3::X);
            let tilt = Quat::from_axis_angle(axis, -delta.y * 0.007) * arm;
            let next = if tilt.normalize_or_zero().dot(up).abs() < 0.999 {
                tilt
            } else {
                arm
            };
            self.cam.position = (target + next).to_array();
        }
        if scroll != 0. || keys.contains("MouseMiddle") {
            let eye = Vec3::from(self.cam.position);
            let target = Vec3::from(self.cam.target);
            let arm = eye - target;
            let zoom = (-scroll * 0.12).exp();
            let mut pan = Vec3::ZERO;
            if keys.contains("MouseMiddle") && !pressed("MouseMiddle") {
                let right = arm.cross(Vec3::from(self.cam.up)).normalize_or_zero();
                let up = arm.cross(right).normalize_or_zero();
                pan = if self.mode == PhysicsMode::Mode2D {
                    Vec3::new(-delta.x, delta.y, 0.) * self.cam.ortho_height
                } else {
                    (right * delta.x - up * delta.y) * arm.length()
                } / self.viewport.y;
            }
            self.cam.target = (target + pan).to_array();
            if self.mode == PhysicsMode::Mode2D {
                self.cam.ortho_height = (self.cam.ortho_height * zoom).clamp(0.1, 10000.);
            } else {
                self.cam.position = (target
                    + pan
                    + arm.normalize_or_zero() * (arm.length() * zoom).clamp(0.2, 190.))
                .to_array();
            }
        }
        Ok(())
    }
}
impl WindowHost for Editor {
    fn owns_shortcuts(&self) -> bool {
        true
    }
    fn allow_close(&mut self) -> bool {
        if !self.dirty() || self.confirm {
            return true;
        }
        self.confirm = true;
        self.status = "Unsaved changes. S saves. Close again to discard.".into();
        false
    }
    fn fixed_dt(&self) -> f32 {
        1. / 60.
    }
    fn step_tick(&mut self, _: &BTreeSet<String>) -> Result<()> {
        Ok(())
    }
    fn step_tick_with_input(
        &mut self,
        keys: &BTreeSet<String>,
        axes: &BTreeMap<String, f32>,
        mouse: [f32; 2],
        scroll: [f32; 2],
    ) -> Result<()> {
        if let (Some(w), Some(h)) = (axes.get("uiWidth"), axes.get("uiHeight")) {
            self.viewport = Vec2::new(*w, *h).max(Vec2::ONE);
        }
        if let Err(err) = self.input(keys, Vec2::from(mouse) * self.viewport, scroll[1]) {
            eprintln!("Editor: {err:#}");
            self.status = format!("Edit refused: {err}");
        }
        self.keys.clone_from(keys);
        Ok(())
    }
    fn check_hot_reload(&mut self) -> Result<bool> {
        Ok(false)
    }
    fn snapshot(&self) -> WorldSnapshot {
        let mut snap = self.sim.render_snapshot();
        snap.camera = self.cam.clone();
        self.draw(&mut snap);
        snap
    }
    fn on_reset(&mut self) -> Result<()> {
        Ok(())
    }
    fn on_exit(&mut self) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests;

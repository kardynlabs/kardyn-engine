//! Target runtime capability validation for `kardyn validate --target desktop|web`.

use super::{Graph, Kind};
use anyhow::{Context, Result};
use kardyn_core::{ColliderShape, JointKind, RenderPrimitive, Scene};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, clap::ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    #[value(name = "desktop")]
    Desktop,
    #[value(name = "web")]
    Web,
}

impl Target {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Web => "web",
        }
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Severity {
    Error,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub(crate) struct Diagnostic {
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
    pub capability: &'static str,
    pub severity: Severity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    pub symbol: String,
    pub message: String,
    pub help: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct TargetReport {
    pub target: Target,
    pub compatible: bool,
    pub error_count: usize,
    pub diagnostics: Vec<Diagnostic>,
}

impl Graph<'_> {
    pub(crate) fn check_web_export(&self, entry: &Path) -> Result<()> {
        // Preserve the export behavior of older games. The full set of browser
        // diagnostics remains available through validate and doctor.
        let mut report = validate_target(self, Target::Web)?;
        report
            .diagnostics
            .retain(|d| matches!(d.capability, "planar_reflection" | "camera_fov"));
        if !report.diagnostics.is_empty() {
            report.compatible = false;
            report.error_count = report.diagnostics.len();
            anyhow::bail!("{}", format_failure(&self.relative(entry)?, &report));
        }
        Ok(())
    }

    pub(crate) fn check_mobile_export(&self, platform: &str) -> Result<()> {
        for (path, (scene, _)) in &self.scenes {
            if scene
                .lighting
                .as_ref()
                .is_some_and(|l| l.planar_reflection.is_some())
            {
                anyhow::bail!(
                    "{}: lighting.planar_reflection requires the desktop 3D renderer. Omit it for {platform} exports.",
                    self.relative(path)?
                );
            }
        }
        Ok(())
    }
}

pub(crate) fn validate_target(graph: &Graph<'_>, target: Target) -> Result<TargetReport> {
    let mut diagnostics = Vec::new();
    match target {
        Target::Desktop => {
            // Graph::discover has already verified every reachable scene, prefab,
            // decoded asset, and transpiled QuickJS module for native desktop runs.
        }
        Target::Web => {
            check_web_output_collisions(graph, &mut diagnostics)?;

            let mut scripts: BTreeMap<PathBuf, &str> = BTreeMap::new();
            for (scene_path, (scene, snapshot)) in &graph.scenes {
                let rel_scene = graph.relative(scene_path)?;
                check_web_scene(&rel_scene, scene, &mut diagnostics);
                for (script_path, source) in &snapshot.sources {
                    scripts
                        .entry(script_path.clone())
                        .or_insert(source.as_str());
                }
            }

            for (script_path, source) in scripts {
                let rel_script = graph.relative(&script_path)?;
                check_web_script(&script_path, &rel_script, source, &mut diagnostics)
                    .with_context(|| format!("analyzing target capabilities in {rel_script}"))?;
            }
        }
    }

    diagnostics.sort();
    diagnostics.dedup();
    let error_count = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .count();
    Ok(TargetReport {
        target,
        compatible: error_count == 0,
        error_count,
        diagnostics,
    })
}

pub(crate) fn format_failure(entry_scene: &str, report: &TargetReport) -> String {
    let noun = if report.error_count == 1 {
        "unsupported capability"
    } else {
        "unsupported capabilities"
    };
    let mut out = format!(
        "target validation failed for '{}' ({} {} in {}):",
        report.target, report.error_count, noun, entry_scene
    );
    for diag in &report.diagnostics {
        out.push_str("\n  - ");
        out.push_str(&diag.file);
        if let (Some(line), Some(col)) = (diag.line, diag.column) {
            out.push_str(&format!(":{line}:{col}"));
        }
        if let Some(loc) = &diag.location {
            out.push_str(&format!(" ({loc})"));
        }
        out.push_str(&format!(
            " [{}] {}: {}\n    help: {}",
            diag.capability, diag.symbol, diag.message, diag.help
        ));
    }
    out
}

fn check_web_output_collisions(graph: &Graph<'_>, out: &mut Vec<Diagnostic>) -> Result<()> {
    let mut staged = BTreeMap::new();
    for (path, node) in &graph.nodes {
        staged.insert(graph.relative(path)?, (path.as_path(), &node.kinds));
    }

    let mut descriptors: BTreeMap<String, String> = BTreeMap::new();
    let mut generated_js: BTreeMap<String, (PathBuf, String)> = BTreeMap::new();

    for (scene_path, (_, snapshot)) in &graph.scenes {
        let rel_scene = graph.relative(scene_path)?;
        let desc_rel = with_forward_ext(&rel_scene, "json");
        if let Some(prev) = descriptors.insert(desc_rel.clone(), rel_scene.clone())
            && prev != rel_scene
        {
            out.push(Diagnostic {
                file: rel_scene.clone(),
                line: None,
                column: None,
                capability: "web_output_collision",
                severity: Severity::Error,
                location: Some(format!("assets/{desc_rel}")),
                symbol: desc_rel,
                message: format!(
                    "web export compiles '{rel_scene}' and '{prev}' to the same JSON scene path"
                ),
                help: "Rename one of the scene files so each exported '.json' descriptor has a distinct path.".into(),
            });
        } else if desc_rel != rel_scene
            && let Some((_, kinds)) = staged.get(&desc_rel)
            && !kinds.contains(&Kind::Scene)
        {
            out.push(Diagnostic {
                file: rel_scene.clone(),
                line: None,
                column: None,
                capability: "web_output_collision",
                severity: Severity::Error,
                location: Some(format!("assets/{desc_rel}")),
                symbol: desc_rel.clone(),
                message: format!(
                    "web export compiles '{rel_scene}' to 'assets/{desc_rel}', which collides with project asset '{desc_rel}'"
                ),
                help: "Rename either the scene or the colliding '.json' asset before exporting for web.".into(),
            });
        }

        for src_path in snapshot.sources.keys() {
            let rel_src = graph.relative(src_path)?;
            let js_rel = with_forward_ext(&rel_src, "js");
            if let Some((prev_canon, prev_rel)) =
                generated_js.insert(js_rel.clone(), (src_path.clone(), rel_src.clone()))
            {
                if prev_canon != *src_path {
                    out.push(Diagnostic {
                        file: rel_src.clone(),
                        line: None,
                        column: None,
                        capability: "web_output_collision",
                        severity: Severity::Error,
                        location: Some(format!("assets/{js_rel}")),
                        symbol: js_rel,
                        message: format!(
                            "web export transpiles '{rel_src}' and '{prev_rel}' to the same JavaScript module path"
                        ),
                        help: "Give each script module a unique base name so transpiled '.js' outputs do not collide.".into(),
                    });
                }
            } else if js_rel != rel_src
                && let Some((existing_path, kinds)) = staged.get(&js_rel)
                && !kinds.contains(&Kind::Script)
                && *existing_path != src_path.as_path()
            {
                out.push(Diagnostic {
                    file: rel_src.clone(),
                    line: None,
                    column: None,
                    capability: "web_output_collision",
                    severity: Severity::Error,
                    location: Some(format!("assets/{js_rel}")),
                    symbol: js_rel.clone(),
                    message: format!(
                        "web export transpiles '{rel_src}' to 'assets/{js_rel}', which collides with existing file '{js_rel}'"
                    ),
                    help: "Rename one of the modules so transpiled '.js' output does not overwrite another project file.".into(),
                });
            }
        }
    }
    Ok(())
}

fn with_forward_ext(rel: &str, ext: &str) -> String {
    Path::new(rel)
        .with_extension(ext)
        .to_string_lossy()
        .replace('\\', "/")
}

fn check_web_scene(rel_scene: &str, scene: &Scene, out: &mut Vec<Diagnostic>) {
    if scene
        .lighting
        .as_ref()
        .and_then(|l| l.reflection_probe.as_ref())
        .is_some()
    {
        out.push(Diagnostic {
            file: rel_scene.to_owned(),
            line: None,
            column: None,
            capability: "reflection_probe",
            severity: Severity::Error,
            location: Some("lighting.reflection_probe".into()),
            symbol: "lighting.reflection_probe".into(),
            message: "box-projected local reflection probes require the desktop 3D renderer and are not supported on target 'web'".into(),
            help: "Validate and export for '--target desktop', or omit 'lighting.reflection_probe' for browser builds.".into(),
        });
    }

    if scene
        .lighting
        .as_ref()
        .and_then(|l| l.planar_reflection.as_ref())
        .is_some()
    {
        out.push(Diagnostic {
            file: rel_scene.to_owned(),
            line: None,
            column: None,
            capability: "planar_reflection",
            severity: Severity::Error,
            location: Some("lighting.planar_reflection".into()),
            symbol: "lighting.planar_reflection".into(),
            message: "planar reflections require the desktop 3D renderer and are not supported on target 'web'".into(),
            help: "Export with '--native', or omit 'lighting.planar_reflection' for browser builds.".into(),
        });
    }

    if let Some(pp) = &scene.post_process
        && !pp.decals.is_empty()
    {
        out.push(Diagnostic {
            file: rel_scene.to_owned(),
            line: None,
            column: None,
            capability: "projected_decals",
            severity: Severity::Error,
            location: Some("post_process.decals".into()),
            symbol: "post_process.decals".into(),
            message: "projected world decals require the desktop 3D decal pass and are not supported on target 'web'".into(),
            help: "Validate and export for '--target desktop', or remove 'post_process.decals' for browser builds.".into(),
        });
    }

    for entity in &scene.entities {
        let mut heightfield_parts = Vec::new();
        if let Some(collider) = &entity.collider
            && matches!(collider.shape, ColliderShape::Heightfield { .. })
        {
            heightfield_parts.push("collider.shape = \"heightfield\"");
        }
        if let Some(render) = &entity.render {
            if render.primitive == RenderPrimitive::Heightfield {
                heightfield_parts.push("render.primitive = \"heightfield\"");
            }
            if render.terrain.is_some() {
                heightfield_parts.push("render.terrain");
            }
        }
        if !heightfield_parts.is_empty() {
            out.push(Diagnostic {
                file: rel_scene.to_owned(),
                line: None,
                column: None,
                capability: "heightfield_terrain",
                severity: Severity::Error,
                location: Some(format!("entity '{}'", entity.name)),
                symbol: heightfield_parts.join(", "),
                message: "heightfield terrain colliders and elevation/slope terrain meshes require the desktop 3D runtime and are not supported on target 'web'".into(),
                help: "Validate and export for '--target desktop', or replace heightfield terrain with a glTF visual mesh and 'box' or 'plane' colliders.".into(),
            });
        }

        if entity.emitter.is_some() {
            out.push(Diagnostic {
                file: rel_scene.to_owned(),
                line: None,
                column: None,
                capability: "particle_emitter",
                severity: Severity::Error,
                location: Some(format!("entity '{}' emitter", entity.name)),
                symbol: "entities.emitter".into(),
                message: "persistent entity particle emitters are not simulated or rendered on target 'web'".into(),
                help: "Validate and export for '--target desktop', or trigger one-shot bursts from scripts with 'world.spawnParticles(...)'.".into(),
            });
        }

        if entity.trail.is_some() {
            out.push(Diagnostic {
                file: rel_scene.to_owned(),
                line: None,
                column: None,
                capability: "motion_trail",
                severity: Severity::Error,
                location: Some(format!("entity '{}' trail", entity.name)),
                symbol: "entities.trail".into(),
                message: "motion ribbon trails are not simulated or rendered on target 'web'".into(),
                help: "Validate and export for '--target desktop', or omit 'trail' on scene entities for browser builds.".into(),
            });
        }
    }

    for joint in &scene.joints {
        match joint.kind {
            JointKind::Cone => {
                out.push(Diagnostic {
                    file: rel_scene.to_owned(),
                    line: None,
                    column: None,
                    capability: "articulated_joint",
                    severity: Severity::Error,
                    location: Some(format!("joint '{}' kind", joint.name)),
                    symbol: "joint.kind = \"cone\"".into(),
                    message: "cone joints require desktop Jolt 3D articulation and are ignored by the browser physics solver".into(),
                    help: "Validate and export for '--target desktop', or use 'fixed', 'revolute', or 'distance' joints on target 'web'.".into(),
                });
            }
            JointKind::SwingTwist => {
                out.push(Diagnostic {
                    file: rel_scene.to_owned(),
                    line: None,
                    column: None,
                    capability: "articulated_joint",
                    severity: Severity::Error,
                    location: Some(format!("joint '{}' kind", joint.name)),
                    symbol: "joint.kind = \"swing_twist\"".into(),
                    message: "swing-twist joints require desktop Jolt 3D articulation and are ignored by the browser physics solver".into(),
                    help: "Validate and export for '--target desktop', or use 'fixed', 'revolute', or 'distance' joints on target 'web'.".into(),
                });
            }
            JointKind::Distance | JointKind::Revolute | JointKind::Fixed => {}
        }

        if joint.motor_speed.is_some() || joint.max_motor_torque.is_some() {
            out.push(Diagnostic {
                file: rel_scene.to_owned(),
                line: None,
                column: None,
                capability: "joint_motor",
                severity: Severity::Error,
                location: Some(format!("joint '{}'", joint.name)),
                symbol: "joint.motor_speed / joint.max_motor_torque".into(),
                message: "joint motors are not implemented in the browser physics solver".into(),
                help: "Validate and export for '--target desktop', or drive angular motion explicitly from scripts without joint motor fields.".into(),
            });
        }
    }
}

struct ScriptRule {
    method: &'static str,
    capability: &'static str,
    symbol: &'static str,
    message: &'static str,
    help: &'static str,
}

const WEB_SCRIPT_RULES: &[ScriptRule] = &[
    ScriptRule {
        method: "setTrail",
        capability: "motion_trail",
        symbol: "world.setTrail",
        message: "motion ribbon trails are not implemented in the browser runtime ('world.setTrail' is undefined on target 'web')",
        help: "Validate and export for '--target desktop', remove the trail call, or guard optional visual calls with 'typeof world.setTrail === \"function\"' or 'world.setTrail?.(...)'.",
    },
    ScriptRule {
        method: "setEmitter",
        capability: "particle_emitter",
        symbol: "world.setEmitter",
        message: "persistent entity particle emitters and lifetime curves are not implemented in the browser runtime ('world.setEmitter' is undefined on target 'web')",
        help: "Validate and export for '--target desktop', use one-shot 'world.spawnParticles(...)' bursts on web, or guard optional emitter calls with 'typeof world.setEmitter === \"function\"' or 'world.setEmitter?.(...)'.",
    },
    ScriptRule {
        method: "setCameraFov",
        capability: "camera_fov",
        symbol: "world.setCameraFov",
        message: "runtime field of view changes are not supported on target 'web'",
        help: "Set camera.fov_deg in the scene or guard world.setCameraFov?.(degrees) for web builds.",
    },
    ScriptRule {
        method: "setPostProcess",
        capability: "post_process_control",
        symbol: "world.setPostProcess",
        message: "runtime post-process and decal updates are not implemented in the browser runtime ('world.setPostProcess' is undefined on target 'web')",
        help: "Validate and export for '--target desktop', or guard optional post-process calls with 'typeof world.setPostProcess === \"function\"' or 'world.setPostProcess?.(...)'.",
    },
];

fn script_rule(name: &str) -> Option<&'static ScriptRule> {
    WEB_SCRIPT_RULES.iter().find(|r| r.method == name)
}

mod script;
use script::check_web_script;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn run_ts(src: &str) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        check_web_script(Path::new("script.ts"), "script.ts", src, &mut out).unwrap();
        out
    }

    #[test]
    fn ignores_comments_strings_templates_regexes_types_and_supported_web_apis() {
        let src = r#"
import type { PostProcessSpec, TrailDesc, WorldApi } from "./sdk/kardyn";

// w.setTrail("gauntlet", null);
/*
  w.setEmitter("torch", null);
  w.setPostProcess({ tonemap: true });
*/
type PostFn = WorldApi["setPostProcess"];
interface CustomShape {
  setTrail: TrailDesc | null;
  setEmitter: boolean;
  setPostProcess: PostProcessSpec;
}

const single = 'w.setTrail("gauntlet", null) and don\'t call w.setEmitter("a", null)';
const double = "world.setPostProcess({ tonemap: true }) \"w.setTrail\"";
const tmpl = `never call w.setTrail("a", null) or ${"w.setEmitter('a', null)"}`;
const re1 = /w\.setTrail|w\.setEmitter|w\.setPostProcess/g;
function setTrail() { return 1; }
const setEmitter = 42;
const literalObj = { setTrail: true, setEmitter, ["setPostProcess"]: 1 };
const list = ["setTrail", "setEmitter", "setPostProcess"];

export function onFixedUpdate(w: WorldApi) {
  if (single.length > 0) /w\.setPostProcess/.test(double);
  setTrail();
  w.orbitCamera("courier", { distance: 4 });
  w.moveThirdPerson("courier", { forward: 1 });
  w.setIK("courier", []);
  w.setAudioAuxEffect({ mode: "room", roomSize: 1 });
  w.log(single + double + tmpl + String(re1) + JSON.stringify(literalObj) + list[0]);
}
"#;
        let diags = run_ts(src);
        assert!(
            diags.is_empty(),
            "expected no false positives, got: {diags:#?}"
        );
    }

    #[test]
    fn catches_real_calls_template_interpolations_computed_strings_and_destructuring() {
        let src = r#"import type { WorldApi } from "./sdk/kardyn";
export function onFixedUpdate(w: WorldApi) {
  w.setTrail("gauntlet", null);
  const msg = `${w.setEmitter("torch", null)}`;
  w["setPostProcess"]({ tonemap: true });
  const { setTrail } = w;
  void msg;
  void setTrail;
}
"#;
        let diags = run_ts(src);
        let caps: Vec<(&str, Option<usize>)> =
            diags.iter().map(|d| (d.capability, d.line)).collect();
        assert_eq!(
            caps,
            vec![
                ("motion_trail", Some(3)),
                ("particle_emitter", Some(4)),
                ("post_process_control", Some(5)),
                ("motion_trail", Some(6)),
            ]
        );
    }

    #[test]
    fn respects_typeof_and_optional_chaining_guards() {
        let guarded_ok = r#"import type { WorldApi } from "./sdk/kardyn";
export function onFixedUpdate(w: WorldApi, name: string) {
  if (typeof w.setPostProcess === "function" && /^(slab|bunker)/.test(name)) {
    w.setPostProcess({ decals: [] });
  }
  w.setEmitter?.("lamp", null);
  typeof w.setTrail === "function" && w.setTrail("fist", null);
  if (typeof w.setPostProcess !== "function") return;
  w.setPostProcess({ tonemap: true });
}
"#;
        assert!(run_ts(guarded_ok).is_empty());

        let unguarded_or = r#"import type { WorldApi } from "./sdk/kardyn";
export function onFixedUpdate(w: WorldApi, force: boolean) {
  if (force || typeof w.setPostProcess === "function") {
    w.setPostProcess({ decals: [] });
  }
}
"#;
        let diags = run_ts(unguarded_or);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].capability, "post_process_control");
        assert_eq!(diags[0].line, Some(4));
    }
}

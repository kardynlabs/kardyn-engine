//! Project scaffolding command (`kardyn init`).

use anyhow::{Context, Result, bail};
use kardyn_core::PhysicsMode;
use std::path::Path;

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum ProjectTemplate {
    #[value(name = "top-down-2d")]
    TopDown2D,
    #[value(name = "signal-drift")]
    SignalDrift,
}

impl ProjectTemplate {
    fn cli_name(self) -> &'static str {
        match self {
            Self::TopDown2D => "top-down-2d",
            Self::SignalDrift => "signal-drift",
        }
    }
}

const SDK_DTS: &str = include_str!("../../../sdk/kardyn.d.ts");
const SKILL_GAME_DEV: &str = include_str!("../../../skills/kardyn-game-dev/SKILL.md");
const SKILL_MCP_TESTING: &str = include_str!("../../../skills/kardyn-mcp-testing/SKILL.md");
const SIGNAL_DRIFT_SCENE: &str = include_str!("../../../examples/signal-drift/scene.toml");
const SIGNAL_DRIFT_ARENA: &str = include_str!("../../../examples/signal-drift/arena.toml");
const SIGNAL_DRIFT_SUMMARY: &str = include_str!("../../../examples/signal-drift/summary.toml");
const SIGNAL_DRIFT_TITLE_TS: &str = include_str!("../../../examples/signal-drift/title.ts");
const SIGNAL_DRIFT_ARENA_TS: &str = include_str!("../../../examples/signal-drift/arena.ts");
const SIGNAL_DRIFT_SUMMARY_TS: &str = include_str!("../../../examples/signal-drift/summary.ts");
const SIGNAL_DRIFT_SHARED_TS: &str = include_str!("../../../examples/signal-drift/shared.ts");
const SIGNAL_DRIFT_REPLAY: &str = include_str!("../../../examples/signal-drift/replay.json");

const MCP_JSON: &str = r#"{
  "mcpServers": {
    "kardyn": {
      "command": "kardyn",
      "args": ["mcp"]
    }
  }
}
"#;

fn project_agents_md(project_name: &str) -> String {
    format!(
        r#"# {project_name} (Kardyn Project)

This game uses the Kardyn engine (`scene.toml` + TypeScript scripts against `sdk/kardyn.d.ts`).

## Bundled Agent Skills

Read these local skills before making gameplay, scene, or testing changes:
- `.agents/skills/kardyn-game-dev/SKILL.md` (scene schema, physics, lighting, TypeScript SDK, packaging)
- `.agents/skills/kardyn-mcp-testing/SKILL.md` (closed-loop testing and visual debugging via `kardyn mcp`)

## Fast Verification Loop

```sh
# Deterministic headless simulation and assertions
kardyn test --headless scene.toml

# Capture an offscreen PNG frame for visual review
kardyn capture scene.toml --ticks 60 --out preview.png

# Inspect structured JSON state
kardyn inspect scene.toml --ticks 60

# Interactive desktop window with hot reload and debug keys (F1-F6)
kardyn run scene.toml --window
```

## MCP Server

`.mcp.json` configures the local `kardyn mcp` stdio server (`inspect`, `step`, `capture`, `mutate`, `raycast`, `profile`, `determinism_diff`).
"#
    )
}

/// Install or refresh the bundled Kardyn agent skills, `.mcp.json`, and `AGENTS.md` in `dir`.
pub fn install_agent_skills(dir: &Path, project_name: Option<&str>, force: bool) -> Result<()> {
    let resolved_name = project_name
        .map(ToOwned::to_owned)
        .or_else(|| {
            dir.file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty() && *s != ".")
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| "kardyn-game".to_string());

    let skill_game_dev = dir.join(".agents/skills/kardyn-game-dev/SKILL.md");
    let skill_mcp = dir.join(".agents/skills/kardyn-mcp-testing/SKILL.md");
    let mcp_json = dir.join(".mcp.json");
    let agents_md = dir.join("AGENTS.md");

    if !force {
        let existing: Vec<String> = [&skill_game_dev, &skill_mcp, &mcp_json, &agents_md]
            .into_iter()
            .filter(|p| p.exists())
            .map(|p| p.display().to_string())
            .collect();
        if !existing.is_empty() {
            bail!(
                "refusing to overwrite existing agent file(s) (pass --force to overwrite): {}",
                existing.join(", ")
            );
        }
    }

    for path in [&skill_game_dev, &skill_mcp] {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
    }

    std::fs::write(&skill_game_dev, SKILL_GAME_DEV)?;
    std::fs::write(&skill_mcp, SKILL_MCP_TESTING)?;
    std::fs::write(&mcp_json, MCP_JSON)?;
    std::fs::write(&agents_md, project_agents_md(&resolved_name))?;
    Ok(())
}

fn signal_drift_readme(project_name: &str) -> String {
    format!(
        r#"# {project_name}

Starter multi-scene 2D arcade game built on Kardyn (`scene.toml`, `arena.toml`, `summary.toml`).

## 15-Minute Workflow

1. Run the game interactively with live hot reload:

```sh
kardyn run scene.toml --window
```

2. Make three starter edits that keep the bundled 420-tick victory replay passing:
   - In `title.ts`, change the heading passed to `backdrop` to `"NEON RELAY"`.
   - In `shared.ts`, tune the RGBA color palette (`ice`, `mint`, `gold`, `coral`).
   - In `arena.ts`, shorten `dashCooldown` from `72` to `54`.

3. Check every scene and script impacted by your `shared.ts` edit:

```sh
kardyn validate . --affected-by shared.ts --json
```

4. Run the deterministic 420-tick headless replay and inspect the summary HUD (`SIGNAL LOCKED`, `Score: 878`):

```sh
kardyn test --headless scene.toml --replay replay.json
kardyn inspect scene.toml --ticks 420 --replay replay.json
```

5. Export a standalone browser build:

```sh
kardyn export --web . --out dist --force
```

6. Optional physics and layout tuning: after your first export works, adjust `step`, `dashDuration`, the dash multiplier, drone patrols in `arena.ts`, or `stations` in `shared.ts`. Record a separate `custom-replay.json` with `kardyn run scene.toml --window --record custom-replay.json` so `replay.json` stays intact, then verify both with a `--ticks` value long enough to reach the summary screen (for example `--ticks 900`):

```sh
kardyn test --headless scene.toml --ticks 900 --replay custom-replay.json
kardyn inspect scene.toml --ticks 900 --replay custom-replay.json
```

## Project Files

- `scene.toml` and `title.ts`: Title and settings screen.
- `arena.toml` and `arena.ts`: Bounded 2D arena with WASD/arrow movement, `Space` dash, `P` pause menu, five collectibles, and two patrolling drones.
- `summary.toml` and `summary.ts`: Run summary screen with score, tick count, hit count, and persistent best score.
- `shared.ts`: Shared stations, colors, settings helpers, and HUD utilities.
- `replay.json`: Deterministic 420-tick input log exercising the full title, arena, pause, and summary loop.
"#
    )
}

pub fn scaffold_project(
    dir: &Path,
    mode: PhysicsMode,
    template: Option<ProjectTemplate>,
    name: Option<&str>,
    force: bool,
) -> Result<()> {
    if let Some(tpl) = template
        && mode != PhysicsMode::Mode2D
    {
        bail!(
            "--template {} requires --mode 2d (or omit --mode)",
            tpl.cli_name()
        );
    }
    let project_name = name
        .map(ToOwned::to_owned)
        .or_else(|| {
            dir.file_name()
                .and_then(|n| n.to_str())
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| "kardyn-game".to_string());

    let mut targets = vec![
        dir.join("scene.toml"),
        dir.join("tsconfig.json"),
        dir.join("sdk/kardyn.d.ts"),
        dir.join("AGENTS.md"),
        dir.join(".mcp.json"),
        dir.join(".agents/skills/kardyn-game-dev/SKILL.md"),
        dir.join(".agents/skills/kardyn-mcp-testing/SKILL.md"),
    ];
    match template {
        Some(ProjectTemplate::SignalDrift) => {
            targets.extend([
                dir.join("arena.toml"),
                dir.join("summary.toml"),
                dir.join("title.ts"),
                dir.join("arena.ts"),
                dir.join("summary.ts"),
                dir.join("shared.ts"),
                dir.join("replay.json"),
                dir.join("README.md"),
            ]);
        }
        Some(ProjectTemplate::TopDown2D) => {
            targets.push(dir.join("script.ts"));
            targets.push(dir.join("replay.json"));
        }
        None => {
            targets.push(dir.join("script.ts"));
        }
    }
    if !force {
        let existing: Vec<String> = targets
            .iter()
            .filter(|p| p.exists())
            .map(|p| p.display().to_string())
            .collect();
        if !existing.is_empty() {
            bail!(
                "refusing to overwrite existing file(s) (pass --force to overwrite): {}",
                existing.join(", ")
            );
        }
    }

    std::fs::create_dir_all(dir.join("sdk"))
        .with_context(|| format!("failed to create {}", dir.display()))?;

    crate::fingerprint::initialize(dir)?;
    std::fs::write(dir.join("sdk/kardyn.d.ts"), SDK_DTS)?;
    std::fs::write(
        dir.join("tsconfig.json"),
        r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ESNext",
    "moduleResolution": "Bundler",
    "strict": true,
    "noEmit": true
  },
  "include": ["*.ts", "sdk/**/*.d.ts"]
}
"#,
    )?;

    if let Some(ProjectTemplate::SignalDrift) = template {
        let quoted_name = serde_json::to_string(&project_name)?;
        let rewrite_sdk =
            |src: &str| src.replace("from \"../../sdk/kardyn\"", "from \"./sdk/kardyn\"");
        let scene_toml = SIGNAL_DRIFT_SCENE.replacen(
            "name = \"signal-drift\"",
            &format!("name = {quoted_name}"),
            1,
        );
        let replay_json = SIGNAL_DRIFT_REPLAY.replacen(
            "\"scene\": \"signal-drift\"",
            &format!("\"scene\": {quoted_name}"),
            1,
        );
        std::fs::write(dir.join("scene.toml"), scene_toml)?;
        std::fs::write(dir.join("arena.toml"), SIGNAL_DRIFT_ARENA)?;
        std::fs::write(dir.join("summary.toml"), SIGNAL_DRIFT_SUMMARY)?;
        std::fs::write(dir.join("title.ts"), rewrite_sdk(SIGNAL_DRIFT_TITLE_TS))?;
        std::fs::write(dir.join("arena.ts"), rewrite_sdk(SIGNAL_DRIFT_ARENA_TS))?;
        std::fs::write(dir.join("summary.ts"), rewrite_sdk(SIGNAL_DRIFT_SUMMARY_TS))?;
        std::fs::write(dir.join("shared.ts"), rewrite_sdk(SIGNAL_DRIFT_SHARED_TS))?;
        std::fs::write(dir.join("replay.json"), replay_json)?;
        std::fs::write(dir.join("README.md"), signal_drift_readme(&project_name))?;
        install_agent_skills(dir, Some(&project_name), force)?;
        return Ok(());
    }

    let (scene_toml, script_ts) = if let Some(ProjectTemplate::TopDown2D) = template {
        let replay = serde_json::json!({
            "scene": project_name, "seed": 1, "fixed_dt": 0.016666668,
            "frames": [
                {"tick": 1, "keys_down": ["KeyD"]},
                {"tick": 31, "keys_down": ["ArrowUp"]},
                {"tick": 61, "keys_down": []}
            ]
        });
        std::fs::write(dir.join("replay.json"), serde_json::to_vec_pretty(&replay)?)?;
        (
            include_str!("../templates/top-down-2d/scene.toml")
                .replace("__PROJECT_NAME__", &serde_json::to_string(&project_name)?),
            include_str!("../templates/top-down-2d/script.ts"),
        )
    } else {
        match mode {
            PhysicsMode::Mode2D => (
                format!(
                    r#"[scene]
name = "{project_name}"
mode = "2d"
fixed_dt = 0.016666668
gravity = [0.0, -9.81, 0.0]
seed = 1
background = [0.07, 0.09, 0.14, 1.0]
default_ticks = 120

[camera]
position = [0.0, 1.0, 10.0]
target = [0.0, 1.0, 0.0]
ortho_height = 8.0

[[scripts]]
path = "script.ts"

[[entities]]
name = "floor"
[entities.transform]
position = [0.0, -1.5, 0.0]
[entities.body]
body_type = "static"
friction = 0.5
restitution = 0.6
[entities.collider]
shape = "plane"
normal = [0.0, 1.0, 0.0]
half_extent = 12.0
[entities.render]
primitive = "plane"
color = [0.24, 0.30, 0.40, 1.0]

[[entities]]
name = "player"
tags = ["player"]
[entities.transform]
position = [0.0, 2.5, 0.0]
[entities.body]
body_type = "dynamic"
mass = 1.0
friction = 0.3
restitution = 0.65
[entities.collider]
shape = "circle"
radius = 0.5
[entities.render]
primitive = "circle"
color = [0.95, 0.42, 0.28, 1.0]
"#
                ),
                r#"import type { CollisionEvent, WorldApi } from "./sdk/kardyn";

let hits: number = 0;

export function onInit(world: WorldApi): void {
  const player = world.getEntity("player");
  world.assert(player !== null, "player entity must exist");
  world.log("init complete");
}

export function onFixedUpdate(world: WorldApi, _dt: number): void {
  const moveX = world.input.axis("horizontal");
  if (moveX !== 0) {
    world.applyImpulse("player", moveX * 0.25, 0, 0);
  }
  if (world.input.wasKeyPressed("Space")) {
    world.applyImpulse("player", 0, 5.5, 0);
  }
  const player = world.getEntity("player");
  world.assert(player !== null && player.position.y > -2.0, "player stayed above floor");
  if (world.isTest && world.tick === 120) {
    world.assert(hits >= 1, `expected >= 1 floor hit, got ${hits}`);
  }
}

export function onCollision(world: WorldApi, event: CollisionEvent): void {
  hits += 1;
  if (hits <= 3) {
    world.log(`collision ${event.entityA}<->${event.entityB} at tick ${event.tick}`);
  }
}
"#,
            ),
            PhysicsMode::Mode3D => (
                format!(
                    r#"[scene]
name = "{project_name}"
mode = "3d"
fixed_dt = 0.016666668
gravity = [0.0, -9.81, 0.0]
seed = 1
background = [0.09, 0.12, 0.18, 1.0]
default_ticks = 120

[camera]
position = [4.5, 3.5, 6.0]
target = [0.0, 1.0, 0.0]
fov_deg = 45.0

[lighting]
direction = [0.45, 0.85, 0.55]
color = [1.0, 0.96, 0.90]
intensity = 1.25
shadows = true

[[scripts]]
path = "script.ts"

[[entities]]
name = "floor"
[entities.transform]
position = [0.0, 0.0, 0.0]
[entities.body]
body_type = "static"
friction = 0.6
restitution = 0.2
[entities.collider]
shape = "plane"
normal = [0.0, 1.0, 0.0]
half_extent = 20.0
[entities.render]
primitive = "plane"
color = [0.34, 0.38, 0.45, 1.0]
roughness = 0.85

[[entities]]
name = "crate"
tags = ["prop"]
[entities.transform]
position = [0.0, 2.5, 0.0]
[entities.body]
body_type = "dynamic"
mass = 1.5
friction = 0.5
restitution = 0.2
[entities.collider]
shape = "box"
half_extents = [0.5, 0.5, 0.5]
[entities.render]
primitive = "box"
color = [0.90, 0.55, 0.24, 1.0]
metallic = 0.1
roughness = 0.45
"#
                ),
                r#"import type { CollisionEvent, WorldApi } from "./sdk/kardyn";

let contacts: number = 0;

export function onInit(world: WorldApi): void {
  world.assert(world.getEntity("crate") !== null, "crate entity must exist");
  world.log("3d scene initialized");
}

export function onFixedUpdate(world: WorldApi, _dt: number): void {
  const crate = world.getEntity("crate");
  world.assert(crate !== null && crate.position.y >= -0.05, "crate stayed above floor");
  if (world.isTest && world.tick === 120) {
    world.assert(contacts >= 1, "expected crate to contact floor");
  }
}

export function onCollision(world: WorldApi, event: CollisionEvent): void {
  contacts += 1;
  if (contacts <= 3) {
    world.log(`contact ${event.entityA}<->${event.entityB} at tick ${event.tick}`);
  }
}
"#,
            ),
        }
    };

    std::fs::write(dir.join("scene.toml"), scene_toml)?;
    std::fs::write(dir.join("script.ts"), script_ts)?;
    install_agent_skills(dir, Some(&project_name), force)?;
    Ok(())
}

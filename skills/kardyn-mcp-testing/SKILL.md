---
name: kardyn-mcp-testing
description: Drive the Kardyn stdio MCP server (kardyn mcp) and headless CLI tools to test scenes, inject inputs, capture offscreen screenshots, profile performance, verify bit-exact determinism, and debug gameplay or rendering regressions.
---

# Kardyn MCP and Headless Testing

Kardyn ships a built-in stdio JSON-RPC 2.0 MCP server (`kardyn mcp`) designed for closed-loop agent testing and visual debugging without opening a window.

## Starting the MCP Server

Register `kardyn` as a stdio MCP server in your agent client:

```json
{
  "command": "kardyn",
  "args": ["mcp"]
}
```

Protocol: JSON-RPC 2.0 over newline-delimited stdin/stdout (`initialize`, `ping`, `tools/list`, `tools/call`).

## Available MCP Tools

| Tool | Required Args | Optional Args | Purpose |
| --- | --- | --- | --- |
| `inspect` | `scene` | `ticks`, `reset` | Read session state (tick, entities, lights, post-process, debug lines, audio, logs). Non-destructive when `ticks` is omitted. |
| `step` | `scene` | `ticks` (default 1), `reset`, `replay`, `keys_down`, `axes` | Advance the persistent session by `N` fixed ticks with optional key/axis input or replay log. |
| `capture` | `scene`, `out` | `ticks`, `reset`, `width` (800), `height` (600) | Render the active session (or an ephemeral stepped view when `ticks` is set) to an offscreen PNG via `wgpu`. |
| `mutate` | `scene`, `op` | `entity`, `value`, `spec` | Live-mutate the session: `set_position`, `set_velocity`, `apply_impulse`, `spawn_entity`, `despawn_entity`, `reload_scripts`. |
| `raycast` | `scene`, `origin`, `direction` | `max_distance` (50.0) | Cast a physics ray into the active session and return the closest hit (`entity`, `point`, `normal`, `distance`). |
| `profile` | `scene` | `ticks` (default 120), `replay` | Run an isolated pass and return per-subsystem timing (`script_ms`, `physics_ms`, ticks/sec). |
| `determinism_diff` | `scene` | `ticks`, `replay` | Run two independent passes and report bit-exact parity or the first tick and field that diverged. |

## Session Semantics (Important)

- **Sessions are keyed by `scene` path.** Calling `step` advances the active session in memory.
- **Transactional rollback on failure:** If a `step` batch fails mid-batch (for example a script exception or assertion failure), the session rolls back cleanly to its state and snapshotted scripts before that batch.
- **Ephemeral vs persistent calls:** Calling `inspect` or `capture` with `ticks` (or `reset: true`) evaluates an ephemeral view without corrupting an existing stepped session.
- **Explicit mutation errors:** `mutate` returns `isError: true` on missing entities, invalid vector lengths, NaN/Inf numbers, or velocity/impulse operations on static bodies.
- **Hot reload over MCP:** After editing a `.ts` file on disk, call `mutate` with `op: "reload_scripts"`. If the edited script has a syntax error, the previous working hooks remain intact.

## Recommended Agent Verification Loop

1. **Baseline determinism check:**
   Call `determinism_diff` on the scene (with `replay` if applicable). Fix any non-determinism before debugging gameplay.
2. **Step and inspect physics/state:**
   Call `step` with `keys_down` (for example `["KeyD", "Space"]`) or `axes`, then `inspect` to verify entity positions, velocities, tags, and `world.state`.
3. **Verify sightlines and geometry with `raycast`:**
   Cast rays from camera or character origins to confirm colliders (including `trimesh` and `convex_hull`) align with rendered meshes.
4. **Capture and inspect visuals:**
   Call `capture` at key ticks (initial frame, mid-action, end state) and inspect the PNGs for framing, shadows, clipping, lighting exposure, and HUD readability.
5. **Profile regressions:**
   Call `profile` before and after heavy scene or physics changes to ensure script and physics budgets stay fast.
6. **Lock in a regression replay:**
   Save reproducible inputs in a JSON replay file and verify via CLI:
   ```sh
   kardyn test --headless path/to/scene.toml --replay path/to/replay.json
   ```

## CLI Equivalents for CI and Shell Scripts

When MCP is not attached, every verification step has a direct CLI equivalent:

```sh
kardyn test --headless path/to/scene.toml [--replay path/to/replay.json]
kardyn inspect path/to/scene.toml --ticks 60
kardyn capture path/to/scene.toml --ticks 60 --width 800 --height 600 --out frame.png
kardyn profile path/to/scene.toml --ticks 240
kardyn run path/to/scene.toml --ticks 120 --audio-out mix.wav
kardyn video path/to/scene.toml --ticks 180 --fps 60 --out clip.mp4
```

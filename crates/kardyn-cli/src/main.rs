//! Kardyn headless and interactive CLI + MCP server entrypoint.

mod init;
mod mcp;
mod sim;

use anyhow::{bail, Result};
use clap::{Parser, Subcommand, ValueEnum};
use kardyn_core::{mix_events_pcm, write_wav_mono_i16, InputLog, PhysicsMode};
use kardyn_render::{run_windowed, HeadlessRenderer, WindowConfig};
use sim::{InteractiveHost, Simulation};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "kardyn", version = kardyn_core::VERSION, about = "Headless-first 2D and 3D game engine CLI")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum InitMode {
    #[value(name = "2d")]
    Mode2D,
    #[value(name = "3d")]
    Mode3D,
}

#[derive(Subcommand)]
enum Command {
    /// Run a scene headlessly or in an interactive window (with hot reload and optional recording).
    Run {
        scene: PathBuf,
        #[arg(long)]
        ticks: Option<u64>,
        /// Open an interactive window with live input and hot reload.
        #[arg(long)]
        window: bool,
        /// Replay a recorded JSON input log during execution.
        #[arg(long)]
        replay: Option<PathBuf>,
        /// Record live inputs to a JSON file (used with --window).
        #[arg(long)]
        record: Option<PathBuf>,
        /// Optional path to render triggered audio events to a mono WAV file.
        #[arg(long)]
        audio_out: Option<PathBuf>,
        #[arg(long, default_value_t = 1024)]
        width: u32,
        #[arg(long, default_value_t = 768)]
        height: u32,
    },
    /// Execute a scene headlessly, run script assertions, and check determinism.
    Test {
        /// Run without opening a window.
        #[arg(long)]
        headless: bool,
        scene: PathBuf,
        #[arg(long)]
        ticks: Option<u64>,
        /// Replay a recorded JSON input log during the test.
        #[arg(long)]
        replay: Option<PathBuf>,
        /// Skip second-pass determinism comparison.
        #[arg(long)]
        no_determinism_check: bool,
    },
    /// Step a scene and capture an offscreen PNG frame via wgpu.
    Capture {
        scene: PathBuf,
        #[arg(long)]
        ticks: Option<u64>,
        /// Optional JSON input log to replay before capturing.
        #[arg(long)]
        replay: Option<PathBuf>,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, default_value_t = 800)]
        width: u32,
        #[arg(long, default_value_t = 600)]
        height: u32,
    },
    /// Step a scene and print structured JSON state.
    Inspect {
        scene: PathBuf,
        #[arg(long)]
        ticks: Option<u64>,
        #[arg(long)]
        replay: Option<PathBuf>,
    },
    /// Profile a scene for N ticks and report script vs physics timings.
    Profile {
        scene: PathBuf,
        #[arg(long, default_value_t = 300)]
        ticks: u64,
        #[arg(long)]
        replay: Option<PathBuf>,
    },
    /// Scaffold a new Kardyn project directory with scene, script, tsconfig, and SDK types.
    Init {
        dir: PathBuf,
        #[arg(long, value_enum, default_value_t = InitMode::Mode2D)]
        mode: InitMode,
        #[arg(long)]
        name: Option<String>,
    },
    /// Start a stdio JSON-RPC MCP server exposing inspect, step, capture, mutate, raycast, profile, and determinism_diff.
    Mcp,
}

fn load_sim_with_replay(scene: &PathBuf, replay: Option<&PathBuf>) -> Result<Simulation> {
    let mut sim = Simulation::from_scene_file(scene)?;
    if let Some(rp) = replay {
        let log = InputLog::from_file(rp)?;
        sim = sim.with_replay(log);
    }
    Ok(sim)
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Command::Run {
            scene,
            ticks,
            window,
            replay,
            record,
            audio_out,
            width,
            height,
        } => {
            if window {
                let mut sim = load_sim_with_replay(&scene, replay.as_ref())?;
                if record.is_some() {
                    sim.enable_recording();
                }
                let snap = sim.snapshot();
                let asset_root = sim.base_dir().to_path_buf();
                let cfg = WindowConfig {
                    title: format!("Kardyn - {}", snap.scene_name),
                    width,
                    height,
                    asset_root: Some(asset_root),
                };
                let host = InteractiveHost::new(scene, sim, record);
                run_windowed(cfg, host)?;
                return Ok(());
            }

            let mut sim = load_sim_with_replay(&scene, replay.as_ref())?;
            let n = ticks.unwrap_or_else(|| sim.default_ticks());
            sim.step_ticks(n)?;
            let snap = sim.snapshot();
            println!(
                "scene={} mode={:?} ticks={} elapsed={:.3}s entities={} collisions={} audio={}",
                snap.scene_name,
                snap.mode,
                snap.tick,
                snap.elapsed_secs,
                snap.entities.len(),
                sim.total_collisions(),
                snap.audio_events.len()
            );
            for line in &snap.logs {
                println!("  [script] {line}");
            }
            if let Some(wav_path) = audio_out {
                let pcm = mix_events_pcm(
                    22050,
                    sim.fixed_dt(),
                    snap.tick,
                    &sim.audio_clips(),
                    &snap.audio_events,
                );
                write_wav_mono_i16(&wav_path, 22050, &pcm)?;
                println!("Wrote mixed audio ({} samples) to {}", pcm.len(), wav_path.display());
            }
        }
        Command::Test {
            headless,
            scene,
            ticks,
            replay,
            no_determinism_check,
        } => {
            if !headless {
                bail!("windowed test mode is not implemented; pass --headless");
            }
            let mut sim_a = load_sim_with_replay(&scene, replay.as_ref())?;
            let n = ticks.unwrap_or_else(|| sim_a.default_ticks());
            sim_a.step_ticks(n)?;
            let snap_a = sim_a.snapshot();

            if !no_determinism_check {
                let mut sim_b = load_sim_with_replay(&scene, replay.as_ref())?;
                sim_b.step_ticks(n)?;
                let snap_b = sim_b.snapshot();
                if snap_a != snap_b {
                    bail!("determinism check failed: two identical runs diverged after {n} ticks");
                }
            }

            println!(
                "PASS {} ({:?}, {} ticks, {} collisions, {} audio, deterministic={})",
                snap_a.scene_name,
                snap_a.mode,
                snap_a.tick,
                sim_a.total_collisions(),
                snap_a.audio_events.len(),
                !no_determinism_check
            );
            for line in &snap_a.logs {
                println!("  [script] {line}");
            }
        }
        Command::Capture {
            scene,
            ticks,
            replay,
            out,
            width,
            height,
        } => {
            let mut sim = load_sim_with_replay(&scene, replay.as_ref())?;
            let n = ticks.unwrap_or_else(|| sim.default_ticks());
            sim.step_ticks(n)?;
            let snap = sim.snapshot();
            let cam = sim.camera();
            let asset_root = sim.base_dir().to_path_buf();

            let mut renderer = HeadlessRenderer::new()?;
            renderer.render_to_png(&snap, &cam, width, height, Some(&asset_root), &out)?;
            println!(
                "Captured {} ({}x{}, tick {}) to {}",
                snap.scene_name,
                width,
                height,
                snap.tick,
                out.display()
            );
        }
        Command::Inspect {
            scene,
            ticks,
            replay,
        } => {
            let mut sim = load_sim_with_replay(&scene, replay.as_ref())?;
            let n = ticks.unwrap_or(0);
            sim.step_ticks(n)?;
            let snap = sim.snapshot();
            println!("{}", serde_json::to_string_pretty(&snap)?);
        }
        Command::Profile {
            scene,
            ticks,
            replay,
        } => {
            let mut sim = load_sim_with_replay(&scene, replay.as_ref())?;
            let stats = sim.profile_ticks(ticks)?;
            println!("{}", serde_json::to_string_pretty(&stats)?);
        }
        Command::Init { dir, mode, name } => {
            let pm = match mode {
                InitMode::Mode2D => PhysicsMode::Mode2D,
                InitMode::Mode3D => PhysicsMode::Mode3D,
            };
            init::scaffold_project(&dir, pm, name.as_deref())?;
            println!("Initialized Kardyn ({:?}) project in {}", pm, dir.display());
        }
        Command::Mcp => {
            mcp::run_mcp_stdio()?;
        }
    }

    Ok(())
}

//! Kardyn headless CLI and MCP server entrypoint.

mod mcp;
mod sim;

use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use kardyn_render::HeadlessRenderer;
use sim::Simulation;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "kardyn", version = kardyn_core::VERSION, about = "Headless-first 2D and 3D game engine CLI")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run a scene for a fixed number of ticks and print a summary.
    Run {
        scene: PathBuf,
        #[arg(long)]
        ticks: Option<u64>,
    },
    /// Execute a scene headlessly, run script assertions, and check determinism.
    Test {
        /// Run without opening a window.
        #[arg(long)]
        headless: bool,
        scene: PathBuf,
        #[arg(long)]
        ticks: Option<u64>,
        /// Skip second-pass determinism comparison.
        #[arg(long)]
        no_determinism_check: bool,
    },
    /// Step a scene and capture an offscreen PNG frame via wgpu.
    Capture {
        scene: PathBuf,
        #[arg(long)]
        ticks: Option<u64>,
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
    },
    /// Start a stdio JSON-RPC MCP server exposing inspect, step, and capture.
    Mcp,
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Command::Run { scene, ticks } => {
            let mut sim = Simulation::from_scene_file(&scene)?;
            let n = ticks.unwrap_or_else(|| sim.default_ticks());
            sim.step_ticks(n)?;
            let snap = sim.snapshot();
            println!(
                "scene={} mode={:?} ticks={} elapsed={:.3}s entities={} collisions={}",
                snap.scene_name,
                snap.mode,
                snap.tick,
                snap.elapsed_secs,
                snap.entities.len(),
                sim.total_collisions()
            );
            for line in &snap.logs {
                println!("  [script] {line}");
            }
        }
        Command::Test {
            headless,
            scene,
            ticks,
            no_determinism_check,
        } => {
            if !headless {
                bail!("windowed test mode is not implemented yet; pass --headless");
            }
            let mut sim_a = Simulation::from_scene_file(&scene)?;
            let n = ticks.unwrap_or_else(|| sim_a.default_ticks());
            sim_a.step_ticks(n)?;
            let snap_a = sim_a.snapshot();

            if !no_determinism_check {
                let mut sim_b = Simulation::from_scene_file(&scene)?;
                sim_b.step_ticks(n)?;
                let snap_b = sim_b.snapshot();
                if snap_a != snap_b {
                    bail!("determinism check failed: two identical runs diverged after {n} ticks");
                }
            }

            println!(
                "PASS {} ({:?}, {} ticks, {} collisions, deterministic={})",
                snap_a.scene_name,
                snap_a.mode,
                snap_a.tick,
                sim_a.total_collisions(),
                !no_determinism_check
            );
            for line in &snap_a.logs {
                println!("  [script] {line}");
            }
        }
        Command::Capture {
            scene,
            ticks,
            out,
            width,
            height,
        } => {
            let mut sim = Simulation::from_scene_file(&scene)?;
            let n = ticks.unwrap_or_else(|| sim.default_ticks());
            sim.step_ticks(n)?;
            let snap = sim.snapshot();
            let cam = sim.camera();

            let renderer = HeadlessRenderer::new()?;
            renderer.render_to_png(&snap, &cam, width, height, &out)?;
            println!(
                "Captured {} ({}x{}, tick {}) to {}",
                snap.scene_name,
                width,
                height,
                snap.tick,
                out.display()
            );
        }
        Command::Inspect { scene, ticks } => {
            let mut sim = Simulation::from_scene_file(&scene)?;
            let n = ticks.unwrap_or(0);
            sim.step_ticks(n)?;
            let snap = sim.snapshot();
            println!("{}", serde_json::to_string_pretty(&snap)?);
        }
        Command::Mcp => {
            mcp::run_mcp_stdio()?;
        }
    }

    Ok(())
}

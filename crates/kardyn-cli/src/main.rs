//! Kardyn headless and interactive CLI + MCP server entrypoint.

mod bench;
mod bench_memory;
mod bench_profile;
mod compare;
mod editor;
mod export_mobile;
mod export_native;
mod export_web;
mod fingerprint;
mod host;
mod import;
mod init;
mod mcp;
mod package;
mod project;
#[cfg(test)]
mod public_contract;
mod publication;
mod scene_write;
mod telemetry;
mod upgrade;
mod video;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use kardyn_core::{InputLog, PhysicsMode, mix_events_stereo_pcm, write_wav_stereo_i16};
use kardyn_render::{HeadlessRenderer, WindowConfig, run_windowed};
use kardyn_runtime::{InteractiveHost, SaveStorage, Simulation, SimulationConfig};
use std::path::{Path, PathBuf};

#[global_allocator]
static ALLOCATOR: bench_memory::TrackingAllocator = bench_memory::TrackingAllocator::new();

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
enum SkillsAction {
    /// Install bundled Kardyn agent skills (.agents/skills/), .mcp.json, and AGENTS.md into a project directory.
    Install {
        /// Target project directory (defaults to current directory).
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// Overwrite existing skill or config files.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand)]
enum Command {
    /// Export a desktop binary, browser game or native mobile project.
    Export(export_native::ExportOptions),
    /// Validate a scene, its declared dependencies, and optional target compatibility without running gameplay.
    Validate(project::Options),
    /// Check the dependency graph, project identity and SDK without writing any files.
    Doctor(project::doctor::Options),
    /// Print the TypeScript declarations embedded in this CLI to stdout.
    Sdk,
    /// Preview or apply a project metadata migration. Never changes the project UUID.
    Upgrade(upgrade::Options),
    /// Host a 60 Hz script input session over WebSocket and UDP on a trusted network.
    Host(host::Options),
    /// Check a packaged game's files and compare its packaging executable.
    Verify(fingerprint::Verify),
    /// Add a persistent UUID to an existing project, or print its current ID.
    ProjectId {
        #[arg(default_value = ".")]
        dir: PathBuf,
    },
    /// Manage development analytics and inspect pending events.
    Telemetry {
        #[command(subcommand)]
        action: telemetry::Action,
    },
    #[command(hide = true)]
    SendTelemetry,
    /// Run a scene headlessly or in an interactive window (with hot reload and optional recording/replay).
    Run {
        scene: PathBuf,
        #[arg(long)]
        ticks: Option<u64>,
        /// Open an interactive window with live input and hot reload.
        #[arg(long)]
        window: bool,
        /// Edit scene transforms in a native window without running gameplay.
        #[arg(long, conflicts_with_all = ["ticks", "replay", "record", "audio_out"])]
        editor: bool,
        /// Share saves and preferences across scenes. Ignored for recording and replay.
        #[arg(long)]
        save_dir: Option<PathBuf>,
        /// Override the OS window title.
        #[arg(long)]
        window_title: Option<String>,
        /// Replay a recorded JSON input log during execution.
        #[arg(long)]
        replay: Option<PathBuf>,
        /// Record live inputs with in-memory saves and preferences (requires --window).
        #[arg(long)]
        record: Option<PathBuf>,
        /// Optional path to render triggered audio events to a stereo WAV file (headless only).
        #[arg(long)]
        audio_out: Option<PathBuf>,
        /// Disable real-time audio device playback in --window mode.
        #[arg(long)]
        mute: bool,
        #[arg(long, default_value_t = 1024)]
        width: u32,
        #[arg(long, default_value_t = 768)]
        height: u32,
    },
    /// Execute a scene headlessly, run script assertions, and check per-tick bit-exact determinism.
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
        /// Skip second-pass per-tick determinism comparison.
        #[arg(long)]
        no_determinism_check: bool,
    },
    /// Step a scene and capture an offscreen PNG frame via wgpu.
    Capture {
        /// Include collider and joint geometry, one-tick velocities and contact normals.
        #[arg(long)]
        physics_debug: bool,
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
        #[command(flatten)]
        comparison: compare::Options,
    },
    /// Render a deterministic scene animation to video (.mp4, .webm, .mov, .mkv, .gif) or PNG sequence (.png).
    Video {
        scene: PathBuf,
        /// Output file path (.mp4, .webm, .mov, .mkv, .gif, or .png for frame sequence).
        #[arg(long)]
        out: PathBuf,
        /// Number of simulation ticks to render (mutually exclusive with --duration).
        #[arg(long)]
        ticks: Option<u64>,
        /// Duration in simulated seconds to render (mutually exclusive with --ticks).
        #[arg(long)]
        duration: Option<f64>,
        /// Simulation tick to begin capturing video frames.
        #[arg(long, default_value_t = 0)]
        start_tick: u64,
        /// Output video frame rate (defaults to the scene's fixed tick rate).
        #[arg(long)]
        fps: Option<u32>,
        #[arg(long, default_value_t = 800)]
        width: u32,
        #[arg(long, default_value_t = 600)]
        height: u32,
        /// Optional JSON input log to replay while rendering video.
        #[arg(long)]
        replay: Option<PathBuf>,
        /// Omit muxed audio even when the scene emits audio events.
        #[arg(long)]
        no_audio: bool,
        /// Quality factor for H.264 / VP9 encoding (0=lossless, 18=high quality, 51=lowest).
        #[arg(long, default_value_t = 18)]
        crf: u8,
    },
    /// Report competing state writes and melee requests in an isolated simulation.
    OrderCheck {
        scene: PathBuf,
        #[arg(long, default_value_t = 120)]
        ticks: u64,
        #[arg(long)]
        replay: Option<PathBuf>,
    },
    /// Step a scene and print structured JSON state.
    Inspect {
        /// Include collider and joint geometry, one-tick velocities and contact normals.
        #[arg(long)]
        physics_debug: bool,
        scene: PathBuf,
        #[arg(long)]
        ticks: Option<u64>,
        /// Stream JSON Lines at tick zero, each interval and the final tick.
        #[arg(long, requires = "ticks", value_name = "TICKS")]
        every: Option<std::num::NonZeroU64>,
        #[arg(long)]
        replay: Option<PathBuf>,
        /// Filter output to specific entity names (repeatable).
        #[arg(long = "entity")]
        entities: Vec<String>,
        /// Filter output to entities carrying any of these tags (repeatable).
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// Emit compact entity and gameplay state (enabled automatically when --entity or --tag is passed).
        #[arg(long)]
        compact: bool,
    },
    /// Benchmark repeated fixed-tick runs and print versioned JSON.
    Bench(bench::Options),
    /// Import a glTF or GLB into a portable 3D scene, preserving edits on repeat imports.
    Import {
        source: PathBuf,
        #[arg(long)]
        out: PathBuf,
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
        #[arg(long, value_enum)]
        mode: Option<InitMode>,
        /// Playable starter template (top-down-2d and signal-drift default to 2d; third-person-3d defaults to 3d).
        #[arg(long, value_enum)]
        template: Option<init::ProjectTemplate>,
        #[arg(long)]
        name: Option<String>,
        /// Overwrite existing files in the target directory.
        #[arg(long)]
        force: bool,
    },
    /// Bundle a scene and all its transitive scripts, prefabs, meshes, textures, and audio into a standalone directory.
    Package {
        /// Entry scene (.toml or .json) or directory containing scene.toml.
        scene: PathBuf,
        /// Output directory for the standalone game bundle.
        #[arg(long)]
        out: PathBuf,
        /// Optional replay file to include in the bundle (and verify if --verify is set).
        #[arg(long)]
        replay: Option<PathBuf>,
        /// Run full deterministic verification before writing the bundle.
        #[arg(long)]
        verify: bool,
        /// Overwrite a non-empty output directory.
        #[arg(long)]
        force: bool,
    },
    /// Install or update bundled Kardyn agent skills and MCP config in a project.
    Skills {
        #[command(subcommand)]
        action: SkillsAction,
    },
    /// Start a stdio JSON-RPC MCP server exposing inspect, step, capture, mutate, raycast, profile, order_check, and determinism_diff.
    Mcp,
}

fn load_replay(path: Option<&PathBuf>) -> Result<Option<InputLog>> {
    path.map(InputLog::from_file)
        .transpose()
        .map_err(Into::into)
}

fn load_sim(scene: &Path, is_test: bool, replay: Option<InputLog>) -> Result<Simulation> {
    Simulation::from_scene_file_with_storage(
        scene,
        SimulationConfig {
            is_test,
            replay,
            ..Default::default()
        },
        SaveStorage::Memory,
    )
}

fn main() -> Result<()> {
    if export_native::try_run_embedded()? {
        return Ok(());
    }
    let cli = Cli::parse();

    let activity = telemetry::activity(&cli.command);
    execute(cli.command)?;
    if let Some(activity) = activity {
        let _ = telemetry::record(activity);
    }
    Ok(())
}

fn write_snapshot(
    mut output: impl std::io::Write,
    elapsed: Option<u64>,
    snapshot: &impl serde::Serialize,
) -> Result<()> {
    #[derive(serde::Serialize)]
    struct Checkpoint<'a, T> {
        elapsed_ticks: u64,
        snapshot: &'a T,
    }
    if let Some(elapsed_ticks) = elapsed {
        serde_json::to_writer(
            &mut output,
            &Checkpoint {
                elapsed_ticks,
                snapshot,
            },
        )?;
    } else {
        serde_json::to_writer_pretty(&mut output, snapshot)?;
    }
    writeln!(output)?;
    Ok(())
}

fn execute(command: Command) -> Result<()> {
    match command {
        Command::Export(opts) => {
            fingerprint::check_entry(&opts.scene)?;
            if opts.target.android || opts.target.ios {
                export_mobile::export(&opts.scene, &opts.out, opts.target.android, opts.force)?;
            } else if opts.target.web {
                export_web::export_web(&opts.scene, &opts.out, opts.title.as_deref(), opts.force)?;
            } else {
                export_native::export(opts)?;
            }
        }
        Command::Validate(opts) => project::validate(opts)?,
        Command::Doctor(opts) => project::doctor::run(opts)?,
        Command::Sdk => {
            std::io::Write::write_all(&mut std::io::stdout().lock(), init::SDK_DTS.as_bytes())?
        }
        Command::Upgrade(opts) => upgrade::run(opts)?,
        Command::Host(opts) => host::run(opts)?,
        Command::Verify(opts) => opts.check()?,
        Command::ProjectId { dir } => println!("{}", fingerprint::initialize(&dir)?),
        Command::Telemetry { action } => telemetry::manage(action)?,
        Command::SendTelemetry => telemetry::send()?,
        Command::Run {
            scene,
            ticks,
            window,
            editor,
            save_dir,
            window_title,
            replay,
            record,
            audio_out,
            mute,
            width,
            height,
        } => {
            fingerprint::check_entry(&scene)?;
            if editor {
                return editor::open(scene, window_title, width, height);
            }
            let storage = save_dir.map_or(SaveStorage::SceneLocal, SaveStorage::Directory);
            if window {
                if ticks.is_some() {
                    bail!("--ticks cannot be combined with --window");
                }
                if audio_out.is_some() {
                    bail!("--audio-out is only supported in headless mode (omit --window)");
                }
                if replay.is_some() && record.is_some() {
                    bail!("--replay and --record cannot be combined in --window mode");
                }
                let replay_log = load_replay(replay.as_ref())?;
                let sim = if record.is_some() {
                    Simulation::from_scene_file_for_recording(&scene)?
                } else {
                    Simulation::from_scene_file_with_storage(
                        &scene,
                        SimulationConfig {
                            replay: replay_log.clone(),
                            ..Default::default()
                        },
                        storage,
                    )?
                };
                let snap = sim.snapshot();
                let asset_root = sim.base_dir().to_path_buf();
                let cfg = WindowConfig {
                    window_title,
                    title: format!("Kardyn - {}", snap.scene_name),
                    width,
                    height,
                    asset_root: Some(asset_root),
                };
                let host = InteractiveHost::new_with_audio(scene, sim, replay_log, record, mute);
                run_windowed(cfg, host)?;
                return Ok(());
            }

            if record.is_some() {
                bail!("--record requires --window");
            }
            if mute {
                bail!("--mute requires --window");
            }
            let replay_log = load_replay(replay.as_ref())?;
            let mut sim = Simulation::from_scene_file_with_storage(
                &scene,
                SimulationConfig {
                    is_test: false,
                    replay: replay_log,
                    record_full_audio: audio_out.is_some(),
                    script_snapshot: None,
                },
                storage,
            )?;
            let n = ticks.unwrap_or_else(|| sim.default_ticks());
            sim.step_ticks(n)?;
            let snap = sim.snapshot();
            let full_audio = sim.recorded_audio_events();
            println!(
                "scene={} mode={:?} ticks={} elapsed={:.3}s entities={} collisions={} audio={}",
                snap.scene_name,
                snap.mode,
                snap.tick,
                snap.elapsed_secs,
                snap.entities.len(),
                sim.total_collisions(),
                full_audio.len()
            );
            for line in &snap.logs {
                println!("  [script] {line}");
            }
            if let Some(wav_path) = audio_out {
                let pcm = mix_events_stereo_pcm(
                    22050,
                    sim.fixed_dt(),
                    snap.tick,
                    &sim.all_recorded_audio_clips(),
                    &full_audio,
                    Some(sim.base_dir()),
                )?;
                write_wav_stereo_i16(&wav_path, 22050, &pcm)?;
                println!(
                    "Wrote mixed stereo audio ({} frames) to {}",
                    pcm.len() / 2,
                    wav_path.display()
                );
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
            let replay_log = load_replay(replay.as_ref())?;

            if !no_determinism_check {
                let probe = load_sim(&scene, true, replay_log.clone())?;
                let n = ticks.unwrap_or_else(|| probe.default_ticks());
                drop(probe);
                let (snap, total_collisions, report) =
                    Simulation::verify_determinism(&scene, n, replay_log, true)?;
                if !report.deterministic {
                    let diff = report.first_diff.unwrap();
                    bail!(
                        "determinism check failed at tick {} on {}: {}",
                        diff.tick,
                        diff.field,
                        diff.detail
                    );
                }
                println!(
                    "PASS {} ({:?}, {} ticks, {} collisions, {} audio, deterministic=true)",
                    snap.scene_name,
                    snap.mode,
                    snap.tick,
                    total_collisions,
                    snap.audio_events.len(),
                );
                for line in &snap.logs {
                    println!("  [script] {line}");
                }
            } else {
                let mut sim = load_sim(&scene, true, replay_log)?;
                let n = ticks.unwrap_or_else(|| sim.default_ticks());
                sim.step_ticks(n)?;
                let snap = sim.snapshot();
                println!(
                    "PASS {} ({:?}, {} ticks, {} collisions, {} audio, deterministic=false)",
                    snap.scene_name,
                    snap.mode,
                    snap.tick,
                    sim.total_collisions(),
                    snap.audio_events.len(),
                );
                for line in &snap.logs {
                    println!("  [script] {line}");
                }
            }
        }
        Command::Capture {
            physics_debug,
            scene,
            ticks,
            replay,
            out,
            width,
            height,
            comparison,
        } => {
            let baseline = comparison.baseline(&out)?;
            let replay_log = load_replay(replay.as_ref())?;
            let mut sim = load_sim(&scene, false, replay_log)?;
            let n = ticks.unwrap_or_else(|| sim.default_ticks());
            sim.step_ticks(n)?;
            let mut snap = sim.snapshot();
            if physics_debug {
                snap.debug_lines.extend(sim.collider_debug_lines());
            }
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
            if let Some(image) = baseline {
                comparison.check(&image, &out)?;
            }
        }
        Command::Video {
            scene,
            out,
            ticks,
            duration,
            start_tick,
            fps,
            width,
            height,
            replay,
            no_audio,
            crf,
        } => {
            let replay_log = load_replay(replay.as_ref())?;
            video::export_video(video::VideoExportOptions {
                scene,
                out,
                ticks,
                duration_secs: duration,
                start_tick,
                fps,
                width,
                height,
                replay: replay_log,
                include_audio: !no_audio,
                crf,
            })?;
        }
        Command::OrderCheck {
            scene,
            ticks,
            replay,
        } => {
            let report =
                Simulation::check_script_order(scene, ticks, load_replay(replay.as_ref())?)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        Command::Inspect {
            physics_debug,
            scene,
            ticks,
            every,
            replay,
            entities,
            tags,
            compact,
        } => {
            let replay_log = load_replay(replay.as_ref())?;
            let mut sim = load_sim(&scene, false, replay_log)?;
            let end = ticks.unwrap_or(0);
            let filter = mcp::SnapshotFilter {
                entities,
                tags,
                compact: compact.then_some(true),
            };
            // Use the requested replay interval independently of the active scene.
            let mut elapsed = 0;
            let mut next = if every.is_some() { 0 } else { end };
            let step = every.map_or(end, |interval| interval.get());
            loop {
                sim.step_ticks(next - elapsed)?;
                elapsed = next;
                let mut snap = sim.snapshot();
                if physics_debug {
                    snap.debug_lines.extend(sim.collider_debug_lines());
                }
                let checkpoint = every.map(|_| elapsed);
                let mut output = std::io::stdout().lock();
                if filter.is_active() {
                    let state = mcp::format_snapshot(&snap, &filter)?;
                    write_snapshot(&mut output, checkpoint, &state)?;
                } else {
                    write_snapshot(&mut output, checkpoint, &snap)?;
                }
                if elapsed == end {
                    break;
                }
                next = elapsed.saturating_add(step).min(end);
            }
        }
        Command::Bench(options) => bench::run(options)?,
        Command::Import { source, out } => import::run(&source, &out)?,
        Command::Profile {
            scene,
            ticks,
            replay,
        } => {
            let replay_log = load_replay(replay.as_ref())?;
            let mut sim = load_sim(&scene, false, replay_log)?;
            let stats = sim.profile_ticks(ticks)?;
            println!("{}", serde_json::to_string_pretty(&stats)?);
        }
        Command::Init {
            dir,
            mode,
            template,
            name,
            force,
        } => {
            let pm = match (mode, template) {
                (Some(InitMode::Mode2D), _) => PhysicsMode::Mode2D,
                (Some(InitMode::Mode3D), _) => PhysicsMode::Mode3D,
                (None, Some(tpl)) => tpl.default_mode(),
                (None, None) => PhysicsMode::Mode2D,
            };
            init::scaffold_project(&dir, pm, template, name.as_deref(), force)?;
            println!("Initialized Kardyn ({:?}) project in {}", pm, dir.display());
        }
        Command::Package {
            scene,
            out,
            replay,
            verify,
            force,
        } => {
            package::package_scene(package::PackageOptions {
                scene,
                out_dir: out,
                replay,
                verify,
                force,
            })?;
        }
        Command::Skills { action } => match action {
            SkillsAction::Install { dir, force } => {
                init::install_agent_skills(&dir, None, force)?;
                println!(
                    "Installed Kardyn agent skills and .mcp.json in {}",
                    dir.display()
                );
            }
        },
        Command::Mcp => {
            mcp::run_mcp_stdio()?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod run_tests {
    use super::*;

    #[test]
    fn recording_and_replay_ignore_explicit_save_dir_before_startup_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let scene = dir.path().join("scene.toml");
        let saves = dir.path().join("shared");
        std::fs::create_dir(&saves).unwrap();
        std::fs::write(saves.join("run.json"), r#"{"level":"42"}"#).unwrap();
        std::fs::write(
            &scene,
            "[scene]\nname='record'\nmode='2d'\n[[scripts]]\npath='start.ts'",
        )
        .unwrap();
        // Deliberately stop in onInit so this exercises CLI startup without opening a window.
        std::fs::write(
            dir.path().join("start.ts"),
            r#"export function onInit(w) { throw Error("slot-" + w.loadSlotStatus("run")); }"#,
        )
        .unwrap();
        let desc = kardyn_core::Scene::from_file(&scene).unwrap().scene;
        let replay = dir.path().join("replay.json");
        InputLog::new(desc.name, desc.seed, desc.fixed_dt)
            .to_file(&replay)
            .unwrap();
        let recording = dir.path().join("record.json");
        for (extra, expected) in [
            (
                &["--window", "--record", recording.to_str().unwrap()][..],
                "slot-missing",
            ),
            (&["--replay", replay.to_str().unwrap()][..], "slot-missing"),
            (&["--ticks", "1"][..], "slot-loaded"),
        ] {
            let args = [
                "kardyn",
                "run",
                scene.to_str().unwrap(),
                "--save-dir",
                saves.to_str().unwrap(),
            ];
            let cli = Cli::try_parse_from(args.into_iter().chain(extra.iter().copied())).unwrap();
            let err = execute(cli.command).unwrap_err();
            assert!(format!("{err:#}").contains(expected), "{err:#}");
        }
    }
}

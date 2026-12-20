//! Deterministic offline video and frame-sequence exporter for Kardyn scenes.

use anyhow::{Context, Result, bail};
use kardyn_core::{AudioEvent, InputLog, mix_events_stereo_pcm, write_wav_stereo_i16};
use kardyn_render::HeadlessRenderer;
use kardyn_runtime::{Simulation, SimulationConfig};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct VideoExportOptions {
    pub scene: PathBuf,
    pub out: PathBuf,
    pub ticks: Option<u64>,
    pub duration_secs: Option<f64>,
    pub start_tick: u64,
    pub fps: Option<u32>,
    pub width: u32,
    pub height: u32,
    pub replay: Option<InputLog>,
    pub include_audio: bool,
    pub crf: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Mp4,
    Webm,
    Mov,
    Mkv,
    Gif,
    PngSequence,
}

impl OutputFormat {
    fn from_path(path: &Path) -> Result<Self> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        match ext.as_str() {
            "mp4" => Ok(Self::Mp4),
            "webm" => Ok(Self::Webm),
            "mov" => Ok(Self::Mov),
            "mkv" => Ok(Self::Mkv),
            "gif" => Ok(Self::Gif),
            "png" => Ok(Self::PngSequence),
            "" => bail!(
                "output path '{}' must have a supported extension (.mp4, .webm, .mov, .mkv, .gif, .png)",
                path.display()
            ),
            other => bail!(
                "unsupported video output extension '.{other}' (supported: .mp4, .webm, .mov, .mkv, .gif, .png)"
            ),
        }
    }

    fn requires_even_dimensions(self) -> bool {
        matches!(self, Self::Mp4 | Self::Webm | Self::Mov | Self::Mkv)
    }

    fn supports_audio(self) -> bool {
        matches!(self, Self::Mp4 | Self::Webm | Self::Mov | Self::Mkv)
    }
}

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn export_video(opts: VideoExportOptions) -> Result<()> {
    if opts.ticks.is_some() && opts.duration_secs.is_some() {
        bail!("--ticks and --duration cannot be combined");
    }
    if opts.width == 0 || opts.height == 0 || opts.width > 4096 || opts.height > 4096 {
        bail!(
            "invalid video dimensions {}x{} (must be in 1..=4096)",
            opts.width,
            opts.height
        );
    }
    if opts.crf > 51 {
        bail!("--crf must be in 0..=51");
    }
    let format = OutputFormat::from_path(&opts.out)?;
    if format.requires_even_dimensions()
        && (!opts.width.is_multiple_of(2) || !opts.height.is_multiple_of(2))
    {
        bail!(
            "video dimensions {}x{} must be even for yuv420p encoding",
            opts.width,
            opts.height
        );
    }
    if let Some(fps) = opts.fps
        && (fps == 0 || fps > 240)
    {
        bail!("--fps must be in 1..=240");
    }
    if let Some(dur) = opts.duration_secs
        && (!dur.is_finite() || dur <= 0.0)
    {
        bail!("--duration must be finite and > 0");
    }

    if let Some(parent) = opts.out.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create output directory {}", parent.display()))?;
    }

    let record_audio = opts.include_audio && format.supports_audio();
    let mut sim = Simulation::from_scene_file_with_storage(
        &opts.scene,
        SimulationConfig {
            is_test: false,
            replay: opts.replay,
            record_full_audio: record_audio,
            script_snapshot: None,
        },
        kardyn_runtime::SaveStorage::Memory,
    )?;

    let fixed_dt = sim.fixed_dt() as f64;
    let sim_hz = (1.0 / fixed_dt).max(1.0);
    let total_ticks = if let Some(t) = opts.ticks {
        t
    } else if let Some(dur) = opts.duration_secs {
        (dur * sim_hz).round().max(1.0) as u64
    } else {
        sim.default_ticks()
    };
    if total_ticks == 0 {
        bail!("video export requires at least 1 tick");
    }

    let fps = opts
        .fps
        .unwrap_or_else(|| sim_hz.round().clamp(1.0, 240.0) as u32);
    let duration_secs = total_ticks as f64 * fixed_dt;
    let num_frames = (duration_secs * fps as f64).round().max(1.0) as u64;

    // Advance to start_tick before recording frames.
    if opts.start_tick > 0 {
        sim.step_ticks(opts.start_tick)?;
    }

    let mut renderer = HeadlessRenderer::new()?;

    if format == OutputFormat::PngSequence {
        let stem = opts
            .out
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("frame");
        let parent = opts.out.parent().unwrap_or_else(|| Path::new("."));
        let mut current_tick = opts.start_tick;
        for frame_idx in 0..num_frames {
            let target_tick =
                opts.start_tick + ((frame_idx as f64) * (sim_hz / fps as f64)).round() as u64;
            if target_tick > current_tick {
                sim.step_ticks(target_tick - current_tick)?;
                current_tick = target_tick;
            }
            let snap = sim.render_snapshot();
            let cam = sim.camera();
            let frame_path = parent.join(format!("{stem}_{frame_idx:05}.png"));
            renderer.render_to_png(
                &snap,
                &cam,
                opts.width,
                opts.height,
                Some(sim.base_dir()),
                &frame_path,
            )?;
        }
        println!(
            "Exported {} PNG frames ({}x{}, {} fps) to {}/{}_00000.png",
            num_frames,
            opts.width,
            opts.height,
            fps,
            parent.display(),
            stem
        );
        return Ok(());
    }

    ensure_ffmpeg_available()?;

    // Stream video frames to a temporary file if we may mux audio afterward, otherwise straight to opts.out.
    let pid = std::process::id();
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let ext = opts
        .out
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mp4");
    let raw_video_target = if record_audio {
        opts.out
            .with_file_name(format!(".kardyn_vid_{pid}_{seq}.{ext}"))
    } else {
        opts.out.clone()
    };
    let _temp_vid_guard = record_audio.then(|| TempFileGuard(raw_video_target.clone()));

    let mut child = spawn_ffmpeg_encoder(
        format,
        &raw_video_target,
        opts.width,
        opts.height,
        fps,
        opts.crf,
    )?;
    let mut stdin = child
        .stdin
        .take()
        .context("failed to open ffmpeg stdin pipe")?;

    // Pipelined double-buffered GPU readback + dedicated ffmpeg writer thread with recycled buffers.
    let frame_bytes = (opts.width as usize) * (opts.height as usize) * 4;
    let (frame_tx, frame_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(2);
    let (recycle_tx, recycle_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(3);
    for _ in 0..3 {
        let _ = recycle_tx.send(Vec::with_capacity(frame_bytes));
    }
    let writer_handle = std::thread::spawn(move || -> Result<()> {
        while let Ok(buf) = frame_rx.recv() {
            stdin
                .write_all(&buf)
                .context("failed while piping RGBA frame to ffmpeg")?;
            let _ = recycle_tx.send(buf);
        }
        stdin.flush()?;
        Ok(())
    });

    let mut current_tick = opts.start_tick;
    let end_tick = opts.start_tick + total_ticks;
    let stream_res: Result<()> = (|| {
        let mut pending_slot: Option<usize> = None;
        for frame_idx in 0..num_frames {
            let target_tick = (opts.start_tick
                + ((frame_idx as f64) * (sim_hz / fps as f64)).round() as u64)
                .min(end_tick);
            if target_tick > current_tick {
                sim.step_ticks(target_tick - current_tick)?;
                current_tick = target_tick;
            }
            let snap = sim.render_snapshot();
            let cam = sim.camera();
            let new_slot = renderer.submit_rgba_frame(
                &snap,
                &cam,
                opts.width,
                opts.height,
                Some(sim.base_dir()),
            )?;
            if let Some(prev_slot) = pending_slot.replace(new_slot) {
                let mut buf = recycle_rx
                    .recv()
                    .unwrap_or_else(|_| Vec::with_capacity(frame_bytes));
                renderer.read_submitted_frame(prev_slot, &mut buf)?;
                frame_tx
                    .send(buf)
                    .map_err(|_| anyhow::anyhow!("ffmpeg writer thread exited early"))?;
            }
        }
        if let Some(last_slot) = pending_slot {
            let mut buf = recycle_rx
                .recv()
                .unwrap_or_else(|_| Vec::with_capacity(frame_bytes));
            renderer.read_submitted_frame(last_slot, &mut buf)?;
            frame_tx
                .send(buf)
                .map_err(|_| anyhow::anyhow!("ffmpeg writer thread exited early"))?;
        }
        // Step any final remaining ticks in the window so trailing audio events are captured.
        if current_tick < end_tick {
            sim.step_ticks(end_tick - current_tick)?;
        }
        Ok(())
    })();

    drop(frame_tx);
    let writer_res = writer_handle
        .join()
        .unwrap_or_else(|_| Err(anyhow::anyhow!("ffmpeg writer thread panicked")));
    let output = child
        .wait_with_output()
        .context("failed to wait for ffmpeg process")?;
    let stream_res = stream_res.and(writer_res);
    if let Err(err) = stream_res {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("{err}\nffmpeg stderr: {}", stderr.trim());
    }
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "ffmpeg exited with status {}: {}",
            output.status,
            stderr.trim()
        );
    }

    let mut audio_events_muxed = 0usize;
    if record_audio {
        let window_events: Vec<AudioEvent> = sim
            .recorded_audio_events()
            .into_iter()
            .filter(|ev| ev.tick >= opts.start_tick && ev.tick <= end_tick)
            .map(|mut ev| {
                ev.tick -= opts.start_tick;
                ev
            })
            .collect();

        if window_events.is_empty() {
            std::fs::rename(&raw_video_target, &opts.out).with_context(|| {
                format!("failed to move encoded video to {}", opts.out.display())
            })?;
        } else {
            audio_events_muxed = window_events.len();
            let wav_path = opts
                .out
                .with_file_name(format!(".kardyn_aud_{pid}_{seq}.wav"));
            let _wav_guard = TempFileGuard(wav_path.clone());
            let pcm = mix_events_stereo_pcm(
                44100,
                sim.fixed_dt(),
                total_ticks,
                &sim.all_recorded_audio_clips(),
                &window_events,
                Some(sim.base_dir()),
            )?;
            write_wav_stereo_i16(&wav_path, 44100, &pcm)?;
            mux_audio_track(format, &raw_video_target, &wav_path, &opts.out)?;
        }
    }

    let snap = sim.snapshot();
    println!(
        "Exported {} ({}x{}, {} frames @ {} fps, {:.2}s, {} audio events) to {}",
        snap.scene_name,
        opts.width,
        opts.height,
        num_frames,
        fps,
        num_frames as f64 / fps as f64,
        audio_events_muxed,
        opts.out.display()
    );
    Ok(())
}

fn ensure_ffmpeg_available() -> Result<()> {
    let status = Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match status {
        Ok(s) if s.success() => Ok(()),
        _ => bail!(
            "ffmpeg was not found on PATH; install ffmpeg to export video files, or pass a .png output path for a raw PNG frame sequence"
        ),
    }
}

fn spawn_ffmpeg_encoder(
    format: OutputFormat,
    out_path: &Path,
    width: u32,
    height: u32,
    fps: u32,
    crf: u8,
) -> Result<std::process::Child> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-y",
        "-v",
        "error",
        "-f",
        "rawvideo",
        "-pixel_format",
        "rgba",
        "-video_size",
        &format!("{width}x{height}"),
        "-framerate",
        &fps.to_string(),
        "-i",
        "pipe:0",
    ]);

    match format {
        OutputFormat::Mp4 | OutputFormat::Mov | OutputFormat::Mkv => {
            cmd.args([
                "-c:v",
                "libx264",
                "-preset",
                "medium",
                "-crf",
                &crf.to_string(),
                "-pix_fmt",
                "yuv420p",
            ]);
            if matches!(format, OutputFormat::Mp4 | OutputFormat::Mov) {
                cmd.args(["-movflags", "+faststart"]);
            }
        }
        OutputFormat::Webm => {
            cmd.args([
                "-c:v",
                "libvpx-vp9",
                "-crf",
                &crf.to_string(),
                "-b:v",
                "0",
                "-pix_fmt",
                "yuv420p",
            ]);
        }
        OutputFormat::Gif => {
            cmd.args([
                "-vf",
                "split[s0][s1];[s0]palettegen=stats_mode=diff[p];[s1][p]paletteuse=dither=bayer:bayer_scale=3",
            ]);
        }
        OutputFormat::PngSequence => unreachable!(),
    }

    cmd.arg(out_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to spawn ffmpeg encoder")
}

fn mux_audio_track(
    format: OutputFormat,
    video_path: &Path,
    wav_path: &Path,
    out_path: &Path,
) -> Result<()> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-y", "-v", "error", "-i"])
        .arg(video_path)
        .arg("-i")
        .arg(wav_path)
        .args(["-c:v", "copy"]);

    match format {
        OutputFormat::Webm => {
            cmd.args(["-c:a", "libopus", "-b:a", "128k"]);
        }
        _ => {
            cmd.args(["-c:a", "aac", "-b:a", "160k"]);
            if matches!(format, OutputFormat::Mp4 | OutputFormat::Mov) {
                cmd.args(["-movflags", "+faststart"]);
            }
        }
    }

    let output = cmd
        .args(["-shortest"])
        .arg(out_path)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .context("failed to run ffmpeg audio mux")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("ffmpeg audio mux failed: {}", stderr.trim());
    }
    Ok(())
}

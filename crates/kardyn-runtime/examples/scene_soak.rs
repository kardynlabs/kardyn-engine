//! Continuous 2D and 3D engine soak with repeated scene lifecycles and post-warmup memory sampling.
//!
//! Run a representative 10k-tick soak:
//! `CARGO_BUILD_JOBS=4 cargo run --locked -p kardyn-runtime --release --example scene_soak -- --ticks 10000`
//!
//! Run an extended 100k-tick soak:
//! `CARGO_BUILD_JOBS=4 cargo run --locked -p kardyn-runtime --release --example scene_soak -- --ticks 100000 --warmup-ticks 10000 --sample-interval 5000`

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, ValueEnum};
use kardyn_runtime::Simulation;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::alloc::{GlobalAlloc, Layout, System};
use std::borrow::Cow;
use std::fs::{self, File};
use std::hint::black_box;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

// ---------------------------------------------------------------------------
// Lock-free Rust heap tracker for soak memory evidence
// ---------------------------------------------------------------------------

static TRACKING_ENABLED: AtomicBool = AtomicBool::new(false);
static ALLOC_CALLS: AtomicU64 = AtomicU64::new(0);
static DEALLOC_CALLS: AtomicU64 = AtomicU64::new(0);
static REALLOC_CALLS: AtomicU64 = AtomicU64::new(0);
static ALLOCATED_BYTES: AtomicU64 = AtomicU64::new(0);
static DEALLOCATED_BYTES: AtomicU64 = AtomicU64::new(0);
static CLAMPED_DEALLOC_BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE_BYTES: AtomicU64 = AtomicU64::new(0);
static MODE_PEAK_LIVE_BYTES: AtomicU64 = AtomicU64::new(0);

struct SoakAllocator;

#[global_allocator]
static ALLOCATOR: SoakAllocator = SoakAllocator;

#[inline]
fn record_live_growth(delta: u64) {
    let prev = LIVE_BYTES.fetch_add(delta, Ordering::Release);
    let now = prev.saturating_add(delta);
    MODE_PEAK_LIVE_BYTES.fetch_max(now, Ordering::Relaxed);
}

#[inline]
fn record_live_shrink(delta: u64) {
    let mut clamped = 0u64;
    let _ = LIVE_BYTES.try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
        if cur >= delta {
            clamped = 0;
            Some(cur - delta)
        } else {
            clamped = delta - cur;
            Some(0)
        }
    });
    if clamped > 0 {
        CLAMPED_DEALLOC_BYTES.fetch_add(clamped, Ordering::Release);
    }
}

// SAFETY: Delegates directly to std::alloc::System with lock-free atomic accounting.
unsafe impl GlobalAlloc for SoakAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() && TRACKING_ENABLED.load(Ordering::Relaxed) {
            let size = layout.size() as u64;
            ALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
            ALLOCATED_BYTES.fetch_add(size, Ordering::Release);
            record_live_growth(size);
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() && TRACKING_ENABLED.load(Ordering::Relaxed) {
            let size = layout.size() as u64;
            ALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
            ALLOCATED_BYTES.fetch_add(size, Ordering::Release);
            record_live_growth(size);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if TRACKING_ENABLED.load(Ordering::Relaxed) {
            let size = layout.size() as u64;
            DEALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
            DEALLOCATED_BYTES.fetch_add(size, Ordering::Release);
            record_live_shrink(size);
        }
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_ptr = unsafe { System.realloc(ptr, layout, new_size) };
        if !new_ptr.is_null() && TRACKING_ENABLED.load(Ordering::Relaxed) {
            let old = layout.size() as u64;
            let new = new_size as u64;
            REALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
            if new > old {
                let delta = new - old;
                ALLOCATED_BYTES.fetch_add(delta, Ordering::Release);
                record_live_growth(delta);
            } else if old > new {
                let delta = old - new;
                DEALLOCATED_BYTES.fetch_add(delta, Ordering::Release);
                record_live_shrink(delta);
            }
        }
        new_ptr
    }
}

#[derive(Debug, Clone, Copy)]
struct HeapSnapshot {
    live_bytes: u64,
    peak_live_bytes: u64,
    allocated_bytes: u64,
    deallocated_bytes: u64,
    alloc_calls: u64,
    dealloc_calls: u64,
    realloc_calls: u64,
}

fn enable_heap_tracking() {
    if !TRACKING_ENABLED.load(Ordering::Relaxed) {
        TRACKING_ENABLED.store(true, Ordering::Release);
    }
}

fn reset_mode_peak_live() {
    let cur = current_live_bytes();
    MODE_PEAK_LIVE_BYTES.store(cur, Ordering::Release);
}

fn current_live_bytes() -> u64 {
    let clamped = CLAMPED_DEALLOC_BYTES.load(Ordering::Acquire);
    let deallocated = DEALLOCATED_BYTES.load(Ordering::Acquire);
    let allocated = ALLOCATED_BYTES.load(Ordering::Acquire);
    let credited = u128::from(allocated) + u128::from(clamped);
    credited
        .saturating_sub(u128::from(deallocated))
        .min(u128::from(u64::MAX)) as u64
}

fn capture_heap_snapshot() -> HeapSnapshot {
    let alloc_calls = ALLOC_CALLS.load(Ordering::Acquire);
    let dealloc_calls = DEALLOC_CALLS.load(Ordering::Acquire);
    let realloc_calls = REALLOC_CALLS.load(Ordering::Acquire);
    let clamped = CLAMPED_DEALLOC_BYTES.load(Ordering::Acquire);
    let deallocated_bytes = DEALLOCATED_BYTES.load(Ordering::Acquire);
    let allocated_bytes = ALLOCATED_BYTES.load(Ordering::Acquire);
    let credited = u128::from(allocated_bytes) + u128::from(clamped);
    let live_bytes = credited
        .saturating_sub(u128::from(deallocated_bytes))
        .min(u128::from(u64::MAX)) as u64;
    let peak_live_bytes = MODE_PEAK_LIVE_BYTES.load(Ordering::Acquire).max(live_bytes);
    HeapSnapshot {
        live_bytes,
        peak_live_bytes,
        allocated_bytes,
        deallocated_bytes,
        alloc_calls,
        dealloc_calls,
        realloc_calls,
    }
}

// ---------------------------------------------------------------------------
// Zero-allocation Linux /proc/self/status process memory sampler
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProcessMemorySample {
    pub rss_bytes: Option<u64>,
    pub rss_anon_bytes: Option<u64>,
    pub hwm_bytes: Option<u64>,
    pub vm_size_bytes: Option<u64>,
}

pub fn process_memory_source() -> &'static str {
    #[cfg(target_os = "linux")]
    {
        "linux_proc_self_status"
    }
    #[cfg(not(target_os = "linux"))]
    {
        "unavailable"
    }
}

/// Parse a KiB or byte field such as `VmRSS:\t   42100 kB` from `/proc/self/status`.
pub fn parse_proc_status_field(content: &str, field: &str) -> Option<u64> {
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix(field) {
            let mut parts = rest.split_whitespace();
            let value = parts.next()?.parse::<u64>().ok()?;
            let unit = parts.next().unwrap_or("kB");
            return match unit {
                "kB" | "KiB" => value.checked_mul(1024),
                "B" => Some(value),
                _ => None,
            };
        }
    }
    None
}

pub fn parse_proc_status(content: &str) -> ProcessMemorySample {
    ProcessMemorySample {
        rss_bytes: parse_proc_status_field(content, "VmRSS:"),
        rss_anon_bytes: parse_proc_status_field(content, "RssAnon:"),
        hwm_bytes: parse_proc_status_field(content, "VmHWM:"),
        vm_size_bytes: parse_proc_status_field(content, "VmSize:"),
    }
}

#[cfg(target_os = "linux")]
pub fn sample_process_memory() -> Option<ProcessMemorySample> {
    // Use a fixed stack buffer so memory sampling itself allocates zero heap bytes.
    let mut file = File::open("/proc/self/status").ok()?;
    let mut buf = [0u8; 8192];
    let mut len = 0usize;
    while len < buf.len() {
        match file.read(&mut buf[len..]) {
            Ok(0) => break,
            Ok(n) => len += n,
            Err(_) => return None,
        }
    }
    let content = std::str::from_utf8(&buf[..len]).ok()?;
    Some(parse_proc_status(content))
}

#[cfg(not(target_os = "linux"))]
pub fn sample_process_memory() -> Option<ProcessMemorySample> {
    None
}

// ---------------------------------------------------------------------------
// CLI options and data model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SoakModeArg {
    Both,
    #[value(name = "2d")]
    #[serde(rename = "2d")]
    Mode2D,
    #[value(name = "3d")]
    #[serde(rename = "3d")]
    Mode3D,
}

#[derive(Debug, Clone, Parser)]
#[command(
    name = "soak",
    about = "Continuous 2D and 3D Kardyn engine soak with repeated scene lifecycles and post-warmup memory sampling"
)]
pub struct SoakOptions {
    /// Simulation physics modes to execute.
    #[arg(long, value_enum, default_value_t = SoakModeArg::Both)]
    pub mode: SoakModeArg,
    /// Total continuous ticks to execute per mode.
    #[arg(long, default_value_t = 10_000, value_parser = clap::value_parser!(u64).range(20..))]
    pub ticks: u64,
    /// Warmup ticks excluded from post-warmup memory growth measurement.
    #[arg(long, default_value_t = 2_000)]
    pub warmup_ticks: u64,
    /// Sampling interval in ticks during the post-warmup measurement window.
    #[arg(long, default_value_t = 500, value_parser = clap::value_parser!(u64).range(1..))]
    pub sample_interval: u64,
    /// Ticks spent in each scene before alternating via preloadScene + loadScene.
    #[arg(long, default_value_t = 500, value_parser = clap::value_parser!(u64).range(10..))]
    pub scene_period: u64,
    /// Optional gate: maximum allowed post-warmup process RSS growth in KiB (final - baseline).
    #[arg(long, allow_hyphen_values = true)]
    pub max_rss_growth_kib: Option<i64>,
    /// Optional gate: maximum allowed post-warmup process RSS OLS slope in KiB per 10,000 ticks.
    #[arg(long, allow_hyphen_values = true)]
    pub max_rss_slope_kib_per_10k: Option<f64>,
    /// Optional gate: maximum allowed post-warmup Rust heap live-byte growth in KiB (final - baseline).
    #[arg(long, allow_hyphen_values = true)]
    pub max_rust_heap_growth_kib: Option<i64>,
    /// Optional gate: maximum allowed post-warmup Rust heap live-byte OLS slope in KiB per 10,000 ticks.
    #[arg(long, allow_hyphen_values = true)]
    pub max_rust_heap_slope_kib_per_10k: Option<f64>,
    /// Optional output path to save the pretty JSON report in addition to stdout.
    #[arg(long)]
    pub json_out: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Distribution {
    pub count: usize,
    pub min: f64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoakSample {
    pub tick: u64,
    pub phase: Cow<'static, str>,
    pub elapsed_ms: f64,
    pub window_ticks_per_sec: Option<f64>,
    pub scene_name: Cow<'static, str>,
    pub transitions: u64,
    pub entity_count: usize,
    pub total_collisions: usize,
    pub pool_acquires: u64,
    pub pool_releases: u64,
    pub pool_reused: u64,
    pub rss_bytes: Option<u64>,
    pub rss_anon_bytes: Option<u64>,
    pub hwm_bytes: Option<u64>,
    pub vm_size_bytes: Option<u64>,
    pub rust_heap_live_bytes: u64,
    pub rust_heap_peak_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeriesMemorySummary {
    pub baseline_bytes: u64,
    pub final_bytes: u64,
    pub min_bytes: u64,
    pub peak_bytes: u64,
    pub growth_bytes: i64,
    pub growth_kib: f64,
    pub peak_growth_bytes: i64,
    pub peak_growth_kib: f64,
    pub slope_bytes_per_10k_ticks: f64,
    pub slope_kib_per_10k_ticks: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModeTimingSummary {
    pub warmup_ms: f64,
    pub measured_ms: f64,
    pub total_ms: f64,
    pub measured_ticks_per_sec: f64,
    pub window_ticks_per_sec: Distribution,
    pub first_half_ticks_per_sec: f64,
    pub second_half_ticks_per_sec: f64,
    pub throughput_drift_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModeLifecycleSummary {
    pub transitions: u64,
    pub expected_min_transitions: u64,
    pub persistent_visits: u64,
    pub total_collisions: usize,
    pub max_entity_count: usize,
    pub max_log_history: usize,
    pub max_audio_event_history: usize,
    pub max_particle_count: usize,
    pub pool_acquires: u64,
    pub pool_releases: u64,
    pub pool_reused: u64,
    pub render_snapshots_taken: u64,
    pub drained_audio_events: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModeMemorySummary {
    pub process_memory_source: String,
    pub post_warmup_samples: usize,
    pub process_rss: Option<SeriesMemorySummary>,
    pub process_rss_anon: Option<SeriesMemorySummary>,
    pub process_hwm_final_bytes: Option<u64>,
    pub rust_heap_live: SeriesMemorySummary,
    pub measured_alloc_calls: u64,
    pub measured_dealloc_calls: u64,
    pub measured_realloc_calls: u64,
    pub measured_allocated_bytes: u64,
    pub measured_deallocated_bytes: u64,
    pub measured_allocated_bytes_per_tick: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModeSoakReport {
    pub mode: String,
    pub ticks: u64,
    pub warmup_ticks: u64,
    pub measured_ticks: u64,
    pub sample_interval: u64,
    pub scene_period: u64,
    pub timing: ModeTimingSummary,
    pub lifecycle: ModeLifecycleSummary,
    pub memory: ModeMemorySummary,
    pub samples: Vec<SoakSample>,
    pub passed: bool,
    pub failures: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoakReport {
    pub schema_version: u32,
    pub engine_version: String,
    pub host: Value,
    pub config: Value,
    pub units: Value,
    pub coverage: Value,
    pub limits: Vec<String>,
    pub modes: Vec<ModeSoakReport>,
    pub passed: bool,
    pub failures: Vec<String>,
}

// ---------------------------------------------------------------------------
// Statistical helpers
// ---------------------------------------------------------------------------

pub fn distribution(mut values: Vec<f64>) -> Distribution {
    assert!(
        !values.is_empty(),
        "distribution requires at least one value"
    );
    values.sort_unstable_by(f64::total_cmp);
    let pct = |p: usize| values[(p * values.len()).div_ceil(100) - 1];
    Distribution {
        count: values.len(),
        min: values[0],
        p50: pct(50),
        p95: pct(95),
        p99: pct(99),
        max: pct(100),
    }
}

/// Ordinary least squares linear regression slope scaled to bytes per 10,000 ticks.
pub fn linear_slope_per_10k_ticks(points: &[(u64, u64)]) -> f64 {
    if points.len() < 2 {
        return 0.0;
    }
    let n = points.len() as f64;
    let x0 = points[0].0 as f64;
    let mut sum_x = 0.0;
    let mut sum_y = 0.0;
    for &(tick, value) in points {
        sum_x += tick as f64 - x0;
        sum_y += value as f64;
    }
    let mean_x = sum_x / n;
    let mean_y = sum_y / n;
    let mut num = 0.0;
    let mut den = 0.0;
    for &(tick, value) in points {
        let dx = (tick as f64 - x0) - mean_x;
        let dy = value as f64 - mean_y;
        num += dx * dy;
        den += dx * dx;
    }
    if den <= 0.0 {
        return 0.0;
    }
    (num / den) * 10_000.0
}

pub fn summarize_memory_series(points: &[(u64, u64)]) -> Option<SeriesMemorySummary> {
    let first = *points.first()?;
    let last = *points.last()?;
    let mut min_bytes = first.1;
    let mut peak_bytes = first.1;
    for &(_, bytes) in points {
        min_bytes = min_bytes.min(bytes);
        peak_bytes = peak_bytes.max(bytes);
    }
    let growth_bytes = (i128::from(last.1) - i128::from(first.1))
        .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
    let peak_growth_bytes = (i128::from(peak_bytes) - i128::from(first.1))
        .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
    let slope_bytes = linear_slope_per_10k_ticks(points);
    Some(SeriesMemorySummary {
        baseline_bytes: first.1,
        final_bytes: last.1,
        min_bytes,
        peak_bytes,
        growth_bytes,
        growth_kib: growth_bytes as f64 / 1024.0,
        peak_growth_bytes,
        peak_growth_kib: peak_growth_bytes as f64 / 1024.0,
        slope_bytes_per_10k_ticks: slope_bytes,
        slope_kib_per_10k_ticks: slope_bytes / 1024.0,
    })
}

pub fn evaluate_mode_thresholds(
    mode: &str,
    memory: &ModeMemorySummary,
    opts: &SoakOptions,
) -> Vec<String> {
    let mut failures = Vec::new();
    if let Some(limit_kib) = opts.max_rss_growth_kib {
        match &memory.process_rss {
            Some(rss) => {
                if rss.growth_kib > limit_kib as f64 {
                    failures.push(format!(
                        "{mode}: post-warmup process RSS growth {:.2} KiB exceeded max {} KiB",
                        rss.growth_kib, limit_kib
                    ));
                }
            }
            None => failures.push(format!(
                "{mode}: --max-rss-growth-kib set but process RSS is unavailable on {}",
                std::env::consts::OS
            )),
        }
    }
    if let Some(limit_slope) = opts.max_rss_slope_kib_per_10k {
        match &memory.process_rss {
            Some(rss) => {
                if rss.slope_kib_per_10k_ticks > limit_slope {
                    failures.push(format!(
                        "{mode}: post-warmup process RSS slope {:.2} KiB/10k ticks exceeded max {:.2}",
                        rss.slope_kib_per_10k_ticks, limit_slope
                    ));
                }
            }
            None => failures.push(format!(
                "{mode}: --max-rss-slope-kib-per-10k set but process RSS is unavailable on {}",
                std::env::consts::OS
            )),
        }
    }
    if let Some(limit_kib) = opts.max_rust_heap_growth_kib
        && memory.rust_heap_live.growth_kib > limit_kib as f64
    {
        failures.push(format!(
            "{mode}: post-warmup Rust heap live growth {:.2} KiB exceeded max {} KiB",
            memory.rust_heap_live.growth_kib, limit_kib
        ));
    }
    if let Some(limit_slope) = opts.max_rust_heap_slope_kib_per_10k
        && memory.rust_heap_live.slope_kib_per_10k_ticks > limit_slope
    {
        failures.push(format!(
            "{mode}: post-warmup Rust heap live slope {:.2} KiB/10k ticks exceeded max {:.2}",
            memory.rust_heap_live.slope_kib_per_10k_ticks, limit_slope
        ));
    }
    failures
}

// ---------------------------------------------------------------------------
// Real 2D and 3D multi-scene project generator
// ---------------------------------------------------------------------------

fn write_soak_project(dir: &Path, mode: &str, scene_period: u64) -> Result<PathBuf> {
    let is_3d = mode == "3d";
    let preload_at = (scene_period / 2).max(2);
    let shape = if is_3d { "sphere" } else { "circle" };
    let gravity = "[0, -9.8, 0]";
    let camera = if is_3d {
        "position = [0, 5, 11]\ntarget = [0, 1, 0]\nfov_deg = 60"
    } else {
        "position = [0, 0, 10]\ntarget = [0, 0, 0]\northo_height = 12"
    };

    let back_front_walls = if is_3d {
        r#"
[[entities]]
name = "wall_back"
tags = ["wall"]
transform = { position = [0, 0, -4.5] }
body = { body_type = "static", restitution = 0.85 }
collider = { shape = "box", half_extents = [5.5, 4.5, 0.4] }
render = { primitive = "box", size = [11.0, 9.0, 0.8], color = [0.22, 0.26, 0.34, 1.0] }

[[entities]]
name = "wall_front"
tags = ["wall"]
transform = { position = [0, 0, 4.5] }
body = { body_type = "static", restitution = 0.85 }
collider = { shape = "box", half_extents = [5.5, 4.5, 0.4] }
render = { primitive = "box", size = [11.0, 9.0, 0.8], color = [0.22, 0.26, 0.34, 1.0] }
"#
    } else {
        ""
    };

    let runner_collider = if is_3d {
        "collider = { shape = \"sphere\", radius = 0.45 }"
    } else {
        "collider = { shape = \"circle\", radius = 0.45 }"
    };
    let runner_render = if is_3d {
        "render = { primitive = \"sphere\", size = [0.9, 0.9, 0.9], color = [0.2, 0.85, 0.55, 1.0] }"
    } else {
        "render = { primitive = \"box\", size = [0.9, 0.9, 0.2], color = [0.2, 0.85, 0.55, 1.0] }"
    };

    let entry_toml = format!(
        r#"[scene]
name = "soak-{mode}-entry"
mode = "{mode}"
seed = 2501
fixed_dt = 0.016666668
gravity = {gravity}
scenes = ["stage_a.toml"]

[camera]
{camera}

[[audio]]
name = "ping"
frequency_hz = 440.0
duration_secs = 0.04

[[entities]]
name = "floor"
tags = ["wall"]
transform = {{ position = [0, -3.5, 0] }}
body = {{ body_type = "static", restitution = 0.85 }}
collider = {{ shape = "box", half_extents = [5.5, 0.4, 5.0] }}
render = {{ primitive = "box", size = [11.0, 0.8, 10.0], color = [0.25, 0.28, 0.34, 1.0] }}

[[entities]]
name = "runner"
tags = ["player", "persistent"]
health = 100
transform = {{ position = [-1.2, 0.8, 0] }}
body = {{ body_type = "dynamic", restitution = 0.8, linear_velocity = [3.2, 1.4, 0.0] }}
{runner_collider}
{runner_render}

[[scripts]]
path = "entry.ts"
"#
    );

    let stage_toml = |name: &str, next: &str, script: &str, accent: &str, bumper_x: f32| {
        format!(
            r#"[scene]
name = "{name}"
mode = "{mode}"
seed = 2501
fixed_dt = 0.016666668
gravity = {gravity}
scenes = ["{next}"]

[camera]
{camera}

[[audio]]
name = "ping"
frequency_hz = 440.0
duration_secs = 0.04

[[entities]]
name = "floor"
tags = ["wall"]
transform = {{ position = [0, -3.5, 0] }}
body = {{ body_type = "static", restitution = 0.85 }}
collider = {{ shape = "box", half_extents = [5.5, 0.4, 5.0] }}
render = {{ primitive = "box", size = [11.0, 0.8, 10.0], color = [0.24, 0.27, 0.33, 1.0] }}

[[entities]]
name = "ceiling"
tags = ["wall"]
transform = {{ position = [0, 3.8, 0] }}
body = {{ body_type = "static", restitution = 0.85 }}
collider = {{ shape = "box", half_extents = [5.5, 0.4, 5.0] }}
render = {{ primitive = "box", size = [11.0, 0.8, 10.0], color = [0.24, 0.27, 0.33, 1.0] }}

[[entities]]
name = "wall_left"
tags = ["wall"]
transform = {{ position = [-4.8, 0, 0] }}
body = {{ body_type = "static", restitution = 0.85 }}
collider = {{ shape = "box", half_extents = [0.4, 4.5, 5.0] }}
render = {{ primitive = "box", size = [0.8, 9.0, 10.0], color = [0.24, 0.27, 0.33, 1.0] }}

[[entities]]
name = "wall_right"
tags = ["wall"]
transform = {{ position = [4.8, 0, 0] }}
body = {{ body_type = "static", restitution = 0.85 }}
collider = {{ shape = "box", half_extents = [0.4, 4.5, 5.0] }}
render = {{ primitive = "box", size = [0.8, 9.0, 10.0], color = [0.24, 0.27, 0.33, 1.0] }}
{back_front_walls}
[[entities]]
name = "bumper"
tags = ["obstacle"]
transform = {{ position = [{bumper_x}, -0.8, 0] }}
body = {{ body_type = "static", restitution = 0.9 }}
collider = {{ shape = "box", half_extents = [0.65, 0.55, 0.65] }}
render = {{ primitive = "box", size = [1.3, 1.1, 1.3], color = {accent} }}

[[entities]]
name = "bouncer"
tags = ["actor"]
health = 50
transform = {{ position = [1.5, 1.1, 0] }}
body = {{ body_type = "dynamic", restitution = 0.85, linear_velocity = [-3.0, 1.8, 0.0] }}
collider = {{ shape = "box", half_extents = [0.4, 0.4, 0.4] }}
render = {{ primitive = "box", size = [0.8, 0.8, 0.8], color = [0.95, 0.62, 0.2, 1.0] }}

[[scripts]]
path = "{script}"
"#
        )
    };

    let entry_ts = format!(
        r#"export function onInit(w) {{
  w.assert(w.setPersistent("runner", true), "failed to mark runner persistent");
  w.assert(
    w.components.set("runner", "journey", {{ visits: 0, mode: "{mode}", collisions: 0 }}),
    "failed to attach journey component",
  );
  w.state.set("mode", "{mode}");
  w.state.set("visits", 0);
  w.assert(w.saveSlot("checkpoint"), "failed to save initial memory slot");
  w.assert(w.preloadScene("stage_a.toml"), "failed to preload stage_a");
}}

export function onFixedUpdate(w) {{
  if (w.tick === 1) {{
    w.assert(w.loadScene("stage_a.toml"), "failed to load stage_a");
  }}
}}
"#
    );

    let common_ts = format!(
        r#"export const MODE = "{mode}";
export const IS_3D = {is_3d};
export const SCENE_PERIOD = {scene_period};
export const PRELOAD_AT = {preload_at};
export const SPARK_SHAPE = "{shape}";

interface LeaseRecord {{
  name: string;
  expiresAt: number;
}}

export function makeStageHandlers(stageName: string, nextScene: string, sign: number) {{
  let localTicks = 0;
  let preloaded = false;
  let leases: LeaseRecord[] = [];
  let ephemeralAlive = false;
  let stageCollisions = 0;

  function onInit(w) {{
    const runner = w.getEntity("runner");
    w.assert(runner !== null, "persistent runner missing on " + stageName);
    w.assert(w.pools.list().length === 0, "stale pool leaked into " + stageName);

    const prev = w.components.get("runner", "journey") ?? {{ visits: 0, mode: MODE, collisions: 0 }};
    const visits = (prev.visits ?? 0) + 1;
    w.assert(
      w.components.set("runner", "journey", {{
        visits,
        mode: MODE,
        stage: stageName,
        collisions: (prev.collisions ?? 0) + stageCollisions,
      }}),
      "failed updating runner journey",
    );

    // Keep runner cleanly inside bounds across scene swaps.
    w.setPosition("runner", sign * 1.4, 0.9, IS_3D ? sign * 0.5 : 0.0);
    w.setVelocity("runner", sign * 3.4, 1.9, IS_3D ? -sign * 1.5 : 0.0);
    w.setHealth("runner", 100);

    // Exercise in-memory save slots without growing keys unboundedly.
    w.state.set("visits", visits);
    w.state.set("stage", stageName);
    w.assert(w.saveSlot("checkpoint"), "saveSlot failed");
    w.assert(w.loadSlot("checkpoint"), "loadSlot failed");

    const ok = w.pools.create("sparks", {{
      capacity: 16,
      prewarm: 16,
      template: {{
        tags: ["spark"],
        bodyType: "dynamic",
        shape: SPARK_SHAPE,
        radius: 0.2,
        restitution: 0.85,
        gravityScale: 0.4,
        color: [0.3, 0.78, 0.98, 1.0],
      }},
    }});
    w.assert(ok, "pool create failed on " + stageName);

    localTicks = 0;
    preloaded = false;
    leases = [];
    ephemeralAlive = false;
    stageCollisions = 0;
  }}

  function onFixedUpdate(w) {{
    localTicks += 1;

    // Periodic bounded impulse so runner and bouncer stay active and colliding.
    if (localTicks % 16 === 0) {{
      const dir = ((localTicks / 16) % 2 === 0 ? 1 : -1) * sign;
      const zVel = IS_3D ? dir * 1.8 : 0.0;
      w.setVelocity("runner", dir * 4.2, 2.4, zVel);
      w.setVelocity("bouncer", -dir * 3.8, 2.1, -zVel);
    }}

    // Pool churn: acquire with component attachment, release on expiry or collision.
    if (localTicks % 4 === 0) {{
      const angle = (w.tick % 24) * 0.26;
      const vx = Math.cos(angle) * 5.2;
      const vy = Math.sin(angle) * 3.0 + 1.5;
      const vz = IS_3D ? Math.sin(angle * 0.7) * 3.2 : 0.0;
      const spark = w.pools.acquire("sparks", {{
        position: [sign * 0.4, 0.2, 0.0],
        linearVelocity: [vx, vy, vz],
      }});
      if (spark !== null) {{
        w.components.set(spark, "ttl", w.tick + 12);
        leases.push({{ name: spark, expiresAt: w.tick + 12 }});
      }}
    }}

    if (leases.length > 0) {{
      const remaining: LeaseRecord[] = [];
      for (let i = 0; i < leases.length; i += 1) {{
        const lease = leases[i];
        if (!w.pools.isActive(lease.name)) {{
          // Already released on collision; stale release must return false.
          w.assert(!w.pools.release(lease.name), "stale pool release succeeded");
        }} else if (w.tick >= lease.expiresAt) {{
          w.assert(w.pools.release(lease.name), "expected active pool release");
        }} else {{
          remaining.push(lease);
        }}
      }}
      leases = remaining;
    }}

    // Non-pooled spawn/despawn churn exercising EntityAllocator slot reuse.
    if (localTicks % 15 === 3 && !ephemeralAlive) {{
      ephemeralAlive = w.spawnEntity({{
        name: "ephemeral",
        tags: ["temp"],
        position: [-sign * 1.8, 1.4, 0.0],
        bodyType: "dynamic",
        shape: "box",
        halfExtents: [0.22, 0.22, 0.22],
        linearVelocity: [sign * 2.5, -1.2, 0.0],
        color: [0.95, 0.35, 0.45, 1.0],
      }});
    }} else if (localTicks % 15 === 10 && ephemeralAlive) {{
      w.assert(w.despawnEntity("ephemeral"), "failed to despawn ephemeral entity");
      ephemeralAlive = false;
    }}

    // Spatial queries, events, particles, combat health, and HUD updates.
    if (localTicks % 10 === 0) {{
      w.raycast(0, 0.5, 0, sign, -0.4, 0, 8.0, "runner");
      w.overlapSphere([0, 0, 0], 3.0);
      w.events.read("pulse");
      w.events.emit("pulse", {{ tick: w.tick, stage: stageName }});
      w.components.query("journey");
      w.spawnParticles({{
        position: [0, 0.4, 0],
        velocity: [sign * 1.5, 2.0, 0],
        spread: 1.2,
        count: 4,
        lifetime: 0.25,
        size: 0.12,
        color: [0.95, 0.85, 0.35, 1.0],
      }});
      w.damage("runner", 5);
      w.setHealth("runner", 100);
      w.ui.clear();
      w.ui.bar(16, 16, 120, 12, 0.8);
      w.ui.text(16, 36, stageName + ":" + w.tick, 1.0);
    }}

    // Exercise bounded audio and log history buffers.
    if (localTicks % 20 === 0) {{
      w.playSound("ping", 0.25, 1.0, "sfx");
      w.log(stageName + ":" + w.tick);
    }}

    if (!preloaded && localTicks >= PRELOAD_AT) {{
      w.assert(w.preloadScene(nextScene), "preloadScene failed for " + nextScene);
      preloaded = true;
    }}

    if (localTicks >= SCENE_PERIOD) {{
      if (ephemeralAlive) {{
        w.despawnEntity("ephemeral");
        ephemeralAlive = false;
      }}
      w.assert(w.loadScene(nextScene), "loadScene failed for " + nextScene);
    }}
  }}

  function onCollision(w, ev) {{
    stageCollisions += 1;
    if (w.pools.poolOf(ev.entityA) === "sparks") {{
      w.pools.release(ev.entityA);
    }}
    if (w.pools.poolOf(ev.entityB) === "sparks") {{
      w.pools.release(ev.entityB);
    }}
  }}

  return {{ onInit, onFixedUpdate, onCollision }};
}}
"#
    );

    let stage_a_ts = r#"import { makeStageHandlers } from "./common.ts";
const handlers = makeStageHandlers("stage_a", "stage_b.toml", 1);
export function onInit(w) { handlers.onInit(w); }
export function onFixedUpdate(w) { handlers.onFixedUpdate(w); }
export function onCollision(w, ev) { handlers.onCollision(w, ev); }
"#;

    let stage_b_ts = r#"import { makeStageHandlers } from "./common.ts";
const handlers = makeStageHandlers("stage_b", "stage_a.toml", -1);
export function onInit(w) { handlers.onInit(w); }
export function onFixedUpdate(w) { handlers.onFixedUpdate(w); }
export function onCollision(w, ev) { handlers.onCollision(w, ev); }
"#;

    let entry_path = dir.join("entry.toml");
    fs::write(&entry_path, entry_toml)?;
    fs::write(
        dir.join("stage_a.toml"),
        stage_toml(
            &format!("soak-{mode}-stage-a"),
            "stage_b.toml",
            "stage_a.ts",
            "[0.32, 0.56, 0.88, 1.0]",
            -0.5,
        ),
    )?;
    fs::write(
        dir.join("stage_b.toml"),
        stage_toml(
            &format!("soak-{mode}-stage-b"),
            "stage_a.toml",
            "stage_b.ts",
            "[0.76, 0.36, 0.72, 1.0]",
            0.5,
        ),
    )?;
    fs::write(dir.join("entry.ts"), entry_ts)?;
    fs::write(dir.join("common.ts"), common_ts)?;
    fs::write(dir.join("stage_a.ts"), stage_a_ts)?;
    fs::write(dir.join("stage_b.ts"), stage_b_ts)?;
    Ok(entry_path)
}

// ---------------------------------------------------------------------------
// Continuous soak executor
// ---------------------------------------------------------------------------

fn intern_scene_name(name: &str) -> Cow<'static, str> {
    match name {
        "soak-2d-entry" => Cow::Borrowed("soak-2d-entry"),
        "soak-2d-stage-a" => Cow::Borrowed("soak-2d-stage-a"),
        "soak-2d-stage-b" => Cow::Borrowed("soak-2d-stage-b"),
        "soak-3d-entry" => Cow::Borrowed("soak-3d-entry"),
        "soak-3d-stage-a" => Cow::Borrowed("soak-3d-stage-a"),
        "soak-3d-stage-b" => Cow::Borrowed("soak-3d-stage-b"),
        other => Cow::Owned(other.to_owned()),
    }
}

pub fn run_mode_soak(mode: &str, opts: &SoakOptions) -> Result<ModeSoakReport> {
    ensure!(
        opts.warmup_ticks < opts.ticks,
        "--warmup-ticks ({}) must be strictly less than --ticks ({})",
        opts.warmup_ticks,
        opts.ticks
    );
    let measured_ticks = opts.ticks - opts.warmup_ticks;
    let dir = tempfile::tempdir().context("failed to create temporary soak project")?;
    let entry_path = write_soak_project(dir.path(), mode, opts.scene_period)?;

    // Pre-allocate sample vectors so recording samples does not grow heap buffers during measurement.
    let expected_samples = (measured_ticks / opts.sample_interval) as usize + 3;
    let mut samples: Vec<SoakSample> = Vec::with_capacity(expected_samples);
    let mut window_tps: Vec<f64> = Vec::with_capacity(expected_samples);

    reset_mode_peak_live();
    let mode_start = Instant::now();
    let mut sim = Simulation::from_scene_file_with_options(&entry_path, true, None)
        .with_context(|| format!("failed to initialize {mode} soak simulation"))?;

    let mut transitions: u64 = 0;
    let mut max_entity_count: usize = 0;
    let mut max_log_history: usize = 0;
    let mut max_audio_event_history: usize = 0;
    let mut max_particle_count: usize = 0;
    let mut render_snapshots_taken: u64 = 0;
    let mut drained_audio_events: u64 = 0;

    let mut pool_acquires_total: u64 = 0;
    let mut pool_releases_total: u64 = 0;
    let mut pool_reused_total: u64 = 0;
    let mut prev_scene_acquires: u64 = 0;
    let mut prev_scene_releases: u64 = 0;
    let mut prev_scene_reused: u64 = 0;

    let mut warmup_ms = 0.0f64;
    let mut measured_start_instant: Option<Instant> = None;
    let mut measured_start_heap: Option<HeapSnapshot> = None;
    let mut last_sample_instant = mode_start;
    let mut last_sample_tick: u64 = 0;
    let mut midpoint_instant: Option<Instant> = None;
    let midpoint_tick = opts.warmup_ticks + measured_ticks / 2;

    let mut record_sample = |phase: &'static str,
                             tick: u64,
                             now: Instant,
                             sim: &Simulation,
                             transitions: u64,
                             pool_acquires: u64,
                             pool_releases: u64,
                             pool_reused: u64,
                             max_entity_count: &mut usize,
                             max_log_history: &mut usize,
                             max_audio_event_history: &mut usize,
                             max_particle_count: &mut usize,
                             render_snapshots_taken: &mut u64,
                             last_sample_instant: &mut Instant,
                             last_sample_tick: &mut u64|
     -> Result<()> {
        let heap = capture_heap_snapshot();
        let proc_mem = sample_process_memory().unwrap_or_default();

        let snap = sim.snapshot();
        ensure!(
            snap.tick == tick,
            "{mode} soak tick mismatch: expected {tick}, got {}",
            snap.tick
        );
        ensure!(
            snap.persistent_entities == ["runner"],
            "{mode} soak lost persistent runner at tick {tick}: {:?}",
            snap.persistent_entities
        );
        ensure!(
            snap.entities.len() <= 48,
            "{mode} soak entity count grew unexpectedly to {} at tick {tick}",
            snap.entities.len()
        );
        ensure!(
            snap.logs.len() <= 2048,
            "{mode} soak logs exceeded cap: {}",
            snap.logs.len()
        );
        ensure!(
            snap.audio_events.len() <= 4096,
            "{mode} soak audio_events exceeded cap: {}",
            snap.audio_events.len()
        );
        ensure!(
            snap.particles.len() <= 1024,
            "{mode} soak particles exceeded cap: {}",
            snap.particles.len()
        );

        let rsnap = sim.render_snapshot();
        black_box(rsnap.entities.len());
        *render_snapshots_taken += 1;

        *max_entity_count = (*max_entity_count).max(snap.entities.len());
        *max_log_history = (*max_log_history).max(snap.logs.len());
        *max_audio_event_history = (*max_audio_event_history).max(snap.audio_events.len());
        *max_particle_count = (*max_particle_count).max(snap.particles.len());

        let scene_name = intern_scene_name(&snap.scene_name);
        let entity_count = snap.entities.len();
        drop(rsnap);
        drop(snap);

        let window_rate = if phase == "measured" && tick > *last_sample_tick {
            let dt_secs = now.duration_since(*last_sample_instant).as_secs_f64();
            let rate = if dt_secs > 0.0 {
                (tick - *last_sample_tick) as f64 / dt_secs
            } else {
                0.0
            };
            window_tps.push(rate);
            Some(rate)
        } else {
            None
        };

        samples.push(SoakSample {
            tick,
            phase: Cow::Borrowed(phase),
            elapsed_ms: now.duration_since(mode_start).as_secs_f64() * 1000.0,
            window_ticks_per_sec: window_rate,
            scene_name,
            transitions,
            entity_count,
            total_collisions: sim.total_collisions(),
            pool_acquires,
            pool_releases,
            pool_reused,
            rss_bytes: proc_mem.rss_bytes,
            rss_anon_bytes: proc_mem.rss_anon_bytes,
            hwm_bytes: proc_mem.hwm_bytes,
            vm_size_bytes: proc_mem.vm_size_bytes,
            rust_heap_live_bytes: heap.live_bytes,
            rust_heap_peak_bytes: heap.peak_live_bytes,
        });

        *last_sample_instant = now;
        *last_sample_tick = tick;
        Ok(())
    };

    for tick in 1..=opts.ticks {
        sim.step_once()
            .with_context(|| format!("{mode} soak failed at tick {tick}"))?;

        let drained = sim.drain_live_audio();
        drained_audio_events += drained.len() as u64;

        if sim.take_scene_transitioned() {
            transitions += 1;
            prev_scene_acquires = 0;
            prev_scene_releases = 0;
            prev_scene_reused = 0;
        }
        if let Some(stats) = sim.pool_stats("sparks") {
            pool_acquires_total += stats.acquires.saturating_sub(prev_scene_acquires);
            pool_releases_total += stats.releases.saturating_sub(prev_scene_releases);
            pool_reused_total += stats.reused.saturating_sub(prev_scene_reused);
            prev_scene_acquires = stats.acquires;
            prev_scene_releases = stats.releases;
            prev_scene_reused = stats.reused;
        }

        if tick % 25 == 0 {
            let rsnap = sim.render_snapshot();
            black_box(rsnap.entities.len());
            render_snapshots_taken += 1;
        }

        if tick == opts.warmup_ticks {
            let now = Instant::now();
            warmup_ms = now.duration_since(mode_start).as_secs_f64() * 1000.0;
            reset_mode_peak_live();
            measured_start_instant = Some(now);
            measured_start_heap = Some(capture_heap_snapshot());
            record_sample(
                "warmup_end",
                tick,
                now,
                &sim,
                transitions,
                pool_acquires_total,
                pool_releases_total,
                pool_reused_total,
                &mut max_entity_count,
                &mut max_log_history,
                &mut max_audio_event_history,
                &mut max_particle_count,
                &mut render_snapshots_taken,
                &mut last_sample_instant,
                &mut last_sample_tick,
            )?;
            continue;
        }

        if tick == midpoint_tick && tick > opts.warmup_ticks {
            midpoint_instant = Some(Instant::now());
        }

        if tick > opts.warmup_ticks
            && ((tick - opts.warmup_ticks).is_multiple_of(opts.sample_interval)
                || tick == opts.ticks)
        {
            let now = Instant::now();
            record_sample(
                "measured",
                tick,
                now,
                &sim,
                transitions,
                pool_acquires_total,
                pool_releases_total,
                pool_reused_total,
                &mut max_entity_count,
                &mut max_log_history,
                &mut max_audio_event_history,
                &mut max_particle_count,
                &mut render_snapshots_taken,
                &mut last_sample_instant,
                &mut last_sample_tick,
            )?;
        }
    }

    let mode_end = Instant::now();
    let end_heap = capture_heap_snapshot();
    let start_heap = measured_start_heap.unwrap_or(end_heap);
    let measured_start = measured_start_instant.unwrap_or(mode_start);
    let total_ms = mode_end.duration_since(mode_start).as_secs_f64() * 1000.0;
    let measured_ms = mode_end.duration_since(measured_start).as_secs_f64() * 1000.0;
    let measured_ticks_per_sec = if measured_ms > 0.0 {
        measured_ticks as f64 / (measured_ms / 1000.0)
    } else {
        0.0
    };

    let (first_half_tps, second_half_tps, throughput_drift_pct) =
        if let Some(mid) = midpoint_instant {
            let first_ticks = midpoint_tick.saturating_sub(opts.warmup_ticks);
            let second_ticks = opts.ticks.saturating_sub(midpoint_tick);
            let first_s = mid.duration_since(measured_start).as_secs_f64();
            let second_s = mode_end.duration_since(mid).as_secs_f64();
            let t1 = if first_s > 0.0 {
                first_ticks as f64 / first_s
            } else {
                measured_ticks_per_sec
            };
            let t2 = if second_s > 0.0 {
                second_ticks as f64 / second_s
            } else {
                measured_ticks_per_sec
            };
            let drift = if t1 > 0.0 {
                ((t2 - t1) / t1) * 100.0
            } else {
                0.0
            };
            (t1, t2, drift)
        } else {
            (measured_ticks_per_sec, measured_ticks_per_sec, 0.0)
        };

    let persistent_visits = sim
        .component("runner", "journey")
        .and_then(|v| v.get("visits").and_then(Value::as_u64))
        .unwrap_or(0);
    let total_collisions = sim.total_collisions();

    let expected_min_transitions = 1 + opts.ticks.saturating_sub(1) / opts.scene_period;
    ensure!(
        transitions >= expected_min_transitions,
        "{mode} soak completed {transitions} transitions, expected at least {expected_min_transitions}"
    );
    ensure!(
        persistent_visits == transitions,
        "{mode} soak persistent runner visits ({persistent_visits}) != transitions ({transitions})"
    );
    ensure!(
        total_collisions > 0,
        "{mode} soak recorded zero physics collisions"
    );
    ensure!(
        pool_acquires_total > 0 && pool_releases_total > 0,
        "{mode} soak did not exercise entity pool churn (acquires={pool_acquires_total}, releases={pool_releases_total})"
    );

    // Explicitly drop simulation before summarizing so teardown is exercised in every mode.
    drop(sim);

    let rss_points: Vec<(u64, u64)> = samples
        .iter()
        .filter_map(|s| s.rss_bytes.map(|b| (s.tick, b)))
        .collect();
    let rss_anon_points: Vec<(u64, u64)> = samples
        .iter()
        .filter_map(|s| s.rss_anon_bytes.map(|b| (s.tick, b)))
        .collect();
    let rust_live_points: Vec<(u64, u64)> = samples
        .iter()
        .map(|s| (s.tick, s.rust_heap_live_bytes))
        .collect();

    let allocated_delta = end_heap
        .allocated_bytes
        .saturating_sub(start_heap.allocated_bytes);
    let deallocated_delta = end_heap
        .deallocated_bytes
        .saturating_sub(start_heap.deallocated_bytes);

    let memory = ModeMemorySummary {
        process_memory_source: process_memory_source().to_owned(),
        post_warmup_samples: samples.len(),
        process_rss: summarize_memory_series(&rss_points),
        process_rss_anon: summarize_memory_series(&rss_anon_points),
        process_hwm_final_bytes: samples.last().and_then(|s| s.hwm_bytes),
        rust_heap_live: summarize_memory_series(&rust_live_points)
            .context("expected at least two post-warmup samples")?,
        measured_alloc_calls: end_heap.alloc_calls.saturating_sub(start_heap.alloc_calls),
        measured_dealloc_calls: end_heap
            .dealloc_calls
            .saturating_sub(start_heap.dealloc_calls),
        measured_realloc_calls: end_heap
            .realloc_calls
            .saturating_sub(start_heap.realloc_calls),
        measured_allocated_bytes: allocated_delta,
        measured_deallocated_bytes: deallocated_delta,
        measured_allocated_bytes_per_tick: if measured_ticks > 0 {
            allocated_delta as f64 / measured_ticks as f64
        } else {
            0.0
        },
    };

    let failures = evaluate_mode_thresholds(mode, &memory, opts);
    let passed = failures.is_empty();

    Ok(ModeSoakReport {
        mode: mode.to_owned(),
        ticks: opts.ticks,
        warmup_ticks: opts.warmup_ticks,
        measured_ticks,
        sample_interval: opts.sample_interval,
        scene_period: opts.scene_period,
        timing: ModeTimingSummary {
            warmup_ms,
            measured_ms,
            total_ms,
            measured_ticks_per_sec,
            window_ticks_per_sec: distribution(if window_tps.is_empty() {
                vec![measured_ticks_per_sec]
            } else {
                window_tps
            }),
            first_half_ticks_per_sec: first_half_tps,
            second_half_ticks_per_sec: second_half_tps,
            throughput_drift_pct,
        },
        lifecycle: ModeLifecycleSummary {
            transitions,
            expected_min_transitions,
            persistent_visits,
            total_collisions,
            max_entity_count,
            max_log_history,
            max_audio_event_history,
            max_particle_count,
            pool_acquires: pool_acquires_total,
            pool_releases: pool_releases_total,
            pool_reused: pool_reused_total,
            render_snapshots_taken,
            drained_audio_events,
        },
        memory,
        samples,
        passed,
        failures,
    })
}

pub fn run_soak(opts: &SoakOptions) -> Result<SoakReport> {
    ensure!(
        opts.warmup_ticks < opts.ticks,
        "--warmup-ticks ({}) must be less than --ticks ({})",
        opts.warmup_ticks,
        opts.ticks
    );
    enable_heap_tracking();

    let mode_list: &[&str] = match opts.mode {
        SoakModeArg::Both => &["2d", "3d"],
        SoakModeArg::Mode2D => &["2d"],
        SoakModeArg::Mode3D => &["3d"],
    };

    let mut modes = Vec::with_capacity(mode_list.len());
    let mut all_failures = Vec::new();
    for &mode in mode_list {
        let report = run_mode_soak(mode, opts)?;
        all_failures.extend(report.failures.clone());
        modes.push(report);
    }

    let report = SoakReport {
        schema_version: 1,
        engine_version: kardyn_core::VERSION.to_owned(),
        host: json!({
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "debug_assertions": cfg!(debug_assertions),
        }),
        config: json!({
            "mode": opts.mode,
            "ticks": opts.ticks,
            "warmup_ticks": opts.warmup_ticks,
            "sample_interval": opts.sample_interval,
            "scene_period": opts.scene_period,
            "max_rss_growth_kib": opts.max_rss_growth_kib,
            "max_rss_slope_kib_per_10k": opts.max_rss_slope_kib_per_10k,
            "max_rust_heap_growth_kib": opts.max_rust_heap_growth_kib,
            "max_rust_heap_slope_kib_per_10k": opts.max_rust_heap_slope_kib_per_10k,
        }),
        units: json!({
            "time": "ms",
            "throughput": "ticks/s",
            "memory": "bytes",
            "growth": "KiB",
            "slope": "KiB per 10000 ticks",
            "allocation_rate": "bytes/tick",
        }),
        coverage: json!({
            "simulation": "Continuous 2D (Box2D) and 3D (Jolt) fixed-tick stepping with TypeScript/QuickJS scripts, repeated preloadScene and loadScene transitions, persistent entity carry, entity pool acquire/release reuse, non-pooled spawn/despawn, components, events, spatial queries, particles, HUD, in-memory save slots, bounded log/audio queues, and periodic render snapshots.",
            "process_memory": "Linux /proc/self/status VmRSS, RssAnon, VmHWM, and VmSize sampled with a fixed stack buffer (zero heap allocations in the probe). Captures Rust, QuickJS C heap, Box2D, and Jolt resident pages at OS page granularity.",
            "rust_heap": "Lock-free GlobalAlloc wrapper tracking Rust live bytes, peak live bytes, and allocation throughput after warmup.",
        }),
        limits: vec![
            "Headless CPU simulation only; GPU device VRAM, wgpu render targets, and swapchain surfaces are not exercised by this soak binary (use `scripts/perf-gate.py compare --render` for offscreen rendering).".to_owned(),
            "Linux /proc/self/status reports resident physical pages at 4 KiB granularity and includes system allocator arena retention, which can stay flat or step slightly without a true object leak.".to_owned(),
            "On non-Linux platforms, OS RSS fields are null and only tracked Rust heap live bytes are reported.".to_owned(),
            "When --mode both runs in a single process, VmHWM reflects process-lifetime peak across both modes; per-mode growth and OLS slope use post-warmup samples within each mode.".to_owned(),
            "Save slots run in memory (test mode) so disk I/O and filesystem caching are excluded.".to_owned(),
        ],
        passed: all_failures.is_empty(),
        failures: all_failures,
        modes,
    };

    if let Some(out_path) = &opts.json_out {
        if let Some(parent) = out_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        fs::write(out_path, serde_json::to_string_pretty(&report)?)?;
    }

    Ok(report)
}

#[allow(dead_code)]
fn main() -> Result<()> {
    let opts = SoakOptions::parse();
    let report = run_soak(&opts)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    if !report.passed {
        bail!("soak gate failed:\n- {}", report.failures.join("\n- "));
    }
    Ok(())
}

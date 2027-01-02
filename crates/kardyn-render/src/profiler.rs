//! Native CPU phase and GPU timestamp-query profiling for `kardyn-render`.
//!
//! GPU pass timings use standard `wgpu::Features::TIMESTAMP_QUERY` render-pass
//! timestamp writes resolved into double-buffered readback buffers matching
//! [`crate::HeadlessRenderer`]'s ping-pong slots. Devices without timestamp
//! query support degrade gracefully while preserving CPU render timings.

use crate::RenderError;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Instant;

/// Maximum render passes timestamped in one frame (2 queries per pass).
pub const MAX_TIMESTAMPED_PASSES: usize = 32;
const MAX_QUERIES_PER_FRAME: u32 = (MAX_TIMESTAMPED_PASSES * 2) as u32;
const QUERY_BUFFER_BYTES: u64 = (MAX_QUERIES_PER_FRAME as u64) * (wgpu::QUERY_SIZE as u64);

/// Worst-case non-blur render passes emitted in one frame by `RenderCore::render_into_view`:
/// 3 shadow passes + `planar_reflection_depth` + `planar_reflection` + `depth_prepass` + `hdr_main`
/// + `ssao_depth` + 3 SSAO passes + `bloom_extract` + `post_composite_hud`.
const MAX_NON_BLUR_PASSES_PER_FRAME: usize = 13;
const _: () = assert!(
    MAX_NON_BLUR_PASSES_PER_FRAME + (crate::quality::MAX_BLOOM_BLUR_PASSES as usize) * 2
        <= MAX_TIMESTAMPED_PASSES
);

const MAP_PENDING: u8 = 0;
const MAP_OK: u8 = 1;
const MAP_ERR: u8 = 2;

/// Optional device features requested for GPU timestamp profiling.
pub(crate) const OPTIONAL_FEATURES: wgpu::Features = wgpu::Features::TIMESTAMP_QUERY;

/// Return the subset of profiling features supported by `adapter_features`.
pub(crate) fn optional_features(adapter_features: wgpu::Features) -> wgpu::Features {
    adapter_features & OPTIONAL_FEATURES
}

/// Device capability summary for GPU timestamp queries.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuTimestampCapabilities {
    /// True when the device enabled `wgpu::Features::TIMESTAMP_QUERY` and the
    /// queue reported a positive finite nanosecond period per tick.
    pub supported: bool,
    /// Nanoseconds per raw GPU timestamp tick (`queue.get_timestamp_period()`).
    pub timestamp_period_ns: Option<f64>,
    /// Human-readable reason when `supported` is false.
    pub unavailable_reason: Option<&'static str>,
}

impl GpuTimestampCapabilities {
    pub fn probe(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self::from_raw(
            device.features().contains(wgpu::Features::TIMESTAMP_QUERY),
            queue.get_timestamp_period(),
        )
    }

    fn from_raw(has_feature: bool, period_ns: f32) -> Self {
        if !has_feature {
            return Self {
                supported: false,
                timestamp_period_ns: None,
                unavailable_reason: Some("device does not support wgpu::Features::TIMESTAMP_QUERY"),
            };
        }
        let period = f64::from(period_ns);
        if !period.is_finite() || period <= 0.0 {
            return Self {
                supported: false,
                timestamp_period_ns: None,
                unavailable_reason: Some(
                    "queue returned non-positive or non-finite timestamp period",
                ),
            };
        }
        Self {
            supported: true,
            timestamp_period_ns: Some(period),
            unavailable_reason: None,
        }
    }
}

/// CPU wall-clock timings for one rendered frame, in milliseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CpuFrameTimings {
    /// Setup before scene batching (font, MSAA targets, environment map, lights, frusta, occluders).
    pub prepare_ms: f64,
    /// CPU scene culling, material grouping, and mesh batch construction.
    pub scene_build_ms: f64,
    /// Texture, mesh, joint, uniform, debug, HUD, and instance buffer uploads.
    pub upload_ms: f64,
    /// Command encoder pass recording, offscreen copy, query resolution, and finish.
    pub encode_ms: f64,
    /// `wgpu::Queue::submit` wall time.
    pub submit_ms: f64,
    /// `HeadlessRenderer::read_submitted_frame` wall time (GPU wait, pixel copy, timestamp readback).
    pub readback_wait_ms: f64,
}

impl CpuFrameTimings {
    /// Total host submission time before blocking readback (`prepare + scene_build + upload + encode + submit`).
    pub fn total_submit_ms(&self) -> f64 {
        self.prepare_ms + self.scene_build_ms + self.upload_ms + self.encode_ms + self.submit_ms
    }
}

/// One GPU render pass timestamp measurement, in milliseconds.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuPassTiming {
    pub name: &'static str,
    pub duration_ms: f64,
}

/// Resolved GPU timestamp timings for one rendered frame, in milliseconds.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuFrameTimings {
    /// Nanoseconds per raw GPU timestamp tick used to convert these timings.
    pub timestamp_period_ns: f64,
    /// Sum of all recorded render pass durations in this frame.
    pub total_pass_ms: f64,
    /// Elapsed GPU clock from earliest pass start to latest pass end in this frame.
    pub span_ms: f64,
    /// Per-pass GPU timings in submission order.
    pub passes: Vec<GpuPassTiming>,
}

/// Combined CPU and GPU profile for one completed offscreen frame.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameProfile {
    pub cpu: CpuFrameTimings,
    pub gpu: Option<GpuFrameTimings>,
    pub gpu_unavailable_reason: Option<&'static str>,
}

#[derive(Debug, Clone, Copy)]
struct RecordedPass {
    name: &'static str,
    begin_index: u32,
    end_index: u32,
}

struct GpuSlotResources {
    query_set: wgpu::QuerySet,
    resolve_buf: wgpu::Buffer,
    readback_buf: wgpu::Buffer,
    recorded_passes: Vec<RecordedPass>,
    dropped_passes: usize,
    pending_resolve: bool,
    mapped_len: u64,
    map_state: Arc<AtomicU8>,
}

impl GpuSlotResources {
    fn new(device: &wgpu::Device, slot: usize) -> Self {
        let query_set = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some(if slot == 0 {
                "kardyn-profile-queries-0"
            } else {
                "kardyn-profile-queries-1"
            }),
            ty: wgpu::QueryType::Timestamp,
            count: MAX_QUERIES_PER_FRAME,
        });
        let resolve_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kardyn-profile-query-resolve"),
            size: QUERY_BUFFER_BYTES,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kardyn-profile-query-readback"),
            size: QUERY_BUFFER_BYTES,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Self {
            query_set,
            resolve_buf,
            readback_buf,
            recorded_passes: Vec::with_capacity(MAX_TIMESTAMPED_PASSES),
            dropped_passes: 0,
            pending_resolve: false,
            mapped_len: 0,
            map_state: Arc::new(AtomicU8::new(MAP_PENDING)),
        }
    }

    fn cancel_map(&mut self) {
        if self.mapped_len > 0 {
            self.readback_buf.unmap();
            self.mapped_len = 0;
        }
        self.pending_resolve = false;
    }
}

#[derive(Default)]
struct ProfileSlot {
    active_frame: bool,
    prepare_start: Option<Instant>,
    scene_build_start: Option<Instant>,
    upload_start: Option<Instant>,
    encode_start: Option<Instant>,
    submit_start: Option<Instant>,
    cpu: CpuFrameTimings,
    gpu: Option<GpuSlotResources>,
}

/// Internal CPU/GPU frame profiler stored inside `RenderCore`.
///
/// Inactive by default so normal rendering paths incur no GPU query or buffer overhead.
pub(crate) struct RenderProfiler {
    enabled: bool,
    gpu_timestamps_enabled: bool,
    warned_pass_cap: bool,
    capabilities: GpuTimestampCapabilities,
    active_slot: Option<usize>,
    slots: [ProfileSlot; 2],
    last_frame: Option<FrameProfile>,
}

impl RenderProfiler {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self {
            enabled: false,
            gpu_timestamps_enabled: true,
            warned_pass_cap: false,
            capabilities: GpuTimestampCapabilities::probe(device, queue),
            active_slot: None,
            slots: [ProfileSlot::default(), ProfileSlot::default()],
            last_frame: None,
        }
    }

    pub(crate) fn capabilities(&self) -> &GpuTimestampCapabilities {
        &self.capabilities
    }

    pub(crate) fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.active_slot = None;
            for slot in &mut self.slots {
                slot.active_frame = false;
                if let Some(gpu) = slot.gpu.as_mut() {
                    gpu.cancel_map();
                    gpu.recorded_passes.clear();
                    gpu.dropped_passes = 0;
                }
            }
        }
    }

    pub(crate) fn set_gpu_timestamps_enabled(&mut self, enabled: bool) {
        self.gpu_timestamps_enabled = enabled;
    }

    pub(crate) fn gpu_timestamps_active(&self) -> bool {
        self.enabled && self.gpu_timestamps_enabled && self.capabilities.supported
    }

    pub(crate) fn begin_frame(&mut self, slot_idx: usize, device: &wgpu::Device) {
        if !self.enabled {
            return;
        }
        let use_gpu = self.gpu_timestamps_enabled && self.capabilities.supported;
        let slot = &mut self.slots[slot_idx];
        slot.active_frame = true;
        slot.prepare_start = None;
        slot.scene_build_start = None;
        slot.upload_start = None;
        slot.encode_start = None;
        slot.submit_start = None;
        slot.cpu = CpuFrameTimings::default();
        if use_gpu {
            let gpu = slot
                .gpu
                .get_or_insert_with(|| GpuSlotResources::new(device, slot_idx));
            gpu.cancel_map();
            gpu.recorded_passes.clear();
            gpu.dropped_passes = 0;
        } else if let Some(gpu) = slot.gpu.as_mut() {
            gpu.cancel_map();
            gpu.recorded_passes.clear();
            gpu.dropped_passes = 0;
        }
        self.active_slot = Some(slot_idx);
    }

    pub(crate) fn abort_frame(&mut self) {
        if let Some(idx) = self.active_slot.take() {
            let slot = &mut self.slots[idx];
            slot.active_frame = false;
            if let Some(gpu) = slot.gpu.as_mut() {
                gpu.cancel_map();
                gpu.recorded_passes.clear();
                gpu.dropped_passes = 0;
            }
        }
    }

    pub(crate) fn mark_prepare_start(&mut self) {
        if let Some(slot) = self.active_slot.map(|i| &mut self.slots[i]) {
            slot.prepare_start = Some(Instant::now());
        }
    }

    pub(crate) fn mark_scene_build_start(&mut self) {
        if let Some(slot) = self.active_slot.map(|i| &mut self.slots[i]) {
            let now = Instant::now();
            if let Some(t0) = slot.prepare_start.take() {
                slot.cpu.prepare_ms = elapsed_ms(t0, now);
            }
            slot.scene_build_start = Some(now);
        }
    }

    pub(crate) fn mark_upload_start(&mut self) {
        if let Some(slot) = self.active_slot.map(|i| &mut self.slots[i]) {
            let now = Instant::now();
            if let Some(t0) = slot.scene_build_start.take() {
                slot.cpu.scene_build_ms = elapsed_ms(t0, now);
            }
            slot.upload_start = Some(now);
        }
    }

    pub(crate) fn mark_encode_start(&mut self) {
        if let Some(slot) = self.active_slot.map(|i| &mut self.slots[i]) {
            let now = Instant::now();
            if let Some(t0) = slot.upload_start.take() {
                slot.cpu.upload_ms = elapsed_ms(t0, now);
            }
            slot.encode_start = Some(now);
        }
    }

    /// Allocate a pair of begin/end timestamp queries for one render pass on the active frame.
    pub(crate) fn pass_timestamp_writes(
        &mut self,
        name: &'static str,
    ) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        if !self.gpu_timestamps_active() {
            return None;
        }
        let idx = self.active_slot?;
        let gpu = self.slots[idx].gpu.as_mut()?;
        if gpu.recorded_passes.len() >= MAX_TIMESTAMPED_PASSES {
            gpu.dropped_passes += 1;
            if !self.warned_pass_cap {
                self.warned_pass_cap = true;
                eprintln!(
                    "[profiler] frame exceeded MAX_TIMESTAMPED_PASSES ({MAX_TIMESTAMPED_PASSES}); omitting GPU timestamp for pass {name:?}"
                );
            }
            return None;
        }
        let begin_index = (gpu.recorded_passes.len() * 2) as u32;
        let end_index = begin_index + 1;
        gpu.recorded_passes.push(RecordedPass {
            name,
            begin_index,
            end_index,
        });
        Some(wgpu::RenderPassTimestampWrites {
            query_set: &gpu.query_set,
            beginning_of_pass_write_index: Some(begin_index),
            end_of_pass_write_index: Some(end_index),
        })
    }

    /// Resolve recorded timestamp queries into the active slot's readback buffer before `encoder.finish()`.
    pub(crate) fn finish_encode(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let Some(idx) = self.active_slot else {
            return;
        };
        if self.gpu_timestamps_active()
            && let Some(gpu) = self.slots[idx].gpu.as_mut()
            && !gpu.recorded_passes.is_empty()
        {
            let query_count = (gpu.recorded_passes.len() * 2) as u32;
            let byte_len = u64::from(query_count) * u64::from(wgpu::QUERY_SIZE);
            encoder.resolve_query_set(&gpu.query_set, 0..query_count, &gpu.resolve_buf, 0);
            encoder.copy_buffer_to_buffer(&gpu.resolve_buf, 0, &gpu.readback_buf, 0, byte_len);
            gpu.pending_resolve = true;
        }
    }

    pub(crate) fn mark_submit_start(&mut self) {
        if let Some(slot) = self.active_slot.map(|i| &mut self.slots[i]) {
            let now = Instant::now();
            if let Some(t0) = slot.encode_start.take() {
                slot.cpu.encode_ms = elapsed_ms(t0, now);
            }
            slot.submit_start = Some(now);
        }
    }

    pub(crate) fn finish_submit(&mut self) {
        if let Some(idx) = self.active_slot.take() {
            let slot = &mut self.slots[idx];
            if let Some(t0) = slot.submit_start.take() {
                slot.cpu.submit_ms = t0.elapsed().as_secs_f64() * 1000.0;
            }
        }
    }

    /// Initiate async mapping of the slot's timestamp readback buffer so it completes
    /// on the same `device.poll` as the RGBA frame readback.
    pub(crate) fn prepare_readback(&mut self, slot_idx: usize) -> Option<Instant> {
        let slot = &mut self.slots[slot_idx];
        if !slot.active_frame {
            return None;
        }
        let start = Instant::now();
        if let Some(gpu) = slot.gpu.as_mut()
            && gpu.pending_resolve
            && !gpu.recorded_passes.is_empty()
        {
            let byte_len =
                u64::from((gpu.recorded_passes.len() * 2) as u32) * u64::from(wgpu::QUERY_SIZE);
            gpu.map_state.store(MAP_PENDING, Ordering::Release);
            let state = Arc::clone(&gpu.map_state);
            gpu.readback_buf
                .slice(..byte_len)
                .map_async(wgpu::MapMode::Read, move |res| {
                    state.store(
                        if res.is_ok() { MAP_OK } else { MAP_ERR },
                        Ordering::Release,
                    );
                });
            gpu.mapped_len = byte_len;
        }
        Some(start)
    }

    pub(crate) fn cancel_readback(&mut self, slot_idx: usize) {
        let slot = &mut self.slots[slot_idx];
        slot.active_frame = false;
        if let Some(gpu) = slot.gpu.as_mut() {
            gpu.cancel_map();
        }
    }

    pub(crate) fn complete_readback(
        &mut self,
        slot_idx: usize,
        readback_start: Option<Instant>,
    ) -> Result<(), RenderError> {
        let Some(start) = readback_start else {
            return Ok(());
        };
        // Reuse the previous profile's pass Vec capacity across frames.
        let mut passes_out = self
            .last_frame
            .take()
            .and_then(|prev| prev.gpu.map(|g| g.passes))
            .unwrap_or_else(|| Vec::with_capacity(MAX_TIMESTAMPED_PASSES));
        passes_out.clear();

        let slot = &mut self.slots[slot_idx];
        slot.active_frame = false;

        let mut gpu_timings = None;
        let mut unavailable_reason = None;

        if let Some(gpu) = slot.gpu.as_mut()
            && gpu.mapped_len > 0
        {
            let byte_len = gpu.mapped_len;
            let map_state = gpu.map_state.load(Ordering::Acquire);
            if map_state != MAP_OK {
                gpu.cancel_map();
                return Err(RenderError::Readback(
                    "GPU timestamp readback buffer mapping failed".into(),
                ));
            }
            let slice = gpu.readback_buf.slice(..byte_len);
            let mapped = slice.get_mapped_range().map_err(|e| {
                gpu.cancel_map();
                RenderError::Readback(format!("GPU timestamp readback range error: {e}"))
            })?;
            let period_ns = self.capabilities.timestamp_period_ns.unwrap_or(0.0);
            let mut raw = [0u64; MAX_QUERIES_PER_FRAME as usize];
            let count = (byte_len as usize) / (wgpu::QUERY_SIZE as usize);
            let (chunks, _) = mapped.as_chunks::<8>();
            for (dst, &chunk) in raw[..count].iter_mut().zip(chunks) {
                *dst = u64::from_le_bytes(chunk);
            }
            drop(mapped);
            gpu.readback_buf.unmap();
            gpu.mapped_len = 0;
            gpu.pending_resolve = false;

            gpu_timings =
                decode_gpu_frame(&gpu.recorded_passes, &raw[..count], period_ns, passes_out);
        } else if !self.capabilities.supported {
            unavailable_reason = self.capabilities.unavailable_reason;
        } else if !self.gpu_timestamps_enabled {
            unavailable_reason = Some("disabled by profiler configuration");
        } else {
            unavailable_reason = Some("no render passes were timestamped in this frame");
        }

        slot.cpu.readback_wait_ms = start.elapsed().as_secs_f64() * 1000.0;

        self.last_frame = Some(FrameProfile {
            cpu: slot.cpu,
            gpu: gpu_timings,
            gpu_unavailable_reason: unavailable_reason,
        });
        Ok(())
    }

    pub(crate) fn last_frame(&self) -> Option<&FrameProfile> {
        self.last_frame.as_ref()
    }
}

fn elapsed_ms(start: Instant, end: Instant) -> f64 {
    end.saturating_duration_since(start).as_secs_f64() * 1000.0
}

fn decode_gpu_frame(
    recorded: &[RecordedPass],
    raw: &[u64],
    period_ns: f64,
    mut passes: Vec<GpuPassTiming>,
) -> Option<GpuFrameTimings> {
    if recorded.is_empty() || !period_ns.is_finite() || period_ns <= 0.0 {
        return None;
    }
    passes.clear();
    let mut total_pass_ms = 0.0;
    let mut min_start = u64::MAX;
    let mut max_end = 0u64;
    let mut saw_valid = false;

    for pass in recorded {
        let begin = *raw.get(pass.begin_index as usize)?;
        let end = *raw.get(pass.end_index as usize)?;
        let delta_ticks = end.saturating_sub(begin);
        let duration_ms = (delta_ticks as f64) * period_ns / 1_000_000.0;
        total_pass_ms += duration_ms;
        min_start = min_start.min(begin);
        max_end = max_end.max(end);
        saw_valid = true;
        passes.push(GpuPassTiming {
            name: pass.name,
            duration_ms,
        });
    }

    if !saw_valid {
        return None;
    }

    let span_ticks = max_end.saturating_sub(min_start);
    let span_ms = (span_ticks as f64) * period_ns / 1_000_000.0;
    Some(GpuFrameTimings {
        timestamp_period_ns: period_ns,
        total_pass_ms,
        span_ms,
        passes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HeadlessRenderer;
    use kardyn_core::{
        CameraDesc, EntityId, EntitySnapshot, LightingDesc, PhysicsMode, PostProcessDesc,
        RenderPrimitive, WorldSnapshot,
    };

    #[test]
    fn optional_features_mask_and_preserve_existing_features() {
        let with_both = wgpu::Features::TEXTURE_COMPRESSION_BC | wgpu::Features::TIMESTAMP_QUERY;
        let combined =
            (with_both & wgpu::Features::TEXTURE_COMPRESSION_BC) | optional_features(with_both);
        assert!(combined.contains(wgpu::Features::TEXTURE_COMPRESSION_BC));
        assert!(combined.contains(wgpu::Features::TIMESTAMP_QUERY));

        let without_ts = wgpu::Features::TEXTURE_COMPRESSION_BC;
        let combined_no_ts =
            (without_ts & wgpu::Features::TEXTURE_COMPRESSION_BC) | optional_features(without_ts);
        assert!(combined_no_ts.contains(wgpu::Features::TEXTURE_COMPRESSION_BC));
        assert!(!combined_no_ts.contains(wgpu::Features::TIMESTAMP_QUERY));
    }

    #[test]
    fn capability_probe_reports_explicit_reasons() {
        let missing = GpuTimestampCapabilities::from_raw(false, 10.0);
        assert!(!missing.supported);
        assert!(missing.timestamp_period_ns.is_none());
        assert!(
            missing
                .unavailable_reason
                .unwrap()
                .contains("TIMESTAMP_QUERY")
        );

        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            let cap = GpuTimestampCapabilities::from_raw(true, bad);
            assert!(!cap.supported);
            assert!(cap.timestamp_period_ns.is_none());
            assert!(cap.unavailable_reason.is_some());
        }

        let ok = GpuTimestampCapabilities::from_raw(true, 10.0);
        assert!(ok.supported);
        assert_eq!(ok.timestamp_period_ns, Some(10.0));
        assert!(ok.unavailable_reason.is_none());
    }

    #[test]
    fn decode_gpu_frame_converts_ticks_handles_overlap_and_clamps_inverted_deltas() {
        let recorded = [
            RecordedPass {
                name: "shadow_near",
                begin_index: 0,
                end_index: 1,
            },
            RecordedPass {
                name: "hdr_main",
                begin_index: 2,
                end_index: 3,
            },
            RecordedPass {
                name: "post_composite_hud",
                begin_index: 4,
                end_index: 5,
            },
        ];
        // 10 ns/tick:
        // shadow_near: 100_000 ticks = 1.0 ms (1_000..101_000)
        // hdr_main (overlapping start): 200_000 ticks = 2.0 ms (51_000..251_000)
        // post_composite_hud (inverted raw ticks clamped to 0): 251_000..250_900
        let raw = [1_000, 101_000, 51_000, 251_000, 251_000, 250_900];
        let frame = decode_gpu_frame(&recorded, &raw, 10.0, Vec::new()).unwrap();
        assert_eq!(frame.passes.len(), 3);
        assert!((frame.passes[0].duration_ms - 1.0).abs() < 1e-9);
        assert!((frame.passes[1].duration_ms - 2.0).abs() < 1e-9);
        assert_eq!(frame.passes[2].duration_ms, 0.0);
        assert!((frame.total_pass_ms - 3.0).abs() < 1e-9);
        // Span = (251_000 - 1_000) * 10 ns = 2.5 ms (< total_pass_ms due to overlap).
        assert!((frame.span_ms - 2.5).abs() < 1e-9);
    }

    fn sample_3d_snapshot() -> WorldSnapshot {
        WorldSnapshot {
            font: None,
            scene_name: "profiler-test".into(),
            mode: PhysicsMode::Mode3D,
            tick: 1,
            elapsed_secs: 1.0 / 60.0,
            background: [0.1, 0.15, 0.25, 1.0],
            camera: CameraDesc {
                position: [0.0, 2.5, 6.0],
                target: [0.0, 0.5, 0.0],
                fov_deg: 60.0,
                ..Default::default()
            },
            lighting: LightingDesc {
                shadows: true,
                intensity: 1.0,
                ..Default::default()
            },
            post_process: PostProcessDesc {
                bloom_intensity: 0.3,
                ssao_intensity: 0.4,
                tonemap: true,
                ..Default::default()
            },
            point_lights: vec![],
            entities: vec![EntitySnapshot {
                npc: None,
                combat: None,
                id: EntityId::new(1, 1),
                name: "box".into(),
                tags: vec![],
                position: [0.0, 0.5, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
                linear_velocity: [0.0; 3],
                angular_velocity: [0.0; 3],
                heightfield: None,
                terrain: None,
                primitive: Some(RenderPrimitive::Box),
                color: [0.8, 0.4, 0.2, 1.0],
                render_size: [1.0, 1.0, 1.0],
                mesh_path: None,
                texture_path: None,
                normal_texture_path: None,
                metallic_roughness_texture_path: None,
                normal_scale: 1.0,
                emissive: [0.0; 3],
                uv_rect: [0.0, 0.0, 1.0, 1.0],
                metallic: 0.1,
                roughness: 0.6,
                camera_space: false,
                cast_shadow: true,
                alpha_mode: None,
                alpha_cutoff: 0.5,
                double_sided: false,
                animation: None,
            }],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            components: Default::default(),
            events: Default::default(),
            impacts: Default::default(),
            persistent_entities: vec![],
            logs: vec![],
        }
    }

    #[test]
    fn profiler_degrades_gracefully_on_device_without_timestamp_feature() {
        let mut desc = crate::native_instance_descriptor();
        if cfg!(target_os = "linux") {
            desc.flags.insert(wgpu::InstanceFlags::DISCARD_HAL_LABELS);
        }
        let instance = wgpu::Instance::new(desc);
        let adapter = pollster::block_on(crate::request_best_adapter(&instance, None)).unwrap();
        // Deliberately request empty features so TIMESTAMP_QUERY is absent on the device.
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: wgpu::Features::empty(),
            label: Some("kardyn-no-ts-test-device"),
            ..Default::default()
        }))
        .unwrap();

        let mut profiler = RenderProfiler::new(&device, &queue);
        assert!(!profiler.capabilities().supported);
        assert!(profiler.capabilities().timestamp_period_ns.is_none());
        assert!(
            profiler
                .capabilities()
                .unavailable_reason
                .unwrap()
                .contains("TIMESTAMP_QUERY")
        );

        profiler.set_enabled(true);
        assert!(!profiler.gpu_timestamps_active());
        profiler.begin_frame(0, &device);
        profiler.mark_prepare_start();
        profiler.mark_scene_build_start();
        profiler.mark_upload_start();
        profiler.mark_encode_start();
        assert!(profiler.pass_timestamp_writes("main").is_none());

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        profiler.finish_encode(&mut encoder);
        profiler.mark_submit_start();
        queue.submit(Some(encoder.finish()));
        profiler.finish_submit();

        let readback_start = profiler.prepare_readback(0);
        profiler.complete_readback(0, readback_start).unwrap();

        let profile = profiler.last_frame().expect("CPU profile recorded");
        assert!(profile.gpu.is_none());
        assert!(
            profile
                .gpu_unavailable_reason
                .unwrap()
                .contains("TIMESTAMP_QUERY")
        );
        assert!(profile.cpu.prepare_ms >= 0.0);
        assert!(profile.cpu.readback_wait_ms >= 0.0);
    }

    #[test]
    fn headless_renderer_records_cpu_and_gpu_profiles_and_ping_pong_slots() {
        let mut renderer = HeadlessRenderer::new().unwrap();
        let snap = sample_3d_snapshot();

        // Disabled by default: no profile recorded.
        let _ = renderer
            .render_to_rgba(&snap, &snap.camera, 160, 120, None)
            .unwrap();
        assert!(renderer.last_frame_profile().is_none());

        renderer.set_profiling_enabled(true);

        // Exercise ping-pong overlap: submit both slots before reading either back.
        let slot0 = renderer
            .submit_rgba_frame(&snap, &snap.camera, 160, 120, None)
            .unwrap();
        let slot1 = renderer
            .submit_rgba_frame(&snap, &snap.camera, 160, 120, None)
            .unwrap();
        assert_ne!(slot0, slot1);

        let mut pixels = Vec::new();
        for slot in [slot0, slot1] {
            renderer.read_submitted_frame(slot, &mut pixels).unwrap();
            let profile = renderer.last_frame_profile().expect("frame profile");
            assert!(profile.cpu.prepare_ms >= 0.0 && profile.cpu.prepare_ms.is_finite());
            assert!(profile.cpu.scene_build_ms >= 0.0 && profile.cpu.scene_build_ms.is_finite());
            assert!(profile.cpu.upload_ms >= 0.0 && profile.cpu.upload_ms.is_finite());
            assert!(profile.cpu.encode_ms >= 0.0 && profile.cpu.encode_ms.is_finite());
            assert!(profile.cpu.submit_ms >= 0.0 && profile.cpu.submit_ms.is_finite());
            assert!(
                profile.cpu.readback_wait_ms >= 0.0 && profile.cpu.readback_wait_ms.is_finite()
            );

            if renderer.gpu_timestamp_capabilities().supported {
                let gpu = profile.gpu.as_ref().expect("GPU timestamps collected");
                assert!(gpu.timestamp_period_ns > 0.0);
                assert!(gpu.total_pass_ms >= 0.0 && gpu.total_pass_ms.is_finite());
                assert!(gpu.span_ms >= 0.0 && gpu.span_ms.is_finite());
                assert!(
                    gpu.passes.iter().any(|p| p.name == "hdr_main"),
                    "expected hdr_main in {:?}",
                    gpu.passes
                );
                assert!(
                    gpu.passes.iter().any(|p| p.name == "post_composite_hud"),
                    "expected post_composite_hud in {:?}",
                    gpu.passes
                );
            } else {
                assert!(profile.gpu.is_none());
                assert!(profile.gpu_unavailable_reason.is_some());
            }
        }

        // Disabling GPU timestamps preserves CPU profiling and reports graceful absence.
        renderer.set_gpu_timestamps_enabled(false);
        let _ = renderer
            .render_to_rgba(&snap, &snap.camera, 160, 120, None)
            .unwrap();
        let profile = renderer.last_frame_profile().expect("CPU-only profile");
        assert!(profile.gpu.is_none());
        assert!(profile.gpu_unavailable_reason.is_some());
        assert!(profile.cpu.total_submit_ms() >= 0.0);
    }

    #[test]
    fn manual_excessive_bloom_blur_passes_clamps_and_keeps_all_gpu_pass_timestamps() {
        use crate::quality::{MAX_BLOOM_BLUR_PASSES, QualityPreset, QualitySettings};
        use kardyn_core::PointLightDesc;

        let manual = QualitySettings {
            bloom: true,
            bloom_blur_passes: 24,
            ..QualityPreset::High.settings()
        };
        let mut renderer = HeadlessRenderer::with_quality(manual).unwrap();
        assert_eq!(renderer.quality().bloom_blur_passes, MAX_BLOOM_BLUR_PASSES);

        let mut snap = sample_3d_snapshot();
        // Exercise the worst-case pass budget including planar_reflection_depth (large scissor + masked draw).
        snap.entities[0].alpha_mode = Some(kardyn_core::AlphaMode::Mask);
        snap.entities[0].alpha_cutoff = 0.5;
        snap.lighting.planar_reflection = Some(kardyn_core::PlanarReflection {
            center: [0.0, 0.0, 0.0],
            half_extents: [8.0, 0.1, 8.0],
            strength: 0.8,
            ripple: 0.0,
            water: false,
        });
        snap.point_lights.push(PointLightDesc {
            name: "spot".into(),
            position: [0.0, 4.0, 0.5],
            color: [1.0, 0.9, 0.7],
            intensity: 12.0,
            range: 12.0,
            direction: Some([0.0, -1.0, 0.0]),
            cone_deg: Some(45.0),
            shadow_caster: true,
        });

        renderer.set_profiling_enabled(true);
        let _ = renderer
            .render_to_rgba(&snap, &snap.camera, 640, 480, None)
            .unwrap();
        let profile = renderer.last_frame_profile().expect("frame profile");

        if renderer.gpu_timestamp_capabilities().supported {
            let gpu = profile.gpu.as_ref().expect("GPU timestamps collected");
            let expected_passes =
                MAX_NON_BLUR_PASSES_PER_FRAME + (MAX_BLOOM_BLUR_PASSES as usize) * 2;
            assert_eq!(
                gpu.passes.len(),
                expected_passes,
                "expected all {expected_passes} passes without truncation, got {:?}",
                gpu.passes
            );
            assert!(gpu.passes.len() <= MAX_TIMESTAMPED_PASSES);
            for required in [
                "shadow_near",
                "shadow_far",
                "shadow_spot",
                "planar_reflection_depth",
                "planar_reflection",
                "depth_prepass",
                "hdr_main",
                "ssao_depth",
                "ssao",
                "ssao_blur_h",
                "ssao_blur_v",
                "bloom_extract",
                "post_composite_hud",
            ] {
                assert!(
                    gpu.passes.iter().any(|p| p.name == required),
                    "missing {required} in {:?}",
                    gpu.passes
                );
            }
            assert_eq!(
                gpu.passes
                    .iter()
                    .filter(|p| p.name == "bloom_blur_h")
                    .count(),
                MAX_BLOOM_BLUR_PASSES as usize
            );
            assert_eq!(
                gpu.passes
                    .iter()
                    .filter(|p| p.name == "bloom_blur_v")
                    .count(),
                MAX_BLOOM_BLUR_PASSES as usize
            );
            assert_eq!(
                gpu.passes.last().map(|p| p.name),
                Some("post_composite_hud")
            );
            assert_eq!(
                renderer.core.profiler.slots[0]
                    .gpu
                    .as_ref()
                    .map(|g| g.dropped_passes),
                Some(0)
            );
        }
    }

    #[test]
    fn profiler_tracks_dropped_passes_when_pass_cap_is_exceeded() {
        let renderer = HeadlessRenderer::new().unwrap();
        if !renderer.gpu_timestamp_capabilities().supported {
            return;
        }
        let mut profiler = RenderProfiler::new(&renderer.core.device, &renderer.core.queue);
        profiler.set_enabled(true);
        profiler.begin_frame(0, &renderer.core.device);

        for _ in 0..MAX_TIMESTAMPED_PASSES {
            assert!(profiler.pass_timestamp_writes("bloom_blur_h").is_some());
        }
        assert!(
            profiler
                .pass_timestamp_writes("post_composite_hud")
                .is_none()
        );
        assert!(
            profiler
                .pass_timestamp_writes("scale_resample_hud")
                .is_none()
        );
        assert_eq!(profiler.slots[0].gpu.as_ref().unwrap().dropped_passes, 2);
        assert!(profiler.warned_pass_cap);

        profiler.abort_frame();
        assert_eq!(profiler.slots[0].gpu.as_ref().unwrap().dropped_passes, 0);
    }
}

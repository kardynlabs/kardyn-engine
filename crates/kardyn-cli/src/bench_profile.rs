//! Distribution aggregation and JSON report builders for `kardyn bench` CPU, GPU, and memory profiling.

use crate::bench_memory::{self, MemoryRunSample};
use kardyn_render::{FrameProfile, GpuTimestampCapabilities};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// Known render pass names emitted by `kardyn-render`, pre-registered to avoid
/// per-frame map growth inside measured benchmark loops.
const KNOWN_PASS_NAMES: [&str; 19] = [
    "shadow_near",
    "shadow_far",
    "shadow_spot",
    "planar_reflection_depth",
    "planar_reflection",
    "depth_prepass",
    "main",
    "hdr_main",
    "ssao_depth",
    "ssao",
    "ssao_blur_h",
    "ssao_blur_v",
    "ssao_clear",
    "bloom_extract",
    "bloom_blur_h",
    "bloom_blur_v",
    "bloom_clear",
    "post_composite_hud",
    "scale_resample_hud",
];

pub(crate) fn distribution(mut values: Vec<f64>) -> Value {
    debug_assert!(
        !values.is_empty(),
        "distribution requires at least one value"
    );
    values.sort_unstable_by(f64::total_cmp);
    // Nearest rank, including the single-sample case.
    let percentile = |p: usize| values[(p * values.len()).div_ceil(100) - 1];
    json!({
        "count": values.len(),
        "min": values[0],
        "p50": percentile(50),
        "p95": percentile(95),
        "p99": percentile(99),
        "max": percentile(100)
    })
}

/// Pre-allocated accumulator for CPU simulation/render timings, GPU pass timestamps,
/// and per-run memory samples.
pub(crate) struct BenchProfileCollector {
    sim_total_ms: Vec<f64>,
    sim_script_ms: Vec<f64>,
    sim_physics_ms: Vec<f64>,
    sim_other_ms: Vec<f64>,
    sim_render_observer_ms: Vec<f64>,

    memory_samples: Vec<MemoryRunSample>,

    render_enabled: bool,
    gpu_timestamps_requested: bool,
    snapshot_ms: Vec<f64>,
    prepare_ms: Vec<f64>,
    scene_build_ms: Vec<f64>,
    upload_ms: Vec<f64>,
    encode_ms: Vec<f64>,
    submit_ms: Vec<f64>,
    readback_wait_ms: Vec<f64>,
    total_submit_ms: Vec<f64>,

    gpu_total_pass_ms: Vec<f64>,
    gpu_span_ms: Vec<f64>,
    gpu_passes_ms: BTreeMap<&'static str, Vec<f64>>,
    gpu_frame_pass_scratch: Vec<(&'static str, f64)>,
    gpu_unavailable_reason: Option<String>,
}

impl BenchProfileCollector {
    pub(crate) fn new(
        sample_count: usize,
        total_measured_frames: usize,
        render_enabled: bool,
        gpu_timestamps_requested: bool,
    ) -> Self {
        let frame_cap = if render_enabled {
            total_measured_frames
        } else {
            0
        };
        let mut gpu_passes_ms = BTreeMap::new();
        if render_enabled && gpu_timestamps_requested {
            for name in KNOWN_PASS_NAMES {
                gpu_passes_ms.insert(name, Vec::with_capacity(frame_cap));
            }
        }
        Self {
            sim_total_ms: Vec::with_capacity(sample_count),
            sim_script_ms: Vec::with_capacity(sample_count),
            sim_physics_ms: Vec::with_capacity(sample_count),
            sim_other_ms: Vec::with_capacity(sample_count),
            sim_render_observer_ms: Vec::with_capacity(sample_count),
            memory_samples: Vec::with_capacity(sample_count),
            render_enabled,
            gpu_timestamps_requested,
            snapshot_ms: Vec::with_capacity(frame_cap),
            prepare_ms: Vec::with_capacity(frame_cap),
            scene_build_ms: Vec::with_capacity(frame_cap),
            upload_ms: Vec::with_capacity(frame_cap),
            encode_ms: Vec::with_capacity(frame_cap),
            submit_ms: Vec::with_capacity(frame_cap),
            readback_wait_ms: Vec::with_capacity(frame_cap),
            total_submit_ms: Vec::with_capacity(frame_cap),
            gpu_total_pass_ms: Vec::with_capacity(if gpu_timestamps_requested {
                frame_cap
            } else {
                0
            }),
            gpu_span_ms: Vec::with_capacity(if gpu_timestamps_requested {
                frame_cap
            } else {
                0
            }),
            gpu_passes_ms,
            gpu_frame_pass_scratch: Vec::with_capacity(32),
            gpu_unavailable_reason: None,
        }
    }

    pub(crate) fn record_measured_frame(
        &mut self,
        snapshot_ms: f64,
        profile: Option<&FrameProfile>,
    ) {
        self.snapshot_ms.push(snapshot_ms);
        let Some(profile) = profile else {
            return;
        };
        let cpu = profile.cpu;
        self.prepare_ms.push(cpu.prepare_ms);
        self.scene_build_ms.push(cpu.scene_build_ms);
        self.upload_ms.push(cpu.upload_ms);
        self.encode_ms.push(cpu.encode_ms);
        self.submit_ms.push(cpu.submit_ms);
        self.readback_wait_ms.push(cpu.readback_wait_ms);
        self.total_submit_ms.push(cpu.total_submit_ms());

        if let Some(gpu) = &profile.gpu {
            self.gpu_total_pass_ms.push(gpu.total_pass_ms);
            self.gpu_span_ms.push(gpu.span_ms);
            // Aggregate repeated passes of the same name within one frame (e.g. two bloom blur passes).
            self.gpu_frame_pass_scratch.clear();
            for pass in &gpu.passes {
                if let Some((_, sum)) = self
                    .gpu_frame_pass_scratch
                    .iter_mut()
                    .find(|(name, _)| *name == pass.name)
                {
                    *sum += pass.duration_ms;
                } else {
                    self.gpu_frame_pass_scratch
                        .push((pass.name, pass.duration_ms));
                }
            }
            for &(name, duration_ms) in &self.gpu_frame_pass_scratch {
                self.gpu_passes_ms
                    .entry(name)
                    .or_default()
                    .push(duration_ms);
            }
        } else if self.gpu_unavailable_reason.is_none()
            && let Some(reason) = profile.gpu_unavailable_reason
        {
            self.gpu_unavailable_reason = Some(reason.to_string());
        }
    }

    pub(crate) fn record_measured_run(
        &mut self,
        total_ms: f64,
        script_ms: f64,
        physics_ms: f64,
        render_observer_ms: f64,
        memory: MemoryRunSample,
    ) {
        let sim_total = (total_ms - render_observer_ms).max(0.0);
        let sim_other = (sim_total - script_ms - physics_ms).max(0.0);
        self.sim_total_ms.push(sim_total);
        self.sim_script_ms.push(script_ms);
        self.sim_physics_ms.push(physics_ms);
        self.sim_other_ms.push(sim_other);
        self.sim_render_observer_ms.push(render_observer_ms);
        self.memory_samples.push(memory);
    }

    pub(crate) fn build_profiling_json(&self) -> Value {
        json!({
            "units": {
                "time": "ms"
            },
            "coverage": {
                "cpu_simulation": "Per-run wall-clock distributions for pure simulation time (total excluding render callback), script callbacks (script), physics stepping (physics), remaining runtime work (other), and full render observer wall time (render_observer, including snapshot creation and drop, render submit/readback, and frame profile recording).",
                "cpu_render": "Per-frame CPU render breakdown inside render.cpu_ms when --render is enabled (snapshot, prepare, scene_build, upload, encode, submit, readback_wait, total_submit).",
                "gpu_render": "Actual wgpu render-pass timestamp queries inside render.gpu when --render is enabled and the graphics device supports wgpu::Features::TIMESTAMP_QUERY; explicit graceful absence otherwise."
            },
            "simulation_ms": {
                "total": distribution(self.sim_total_ms.clone()),
                "script": distribution(self.sim_script_ms.clone()),
                "physics": distribution(self.sim_physics_ms.clone()),
                "other": distribution(self.sim_other_ms.clone()),
                "render_observer": distribution(self.sim_render_observer_ms.clone())
            }
        })
    }

    pub(crate) fn build_memory_json(&self) -> Value {
        let rss_end: Vec<f64> = self
            .memory_samples
            .iter()
            .filter_map(|s| s.process_rss_bytes_end.map(|b| b as f64))
            .collect();
        let rss_end_summary = (!rss_end.is_empty()).then(|| distribution(rss_end));

        json!({
            "units": bench_memory::units_json(),
            "coverage": bench_memory::coverage_json(),
            "samples": self.memory_samples,
            "summary": {
                "alloc_calls": distribution(self.memory_samples.iter().map(|s| s.alloc_calls as f64).collect()),
                "dealloc_calls": distribution(self.memory_samples.iter().map(|s| s.dealloc_calls as f64).collect()),
                "realloc_calls": distribution(self.memory_samples.iter().map(|s| s.realloc_calls as f64).collect()),
                "allocated_bytes": distribution(self.memory_samples.iter().map(|s| s.allocated_bytes as f64).collect()),
                "deallocated_bytes": distribution(self.memory_samples.iter().map(|s| s.deallocated_bytes as f64).collect()),
                "net_bytes": distribution(self.memory_samples.iter().map(|s| s.net_bytes as f64).collect()),
                "peak_live_bytes": distribution(self.memory_samples.iter().map(|s| s.peak_live_bytes as f64).collect()),
                "peak_delta_bytes": distribution(self.memory_samples.iter().map(|s| s.peak_delta_bytes as f64).collect()),
                "allocated_bytes_per_tick": distribution(self.memory_samples.iter().map(|s| s.allocated_bytes_per_tick).collect()),
                "process_rss_bytes_end": rss_end_summary
            }
        })
    }

    pub(crate) fn build_render_cpu_json(&self) -> Value {
        debug_assert!(self.render_enabled);
        json!({
            "units": {
                "time": "ms"
            },
            "coverage": "Per-frame host wall-clock timings pooled across all measured frames: snapshot (WorldSnapshot creation), prepare, scene_build, upload, encode, submit, total_submit (prepare through submit), and readback_wait (map_async, device.poll GPU wait, RGBA copy, timestamp readback).",
            "snapshot": distribution(self.snapshot_ms.clone()),
            "prepare": distribution(self.prepare_ms.clone()),
            "scene_build": distribution(self.scene_build_ms.clone()),
            "upload": distribution(self.upload_ms.clone()),
            "encode": distribution(self.encode_ms.clone()),
            "submit": distribution(self.submit_ms.clone()),
            "total_submit": distribution(self.total_submit_ms.clone()),
            "readback_wait": distribution(self.readback_wait_ms.clone())
        })
    }

    pub(crate) fn build_render_gpu_json(&self, capabilities: &GpuTimestampCapabilities) -> Value {
        let coverage = json!({
            "measured": "Actual GPU render pass execution time via wgpu::RenderPassTimestampWrites (beginning_of_pass and end_of_pass) resolved with resolve_query_set and scaled by queue.get_timestamp_period().",
            "total_pass_ms": "Sum of individual render pass GPU durations within each frame. Can exceed span_ms when the GPU overlaps passes.",
            "span_ms": "Elapsed GPU clock from earliest pass start to latest pass end within each frame.",
            "excluded": [
                "Offscreen texture-to-buffer readback copies (copy_texture_to_buffer) and query resolution transfers outside render passes.",
                "CPU-side command encoding, queue submission overhead, and host map/poll synchronization.",
                "Cached shadow passes skipped by the renderer are omitted from that frame's pass list (reflected in each pass distribution count)."
            ]
        });
        let units = json!({
            "time": "ms",
            "timestamp_period": "ns/tick"
        });

        let available = self.gpu_timestamps_requested
            && capabilities.supported
            && !self.gpu_total_pass_ms.is_empty();

        if !available {
            let reason = if !capabilities.supported {
                capabilities
                    .unavailable_reason
                    .unwrap_or("device does not support wgpu::Features::TIMESTAMP_QUERY")
                    .to_string()
            } else if !self.gpu_timestamps_requested {
                "disabled by --no-gpu-timestamps".to_string()
            } else {
                self.gpu_unavailable_reason
                    .clone()
                    .unwrap_or_else(|| "no GPU timestamp samples were recorded".to_string())
            };
            return json!({
                "supported": capabilities.supported,
                "available": false,
                "source": "wgpu_timestamp_query",
                "reason": reason,
                "timestamp_period_ns": Value::Null,
                "units": units,
                "coverage": coverage,
                "frames_measured": 0,
                "total_pass_ms": Value::Null,
                "span_ms": Value::Null,
                "passes_ms": {}
            });
        }

        let mut passes = Map::new();
        for (&name, values) in &self.gpu_passes_ms {
            if !values.is_empty() {
                passes.insert(name.to_string(), distribution(values.clone()));
            }
        }

        json!({
            "supported": true,
            "available": true,
            "source": "wgpu_timestamp_query",
            "reason": Value::Null,
            "timestamp_period_ns": capabilities.timestamp_period_ns,
            "units": units,
            "coverage": coverage,
            "frames_measured": self.gpu_total_pass_ms.len(),
            "total_pass_ms": distribution(self.gpu_total_pass_ms.clone()),
            "span_ms": distribution(self.gpu_span_ms.clone()),
            "passes_ms": passes
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kardyn_render::{CpuFrameTimings, GpuFrameTimings, GpuPassTiming};

    #[test]
    fn aggregates_repeated_passes_per_frame_and_builds_distributions() {
        let mut collector = BenchProfileCollector::new(1, 2, true, true);
        for scale in [1.0, 2.0] {
            let profile = FrameProfile {
                cpu: CpuFrameTimings {
                    prepare_ms: 0.1 * scale,
                    scene_build_ms: 0.2 * scale,
                    upload_ms: 0.3 * scale,
                    encode_ms: 0.4 * scale,
                    submit_ms: 0.05 * scale,
                    readback_wait_ms: 0.5 * scale,
                },
                gpu: Some(GpuFrameTimings {
                    timestamp_period_ns: 10.0,
                    total_pass_ms: 1.15 * scale,
                    span_ms: 1.1 * scale,
                    passes: vec![
                        GpuPassTiming {
                            name: "planar_reflection",
                            duration_ms: 0.25 * scale,
                        },
                        GpuPassTiming {
                            name: "hdr_main",
                            duration_ms: 0.5 * scale,
                        },
                        GpuPassTiming {
                            name: "bloom_blur_h",
                            duration_ms: 0.1 * scale,
                        },
                        GpuPassTiming {
                            name: "bloom_blur_h",
                            duration_ms: 0.3 * scale,
                        },
                    ],
                }),
                gpu_unavailable_reason: None,
            };
            collector.record_measured_frame(0.05 * scale, Some(&profile));
        }

        let caps = GpuTimestampCapabilities {
            supported: true,
            timestamp_period_ns: Some(10.0),
            unavailable_reason: None,
        };
        let gpu = collector.build_render_gpu_json(&caps);
        assert_eq!(gpu["supported"], true);
        assert_eq!(gpu["available"], true);
        assert_eq!(gpu["frames_measured"], 2);
        assert_eq!(gpu["timestamp_period_ns"], 10.0);
        let reflection = &gpu["passes_ms"]["planar_reflection"];
        assert_eq!(reflection["count"], 2);
        assert_eq!(reflection["min"], 0.25);
        assert_eq!(reflection["max"], 0.5);
        // Repeated bloom_blur_h passes summed within each frame: 0.4 ms and 0.8 ms.
        assert_eq!(gpu["passes_ms"]["bloom_blur_h"]["count"], 2);
        assert!((gpu["passes_ms"]["bloom_blur_h"]["min"].as_f64().unwrap() - 0.4).abs() < 1e-9);
        assert!((gpu["passes_ms"]["bloom_blur_h"]["max"].as_f64().unwrap() - 0.8).abs() < 1e-9);
        assert!(gpu["passes_ms"].get("shadow_near").is_none());
    }

    #[test]
    fn builds_graceful_absence_when_unsupported_or_disabled() {
        let collector = BenchProfileCollector::new(1, 2, true, true);
        let unsupported = GpuTimestampCapabilities {
            supported: false,
            timestamp_period_ns: None,
            unavailable_reason: Some("device does not support wgpu::Features::TIMESTAMP_QUERY"),
        };
        let json = collector.build_render_gpu_json(&unsupported);
        assert_eq!(json["supported"], false);
        assert_eq!(json["available"], false);
        assert_eq!(json["frames_measured"], 0);
        assert_eq!(json["total_pass_ms"], Value::Null);
        assert_eq!(json["span_ms"], Value::Null);
        assert!(json["reason"].as_str().unwrap().contains("TIMESTAMP_QUERY"));

        let disabled_collector = BenchProfileCollector::new(1, 2, true, false);
        let supported = GpuTimestampCapabilities {
            supported: true,
            timestamp_period_ns: Some(10.0),
            unavailable_reason: None,
        };
        let disabled = disabled_collector.build_render_gpu_json(&supported);
        assert_eq!(disabled["supported"], true);
        assert_eq!(disabled["available"], false);
        assert!(
            disabled["reason"]
                .as_str()
                .unwrap()
                .contains("--no-gpu-timestamps")
        );
    }
}

//! Native `wgpu::PipelineCache` management and diagnostics for render pipelines.
//!
//! Pipeline cache blobs are kept strictly process-local and keyed by
//! `wgpu::util::pipeline_cache_key(&adapter_info)`. Because
//! `wgpu::Device::create_pipeline_cache` is `unsafe` for arbitrary bytes, only
//! blobs returned by `wgpu::PipelineCache::get_data()` in the current process
//! for a matching adapter key and shader/driver fingerprint can ever seed a new
//! cache. No bytes from disk or external inputs are accepted.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

const CACHE_SCHEMA_VERSION: u32 = 1;
const ENV_SHADER_CACHE: &str = "KARDYN_SHADER_CACHE";

const BUILTIN_SHADERS: &[(&str, &str)] = &[
    ("shadow.wgsl", include_str!("shadow.wgsl")),
    ("skinned_shadow.wgsl", include_str!("skinned_shadow.wgsl")),
    ("shader.wgsl", include_str!("shader.wgsl")),
    ("skinned_vs.wgsl", include_str!("skinned_vs.wgsl")),
    ("sky.wgsl", include_str!("sky.wgsl")),
    ("debug.wgsl", include_str!("debug.wgsl")),
    ("hud.wgsl", include_str!("hud.wgsl")),
    ("ssao.wgsl", include_str!("ssao.wgsl")),
    ("post.wgsl", include_str!("post.wgsl")),
];

/// Outcome of shader pipeline cache setup for a renderer initialization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShaderCacheStatus {
    /// Native `wgpu::PipelineCache` seeded from a validated process-local entry
    /// produced earlier in this process for the same adapter key and fingerprint.
    WarmHit,
    /// Native `wgpu::PipelineCache` started empty and captured compiled pipeline
    /// binaries into the process-local store.
    ColdMiss,
    /// An entry existed for this adapter key, but its shader or driver fingerprint
    /// changed. The stale entry was evicted and rebuilt from an empty cache.
    InvalidatedRebuild,
    /// The adapter backend does not provide a `wgpu::util::pipeline_cache_key`
    /// (for example Metal, DX12, OpenGL, or WebGPU). Pipelines compiled safely
    /// with `cache: None`.
    FallbackUnsupportedAdapter,
    /// The adapter supports pipeline caches, but the `wgpu::Device` did not enable
    /// `wgpu::Features::PIPELINE_CACHE` (for example mobile or a custom device).
    /// Pipelines compiled safely with `cache: None`.
    FallbackFeatureDisabled,
    /// Native pipeline caching was disabled via `KARDYN_SHADER_CACHE=0`.
    /// Pipelines compiled safely with `cache: None`.
    FallbackDisabledByEnv,
    /// `wgpu` reported an error creating the native pipeline cache; the renderer
    /// fell back safely to `cache: None`.
    FallbackInitError,
}

impl ShaderCacheStatus {
    /// Returns `true` when a live `wgpu::PipelineCache` backed render pipeline compilation.
    pub const fn is_native_cache_active(self) -> bool {
        matches!(
            self,
            Self::WarmHit | Self::ColdMiss | Self::InvalidatedRebuild
        )
    }

    /// Returns `true` when compilation used the safe `cache: None` fallback path.
    pub const fn is_fallback(self) -> bool {
        !self.is_native_cache_active()
    }

    /// Short kebab-case label suitable for diagnostic strings and logs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WarmHit => "warm-hit",
            Self::ColdMiss => "cold-miss",
            Self::InvalidatedRebuild => "invalidated-rebuild",
            Self::FallbackUnsupportedAdapter => "fallback-unsupported-adapter",
            Self::FallbackFeatureDisabled => "fallback-feature-disabled",
            Self::FallbackDisabledByEnv => "fallback-disabled-by-env",
            Self::FallbackInitError => "fallback-init-error",
        }
    }
}

/// Diagnostics recorded during native shader module and render pipeline compilation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShaderCacheDiagnostics {
    /// Cache outcome or fallback reason for this renderer initialization.
    pub status: ShaderCacheStatus,
    /// Adapter backend reported by `wgpu::Device::adapter_info`.
    pub backend: wgpu::Backend,
    /// Adapter name reported by `wgpu::Device::adapter_info`.
    pub adapter_name: String,
    /// Key returned by `wgpu::util::pipeline_cache_key(&adapter_info)`, when supported.
    pub adapter_key: Option<String>,
    /// True when `wgpu::Features::PIPELINE_CACHE` was enabled on the device.
    pub feature_enabled: bool,
    /// Stable 64-bit digest of the compiled WGSL shader sources and cache schema.
    pub shader_fingerprint: u64,
    /// Number of shader modules compiled during initialization.
    pub shader_modules_compiled: usize,
    /// Number of render pipelines created during initialization.
    pub pipelines_compiled: usize,
    /// Number of render pipelines created with `cache: Some(&pipeline_cache)`.
    pub pipelines_with_cache: usize,
    /// Byte length of the process-local blob fed into `create_pipeline_cache`.
    pub seeded_bytes: usize,
    /// Byte length returned by `PipelineCache::get_data()` after compilation.
    pub captured_bytes: usize,
    /// True when this initialization wrote or updated an entry in the process-local store.
    pub updated_process_cache: bool,
    /// Accumulated microseconds spent compiling WGSL shader modules.
    pub shader_compile_time_us: u64,
    /// Accumulated microseconds spent creating render pipelines.
    pub pipeline_compile_time_us: u64,
    /// Total wall-clock microseconds from cache session start through capture.
    pub total_compile_time_us: u64,
    /// Cumulative warm hits recorded by the backing process-local store.
    pub store_hits: u64,
    /// Cumulative cold misses recorded by the backing process-local store.
    pub store_misses: u64,
    /// Cumulative invalidations recorded by the backing process-local store.
    pub store_invalidations: u64,
    /// Number of distinct adapter entries currently held in the backing store.
    pub store_entries: usize,
}

impl ShaderCacheDiagnostics {
    /// Format a compact single-line summary of shader compilation and cache state.
    pub fn summary(&self) -> String {
        let key = self.adapter_key.as_deref().unwrap_or("none");
        format!(
            "shader-cache status={} backend={:?} key={} shaders={} pipelines={}/{} seeded={}B captured={}B compile_us={}",
            self.status.as_str(),
            self.backend,
            key,
            self.shader_modules_compiled,
            self.pipelines_with_cache,
            self.pipelines_compiled,
            self.seeded_bytes,
            self.captured_bytes,
            self.total_compile_time_us,
        )
    }
}

/// Process-local shader pipeline cache store statistics.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShaderCacheStoreStats {
    pub entries: usize,
    pub total_bytes: usize,
    pub hits: u64,
    pub misses: u64,
    pub invalidations: u64,
    pub stores: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ShaderCacheFingerprint {
    schema_version: u32,
    engine_version: &'static str,
    backend: wgpu::Backend,
    vendor: u32,
    device: u32,
    driver: String,
    driver_info: String,
    shader_digest: u64,
}

impl ShaderCacheFingerprint {
    fn for_adapter(info: &wgpu::AdapterInfo, shader_digest: u64) -> Self {
        Self {
            schema_version: CACHE_SCHEMA_VERSION,
            engine_version: env!("CARGO_PKG_VERSION"),
            backend: info.backend,
            vendor: info.vendor,
            device: info.device,
            driver: info.driver.clone(),
            driver_info: info.driver_info.clone(),
            shader_digest,
        }
    }
}

/// Pipeline cache bytes strictly captured from `wgpu::PipelineCache::get_data()`
/// within this process. Private construction guarantees arbitrary or disk bytes
/// cannot be passed to `wgpu::Device::create_pipeline_cache`.
#[derive(Clone)]
struct VerifiedPipelineBlob {
    adapter_key: String,
    fingerprint: ShaderCacheFingerprint,
    bytes: Arc<[u8]>,
}

impl VerifiedPipelineBlob {
    fn capture(
        cache: &wgpu::PipelineCache,
        adapter_key: String,
        fingerprint: ShaderCacheFingerprint,
    ) -> Option<Self> {
        let data = cache.get_data()?;
        if data.is_empty() {
            return None;
        }
        Some(Self {
            adapter_key,
            fingerprint,
            bytes: Arc::from(data.into_boxed_slice()),
        })
    }
}

#[derive(Default)]
struct StoreState {
    entries: HashMap<String, VerifiedPipelineBlob>,
    generation: u64,
    hits: u64,
    misses: u64,
    invalidations: u64,
    stores: u64,
}

impl StoreState {
    fn stats(&self) -> ShaderCacheStoreStats {
        let total_bytes = self.entries.values().map(|blob| blob.bytes.len()).sum();
        ShaderCacheStoreStats {
            entries: self.entries.len(),
            total_bytes,
            hits: self.hits,
            misses: self.misses,
            invalidations: self.invalidations,
            stores: self.stores,
        }
    }
}

enum LookupOutcome {
    Hit {
        blob: VerifiedPipelineBlob,
        generation: u64,
    },
    Miss {
        generation: u64,
    },
    Invalidated {
        generation: u64,
    },
}

/// Thread-safe, process-local store of verified native pipeline cache blobs.
pub(crate) struct ShaderCacheStore {
    state: Mutex<StoreState>,
}

impl ShaderCacheStore {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(StoreState::default()),
        }
    }

    pub(crate) fn stats(&self) -> ShaderCacheStoreStats {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.stats()
    }

    fn lookup(&self, adapter_key: &str, fingerprint: &ShaderCacheFingerprint) -> LookupOutcome {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let matches = state
            .entries
            .get(adapter_key)
            .map(|entry| entry.adapter_key == adapter_key && entry.fingerprint == *fingerprint);

        match matches {
            Some(true) => {
                let blob = state.entries[adapter_key].clone();
                state.hits += 1;
                LookupOutcome::Hit {
                    blob,
                    generation: state.generation,
                }
            }
            Some(false) => {
                state.entries.remove(adapter_key);
                state.invalidations += 1;
                LookupOutcome::Invalidated {
                    generation: state.generation,
                }
            }
            None => {
                state.misses += 1;
                LookupOutcome::Miss {
                    generation: state.generation,
                }
            }
        }
    }

    fn commit(
        &self,
        observed_generation: u64,
        was_warm_hit: bool,
        blob: VerifiedPipelineBlob,
    ) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.generation != observed_generation {
            return false;
        }
        let should_store = match state.entries.get(&blob.adapter_key) {
            None => true,
            Some(existing) if existing.fingerprint != blob.fingerprint => true,
            Some(existing) if existing.bytes.as_ref() == blob.bytes.as_ref() => false,
            Some(existing) if was_warm_hit => blob.bytes.len() > existing.bytes.len(),
            Some(existing) => blob.bytes.len() >= existing.bytes.len(),
        };
        if !should_store {
            return false;
        }
        state.entries.insert(blob.adapter_key.clone(), blob);
        state.stores += 1;
        true
    }

    pub(crate) fn invalidate_adapter(&self, adapter_key: &str) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let removed = state.entries.remove(adapter_key).is_some();
        if removed {
            state.invalidations += 1;
            state.generation = state.generation.wrapping_add(1);
        }
        removed
    }

    pub(crate) fn clear(&self) -> usize {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let removed = state.entries.len();
        state.entries.clear();
        if removed > 0 {
            state.invalidations += removed as u64;
        }
        state.generation = state.generation.wrapping_add(1);
        removed
    }
}

static PROCESS_STORE: OnceLock<Arc<ShaderCacheStore>> = OnceLock::new();

fn global_store() -> Arc<ShaderCacheStore> {
    Arc::clone(PROCESS_STORE.get_or_init(|| Arc::new(ShaderCacheStore::new())))
}

thread_local! {
    static SCOPED_STORE: RefCell<Option<Arc<ShaderCacheStore>>> = const { RefCell::new(None) };
}

fn active_store() -> Arc<ShaderCacheStore> {
    SCOPED_STORE
        .with(|slot| slot.borrow().as_ref().map(Arc::clone))
        .unwrap_or_else(global_store)
}

#[cfg(test)]
pub(crate) fn with_scoped_store<R>(store: Arc<ShaderCacheStore>, f: impl FnOnce() -> R) -> R {
    struct RestoreGuard(Option<Arc<ShaderCacheStore>>);
    impl Drop for RestoreGuard {
        fn drop(&mut self) {
            let prev = self.0.take();
            SCOPED_STORE.with(|slot| {
                *slot.borrow_mut() = prev;
            });
        }
    }

    let prev = SCOPED_STORE.with(|slot| slot.borrow_mut().replace(store));
    let _guard = RestoreGuard(prev);
    f()
}

/// Resolve the `wgpu` adapter cache key used to partition native pipeline caches.
pub fn adapter_cache_key(info: &wgpu::AdapterInfo) -> Option<String> {
    wgpu::util::pipeline_cache_key(info)
}

/// Deterministic 64-bit digest of the built-in WGSL shader sources and cache schema.
pub fn builtin_shader_fingerprint() -> u64 {
    static DIGEST: OnceLock<u64> = OnceLock::new();
    *DIGEST.get_or_init(|| compute_shader_fingerprint(CACHE_SCHEMA_VERSION, BUILTIN_SHADERS))
}

/// Snapshot of the default process-local shader pipeline cache store.
pub fn process_cache_stats() -> ShaderCacheStoreStats {
    global_store().stats()
}

/// Evict the cached pipeline entry for one `wgpu` adapter cache key.
/// Returns `true` if an entry existed and was removed.
pub fn invalidate_adapter_cache(adapter_key: &str) -> bool {
    global_store().invalidate_adapter(adapter_key)
}

/// Evict all cached pipeline entries from the process-local store.
/// Returns the number of adapter entries removed.
pub fn clear_process_cache() -> usize {
    global_store().clear()
}

fn compute_shader_fingerprint(schema_version: u32, shaders: &[(&str, &str)]) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    let mut hash = FNV_OFFSET;
    hash = fnv1a64_update(hash, &schema_version.to_le_bytes());
    hash = fnv1a64_update(hash, env!("CARGO_PKG_VERSION").as_bytes());
    hash = fnv1a64_update(hash, &(shaders.len() as u64).to_le_bytes());
    for (name, source) in shaders {
        hash = fnv1a64_update(hash, &(name.len() as u64).to_le_bytes());
        hash = fnv1a64_update(hash, name.as_bytes());
        hash = fnv1a64_update(hash, &(source.len() as u64).to_le_bytes());
        hash = fnv1a64_update(hash, source.as_bytes());
    }
    hash
}

fn fnv1a64_update(mut hash: u64, bytes: &[u8]) -> u64 {
    const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

fn env_cache_enabled() -> bool {
    match std::env::var(ENV_SHADER_CACHE) {
        Ok(value) => !is_env_disabled_value(&value),
        Err(_) => true,
    }
}

fn is_env_disabled_value(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "off" | "no"
    )
}

fn create_native_pipeline_cache(
    device: &wgpu::Device,
    seeded: Option<&VerifiedPipelineBlob>,
) -> Result<wgpu::PipelineCache, wgpu::Error> {
    let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let oom_scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let internal_scope = device.push_error_scope(wgpu::ErrorFilter::Internal);

    let desc = wgpu::PipelineCacheDescriptor {
        label: Some("kardyn-render-pipeline-cache"),
        data: seeded.map(|blob| blob.bytes.as_ref()),
        fallback: true,
    };
    // SAFETY: `desc.data` is either `None` or sourced from a `VerifiedPipelineBlob`
    // produced earlier in this process by `wgpu::PipelineCache::get_data()` for the
    // exact same `wgpu::util::pipeline_cache_key` and validated adapter/shader fingerprint.
    // `VerifiedPipelineBlob` cannot be constructed from disk or arbitrary caller bytes.
    let cache = unsafe { device.create_pipeline_cache(&desc) };

    let internal_err = pollster::block_on(internal_scope.pop());
    let oom_err = pollster::block_on(oom_scope.pop());
    let validation_err = pollster::block_on(validation_scope.pop());
    if let Some(err) = validation_err.or(oom_err).or(internal_err) {
        return Err(err);
    }
    Ok(cache)
}

/// Scoped native shader compilation and pipeline caching session for one `RenderCore`.
pub(crate) struct PipelineCacheSession {
    store: Arc<ShaderCacheStore>,
    cache: Option<wgpu::PipelineCache>,
    status: ShaderCacheStatus,
    backend: wgpu::Backend,
    adapter_name: String,
    adapter_key: Option<String>,
    feature_enabled: bool,
    fingerprint: ShaderCacheFingerprint,
    observed_generation: u64,
    seeded_bytes: usize,
    started_at: Instant,
    shader_modules_compiled: Cell<usize>,
    pipelines_compiled: Cell<usize>,
    pipelines_with_cache: Cell<usize>,
    shader_compile_ns: Cell<u64>,
    pipeline_compile_ns: Cell<u64>,
}

impl PipelineCacheSession {
    pub(crate) fn begin(device: &wgpu::Device) -> Self {
        Self::begin_with_options(
            device,
            active_store(),
            builtin_shader_fingerprint(),
            env_cache_enabled(),
        )
    }

    fn begin_with_options(
        device: &wgpu::Device,
        store: Arc<ShaderCacheStore>,
        shader_digest: u64,
        enabled: bool,
    ) -> Self {
        let started_at = Instant::now();
        let adapter_info = device.adapter_info();
        let backend = adapter_info.backend;
        let adapter_name = adapter_info.name.clone();
        let adapter_key = adapter_cache_key(&adapter_info);
        let feature_enabled = device.features().contains(wgpu::Features::PIPELINE_CACHE);
        let fingerprint = ShaderCacheFingerprint::for_adapter(&adapter_info, shader_digest);

        let mut cache = None;
        let status;
        let mut observed_generation = 0;
        let mut seeded_bytes = 0;

        if !enabled {
            status = ShaderCacheStatus::FallbackDisabledByEnv;
        } else if let Some(key) = adapter_key.as_deref() {
            if !feature_enabled {
                status = ShaderCacheStatus::FallbackFeatureDisabled;
            } else {
                let (seeded_blob, lookup_status, generation) = match store.lookup(key, &fingerprint)
                {
                    LookupOutcome::Hit { blob, generation } => {
                        (Some(blob), ShaderCacheStatus::WarmHit, generation)
                    }
                    LookupOutcome::Miss { generation } => {
                        (None, ShaderCacheStatus::ColdMiss, generation)
                    }
                    LookupOutcome::Invalidated { generation } => {
                        (None, ShaderCacheStatus::InvalidatedRebuild, generation)
                    }
                };
                observed_generation = generation;
                match create_native_pipeline_cache(device, seeded_blob.as_ref()) {
                    Ok(native_cache) => {
                        seeded_bytes = seeded_blob.as_ref().map_or(0, |b| b.bytes.len());
                        cache = Some(native_cache);
                        status = lookup_status;
                    }
                    Err(_) => {
                        if seeded_blob.is_some() {
                            store.invalidate_adapter(key);
                        }
                        status = ShaderCacheStatus::FallbackInitError;
                    }
                }
            }
        } else {
            status = ShaderCacheStatus::FallbackUnsupportedAdapter;
        }

        Self {
            store,
            cache,
            status,
            backend,
            adapter_name,
            adapter_key,
            feature_enabled,
            fingerprint,
            observed_generation,
            seeded_bytes,
            started_at,
            shader_modules_compiled: Cell::new(0),
            pipelines_compiled: Cell::new(0),
            pipelines_with_cache: Cell::new(0),
            shader_compile_ns: Cell::new(0),
            pipeline_compile_ns: Cell::new(0),
        }
    }

    pub(crate) fn create_shader_module(
        &self,
        device: &wgpu::Device,
        desc: wgpu::ShaderModuleDescriptor<'_>,
    ) -> wgpu::ShaderModule {
        let t0 = Instant::now();
        let module = device.create_shader_module(desc);
        let elapsed_ns = u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.shader_modules_compiled
            .set(self.shader_modules_compiled.get() + 1);
        self.shader_compile_ns
            .set(self.shader_compile_ns.get().saturating_add(elapsed_ns));
        module
    }

    pub(crate) fn create_render_pipeline<'a>(
        &'a self,
        device: &wgpu::Device,
        mut desc: wgpu::RenderPipelineDescriptor<'a>,
    ) -> wgpu::RenderPipeline {
        desc.cache = self.cache.as_ref();
        let t0 = Instant::now();
        let pipeline = device.create_render_pipeline(&desc);
        let elapsed_ns = u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.pipelines_compiled
            .set(self.pipelines_compiled.get() + 1);
        if desc.cache.is_some() {
            self.pipelines_with_cache
                .set(self.pipelines_with_cache.get() + 1);
        }
        self.pipeline_compile_ns
            .set(self.pipeline_compile_ns.get().saturating_add(elapsed_ns));
        pipeline
    }

    pub(crate) fn finish(self) -> ShaderCacheDiagnostics {
        let mut captured_bytes = 0;
        let mut updated_process_cache = false;

        if let (Some(cache), Some(adapter_key)) = (self.cache.as_ref(), self.adapter_key.as_ref())
            && let Some(blob) =
                VerifiedPipelineBlob::capture(cache, adapter_key.clone(), self.fingerprint.clone())
        {
            captured_bytes = blob.bytes.len();
            updated_process_cache = self.store.commit(
                self.observed_generation,
                self.status == ShaderCacheStatus::WarmHit,
                blob,
            );
        }

        let store_stats = self.store.stats();
        let total_compile_time_us =
            u64::try_from(self.started_at.elapsed().as_micros()).unwrap_or(u64::MAX);

        ShaderCacheDiagnostics {
            status: self.status,
            backend: self.backend,
            adapter_name: self.adapter_name,
            adapter_key: self.adapter_key,
            feature_enabled: self.feature_enabled,
            shader_fingerprint: self.fingerprint.shader_digest,
            shader_modules_compiled: self.shader_modules_compiled.get(),
            pipelines_compiled: self.pipelines_compiled.get(),
            pipelines_with_cache: self.pipelines_with_cache.get(),
            seeded_bytes: self.seeded_bytes,
            captured_bytes,
            updated_process_cache,
            shader_compile_time_us: self.shader_compile_ns.get() / 1_000,
            pipeline_compile_time_us: self.pipeline_compile_ns.get() / 1_000,
            total_compile_time_us,
            store_hits: store_stats.hits,
            store_misses: store_stats.misses,
            store_invalidations: store_stats.invalidations,
            store_entries: store_stats.entries,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HeadlessRenderer, RenderCore, native_instance_descriptor, request_best_adapter};
    use kardyn_core::{
        CameraDesc, DebugLine, EntityId, EntitySnapshot, LightingDesc, PhysicsMode,
        RenderPrimitive, WorldSnapshot,
    };

    fn create_test_device(
        enable_pipeline_cache: bool,
    ) -> (wgpu::AdapterInfo, wgpu::Device, wgpu::Queue) {
        pollster::block_on(async {
            let mut desc = native_instance_descriptor();
            if cfg!(target_os = "linux") {
                desc.flags.insert(wgpu::InstanceFlags::DISCARD_HAL_LABELS);
            }
            let instance = wgpu::Instance::new(desc);
            let adapter = request_best_adapter(&instance, None)
                .await
                .expect("test adapter");
            let info = adapter.get_info();
            let mut wanted = wgpu::Features::TEXTURE_COMPRESSION_BC;
            if enable_pipeline_cache {
                wanted |= wgpu::Features::PIPELINE_CACHE;
            }
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    required_features: adapter.features() & wanted,
                    label: Some("kardyn-shader-cache-test-device"),
                    ..Default::default()
                })
                .await
                .expect("test device");
            (info, device, queue)
        })
    }

    fn compile_minimal_real_pipeline(
        device: &wgpu::Device,
        session: &PipelineCacheSession,
    ) -> wgpu::RenderPipeline {
        let shader = session.create_shader_module(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("kardyn-shader-cache-test-sky"),
                source: wgpu::ShaderSource::Wgsl(include_str!("debug.wgsl").into()),
            },
        );
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kardyn-shader-cache-test-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kardyn-shader-cache-test-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let vbuf = wgpu::VertexBufferLayout {
            array_stride: 28,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };
        session.create_render_pipeline(
            device,
            wgpu::RenderPipelineDescriptor {
                label: Some("kardyn-shader-cache-test-pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_debug"),
                    buffers: &[Some(vbuf)],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_debug"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8UnormSrgb,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::LineList,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            },
        )
    }

    fn simple_3d_snapshot() -> (WorldSnapshot, CameraDesc) {
        let camera = CameraDesc {
            position: [0.0, 2.5, 5.5],
            target: [0.0, 0.5, 0.0],
            up: [0.0, 1.0, 0.0],
            fov_deg: 50.0,
            ..Default::default()
        };
        let box_entity = EntitySnapshot {
            npc: None,
            combat: None,
            id: EntityId::new(1, 1),
            name: "cube".into(),
            tags: vec![],
            position: [0.0, 0.5, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            heightfield: None,
            terrain: None,
            primitive: Some(RenderPrimitive::Box),
            color: [0.85, 0.32, 0.18, 1.0],
            render_size: [1.2, 1.2, 1.2],
            mesh_path: None,
            texture_path: None,
            normal_texture_path: None,
            metallic_roughness_texture_path: None,
            normal_scale: 1.0,
            emissive: [0.0; 3],
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            metallic: 0.1,
            roughness: 0.45,
            camera_space: false,
            cast_shadow: true,
            alpha_mode: None,
            alpha_cutoff: 0.5,
            double_sided: false,
            animation: None,
        };
        let snapshot = WorldSnapshot {
            scene_name: "shader-cache-test".into(),
            font: None,
            mode: PhysicsMode::Mode3D,
            tick: 1,
            elapsed_secs: 0.016,
            background: [0.06, 0.08, 0.12, 1.0],
            camera: camera.clone(),
            lighting: LightingDesc {
                shadows: true,
                intensity: 1.4,
                ..Default::default()
            },
            post_process: Default::default(),
            point_lights: vec![],
            entities: vec![box_entity],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![DebugLine {
                start: [-1.5, 1.5, 0.0],
                end: [1.5, 1.5, 0.0],
                color: [0.2, 0.95, 0.4, 1.0],
            }],
            hud: vec![],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        };
        (snapshot, camera)
    }

    #[test]
    fn builtin_shader_fingerprint_is_stable_and_sensitive_to_changes() {
        let a = builtin_shader_fingerprint();
        let b = builtin_shader_fingerprint();
        assert_eq!(a, b);
        assert_ne!(a, 0);

        let baseline = compute_shader_fingerprint(1, &[("a.wgsl", "fn main() {}")]);
        let schema_changed = compute_shader_fingerprint(2, &[("a.wgsl", "fn main() {}")]);
        let source_changed =
            compute_shader_fingerprint(1, &[("a.wgsl", "fn main() { let x = 1; }")]);
        let name_changed = compute_shader_fingerprint(1, &[("b.wgsl", "fn main() {}")]);

        assert_ne!(baseline, schema_changed);
        assert_ne!(baseline, source_changed);
        assert_ne!(baseline, name_changed);
    }

    #[test]
    fn env_disable_parser_recognizes_falsey_values_only() {
        for off in ["0", "false", "FALSE", "off", "Off", "no", " 0 "] {
            assert!(is_env_disabled_value(off), "expected disabled for {off:?}");
        }
        for on in ["1", "true", "on", "yes", "", "auto"] {
            assert!(!is_env_disabled_value(on), "expected enabled for {on:?}");
        }
    }

    #[test]
    fn adapter_cache_key_matches_supported_backends() {
        let mk = |backend| wgpu::AdapterInfo {
            name: "test-gpu".into(),
            vendor: 0x1002,
            device: 0x164e,
            device_type: wgpu::DeviceType::IntegratedGpu,
            device_pci_bus_id: String::new(),
            driver: "radv".into(),
            driver_info: "Mesa 25".into(),
            backend,
            subgroup_min_size: 32,
            subgroup_max_size: 64,
            transient_saves_memory: Some(false),
            limit_bucket: None,
        };
        let vk_key = adapter_cache_key(&mk(wgpu::Backend::Vulkan));
        assert_eq!(
            vk_key.as_deref(),
            Some("wgpu_pipeline_cache_vulkan_4098_5710")
        );
        for unsupported in [
            wgpu::Backend::Metal,
            wgpu::Backend::Dx12,
            wgpu::Backend::Gl,
            wgpu::Backend::BrowserWebGpu,
            wgpu::Backend::Noop,
        ] {
            assert!(
                adapter_cache_key(&mk(unsupported)).is_none(),
                "expected None key for {unsupported:?}"
            );
        }
    }

    #[test]
    fn device_without_pipeline_cache_feature_falls_back_safely_on_real_render_core() {
        let store = Arc::new(ShaderCacheStore::new());
        let (_info, device, queue) = create_test_device(false);
        assert!(!device.features().contains(wgpu::Features::PIPELINE_CACHE));

        let core = with_scoped_store(Arc::clone(&store), || {
            RenderCore::new(device, queue, wgpu::TextureFormat::Rgba8UnormSrgb)
        });
        let diag = &core.shader_cache_diagnostics;
        assert!(diag.status.is_fallback());
        assert!(!diag.feature_enabled);
        if diag.adapter_key.is_some() {
            assert_eq!(diag.status, ShaderCacheStatus::FallbackFeatureDisabled);
        } else {
            assert_eq!(diag.status, ShaderCacheStatus::FallbackUnsupportedAdapter);
        }
        assert!(diag.shader_modules_compiled >= 9);
        assert!(diag.pipelines_compiled >= 30);
        assert_eq!(diag.pipelines_with_cache, 0);
        assert_eq!(diag.seeded_bytes, 0);
        assert_eq!(diag.captured_bytes, 0);
        assert!(!diag.updated_process_cache);
        assert_eq!(store.stats().entries, 0);
    }

    #[test]
    fn headless_renderer_reuses_pipeline_cache_across_device_reinitialization() {
        let store = Arc::new(ShaderCacheStore::new());
        let (snap, cam) = simple_3d_snapshot();

        let mut renderer1 = with_scoped_store(Arc::clone(&store), HeadlessRenderer::new)
            .expect("first headless renderer");
        let diag1 = renderer1.shader_cache_diagnostics().clone();
        let px1 = renderer1
            .render_to_rgba(&snap, &cam, 128, 96, None)
            .expect("first render");

        let mut renderer2 = with_scoped_store(Arc::clone(&store), HeadlessRenderer::new)
            .expect("second headless renderer");
        let diag2 = renderer2.shader_cache_diagnostics().clone();
        let px2 = renderer2
            .render_to_rgba(&snap, &cam, 128, 96, None)
            .expect("second render");

        assert_eq!(
            px1, px2,
            "warm pipeline cache must produce pixel-identical output"
        );
        assert!(diag1.shader_modules_compiled >= 9);
        assert!(diag1.pipelines_compiled >= 30);
        assert_eq!(diag2.pipelines_compiled, diag1.pipelines_compiled);

        if diag1.adapter_key.is_some() && diag1.feature_enabled {
            assert_eq!(diag1.status, ShaderCacheStatus::ColdMiss);
            assert!(diag1.status.is_native_cache_active());
            assert_eq!(diag1.pipelines_with_cache, diag1.pipelines_compiled);
            assert_eq!(diag1.seeded_bytes, 0);
            assert!(
                diag1.captured_bytes > 0,
                "expected Vulkan PipelineCache::get_data() to return bytes"
            );
            assert!(diag1.updated_process_cache);
            assert_eq!(diag1.store_misses, 1);
            assert_eq!(diag1.store_hits, 0);
            assert_eq!(diag1.store_entries, 1);

            assert_eq!(diag2.status, ShaderCacheStatus::WarmHit);
            assert!(diag2.status.is_native_cache_active());
            assert_eq!(diag2.adapter_key, diag1.adapter_key);
            assert_eq!(diag2.pipelines_with_cache, diag2.pipelines_compiled);
            assert_eq!(diag2.seeded_bytes, diag1.captured_bytes);
            assert!(diag2.captured_bytes > 0);
            assert_eq!(diag2.store_hits, 1);
            assert_eq!(diag2.store_misses, 1);
            assert_eq!(diag2.store_entries, 1);
        } else {
            assert!(diag1.status.is_fallback());
            assert!(diag2.status.is_fallback());
            assert_eq!(diag1.pipelines_with_cache, 0);
            assert_eq!(diag2.pipelines_with_cache, 0);
        }
    }

    #[test]
    fn explicit_invalidation_and_clear_force_cold_rebuild() {
        let store = Arc::new(ShaderCacheStore::new());

        let r1 = with_scoped_store(Arc::clone(&store), HeadlessRenderer::new).unwrap();
        let d1 = r1.shader_cache_diagnostics().clone();
        let Some(key) = d1.adapter_key.clone().filter(|_| d1.feature_enabled) else {
            assert!(d1.status.is_fallback());
            return;
        };
        assert_eq!(d1.status, ShaderCacheStatus::ColdMiss);
        assert_eq!(store.stats().entries, 1);

        assert!(store.invalidate_adapter(&key));
        assert!(!store.invalidate_adapter(&key));
        assert_eq!(store.stats().entries, 0);
        assert_eq!(store.stats().invalidations, 1);

        let r2 = with_scoped_store(Arc::clone(&store), HeadlessRenderer::new).unwrap();
        let d2 = r2.shader_cache_diagnostics().clone();
        assert_eq!(d2.status, ShaderCacheStatus::ColdMiss);
        assert_eq!(d2.seeded_bytes, 0);
        assert!(d2.captured_bytes > 0);
        assert_eq!(store.stats().entries, 1);

        assert_eq!(store.clear(), 1);
        assert_eq!(store.stats().entries, 0);
        assert_eq!(store.stats().invalidations, 2);

        let r3 = with_scoped_store(Arc::clone(&store), HeadlessRenderer::new).unwrap();
        assert_eq!(
            r3.shader_cache_diagnostics().status,
            ShaderCacheStatus::ColdMiss
        );
        let r4 = with_scoped_store(Arc::clone(&store), HeadlessRenderer::new).unwrap();
        assert_eq!(
            r4.shader_cache_diagnostics().status,
            ShaderCacheStatus::WarmHit
        );
    }

    #[test]
    fn fingerprint_mismatch_invalidates_stale_entry_and_rebuilds_cleanly() {
        let store = Arc::new(ShaderCacheStore::new());
        let digest_v1 = compute_shader_fingerprint(1, &[("debug.wgsl", "v1")]);
        let digest_v2 = compute_shader_fingerprint(1, &[("debug.wgsl", "v2")]);
        assert_ne!(digest_v1, digest_v2);

        let (_info1, device1, _queue1) = create_test_device(true);
        let s1 =
            PipelineCacheSession::begin_with_options(&device1, Arc::clone(&store), digest_v1, true);
        let _p1 = compile_minimal_real_pipeline(&device1, &s1);
        let d1 = s1.finish();
        if !d1.status.is_native_cache_active() {
            assert!(d1.status.is_fallback());
            return;
        }
        assert_eq!(d1.status, ShaderCacheStatus::ColdMiss);
        assert!(d1.captured_bytes > 0);

        let (_info2, device2, _queue2) = create_test_device(true);
        let s2 =
            PipelineCacheSession::begin_with_options(&device2, Arc::clone(&store), digest_v2, true);
        let _p2 = compile_minimal_real_pipeline(&device2, &s2);
        let d2 = s2.finish();
        assert_eq!(d2.status, ShaderCacheStatus::InvalidatedRebuild);
        assert_eq!(d2.seeded_bytes, 0);
        assert!(d2.captured_bytes > 0);
        assert!(d2.updated_process_cache);
        assert_eq!(d2.store_invalidations, 1);
        assert_eq!(d2.store_entries, 1);

        let (_info3, device3, _queue3) = create_test_device(true);
        let s3 =
            PipelineCacheSession::begin_with_options(&device3, Arc::clone(&store), digest_v2, true);
        let _p3 = compile_minimal_real_pipeline(&device3, &s3);
        let d3 = s3.finish();
        assert_eq!(d3.status, ShaderCacheStatus::WarmHit);
        assert_eq!(d3.seeded_bytes, d2.captured_bytes);
        assert_eq!(d3.store_hits, 1);
    }

    #[test]
    fn disabled_env_option_falls_back_safely_without_mutating_store() {
        let store = Arc::new(ShaderCacheStore::new());
        let (_info, device, _queue) = create_test_device(true);
        let session = PipelineCacheSession::begin_with_options(
            &device,
            Arc::clone(&store),
            builtin_shader_fingerprint(),
            false,
        );
        let _pipeline = compile_minimal_real_pipeline(&device, &session);
        let diag = session.finish();
        assert_eq!(diag.status, ShaderCacheStatus::FallbackDisabledByEnv);
        assert!(diag.status.is_fallback());
        assert_eq!(diag.pipelines_compiled, 1);
        assert_eq!(diag.pipelines_with_cache, 0);
        assert_eq!(diag.seeded_bytes, 0);
        assert_eq!(diag.captured_bytes, 0);
        assert!(!diag.updated_process_cache);
        assert_eq!(store.stats().entries, 0);
    }

    #[test]
    fn concurrent_invalidation_prevents_stale_writeback() {
        let store = Arc::new(ShaderCacheStore::new());
        let (_info, device, _queue) = create_test_device(true);
        let session = PipelineCacheSession::begin_with_options(
            &device,
            Arc::clone(&store),
            builtin_shader_fingerprint(),
            true,
        );
        let _pipeline = compile_minimal_real_pipeline(&device, &session);
        store.clear();
        let diag = session.finish();
        assert!(!diag.updated_process_cache);
        assert_eq!(store.stats().entries, 0);
    }

    #[test]
    fn global_process_cache_reuses_entry_across_public_headless_renderers() {
        let r1 = HeadlessRenderer::new().expect("first global renderer");
        let r2 = HeadlessRenderer::new().expect("second global renderer");
        let d1 = r1.shader_cache_diagnostics();
        let d2 = r2.shader_cache_diagnostics();

        assert!(d1.shader_modules_compiled >= 9);
        assert!(d1.pipelines_compiled >= 30);
        assert_eq!(d2.pipelines_compiled, d1.pipelines_compiled);
        assert!(d2.summary().contains("shader-cache status="));
        assert!(!invalidate_adapter_cache(
            "__kardyn_nonexistent_adapter_key__"
        ));

        if d2.adapter_key.is_some() && d2.feature_enabled {
            assert_eq!(d2.status, ShaderCacheStatus::WarmHit);
            assert!(d2.seeded_bytes > 0);
            assert_eq!(d2.pipelines_with_cache, d2.pipelines_compiled);
            let stats = process_cache_stats();
            assert!(stats.entries >= 1);
            assert!(stats.hits >= 1);
            assert!(stats.total_bytes > 0);
        } else {
            assert!(d2.status.is_fallback());
        }
    }
}

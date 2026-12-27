//! Bounded asynchronous native texture and glTF mesh streaming backed by [`AssetCache`].
//!
//! Off-thread worker threads handle file I/O, dependency discovery, PNG / KTX2-BC7 / glTF-GLB
//! decoding, LOD generation, and timestamp hashing without holding locks on [`AssetCache`].
//! Completed CPU payloads are handed off atomically on the owner/render thread via
//! [`AssetStreamer::poll`] (or automatically at frame start when streaming is enabled on
//! [`HeadlessRenderer`] / desktop [`WindowHost`]).

use crate::assets::{
    AssetCache, AssetStamp, LoadedMesh, RgbaImage, decode_gltf_file_with_deps, decode_png_file,
    gltf_external_dependencies, mtime_fingerprint,
};
use crate::compressed::{Bc7, MaterialImage};
use crate::{EnvCacheKey, HeadlessRenderer, RenderCore, RenderError, resolve_asset_path};
use kardyn_core::{PhysicsMode, RenderPrimitive, WorldSnapshot};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

/// Kind of file-backed render asset handled by the native streamer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StreamAssetKind {
    /// PNG or KTX2/BC7 texture asset (material maps, 2D sprites/tiles, skybox PNG).
    Texture,
    /// glTF or GLB 3D mesh asset (including skins, animations, LODs, and embedded textures).
    Mesh,
}

/// Configuration for bounded asynchronous native texture and mesh streaming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamConfig {
    /// Maximum number of background OS worker threads decoding assets concurrently.
    /// Values below 1 are clamped to 1.
    pub max_workers: usize,
    /// Maximum number of queued, active, and uncommitted jobs allowed in flight at once.
    /// Requests arriving at capacity are deferred without blocking the caller.
    /// Values below 1 are clamped to 1.
    pub max_in_flight: usize,
    /// Optional cap on completed assets committed into [`AssetCache`] per `poll()` call.
    /// `None` commits all currently ready completions each poll.
    pub max_commits_per_poll: Option<usize>,
    /// Minimum interval between disk timestamp checks for already-cached or failed assets.
    /// `Duration::ZERO` checks each unique referenced asset once per frame or poll.
    pub hot_reload_interval: Duration,
}

impl Default for StreamConfig {
    fn default() -> Self {
        let max_workers = thread::available_parallelism()
            .map(|n| (n.get() / 2).clamp(1, 4))
            .unwrap_or(2);
        Self {
            max_workers,
            max_in_flight: 64,
            max_commits_per_poll: None,
            hot_reload_interval: Duration::ZERO,
        }
    }
}

impl StreamConfig {
    pub fn with_max_workers(mut self, max_workers: usize) -> Self {
        self.max_workers = max_workers.max(1);
        self
    }

    pub fn with_max_in_flight(mut self, max_in_flight: usize) -> Self {
        self.max_in_flight = max_in_flight.max(1);
        self
    }

    pub fn with_max_commits_per_poll(mut self, limit: Option<usize>) -> Self {
        self.max_commits_per_poll = limit.map(|n| n.max(1));
        self
    }

    pub fn with_hot_reload_interval(mut self, interval: Duration) -> Self {
        self.hot_reload_interval = interval;
        self
    }

    fn normalized(mut self) -> Self {
        self.max_workers = self.max_workers.max(1);
        self.max_in_flight = self.max_in_flight.max(1);
        self.max_commits_per_poll = self.max_commits_per_poll.map(|n| n.max(1));
        self
    }
}

/// Optional desktop window opt-in configuration read from `KARDYN_STREAMING=1`.
/// Never applied to headless renderers so deterministic captures stay synchronous by default.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn window_env_config() -> Option<StreamConfig> {
    if std::env::var("KARDYN_STREAMING").as_deref() != Ok("1") {
        return None;
    }
    let mut cfg = StreamConfig::default();
    if let Ok(raw) = std::env::var("KARDYN_STREAMING_WORKERS")
        && let Ok(n) = raw.parse::<usize>()
        && n > 0
    {
        cfg.max_workers = n.min(16);
    }
    if let Ok(raw) = std::env::var("KARDYN_STREAMING_MAX_IN_FLIGHT")
        && let Ok(n) = raw.parse::<usize>()
        && n > 0
    {
        cfg.max_in_flight = n;
    }
    Some(cfg)
}

/// Outcome of submitting a single asset prefetch request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamSubmit {
    /// Accepted and queued for off-thread loading.
    Queued,
    /// Deduplicated against an existing queued, decoding, or ready-to-commit job.
    AlreadyInFlight,
    /// Already cached and up-to-date in [`AssetCache`].
    AlreadyReady,
    /// Most recent load for the current disk stamp already failed.
    AlreadyFailed,
    /// Not queued because `max_in_flight` capacity is full or the streamer is closed.
    Deferred,
}

/// Summary of a batch prefetch or hot-reload check.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PrefetchReport {
    pub queued: usize,
    pub deduplicated: usize,
    pub already_ready: usize,
    pub already_failed: usize,
    pub deferred: usize,
}

impl PrefetchReport {
    fn record(&mut self, submit: StreamSubmit) {
        match submit {
            StreamSubmit::Queued => self.queued += 1,
            StreamSubmit::AlreadyInFlight => self.deduplicated += 1,
            StreamSubmit::AlreadyReady => self.already_ready += 1,
            StreamSubmit::AlreadyFailed => self.already_failed += 1,
            StreamSubmit::Deferred => self.deferred += 1,
        }
    }
}

/// Summary of one `poll()` or `wait_idle()` handoff into [`AssetCache`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StreamPollReport {
    pub textures_committed: usize,
    pub meshes_committed: usize,
    pub failed: usize,
    pub stale_discarded: usize,
    pub remaining_ready: usize,
    pub in_flight: usize,
    pub timed_out: bool,
}

impl StreamPollReport {
    pub fn total_committed(&self) -> usize {
        self.textures_committed + self.meshes_committed
    }
}

/// Per-asset streaming lifecycle state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetStreamState {
    /// Asset has not been requested or cached through this streamer.
    NotTracked,
    /// Cold load is queued, decoding, or waiting to commit with no cached version yet.
    Pending,
    /// Asset is cached and ready at `stamp`.
    Ready { stamp: u64 },
    /// A cached version remains usable while a modified disk version reloads off-thread.
    Reloading { cached_stamp: u64 },
    /// Most recent load failed. When `has_fallback` is true, a prior cached asset remains active.
    Failed {
        error: String,
        has_fallback: bool,
        attempts: u64,
    },
}

/// Structured active error entry surfaced in [`StreamStatus`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamErrorRecord {
    pub kind: StreamAssetKind,
    pub path: PathBuf,
    pub message: String,
    pub attempts: u64,
    pub has_fallback: bool,
}

/// Snapshot of live streaming concurrency, queue depth, cache occupancy, counters, and errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamStatus {
    pub max_workers: usize,
    pub max_in_flight: usize,
    pub active_workers: usize,
    pub peak_active_workers: usize,
    pub queued: usize,
    pub in_flight: usize,
    pub ready_to_commit: usize,
    pub cached_textures: usize,
    pub cached_meshes: usize,
    pub total_queued: u64,
    pub total_completed: u64,
    pub total_deduplicated: u64,
    pub total_deferred: u64,
    pub total_reloads: u64,
    pub total_invalidated: u64,
    pub total_stale_discarded: u64,
    pub total_failed: u64,
    pub errors: Vec<StreamErrorRecord>,
}

impl StreamStatus {
    /// Compact single-line summary suitable for debug overlays and logs.
    pub fn summary_line(&self) -> String {
        let ready = self.cached_textures + self.cached_meshes;
        let err_count = self.errors.len();
        if let Some(first) = self.errors.first() {
            let name = first
                .path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("asset");
            format!(
                "stream: {ready} ready | {} loading | {err_count} err ({name})",
                self.in_flight
            )
        } else {
            format!("stream: {ready} ready | {} loading | 0 err", self.in_flight)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct AssetKey {
    kind: StreamAssetKind,
    canonical: PathBuf,
}

struct StreamJob {
    key: AssetKey,
    generation: u64,
    epoch: u64,
    is_reload: bool,
    known_deps: Vec<PathBuf>,
}

enum DecodedPayload {
    Png(Arc<RgbaImage>),
    Bc7(Arc<Bc7>),
    Mesh {
        mesh: Arc<LoadedMesh>,
        deps: Vec<PathBuf>,
    },
}

struct CompletedJob {
    key: AssetKey,
    generation: u64,
    epoch: u64,
    stamp: u64,
    is_reload: bool,
    needs_recheck: bool,
    error_deps: Vec<PathBuf>,
    result: Result<DecodedPayload, String>,
}

#[derive(Debug, Clone)]
struct StagedBc7 {
    stamp: u64,
    img: Arc<Bc7>,
    is_reload: bool,
    prior_attempts: u64,
    failed_srgb: bool,
    failed_linear: bool,
    last_checked: Instant,
}

pub(crate) enum StreamedMaterial {
    /// Not cached and no valid fallback available yet.
    Pending,
    /// Cached or staged image that should be checked/uploaded on the render thread.
    Upload(AssetStamp, MaterialImage),
    /// Previously failed GPU upload for this `(path, is_srgb, stamp)`: skip retrying
    /// `ensure_gpu_texture`, and optionally keep binding the prior live GPU fallback.
    Suppressed {
        canonical: PathBuf,
        fallback_key: Option<PathBuf>,
    },
}

#[derive(Debug, Clone)]
struct InFlightRecord {
    generation: u64,
    epoch: u64,
    expected_stamp: u64,
    is_reload: bool,
}

#[derive(Debug, Clone)]
struct CachedMeta {
    stamp: u64,
    deps: Vec<PathBuf>,
    last_checked: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ErrorOrigin {
    Decode,
    MaterialSlot(bool),
    SkyboxKtx2,
}

#[derive(Debug, Clone)]
struct ErrorMeta {
    stamp: u64,
    deps: Vec<PathBuf>,
    message: String,
    attempts: u64,
    has_fallback: bool,
    origin: ErrorOrigin,
    last_checked: Instant,
}

impl ErrorMeta {
    fn blocks_submit(&self, allow_skybox_ktx2_recovery: bool) -> bool {
        !(allow_skybox_ktx2_recovery && self.origin == ErrorOrigin::SkyboxKtx2)
    }
}

#[cfg(test)]
pub(crate) type TestDecodeHook = Arc<dyn Fn(&Path, StreamAssetKind) + Send + Sync>;

#[cfg(test)]
pub(crate) type TestPostDecodeHook = Arc<dyn Fn(&Path, StreamAssetKind, usize) + Send + Sync>;

struct Coordinator {
    config: StreamConfig,
    gpu_validated_bc7: bool,
    closed: bool,
    epoch: u64,
    next_gen: u64,
    active_workers: usize,
    peak_active_workers: usize,
    queue: VecDeque<StreamJob>,
    ready: VecDeque<CompletedJob>,
    latest_job: HashMap<AssetKey, InFlightRecord>,
    min_valid_gen: HashMap<AssetKey, u64>,
    cached_meta: HashMap<AssetKey, CachedMeta>,
    staged_bc7: HashMap<PathBuf, StagedBc7>,
    failed_gpu_uploads: HashMap<(PathBuf, bool), u64>,
    errors: HashMap<AssetKey, ErrorMeta>,
    total_queued: u64,
    total_completed: u64,
    total_deduplicated: u64,
    total_deferred: u64,
    total_reloads: u64,
    total_invalidated: u64,
    total_stale_discarded: u64,
    total_failed: u64,
    #[cfg(test)]
    decode_hook: Option<TestDecodeHook>,
    #[cfg(test)]
    post_decode_hook: Option<TestPostDecodeHook>,
}

impl Coordinator {
    fn new(config: StreamConfig, gpu_validated_bc7: bool) -> Self {
        Self {
            config,
            gpu_validated_bc7,
            closed: false,
            epoch: 1,
            next_gen: 1,
            active_workers: 0,
            peak_active_workers: 0,
            queue: VecDeque::new(),
            ready: VecDeque::new(),
            latest_job: HashMap::new(),
            min_valid_gen: HashMap::new(),
            cached_meta: HashMap::new(),
            staged_bc7: HashMap::new(),
            failed_gpu_uploads: HashMap::new(),
            errors: HashMap::new(),
            total_queued: 0,
            total_completed: 0,
            total_deduplicated: 0,
            total_deferred: 0,
            total_reloads: 0,
            total_invalidated: 0,
            total_stale_discarded: 0,
            total_failed: 0,
            #[cfg(test)]
            decode_hook: None,
            #[cfg(test)]
            post_decode_hook: None,
        }
    }

    fn alloc_gen(&mut self) -> u64 {
        let g = self.next_gen;
        self.next_gen = self.next_gen.saturating_add(1);
        g
    }

    fn min_gen_for(&self, key: &AssetKey) -> u64 {
        self.min_valid_gen.get(key).copied().unwrap_or(0)
    }

    fn is_job_valid(&self, key: &AssetKey, epoch: u64, generation: u64) -> bool {
        epoch == self.epoch && generation >= self.min_gen_for(key)
    }

    fn total_in_flight(&self) -> usize {
        self.queue.len() + self.active_workers + self.ready.len()
    }

    fn discard_pending_for_key(&mut self, key: &AssetKey) {
        let min_gen = self.alloc_gen();
        self.min_valid_gen.insert(key.clone(), min_gen);
        self.latest_job.remove(key);

        let before_q = self.queue.len();
        self.queue
            .retain(|job| &job.key != key || job.generation >= min_gen);
        let removed_q = before_q - self.queue.len();

        let before_r = self.ready.len();
        self.ready
            .retain(|job| &job.key != key || job.generation >= min_gen);
        let removed_r = before_r - self.ready.len();

        self.total_stale_discarded += (removed_q + removed_r) as u64;
    }

    fn status_snapshot(&self, cached_counts: Option<(usize, usize)>) -> StreamStatus {
        let (cached_textures, cached_meshes) = cached_counts.unwrap_or_else(|| {
            let mut tex = 0usize;
            let mut mesh = 0usize;
            for key in self.cached_meta.keys() {
                match key.kind {
                    StreamAssetKind::Texture => tex += 1,
                    StreamAssetKind::Mesh => mesh += 1,
                }
            }
            (tex, mesh)
        });
        let mut errors: Vec<StreamErrorRecord> = self
            .errors
            .iter()
            .map(|(k, v)| StreamErrorRecord {
                kind: k.kind,
                path: k.canonical.clone(),
                message: v.message.clone(),
                attempts: v.attempts,
                has_fallback: v.has_fallback,
            })
            .collect();
        errors.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.path.cmp(&b.path)));
        StreamStatus {
            max_workers: self.config.max_workers,
            max_in_flight: self.config.max_in_flight,
            active_workers: self.active_workers,
            peak_active_workers: self.peak_active_workers,
            queued: self.queue.len(),
            in_flight: self.total_in_flight(),
            ready_to_commit: self.ready.len(),
            cached_textures,
            cached_meshes,
            total_queued: self.total_queued,
            total_completed: self.total_completed,
            total_deduplicated: self.total_deduplicated,
            total_deferred: self.total_deferred,
            total_reloads: self.total_reloads,
            total_invalidated: self.total_invalidated,
            total_stale_discarded: self.total_stale_discarded,
            total_failed: self.total_failed,
            errors,
        }
    }
}

struct StreamerInner {
    coord: Mutex<Coordinator>,
    work_cv: Condvar,
    done_cv: Condvar,
}

impl StreamerInner {
    fn submit_normalized(
        &self,
        key: AssetKey,
        bypass_interval: bool,
        seeded_cache: Option<(u64, Vec<PathBuf>)>,
        allow_skybox_ktx2_recovery: bool,
    ) -> StreamSubmit {
        let now = Instant::now();
        let mut seeded_cache = seeded_cache;

        for attempt in 0..2 {
            let (err_deps, meta_deps, active_deps, extra_meta_deps) = {
                let mut coord = self.coord.lock().unwrap_or_else(|e| e.into_inner());
                if coord.closed {
                    return StreamSubmit::Deferred;
                }
                if let Some((stamp, deps)) = seeded_cache.take() {
                    let last_checked = now
                        .checked_sub(coord.config.hot_reload_interval)
                        .unwrap_or(now);
                    coord
                        .cached_meta
                        .entry(key.clone())
                        .or_insert_with(|| CachedMeta {
                            stamp,
                            deps,
                            last_checked,
                        });
                }
                let has_error = coord.errors.contains_key(&key);
                let has_blocking_error = coord
                    .errors
                    .get(&key)
                    .is_some_and(|err| err.blocks_submit(allow_skybox_ktx2_recovery));
                let has_staged_bc7 = key.kind == StreamAssetKind::Texture
                    && coord.staged_bc7.contains_key(&key.canonical);
                if !bypass_interval && !coord.config.hot_reload_interval.is_zero() {
                    if has_blocking_error
                        && let Some(err) = coord.errors.get(&key)
                        && !coord.latest_job.contains_key(&key)
                        && now.duration_since(err.last_checked) < coord.config.hot_reload_interval
                    {
                        return StreamSubmit::AlreadyFailed;
                    }
                    if !has_blocking_error
                        && has_staged_bc7
                        && let Some(staged) = coord.staged_bc7.get(&key.canonical)
                        && !coord.latest_job.contains_key(&key)
                        && coord
                            .errors
                            .get(&key)
                            .is_none_or(|err| err.stamp == staged.stamp)
                        && now.duration_since(staged.last_checked)
                            < coord.config.hot_reload_interval
                    {
                        return StreamSubmit::AlreadyReady;
                    }
                    if !has_error
                        && !has_staged_bc7
                        && let Some(meta) = coord.cached_meta.get(&key)
                        && now.duration_since(meta.last_checked) < coord.config.hot_reload_interval
                    {
                        if coord.latest_job.contains_key(&key) {
                            coord.total_deduplicated += 1;
                            return StreamSubmit::AlreadyInFlight;
                        }
                        return StreamSubmit::AlreadyReady;
                    }
                }
                let err_deps = coord
                    .errors
                    .get(&key)
                    .filter(|err| err.blocks_submit(allow_skybox_ktx2_recovery))
                    .map(|e| e.deps.clone());
                let meta_deps = coord.cached_meta.get(&key).map(|m| m.deps.clone());
                let active_deps = err_deps
                    .as_ref()
                    .or(meta_deps.as_ref())
                    .cloned()
                    .unwrap_or_default();
                let extra_meta_deps = meta_deps
                    .as_ref()
                    .filter(|deps| deps.as_slice() != active_deps.as_slice())
                    .cloned();
                (err_deps, meta_deps, active_deps, extra_meta_deps)
            };

            // Perform filesystem timestamp inspection outside the mutex lock.
            let disk_stamp = compute_asset_stamp(&key.canonical, &active_deps);
            let meta_disk_stamp = extra_meta_deps
                .as_deref()
                .map(|deps| compute_asset_stamp(&key.canonical, deps))
                .unwrap_or(disk_stamp);
            let checked_at = Instant::now();

            let mut coord = self.coord.lock().unwrap_or_else(|e| e.into_inner());
            if coord.closed {
                return StreamSubmit::Deferred;
            }

            if attempt == 0 {
                let current_err_deps = coord
                    .errors
                    .get(&key)
                    .filter(|err| err.blocks_submit(allow_skybox_ktx2_recovery))
                    .map(|e| e.deps.as_slice());
                let current_meta_deps = coord.cached_meta.get(&key).map(|m| m.deps.as_slice());
                if current_err_deps != err_deps.as_deref()
                    || current_meta_deps != meta_deps.as_deref()
                {
                    continue;
                }
            }

            if let Some(rec) = coord.latest_job.get(&key)
                && coord.is_job_valid(&key, rec.epoch, rec.generation)
            {
                if rec.expected_stamp == disk_stamp {
                    coord.total_deduplicated += 1;
                    return StreamSubmit::AlreadyInFlight;
                }
                // Disk changed while an earlier version was still queued/decoding: supersede it.
                coord.discard_pending_for_key(&key);
            }

            if let Some(err) = coord.errors.get_mut(&key)
                && err.blocks_submit(allow_skybox_ktx2_recovery)
                && err.deps == active_deps
                && err.stamp == disk_stamp
            {
                err.last_checked = checked_at;
                return StreamSubmit::AlreadyFailed;
            }

            let meta_deps_checked = extra_meta_deps.as_deref().unwrap_or(active_deps.as_slice());
            if let Some(meta) = coord.cached_meta.get_mut(&key)
                && meta.deps.as_slice() == meta_deps_checked
                && meta.stamp == meta_disk_stamp
            {
                meta.last_checked = checked_at;
                if coord
                    .errors
                    .get(&key)
                    .is_some_and(|e| e.deps != active_deps || e.stamp != disk_stamp)
                {
                    coord.errors.remove(&key);
                }
                if key.kind == StreamAssetKind::Texture
                    && coord
                        .staged_bc7
                        .get(&key.canonical)
                        .is_some_and(|s| s.stamp != meta_disk_stamp)
                {
                    coord.staged_bc7.remove(&key.canonical);
                    coord
                        .failed_gpu_uploads
                        .retain(|(p, _), _| p != &key.canonical);
                }
                return StreamSubmit::AlreadyReady;
            }

            if key.kind == StreamAssetKind::Texture
                && let Some(staged) = coord.staged_bc7.get_mut(&key.canonical)
                && staged.stamp == disk_stamp
            {
                staged.last_checked = checked_at;
                return StreamSubmit::AlreadyReady;
            }

            if coord.total_in_flight() >= coord.config.max_in_flight {
                coord.total_deferred += 1;
                return StreamSubmit::Deferred;
            }

            let generation = coord.alloc_gen();
            let epoch = coord.epoch;
            let is_reload = coord.cached_meta.contains_key(&key);
            coord.latest_job.insert(
                key.clone(),
                InFlightRecord {
                    generation,
                    epoch,
                    expected_stamp: disk_stamp,
                    is_reload,
                },
            );
            coord.queue.push_back(StreamJob {
                key,
                generation,
                epoch,
                is_reload,
                known_deps: active_deps,
            });
            coord.total_queued += 1;
            self.work_cv.notify_one();
            return StreamSubmit::Queued;
        }
        unreachable!("submit loop returns by attempt 1")
    }

    fn prefetch_path(&self, kind: StreamAssetKind, path: &Path) -> StreamSubmit {
        let canonical = normalize_path(path);
        self.submit_normalized(AssetKey { kind, canonical }, false, None, false)
    }

    fn prefetch_snapshot(
        &self,
        snapshot: &WorldSnapshot,
        asset_root: Option<&Path>,
    ) -> PrefetchReport {
        let mut report = PrefetchReport::default();
        if let Some(skybox) = &snapshot.lighting.skybox {
            let full = resolve_asset_path(skybox, asset_root);
            report.record(self.prefetch_path(StreamAssetKind::Texture, &full));
        }
        for tile in &snapshot.tile_visuals {
            if let Some(rel) = &tile.texture_path {
                let full = resolve_asset_path(rel, asset_root);
                report.record(self.prefetch_path(StreamAssetKind::Texture, &full));
            }
        }
        for ent in &snapshot.entities {
            if let Some(rel) = &ent.texture_path {
                let full = resolve_asset_path(rel, asset_root);
                report.record(self.prefetch_path(StreamAssetKind::Texture, &full));
            }
            if let Some(rel) = &ent.normal_texture_path {
                let full = resolve_asset_path(rel, asset_root);
                report.record(self.prefetch_path(StreamAssetKind::Texture, &full));
            }
            if let Some(rel) = &ent.metallic_roughness_texture_path {
                let full = resolve_asset_path(rel, asset_root);
                report.record(self.prefetch_path(StreamAssetKind::Texture, &full));
            }
            let wants_mesh = matches!(ent.primitive, Some(RenderPrimitive::Mesh))
                || (ent.primitive.is_none() && snapshot.mode == PhysicsMode::Mode3D);
            if wants_mesh && let Some(rel) = &ent.mesh_path {
                let full = resolve_asset_path(rel, asset_root);
                report.record(self.prefetch_path(StreamAssetKind::Mesh, &full));
            }
        }
        report
    }

    fn asset_state(&self, kind: StreamAssetKind, path: &Path) -> AssetStreamState {
        let key = AssetKey {
            kind,
            canonical: normalize_path(path),
        };
        let coord = self.coord.lock().unwrap_or_else(|e| e.into_inner());
        let cached = coord.cached_meta.get(&key);
        let in_flight = coord
            .latest_job
            .get(&key)
            .filter(|rec| coord.is_job_valid(&key, rec.epoch, rec.generation));
        if let Some(rec) = in_flight {
            if let Some(meta) = cached {
                return AssetStreamState::Reloading {
                    cached_stamp: meta.stamp,
                };
            }
            let _ = rec.is_reload;
            return AssetStreamState::Pending;
        }
        if let Some(err) = coord.errors.get(&key) {
            return AssetStreamState::Failed {
                error: err.message.clone(),
                has_fallback: err.has_fallback,
                attempts: err.attempts,
            };
        }
        if kind == StreamAssetKind::Texture && coord.staged_bc7.contains_key(&key.canonical) {
            if let Some(meta) = cached {
                return AssetStreamState::Reloading {
                    cached_stamp: meta.stamp,
                };
            }
            return AssetStreamState::Pending;
        }
        if let Some(meta) = cached {
            return AssetStreamState::Ready { stamp: meta.stamp };
        }
        AssetStreamState::NotTracked
    }
}

/// Cloneable, thread-safe handle for prefetching textures and meshes or reading live status.
#[derive(Clone)]
pub struct StreamPrefetcher {
    inner: Arc<StreamerInner>,
}

impl StreamPrefetcher {
    /// Queue a PNG or KTX2/BC7 texture for off-thread loading.
    pub fn prefetch_texture(&self, path: impl AsRef<Path>) -> StreamSubmit {
        self.inner
            .prefetch_path(StreamAssetKind::Texture, path.as_ref())
    }

    /// Queue a glTF or GLB mesh for off-thread loading.
    pub fn prefetch_mesh(&self, path: impl AsRef<Path>) -> StreamSubmit {
        self.inner
            .prefetch_path(StreamAssetKind::Mesh, path.as_ref())
    }

    /// Queue all file-backed textures, skyboxes, and meshes referenced by `snapshot`.
    pub fn prefetch_snapshot(
        &self,
        snapshot: &WorldSnapshot,
        asset_root: Option<&Path>,
    ) -> PrefetchReport {
        self.inner.prefetch_snapshot(snapshot, asset_root)
    }

    /// Query the current streaming state of a single asset path.
    pub fn asset_state(&self, kind: StreamAssetKind, path: impl AsRef<Path>) -> AssetStreamState {
        self.inner.asset_state(kind, path.as_ref())
    }

    /// Snapshot live worker, queue, counter, and error status.
    pub fn status(&self) -> StreamStatus {
        let coord = self.inner.coord.lock().unwrap_or_else(|e| e.into_inner());
        coord.status_snapshot(None)
    }
}

/// Bounded asynchronous asset loader that hands off decoded textures and meshes into [`AssetCache`].
pub struct AssetStreamer {
    inner: Arc<StreamerInner>,
    workers: Vec<JoinHandle<()>>,
    frame_failed_skybox: Option<PathBuf>,
}

impl std::fmt::Debug for AssetStreamer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let status = self.status();
        f.debug_struct("AssetStreamer")
            .field("max_workers", &status.max_workers)
            .field("max_in_flight", &status.max_in_flight)
            .field("in_flight", &status.in_flight)
            .field("errors", &status.errors.len())
            .finish()
    }
}

impl AssetStreamer {
    /// Spawn a bounded worker pool configured by `config`.
    pub fn new(config: StreamConfig) -> Result<Self, RenderError> {
        Self::new_with_mode(config, false)
    }

    pub(crate) fn new_for_renderer(config: StreamConfig) -> Result<Self, RenderError> {
        Self::new_with_mode(config, true)
    }

    fn new_with_mode(config: StreamConfig, gpu_validated_bc7: bool) -> Result<Self, RenderError> {
        let config = config.normalized();
        let worker_count = config.max_workers;
        let inner = Arc::new(StreamerInner {
            coord: Mutex::new(Coordinator::new(config, gpu_validated_bc7)),
            work_cv: Condvar::new(),
            done_cv: Condvar::new(),
        });
        let mut workers: Vec<thread::JoinHandle<()>> = Vec::with_capacity(worker_count);
        for idx in 0..worker_count {
            let shared = Arc::clone(&inner);
            let handle = match thread::Builder::new()
                .name(format!("kardyn-asset-stream-{idx}"))
                .spawn(move || worker_loop(shared))
            {
                Ok(handle) => handle,
                Err(e) => {
                    // Signal and join any previously spawned workers before returning Err.
                    {
                        let mut coord = inner.coord.lock().unwrap_or_else(|p| p.into_inner());
                        coord.closed = true;
                        coord.queue.clear();
                    }
                    inner.work_cv.notify_all();
                    for prev in workers.drain(..) {
                        let _ = prev.join();
                    }
                    return Err(RenderError::AssetDecode(format!(
                        "failed to spawn asset streaming worker: {e}"
                    )));
                }
            };
            workers.push(handle);
        }
        Ok(Self {
            inner,
            workers,
            frame_failed_skybox: None,
        })
    }

    #[cfg(test)]
    pub(crate) fn set_test_decode_hook(&self, hook: Option<TestDecodeHook>) {
        let mut coord = self.inner.coord.lock().unwrap_or_else(|e| e.into_inner());
        coord.decode_hook = hook;
    }

    #[cfg(test)]
    pub(crate) fn set_test_post_decode_hook(&self, hook: Option<TestPostDecodeHook>) {
        let mut coord = self.inner.coord.lock().unwrap_or_else(|e| e.into_inner());
        coord.post_decode_hook = hook;
    }

    /// Return a cloneable `Send + Sync` handle for queuing prefetches or inspecting status.
    pub fn prefetcher(&self) -> StreamPrefetcher {
        StreamPrefetcher {
            inner: Arc::clone(&self.inner),
        }
    }

    /// Seed streamer metadata from assets already loaded synchronously in `cache`.
    pub fn sync_from_cache(&self, cache: &AssetCache) {
        let now = Instant::now();
        let mut coord = self.inner.coord.lock().unwrap_or_else(|e| e.into_inner());
        let initial_checked = now
            .checked_sub(coord.config.hot_reload_interval)
            .unwrap_or(now);
        for (canonical, stamp) in cache.cached_texture_entries() {
            coord
                .cached_meta
                .entry(AssetKey {
                    kind: StreamAssetKind::Texture,
                    canonical,
                })
                .or_insert(CachedMeta {
                    stamp,
                    deps: Vec::new(),
                    last_checked: initial_checked,
                });
        }
        for (canonical, stamp, deps) in cache.cached_mesh_entries() {
            coord
                .cached_meta
                .entry(AssetKey {
                    kind: StreamAssetKind::Mesh,
                    canonical,
                })
                .or_insert(CachedMeta {
                    stamp,
                    deps,
                    last_checked: initial_checked,
                });
        }
    }

    /// Queue a PNG or KTX2/BC7 texture for off-thread loading.
    pub fn prefetch_texture(&self, path: impl AsRef<Path>) -> StreamSubmit {
        self.inner
            .prefetch_path(StreamAssetKind::Texture, path.as_ref())
    }

    /// Queue a glTF or GLB mesh for off-thread loading.
    pub fn prefetch_mesh(&self, path: impl AsRef<Path>) -> StreamSubmit {
        self.inner
            .prefetch_path(StreamAssetKind::Mesh, path.as_ref())
    }

    /// Queue all file-backed textures, skyboxes, and meshes referenced by `snapshot`.
    pub fn prefetch_snapshot(
        &self,
        snapshot: &WorldSnapshot,
        asset_root: Option<&Path>,
    ) -> PrefetchReport {
        self.inner.prefetch_snapshot(snapshot, asset_root)
    }

    /// Atomically commit ready off-thread completions into `cache`, respecting
    /// `StreamConfig::max_commits_per_poll`.
    pub fn poll(&mut self, cache: &mut AssetCache) -> StreamPollReport {
        let limit = {
            let coord = self.inner.coord.lock().unwrap_or_else(|e| e.into_inner());
            coord.config.max_commits_per_poll.unwrap_or(usize::MAX)
        };
        self.poll_with_limit(cache, limit)
    }

    fn poll_with_limit(&mut self, cache: &mut AssetCache, limit: usize) -> StreamPollReport {
        let mut report = StreamPollReport::default();
        let mut committed = 0usize;
        let now = Instant::now();
        let mut coord = self.inner.coord.lock().unwrap_or_else(|e| e.into_inner());

        while committed < limit {
            let Some(done) = coord.ready.pop_front() else {
                break;
            };
            if !coord.is_job_valid(&done.key, done.epoch, done.generation) {
                coord.total_stale_discarded += 1;
                report.stale_discarded += 1;
                if coord
                    .latest_job
                    .get(&done.key)
                    .is_some_and(|r| r.epoch == done.epoch && r.generation == done.generation)
                {
                    coord.latest_job.remove(&done.key);
                }
                continue;
            }
            if coord
                .latest_job
                .get(&done.key)
                .is_some_and(|r| r.epoch == done.epoch && r.generation == done.generation)
            {
                coord.latest_job.remove(&done.key);
            }
            committed += 1;

            let checked_at = if done.needs_recheck {
                now.checked_sub(coord.config.hot_reload_interval)
                    .unwrap_or(now)
            } else {
                now
            };

            match done.result {
                Ok(DecodedPayload::Bc7(img)) if coord.gpu_validated_bc7 => {
                    let keep_skybox_error = coord.errors.get(&done.key).is_some_and(|e| {
                        e.origin == ErrorOrigin::SkyboxKtx2 && e.stamp == done.stamp
                    });
                    let prior_attempts = if keep_skybox_error {
                        0
                    } else {
                        coord
                            .errors
                            .remove(&done.key)
                            .map(|e| e.attempts)
                            .or_else(|| {
                                coord
                                    .staged_bc7
                                    .get(&done.key.canonical)
                                    .map(|s| s.prior_attempts)
                            })
                            .unwrap_or(0)
                    };
                    coord
                        .failed_gpu_uploads
                        .retain(|(p, _), _| p != &done.key.canonical);
                    let is_reload = cache.get_cached_material(&done.key.canonical).is_some();
                    coord.staged_bc7.insert(
                        done.key.canonical.clone(),
                        StagedBc7 {
                            stamp: done.stamp,
                            img,
                            is_reload,
                            prior_attempts,
                            failed_srgb: false,
                            failed_linear: false,
                            last_checked: checked_at,
                        },
                    );
                    report.textures_committed += 1;
                }
                Ok(payload) => {
                    let deps = match payload {
                        DecodedPayload::Png(img) => {
                            coord.staged_bc7.remove(&done.key.canonical);
                            coord
                                .failed_gpu_uploads
                                .retain(|(p, _), _| p != &done.key.canonical);
                            cache.insert_png(done.key.canonical.clone(), done.stamp, img);
                            report.textures_committed += 1;
                            Vec::new()
                        }
                        DecodedPayload::Bc7(img) => {
                            coord.staged_bc7.remove(&done.key.canonical);
                            coord
                                .failed_gpu_uploads
                                .retain(|(p, _), _| p != &done.key.canonical);
                            cache.insert_bc7(done.key.canonical.clone(), done.stamp, img);
                            report.textures_committed += 1;
                            Vec::new()
                        }
                        DecodedPayload::Mesh { mesh, deps } => {
                            cache.insert_mesh(
                                done.key.canonical.clone(),
                                done.stamp,
                                deps.clone(),
                                mesh,
                            );
                            report.meshes_committed += 1;
                            deps
                        }
                    };
                    coord.cached_meta.insert(
                        done.key.clone(),
                        CachedMeta {
                            stamp: done.stamp,
                            deps,
                            last_checked: checked_at,
                        },
                    );
                    coord.errors.remove(&done.key);
                    coord.total_completed += 1;
                    if done.is_reload {
                        coord.total_reloads += 1;
                    }
                }
                Err(message) => {
                    let prior_staged_attempts = if done.key.kind == StreamAssetKind::Texture {
                        coord
                            .failed_gpu_uploads
                            .retain(|(p, _), _| p != &done.key.canonical);
                        coord
                            .staged_bc7
                            .remove(&done.key.canonical)
                            .map(|s| s.prior_attempts)
                            .unwrap_or(0)
                    } else {
                        0
                    };
                    let has_fallback = match done.key.kind {
                        StreamAssetKind::Texture => {
                            cache.get_cached_material(&done.key.canonical).is_some()
                        }
                        StreamAssetKind::Mesh => {
                            cache.get_cached_mesh(&done.key.canonical).is_some()
                        }
                    };
                    let attempts = coord
                        .errors
                        .get(&done.key)
                        .map(|e| e.attempts + 1)
                        .unwrap_or_else(|| prior_staged_attempts + 1);
                    coord.errors.insert(
                        done.key,
                        ErrorMeta {
                            stamp: done.stamp,
                            deps: done.error_deps,
                            message,
                            attempts,
                            has_fallback,
                            origin: ErrorOrigin::Decode,
                            last_checked: checked_at,
                        },
                    );
                    coord.total_failed += 1;
                    report.failed += 1;
                }
            }
        }

        report.remaining_ready = coord.ready.len();
        report.in_flight = coord.total_in_flight();
        report
    }

    /// Wait until all currently queued and active loads finish and commit into `cache`,
    /// or until `timeout` elapses.
    pub fn wait_idle(&mut self, cache: &mut AssetCache, timeout: Duration) -> StreamPollReport {
        let deadline = Instant::now() + timeout;
        let mut total = StreamPollReport::default();

        loop {
            let step = self.poll_with_limit(cache, usize::MAX);
            total.textures_committed += step.textures_committed;
            total.meshes_committed += step.meshes_committed;
            total.failed += step.failed;
            total.stale_discarded += step.stale_discarded;
            total.remaining_ready = step.remaining_ready;
            total.in_flight = step.in_flight;

            let coord = self.inner.coord.lock().unwrap_or_else(|e| e.into_inner());
            if coord.queue.is_empty() && coord.active_workers == 0 && coord.ready.is_empty() {
                total.remaining_ready = 0;
                total.in_flight = 0;
                total.timed_out = false;
                break;
            }
            if !coord.ready.is_empty() {
                drop(coord);
                continue;
            }
            let now = Instant::now();
            if now >= deadline {
                total.remaining_ready = coord.ready.len();
                total.in_flight = coord.total_in_flight();
                total.timed_out = true;
                break;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (_guard, wait_res) = self
                .inner
                .done_cv
                .wait_timeout(coord, remaining)
                .unwrap_or_else(|e| e.into_inner());
            if wait_res.timed_out() {
                // Loop once more to drain any completion that raced with the timeout.
            }
        }

        let final_step = self.poll_with_limit(cache, usize::MAX);
        total.textures_committed += final_step.textures_committed;
        total.meshes_committed += final_step.meshes_committed;
        total.failed += final_step.failed;
        total.stale_discarded += final_step.stale_discarded;
        total.remaining_ready = final_step.remaining_ready;
        total.in_flight = final_step.in_flight;
        if total.in_flight == 0 && total.remaining_ready == 0 {
            total.timed_out = false;
        }
        total
    }

    /// Invalidate a single asset path in `cache` and discard any in-flight or queued loads for it.
    pub fn invalidate_path(&mut self, cache: &mut AssetCache, path: impl AsRef<Path>) -> bool {
        let canonical = normalize_path(path.as_ref());
        let mut removed = cache.remove_texture(&canonical);
        removed |= cache.remove_mesh(&canonical);
        if self.frame_failed_skybox.as_ref() == Some(&canonical) {
            self.frame_failed_skybox = None;
        }

        let mut coord = self.inner.coord.lock().unwrap_or_else(|e| e.into_inner());
        let mut touched = removed;
        let removed_staged = coord.staged_bc7.remove(&canonical).is_some();
        let before_failed_gpu = coord.failed_gpu_uploads.len();
        coord.failed_gpu_uploads.retain(|(p, _), _| p != &canonical);
        let removed_failed_gpu = coord.failed_gpu_uploads.len() != before_failed_gpu;
        for kind in [StreamAssetKind::Texture, StreamAssetKind::Mesh] {
            let key = AssetKey {
                kind,
                canonical: canonical.clone(),
            };
            let had_state = coord.cached_meta.remove(&key).is_some()
                | coord.errors.remove(&key).is_some()
                | coord.latest_job.contains_key(&key)
                | (kind == StreamAssetKind::Texture && (removed_staged || removed_failed_gpu));
            if had_state {
                touched = true;
            }
            if had_state || coord.active_workers > 0 {
                // Bump min_valid_gen so any queued or active worker discards its stale result.
                coord.discard_pending_for_key(&key);
            }
        }
        if touched {
            coord.total_invalidated += 1;
        }
        touched
    }

    /// Invalidate all cached textures and meshes and discard every in-flight or queued load.
    pub fn invalidate_all(&mut self, cache: &mut AssetCache) {
        let (tex_count, mesh_count) = cache.cached_counts();
        cache.clear_assets();
        self.frame_failed_skybox = None;

        let mut coord = self.inner.coord.lock().unwrap_or_else(|e| e.into_inner());
        let discarded = coord.queue.len() + coord.ready.len();
        coord.epoch = coord.epoch.saturating_add(1);
        coord.queue.clear();
        coord.ready.clear();
        coord.latest_job.clear();
        coord.min_valid_gen.clear();
        coord.cached_meta.clear();
        coord.staged_bc7.clear();
        coord.failed_gpu_uploads.clear();
        coord.errors.clear();
        coord.total_stale_discarded += discarded as u64;
        coord.total_invalidated += (tex_count + mesh_count).max(1) as u64;
    }

    /// Scan all cached and previously failed assets on disk and enqueue off-thread reloads for
    /// any file (or glTF external dependency) whose stamp changed.
    pub fn check_hot_reload(&mut self, cache: &AssetCache) -> PrefetchReport {
        self.sync_from_cache(cache);
        let mut keys = BTreeSet::new();

        for (canonical, _) in cache.cached_texture_entries() {
            keys.insert(AssetKey {
                kind: StreamAssetKind::Texture,
                canonical,
            });
        }
        for (canonical, _, _) in cache.cached_mesh_entries() {
            keys.insert(AssetKey {
                kind: StreamAssetKind::Mesh,
                canonical,
            });
        }
        {
            let coord = self.inner.coord.lock().unwrap_or_else(|e| e.into_inner());
            for canonical in coord.staged_bc7.keys() {
                keys.insert(AssetKey {
                    kind: StreamAssetKind::Texture,
                    canonical: canonical.clone(),
                });
            }
            for key in coord.errors.keys() {
                keys.insert(key.clone());
            }
        }

        let mut report = PrefetchReport::default();
        for key in keys {
            report.record(self.inner.submit_normalized(key, true, None, false));
        }

        report
    }

    /// Query the current streaming state of one asset path.
    pub fn asset_state(&self, kind: StreamAssetKind, path: impl AsRef<Path>) -> AssetStreamState {
        self.inner.asset_state(kind, path.as_ref())
    }

    /// Snapshot live worker, queue, counter, and error status.
    pub fn status(&self) -> StreamStatus {
        let coord = self.inner.coord.lock().unwrap_or_else(|e| e.into_inner());
        coord.status_snapshot(None)
    }

    /// Snapshot live status using authoritative cache counts from `cache`.
    pub fn status_with_cache(&self, cache: &AssetCache) -> StreamStatus {
        let counts = cache.cached_counts();
        let coord = self.inner.coord.lock().unwrap_or_else(|e| e.into_inner());
        coord.status_snapshot(Some(counts))
    }

    pub(crate) fn begin_render_frame(&mut self) {
        self.frame_failed_skybox = None;
    }

    /// Non-blocking material texture lookup for render frames: returns cached or staged data
    /// immediately (including last-known-good during hot reload) and queues off-thread loads
    /// when missing or stale.
    pub(crate) fn request_material(
        &mut self,
        cache: &mut AssetCache,
        path: &Path,
        is_srgb: bool,
    ) -> StreamedMaterial {
        let canonical = normalize_path(path);
        let cached = cache.get_cached_material(&canonical);
        let seeded = cached.as_ref().map(|(stamp, _)| (*stamp, Vec::new()));
        let key = AssetKey {
            kind: StreamAssetKind::Texture,
            canonical: canonical.clone(),
        };
        let is_ktx2 = canonical
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ktx2"));
        let submit = self.inner.submit_normalized(key, false, seeded, is_ktx2);

        if is_ktx2 {
            let coord = self.inner.coord.lock().unwrap_or_else(|e| e.into_inner());
            let disk_matches_staged = matches!(
                submit,
                StreamSubmit::AlreadyReady | StreamSubmit::AlreadyFailed
            );

            if disk_matches_staged && let Some(staged) = coord.staged_bc7.get(&canonical) {
                let slot_failed = if is_srgb {
                    staged.failed_srgb
                } else {
                    staged.failed_linear
                };
                if !slot_failed {
                    return StreamedMaterial::Upload(
                        (canonical, staged.stamp),
                        MaterialImage::Bc7(Arc::clone(&staged.img)),
                    );
                }
                return StreamedMaterial::Suppressed {
                    fallback_key: cached.map(|_| canonical.clone()),
                    canonical,
                };
            }

            if let Some((stamp, img)) = cached {
                if coord.failed_gpu_uploads.get(&(canonical.clone(), is_srgb)) == Some(&stamp) {
                    return StreamedMaterial::Suppressed {
                        fallback_key: Some(canonical.clone()),
                        canonical,
                    };
                }
                return StreamedMaterial::Upload((canonical, stamp), img);
            }
            return StreamedMaterial::Pending;
        }

        match cached {
            Some((stamp, img)) => StreamedMaterial::Upload((canonical, stamp), img),
            None => StreamedMaterial::Pending,
        }
    }

    /// Non-blocking PNG texture lookup (used by skybox env maps).
    pub(crate) fn request_png(
        &mut self,
        cache: &mut AssetCache,
        path: &Path,
    ) -> Option<(AssetStamp, Arc<RgbaImage>)> {
        let canonical = normalize_path(path);
        if canonical
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ktx2"))
        {
            self.frame_failed_skybox = Some(canonical.clone());
            let stamp = mtime_fingerprint(&[canonical.as_path()]);
            self.record_texture_upload_error(
                &canonical.display().to_string(),
                None,
                stamp,
                format!(
                    "{}: skybox requires a PNG texture, not KTX2",
                    canonical.display()
                ),
                false,
            );
            return None;
        }
        let cached = cache.get_cached_png(&canonical);
        let seeded = cached.as_ref().map(|(stamp, _)| (*stamp, Vec::new()));
        let key = AssetKey {
            kind: StreamAssetKind::Texture,
            canonical: canonical.clone(),
        };
        let _ = self.inner.submit_normalized(key, false, seeded, false);
        cached.map(|(stamp, img)| ((canonical, stamp), img))
    }

    /// Non-blocking glTF/GLB mesh lookup for render frames: returns cached mesh immediately
    /// (including last-known-good during hot reload) and queues off-thread loads when missing or stale.
    pub(crate) fn request_mesh(
        &mut self,
        cache: &mut AssetCache,
        path: &Path,
    ) -> Option<(AssetStamp, Arc<LoadedMesh>)> {
        let canonical = normalize_path(path);
        let cached = cache
            .get_cached_mesh(&canonical)
            .map(|(stamp, deps, mesh)| (stamp, deps.to_vec(), mesh));
        let seeded = cached
            .as_ref()
            .map(|(stamp, deps, _)| (*stamp, deps.clone()));
        let key = AssetKey {
            kind: StreamAssetKind::Mesh,
            canonical: canonical.clone(),
        };
        let _ = self.inner.submit_normalized(key, false, seeded, false);
        cached.map(|(stamp, _, mesh)| ((canonical, stamp), mesh))
    }

    /// Promote a GPU-validated BC7 texture into `AssetCache` and clear any matching upload error
    /// when no failing slot for the same texture remains active in this frame.
    pub(crate) fn record_texture_upload_success(
        &mut self,
        cache: &mut AssetCache,
        texture_key: &str,
        is_srgb: bool,
        stamp: u64,
        img: &Arc<Bc7>,
        active_failed_slots: &HashSet<(PathBuf, bool)>,
    ) {
        let canonical = PathBuf::from(texture_key);
        let key = AssetKey {
            kind: StreamAssetKind::Texture,
            canonical: canonical.clone(),
        };
        let now = Instant::now();
        let mut coord = self.inner.coord.lock().unwrap_or_else(|e| e.into_inner());

        if coord
            .staged_bc7
            .get(&canonical)
            .is_some_and(|s| s.stamp == stamp)
        {
            let staged = coord.staged_bc7.remove(&canonical).unwrap();
            cache.insert_bc7(canonical.clone(), stamp, Arc::clone(img));
            coord.cached_meta.insert(
                key.clone(),
                CachedMeta {
                    stamp,
                    deps: Vec::new(),
                    last_checked: now,
                },
            );
            coord.total_completed += 1;
            if staged.is_reload {
                coord.total_reloads += 1;
            }
            coord.failed_gpu_uploads.retain(|(p, slot), _| {
                p != &canonical || active_failed_slots.contains(&(p.clone(), *slot))
            });
        } else {
            coord
                .failed_gpu_uploads
                .remove(&(canonical.clone(), is_srgb));
        }

        let other_slot_still_failing = active_failed_slots.iter().any(|(p, _)| p == &canonical)
            || self.frame_failed_skybox.as_ref() == Some(&canonical);
        if !other_slot_still_failing && coord.errors.get(&key).is_some_and(|e| e.stamp == stamp) {
            coord.errors.remove(&key);
            coord.failed_gpu_uploads.retain(|(p, _), _| p != &canonical);
        }
    }

    /// Record a render-thread GPU upload error (such as BC7 sRGB/linear mismatch or oversized map)
    /// without aborting the frame or spamming counters across identical frames.
    pub(crate) fn record_texture_upload_error(
        &mut self,
        texture_key: &str,
        failed_slot: Option<bool>,
        stamp: u64,
        message: String,
        has_fallback: bool,
    ) {
        let canonical = PathBuf::from(texture_key);
        let key = AssetKey {
            kind: StreamAssetKind::Texture,
            canonical: canonical.clone(),
        };
        let origin = match failed_slot {
            Some(is_srgb) => ErrorOrigin::MaterialSlot(is_srgb),
            None => ErrorOrigin::SkyboxKtx2,
        };
        let mut coord = self.inner.coord.lock().unwrap_or_else(|e| e.into_inner());

        if let Some(staged) = coord.staged_bc7.get_mut(&canonical)
            && staged.stamp == stamp
        {
            match failed_slot {
                Some(true) => staged.failed_srgb = true,
                Some(false) => staged.failed_linear = true,
                None => {}
            }
        }
        if let Some(is_srgb) = failed_slot {
            coord
                .failed_gpu_uploads
                .insert((canonical.clone(), is_srgb), stamp);
        }

        let same_already_recorded = coord.errors.get(&key).is_some_and(|e| {
            e.stamp == stamp
                && ((origin == ErrorOrigin::SkyboxKtx2 && e.origin == ErrorOrigin::Decode)
                    || (e.message == message
                        && e.has_fallback == has_fallback
                        && e.origin == origin))
        });
        if same_already_recorded {
            return;
        }
        let prior_attempts = coord
            .staged_bc7
            .get_mut(&canonical)
            .filter(|staged| staged.stamp == stamp)
            .map(|staged| std::mem::take(&mut staged.prior_attempts))
            .unwrap_or(0);
        let attempts = coord
            .errors
            .get(&key)
            .map(|e| e.attempts + 1)
            .unwrap_or_else(|| prior_attempts + 1);
        coord.errors.insert(
            key,
            ErrorMeta {
                stamp,
                deps: Vec::new(),
                message,
                attempts,
                has_fallback,
                origin,
                last_checked: Instant::now(),
            },
        );
        coord.total_failed += 1;
    }
}

impl Drop for AssetStreamer {
    fn drop(&mut self) {
        {
            let mut coord = self.inner.coord.lock().unwrap_or_else(|e| e.into_inner());
            coord.closed = true;
            coord.queue.clear();
        }
        self.inner.work_cv.notify_all();
        self.inner.done_cv.notify_all();
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}

/// Keeps `active_workers` balanced even if a worker callback unwinds in tests.
struct ActiveWorkerGuard<'a> {
    inner: &'a StreamerInner,
    armed: bool,
}

impl Drop for ActiveWorkerGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            let mut coord = self.inner.coord.lock().unwrap_or_else(|e| e.into_inner());
            coord.active_workers = coord.active_workers.saturating_sub(1);
            self.inner.done_cv.notify_all();
        }
    }
}

fn worker_loop(inner: Arc<StreamerInner>) {
    loop {
        let (job, hook, post_hook) =
            {
                let mut coord = inner.coord.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if coord.closed {
                        return;
                    }
                    if let Some(job) = coord.queue.pop_front() {
                        if !coord.is_job_valid(&job.key, job.epoch, job.generation) {
                            coord.total_stale_discarded += 1;
                            if coord.latest_job.get(&job.key).is_some_and(|r| {
                                r.epoch == job.epoch && r.generation == job.generation
                            }) {
                                coord.latest_job.remove(&job.key);
                            }
                            inner.done_cv.notify_all();
                            continue;
                        }
                        coord.active_workers += 1;
                        if coord.active_workers > coord.peak_active_workers {
                            coord.peak_active_workers = coord.active_workers;
                        }
                        #[cfg(test)]
                        let (hook, post_hook) =
                            (coord.decode_hook.clone(), coord.post_decode_hook.clone());
                        #[cfg(not(test))]
                        let (hook, post_hook): (Option<()>, Option<()>) = (None, None);
                        break (job, hook, post_hook);
                    }
                    coord = inner.work_cv.wait(coord).unwrap_or_else(|e| e.into_inner());
                }
            };

        let mut guard = ActiveWorkerGuard {
            inner: &inner,
            armed: true,
        };

        #[cfg(test)]
        let completed = decode_job(job, hook.as_ref(), post_hook.as_ref());
        #[cfg(not(test))]
        let completed = {
            let _ = (hook, post_hook);
            decode_job(job)
        };

        let mut coord = inner.coord.lock().unwrap_or_else(|e| e.into_inner());
        coord.active_workers = coord.active_workers.saturating_sub(1);
        guard.armed = false;

        if coord.closed
            || !coord.is_job_valid(&completed.key, completed.epoch, completed.generation)
        {
            coord.total_stale_discarded += 1;
            if coord
                .latest_job
                .get(&completed.key)
                .is_some_and(|r| r.epoch == completed.epoch && r.generation == completed.generation)
            {
                coord.latest_job.remove(&completed.key);
            }
        } else {
            coord.ready.push_back(completed);
        }
        inner.done_cv.notify_all();
    }
}

fn stale_stamp(stamp_before: u64, stamp_after: u64) -> u64 {
    if stamp_before != stamp_after {
        stamp_before
    } else {
        stamp_after ^ 1
    }
}

fn decode_job(
    job: StreamJob,
    #[cfg(test)] hook: Option<&TestDecodeHook>,
    #[cfg(test)] post_hook: Option<&TestPostDecodeHook>,
) -> CompletedJob {
    #[cfg(test)]
    if let Some(hook) = hook {
        hook(&job.key.canonical, job.key.kind);
    }

    match job.key.kind {
        StreamAssetKind::Texture => decode_texture_job(
            job,
            #[cfg(test)]
            post_hook,
        ),
        StreamAssetKind::Mesh => decode_mesh_job(
            job,
            #[cfg(test)]
            post_hook,
        ),
    }
}

fn decode_mesh_job(
    job: StreamJob,
    #[cfg(test)] post_hook: Option<&TestPostDecodeHook>,
) -> CompletedJob {
    let canonical = &job.key.canonical;

    for retry in 0..2 {
        let pre_deps: Option<Vec<PathBuf>> = gltf_external_dependencies(canonical)
            .ok()
            .map(|deps| deps.into_iter().map(|p| normalize_path(&p)).collect());
        let stamp_before = match &pre_deps {
            Some(deps) => compute_asset_stamp(canonical, deps),
            None => compute_asset_stamp(canonical, &job.known_deps),
        };

        let attempt = decode_gltf_file_with_deps(canonical);

        #[cfg(test)]
        if let Some(hook) = post_hook {
            hook(canonical, StreamAssetKind::Mesh, retry);
        }

        match attempt {
            Ok((mesh, raw_deps)) => {
                let deps: Vec<PathBuf> = raw_deps.into_iter().map(|p| normalize_path(&p)).collect();
                let stamp_after = compute_asset_stamp(canonical, &deps);
                let changed_during_read =
                    pre_deps.as_ref() != Some(&deps) || stamp_before != stamp_after;
                if changed_during_read && retry == 0 {
                    continue;
                }
                let stamp = if changed_during_read {
                    stale_stamp(stamp_before, stamp_after)
                } else {
                    stamp_after
                };
                return CompletedJob {
                    key: job.key,
                    generation: job.generation,
                    epoch: job.epoch,
                    stamp,
                    is_reload: job.is_reload,
                    needs_recheck: changed_during_read,
                    error_deps: Vec::new(),
                    result: Ok(DecodedPayload::Mesh {
                        mesh: Arc::new(mesh),
                        deps,
                    }),
                };
            }
            Err(err) => {
                let post_deps: Option<Vec<PathBuf>> = gltf_external_dependencies(canonical)
                    .ok()
                    .map(|deps| deps.into_iter().map(|p| normalize_path(&p)).collect());
                let error_deps = post_deps
                    .clone()
                    .or_else(|| pre_deps.clone())
                    .unwrap_or_else(|| job.known_deps.clone());
                let stamp_after = compute_asset_stamp(canonical, &error_deps);
                let changed_during_read = pre_deps != post_deps || stamp_before != stamp_after;
                if changed_during_read && retry == 0 {
                    continue;
                }
                let stamp = if changed_during_read {
                    stale_stamp(stamp_before, stamp_after)
                } else {
                    stamp_after
                };
                return CompletedJob {
                    key: job.key,
                    generation: job.generation,
                    epoch: job.epoch,
                    stamp,
                    is_reload: job.is_reload,
                    needs_recheck: changed_during_read,
                    error_deps,
                    result: Err(err.to_string()),
                };
            }
        }
    }
    unreachable!("mesh decode loop always returns by retry 1")
}

fn decode_texture_job(
    job: StreamJob,
    #[cfg(test)] post_hook: Option<&TestPostDecodeHook>,
) -> CompletedJob {
    let canonical = &job.key.canonical;
    let is_ktx2 = canonical
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ktx2"));

    for retry in 0..2 {
        let stamp_before = mtime_fingerprint(&[canonical.as_path()]);
        let decoded = if is_ktx2 {
            std::fs::read(canonical)
                .map_err(|source| {
                    RenderError::AssetIo {
                        path: canonical.display().to_string(),
                        source,
                    }
                    .to_string()
                })
                .and_then(|bytes| {
                    Bc7::parse(&bytes)
                        .map(|bc7| DecodedPayload::Bc7(Arc::new(bc7)))
                        .map_err(|e| format!("{}: {e}", canonical.display()))
                })
        } else {
            decode_png_file(canonical)
                .map(|rgba| DecodedPayload::Png(Arc::new(rgba)))
                .map_err(|e| e.to_string())
        };
        #[cfg(test)]
        if let Some(hook) = post_hook {
            hook(canonical, StreamAssetKind::Texture, retry);
        }
        let stamp_after = mtime_fingerprint(&[canonical.as_path()]);
        let changed_during_read = stamp_before != stamp_after;
        if changed_during_read && retry == 0 {
            continue;
        }
        // If the file kept changing on the second read, stamp with `stamp_before` so the
        // next frame notices the newer disk stamp and schedules a clean follow-up reload.
        let stamp = if changed_during_read {
            stale_stamp(stamp_before, stamp_after)
        } else {
            stamp_after
        };
        return CompletedJob {
            key: job.key,
            generation: job.generation,
            epoch: job.epoch,
            stamp,
            is_reload: job.is_reload,
            needs_recheck: changed_during_read,
            error_deps: Vec::new(),
            result: decoded,
        };
    }
    unreachable!("texture decode loop always returns by retry 1")
}

pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    // When the target file does not exist yet, canonicalize its nearest existing parent
    // and lexically normalize the remaining suffix so keys match once the file is created.
    if let (Some(parent), Some(file_name)) = (path.parent(), path.file_name())
        && !parent.as_os_str().is_empty()
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
    {
        return canon_parent.join(file_name);
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        path.to_path_buf()
    };
    lexical_normalize(&abs)
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn compute_asset_stamp(canonical: &Path, deps: &[PathBuf]) -> u64 {
    if deps.is_empty() {
        return mtime_fingerprint(&[canonical]);
    }
    let mut refs = Vec::with_capacity(deps.len() + 1);
    refs.push(canonical);
    for dep in deps {
        refs.push(dep.as_path());
    }
    mtime_fingerprint(&refs)
}

/// Helper kept by `WindowRunner` to bridge streaming status to the F3 HUD and stderr logs
/// without spamming repeated error messages across frames.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug, Default)]
pub(crate) struct WindowStreamBridge {
    reported_errors: HashMap<(StreamAssetKind, PathBuf), (u64, String)>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl WindowStreamBridge {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Collect newly observed streaming errors (deduplicated per `(kind, path, attempts, message)`).
    pub(crate) fn collect_new_error_lines(&mut self, status: &StreamStatus) -> Vec<String> {
        let mut active_keys = std::collections::HashSet::with_capacity(status.errors.len());
        let mut lines = Vec::new();
        for err in &status.errors {
            let k = (err.kind, err.path.clone());
            active_keys.insert(k.clone());
            let changed = self
                .reported_errors
                .get(&k)
                .is_none_or(|(attempts, msg)| *attempts != err.attempts || msg != &err.message);
            if changed {
                self.reported_errors
                    .insert(k, (err.attempts, err.message.clone()));
                let fallback = if err.has_fallback {
                    " (keeping cached fallback)"
                } else {
                    ""
                };
                lines.push(format!(
                    "[stream] {:?} error for {}: {}{fallback}",
                    err.kind,
                    err.path.display(),
                    err.message
                ));
            }
        }
        self.reported_errors.retain(|k, _| active_keys.contains(k));
        lines
    }

    pub(crate) fn format_extra_stats(
        existing: Option<String>,
        status: Option<&StreamStatus>,
    ) -> Option<String> {
        let Some(status) = status else {
            return existing;
        };
        let line = status.summary_line();
        match existing {
            Some(mut prev) if !prev.is_empty() => {
                prev.push('\n');
                prev.push_str(&line);
                Some(prev)
            }
            _ => Some(line),
        }
    }
}

// ---------------------------------------------------------------------------
// RenderCore and HeadlessRenderer streaming integration
// ---------------------------------------------------------------------------

impl RenderCore {
    pub(crate) fn enable_streaming(&mut self, config: StreamConfig) -> Result<(), RenderError> {
        let streamer = AssetStreamer::new_for_renderer(config)?;
        streamer.sync_from_cache(&self.assets);
        self.streamer = Some(streamer);
        Ok(())
    }

    pub(crate) fn disable_streaming(&mut self) {
        self.streamer = None;
    }

    pub(crate) fn is_streaming_enabled(&self) -> bool {
        self.streamer.is_some()
    }

    pub(crate) fn poll_streaming(&mut self) -> StreamPollReport {
        if let Some(streamer) = self.streamer.as_mut() {
            streamer.poll(&mut self.assets)
        } else {
            StreamPollReport::default()
        }
    }

    pub(crate) fn check_asset_hot_reload(&mut self) -> PrefetchReport {
        if let Some(streamer) = self.streamer.as_mut() {
            streamer.check_hot_reload(&self.assets)
        } else {
            PrefetchReport::default()
        }
    }

    pub(crate) fn streaming_status(&self) -> Option<StreamStatus> {
        self.streamer
            .as_ref()
            .map(|s| s.status_with_cache(&self.assets))
    }

    pub(crate) fn streaming_prefetcher(&self) -> Option<StreamPrefetcher> {
        self.streamer.as_ref().map(AssetStreamer::prefetcher)
    }

    pub(crate) fn invalidate_asset(&mut self, path: &Path) -> bool {
        let canonical = normalize_path(path);
        let canon_str = canonical.display().to_string();
        let removed_cpu = if let Some(streamer) = self.streamer.as_mut() {
            streamer.invalidate_path(&mut self.assets, &canonical)
        } else {
            self.assets.remove_texture(&canonical) | self.assets.remove_mesh(&canonical)
        };
        let removed_gpu = self.evict_gpu_asset(&canon_str);
        removed_cpu || removed_gpu
    }

    pub(crate) fn invalidate_all_assets(&mut self) {
        if let Some(streamer) = self.streamer.as_mut() {
            streamer.invalidate_all(&mut self.assets);
        } else {
            self.assets.clear_assets();
        }
        self.gpu_srgb_textures.clear();
        self.gpu_linear_textures.clear();
        self.material_bgs.clear();
        self.static_meshes
            .retain(|(k, _, _), _| k.starts_with("__heightfield::") || k.starts_with("__prim_"));
        self.static_skinned_meshes.clear();
        if matches!(self.env_cache_key, EnvCacheKey::File(_, _)) {
            self.reset_env_to_default();
        }
        self.shadow_signatures = [None; 3];
    }

    fn evict_gpu_asset(&mut self, canon_str: &str) -> bool {
        let mut removed = false;
        let matches_embedded = |k: &str| {
            k == canon_str || k.starts_with("__gltf_") && k.contains(&format!("::{canon_str}#"))
        };

        let before = self.gpu_srgb_textures.len();
        self.gpu_srgb_textures.retain(|k, _| !matches_embedded(k));
        removed |= self.gpu_srgb_textures.len() != before;

        let before = self.gpu_linear_textures.len();
        self.gpu_linear_textures.retain(|k, _| !matches_embedded(k));
        removed |= self.gpu_linear_textures.len() != before;

        let before = self.static_meshes.len();
        let rigid_node_key = format!("__gltf_node::{canon_str}");
        self.static_meshes
            .retain(|(k, _, _), _| k != canon_str && k != &rigid_node_key);
        removed |= self.static_meshes.len() != before;

        let before = self.static_skinned_meshes.len();
        self.static_skinned_meshes
            .retain(|(k, _), _| k != canon_str);
        removed |= self.static_skinned_meshes.len() != before;

        if matches!(&self.env_cache_key, EnvCacheKey::File(k, _) if k == canon_str) {
            self.reset_env_to_default();
            removed = true;
        }

        if removed {
            self.material_bgs.clear();
            self.shadow_signatures = [None; 3];
        }
        removed
    }
}

impl HeadlessRenderer {
    /// Enable opt-in asynchronous texture and mesh streaming on this renderer.
    /// Headless renderers stay synchronous and deterministic by default until this is called.
    pub fn enable_streaming(&mut self, config: StreamConfig) -> Result<(), RenderError> {
        self.core.enable_streaming(config)
    }

    /// Disable asynchronous streaming and return to synchronous on-demand asset loading.
    pub fn disable_streaming(&mut self) {
        self.core.disable_streaming();
    }

    /// Returns true when asynchronous streaming is enabled on this renderer.
    pub fn is_streaming_enabled(&self) -> bool {
        self.core.is_streaming_enabled()
    }

    /// Return a cloneable thread-safe prefetcher handle when streaming is enabled.
    pub fn streaming_prefetcher(&self) -> Option<StreamPrefetcher> {
        self.core.streaming_prefetcher()
    }

    /// Queue a PNG or KTX2/BC7 texture for off-thread prefetching.
    /// Returns [`StreamSubmit::Deferred`] if streaming is not enabled.
    pub fn prefetch_texture(&self, path: impl AsRef<Path>) -> StreamSubmit {
        self.core
            .streamer
            .as_ref()
            .map_or(StreamSubmit::Deferred, |s| s.prefetch_texture(path))
    }

    /// Queue a glTF or GLB mesh for off-thread prefetching.
    /// Returns [`StreamSubmit::Deferred`] if streaming is not enabled.
    pub fn prefetch_mesh(&self, path: impl AsRef<Path>) -> StreamSubmit {
        self.core
            .streamer
            .as_ref()
            .map_or(StreamSubmit::Deferred, |s| s.prefetch_mesh(path))
    }

    /// Queue all file-backed textures, skyboxes, and meshes referenced by `snapshot`.
    pub fn prefetch_snapshot(
        &self,
        snapshot: &WorldSnapshot,
        asset_root: Option<&Path>,
    ) -> PrefetchReport {
        self.core
            .streamer
            .as_ref()
            .map_or_else(PrefetchReport::default, |s| {
                s.prefetch_snapshot(snapshot, asset_root)
            })
    }

    /// Commit completed off-thread decodes into the renderer's [`AssetCache`].
    pub fn poll_streaming(&mut self) -> StreamPollReport {
        self.core.poll_streaming()
    }

    /// Wait until all in-flight streamed assets finish and commit into the renderer's [`AssetCache`],
    /// or until `timeout` elapses.
    pub fn wait_for_streaming(&mut self, timeout: Duration) -> StreamPollReport {
        if let Some(streamer) = self.core.streamer.as_mut() {
            streamer.wait_idle(&mut self.core.assets, timeout)
        } else {
            StreamPollReport::default()
        }
    }

    /// Check all cached and previously failed assets on disk and enqueue off-thread reloads
    /// for any modified file or external glTF dependency.
    pub fn check_asset_hot_reload(&mut self) -> PrefetchReport {
        self.core.check_asset_hot_reload()
    }

    /// Invalidate one asset path from CPU and GPU caches and discard any in-flight loads for it.
    pub fn invalidate_asset(&mut self, path: impl AsRef<Path>) -> bool {
        self.core.invalidate_asset(path.as_ref())
    }

    /// Invalidate all cached file-backed assets from CPU and GPU caches and discard in-flight loads.
    pub fn invalidate_all_assets(&mut self) {
        self.core.invalidate_all_assets();
    }

    /// Snapshot current streaming concurrency, queue depth, counters, and active errors.
    /// Returns `None` when streaming is disabled.
    pub fn streaming_status(&self) -> Option<StreamStatus> {
        self.core.streaming_status()
    }

    /// Query the streaming state of a single asset path.
    pub fn asset_stream_state(
        &self,
        kind: StreamAssetKind,
        path: impl AsRef<Path>,
    ) -> AssetStreamState {
        self.core
            .streamer
            .as_ref()
            .map_or(AssetStreamState::NotTracked, |s| s.asset_state(kind, path))
    }

    #[cfg(test)]
    pub(crate) fn set_test_decode_hook(&self, hook: Option<TestDecodeHook>) {
        if let Some(streamer) = self.core.streamer.as_ref() {
            streamer.set_test_decode_hook(hook);
        }
    }

    #[cfg(test)]
    pub(crate) fn set_test_post_decode_hook(&self, hook: Option<TestPostDecodeHook>) {
        if let Some(streamer) = self.core.streamer.as_ref() {
            streamer.set_test_post_decode_hook(hook);
        }
    }
}

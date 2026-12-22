//! Process-wide Rust heap allocation tracking and optional OS RSS sampling for `kardyn bench`.
//!
//! Coverage and limits:
//! - `TrackingAllocator` wraps `std::alloc::System` behind an initially `false` relaxed atomic
//!   gate (`TRACKING_ENABLED`). Outside `kardyn bench` (and unit tests that activate it), every
//!   `GlobalAlloc` call delegates straight to `std::alloc::System` with no atomic writes.
//! - `kardyn bench` enables tracking once at command entry before loading scenes, simulations, or
//!   renderers. After activation, every Rust `GlobalAlloc` call (`alloc`, `alloc_zeroed`,
//!   `realloc`, `dealloc`) across all threads is counted using requested `Layout::size()` bytes.
//! - Live-byte metrics (`live_bytes_start`, `live_bytes_end`, `peak_live_bytes`) are measured
//!   relative to the post-startup baseline when tracking was enabled. If an earlier untracked
//!   startup allocation is freed or shrunk after activation, its bytes are counted in
//!   `deallocated_bytes` and `LIVE_BYTES` saturates at zero rather than underflowing, while the
//!   clamped excess is recorded separately so subsequent live-byte readings stay accurate.
//! - Growing `realloc` adds `new - old` to `allocated_bytes`; shrinking `realloc` adds `old - new`
//!   to `deallocated_bytes`. Whenever no pre-activation free clamps `LIVE_BYTES` at zero inside a
//!   run window, `live_bytes_end - live_bytes_start == allocated_bytes - deallocated_bytes`.
//! - Direct C/C++ `malloc`/`new`/`mmap` allocations (QuickJS, Jolt, Box2D, native GPU drivers) and
//!   GPU device-local VRAM are not intercepted by Rust's global allocator.
//! - On Linux, `/proc/self/status` `VmRSS` and `VmHWM` provide whole-process resident memory
//!   snapshots at run boundaries (reported as `null` on unsupported platforms).

use serde::Serialize;
use serde_json::{Value, json};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

static TRACKING_ENABLED: AtomicBool = AtomicBool::new(false);
static ALLOC_CALLS: AtomicU64 = AtomicU64::new(0);
static DEALLOC_CALLS: AtomicU64 = AtomicU64::new(0);
static REALLOC_CALLS: AtomicU64 = AtomicU64::new(0);
static ALLOCATED_BYTES: AtomicU64 = AtomicU64::new(0);
static DEALLOCATED_BYTES: AtomicU64 = AtomicU64::new(0);
static CLAMPED_DEALLOC_BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE_BYTES: AtomicU64 = AtomicU64::new(0);
static PEAK_LIVE_BYTES: AtomicU64 = AtomicU64::new(0);
static TRACK_PEAK: AtomicBool = AtomicBool::new(false);

static SCOPE_LOCK: Mutex<()> = Mutex::new(());

/// Enable process-wide Rust heap allocation accounting once for `kardyn bench` (or unit tests).
///
/// Leaving tracking disabled by default avoids global atomic writes on allocations in normal
/// game runs, exported binaries, and all other CLI commands.
pub(crate) fn enable_tracking() {
    if !TRACKING_ENABLED.load(Ordering::Relaxed) {
        TRACKING_ENABLED.store(true, Ordering::Release);
    }
}

/// Lock-free counting wrapper over [`std::alloc::System`].
pub(crate) struct TrackingAllocator;

impl TrackingAllocator {
    pub(crate) const fn new() -> Self {
        Self
    }
}

#[inline]
fn record_live_growth(delta: u64) {
    let prev = LIVE_BYTES.fetch_add(delta, Ordering::Release);
    if TRACK_PEAK.load(Ordering::Acquire) {
        PEAK_LIVE_BYTES.fetch_max(prev.saturating_add(delta), Ordering::Relaxed);
    }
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

#[inline]
fn live_bytes_from_totals(allocated: u64, deallocated: u64, clamped: u64) -> u64 {
    let credited = u128::from(allocated) + u128::from(clamped);
    credited
        .saturating_sub(u128::from(deallocated))
        .min(u128::from(u64::MAX)) as u64
}

// SAFETY: Delegates directly to `std::alloc::System` without allocating or locking.
unsafe impl GlobalAlloc for TrackingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !TRACKING_ENABLED.load(Ordering::Relaxed) {
            return unsafe { System.alloc(layout) };
        }
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            let size = layout.size() as u64;
            ALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
            ALLOCATED_BYTES.fetch_add(size, Ordering::Release);
            record_live_growth(size);
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if !TRACKING_ENABLED.load(Ordering::Relaxed) {
            return unsafe { System.alloc_zeroed(layout) };
        }
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            let size = layout.size() as u64;
            ALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
            ALLOCATED_BYTES.fetch_add(size, Ordering::Release);
            record_live_growth(size);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if !TRACKING_ENABLED.load(Ordering::Relaxed) {
            unsafe { System.dealloc(ptr, layout) };
            return;
        }
        let size = layout.size() as u64;
        DEALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
        DEALLOCATED_BYTES.fetch_add(size, Ordering::Release);
        record_live_shrink(size);
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if !TRACKING_ENABLED.load(Ordering::Relaxed) {
            return unsafe { System.realloc(ptr, layout, new_size) };
        }
        let new_ptr = unsafe { System.realloc(ptr, layout, new_size) };
        if !new_ptr.is_null() {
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

/// Measured Rust heap and optional OS RSS statistics for one benchmark run window.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct MemoryRunSample {
    pub alloc_calls: u64,
    pub dealloc_calls: u64,
    pub realloc_calls: u64,
    pub allocated_bytes: u64,
    pub deallocated_bytes: u64,
    pub net_bytes: i64,
    pub live_bytes_start: u64,
    pub live_bytes_end: u64,
    pub peak_live_bytes: u64,
    pub peak_delta_bytes: u64,
    pub allocated_bytes_per_tick: f64,
    pub process_rss_bytes_start: Option<u64>,
    pub process_rss_bytes_end: Option<u64>,
    pub process_peak_rss_bytes: Option<u64>,
}

/// RAII scope measuring Rust heap allocations across a single timed run.
pub(crate) struct AllocationScope {
    _guard: MutexGuard<'static, ()>,
    start_alloc_calls: u64,
    start_dealloc_calls: u64,
    start_realloc_calls: u64,
    start_allocated_bytes: u64,
    start_deallocated_bytes: u64,
    start_live_bytes: u64,
    process_rss_bytes_start: Option<u64>,
    finished: bool,
}

impl AllocationScope {
    /// Start a serialized measurement window. Sample RSS before starting heap peak tracking
    /// so reading `/proc/self/status` is excluded from the run's Rust heap counters.
    pub(crate) fn start() -> Self {
        let guard = SCOPE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let process_rss_bytes_start = sample_process_memory().and_then(|m| m.rss_bytes);
        enable_tracking();

        let start_clamped_bytes = CLAMPED_DEALLOC_BYTES.load(Ordering::Acquire);
        let start_deallocated_bytes = DEALLOCATED_BYTES.load(Ordering::Acquire);
        let start_allocated_bytes = ALLOCATED_BYTES.load(Ordering::Acquire);
        let start_live_bytes = live_bytes_from_totals(
            start_allocated_bytes,
            start_deallocated_bytes,
            start_clamped_bytes,
        );
        let start_alloc_calls = ALLOC_CALLS.load(Ordering::Acquire);
        let start_dealloc_calls = DEALLOC_CALLS.load(Ordering::Acquire);
        let start_realloc_calls = REALLOC_CALLS.load(Ordering::Acquire);

        let cur_live = LIVE_BYTES.load(Ordering::Acquire).max(start_live_bytes);
        PEAK_LIVE_BYTES.store(cur_live, Ordering::Release);
        TRACK_PEAK.store(true, Ordering::Release);

        Self {
            _guard: guard,
            start_alloc_calls,
            start_dealloc_calls,
            start_realloc_calls,
            start_allocated_bytes,
            start_deallocated_bytes,
            start_live_bytes,
            process_rss_bytes_start,
            finished: false,
        }
    }

    /// End the measurement window and return exact Rust heap counters plus OS RSS snapshots.
    pub(crate) fn finish(mut self, ticks: u64) -> MemoryRunSample {
        TRACK_PEAK.store(false, Ordering::Release);
        self.finished = true;

        let end_alloc_calls = ALLOC_CALLS.load(Ordering::Acquire);
        let end_dealloc_calls = DEALLOC_CALLS.load(Ordering::Acquire);
        let end_realloc_calls = REALLOC_CALLS.load(Ordering::Acquire);
        let end_clamped_bytes = CLAMPED_DEALLOC_BYTES.load(Ordering::Acquire);
        let end_deallocated_bytes = DEALLOCATED_BYTES.load(Ordering::Acquire);
        let end_allocated_bytes = ALLOCATED_BYTES.load(Ordering::Acquire);
        let end_live_bytes = live_bytes_from_totals(
            end_allocated_bytes,
            end_deallocated_bytes,
            end_clamped_bytes,
        );
        let peak_live_bytes = PEAK_LIVE_BYTES
            .load(Ordering::Acquire)
            .max(self.start_live_bytes)
            .max(end_live_bytes);

        // Read `/proc/self/status` after stopping peak tracking and capturing heap counters.
        let proc_end = sample_process_memory();

        let allocated_bytes = end_allocated_bytes.saturating_sub(self.start_allocated_bytes);
        let deallocated_bytes = end_deallocated_bytes.saturating_sub(self.start_deallocated_bytes);
        let net_bytes = (i128::from(allocated_bytes) - i128::from(deallocated_bytes))
            .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
        let peak_delta_bytes = peak_live_bytes.saturating_sub(self.start_live_bytes);
        let allocated_bytes_per_tick = if ticks > 0 {
            allocated_bytes as f64 / ticks as f64
        } else {
            0.0
        };

        MemoryRunSample {
            alloc_calls: end_alloc_calls.saturating_sub(self.start_alloc_calls),
            dealloc_calls: end_dealloc_calls.saturating_sub(self.start_dealloc_calls),
            realloc_calls: end_realloc_calls.saturating_sub(self.start_realloc_calls),
            allocated_bytes,
            deallocated_bytes,
            net_bytes,
            live_bytes_start: self.start_live_bytes,
            live_bytes_end: end_live_bytes,
            peak_live_bytes,
            peak_delta_bytes,
            allocated_bytes_per_tick,
            process_rss_bytes_start: self.process_rss_bytes_start,
            process_rss_bytes_end: proc_end.and_then(|m| m.rss_bytes),
            process_peak_rss_bytes: proc_end.and_then(|m| m.peak_rss_bytes),
        }
    }
}

impl Drop for AllocationScope {
    fn drop(&mut self) {
        if !self.finished {
            TRACK_PEAK.store(false, Ordering::Release);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProcessMemory {
    rss_bytes: Option<u64>,
    peak_rss_bytes: Option<u64>,
}

#[cfg(target_os = "linux")]
fn sample_process_memory() -> Option<ProcessMemory> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    Some(ProcessMemory {
        rss_bytes: parse_proc_status_kib(&status, "VmRSS:"),
        peak_rss_bytes: parse_proc_status_kib(&status, "VmHWM:"),
    })
}

#[cfg(not(target_os = "linux"))]
fn sample_process_memory() -> Option<ProcessMemory> {
    None
}

#[cfg(any(target_os = "linux", test))]
fn parse_proc_status_kib(content: &str, field: &str) -> Option<u64> {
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

pub(crate) fn units_json() -> Value {
    json!({
        "size": "bytes",
        "count": "allocations",
        "rate": "bytes/tick"
    })
}

pub(crate) fn coverage_json() -> Value {
    json!({
        "rust_heap": "All Rust GlobalAlloc calls (alloc, alloc_zeroed, realloc, dealloc) across all threads after tracking is enabled at `kardyn bench` entry, using requested Layout::size() bytes; realloc accounts net size delta and live_bytes_* is relative to that post-startup baseline.",
        "process_rss": "Linux /proc/self/status VmRSS and VmHWM sampled outside the Rust heap window at run boundaries (null on unsupported platforms). Reflects whole-process resident physical pages.",
        "excluded": [
            "Process and CLI-parsing allocations made before `kardyn bench` enables tracking are excluded from the live_bytes baseline; any later deallocation of those pre-bench blocks is clamped at zero live bytes without underflow.",
            "Direct C/C++ malloc, new, and mmap allocations bypassing Rust GlobalAlloc (including QuickJS, Jolt, Box2D, and native GPU drivers) are excluded from rust_heap.",
            "GPU device-local VRAM allocations are excluded from rust_heap and process_rss.",
            "System allocator rounding, fragmentation, and metadata overhead beyond Layout::size() are excluded from rust_heap.",
            "Warm-up runs, scene loading, determinism verification, and report serialization are excluded from per-run windows."
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hint::black_box;

    // The counters cover every thread. Other libtest cases can allocate or drop
    // buffers while a measurement is open, even when only one scope is active.
    fn in_isolated_process(test_name: &str) -> bool {
        const MARKER: &str = "KARDYN_ALLOCATION_TEST";
        if std::env::var(MARKER).as_deref() == Ok(test_name) {
            return true;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test_name, "--test-threads=1", "--nocapture"])
            .env(MARKER, test_name)
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{output:?}"
        );
        false
    }

    #[test]
    fn tracking_is_disabled_by_default_with_zero_counter_writes() {
        if !in_isolated_process(
            "bench_memory::tests::tracking_is_disabled_by_default_with_zero_counter_writes",
        ) {
            return;
        }
        assert!(!TRACKING_ENABLED.load(Ordering::Relaxed));

        // Exercise alloc, alloc_zeroed, realloc (grow and shrink), and dealloc while disabled.
        let mut zeroed = black_box(vec![0u8; 32 * 1024]);
        assert!(zeroed.iter().all(|&b| b == 0));
        zeroed[0] = 42;
        zeroed.reserve(64 * 1024);
        assert_eq!(zeroed[0], 42);
        zeroed.truncate(4096);
        zeroed.shrink_to_fit();
        assert_eq!(zeroed[0], 42);
        drop(zeroed);

        let mut grown = Vec::with_capacity(1024);
        grown.resize(1024, 9u8);
        grown.reserve(16 * 1024);
        assert_eq!(grown[1023], 9u8);
        drop(black_box(grown));

        assert_eq!(ALLOC_CALLS.load(Ordering::Acquire), 0);
        assert_eq!(DEALLOC_CALLS.load(Ordering::Acquire), 0);
        assert_eq!(REALLOC_CALLS.load(Ordering::Acquire), 0);
        assert_eq!(ALLOCATED_BYTES.load(Ordering::Acquire), 0);
        assert_eq!(DEALLOCATED_BYTES.load(Ordering::Acquire), 0);
        assert_eq!(CLAMPED_DEALLOC_BYTES.load(Ordering::Acquire), 0);
        assert_eq!(LIVE_BYTES.load(Ordering::Acquire), 0);
        assert_eq!(PEAK_LIVE_BYTES.load(Ordering::Acquire), 0);
    }

    #[test]
    fn scope_tracks_alloc_dealloc_peak_and_conservation() {
        if !in_isolated_process(
            "bench_memory::tests::scope_tracks_alloc_dealloc_peak_and_conservation",
        ) {
            return;
        }
        enable_tracking();
        let scope = AllocationScope::start();
        {
            let mut buf: Vec<u8> = Vec::with_capacity(64 * 1024);
            buf.resize(64 * 1024, 7);
            black_box(&buf);
        }
        let sample = scope.finish(10);
        assert!(sample.alloc_calls >= 1);
        assert!(sample.dealloc_calls >= 1);
        assert!(sample.allocated_bytes >= 64 * 1024);
        assert!(sample.deallocated_bytes >= 64 * 1024);
        assert!(sample.peak_delta_bytes >= 64 * 1024);
        assert!(sample.peak_live_bytes >= sample.live_bytes_start + 64 * 1024);
        assert_eq!(
            i128::from(sample.live_bytes_end) - i128::from(sample.live_bytes_start),
            i128::from(sample.net_bytes)
        );
        assert!(
            (sample.allocated_bytes_per_tick - sample.allocated_bytes as f64 / 10.0).abs() < 1e-6
        );
    }

    #[test]
    fn scope_tracks_realloc_growth_and_prewindow_free_without_underflow() {
        if !in_isolated_process(
            "bench_memory::tests::scope_tracks_realloc_growth_and_prewindow_free_without_underflow",
        ) {
            return;
        }
        enable_tracking();
        let pre_owned = black_box(vec![1u8; 32 * 1024]);
        let scope = AllocationScope::start();
        let mut growing = Vec::with_capacity(1024);
        growing.resize(1024, 2u8);
        growing.reserve(8192);
        black_box(&growing);
        drop(pre_owned);
        drop(growing);
        let sample = scope.finish(4);
        assert!(sample.realloc_calls >= 1 || sample.alloc_calls >= 2);
        assert!(sample.deallocated_bytes >= 32 * 1024);
        assert!(sample.net_bytes < 0);
        assert_eq!(
            i128::from(sample.live_bytes_end) - i128::from(sample.live_bytes_start),
            i128::from(sample.net_bytes)
        );
    }

    #[test]
    fn untracked_startup_frees_clamp_without_underflow_or_poisoning_later_scopes() {
        if !in_isolated_process(
            "bench_memory::tests::untracked_startup_frees_clamp_without_underflow_or_poisoning_later_scopes",
        ) {
            return;
        }
        // Allocate two startup buffers before tracking is enabled.
        let startup_before_scope = black_box(vec![1u8; 64 * 1024]);
        let startup_during_scope = black_box(vec![2u8; 64 * 1024]);

        enable_tracking();

        // Freeing an untracked startup buffer before any tracked allocations clamps at zero
        // instead of creating a negative deficit that suppresses later live-byte readings.
        drop(startup_before_scope);
        assert_eq!(LIVE_BYTES.load(Ordering::Acquire), 0);
        assert!(CLAMPED_DEALLOC_BYTES.load(Ordering::Acquire) >= 64 * 1024);

        let tracked_base = black_box(vec![3u8; 24 * 1024]);

        // Scope 1: free the second untracked startup buffer (larger than live_bytes) mid-window.
        let scope1 = AllocationScope::start();
        let peak_buf = black_box(vec![4u8; 16 * 1024]);
        drop(startup_during_scope);
        let post_clamp = black_box(vec![5u8; 12 * 1024]);
        let sample1 = scope1.finish(2);
        assert!(sample1.live_bytes_start >= 24 * 1024);
        assert!(sample1.deallocated_bytes >= 64 * 1024);
        assert!(sample1.net_bytes < 0);
        assert!(sample1.live_bytes_end >= 12 * 1024);
        assert!(sample1.live_bytes_end < 1024 * 1024);
        assert!(sample1.peak_live_bytes >= sample1.live_bytes_start + 16 * 1024);
        assert!(sample1.peak_live_bytes >= sample1.live_bytes_end);
        assert_eq!(
            sample1.peak_delta_bytes,
            sample1.peak_live_bytes - sample1.live_bytes_start
        );

        drop(peak_buf);
        drop(post_clamp);
        drop(tracked_base);

        // Scope 2: subsequent windows retain clean live-byte baseline and exact conservation.
        let scope2 = AllocationScope::start();
        {
            let buf = black_box(vec![6u8; 32 * 1024]);
            black_box(&buf);
        }
        let sample2 = scope2.finish(4);
        assert!(sample2.allocated_bytes >= 32 * 1024);
        assert!(sample2.peak_delta_bytes >= 32 * 1024);
        assert_eq!(
            i128::from(sample2.live_bytes_end) - i128::from(sample2.live_bytes_start),
            i128::from(sample2.net_bytes)
        );
    }

    #[test]
    fn parses_linux_proc_status_kib() {
        let fake = "Name:\tkardyn\nVmHWM:\t   42100 kB\nVmRSS:\t   38000 kB\nThreads:\t1\n";
        assert_eq!(parse_proc_status_kib(fake, "VmHWM:"), Some(42100 * 1024));
        assert_eq!(parse_proc_status_kib(fake, "VmRSS:"), Some(38000 * 1024));
        assert_eq!(parse_proc_status_kib(fake, "VmMissing:"), None);
        assert_eq!(parse_proc_status_kib("VmRSS:\tbad kB\n", "VmRSS:"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn live_linux_proc_memory_reports_positive_rss_and_hwm() {
        let mem = sample_process_memory().expect("/proc/self/status readable on Linux");
        let rss = mem.rss_bytes.expect("VmRSS present");
        let hwm = mem.peak_rss_bytes.expect("VmHWM present");
        assert!(rss > 0);
        assert!(hwm >= rss);
    }
}

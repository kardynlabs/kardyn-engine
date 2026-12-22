//! Portable WebAssembly (`wasm32-unknown-unknown`) C-ABI entrypoints for Kardyn's
//! pure-Rust core (`kardyn-core`) and polyphonic audio mixer (`kardyn-audio`).

use kardyn_audio::LiveAudioMixer;
use kardyn_core::{AudioClipDesc, AudioEvent, DeterministicRng, Scene, VERSION};
use std::alloc::{Layout, alloc, dealloc};
use std::cell::RefCell;

thread_local! {
    static LAST_OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static LAST_ERROR: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static LAST_PCM: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
}

fn set_output_bytes(bytes: Vec<u8>) -> i32 {
    let len = bytes.len() as i32;
    LAST_OUTPUT.with(|slot| *slot.borrow_mut() = bytes);
    LAST_ERROR.with(|slot| slot.borrow_mut().clear());
    len
}

fn set_error_message(msg: impl Into<String>) -> i32 {
    let bytes = msg.into().into_bytes();
    LAST_OUTPUT.with(|slot| slot.borrow_mut().clear());
    LAST_ERROR.with(|slot| *slot.borrow_mut() = bytes);
    -1
}

/// Allocate `len` bytes in linear memory for passing UTF-8 scene text from a host.
#[unsafe(no_mangle)]
pub extern "C" fn kardyn_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return std::ptr::null_mut();
    }
    let Ok(layout) = Layout::from_size_align(len, 1) else {
        return std::ptr::null_mut();
    };
    // SAFETY: `layout` has non-zero size and alignment 1.
    unsafe { alloc(layout) }
}

/// Free a buffer previously returned by [`kardyn_alloc`].
///
/// # Safety
/// `ptr` must have been allocated by [`kardyn_alloc`] with the exact same `len`,
/// and must not be freed more than once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kardyn_free(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    if let Ok(layout) = Layout::from_size_align(len, 1) {
        // SAFETY: caller guarantees `ptr` came from `kardyn_alloc(len)`.
        unsafe { dealloc(ptr, layout) };
    }
}

/// Pointer to the UTF-8 engine version string.
#[unsafe(no_mangle)]
pub extern "C" fn kardyn_version_ptr() -> *const u8 {
    VERSION.as_ptr()
}

/// Byte length of the UTF-8 engine version string.
#[unsafe(no_mangle)]
pub extern "C" fn kardyn_version_len() -> usize {
    VERSION.len()
}

/// Parse and validate a JSON scene buffer.
/// Returns the entity count (`>= 0`) on success, or `-1` on invalid UTF-8, JSON, or schema.
///
/// # Safety
/// `ptr` must be valid for reads of `len` bytes when `len > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kardyn_validate_scene_json(ptr: *const u8, len: usize) -> i32 {
    if ptr.is_null() || len == 0 {
        return -1;
    }
    // SAFETY: caller guarantees `ptr..ptr+len` is valid readable memory.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return -1;
    };
    match Scene::from_json_str(text) {
        Ok(scene) => scene.entities.len() as i32,
        Err(_) => -1,
    }
}

/// Parse and validate a TOML scene buffer.
/// Returns the entity count (`>= 0`) on success, or `-1` on invalid UTF-8, TOML, or schema.
///
/// # Safety
/// `ptr` must be valid for reads of `len` bytes when `len > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kardyn_validate_scene_toml(ptr: *const u8, len: usize) -> i32 {
    if ptr.is_null() || len == 0 {
        return -1;
    }
    // SAFETY: caller guarantees `ptr..ptr+len` is valid readable memory.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return -1;
    };
    match Scene::from_toml_str(text) {
        Ok(scene) => scene.entities.len() as i32,
        Err(_) => -1,
    }
}

/// Parse a JSON scene and return the total count of merged horizontal tilemap collider spans,
/// or `-1` if the scene is invalid.
///
/// # Safety
/// `ptr` must be valid for reads of `len` bytes when `len > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kardyn_tilemap_collider_spans_json(ptr: *const u8, len: usize) -> i32 {
    if ptr.is_null() || len == 0 {
        return -1;
    }
    // SAFETY: caller guarantees `ptr..ptr+len` is valid readable memory.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return -1;
    };
    let Ok(scene) = Scene::from_json_str(text) else {
        return -1;
    };
    let spans: usize = scene
        .tilemaps
        .iter()
        .map(|tm| tm.build_collider_spans().len())
        .sum();
    spans as i32
}

/// Draw `steps` values from [`DeterministicRng`] seeded with `seed` and return the final `u32`.
/// Produces bit-identical results across native and WebAssembly targets.
#[unsafe(no_mangle)]
pub extern "C" fn kardyn_rng_u32(seed: u64, steps: u32) -> u32 {
    let mut rng = DeterministicRng::from_seed(seed);
    let mut val = 0u32;
    for _ in 0..steps.max(1) {
        val = rng.next_u32();
    }
    val
}

/// Trigger a synthesized tone through [`LiveAudioMixer`] and return its RMS amplitude.
#[unsafe(no_mangle)]
pub extern "C" fn kardyn_mix_tone_rms(freq_hz: f32, duration_secs: f32, sample_rate: u32) -> f32 {
    if !freq_hz.is_finite()
        || freq_hz <= 0.0
        || !duration_secs.is_finite()
        || duration_secs <= 0.0
        || sample_rate == 0
    {
        return -1.0;
    }
    let clips = vec![AudioClipDesc {
        name: "tone".into(),
        path: None,
        frequency_hz: freq_hz,
        duration_secs,
        gain: 0.6,
        stream: false,
    }];
    let mut mixer = LiveAudioMixer::new(sample_rate);
    if mixer.load_clips(&clips, None).is_err() {
        return -1.0;
    }
    mixer.trigger(&AudioEvent::one_shot(0, "tone".into(), 1.0, 1.0));
    let frames = ((duration_secs * sample_rate as f32).round() as usize).clamp(64, 96_000);
    let mut buf = vec![0.0f32; frames];
    mixer.render_mono_f32(&mut buf);
    let sum_sq: f64 = buf.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum_sq / buf.len() as f64).sqrt() as f32
}

/// Pointer to the most recent UTF-8 output buffer written by [`kardyn_parse_scene_toml_json`].
#[unsafe(no_mangle)]
pub extern "C" fn kardyn_result_ptr() -> *const u8 {
    LAST_OUTPUT.with(|slot| slot.borrow().as_ptr())
}

/// Byte length of the most recent UTF-8 output buffer.
#[unsafe(no_mangle)]
pub extern "C" fn kardyn_result_len() -> usize {
    LAST_OUTPUT.with(|slot| slot.borrow().len())
}

/// Pointer to the most recent UTF-8 error message.
#[unsafe(no_mangle)]
pub extern "C" fn kardyn_error_ptr() -> *const u8 {
    LAST_ERROR.with(|slot| slot.borrow().as_ptr())
}

/// Byte length of the most recent UTF-8 error message.
#[unsafe(no_mangle)]
pub extern "C" fn kardyn_error_len() -> usize {
    LAST_ERROR.with(|slot| slot.borrow().len())
}

/// Pointer to the most recent interleaved stereo `f32` PCM buffer (`[L0, R0, ...]`).
#[unsafe(no_mangle)]
pub extern "C" fn kardyn_pcm_ptr() -> *const f32 {
    LAST_PCM.with(|slot| slot.borrow().as_ptr())
}

/// Total `f32` sample count (`frames * 2`) in the most recent stereo PCM buffer.
#[unsafe(no_mangle)]
pub extern "C" fn kardyn_pcm_len() -> usize {
    LAST_PCM.with(|slot| slot.borrow().len())
}

/// Parse and validate a TOML scene and serialize the normalized [`Scene`] to UTF-8 JSON
/// stored in the thread-local result buffer (`kardyn_result_ptr` / `kardyn_result_len`).
/// Returns the byte length (`>= 0`) on success, or `-1` on error (details in `kardyn_error_*`).
///
/// # Safety
/// `ptr` must be valid for reads of `len` bytes when `len > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kardyn_parse_scene_toml_json(ptr: *const u8, len: usize) -> i32 {
    if ptr.is_null() || len == 0 {
        return set_error_message("scene buffer is empty");
    }
    // SAFETY: caller guarantees `ptr..ptr+len` is valid readable memory.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(err) => return set_error_message(format!("invalid UTF-8: {err}")),
    };
    let scene = match Scene::from_toml_str(text) {
        Ok(scene) => scene,
        Err(err) => return set_error_message(err.to_string()),
    };
    match serde_json::to_vec(&scene) {
        Ok(json) => set_output_bytes(json),
        Err(err) => set_error_message(format!("failed to serialize scene JSON: {err}")),
    }
}

/// Synthesize a stereo-panned tone through [`LiveAudioMixer`] into the 4-byte-aligned
/// thread-local PCM buffer (`kardyn_pcm_ptr` / `kardyn_pcm_len`).
/// Returns the stereo frame count (`>= 0`) on success, or `-1` on invalid arguments.
#[unsafe(no_mangle)]
pub extern "C" fn kardyn_mix_stereo_tone_f32(
    freq_hz: f32,
    pan: f32,
    duration_secs: f32,
    sample_rate: u32,
) -> i32 {
    if !freq_hz.is_finite()
        || freq_hz <= 0.0
        || !pan.is_finite()
        || !duration_secs.is_finite()
        || duration_secs <= 0.0
        || sample_rate == 0
    {
        LAST_PCM.with(|slot| slot.borrow_mut().clear());
        return -1;
    }
    let clips = vec![AudioClipDesc {
        name: "tone".into(),
        path: None,
        frequency_hz: freq_hz,
        duration_secs,
        gain: 0.65,
        stream: false,
    }];
    let mut mixer = LiveAudioMixer::new(sample_rate);
    if mixer.load_clips(&clips, None).is_err() {
        LAST_PCM.with(|slot| slot.borrow_mut().clear());
        return -1;
    }
    let mut ev = AudioEvent::one_shot(0, "tone".into(), 1.0, 1.0);
    ev.pan = pan.clamp(-1.0, 1.0);
    mixer.trigger(&ev);
    let frames = ((duration_secs * sample_rate as f32).round() as usize).clamp(64, 96_000);
    let mut buf = vec![0.0f32; frames * 2];
    mixer.render_stereo_f32(&mut buf);
    LAST_PCM.with(|slot| *slot.borrow_mut() = buf);
    frames as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasm_abi_functions_work_and_match_core_deterministically() {
        let valid_toml = r#"
[scene]
name = "wasm-test"
mode = "2d"
seed = 42

[[entities]]
name = "hero"
[entities.transform]
position = [0.0, 1.0, 0.0]
"#;
        let ptr = kardyn_alloc(valid_toml.len());
        assert!(!ptr.is_null());
        unsafe {
            std::ptr::copy_nonoverlapping(valid_toml.as_ptr(), ptr, valid_toml.len());
            assert_eq!(kardyn_validate_scene_toml(ptr, valid_toml.len()), 1);
            let json_len = kardyn_parse_scene_toml_json(ptr, valid_toml.len());
            assert!(json_len > 0);
            let json_bytes = std::slice::from_raw_parts(kardyn_result_ptr(), kardyn_result_len());
            let parsed: serde_json::Value = serde_json::from_slice(json_bytes).unwrap();
            assert_eq!(parsed["scene"]["name"], "wasm-test");
            assert_eq!(parsed["entities"][0]["name"], "hero");
            assert_eq!(kardyn_error_len(), 0);
            kardyn_free(ptr, valid_toml.len());
        }

        let bad = b"not valid toml = = =";
        unsafe {
            assert_eq!(kardyn_validate_scene_toml(bad.as_ptr(), bad.len()), -1);
            assert_eq!(kardyn_parse_scene_toml_json(bad.as_ptr(), bad.len()), -1);
            assert!(kardyn_error_len() > 0);
            let err_bytes = std::slice::from_raw_parts(kardyn_error_ptr(), kardyn_error_len());
            let err_str = std::str::from_utf8(err_bytes).unwrap();
            assert!(!err_str.is_empty());
        }

        // Exact RNG sequence check matching Node.js wasm32 execution.
        assert_eq!(kardyn_rng_u32(2026, 10), 1021650317);
        assert_eq!(kardyn_rng_u32(2026, 10), {
            let mut r = DeterministicRng::from_seed(2026);
            let mut v = 0;
            for _ in 0..10 {
                v = r.next_u32();
            }
            v
        });

        let rms = kardyn_mix_tone_rms(440.0, 0.1, 22050);
        assert!(rms > 0.05 && rms < 0.9, "unexpected tone RMS: {rms}");

        let frames = kardyn_mix_stereo_tone_f32(520.0, 1.0, 0.1, 22_050);
        assert!(frames > 1000);
        assert_eq!(kardyn_pcm_len(), (frames as usize) * 2);
        let pcm = unsafe { std::slice::from_raw_parts(kardyn_pcm_ptr(), kardyn_pcm_len()) };
        let peak_l = pcm
            .iter()
            .step_by(2)
            .map(|s| s.abs())
            .fold(0.0f32, f32::max);
        let peak_r = pcm
            .iter()
            .skip(1)
            .step_by(2)
            .map(|s| s.abs())
            .fold(0.0f32, f32::max);
        assert!(peak_r > 0.2, "expected right channel energy, got {peak_r}");
        assert!(
            peak_l < 0.01,
            "expected hard-right pan silence on left, got {peak_l}"
        );
    }
}

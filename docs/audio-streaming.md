# Native disk audio streaming

Long WAV music tracks can stream from disk during native playback instead of decoding the full file into memory at scene load. Streaming is opt-in per clip. Existing scenes and non-streaming clips keep their default in-memory behavior, and offline WAV or video exports keep deterministic eager decoding. See [native audio mixing](audio-mixing.md) for bus routing, filters, aux effects and music transitions.

## Quick start

Add `stream = true` to a WAV `[[audio]]` clip in `scene.toml`. Scripts play and transition it with the existing `playMusic`, `transitionMusic`, `playSound` and `playSoundAt` calls.

```toml
[[audio]]
name = "explore"
path = "audio/explore.wav"
gain = 0.65
stream = true

[[audio]]
name = "combat"
path = "audio/combat.wav"
gain = 0.7
stream = true

[[audio]]
name = "hit"
path = "audio/hit.wav"
gain = 0.8
```

`stream` defaults to `false` and is omitted when serialized as `false`.

## Format and validation rules

- `stream = true` requires a non-empty `.wav` file path in scene validation.
- Streaming supports uncompressed PCM RIFF WAV files (`format = 1`), 8-bit unsigned or 16-bit signed, mono or stereo. Extra chunks such as `JUNK` or `LIST` are skipped by seeking past them.
- Non-WAV files (including OGG Vorbis, even if renamed `.wav`), compressed or floating-point WAV formats, truncated payloads and unaligned `data` chunks are rejected at header inspection without reading the audio payload.
- `kardyn validate` checks stream-only WAV clips with header inspection instead of decoding the full file into memory. If a file is shared by both a streamed clip and a non-streamed clip, full eager validation still runs.

## How streaming works

When `LiveAudioMixer::load_clips` loads a scene that has at least one `stream = true` clip:

1. Each streamed clip opens the WAV file briefly, validates the RIFF/WAVE header, and preloads only a small bounded priming prefix (default 2,048 mono `f32` samples, 8 KB per clip). The full PCM payload is never decoded into RAM during load.
2. One background decoder worker thread (`kardyn-audio-stream`) serves a fixed, pre-allocated pool of lock-free single-producer single-consumer ring buffers (default 6 slots, 32,768 mono `f32` samples or 128 KB per slot, 768 KB total).
3. The mixer methods `render_stereo_f32`, `render_stereo_i16`, `render_mono_f32` and `render_mono_i16` consume buffered samples without reading files, waiting for the worker or allocating memory. The native output sink still locks its shared mixer before calling these methods.
4. Streamed voices run through the same `SoftwareMixer` pipeline as in-memory clips, including linear resampling, sub-bus routing, filters, aux sends, equal-power crossfades, `fadeOutIn` and sample-accurate `syncTime` seeks.
5. Scenes without any `stream = true` clips spawn no streaming worker thread and allocate no ring buffer pool.

## Underrun policy and error handling

- If disk decoding falls behind playback, the mixer increments `underrun_events` and `underrun_frames`, decays the last sample smoothly to silence to avoid a hard click, wakes the worker and holds the playback position until samples arrive.
- Playback resumes once the ring buffer reaches `resume_watermark_samples` (default 2,048 samples) or the worker reaches EOF, applying a 64-frame micro-fade-in on recovery.
- A music voice that is fading out continues advancing its stop fade during an underrun so stopping tracks are always reaped.
- If a file disappears, is truncated, or fails to read mid-stream, the worker records `io_errors` and stops decoding that slot. The mixer drains any samples already buffered and finishes the voice cleanly.

## Lifecycle, loops and cleanup

- Looping streams wrap seamlessly to `data_offset` inside the worker with no silence gap at the seam.
- Stopping a voice, calling `clear_voices` or `reset_all`, or running a `sceneReset` releases the active stream slot via lock-free atomics so the worker closes the file handle promptly.
- Reloading clips (`load_clips` / `reload_clips` / `reset_and_reload_clips`) cancels active slots and waits briefly off the audio thread for old file handles to close. Reloading to a scene with no streamed clips shuts down the worker thread and frees the ring buffer pool.
- Dropping `LiveAudioMixer` or `LiveAudioSink` stops and joins the streaming worker cleanly.

## Rust configuration and diagnostics

Use `LiveAudioMixer::with_stream_config` to tune buffer bounds, `stream_stats` to inspect runtime counters, and `wait_for_stream_prefill` off the audio thread in loading screens or tests.

```rust
use kardyn_audio::{LiveAudioMixer, StreamAudioConfig};
use std::time::Duration;

let config = StreamAudioConfig {
    max_active_streams: 4,
    ring_capacity_samples: 32_768,
    chunk_frames: 2_048,
    prime_frames: 2_048,
    resume_watermark_samples: 2_048,
};
let mut mixer = LiveAudioMixer::with_stream_config(44_100, config);
// After load_clips and trigger:
let _ready = mixer.wait_for_stream_prefill(Duration::from_secs(2));
let stats = mixer.stream_stats();
assert!(stats.resident_buffer_bytes() <= 1024 * 1024);
```

## Limits

- Only uncompressed 8-bit and 16-bit mono/stereo PCM RIFF WAV files can stream from disk in this increment. OGG Vorbis clips stay memory-loaded (`stream = false`).
- Stereo WAV files are mixed down to mono `f32` during decoding before mixer stereo panning, matching in-memory WAV decoding and offline export.
- Active streamed voices are bounded by `max_active_streams` (default 6, clamped to 1 through 16). Triggering more simultaneous streamed voices than available slots steals a stopping music stream first, then the oldest non-music stream, then the oldest active stream.
- Offline exports (`mix_events_pcm`, `mix_events_stereo_pcm`) keep synchronous eager decoding for deterministic output.
- Disk streaming is native-only. WebAssembly and browser builds reject `stream = true` clips. Mobile device verification remains deferred.

## Verification

```sh
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-core --lib audio
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-core --lib validates_streaming_audio_clip_declarations
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-audio
KARDYN_TELEMETRY=0 cargo test --locked -p kardyn-cli --test project
KARDYN_TELEMETRY=0 cargo check --locked --target wasm32-unknown-unknown -p kardyn-wasm
```

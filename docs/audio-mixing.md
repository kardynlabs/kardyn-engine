# Native audio mixing

Native playback, stereo WAV export and video export use the same Rust mixer. The scene declares sound assets and scripts select routing, effects and transitions. See the [SDK declarations](../sdk/kardyn.d.ts) and [basic music and spatial sound controls](game-systems.md#music-and-spatial-sound).

## Quick start

Declare `explore`, `combat` and `callout` as audio clips in your scene. Use this script at the root of a generated native project. Press C to filter the music during dialogue and B to switch tracks.

```ts
import type { WorldApi } from "./sdk/kardyn";

export function onInit(w: WorldApi) {
  w.setAudioAuxEffect({
    mode: "room",
    roomSize: 1.0,
    feedback: 0.55,
    dampingHz: 4500,
    returnGain: 0.65,
  });
  w.setAudioBusSend("sfx", 0.35);
  w.setAudioBusSend("ambience", 0.5);
  w.transitionMusic({
    clip: "explore",
    volume: 0.6,
    fadeSeconds: 0.6,
    mode: "crossfade",
    curve: "equalPower",
  });
}

export function onFixedUpdate(w: WorldApi) {
  if (w.input.wasKeyPressed("KeyC")) {
    // Muffle music while keeping dialogue and UI clicks crisp.
    w.setAudioBusFilter("music", { mode: "lowPass", cutoffHz: 650, fadeSeconds: 0.35 });
    w.setAudioBusVolume("music", 0.45, 0.35);
    w.playSound("callout", 1.0, 1.0, "voice");
  }
  if (w.input.wasKeyPressed("KeyB")) {
    // Crossfade to synced combat stem without restarting playback position.
    w.transitionMusic({
      clip: "combat",
      volume: 0.7,
      fadeSeconds: 0.8,
      mode: "crossfade",
      curve: "equalPower",
      continuity: "syncTime",
    });
  }
}
```

## Signal path

1. `playMusic` and `transitionMusic` use the music bus. `playSound` and `playSoundAt` default to the effects bus. Pass `"sfx"`, `"music"`, `"ambience"`, `"voice"` or `"ui"` as the last argument to select a bus. A sound routed to music leaves the current track playing.
2. Each bus applies its volume ramp and filter. A send copies part of that signal into the shared stereo effect while the dry signal continues to the master bus.
3. The master volume and filter apply to the combined signal, including effect tails. A master volume of zero silences everything. The master cannot send back into the effect.
4. Live playback scales the result by 0.85 and soft clips above 0.95. Stereo export uses full scale and clamps samples to the output range.

Volume, filter and send getters return the requested settings. They do not sample a ramp in progress. Ramps advance by output frames, so changing callback size preserves timing. The setter methods return a boolean. Invalid settings leave the last accepted value in place.

| Method | Settings |
| --- | --- |
| `setAudioBusVolume(bus, volume, fadeSeconds?)` | Finite volume clamped to 0 through 2. Defaults to an immediate change. |
| `setAudioBusFilter(bus, spec)` | Select `lowPass`, `highPass` or `bandPass`. Set `cutoffHz` from 20 to 20000, `q` from 0.5 to 10 and `mix` from 0 to 1. Frequency sweeps use logarithmic interpolation. |
| `setAudioBusSend(bus, level, fadeSeconds?)` | Post-filter send level from 0 to 1 on any sub-bus. |
| `setAudioAuxEffect(spec)` | Select one shared `delay` or `room` effect. Switching modes reuses a fixed buffer capped at 96,000 stereo frames. |

Use `null` to disable a filter or effect immediately. Use `{ mode: "off", fadeSeconds: 0.2 }` to fade it out. Fade durations range from 0 to 60 seconds.

For delay, set `delaySeconds` from 0.01 to 1 and `crossFeed` from 0 to 1 for stereo echoes. For room reverb, set `roomSize` from 0.25 to 2. Both modes accept `feedback` from 0 to 0.85, `dampingHz` from 200 to 20000 and `returnGain` from 0 to 1.

## Music transitions

`playMusic` replaces the current music immediately, including when the incoming volume is zero. `transitionMusic` requires a declared clip, positive volume up to 2 and pitch from 0.125 to 8. Unknown clips and invalid settings return `false`. Up to four music voices can overlap within the overall 64-voice limit.

| Mode | Behavior |
| --- | --- |
| `crossfade` (default) | Fade out the current tracks as the incoming track fades in. |
| `fadeOutIn` | Use half the duration for each phase. When no music is playing, use the full duration for the incoming track. |
| `replace` | Stop the old track immediately and fade in the new track. |

The default `equalPower` curve uses sine and cosine fades. Use `linear` for a constant rate of gain change. The default `restart` begins at the start of the new clip. Use `syncTime` to follow the outgoing track's playback time across sample rates. Looping files wrap at the end. A non-looping clip cannot start past its duration.

## Scene changes and replay

After a scene has emitted audio or mixer settings, a successful scene change records a `sceneReset` command before the destination scene initializes. The mixer clears voices, bus settings and effect tails so the new scene starts with its own settings. Full scene reloads also reset the mixer. A rejected scene change keeps the source mix. The Citadel benchmark exercises this boundary at tick 102.

## Compatibility and limits

- In v0.15.0, synthesized tones had different envelopes in live playback and WAV export. Both now use the offline timing model for one-shots. Pitch changes frequency while duration stays fixed. One-shots decay linearly from the start. Looping tones sustain a continuous sine wave. For a specific attack or loop envelope, supply a WAV or OGG file.
- Audio sources mix down to mono before stereo panning. Multi-voice summation can round differently from earlier exports. Compare audio levels and timing when upgrading.
- Video windows recover settled mixer settings from events before the start tick. A window does not reconstruct earlier voices, partial ramps or effect tails.
- For long 8-bit or 16-bit PCM WAV tracks, add `stream = true` to the clip in `[[audio]]`. [Native WAV streaming](audio-streaming.md) uses bounded buffers during live playback. Offline WAV and video exports still decode the full clip. Leave streaming off for OGG Vorbis and short effects.
- Browser exports use Web Audio for buses, filters, effects and transitions on file-backed clips. Mobile device verification remains deferred.

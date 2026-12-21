# Desktop frame-time diagnostics (`F3`)

Interactive desktop windows (`--window`) include a built-in performance overlay toggled with `F3`.

## Shortcut behavior

- Press `F3` to toggle the stats readout and the frame-time history bar graph together.
- When `F3` is off, other debug badges (`F1` free-fly camera, `F2` colliders, `F5`/`F6` pause and single-step) still render in the top-right panel without the graph.
- When multiple debug badges are active alongside `F3`, badges wrap inside the panel above the graph so they remain readable without colliding with the plot.
- The overlay is disabled when the active `WindowHost` reserves shortcuts (`owns_shortcuts() == true`).

## Fixed ticks and input

The desktop window starts counting elapsed time after GPU setup. Each frame can run zero to eight simulation ticks. If a scene changes the simulation rate during a tick, the scheduler stops the current batch and uses the new rate on the next frame. A long hitch can slow simulation time because the scheduler caps catch-up work.

The window remembers keyboard, mouse and sampled gamepad button presses between ticks. For example, a tap sampled on a 240 Hz display can reach a 60 Hz simulation even if the button is up again by the next tick. A tap, captured mouse movement or scroll delta applies once during catch-up. Held buttons stay down across ticks. Free-fly camera mode keeps movement inputs out of gameplay.

To exercise the desktop scheduler without opening a window, run `cargo test --locked -p kardyn-runtime --test frame_rate_combat_timing`. The suite checks tick ordering, contacts, audio and combat with simulated frame intervals, including jitter and hitches. It does not measure display latency or hardware polling.

## Sampling and history buffer

- The window loop records each raw wall-clock frame duration in milliseconds into a fixed-size 120-frame ring buffer (`FrameHistory`).
- Recording runs continuously while the window is open without per-frame heap allocation, so toggling `F3` on displays the most recent frames immediately.
- Once 120 frames are stored, each new frame overwrites the oldest entry.
- The headline FPS and millisecond value remain smoothed with an exponential moving average, while the bar graph plots the raw unsmoothed frame durations from oldest (left) to newest (right).

## Graph scale, 16.7 ms reference, and spike clipping

- The vertical axis uses a fixed `0 ms` to `50 ms` scale so normal frame bars stay vertically stable when a hitch enters or leaves the 120-frame window.
- A bright horizontal reference line marks `16.7 ms` (the 60 FPS frame budget), and a faint guide marks `33.3 ms` (30 FPS).
- Bars are colored by duration band:
  - Up to `16.7 ms`: green-teal (within 60 FPS budget).
  - `16.7 ms` to `33.3 ms`: amber (30 to 60 FPS).
  - `33.3 ms` to `50.0 ms`: orange-red (20 to 30 FPS).
  - Above `50.0 ms`: crimson with a bright cap marker at the top of the plot.
- **Spike clipping**: Frames longer than `50.0 ms` are clipped to the `50 ms` plot ceiling so a single large hitch does not compress normal frames into unreadable slivers. The unclipped raw duration stays in the 120-frame buffer, and the graph header reports the true unclipped peak (`max ... ms`) together with a clip indicator whenever at least one retained frame exceeds `50 ms`.

## Empty state and window resizes

- Before any frame is recorded, the graph renders the backdrop, millisecond scale labels, and `16.7 ms` reference line with no bars.
- Partial histories (fewer than 120 frames) anchor the newest frame at the right edge of the plot and scroll left as new frames arrive.
- The panel moves below overlapping score strips near the top edge.
- Layout uses the current window dimensions on every frame.
  - Axis labels (`50 ms`, `16.7 ms`, `0 ms`) omit ticks that would collide on short windows.
  - If the plot narrows below 120 pixels, adjacent slots aggregate into pixel-wide columns using the maximum duration in each column so spikes stay visible.
  - If a window becomes too small to fit the graph below the text block safely, the graph is omitted while keeping HUD coordinates within screen bounds.

## Determinism and scope

- The diagnostics overlay appends screen-space `HudItem` geometry only to the local render snapshot inside `kardyn-render`'s desktop window loop.
- It does not affect fixed-timestep simulation stepping, simulation snapshots, replays, headless captures, mobile render targets, or the TypeScript scripting API.

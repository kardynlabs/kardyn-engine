# Rigid instance benchmark

Run from the repository root. The optional output directory receives one PNG with directional shadows and one without.

```sh
cargo run --locked --release -p kardyn-cli --example instance_passes -- /tmp/kardyn-captures
```

The camera looks across 192 East Dock crates spanning the near and far cascades. Every seventh crate has shadow casting disabled. Two use alpha masking and blending to exercise separate material paths. One crate moves vertically by 10 cm each frame to invalidate both shadow caches. The camera, lighting and other transforms stay fixed.

The table shows the median of three alternating release runs per build on integrated Radeon graphics at 1280×720 with 4× MSAA. The baseline is `ebf18b0` with the same example and draw and upload counters. Each run warms up for 20 frames and times the next 120. Submit measures CPU wall time through queue submission. Frame includes waiting for the GPU and reading back RGBA pixels. Neither includes simulation.

| Build | Shadows | Camera draws | Near draws | Far draws | Upload bytes | Submit ms | Frame ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Baseline | On | 24 | 18 | 24 | 90,720 | 1.179 | 10.618 |
| Per-pass batching | On | 12 | 12 | 12 | 15,360 | 0.554 | 9.643 |
| Baseline | Off | 12 | 0 | 0 | 85,600 | 1.067 | 8.064 |
| Per-pass batching | Off | 12 | 0 | 0 | 5,120 | 0.410 | 7.271 |

Counts cover rigid instanced draws and writes to their instance buffer on the last timed frame. Transparent glTF sections stay in the sorted blend pass. Each camera or shadow pass selects its own instances. Identical selections and adjacent sections with identical instance data share ranges. Different selections can increase first-frame storage. Subsequent frames compare 32-record chunks with the previous upload and coalesce neighboring changes.

With shadows disabled, the before and after captures matched byte for byte. With shadows enabled, four isolated pixels out of 921,600 differed, with a maximum channel difference of 29 out of 255. The masked gap, translucent crate and other transforms remained in place.

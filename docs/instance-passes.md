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

## Moving camera and automatic mesh detail

Run both settings with the same 192 props. Each run starts with a fresh renderer for each shadow setting. After warmup the camera moves back 0.16 units per frame from Z 10 to 29.04. The PNGs show the last frame.

```sh
KARDYN_LOD=0 cargo run --locked --release -p kardyn-cli --example instance_passes -- /tmp/full --move
KARDYN_LOD=1 cargo run --locked --release -p kardyn-cli --example instance_passes -- /tmp/reduced --move
```

Automatic detail is off by default. With `KARDYN_LOD=1`, the glTF loader prepares one extra level for rigid sections of at least 256 triangles. It targets half the triangles with a relative error limit of 0.008, locks open borders and discards reductions that save less than 10%. This adds load time and mesh storage. The original mesh and physics colliders stay intact.

Opaque world geometry switches down below 80 pixels in projected diameter and back up at 100 pixels. The estimate uses the nearest depth of the section's bounding sphere. Each entity and section keeps independent history. The camera and shadow passes use the same detail. View weapons, masked and blended materials, skinned and animated assets stay at full detail.

Median of three release runs per setting at 1280×720 with 4× MSAA. Triangles are the mean per timed frame for the camera's rigid instanced draws. The cached RGBA8 material maps used 1,572,840 logical bytes including mips in both settings, excluding sky and render targets.

| Automatic detail | Shadows | Camera triangles | Submit ms | Frame ms |
| --- | --- | ---: | ---: | ---: |
| Off | On | 499,807 | 0.467 | 6.793 |
| On | On | 268,147 | 0.533 | 6.156 |
| Off | Off | 499,807 | 0.362 | 4.765 |
| On | Off | 268,147 | 0.425 | 4.399 |

The extra CPU work increased submission time. Fewer triangles reduced total frame time on this path. The final shadowed captures differed by less than 0.05 levels per RGB channel on average across the full image.

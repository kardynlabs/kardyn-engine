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

## BC7 material maps

Supply external KTX2 files in the existing scene texture fields. Use BC7 sRGB for color and BC7 UNORM for data. The renderer rejects a mismatch.

```toml
texture = "assets/crate-color.ktx2"
normal_texture = "assets/crate-normal.ktx2"
metallic_roughness_texture = "assets/crate-orm.ktx2"
```

Export a single 2D image with authored mip levels and no supercompression. The renderer uploads BC7 directly when the adapter supports it and both base dimensions are multiples of four. Otherwise it decodes each mip to RGBA8 on the CPU. Both paths preserve the file's mip count. This support covers external material maps. Sky textures and embedded glTF images keep their existing loaders. Basis Universal, arrays and cubemaps are unsupported.

Run `cargo test --locked -p kardyn-render compressed::` to check mip order, edge blocks, color space and texture storage. The 8×8 test image with four levels takes 112 bytes in BC7 or 340 bytes in RGBA8. Each BC7 level uses at least one 16-byte block. These figures exclude driver allocation padding and CPU copies.

### East Dock texture benchmark

The benchmark extracts the six material sets from `case.glb` and rotates them across 192 crates. Each crate uses one set across all its sections. Both formats use the same external overrides, with 18 maps at 128×128 and eight mip levels each. This isolates the material format from embedded texture batching.

```sh
export KARDYN_BENCH_DIR="$(mktemp -d)"
uv run --with ispc_texcomp==1.0.1 --with pillow --with numpy python scripts/bench-textures.py "$KARDYN_BENCH_DIR"
cargo build --locked --release -p kardyn-cli --example instance_passes
for ext in png ktx2 ktx2 png png ktx2; do
    KARDYN_MSAA=4 KARDYN_LOD=0 KARDYN_BENCH_MAPS="$ext" target/release/examples/instance_passes "$KARDYN_BENCH_DIR/$ext" --move
done
```

Median of three runs per format at 1280×720, with the same warmup, camera path and readback as above. Omit `--move` for a closer fixed view.

| Format | Material bytes including mips | Frame ms with shadows | Frame ms without shadows |
| --- | ---: | ---: | ---: |
| PNG uploaded as RGBA8 | 1,572,840 | 7.356 | 5.095 |
| KTX2 uploaded as BC7 | 393,696 | 7.304 | 5.083 |

Native BC7 saved 75% of logical GPU texture storage. Timing differences were within run variation. On the shadowed frame, mean absolute RGB channel error on a 0 to 255 scale was 0.305 at the near position and 0.008 at the far position. The largest channel differences were 44 and 3 respectively. Compression is lossy, especially on fine detail up close.

## Projected decals and contact shadows

Both features default to off. Set `contact_shadows` in the scene's `[post_process]` table or use `world.setPostProcess` at runtime. Contact strength ranges from zero to one. An empty decal list clears the marks. A runtime update replaces the list, so keep the active marks in the script.

```ts
world.setPostProcess({
  contactShadows: 0.35,
  decals: [{
    position: [0, 0, -0.5],
    normal: [0, 1, 0],
    radius: 0.11,
    depth: 0.09,
    color: [0.01, 0.007, 0.004, 0.95],
  }],
});
```

Each mark projects a soft circle of linear RGBA color into the material before lighting. Radius and depth are in world units. Depth extends to either side of the center. Use a shallow depth to limit spill onto adjacent surfaces. Back-facing, steeply angled, blended and camera-space surfaces are excluded. Up to 16 marks can be active, applied in list order. Positions stay fixed in the world. East Dock uses the hit point and surface normal for impacts on static scenery.

Contact shadows trace up to 0.45 world units toward the directional light in screen space. Occluders outside the image or hidden from the camera cannot contribute. The stronger of contact occlusion and SSAO wins at each sample. The filter uses depth differences to avoid spreading shadows across silhouettes.

### East Dock replay comparison

```sh
KARDYN_MSAA=4 KARDYN_LOD=0 cargo run --release --locked -p kardyn-cli --example surface_effects -- /tmp/east-dock-effects
```

The benchmark renders the same replay snapshot twice at 1280×720 and alternates submission order. Sample every second tick, warm up for 20 pairs and time the next 120 pairs including GPU readback. Both paths use the original embedded textures and SSAO. The enabled path adds five fixed floor marks and contact strength 0.35. The median of three run medians was 10.426 ms disabled and 11.178 ms enabled.

| Capture pair | Rigid camera triangles | Cached material bytes |
| --- | ---: | ---: |
| 19-0.png and 19-1.png | 98,452 | 40,638,868 |
| 139-0.png and 139-1.png | 93,260 | 41,163,148 |

The suffix is 0 for disabled and 1 for enabled. Geometry and texture counts matched within each pair.

## Dense scenes

Run from the workspace root. The optional output directory receives a reference capture and an optimized capture of the same frame.

```sh
KARDYN_LOD=0 cargo run --locked --release -p kardyn-cli --example dense_scene -- /tmp/dense
```

The scene places 192 East Dock crates around two solid partitions. A moving camera looks across 64 point lights and spotlights. Both paths use the same build, assets, 1280×720 output, 4× MSAA and disabled shadows. Reference mode assigns all 64 lights to every cluster and disables box occlusion. Both paths retain frustum culling. Each renderer warms up for 10 frames, then the example times 60 frames per path, alternating which goes first. Times include GPU readback and exclude simulation and file writes.

Median of three runs on integrated AMD Radeon graphics under Linux. Geometry and light counts are means across the timed frames.

| Path | Median frame ms | p95 ms | Rigid camera triangles | Lights per cluster | Hidden sections |
| --- | ---: | ---: | ---: | ---: | ---: |
| Reference | 30.871 | 31.456 | 478,337 | 64.00 | 0 |
| Clustered lighting and box occlusion | 15.147 | 16.164 | 229,422 | 5.72 | 574.4 |

All 70 pairs of RGBA frames matched byte for byte in each run. The example fails if any channel differs by more than one level or if either work count fails to decrease. Frame times depend on the adapter and scene. This comparison isolates two features within v0.6.0. The older renderer could only shade eight local lights.

The 16 × 8 screen grid has eight logarithmic depth slices. Counts include empty space. A point light or spotlight can occupy many cells, and large overlapping lights reduce the benefit. Occlusion considers up to twelve opaque box faces per frame. Open scenes or levels built entirely from meshes may have no eligible occluders.

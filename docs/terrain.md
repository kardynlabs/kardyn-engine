# Native heightfield terrain

Use a static heightfield collider to draw a lit surface matching the physics grid. This complete scene uses a green valley, a bright ridge and exposed rock on steep slopes.

```toml
[scene]
name = "Ridge"
mode = "3d"

[[entities]]
name = "hills"
body = { body_type = "static" }
collider = { shape = "heightfield", rows = 3, cols = 3, heights = [0, 0, 0, 0, 3, 0, 0, 0, 0], scale = [2, 1, 2] }

[entities.render]
primitive = "heightfield"
roughness = 0.9
# texture = "textures/grass.png"

[entities.render.terrain]
tile_size = [2, 2]
heights = [
    { at = 0, color = [0.08, 0.35, 0.12] },
    { at = 3, color = [0.95, 0.95, 1] },
]
slopes = [
    { at = 20, color = [0.35, 0.3, 0.25], strength = 0 },
    { at = 50, color = [0.35, 0.3, 0.25] },
]
```

The grid is centered on the entity. Samples run across X, then along Z. Collider scale sets the X spacing, height multiplier and Z spacing. At load time, the static physics collider bakes the entity's initial `transform.scale` into the grid. Live scale updates from scripts (`setScale`), editor transform previews or parent transforms scale only the rendered terrain mesh and world-space terrain shading; they do not rebuild the physics collider until the scene reloads. Live position and rotation updates move and rotate the static body with the entity. Changing the terrain style leaves collision geometry unchanged.

- `tile_size` sets the world distances along X and Z per texture repeat. Both values must be finite and at least 0.0001. World projection keeps texture coordinates aligned across translated or rotated grids. It affects all material maps. Omit this field for one repeat per grid cell.
- `heights` uses vertex elevation along world Y, including the entity transform.
- `slopes` uses the angle of the smooth world-space surface normal from vertical. Flat ground is 0 degrees and a vertical wall is 90 degrees.

Include at least one setting. Each list accepts up to 16 bands in strictly increasing order of `at`. Use RGB and strength values from 0 to 1. Strength defaults to 1. The renderer interpolates RGB and strength between neighboring bands and holds the endpoint values outside the range. It blends height over the render color, then slope over that result. Alpha stays unchanged. The resulting vertex colors interpolate across triangles and tint the sampled texture before lighting.

Use enough grid samples to resolve sharp transitions. Adjacent grids need matching boundary elevations and slopes for seamless colors. World XZ projection stretches across nearly vertical surfaces. Omit the terrain table to keep the original surface color and UVs.

## Inspecting collisions

Use F2 in a window or `kardyn capture examples/sanctuary-3d/caldera.toml --ticks 60 --physics-debug --out grid.png`. Cyan lines follow the height samples in world space using the static collider's current position and rotation and its load-time `transform.scale`. If live `setScale`, editor preview or parent scaling changes the rendered scale, the overlay keeps showing the actual physics collider shape. Large grids use up to 40 spans per axis in the overlay. Physics and rendering still use the full-resolution grid.

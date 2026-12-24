import test from "node:test";
import assert from "node:assert/strict";
import { Player } from "../kardyn.js";

test("tilemaps use one-based frames, bottom-left origin and top-first rows", async () => {
  const draws = [];
  const ctx = new Proxy(
    {
      drawImage(image, ...args) {
        draws.push(args);
      },
    },
    { get: (obj, key) => obj[key] ?? (() => {}) },
  );
  const player = new Player(
    {
      scene: { mode: "2d", fixed_dt: 1 / 60, gravity: [0, 0, 0] },
      camera: {
        position: [0, 0, 10],
        target: [0, 0, 0],
        ortho_height: 2,
        follow: "hero",
        follow_offset: [1, 0, 0],
      },
      tilemaps: [
        {
          name: "island",
          width: 2,
          height: 2,
          origin: [-1, -1],
          tile_size: 1,
          tiles: [0, 3, 2, 0],
          solid_tiles: [],
          texture: "atlas.png",
          atlas_cols: 4,
          atlas_rows: 2,
        },
      ],
      entities: [
        {
          name: "hero",
          transform: { position: [-1, 0, 0], rotation_deg: [0, 0, 0], scale: [1, 1, 1] },
          render: { texture: "atlas.png", atlas: { cols: 4, rows: 2, index: 5 } },
        },
      ],
      scripts: [],
    },
    { width: 100, height: 100, getContext: () => ctx },
  );
  player.images.set("atlas.png", { width: 128, height: 64 });
  player.step();
  player.render();
  assert.deepEqual(draws.slice(0, 2), [
    [64, 0, 32, 32, 50, 0, 50, 50],
    [32, 0, 32, 32, 0, 50, 50, 50],
  ]);
  assert.deepEqual(draws[2].slice(0, 4), [32, 32, 32, 32]);
  player.world.setPosition("hero", 2, 3);
  player.step();
  assert.deepEqual(player.camera.target, [3, 3, 0]);
  assert.deepEqual(player.camera.position, [3, 3, 10]);
  draws.length = 0;
  player.render();
  assert.equal(draws.length, 1, "off-screen tiles should be culled");
});

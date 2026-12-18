import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { pathToFileURL } from "node:url";
import { Player } from "../kardyn.js";

const transform = (position) => ({
  position,
  rotation_deg: [0, 0, 0],
  scale: [1, 1, 1],
});
const entity = (name, position, shape, body_type = "static") => ({
  name,
  transform: transform(position),
  tags: [],
  body: { body_type, mass: 1, restitution: 0.4, fixed_rotation: false },
  collider: { ...shape, layer: 1, mask: 0xffffffff },
});
const scene = (entities = [], mode = "2d") => ({
  scene: {
    name: "test",
    mode,
    fixed_dt: 1 / 60,
    gravity: [0, -10, 0],
    seed: 42,
    scenes: [],
  },
  entities,
  scripts: [],
  audio: [],
  lights: [],
});
const fakeCanvas = () => ({
  width: 1280,
  height: 720,
  getContext: () =>
    new Proxy(
      {},
      {
        get: (_, key) =>
          key === "createLinearGradient"
            ? () => ({ addColorStop() {} })
            : () => {},
      },
    ),
});

test("seeded RNG, state copies and missing entity contracts", () => {
  const a = new Player(scene(), fakeCanvas()),
    b = new Player(scene(), fakeCanvas());
  assert.deepEqual(
    Array.from({ length: 100 }, () => a.rand()),
    Array.from({ length: 100 }, () => b.rand()),
  );
  assert.equal(a.world.getEntity("missing"), null);
  assert.equal(a.world.setPosition("missing", 1, 2), false);
  const value = { score: 3 };
  a.world.state.set("best", value);
  value.score = 9;
  assert.deepEqual(a.world.state.get("best"), { score: 3 });
  a.world.state.get("best").score = 10;
  assert.equal(a.world.state.get("best").score, 3);
});

test("circle-box corner rejection, sphere contact and collision masks", () => {
  const a = entity(
    "ball",
    [1.4, 1.4, 0],
    { shape: "circle", radius: 0.5 },
    "dynamic",
  );
  const b = entity("box", [0, 0, 0], { shape: "box", half_extents: [1, 1, 1] });
  const p = new Player(scene([a, b]), fakeCanvas());
  assert.equal(p.contact(p.entities.get("ball"), p.entities.get("box")), null);
  p.world.setPosition("ball", 1.2, 1.2, 0);
  assert.ok(p.contact(p.entities.get("ball"), p.entities.get("box")));
  const s = new Player(
    scene(
      [
        entity("a", [0, 0, 0], { shape: "sphere", radius: 1 }, "dynamic"),
        entity("b", [0, 0, 1.5], { shape: "sphere", radius: 1 }),
      ],
      "3d",
    ),
    fakeCanvas(),
  );
  assert.equal(s.contact(s.entities.get("a"), s.entities.get("b")).depth, 0.5);
  let collisions = 0;
  s.hooks = [
    {
      onCollision() {
        collisions++;
      },
    },
  ];
  s.entities.get("a").collider.mask = 0;
  s.step();
  assert.equal(collisions, 0);
});

test("gravity, bounce, angular response, sensors and input edges", () => {
  const ball = entity(
    "ball",
    [0, 2, 0],
    { shape: "sphere", radius: 0.4 },
    "dynamic",
  );
  const floor = entity("floor", [0, -1, 0], {
    shape: "box",
    half_extents: [10, 1, 10],
  });
  const p = new Player(scene([ball, floor], "3d"), fakeCanvas());
  let collisions = 0,
    pressed = 0;
  p.hooks = [
    {
      onCollision() {
        collisions++;
      },
      onFixedUpdate(w) {
        if (w.input.wasKeyPressed("Space")) pressed++;
      },
    },
  ];
  p.pressed.add("Space");
  p.world.setVelocity("ball", 2, -1, 0);
  for (let i = 0; i < 120; i++) p.step();
  assert.equal(pressed, 1);
  assert.ok(collisions > 0);
  assert.ok(p.world.getEntity("ball").position.y >= 0.399);
  assert.ok(Math.abs(p.world.getEntity("ball").angularVelocity.z) > 0);
  const sensor = new Player(
    scene([
      ball,
      { ...floor, collider: { ...floor.collider, is_sensor: true } },
    ]),
    fakeCanvas(),
  );
  let sensed = false;
  sensor.hooks = [
    {
      onCollision(w, e) {
        sensed ||= e.isSensor;
      },
    },
  ];
  for (let i = 0; i < 120; i++) sensor.step();
  assert.ok(sensed);
  assert.ok(sensor.world.getEntity("ball").position.y < 0);
});

// Optional exported directories exercise the real gameplay hooks and asset loaders.
const nativeFetch = globalThis.fetch;
globalThis.fetch = async (url) =>
  String(url).startsWith("file:")
    ? new Response(await readFile(new URL(url)))
    : nativeFetch(url);
globalThis.Image = class {
  width = 64;
  height = 64;
  set src(value) {
    this.url = value;
    queueMicrotask(() => this.onload());
  }
};
for (const dir of JSON.parse(process.env.KARDYN_WEB_EXPORTS || "[]"))
  test(`playable export: ${dir}`, async () => {
    const base = pathToFileURL(`${dir}/`),
      desc = JSON.parse(await readFile(new URL("scene.json", base), "utf8"));
    const p = new Player(desc, fakeCanvas(), base);
    await p.load();
    assert.ok(p.hooks.length > 0);
    p.render();
    if (!p.world.getEntity("bird")) {
      for (let i = 0; i < 240; i++) p.step();
      p.render();
      const actor = p.world.getEntity("player") || p.world.getEntity("crate");
      assert.ok(
        actor && actor.position.y > -2,
        "scaffold actor stays above floor",
      );
      return;
    }
    let scored = false,
      ended = false;
    const logs = [];
    p.world.log = (m) => logs.push(m);
    p.pressed.add("Space");
    p.step();
    for (let i = 0; i < 1600; i++) {
      const bird = p.world.getEntity("bird");
      // Stay near the first gap for a successful crossing, then stop flapping.
      if (i < 250 && bird.position.y < 0.3 && bird.linearVelocity.y < 0)
        p.pressed.add("Space");
      p.step();
      if (i % 300 === 0) p.render();
      scored ||= logs.some((m) => m.startsWith("scored="));
      ended ||= logs.some((m) => m.startsWith("game_over"));
    }
    assert.ok(scored, "flight must score");
    assert.ok(ended, "collision must end flight");
    p.hooks.forEach((h) => h.onInit?.(p.world));
    p.pressed.add("MouseLeft");
    p.step();
    assert.ok(
      p.world.getEntity("bird").linearVelocity.y > 0,
      "click restarts flight",
    );
  });

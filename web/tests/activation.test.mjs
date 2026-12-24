import test from "node:test";
import assert from "node:assert/strict";
import { Player } from "../kardyn.js";

const base = new URL("https://example.org/arena/");
const settings = "kardyn.settings:/arena/";
const slot = "kardyn.saves:/arena/:auto";
const descriptor = () => ({
  scene: { name: "start", mode: "2d", fixed_dt: 1 / 60, scenes: ["next.toml"] },
  entities: [],
  scripts: [],
  audio: [],
});
function fixture(t) {
  const old = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  t.after(() => {
    if (old) Object.defineProperty(globalThis, "localStorage", old);
    else delete globalThis.localStorage;
  });
  const files = new Map([[settings, JSON.stringify({ locale: "en" })]]);
  const storage = {
    getItem: (key) => files.get(key) ?? null,
    setItem: (key, value) => files.set(key, value),
    removeItem: (key) => files.delete(key),
  };
  Object.defineProperty(globalThis, "localStorage", { configurable: true, value: storage });
  return { files, storage, make: () => new Player(descriptor(), {}, base) };
}

test("failed destination hooks cannot overwrite progress or preferences", async (t) => {
  const { files, make } = fixture(t);
  const source = make();
  source.world.state.set("level", 1);
  assert.ok(source.world.saveSlot("auto"));
  const original = new Map(files);
  const scene = descriptor();
  scene.scripts.push({
    path:
      "data:text/javascript," +
      encodeURIComponent(`
    export function onInit(w) {
      w.state.set("level", 2);
      w.assert(w.saveSlot("auto"), "stage slot");
      w.assert(w.settings.set("locale", "es"), "stage preferences");
      throw Error("destination failed");
    }
  `),
  });
  t.mock.method(globalThis, "fetch", async () => Response.json(scene));
  assert.ok(source.world.loadScene("next.toml"));
  await assert.rejects(source.transition(source.nextScene), /destination failed/);
  assert.deepEqual(files, original);
  assert.equal(source.world.state.get("level"), 1);
  assert.equal(source.world.settings.get("locale"), "en");
});
test("init hooks see each other's pending writes and only final values are committed", async (t) => {
  const { files, make } = fixture(t);
  const player = make();
  player.hooks.push(
    {
      onInit(w) {
        w.state.set("score", 5);
        assert.ok(w.saveSlot("auto"));
        assert.ok(w.settings.set("locale", "es"));
      },
    },
    {
      onInit(w) {
        w.state.clear();
        assert.equal(w.loadSlotStatus("auto"), "loaded");
        assert.equal(w.state.get("score"), 5);
        assert.equal(w.settings.get("locale"), "es");
        assert.equal(files.has(slot), false);
        assert.equal(JSON.parse(files.get(settings)).locale, "en");
        w.state.set("score", 9);
        assert.ok(w.saveSlot("auto"));
      },
    },
  );
  await player.load();
  const restored = make();
  assert.ok(restored.world.loadSlot("auto"));
  assert.equal(restored.world.state.get("score"), 9);
  assert.equal(restored.world.settings.get("locale"), "es");
});
test("quota failure restores old values and removes new slots", async (t) => {
  const { files, storage, make } = fixture(t);
  const original = new Map(files);
  const player = make();
  storage.setItem = (key, value) => {
    if (key.endsWith(":full")) throw Error("quota exceeded");
    files.set(key, value);
  };
  player.hooks.push({
    onInit(w) {
      assert.ok(w.settings.set("locale", "es"));
      assert.ok(w.saveSlot("auto"));
      assert.ok(w.saveSlot("full"));
    },
  });
  await assert.rejects(player.load(), /quota exceeded/);
  assert.deepEqual(files, original);
});
test("invalid preferences are preserved for recovery", (t) => {
  const { files, make } = fixture(t);
  for (const raw of [
    "",
    "{",
    "null",
    "[]",
    '{"level":2}',
    JSON.stringify({ key: "x".repeat(4097) }),
  ]) {
    files.set(settings, raw);
    assert.equal(make().world.settings.set("key", "replacement"), false);
    assert.equal(files.get(settings), raw);
  }
});
test("invalid fixed steps are rejected before scheduling a frame", () => {
  for (const fixed_dt of [0, -1, NaN, Infinity, 1]) {
    const scene = descriptor();
    scene.scene.fixed_dt = fixed_dt;
    assert.throws(() => new Player(scene, {}, base), /fixed_dt/);
  }
});
test("keys released during load do not stay held in the next scene", async (t) => {
  const { make } = fixture(t);
  const player = make();
  player.down.add("KeyD");
  player.world.isTest = true;
  player.world.hasReplay = true;
  const scene = descriptor();
  scene.audio = [{ name: "clip", path: "sound.wav" }];
  t.mock.method(globalThis, "fetch", async (url) => {
    if (url.pathname.endsWith(".json")) return Response.json(scene);
    player.down.clear();
    return new Response(new Uint8Array());
  });
  assert.ok(player.world.loadScene("next.toml"));
  const next = await player.transition(player.nextScene);
  assert.equal(next.world.input.isKeyDown("KeyD"), false);
  assert.ok(next.world.isTest && next.world.hasReplay);
});

test("the frame clock bounds catch-up, carries fractions and stops at a scene change", () => {
  const scene = descriptor();
  scene.scene.fixed_dt = 1 / 128;
  const player = new Player(scene, {}, base);
  for (const dt of [NaN, Infinity, 0, -1]) assert.equal(player.advanceFrame(dt), 0);
  assert.equal(player.advanceFrame(player.dt / 2), 0);
  assert.equal(player.advanceFrame(45), 8);
  assert.equal(player.advanceFrame(player.dt / 2), 1);
  assert.equal(player.tick, 9);
  player.hooks.push({
    onFixedUpdate(w) {
      w.loadScene("next.toml");
    },
  });
  assert.equal(player.advanceFrame(5), 1);
  assert.equal(player.advanceFrame(5), 0);
  assert.equal(player.tick, 10);
  assert.equal(player.accumulator, 0);
});

test("equal elapsed time at 30, 60 and 120 Hz produces identical simulation ticks", () => {
  for (const fps of [30, 60, 120]) {
    const player = new Player(descriptor(), {}, base);
    for (let i = 0; i < fps * 10; i++) player.advanceFrame(1 / fps);
    assert.equal(player.tick, 600);
  }
});

// Recorded from native onInit calls to WorldApi.rand via kardyn inspect.
const seed42 = [
  0.08386296033859253, 0.37898021936416626, 0.6800433993339539, 0.9246929287910461,
  0.9918038845062256, 0.7697394490242004, 0.7192585468292236, 0.8500084280967712,
];
test("browser draws match native float samples including seeds above 2^53", () => {
  for (const [seed, expected] of [
    ["42", seed42],
    [
      "9007199254740993",
      [0.6330335736274719, 0.6396975517272949, 0.20592284202575684, 0.3837605118751526],
    ],
    ["0", [0.6012629866600037, 0.747774064540863, 0.10301995277404785, 0.41658902168273926]],
  ]) {
    const scene = descriptor();
    scene.scene.seed = Number(seed);
    scene.seed_u64 = seed;
    const player = new Player(scene, {}, base);
    assert.deepEqual(
      expected.map(() => player.world.rand()),
      expected,
    );
  }
});
test("scene changes seed the destination with the carried tick and wrap at 64 bits", () => {
  const previous = new Player(descriptor(), {}, base);
  previous.step();
  previous.world.rand();
  const scene = descriptor();
  scene.scene.seed = 41;
  assert.equal(new Player(scene, {}, base, previous).world.rand(), seed42[0]);
  scene.seed_u64 = "18446744073709551615";
  assert.equal(new Player(scene, {}, base, previous).world.rand(), 0.6012629866600037);
});
test("particle bursts and camera shake consume the native number of draws", () => {
  for (const mode of ["2d", "3d"]) {
    const scene = descriptor();
    Object.assign(scene.scene, { mode, seed: 42, gravity: [0, 0, 0] });
    const p = new Player(scene, {}, base);
    assert.equal(p.world.spawnParticles({ count: 1 }), true);
    const count = mode === "2d" ? 4 : 5;
    assert.equal(p.particles[0].life, 0.6 * (0.75 + seed42[count - 1] * 0.5));
    if (mode === "2d") assert.equal(p.particles[0].v[2], 0);
    assert.equal(p.world.rand(), seed42[count]);
    const shaking = new Player(scene, {}, base);
    shaking.world.shakeCamera(1, 2 / 60);
    shaking.step();
    assert.notDeepEqual(shaking.renderCamera, shaking.camera);
    assert.equal(shaking.world.rand(), seed42[mode === "2d" ? 2 : 3]);
    shaking.step();
    assert.equal(shaking.renderCamera, shaking.camera);
  }
});

test("invalid particle inputs never consume draws or evict existing particles", () => {
  const scene = descriptor();
  scene.scene.seed = 42;
  const p = new Player(scene, {}, base);
  for (const bad of [
    { count: Infinity },
    { count: -1 },
    { velocity: [0, 0, NaN] },
    { size: 0 },
    { color: [1, 2] },
    { lifetime: -1 },
    { tailOffset: [1, 2, Infinity] },
    { gravityScale: NaN },
  ]) {
    assert.equal(p.world.spawnParticles(bad), false);
  }
  assert.equal(p.world.rand(), seed42[0]);
  for (let i = 0; i < 8; i++) assert.ok(p.world.spawnParticles({ count: 500 }));
  assert.equal(p.particles.length, 1024);
  const first = p.particles[0];
  assert.equal(p.world.spawnParticles({ spread: -1 }), false);
  assert.equal(p.particles[0], first);
  assert.ok(p.world.spawnParticles({ count: 1 }));
  assert.equal(p.particles.length, 1024);
  assert.notEqual(p.particles[0], first);
});

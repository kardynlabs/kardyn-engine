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

test("WorldApi target annotations match browser player members", async () => {
  const { world } = new Player(scene([], "3d"), fakeCanvas());
  const sdk = await readFile(new URL("../../sdk/kardyn.d.ts", import.meta.url), "utf8");
  const api = sdk.split("export interface WorldApi {")[1].split("\n}")[0];
  // WorldApi members default to both targets. Only match top-level declarations.
  const absent = [];
  let desktopOnly = false;
  let checked = 0;
  for (const line of api.split("\n")) {
    if (/^ +\* @target desktop$/.test(line)) desktopOnly = true;
    const member = line.match(/^  (?:readonly )?(\w+)\??([(:])/);
    if (!member) continue;
    const [, key, kind] = member;
    if (desktopOnly) absent.push(key);
    const available = kind === "(" ? typeof world[key] === "function" : key in world;
    assert.equal(available, !desktopOnly, key);
    checked++;
    desktopOnly = false;
  }
  assert.ok(checked >= 96, "unexpectedly few top-level WorldApi declarations");
  assert.deepEqual(absent.sort(), ["setCameraFov", "setEmitter", "setPostProcess", "setTrail"]);
});

test("guarded desktop FOV and rounded panels keep browser camera and square HUD", () => {
  const source = scene([], "3d");
  source.scene.background = [0, 0, 0, 1];
  source.camera = { position: [0, 0, 5], target: [0, 0, 0], fov_deg: 61 };
  const canvas = fakeCanvas();
  const rectangles = [];
  canvas.getContext = () => ({
    clearRect() {},
    fillRect(...coords) {
      if (coords[0] !== 0) rectangles.push(["fill", ...coords]);
    },
    strokeRect(...coords) {
      rectangles.push(["stroke", ...coords, this.lineWidth]);
    },
  });
  const player = new Player(source, canvas);
  const { world } = player;
  world.setCameraFov?.(42);
  if (typeof world.setCameraFov === "function") world.setCameraFov(55);
  assert.equal(player.renderCamera.fov_deg, 61);
  world.ui.panel(0.25, 0.25, 0.5, 0.5, [0, 0, 0, 1], [1, 1, 1, 1], 3, 0.5);
  player.render();
  assert.deepEqual(rectangles, [
    ["fill", 320, 180, 640, 360],
    ["stroke", 320, 180, 640, 360, 3],
  ]);
});

test("portrait framing keeps the horizontal view at the design aspect", () => {
  const canvas = fakeCanvas();
  let pixel;
  canvas.getContext = () => ({
    clearRect() {},
    fillRect() {},
    beginPath() {},
    arc(x) {
      pixel = x;
    },
    fill() {},
  });
  const source = scene([], "3d");
  source.scene.background = [0, 0, 0, 1];
  source.camera = {
    position: [0, 0, 5],
    target: [0, 0, 0],
    fov_deg: 50,
    fit_aspect: 1.5,
  };
  const player = new Player(source, canvas);
  player.particles.push({
    p: [2, 0, 0],
    size: 0.1,
    color: [1, 1, 1, 1],
    life: 1,
    total: 1,
  });
  const project = (width, height) => {
    Object.assign(canvas, { width, height });
    player.render();
    return pixel / width;
  };
  const reference = project(900, 600);
  assert.ok(reference > 0.5 && reference < 1);
  assert.ok(Math.abs(project(360, 800) - reference) < 1e-6);
  assert.ok(project(1200, 600) < reference);
  delete player.camera.fit_aspect;
  assert.ok(project(360, 800) > 1);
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

test("flat contacts dissipate spin without converting repeated sliding into torque", () => {
  function slide(hz, friction, spin) {
    const box = entity(
      "case",
      [0, 0.5, 0],
      {
        shape: "box",
        half_extents: [0.5, 0.5, 0.5],
      },
      "dynamic",
    );
    box.body.friction = friction;
    const floor = entity("floor", [0, -1, 0], {
      shape: "box",
      half_extents: [20, 1, 20],
    });
    const desc = scene([box, floor], "3d");
    desc.scene.fixed_dt = 1 / hz;
    const p = new Player(desc, fakeCanvas());
    p.world.setVelocity("case", 4, 0, 0);
    p.world.setAngularVelocity("case", 0, 0, spin);
    for (let i = 0; i < hz * 2; i++) {
      p.step();
      assert.ok(Math.abs(p.world.getEntity("case").angularVelocity.z) <= spin);
    }
    return p.world.getEntity("case");
  }
  for (const hz of [30, 60, 120]) {
    const box = slide(hz, 0.65, 2);
    assert.ok(box.position.x > 0.5);
    assert.ok(Math.abs(box.angularVelocity.z) < 0.001);
    assert.equal(slide(hz, 0.65, 0).angularVelocity.z, 0);
  }
  const free = slide(60, 0, 2);
  assert.equal(free.angularVelocity.z, 2);
  assert.equal(free.linearVelocity.x, 4);
});

test("FPS character sweep, raycast with ignore, spawn/despawn and look axes", () => {
  const player = entity(
    "player",
    [0, 0.86, 5],
    { shape: "capsule", radius: 0.29, half_height: 0.54 },
    "kinematic",
  );
  const floor = entity("slab", [0, -0.15, 0], {
    shape: "box",
    half_extents: [10, 0.15, 10],
  });
  const target = entity(
    "unit0",
    [0, 0.94, 0],
    { shape: "box", half_extents: [0.43, 0.94, 0.25] },
    "dynamic",
  );
  const partTemplate = {
    name: "part-core",
    transform: transform([0, 0, 0]),
    tags: [],
    render: { primitive: "mesh", mesh: "core.glb", hidden: true },
  };
  const p = new Player(
    scene([player, floor, target, partTemplate], "3d"),
    fakeCanvas(),
  );
  p.look = { x: 0.12, y: -0.04 };
  assert.equal(p.world.input.axis("lookX"), 0.12);
  assert.equal(p.world.input.axis("lookY"), -0.04);
  assert.equal(p.world.moveThirdPerson("player", {}), null);
  assert.deepEqual(p.world.orbitCamera("player", {}), {
    yaw: 0,
    pitch: 0.25,
    locked: false,
  });
  assert.equal(
    p.world.interactionTarget("player", { range: 2, tag: "missing" }),
    null,
  );
  assert.equal(
    p.world.startMelee("missing", { damage: 1, hitbox: { range: 2 } }),
    false,
  );
  assert.equal(p.world.combatState("missing"), null);
  assert.equal(p.world.configureNpc("guard", { speed: 2, radius: 0.3 }), false);
  assert.equal(p.world.npcState("guard"), null);
  assert.equal(p.world.isPaused(), false);
  assert.equal(p.world.preloadScene("next.toml"), false);
  assert.equal(p.world.setPersistent("player", true), true);
  assert.equal(
    p.world.impacts.watch("player", { minSpeed: 1, recoveryTicks: 3 }),
    true,
  );
  assert.equal(p.world.impacts.get("player"), null);
  assert.equal(p.world.impacts.stop("player"), true);
  assert.equal(p.world.components.set("player", "coins", 3), true);
  assert.equal(p.world.components.get("player", "coins"), 3);
  assert.deepEqual(p.world.components.query("coins"), ["player"]);
  assert.equal(p.world.events.emit("test"), true);
  assert.deepEqual(p.world.events.read(), []);
  assert.equal(p.world.stopNpc("guard"), false);
  assert.equal(p.world.setHealth("player", 10), true);
  assert.equal(p.world.damage("player", 1), 1);
  assert.equal(p.world.combatState("player").health, 9);
  assert.equal(p.world.animationState("player"), null);
  assert.equal(p.world.setAnimationMotion("player", null), false);
  assert.deepEqual(p.world.animationEvents("player"), []);
  assert.equal(p.world.rootMotion("player"), null);
  assert.equal(p.world.setAnimationParameter("player", "speed", 3), false);
  assert.equal(p.world.setIK("player", []), false);
  const m = p.world.moveCharacter("player", 0, -0.2, -1, {
    capsuleHalfHeight: 0.27,
    stepHeight: 0.21,
    skinWidth: 0.015,
  });
  assert.ok(m && m.grounded && m.capsuleHalfHeight < 0.4);
  const hit = p.world.raycast(0, 1.2, 5, 0, 0, -1, 20, "player");
  assert.ok(
    hit && hit.entity === "unit0" && hit.distance > 4 && hit.distance < 5,
  );
  assert.equal(p.world.despawnEntity("unit0"), true);
  assert.equal(p.world.getEntity("unit0"), null);
  assert.equal(
    p.world.spawnEntity({
      name: "unit0-core",
      tags: ["wreckage"],
      meshSource: "part-core",
      bodyType: "dynamic",
      mass: 8,
      position: [0, 1, 0],
      shape: "box",
      halfExtents: [0.25, 0.3, 0.2],
    }),
    true,
  );
  assert.equal(p.world.findByTag("wreckage").length, 1);
  assert.equal(p.entities.get("unit0-core").render.hidden, false);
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
    if (p.world.getEntity("player") && p.world.getEntity("unit0")) {
      // Fire one off-center shot at each prop in a fresh copy of the real game.
      for (const name of ["case0", "drum0"]) {
        const game = new Player(desc, fakeCanvas(), base);
        await game.load(name);
        for (let i = 0; i < 30; i++) game.step();
        const prop = game.entities.get(name);
        const [x, y, z] = prop.transform.position;
        const [cx, cy, cz] = game.camera.position;
        game.look = {
          x: Math.atan2(x - cx, cz - z),
          y: Math.atan2(cy - y - 0.15, Math.hypot(x - cx, cz - z)) - 0.035,
        };
        const fire = game.world.fireRound;
        let impact;
        game.world.fireRound = (spec) => {
          const hits = fire(spec);
          impact = hits.find((hit) => hit.entity === name);
          return hits;
        };
        game.down.add("MouseLeft");
        game.step();
        game.down.clear();
        const spin = Math.hypot(...prop.w);
        const speed = Math.hypot(prop.v[0], prop.v[2]);
        const firstStep = Math.hypot(
          prop.transform.position[0] - x,
          prop.transform.position[2] - z,
        );
        assert.ok(impact && impact.impulse > 0, "shot must transfer momentum");
        assert.ok(impact.exit && impact.energyOut > 0 && impact.impulse < 41);
        assert.ok(
          spin > 0.1 && Math.hypot(...prop.v) > 1,
          name + " must react",
        );
        for (let i = 0; i < 180; i++) {
          game.step();
          assert.ok(
            Math.hypot(...prop.w) <= spin,
            name + " gained spin on contact",
          );
        }
        const [endX, , endZ] = prop.transform.position;
        const distance = Math.hypot(endX - x, endZ - z);
        if (name === "case0") {
          // A through-shot leaves energy in the round. Use the horizontal
          // stopping distance v²/(2µg), allowing two steps for integration.
          const floor = game.entities.get("slab");
          const friction = Math.sqrt(prop.body.friction * floor.body.friction);
          const expected =
            firstStep +
            speed ** 2 / (2 * friction * Math.abs(desc.scene.gravity[1]));
          assert.ok(
            Math.abs(distance - expected) <= 2 * speed * game.dt,
            `penetrated case slid ${distance}, expected ${expected}`,
          );
        } else {
          assert.ok(distance > 1, name + " must slide");
        }
        assert.ok(Math.hypot(...prop.w) < 0.01, name + " must settle");
        const [pitch, , roll] = prop.transform.rotation_deg;
        assert.ok(Math.hypot(pitch, roll) < 0.1, name + " must rest flat");
      }
      // Shots that miss a moving prop can hit the slab. The web player has
      // no native decal pass, but the impact must not stop the game.
      const floorGame = new Player(desc, fakeCanvas(), base);
      await floorGame.load("floor");
      const floorShot = floorGame.world.fireRound;
      let slabHits = 0;
      floorGame.world.fireRound = (spec) => {
        const impacts = floorShot(spec);
        if (impacts.some((hit) => hit.entity === "slab")) slabHits++;
        return impacts;
      };
      floorGame.look.y = 1;
      floorGame.down.add("MouseLeft");
      for (let i = 0; i < 20; i++) floorGame.step();
      assert.ok(slabHits >= 2, "must keep firing after a floor impact");
      // Track a moving drum for a full magazine. Repeated bonus lift used
      // to throw it over the six-unit gate and out of the level.
      const burst = new Player(desc, fakeCanvas(), base);
      await burst.load("burst");
      for (let i = 0; i < 30; i++) burst.step();
      const drum = burst.entities.get("drum0");
      const shot = burst.world.fireRound;
      let hits = 0;
      burst.world.fireRound = (spec) => {
        const impacts = shot(spec);
        if (impacts.some((hit) => hit.entity === "drum0" && hit.impulse > 0))
          hits++;
        return impacts;
      };
      for (let frame = 0; frame < 420; frame++) {
        if (frame < 120 && frame % 10 === 0) {
          const [x, y, z] = drum.transform.position;
          const [cx, cy, cz] = burst.camera.position;
          const [dx, dy, dz] = burst.camera.target.map(
            (v, i) => v - burst.camera.position[i],
          );
          burst.look = {
            x: Math.atan2(x - cx, cz - z) - Math.atan2(dx, -dz),
            y:
              Math.atan2(cy - y - 0.1, Math.hypot(x - cx, cz - z)) +
              Math.atan2(dy, Math.hypot(dx, dz)),
          };
          burst.down.add("MouseLeft");
        }
        burst.step();
        burst.down.clear();
      }
      assert.ok(hits >= 3, "must hit a moving drum repeatedly");
      assert.ok(Math.abs(drum.transform.position[1] - 0.52) < 0.01);
      assert.ok(Math.hypot(...drum.w) < 0.01, "drum must settle after burst");
      // Exercise East Dock 07 FPS: move, fire while grounded at unit0, crouch, jump, reload, and render.
      const startZ = p.world.getEntity("player").position.z;
      p.down.add("KeyW");
      for (let i = 0; i < 30; i++) p.step();
      p.down.delete("KeyW");
      assert.ok(
        p.world.getEntity("player").position.z < startZ - 0.5,
        "FPS player must move forward",
      );
      p.down.add("MouseLeft");
      for (let i = 0; i < 30; i++) p.step();
      p.down.delete("MouseLeft");
      assert.equal(
        p.world.findByTag("wreckage").length,
        6,
        "FPS live fire must break apart unit0 into 6 wreckage parts",
      );
      p.down.add("KeyC");
      for (let i = 0; i < 5; i++) p.step();
      p.down.delete("KeyC");
      p.pressed.add("Space");
      p.step();
      p.pressed.add("KeyR");
      for (let i = 0; i < 90; i++) p.step();
      p.render();
      assert.ok(p.hud.length > 0, "FPS HUD must render");
      return;
    }
    if (desc.scene?.name === "signal-drift") {
      // Exercise Signal Drift: transition from title into the arena, steer, and render HUD.
      let active = p;
      active.down.add("Enter");
      active.pressed.add("Enter");
      active.step();
      active.down.delete("Enter");
      for (let i = 0; i < 12 && !active.nextScene; i++) active.step();
      assert.ok(active.nextScene, "Signal Drift title must request arena transition");
      const next = await active.transition(active.nextScene, "signal-drift-arena");
      active.dispose();
      active = next;
      assert.equal(active.scene.scene.name, "signal-drift-arena");
      assert.ok(active.world.getEntity("player"), "Signal Drift arena must spawn player");
      const startX = active.world.getEntity("player").position.x;
      active.down.add("KeyD");
      for (let i = 0; i < 20; i++) active.step();
      active.down.delete("KeyD");
      assert.ok(
        active.world.getEntity("player").position.x > startX + 0.5,
        "Signal Drift player must move right",
      );
      active.render();
      assert.ok(active.hud.length > 0, "Signal Drift HUD must render");
      active.dispose();
      return;
    }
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

test("actions keep a single press across a keyboard and mouse handoff", () => {
  const p = new Player(scene(), fakeCanvas());
  const input = p.world.input;
  assert.ok(input.bindAction("fire", ["Space", "MouseLeft"]));
  assert.equal(input.bindAction("fire", [""]), false);
  p.down.add("Space");
  assert.ok(input.wasActionPressed("fire"));
  p.step();
  p.down.delete("Space");
  p.down.add("MouseLeft");
  assert.ok(input.isActionDown("fire"));
  assert.equal(input.wasActionPressed("fire"), false);
  assert.equal(input.wasActionReleased("fire"), false);
  p.step();
  p.down.clear();
  assert.ok(input.wasActionReleased("fire"));
  assert.ok(input.bindAction("fire", []));
  p.down.add("Space");
  assert.equal(input.isActionDown("fire"), false);
});

test("settings survive a restart and keep the last value on storage failure", (t) => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  t.after(() => {
    if (original) Object.defineProperty(globalThis, "localStorage", original);
    else delete globalThis.localStorage;
  });
  const files = new Map();
  const storage = {
    getItem: (k) => files.get(k),
    setItem: (k, v) => files.set(k, v),
  };
  Object.defineProperty(globalThis, "localStorage", {
    value: storage,
    configurable: true,
  });
  const prefs = () => new Player(scene(), fakeCanvas()).world.settings;
  assert.equal(prefs().get("jump"), null);
  assert.ok(prefs().set("jump", "KeyJ"));
  assert.equal(prefs().set("jump", "é".repeat(2049)), false);
  const linked = scene();
  linked.scene.name = "level2";
  const next = new Player(linked, fakeCanvas()).world.settings;
  const other = new Player(
    linked,
    fakeCanvas(),
    new URL("https://example.org/another-game/"),
  );
  assert.equal(other.world.settings.get("jump"), null);
  assert.equal(next.get("jump"), "KeyJ");
  storage.setItem = () => {
    throw new Error("full");
  };
  assert.equal(next.set("jump", "KeyK"), false);
  assert.equal(next.get("jump"), "KeyJ");
});

test("music ramps from the current gain and spatial sounds use the inner radius", async () => {
  const p = new Player(scene(), fakeCanvas());
  const calls = [],
    gains = [],
    pans = [];
  p.clips.set("song", { buffer: {}, gain: 1 });
  p.audio = {
    currentTime: 2,
    createGain() {
      const gain = {
        setValueAtTime: (v, t) => calls.push(["set", v, t]),
        linearRampToValueAtTime: (v, t) => calls.push(["ramp", v, t]),
        cancelScheduledValues: (t) => calls.push(["cancel", t]),
      };
      gains.push(gain);
      return { gain, connect() {} };
    },
    createStereoPanner() {
      const pan = {};
      pans.push(pan);
      return { pan, connect() {} };
    },
    createBufferSource: () => ({
      playbackRate: {},
      connect() {},
      start() {},
      stop: (t) => calls.push(["stop", t]),
    }),
  };
  p.world.playMusic("song", 1, true, 1, 2);
  await Promise.resolve();
  p.audio.currentTime = 3;
  p.world.stopMusic(0.5);
  assert.deepEqual(calls, [
    ["set", 0, 2],
    ["ramp", 1, 4],
    ["cancel", 3],
    ["set", 0.5, 3],
    ["ramp", 0, 3.5],
    ["stop", 3.5],
  ]);
  p.world.playMusic("song");
  p.world.stopMusic();
  await Promise.resolve();
  assert.equal(p.music, null);
  assert.deepEqual(calls.at(-1), ["stop", undefined]);
  p.world.playSoundAt("song", [2, 4, 10], 1, 1, 10, 2);
  p.world.playSoundAt("song", [-6, 4, 10], 1, 1, 10, 2);
  await Promise.resolve();
  assert.deepEqual(
    gains.slice(1).map((g) => g.value),
    [1, 0.25],
  );
  assert.deepEqual(
    pans.map((p) => p.value),
    [1, -1],
  );
});

test("post-step feedback sees collisions on the current tick", () => {
  const player = new Player(
    scene([
      entity("a", [0, 0, 0], { shape: "sphere", radius: 1 }, "dynamic"),
      entity("b", [0, 1, 0], { shape: "sphere", radius: 1 }),
    ]),
    fakeCanvas(),
  );
  const events = [];
  player.hooks = [
    {
      onFixedUpdate() {
        events.push("input");
      },
      onCollision() {
        events.push("collision");
      },
      onAfterFixedUpdate(world, dt) {
        assert.equal(world.tick, 1);
        assert.equal(dt, player.dt);
        events.push("feedback");
      },
    },
  ];
  player.step();
  assert.deepEqual(events, ["input", "collision", "feedback"]);
});

test("gameplay APIs share one world across fixed updates and keep saves isolated", () => {
  const p = new Player(
    scene([entity("player", [0, 0, 0], { shape: "circle", radius: 1 })]),
    fakeCanvas(),
    new URL("https://example.invalid/game/"),
  );
  const w = p.world;
  const bag = w.inventory;
  assert.ok(bag.configure("player", { capacity: 1, items: { kit: {} } }));
  assert.ok(bag.add("player", "kit"));
  assert.equal(bag.add("player", "kit"), false);
  assert.equal(bag.count("player", "kit"), 1);
  assert.equal(bag.equipped("player", "hand"), null);
  assert.equal(bag.modifier("player", "damage"), 0);
  w.state.set("level", 3);
  assert.ok(w.saveSlot("kit"));
  assert.ok(bag.remove("player", "kit"));
  w.state.set("level", 9);
  assert.ok(w.loadSlot("kit"));
  assert.equal(w.state.get("level"), 3);
  assert.equal(bag.count("player", "kit"), 1);
  assert.ok(w.pools.create("bolts", { capacity: 4 }));
  const bolt = w.pools.acquire("bolts");
  assert.ok(bolt && w.getEntity(bolt));
  assert.ok(w.components.set(bolt, "owner", "player"));
  assert.equal(w.pools.releaseAll("bolts"), 1);
  assert.equal(w.getEntity(bolt), null);
  assert.deepEqual(w.components.query("owner"), []);
  assert.ok(
    w.abilities.define("player", "bolt", { cooldownTicks: 2, damage: 1 }),
  );
  assert.ok(w.abilities.apply("player", { id: "ward", durationTicks: 2 }));
  assert.equal(w.abilities.modifier("player", "meleeArmor"), 0);
  assert.ok(w.events.emit("spawn", 42));
  p.step();
  assert.deepEqual(w.events.read("spawn"), [
    { topic: "spawn", payload: 42, tick: 0 },
  ]);
  assert.ok(w.abilities.status("player", "ward"));
  p.step();
  assert.equal(w.abilities.status("player", "ward"), null);
  assert.deepEqual(w.events.read(), []);
});

test("declared transitions reuse descriptor fetch and isolate persistent state", async (t) => {
  const source = scene([entity("probe", [1, 2, 3], { shape: "box" })]);
  source.scene.scenes = ["hangar/next.toml"];
  const p = new Player(source, fakeCanvas());
  const destination = scene();
  destination.asset_base = "assets/hangar/";
  const request = t.mock.method(globalThis, "fetch", async (url) => {
    assert.equal(url.href, new URL("hangar/next.json", p.assetBase).href);
    return Response.json(destination);
  });
  const w = p.world;
  p.tick = 42;
  p.down.add("KeyW");
  w.state.set("level", { count: 2 });
  assert.ok(
    w.inventory.configure("ship", {
      capacity: 3,
      items: { cell: { maxStack: 5 } },
    }),
  );
  assert.ok(w.inventory.add("ship", "cell", 2));
  w.setHealth("probe", 73);
  w.setVelocity("probe", 1, 2, 3);
  w.components.set("probe", "fuel", 40);
  assert.equal(w.setPersistent("probe", true), true);
  assert.equal(w.preloadScene("other.toml"), false);
  assert.equal(w.loadScene("other.toml"), false);
  assert.ok(w.preloadScene("hangar/next.toml"));
  assert.ok(w.preloadScene("hangar/next.toml"));
  assert.ok(w.loadScene("hangar/next.toml"));
  const next = await p.transition(p.nextScene, "hangar");
  assert.equal(request.mock.callCount(), 1);
  assert.equal(next.tick, 42);
  assert.equal(next.world.inventory.count("ship", "cell"), 2);
  next.world.inventory.add("ship", "cell");
  assert.equal(w.inventory.count("ship", "cell"), 2);
  assert.ok(next.down.has("KeyW"));
  assert.deepEqual(next.world.state.get("level"), { count: 2 });
  assert.equal(next.world.combatState("probe").health, 73);
  assert.equal(next.world.components.get("probe", "fuel"), 40);
  assert.ok(next.persistentEntities.has("probe"));
  assert.deepEqual(next.entities.get("probe").v, [1, 2, 3]);
  next.world.setPosition("probe", 10, 10);
  assert.equal(w.getEntity("probe").position.x, 1);
});

test("failed activation consumes preload and preserves the current game", async (t) => {
  const source = scene([entity("probe", [1, 2, 3], { shape: "box" })]);
  source.scene.scenes = ["next.toml"];
  const p = new Player(source, fakeCanvas());
  p.world.setPersistent("probe", true);
  let destination = source;
  t.mock.method(globalThis, "fetch", async () => Response.json(destination));
  for (const invalid of [source, scene([], "3d")]) {
    destination = invalid;
    assert.ok(p.world.preloadScene("next.toml"));
    assert.ok(p.world.loadScene("next.toml"));
    await assert.rejects(p.transition(p.nextScene), /Cannot carry entity/);
    assert.equal(p.world.getEntity("probe").position.x, 1);
    assert.equal(p.preloadedScene, null);
  }
  destination = scene();
  assert.ok((await p.transition(p.nextScene)).entities.has("probe"));
});

test("debug geometry renders before the HUD and expires after one fixed step", () => {
  const canvas = fakeCanvas();
  const strokes = [];
  const context = canvas.getContext();
  canvas.getContext = () =>
    new Proxy(context, {
      get(target, key) {
        if (key === "stroke" || key === "fillText")
          return () => strokes.push(key);
        return target[key];
      },
    });
  const player = new Player(scene(), canvas);
  player.world.debug.line([0, 0, 0], [1, 1, 0]);
  player.world.debug.box();
  player.world.debug.sphere();
  player.world.ui.text(0, 0, "HUD", 1, [1, 1, 1, 1]);
  player.render();
  assert.deepEqual(strokes, ["stroke", "stroke", "stroke", "fillText"]);
  player.step();
  player.render();
  assert.equal(strokes.length, 4);
});

test("Player registers frequency_hz audio cues without fetching and stays offline without ws", async () => {
  const desc = scene();
  desc.audio = [
    { name: "chime", frequency_hz: 660, duration_secs: 0.12, gain: 0.3 },
    { name: "bad", frequency_hz: 0, duration_secs: 0.1 },
  ];
  let openedSockets = 0;
  class SpySocket {
    constructor() {
      openedSockets++;
    }
  }
  const p = new Player(desc, fakeCanvas(), undefined, null, { WebSocket: SpySocket });
  await p.load();
  assert.equal(openedSockets, 0);
  assert.equal(p.clips.has("chime"), true);
  assert.equal(p.clips.get("chime").frequency_hz, 660);
  assert.equal(p.clips.has("bad"), false);
  assert.equal(p.world.network.snapshot().online, false);
  assert.equal(p.world.network.submitInput({ buttons: 1, axes: [0, 0] }), false);
  p.dispose();
});

test("Player with ws option attaches world.network and carries the connection across scene transitions", async (t) => {
  const sockets = [];
  class FakeSocket {
    static OPEN = 1;
    readyState = 1;
    sent = [];
    closed = false;
    listeners = new Map();
    constructor(url) {
      this.url = url;
      sockets.push(this);
      queueMicrotask(() => this.emit("open"));
    }
    addEventListener(type, fn) {
      if (!this.listeners.has(type)) this.listeners.set(type, new Set());
      this.listeners.get(type).add(fn);
    }
    removeEventListener(type, fn) {
      this.listeners.get(type)?.delete(fn);
    }
    emit(type, event = {}) {
      for (const fn of this.listeners.get(type) ?? []) fn(event);
    }
    send(data) {
      this.sent.push(JSON.parse(data));
    }
    close() {
      this.closed = true;
      this.readyState = 3;
      this.emit("close");
    }
  }
  const src = scene();
  src.scene.scenes = ["next.toml"];
  const p = new Player(src, fakeCanvas(), undefined, null, {
    ws: "ws://127.0.0.1:47718",
    players: 2,
    WebSocket: FakeSocket,
  });
  await p.load();
  assert.equal(sockets.length, 1);
  assert.equal(sockets[0].url, "ws://127.0.0.1:47718");
  const client = p.netClient;
  assert.ok(client);
  const destination = scene();
  t.mock.method(globalThis, "fetch", async () => Response.json(destination));
  assert.ok(p.world.loadScene("next.toml"));
  const next = await p.transition(p.nextScene, "net-next");
  assert.equal(sockets.length, 1);
  assert.equal(sockets[0].closed, false);
  assert.equal(next.netClient, client);
  assert.equal(p.netClient, null);
  p.dispose();
  assert.equal(sockets[0].closed, false, "disposing source scene must keep transferred socket open");
  next.dispose();
  assert.equal(sockets[0].closed, true, "disposing final scene must close socket");
});

test("fixed updates can resume gameplay without post hooks firing while paused", () => {
  const p = new Player(scene(), fakeCanvas());
  const calls = [];
  p.hooks = [{
    onFixedUpdate(w) {
      calls.push("fixed" + w.tick);
      if (w.tick === 1)
        assert.ok(w.ui.setMenu({ width: 360, height: 240, pause: true,
          root: { kind: "label", text: "Paused" } }));
      if (w.tick === 3) w.ui.setMenu(null);
    },
    onAfterFixedUpdate(w) { calls.push("after" + w.tick); },
  }];
  for (let i = 0; i < 3; ++i) p.step();
  assert.deepEqual(calls, ["fixed1", "fixed2", "fixed3", "after3"]);
});

test("script hooks use named exports first and default methods for missing hooks", async () => {
  const s = scene();
  const source = `
    export function onInit(w) { w.state.set("winner", "named"); }
    export default {
      onInit(w) { w.state.set("winner", "default"); },
      onFixedUpdate(w) { w.state.set("tick", w.tick); },
      onAfterFixedUpdate(w) { w.state.set("after", w.tick); }
    };
  `;
  s.scripts.push({ path: "data:text/javascript," + encodeURIComponent(source) });
  const p = new Player(s, fakeCanvas(), new URL("file:///game/"));
  await p.load();
  p.step();
  assert.equal(p.world.state.get("winner"), "named");
  assert.equal(p.world.state.get("tick"), 1);
  assert.equal(p.world.state.get("after"), 1);
});

test("editing captures held controls through release and allows a fresh press", () => {
  const p = new Player(scene(), fakeCanvas());
  const { input, ui } = p.world;
  assert.ok(ui.setMenu({ width: 360, height: 240, pause: false,
    root: { kind: "input", id: "name", text: "Name", value: "xx", maxLength: 10 } }));
  const key = "ArrowLeft";
  p.down.add(key);
  p.pressed.add(key);
  for (let tick = 1; tick <= 4; tick++) {
    if (tick === 3) ui.setMenu(null);
    if (tick === 4) {
      p.down.delete(key);
      p.released.add(key);
    }
    p.step();
    assert.equal(input.isKeyDown(key), false);
    assert.equal(input.wasKeyPressed(key), false);
    assert.equal(input.wasKeyReleased(key), false);
    assert.equal(input.axis("horizontal"), 0);
  }
  p.down.add(key);
  p.hooks = [{ onFixedUpdate() { assert.ok(input.wasKeyPressed(key)); } }];
  p.step();
  assert.equal(input.axis("horizontal"), -1);
});

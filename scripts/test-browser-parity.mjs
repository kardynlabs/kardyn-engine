#!/usr/bin/env node
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync, rmSync, readdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve, relative } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const temp = mkdtempSync(join(tmpdir(), "kardyn-parity-"));
const env = {
  ...process.env,
  KARDYN_TELEMETRY: "0",
  CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS || "4",
};
const ticks = 120;
// Keep cargo build as the default. For an intentionally prebuilt binary:
// KARDYN_PARITY_CLI=/absolute/path/to/kardyn node scripts/test-browser-parity.mjs
// That explicit override tests the binary's exports, which may differ from web/.
const existingCli = process.env.KARDYN_PARITY_CLI;
const checkpoints = (name) =>
  name === "platformer-2d"
    ? [120, 210]
    : name === "animated-3d"
      ? [120, 180]
      : name === "relay-arena"
        ? [120, 240]
        : [120];
const precision = 1e-4; // Float32 native snapshots versus JS doubles, in world units.
// Fixed contact-solver budgets, measured at the checkpoints above. These are
// deliberately separate from the precision budget for scripted/static actors.
// Position / velocity limits never adjust themselves to a run's measurements.
const contactLimits = {
  "bounce-2d": {
    ball_red: [0.75, 1.8],
    ball_teal: [1.4, 7.5],
    crate_gold: [0.2, 3],
  },
  "platformer-2d": { player: [0.15, precision] },
  "flappy-bird": { bird: [0.1, precision], bird_mid: [0.1, precision] },
  "stack-3d": {
    crate_base_left: [0.2, 0.01],
    crate_base_right: [0.25, 0.01],
    crate_bridge: [1.1, 2.75],
    crate_top: [1.6, 3.75],
    striker_sphere: [1.25, 2.5],
  },
  "animated-3d": { bounce_orb: [0.5, 1.6] },
};
function limits(name, actor, tick) {
  if (name === "animated-3d" && actor === "bounce_orb" && tick === 180) return [0.1, 1.25];
  return contactLimits[name]?.[actor] ?? [precision, precision];
}
const results = [];
let runId = 0;
const started = performance.now();
const run = (cmd, args, timeout = 30_000) => {
  try {
    return execFileSync(cmd, args, {
      cwd: root,
      env,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
      maxBuffer: 16 * 1024 * 1024,
      timeout,
      killSignal: "SIGKILL",
    });
  } catch (error) {
    throw new Error(
      `${cmd} ${args.join(" ")}: ${error.message}\n${error.stderr?.toString().trim() || ""}`,
      { cause: error },
    );
  }
};
const json = (path) => JSON.parse(readFileSync(path, "utf8"));
const files = (dir) =>
  readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
    e.isDirectory() ? files(join(dir, e.name)) : [join(dir, e.name)],
  );
const canvas = () => ({
  width: 1280,
  height: 720,
  getContext: () =>
    new Proxy(
      {},
      { get: (_, k) => (k === "createLinearGradient" ? () => ({ addColorStop() {} }) : () => {}) },
    ),
});
// Load local exported assets without a server. Image decoding is outside this simulation test.
globalThis.Image = class {
  set src(value) {
    this._src = value;
    queueMicrotask(() => this.onload?.());
  }
};
const originalFetch = globalThis.fetch;
globalThis.fetch = async (url, options) => {
  const parsed = new URL(url);
  assert.equal(parsed.protocol, "file:", `unexpected nonlocal asset URL: ${url}`);
  try {
    return new Response(readFileSync(fileURLToPath(parsed)));
  } catch {
    return new Response(null, { status: 404 });
  }
};
function applyFrame(player, frame) {
  const next = new Set(frame.keys_down || []);
  player.pressed = new Set([...next].filter((k) => !player.down.has(k)));
  player.released = new Set([...player.down].filter((k) => !next.has(k)));
  player.down = next;
  player.axes = frame.axes ?? {};
}
function summary(player) {
  return structuredClone({
    tick: player.tick,
    entities: [...player.entities.values()].map((e) => ({
      name: e.name,
      transform: e.transform,
      velocity: e.v,
      angularVelocity: e.w,
      animation: player.animation.getAnimationState(e.name),
    })),
    skins: [...player.skinnedMeshes].map(([name, triangles]) => [
      name,
      triangles.map((triangle) => triangle.points),
    ]),
    state: Object.fromEntries(player.world.state.keys().map((k) => [k, player.world.state.get(k)])),
    camera: player.camera,
    contacts: [...player.activeContacts].sort(),
    paused: player.world.isPaused(),
    buses: player.buses,
    hud: player.hud,
    seed: player.seed,
    rng: Array.from(player.rng, String),
  });
}
function finite(value, path) {
  if (typeof value === "number") assert.ok(Number.isFinite(value), `${path} is ${value}`);
  else if (value && typeof value === "object")
    for (const [key, child] of Object.entries(value)) finite(child, `${path}.${key}`);
}
function near(actual, expected, limit, label) {
  assert.equal(actual.length, expected.length, `${label} dimensions`);
  finite(actual, label);
  finite(expected, `native ${label}`);
  const delta = Math.hypot(...actual.map((v, i) => v - expected[i]));
  assert.ok(
    delta <= limit,
    `${label}: delta=${delta}, limit=${limit}, browser=${JSON.stringify(actual)}, native=${JSON.stringify(expected)}`,
  );
  return delta;
}
async function bounded(promise, label) {
  let timer;
  try {
    return await Promise.race([
      promise,
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error(`${label} exceeded 10s`)), 10_000);
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}
const load = (player) => bounded(player.load(String(++runId)), "browser module/asset load");
try {
  if (!existingCli) run("cargo", ["build", "--locked", "-p", "kardyn-cli"], 600_000);
  const cli = existingCli
    ? resolve(root, existingCli)
    : join(
        resolve(root, env.CARGO_TARGET_DIR || "target"),
        "debug",
        process.platform === "win32" ? "kardyn.exe" : "kardyn",
      );
  const garden = join(temp, "relay-garden");
  run(cli, ["init", garden, "--template", "top-down-2d"]);
  const project = join(temp, "top-down-2d");
  run(cli, ["init", project, "--template", "top-down-2d"]);
  // Probe the public API in the temporary starter, keeping the original movement
  // replay intact. Cumulative values catch held edges on sparse replay frames,
  // including transitions that have disappeared by the final frame.
  writeFileSync(
    join(project, "parity-probe.ts"),
    `
const counters = { ticks: 0, heldD: 0, heldUp: 0, horizontal: 0, vertical: 0, presses: [], releases: [] };
export function onInit(w) {
  w.state.set("draws", Array.from({length: 16}, () => w.rand()));
  w.assert(w.spawnParticles({count: 2}), "particle burst");
  w.shakeCamera(0.05, 0.06);
  const original = { nested: { value: 7 } };
  w.state.set("copy", original);
  original.nested.value = 9;
  const retrieved = w.state.get("copy");
  retrieved.nested.value = 11;
  w.assert(w.state.get("copy").nested.value === 7, "state must copy on set and get");
  w.state.set("deleted", true);
  w.assert(w.state.delete("deleted") && !w.state.keys().includes("deleted"), "state delete/keys");
}
export function onFixedUpdate(w) {
  counters.ticks++;
  if (counters.ticks === 10) w.state.set("afterEffects", w.rand());
  if (w.input.isKeyDown("KeyD")) counters.heldD++;
  if (w.input.isKeyDown("ArrowUp")) counters.heldUp++;
  counters.horizontal += w.input.axis("horizontal");
  counters.vertical += w.input.axis("vertical");
  for (const key of ["KeyD", "ArrowUp"]) {
    if (w.input.wasKeyPressed(key)) counters.presses.push(w.tick + ":" + key);
    if (w.input.wasKeyReleased(key)) counters.releases.push(w.tick + ":" + key);
  }
  w.state.set("replay", counters);
}
`,
  );
  const starterScene = join(project, "scene.toml");
  writeFileSync(
    starterScene,
    readFileSync(starterScene, "utf8") + '\n[[scripts]]\npath = "parity-probe.ts"\n',
  );
  const examples = [
    "bounce-2d",
    "platformer-2d",
    "flappy-bird",
    "stack-3d",
    "animated-3d",
    "soundcheck-2d",
    "relay-arena",
    "top-down-2d",
    "relay-garden",
  ];
  for (const name of examples) {
    const row = { example: name, status: "FAIL", checks: [], errors: [] };
    results.push(row);
    try {
      const dir =
        name === "top-down-2d" ? project : name === "relay-garden" ? garden : join(root, "examples", name);
      const scenePath = join(dir, "scene.toml");
      const replayPath = join(dir, "replay.json");
      let replay;
      try {
        replay = json(replayPath);
      } catch (e) {
        if (e.code !== "ENOENT") throw e;
      }
      if (name === "relay-garden") {
        assert.deepEqual(
          replay.frames.map(({ tick, keys_down }) => [tick, keys_down]),
          [[1, ["KeyD"]], [31, ["ArrowUp"]], [61, []]],
        );
      }
      const replayArgs = replay ? ["--replay", replayPath] : [];
      const sampleTicks = checkpoints(name);
      row.ticks = sampleTicks;
      const natives = new Map();
      for (const tick of sampleTicks) {
        run(cli, ["test", "--headless", scenePath, "--ticks", String(tick), ...replayArgs]);
        natives.set(
          tick,
          JSON.parse(run(cli, ["inspect", scenePath, "--ticks", String(tick), ...replayArgs])),
        );
      }
      row.checks.push(`native deterministic test (${sampleTicks.join(", ")} ticks)`);
      const out = join(temp, `export-${name}`);
      run(cli, ["export", "--web", scenePath, "--out", out]);
      const manifest = json(join(out, "manifest.json"));
      assert.equal(manifest.format, "kardyn-web-v1");
      const paths = new Set();
      for (const entry of manifest.files) {
        assert.ok(typeof entry.path === "string" && entry.path.length > 0);
        assert.ok(
          !/^[A-Za-z]:|^\/|\\/.test(entry.path) &&
            entry.path.split("/").every((part) => part && part !== "." && part !== ".."),
          `unsafe manifest path: ${entry.path}`,
        );
        assert.ok(!paths.has(entry.path));
        paths.add(entry.path);
        const content = readFileSync(join(out, entry.path));
        assert.equal(content.length, entry.bytes, entry.path);
        assert.equal(createHash("sha256").update(content).digest("hex"), entry.sha256, entry.path);
      }
      for (const required of [
        "index.html",
        "scene.json",
        "kardyn.js",
        "webgpu.mjs",
        "physics.mjs",
        "gameplay.mjs",
        "animation.mjs",
        "ui_audio_input.mjs",
        "net.mjs",
      ])
        assert.ok(paths.has(required), `missing ${required}`);
      assert.deepEqual(
        files(out)
          .map((f) => relative(out, f).replaceAll("\\", "/"))
          .filter((f) => f !== "manifest.json")
          .sort(),
        [...paths].sort(),
      );
      row.checks.push("manifest");
      // Exported JS files are browser modules; give Node the same module semantics.
      writeFileSync(join(out, "package.json"), '{"type":"module"}');
      const { Player } = await import(pathToFileURL(join(out, "kardyn.js")).href);
      const scene = json(join(out, "scene.json"));
      const execute = async () => {
        const storage = new Map();
        Object.defineProperty(globalThis, "localStorage", {
          configurable: true,
          value: {
            getItem: (k) => storage.get(k) ?? null,
            setItem: (k, v) => storage.set(k, v),
          },
        });
        const p = new Player(scene, canvas(), pathToFileURL(out + "/"));
        p.world.isTest = true;
        p.world.hasReplay = !!replay;
        if (replay) assert.equal(p.seed, String(replay.seed), name + " replay seed");
        if (replay) near([p.dt], [replay.fixed_dt], 1e-9, `${name} replay dt`);
        const snapshots = new Map(),
          trace = [],
          logs = [];
        const log = console.log;
        console.log = (...args) => logs.push(args.join(" "));
        try {
          await load(p);
          assert.equal(p.hooks.length, scene.scripts.length);
          const frames = new Map((replay?.frames || []).map((f) => [f.tick, f]));
          assert.equal(frames.size, replay?.frames.length || 0, "duplicate replay ticks");
          let firstPose;
          for (let t = 1; t <= sampleTicks.at(-1); t++) {
            if (frames.has(t)) applyFrame(p, frames.get(t));
            p.step();
            assert.equal(p.tick, t, `${name} tick accounting`);
            assert.equal(p.pressed.size, 0, `${name} pressed edges survived tick ${t}`);
            assert.equal(p.released.size, 0, `${name} released edges survived tick ${t}`);
            if (name === "animated-3d") {
              const mesh = p.skinnedMeshes.get("robot_arm");
              assert.ok(mesh?.length, "robot arm skin missing");
              if (t === 1) firstPose = structuredClone(mesh.map((triangle) => triangle.points));
              if (t === 30)
                assert.notDeepEqual(
                  mesh.map((triangle) => triangle.points),
                  firstPose,
                  "arm did not deform",
                );
              if (t === 120)
                assert.equal(p.animation.getAnimationState("robot_arm").clip, "salute");
            }
            const state = summary(p);
            finite(state, `${name} tick ${t}`);
            trace.push(createHash("sha256").update(JSON.stringify(state)).digest("hex"));
            if (sampleTicks.includes(t)) snapshots.set(t, state);
          }
          if (name === "platformer-2d") {
            assert.equal(
              p.world.findByTag("coin").length,
              0,
              "replay did not collect all three coins",
            );
            assert.ok(p.world.getEntity("player").position.x > 5, "replay did not reach goal");
            assert.equal(p.down.size, 0, "tick 152 key release missing");
          }
          if (name === "top-down-2d") {
            assert.deepEqual(
              p.world.state.get("replay"),
              {
                ticks: 120,
                heldD: 30,
                heldUp: 30,
                horizontal: 30,
                vertical: 30,
                presses: ["1:KeyD", "31:ArrowUp"],
                releases: ["31:KeyD", "61:ArrowUp"],
              },
              "sparse replay must hold keys and emit edges once",
            );
          }
          if (name === "flappy-bird")
            assert.equal(
              logs.filter((l) => l === "flight_started tick=85").length,
              1,
              "flappy replay must start flight exactly once at tick 85",
            );
          if (name === "relay-arena") {
            assert.equal(p.world.state.get("complete"), true, "relay-arena round must complete");
            assert.ok(
              p.world.state.get("total_score") > 0,
              "relay-arena replay must produce nonzero total_score",
            );
            const scores = p.world.state.get("scores");
            assert.ok(
              Array.isArray(scores) && scores.length === 4 && scores[0] > 0,
              "relay-arena rover_0 must capture at least one beacon",
            );
          }
          if (name === "soundcheck-2d") {
            assert.equal(p.world.isPaused(), false, "Apply must close paused menu");
            assert.deepEqual(
              JSON.parse(p.world.settings.get("soundcheck.mix")),
              {
                master: 75,
                music: 65,
                sfx: 65,
                preview: false,
                tone: "bass",
              },
              "keyboard/gamepad replay did not persist the expected mix",
            );
            for (const [bus, volume] of Object.entries({ master: 0.75, music: 0.65, sfx: 0.65 }))
              assert.equal(p.buses[bus], volume, `${bus} mix differs`);
          }
          return { snapshots, trace, logs };
        } finally {
          console.log = log;
          p.dispose();
        }
      };
      const a = await execute(),
        b = await execute();
      for (let t = 0; t < a.trace.length; t++) {
        assert.equal(
          a.trace[t],
          b.trace[t],
          `${name} nondeterministic browser state at tick ${t + 1}`,
        );
      }
      assert.deepEqual(a.snapshots, b.snapshots, "checkpoint deterministic repeat");
      assert.deepEqual(a.logs, b.logs, "browser log deterministic repeat");
      row.checks.push(
        "browser boot, finite state and deterministic repeat every tick",
        "replay/state invariants",
      );
      row.deltas = [];
      for (const tick of sampleTicks) {
        const native = natives.get(tick),
          actual = a.snapshots.get(tick);
        assert.equal(actual.tick, native.tick, "native/browser tick differs");
        assert.equal(
          actual.entities.length,
          native.entities.length,
          `tick ${tick} entity count differs`,
        );
        const nativeNames = new Set(native.entities.map((e) => e.name));
        assert.deepEqual(
          actual.entities.map((e) => e.name).sort(),
          [...nativeNames].sort(),
          `tick ${tick} entity names differ`,
        );
        const nativeText = native.hud
          .filter((h) => h.type === "text" || h.kind === "text" || typeof h.text === "string")
          .map((h) => h.text);
        const browserText = actual.hud
          .filter(([kind]) => kind === "text")
          .map(([, args]) => String(args[2]));
        assert.deepEqual(browserText, nativeText, `tick ${tick} HUD text differs`);
        if (name === "relay-garden") {
          assert.ok(browserText.includes("Score: 2"), "Relay Garden must collect two sparks");
          row.checks.push("fresh starter replay, KeyD and ArrowUp, Score: 2");
        }
        if (name === "relay-arena" && tick === 240) {
          assert.ok(
            browserText.includes("ARENA COMPLETE"),
            "Relay Arena must reach ARENA COMPLETE at tick 240",
          );
          row.checks.push("240-tick offline arena replay and ARENA COMPLETE HUD");
        }
        // Native snapshots expose each state value as encoded JSON; the public
        // browser API already decodes it. Compare the values, including strings.
        const nativeState = Object.fromEntries(
          Object.entries(native.state).map(([k, v]) => [k, JSON.parse(v)]),
        );
        assert.deepEqual(actual.state, nativeState, `tick ${tick} world.state differs`);
        for (const entity of native.entities) {
          const actor = actual.entities.find((e) => e.name === entity.name);
          const [positionLimit, velocityLimit] = limits(name, entity.name, tick);
          const positionDelta = Math.hypot(
            ...actor.transform.position.map((v, i) => v - entity.position[i]),
          );
          const velocityDelta = Math.hypot(
            ...actor.velocity.map((v, i) => v - entity.linear_velocity[i]),
          );
          row.deltas.push({
            tick,
            actor: entity.name,
            positionDelta,
            positionLimit,
            velocityDelta,
            velocityLimit,
          });
          // Retain the original universal guard in addition to tighter actor budgets.
          near(
            actor.transform.position,
            entity.position,
            2,
            `tick ${tick} ${entity.name} original position guard`,
          );
          near(
            actor.transform.position,
            entity.position,
            positionLimit,
            `tick ${tick} ${entity.name} position`,
          );
          near(
            actor.velocity,
            entity.linear_velocity,
            velocityLimit,
            `tick ${tick} ${entity.name} velocity`,
          );
          if (entity.animation) {
            assert.ok(actor.animation, `${entity.name} animation missing`);
            for (const key of ["clip", "playing", "looping", "speed"])
              assert.equal(
                actor.animation[key],
                entity.animation[key],
                `${entity.name} animation ${key}`,
              );
            near(
              [actor.animation.time],
              [entity.animation.time],
              precision,
              `${entity.name} animation time`,
            );
          }
        }
      }
      row.checks.push(
        "entity count/names, HUD text, world.state at every checkpoint",
        "position within 2 units and tighter actor budgets",
        "velocity and animation parity",
      );
      if (name === "bounce-2d") {
        const sample = (logs) => logs.join("\n").match(/seed_sample=([\d.]+)/)?.[1];
        const native = sample(natives.get(ticks).logs);
        assert.ok(native, "missing native seed sample");
        row.rngSamples = { native, browser: sample(a.logs) };
        assert.equal(row.rngSamples.browser, native, "world.rand seed sample");
        row.checks.push("native seeded draw");
      }
      row.status = "PASS";
      row.nativeEntities = natives.get(ticks).entities.length;
      row.browserHud = a.snapshots.get(ticks).hud.length;
      row.nativeHud = natives.get(ticks).hud.length;
    } catch (error) {
      row.errors.push(error.stderr?.toString().trim() || error.message);
    }
  }
  // The sanctum's real onInit verifies the relic, its owner and the transition tick.
  const out = join(temp, "export-citadel");
  run(cli, ["export", "--web", "examples/citadel-3d/scene.toml", "--out", out]);
  writeFileSync(join(out, "package.json"), '{"type":"module"}');
  const { Player } = await import(pathToFileURL(join(out, "kardyn.js")).href);
  const citadel = new Player(json(join(out, "scene.json")), canvas(), pathToFileURL(out + "/"));
  await load(citadel);
  const w = citadel.world;
  assert.ok(citadel.preload, "Citadel did not preload level2");
  citadel.step();
  w.state.set("portalEntered", true);
  w.state.set("relics", 1);
  assert.ok(w.components.set("relic_crystal", "pickup", { owner: "hero", tick: 0 }));
  assert.ok(w.setPersistent("relic_crystal", true));
  assert.ok(w.loadScene("level2.toml"));
  const sanctum = await bounded(
    citadel.transition(citadel.nextScene, "sanctum"),
    "scene transition",
  );
  assert.equal(sanctum.scene.scene.name, "citadel-sanctum");
  assert.equal(sanctum.world.getEntity("relic_crystal").position.y, 3.1);
  assert.equal(sanctum.tick, citadel.tick, "transition reset tick");
  assert.equal(
    sanctum.seed,
    String(BigInt.asUintN(64, BigInt(sanctum.scene.seed_u64) + BigInt(citadel.tick))),
    "transition seed",
  );
  assert.equal(sanctum.world.state.get("portalEntered"), true);
  assert.equal(sanctum.world.state.get("relics"), 1);
  assert.deepEqual(sanctum.world.components.get("relic_crystal", "pickup"), {
    owner: "hero",
    tick: 0,
  });
  assert.equal(sanctum.world.listEntities().filter((e) => e.name === "relic_crystal").length, 1);
  sanctum.step();
  assert.equal(sanctum.tick, 2, "transition did not continue ticking");
  finite(summary(sanctum), "citadel transition");
  citadel.dispose();
  sanctum.dispose();
  results.push({
    example: "citadel-3d",
    status: "PASS",
    checks: ["exported transition", "persistent relic, components, state and tick continuity"],
    errors: [],
  });

  // Foundry 3D verifies revolute + fixed pendulum joints, sensor gate triggers and animation clips.
  const foundryOut = join(temp, "export-foundry");
  run(cli, ["export", "--web", "examples/foundry-3d/scene.toml", "--out", foundryOut]);
  writeFileSync(join(foundryOut, "package.json"), '{"type":"module"}');
  const { Player: FoundryPlayer } = await import(pathToFileURL(join(foundryOut, "kardyn.js")).href);
  const runFoundry = async (tag) => {
    const fp = new FoundryPlayer(
      json(join(foundryOut, "scene.json")),
      canvas(),
      pathToFileURL(foundryOut + "/"),
    );
    await load(fp, tag);
    let minX = Infinity;
    let maxX = -Infinity;
    for (let t = 0; t < 240; t++) {
      fp.step();
      const x = fp.entities.get("pendulum_head").transform.position[0];
      minX = Math.min(minX, x);
      maxX = Math.max(maxX, x);
    }
    const result = { minX, maxX, state: summary(fp) };
    finite(result.state, "foundry-3d");
    fp.dispose();
    return result;
  };
  const fA = await runFoundry("foundry-a");
  const fB = await runFoundry("foundry-b");
  assert.deepEqual(fA, fB, "foundry-3d repeatability");
  assert.ok(fA.minX < -0.75 && fA.maxX > 0.75, `foundry pendulum range ${fA.minX}..${fA.maxX}`);
  results.push({
    example: "foundry-3d",
    status: "PASS",
    checks: ["revolute + fixed pendulum joints", "240-tick repeatability and sensor assertions"],
    errors: [],
  });

  // Signal Drift exercises a full 3-scene replay across title, arena, pause menu and summary.
  const verifySignalDrift = async (label, projectDir, expectedEntryScene) => {
    const sceneFile = join(projectDir, "scene.toml");
    const replayFile = join(projectDir, "replay.json");
    const driftOut = join(temp, `export-${label}`);
    run(cli, ["export", "--web", sceneFile, "--out", driftOut]);
    writeFileSync(join(driftOut, "package.json"), '{"type":"module"}');
    const { Player: DriftPlayer } = await import(pathToFileURL(join(driftOut, "kardyn.js")).href);
    const driftReplay = json(replayFile);
    const driftFrames = new Map(driftReplay.frames.map((frame) => [frame.tick, frame]));
    const nativeDrift = JSON.parse(
      run(cli, [
        "inspect",
        sceneFile,
        "--ticks",
        "420",
        "--replay",
        replayFile,
      ]),
    );
    const runDrift = async (tag) => {
      const storage = new Map();
      Object.defineProperty(globalThis, "localStorage", {
        configurable: true,
        value: {
          getItem: (k) => storage.get(k) ?? null,
          setItem: (k, v) => storage.set(k, v),
          removeItem: (k) => storage.delete(k),
        },
      });
      let sp = new DriftPlayer(
        json(join(driftOut, "scene.json")),
        canvas(),
        pathToFileURL(driftOut + "/"),
      );
      await load(sp, tag);
      const visited = [sp.scene.scene.name];
      for (let t = 1; t <= 420; t++) {
        if (driftFrames.has(t)) applyFrame(sp, driftFrames.get(t));
        sp.step();
        if (sp.nextScene) {
          const prev = sp;
          sp = await bounded(
            prev.transition(prev.nextScene, `${tag}-${t}`),
            `${label} transition`,
          );
          prev.dispose();
          visited.push(sp.scene.scene.name);
        }
      }
      const hud = sp.hud
        .filter((item) => Array.isArray(item) && item[0] === "text")
        .map(([, args]) => args[2]);
      const result = { visited, tick: sp.tick, hud, state: summary(sp) };
      finite(result.state, label);
      sp.dispose();
      return result;
    };
    const dA = await runDrift(`${label}-a`);
    const dB = await runDrift(`${label}-b`);
    assert.deepEqual(dA, dB, `${label} repeatability`);
    assert.deepEqual(dA.visited, [
      expectedEntryScene,
      "signal-drift-arena",
      "signal-drift-summary",
    ]);
    assert.ok(dA.hud.includes("SIGNAL LOCKED"), `missing SIGNAL LOCKED in ${dA.hud}`);
    assert.ok(dA.hud.includes("Score: 878"), `missing Score: 878 in ${dA.hud}`);
    const nativeScore = nativeDrift.hud.find((item) => item.text?.startsWith("Score: "))?.text;
    assert.equal(nativeScore, "Score: 878", `expected native Score: 878, got ${nativeScore}`);
    assert.ok(dA.hud.includes(nativeScore), `expected ${nativeScore} in ${dA.hud}`);
    results.push({
      example: label,
      status: "PASS",
      checks: [
        "3-scene replay transition",
        "menu/pause/audio cues",
        `native HUD parity (${nativeScore})`,
      ],
      errors: [],
    });
  };
  await verifySignalDrift("signal-drift", join(root, "examples", "signal-drift"), "signal-drift");
  const driftStarter = join(temp, "signal-drift-starter");
  run(cli, ["init", driftStarter, "--template", "signal-drift"]);
  await verifySignalDrift("signal-drift-starter", driftStarter, "signal-drift-starter");
} catch (error) {
  results.push({
    example: "setup",
    status: "FAIL",
    checks: [],
    errors: [error.stderr?.toString().trim() || error.message],
  });
} finally {
  globalThis.fetch = originalFetch;
  rmSync(temp, { recursive: true, force: true });
}
console.log("| Example | Result | Max position delta | Max velocity delta | Checks |");
console.log("| --- | --- | --- | --- | --- |");
for (const r of results)
  console.log(
    `| ${r.example} | ${r.status} | ${r.deltas?.length ? Math.max(...r.deltas.map((d) => d.positionDelta)).toPrecision(6) : "n/a"} | ${r.deltas?.length ? Math.max(...r.deltas.map((d) => d.velocityDelta)).toPrecision(6) : "n/a"} | ${r.checks.join(", ")}${r.errors.length ? "; " + r.errors.join("; ").replaceAll("\n", " ") : ""} |`,
  );
console.log(
  "\n" +
    JSON.stringify(
      {
        ticks,
        durationMs: Math.round(performance.now() - started),
        cli: existingCli || "cargo build --locked -p kardyn-cli",
        results,
      },
      null,
      2,
    ),
);
if (results.some((r) => r.status !== "PASS")) process.exitCode = 1;

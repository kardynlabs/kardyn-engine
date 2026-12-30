import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { fileURLToPath, pathToFileURL } from "node:url";
import { join } from "node:path";
import { Player } from "../kardyn.js";
import {
  createPhysicsEngine,
  contact,
  stepPhysics,
  buildTilemapSpans,
  raycast,
  raycastSpan,
  raycastAll,
  fireRound,
  overlapSphere,
  visionCone,
  hasLineOfSight,
  interactionTarget,
  configureNavigation,
  findPath,
  setDestination,
  navigationStatus,
  stopNavigation,
  moveCharacter,
  moveThirdPerson,
  orbitCamera,
} from "../physics.mjs";

const transform = (p = [0, 0, 0], r = [0, 0, 0], s = [1, 1, 1]) => ({
  position: [...p],
  rotation_deg: [...r],
  scale: [...s],
});
const entity = (
  name,
  p = [0, 0, 0],
  shape = { shape: "box", half_extents: [0.5, 0.5, 0.5] },
  type = "static",
  extra = {},
) => ({
  name,
  tags: [],
  transform: transform(p),
  body: { body_type: type, mass: 1, restitution: 0, friction: 0 },
  collider: { ...shape, layer: 1, mask: 0xffffffff },
  v: [0, 0, 0],
  w: [0, 0, 0],
  ...extra,
});
const box = (name, p, type = "static", half = [0.5, 0.5, 0.5]) =>
  entity(name, p, { shape: "box", half_extents: half }, type);
const sphere = (name, p, type = "dynamic", radius = 0.5) =>
  entity(name, p, { shape: "sphere", radius }, type);
const floor = () =>
  entity("floor", [0, 0, 0], { shape: "plane", normal: [0, 1, 0], half_extent: 20 });
function player(entities = [], mode = "3d", gravity = [0, 0, 0]) {
  const p = {
    scene: { scene: { mode, gravity, fixed_dt: 1 / 60 }, entities, scripts: [] },
    entities: new Map(entities.map((e) => [e.name, e])),
    dt: 1 / 60,
    tick: 0,
    camera: { position: [0, 3, 5], target: [0, 0, 0] },
  };
  p.physics = createPhysicsEngine(p);
  p.world = p.physics.apiMethods;
  return p;
}
const advance = (p, n = 1, callback) => {
  for (let i = 0; i < n; i++) {
    p.tick++;
    stepPhysics(p, callback);
  }
};
const close = (actual, expected, eps = 1e-4) =>
  assert.ok(Math.abs(actual - expected) <= eps, `${actual} differs from ${expected}`);

for (const mode of ["2d", "3d"])
  test(`${mode}: symmetric collision normal, separation and mass-weighted momentum`, () => {
    const a = sphere("a", [-0.4, 0, 0]),
      b = sphere("b", [0.4, 0, 0]);
    a.body.mass = 1;
    b.body.mass = 3;
    a.v = [3, 0, 0];
    b.v = [-1, 0, 0];
    a.body.restitution = b.body.restitution = 1;
    const p = player([a, b], mode),
      h = contact(p, a, b),
      reverse = contact(p, b, a);
    assert.ok(h.depth > 0);
    close(h.n[0], -reverse.n[0]);
    advance(p);
    close(a.v[0] + 3 * b.v[0], 0);
    close(a.v[0], -3);
    close(b.v[0], 1);
    assert.ok(lenDistance(a, b) > 0.99);
  });
function lenDistance(a, b) {
  return Math.hypot(...a.transform.position.map((v, i) => v - b.transform.position[i]));
}
test("rotated 2D OBB rejects AABB false positives and contacts a thin ramp", () => {
  const ramp = box("ramp", [0, 0, 0], "static", [2, 0.1, 0.1]);
  ramp.transform.rotation_deg[2] = 45;
  const a = sphere("a", [1.4, -1.3, 0]);
  const p = player([ramp, a], "2d");
  assert.equal(contact(p, a, ramp), null);
  a.transform.position = [0.5, 0.6, 0];
  const h = contact(p, a, ramp);
  assert.ok(h && h.n[0] < -0.5 && h.n[1] > 0.5);
});
test("3D OBB SAT includes cross axes and round-box corners", () => {
  const a = box("a", [0, 0, 0]),
    b = box("b", [0.8, 0, 0]);
  b.transform.rotation_deg = [20, 35, 12];
  const p = player([a, b]);
  assert.ok(contact(p, a, b));
  b.transform.position = [4, 0, 0];
  assert.equal(contact(p, a, b), null);
  const ball = sphere("ball", [0.9, 0.9, 0.9]);
  assert.equal(contact(p, ball, a), null);
});
test("capsule contacts use a segment and retain curved end caps", () => {
  const c = entity(
      "cap",
      [0, 1.2, 0],
      { shape: "capsule", radius: 0.3, half_height: 1 },
      "dynamic",
    ),
    b = box("edge", [0.55, 0, 0]);
  const p = player([c, b]);
  assert.ok(contact(p, c, b));
  b.transform.position = [0.79, -0.5, 0.79];
  assert.equal(contact(p, c, b), null);
  const other = entity("other", [0.5, 1.2, 0], { shape: "capsule", radius: 0.3, half_height: 0.6 });
  assert.ok(contact(p, c, other));
});
test("planes resolve both entity orderings and use rotated normal", () => {
  const a = sphere("a", [0, 0.4, 0]),
    b = floor(),
    p = player([a, b]);
  assert.ok(contact(p, b, a).n[1] < 0);
  advance(p, 5);
  assert.ok(a.transform.position[1] >= 0.499);
  b.transform.rotation_deg = [0, 0, 90];
  a.transform.position = [-0.4, 0, 0];
  assert.ok(contact(p, a, b).n[0] < -0.99);
});
test("sensors produce one enter callback without solver response; filters exclude pairs", () => {
  const a = sphere("a", [0, 0, 0]),
    b = box("b", [0.6, 0, 0]);
  b.collider.is_sensor = true;
  const p = player([a, b]);
  let events = [];
  advance(p, 3, (e) => events.push(e));
  assert.equal(events.length, 1);
  assert.equal(events[0].isSensor, true);
  close(a.transform.position[0], 0);
  b.collider.is_sensor = false;
  b.collider.mask = 2;
  advance(p);
  close(a.transform.position[0], 0);
});
test("2D simultaneous sensors report sensor first in creation order and rearm on exit", () => {
  const circle = { shape: "circle", radius: 1 },
    trigger = { ...circle, is_sensor: true },
    ball = entity("ball", [0, 0, 5], circle, "dynamic"),
    zulu = entity("zulu", [0, 1.5, 0], trigger),
    alpha = entity("alpha", [0, -1.5, 0], trigger),
    p = player([ball, zulu, alpha], "2d"),
    events = [];
  advance(p, 5, (e) => events.push(e));
  assert.deepEqual(events, ["zulu", "alpha"].map((entityA) => ({
    tick: 1,
    entityA,
    entityB: "ball",
    point: { x: 0, y: 0, z: 0 },
    normal: { x: 0, y: 0, z: 0 },
    isSensor: true,
  })));
  ball.transform.position[0] = 10;
  advance(p);
  ball.transform.position[0] = 0;
  zulu.collider.mask = 0;
  advance(p, 1, (e) => events.push(e));
  assert.deepEqual(events.slice(2), [{ ...events[1], tick: 7 }]);
});
test("2D overlapping sensors report every directed pair once, including static pairs", () => {
  const names = ["ball", "block", "zebra", "acorn", "ocean"],
    trigger = { shape: "circle", radius: 1, is_sensor: true },
    entities = names.map((name, i) =>
      entity(name, [0, i ? 1.5 : 0, 0], trigger, i ? "static" : "dynamic"),
    ),
    p = player(entities, "2d"),
    events = [];
  advance(p, 5, (e) => events.push([e.entityA, e.entityB, e.tick]));
  assert.deepEqual(events, names.flatMap((a) => names.filter((b) => b !== a).map((b) => [a, b, 1])));
});
test("2D solid contacts precede sensor callbacks, which use the resolved visitor center", () => {
  const gate = box("a", [0, 0, 0]),
    ball = sphere("ball", [0, 0, 0]),
    wall = box("wall", [0.8, 0, 0]),
    p = player([gate, ball, wall], "2d"),
    events = [];
  gate.collider.is_sensor = true;
  gate.collider.mask = 1;
  wall.collider.layer = 2;
  advance(p, 1, (e) => events.push(e));
  assert.deepEqual(events.map((e) => [e.entityA, e.entityB, e.isSensor]), [
    ["ball", "wall", false],
    ["a", "ball", true],
  ]);
  assert.ok(ball.transform.position[0] < 0);
  close(events[1].point.x, ball.transform.position[0]);
});
test("kinematic body moves and displaces a dynamic body without receiving impulses", () => {
  const a = box("mover", [-1, 0, 0], "kinematic"),
    b = box("dynamic", [0, 0, 0], "dynamic");
  a.v = [3, 0, 0];
  const p = player([a, b]);
  advance(p, 20);
  close(a.v[0], 3);
  assert.ok(b.transform.position[0] > 0.8);
});
test("static and kinematic sensors receive overlap events", () => {
  const a = box("a", [0, 0, 0], "kinematic"),
    b = box("b", [0, 0, 0]);
  b.collider.is_sensor = true;
  const p = player([a, b]);
  let events = 0;
  advance(p, 1, () => events++);
  assert.equal(events, 1);
});
for (const mode of ["2d", "3d"])
  test(`${mode}: CCD stops a fast small body at a thin wall`, () => {
    const a = sphere("bullet", [-2, 0, 0], "dynamic", 0.05),
      b = box("wall", [0, 0, 0], "static", [0.01, 3, 3]);
    a.body.ccd = true;
    a.v = [300, 0, 0];
    const p = player([a, b], mode);
    advance(p);
    assert.ok(a.transform.position[0] < 0);
    close(a.v[0], 0);
  });
test("horizontal tile spans merge different solid IDs with top-first row order", () => {
  const tm = {
    name: "tiles",
    origin: [0, 0],
    tile_size: 1,
    width: 5,
    height: 2,
    tiles: [0, 1, 2, 0, 1, 1, 1, 1, 1, 1],
    solid_tiles: [1, 2],
  };
  const spans = buildTilemapSpans({ tilemaps: [tm] });
  assert.equal(spans.length, 3);
  assert.deepEqual(
    spans.map((e) => e.transform.position),
    [
      [2, 1.5, 0],
      [4.5, 1.5, 0],
      [2.5, 0.5, 0],
    ],
  );
  assert.deepEqual(spans[2].collider.half_extents, [2.5, 0.5, 0.5]);
  const a = sphere("ball", [2, 3, 0]),
    p = player([a], "2d", [0, -10, 0]);
  p.scene.tilemaps = [tm];
  advance(p, 120);
  assert.ok(a.transform.position[1] >= 2.49);
  assert.match(raycast(p, [2, 4, 0], [0, -1, 0], 5, "ball").entity, /^@tilemap:/);
});
test("ray spans provide normalized distances, entry/exit normals and clipped exits", () => {
  const p = player([box("box", [0, 0, 0]), sphere("ball", [3, 0, 0], "static")]);
  const all = raycastAll(p, [-2, 0, 0], [10, 0, 0], 10);
  assert.deepEqual(
    all.map((h) => h.entity),
    ["box", "ball"],
  );
  close(all[0].distance, 1.5);
  close(all[0].exit.distance, 2.5);
  close(all[0].normal.x, -1);
  close(all[0].exit.normal.x, 1);
  assert.equal(raycastSpan(p, [-2, 0, 0], [1, 0, 0], 2).exit, null);
  close(raycast(p, [0, 0, 0], [1, 0, 0], 5).distance, 0);
  assert.equal(raycast(p, [0, 0, 0], [0, 0, 0], 5), null);
});
test("raycasts hit rotated OBBs, capsule cylinder and spherical caps exactly", () => {
  const cap = entity("cap", [0, 0, 0], { shape: "capsule", radius: 0.5, half_height: 1 });
  const p = player([cap]);
  close(raycast(p, [-2, 0, 0], [1, 0, 0], 5).distance, 1.5);
  close(raycast(p, [0, 3, 0], [0, -1, 0], 5).distance, 1.5);
  assert.equal(raycast(p, [-2, 1.49, 0.49], [1, 0, 0], 5), null);
  const b = box("b", [0, 0, 0]);
  b.transform.rotation_deg = [0, 45, 0];
  p.entities = new Map([["b", b]]);
  close(raycast(p, [-2, 0, 0], [1, 0, 0], 5).distance, 2 - Math.SQRT1_2);
});
test("raycasts skip sensors, exclude shooter and produce open plane spans", () => {
  const a = box("sensor", [0, 2, 0]);
  a.collider.is_sensor = true;
  const b = sphere("self", [0, 1, 0]);
  const p = player([a, b, floor()]);
  const h = raycastAll(p, [0, 3, 0], [0, -1, 0], 5, "self");
  assert.deepEqual(
    h.map((x) => x.entity),
    ["floor"],
  );
  assert.equal(h[0].exit, null);
});
test("ballistics applies strongest tag resistance, energy-root momentum and point torque", () => {
  const a = box("wood", [0, 0, 0], "dynamic", [0.25, 1, 1]);
  a.tags = ["wood", "coated"];
  const b = box("wall", [2, 0, 0]);
  const p = player([a, b]);
  const hits = fireRound(p, {
    origin: [-2, 0.5, 0],
    direction: [1, 0, 0],
    maxDistance: 10,
    energy: 100,
    momentum: 10,
    resistanceByTag: { wood: 50, coated: 72 },
  });
  assert.equal(hits.length, 2);
  close(hits[0].energyOut, 64);
  close(hits[0].impulse, 2);
  assert.ok(hits[0].exit);
  close(hits[1].energyIn, 64);
  assert.equal(hits[1].exit, null);
  close(a.v[0], 2);
  assert.ok(Math.abs(a.w[2]) > 0.1);
});
test("stopped or clipped rounds have no exit; invalid inputs apply no impulse", () => {
  const b = box("cover", [0, 0, 0]);
  b.tags = ["wood"];
  const p = player([b]);
  const spec = {
    origin: [-2, 0, 0],
    direction: [1, 0, 0],
    maxDistance: 10,
    energy: 10,
    momentum: 2,
    resistanceByTag: { wood: 20 },
  };
  const hit = fireRound(p, spec)[0];
  assert.equal(hit.energyOut, 0);
  assert.equal(hit.exit, null);
  assert.deepEqual(fireRound(p, { ...spec, energy: NaN }), []);
  assert.deepEqual(fireRound(p, { ...spec, resistanceByTag: { wood: -1 } }), []);
});
test("spatial filters include sensors and sort distance/name ties", () => {
  const a = box("a", [2, 0, 0]),
    b = box("b", [-2, 0, 0]),
    c = box("sensor", [0, 1, 0]);
  c.collider.is_sensor = true;
  c.collider.layer = 2;
  const p = player([b, a, c]);
  assert.deepEqual(overlapSphere(p, [0, 0, 0], 2), ["sensor", "a", "b"]);
  assert.deepEqual(overlapSphere(p, [0, 0, 0], 2, { layers: 1, exclude: "a" }), ["b"]);
  assert.deepEqual(overlapSphere(p, [0, 0, 0], -1), []);
});
test("vision and line of sight use solid layers, inclusive cones and target identity", () => {
  const a = box("target", [4, 0, 0], "static", [0.2, 0.2, 0.2]),
    gate = box("gate", [2, 0, 0], "static", [0.2, 0.5, 0.5]),
    side = box("side", [2, 2, 0], "static", [0.2, 0.2, 0.2]);
  gate.collider.layer = 4;
  const p = player([a, gate, side]);
  assert.equal(hasLineOfSight(p, [0, 0, 0], "target"), false);
  assert.equal(hasLineOfSight(p, [0, 0, 0], "target", { layers: 1 }), true);
  assert.deepEqual(visionCone(p, [0, 0, 0], [1, 0, 0], 5, 45, { layers: 1 }), ["side"]);
  assert.deepEqual(visionCone(p, [0, 0, 0], [1, 0, 0], 5, 45, { layers: 1, occluders: 0 }), [
    "side",
    "target",
  ]);
  assert.equal(hasLineOfSight(p, [0, 0, 0], "missing"), false);
});
test("interaction targeting follows local forward, tags, nearest ordering and occlusion", () => {
  const actor = box("actor", [0, 0, 0], "kinematic"),
    a = box("a", [0, 0, -2]),
    b = box("b", [0, 0, -4]);
  a.tags = ["usable"];
  b.tags = ["usable"];
  const p = player([actor, a, b]);
  assert.equal(interactionTarget(p, "actor", { range: 5, tag: "usable" }), "a");
  assert.equal(interactionTarget(p, "actor", { range: 5, tag: "missing" }), null);
});
test("grid A* routes around blocked cells, respects radius, and preserves previous surface on invalid input", () => {
  const p = player([], "2d"),
    surface = {
      kind: "grid",
      origin: [0, 0],
      size: [3, 3],
      cellSize: 1,
      blocked: [
        [1, 0],
        [1, 1],
      ],
    };
  assert.equal(configureNavigation(p, surface), true);
  const path = findPath(p, [0.5, 0.5, 0], [2.5, 0.5, 0], 0.4);
  assert.ok(path.length >= 6);
  assert.deepEqual(path.at(-1), [2.5, 0.5, 0]);
  assert.ok(path.some((x) => x[1] > 2));
  assert.equal(findPath(p, [0.5, 0.5, 0], [2.5, 0.5, 0], 0.6), null);
  assert.equal(configureNavigation(p, { ...surface, blocked: [[9, 0]] }), false);
  assert.deepEqual(findPath(p, [0.5, 0.5, 0], [2.5, 0.5, 0], 0.4), path);
  assert.equal(findPath(p, [-1, 0, 0], [1, 1, 0]), null);
});
test("mesh A* projects slopes and crosses shared edge midpoints with body height offset", () => {
  const p = player(),
    surface = {
      kind: "mesh",
      vertices: [
        [0, 0, 0],
        [2, 1, 0],
        [0, 0, 2],
        [2, 1, 2],
      ],
      triangles: [
        [0, 1, 2],
        [1, 3, 2],
      ],
    };
  assert.equal(configureNavigation(p, surface), true);
  const path = findPath(p, [0.2, 1.1, 0.2], [1.8, 8, 1.8], 0.2);
  assert.equal(path.length, 2);
  assert.deepEqual(path[0], [1, 1.5, 1]);
  close(path[1][1], 1.9);
  assert.equal(findPath(p, [0.2, 1.1, 0.2], [1.8, 8, 1.8], 2), null);
  assert.equal(configureNavigation(p, { ...surface, triangles: [[0, 1, 1]] }), false);
  assert.equal(
    configureNavigation(p, { kind: "grid", origin: [0, 0], size: [1, 1], cellSize: 1 }),
    false,
  );
});
test("navigation follows routes, stops, clears on configure and rejects dynamic movers", () => {
  const a = box("npc", [0.5, 0.5, 0], "kinematic", [0.1, 0.1, 0.1]),
    p = player([a], "2d");
  configureNavigation(p, { kind: "grid", origin: [0, 0], size: [4, 2], cellSize: 1 });
  assert.equal(setDestination(p, "npc", [3.5, 0.5, 0], { speed: 2, radius: 0.1 }), true);
  advance(p, 120);
  assert.equal(navigationStatus(p, "npc"), "arrived");
  close(a.transform.position[0], 3.5, 0.02);
  assert.equal(stopNavigation(p, "npc"), true);
  assert.equal(navigationStatus(p, "npc"), "idle");
  a.body.body_type = "dynamic";
  assert.equal(setDestination(p, "npc", [0, 0, 0], { speed: 2, radius: 0.1 }), false);
});
test("crowd steering reads a shared snapshot and is deterministic", () => {
  const execute = () => {
    const a = box("a", [0.5, 0.5, 0], "kinematic", [0.1, 0.1, 0.1]),
      b = box("b", [3.5, 0.5, 0], "kinematic", [0.1, 0.1, 0.1]),
      p = player([a, b], "2d");
    configureNavigation(p, { kind: "grid", origin: [0, 0], size: [4, 2], cellSize: 1 });
    setDestination(p, "a", [3.5, 0.5, 0], { speed: 1, radius: 0.2 });
    setDestination(p, "b", [0.5, 0.5, 0], { speed: 1, radius: 0.2 });
    advance(p, 70);
    return [a.transform.position, b.transform.position];
  };
  assert.deepEqual(execute(), execute());
});
function character(p = [0, 0.8, 0]) {
  return entity("hero", p, { shape: "capsule", radius: 0.3, half_height: 0.5 }, "kinematic");
}
test("character sweep prevents tunneling, slides along walls and reports floor support", () => {
  const hero = character(),
    wall = box("wall", [1, 1, 0], "static", [0.1, 2, 10]),
    p = player([hero, wall, floor()]);
  const r = moveCharacter(p, "hero", [5, 0, 2], { stepHeight: 0 });
  assert.ok(r.hitWall);
  assert.ok(r.position.x < 0.61);
  assert.ok(r.position.z > 1.9);
  assert.equal(r.grounded, true);
});
test("character capsule resize preserves feet and refuses blocked growth", () => {
  const hero = character(),
    ceiling = box("ceiling", [0, 2, 0], "static", [2, 0.1, 2]),
    p = player([hero, ceiling, floor()]);
  let r = moveCharacter(p, "hero", [0, 0, 0], { capsuleHalfHeight: 0.2 });
  close(r.position.y - 0.2 - 0.3, 0);
  assert.equal(r.capsuleHalfHeight, 0.2);
  r = moveCharacter(p, "hero", [0, 0, 0], { capsuleHalfHeight: 1 });
  assert.equal(r.capsuleHalfHeight, 0.2);
  r = moveCharacter(p, "hero", [0, 0, 0], { capsuleHalfHeight: 0.5 });
  assert.equal(r.capsuleHalfHeight, 0.5);
});
test("character steps up low ledges, stops at high ledges and reports ceilings", () => {
  const hero = character(),
    ledge = box("ledge", [1, 0.08, 0], "static", [0.5, 0.08, 2]),
    p = player([hero, ledge, floor()]);
  const r = moveCharacter(p, "hero", [1, 0, 0], { stepHeight: 0.21 });
  assert.ok(r.position.x > 0.9);
  assert.ok(r.position.y > 0.9);
  const ceiling = box("ceiling", [1, 2, 0], "static", [2, 0.1, 2]);
  p.entities.set("ceiling", ceiling);
  assert.ok(moveCharacter(p, "hero", [0, 2, 0]).hitCeiling);
});
test("character rejects invalid bodies and nonfinite displacements", () => {
  const p = player([sphere("dynamic", [0, 1, 0])]);
  assert.equal(moveCharacter(p, "dynamic", [1, 0, 0]), null);
  assert.equal(moveCharacter(p, "missing", [1, 0, 0]), null);
});
test("third-person acceleration, yaw, grounded jump edge and per-tick guard match SDK", () => {
  const hero = character(),
    p = player([hero, floor()], "3d", [0, -10, 0]);
  p.tick = 1;
  let r = moveThirdPerson(p, "hero", { forward: 1, yaw: 0 });
  assert.ok(r.velocity.z < 0);
  assert.ok(r.planarSpeed < 4);
  assert.equal(moveThirdPerson(p, "hero", { forward: 1 }), null);
  p.tick++;
  r = moveThirdPerson(p, "hero", { jump: true, yaw: Math.PI / 2 });
  assert.ok(r.velocity.y > 0);
  const y = r.velocity.y;
  p.tick++;
  r = moveThirdPerson(p, "hero", { jump: true });
  assert.ok(r.velocity.y < y);
});
test("third-person dodge starts grounded, respects cooldown and does not move twice during physics", () => {
  const hero = character(),
    p = player([hero, floor()]);
  p.tick = 1;
  const r = moveThirdPerson(p, "hero", { dodge: true, forward: 1, yaw: 0 });
  assert.equal(r.dodging, true);
  const before = [...hero.transform.position];
  stepPhysics(p);
  close(hero.transform.position[2], before[2]);
  assert.equal(moveThirdPerson(player([character()], "2d"), "hero", {}), null);
});
test("orbit camera resolves after physics, retracts its clearance sphere and supports lock heading", () => {
  const hero = character(),
    wall = box("wall", [0, 1, 2], "static", [4, 4, 0.1]),
    target = box("target", [3, 0.8, 0]),
    p = player([hero, wall, target]);
  p.tick = 1;
  const view = orbitCamera(p, "hero", {
    yaw: 0,
    pitch: 0,
    distance: 5,
    height: 0,
    radius: 0.3,
    response: 0,
  });
  assert.equal(view.locked, false);
  stepPhysics(p);
  assert.ok(p.camera.position[2] < 1.61);
  assert.ok(p.camera.position[2] > 1.5);
  p.tick++;
  const locked = orbitCamera(p, "hero", { lockTarget: "target", lockYawOffset: 0.5, response: 0 });
  close(locked.targetYaw, Math.PI / 2);
  close(locked.yaw, Math.PI / 2 + 0.5);
  assert.equal(locked.locked, true);
});
test("orbit smoothing and collision mask zero preserve requested arm", () => {
  const hero = character(),
    p = player([hero, box("wall", [0, 0, 2])]);
  p.tick = 1;
  orbitCamera(p, "hero", { yaw: 0, pitch: 0, height: 0, distance: 5, response: 1, layers: 0 });
  stepPhysics(p);
  close(p.camera.position[2], 5);
  p.tick++;
  const r = orbitCamera(p, "hero", {
    yaw: 1,
    pitch: 0,
    height: 0,
    distance: 5,
    response: 1,
    layers: 0,
  });
  assert.ok(r.yaw > 0 && r.yaw < 0.1);
  assert.equal(orbitCamera(p, "hero", { radius: 0 }), null);
});
test("impacts record incoming speed before restitution, recover and return isolated snapshots", () => {
  const a = sphere("a", [0, 0.55, 0]),
    p = player([a, floor()]);
  a.v = [0, -6, 0];
  a.body.restitution = 1;
  const api = p.physics.impacts;
  assert.equal(api.watch("a", { minSpeed: 2, recoveryTicks: 3 }), true);
  advance(p);
  let hit = api.get("a");
  assert.equal(hit.speed, 6);
  assert.equal(hit.tick, 1);
  assert.equal(hit.other, "floor");
  assert.ok(hit.normal[1] > 0.99);
  hit.point[0] = 999;
  assert.notEqual(api.get("a").point[0], 999);
  advance(p, 3);
  assert.equal(api.get("a"), null);
  assert.equal(api.stop("a"), true);
  assert.equal(api.stop("a"), false);
});
test("impacts reject sensors, missing entities, invalid speed and invalid animation flags", () => {
  const a = sphere("a", [0, 0, 0]),
    p = player([a]),
    api = p.physics.impacts;
  assert.equal(api.watch("missing", { minSpeed: 1, recoveryTicks: 2 }), false);
  assert.equal(api.watch("a", { minSpeed: 0, recoveryTicks: 2 }), false);
  assert.equal(api.watch("a", { minSpeed: 1, recoveryTicks: 0 }), false);
  assert.equal(api.watch("a", { minSpeed: 1, recoveryTicks: 2, parameter: "missing" }), false);
  a.collider.is_sensor = true;
  assert.equal(api.watch("a", { minSpeed: 1, recoveryTicks: 2 }), false);
});
test("factory adapters expose scalar WorldApi signatures without advancing the host tick", () => {
  const a = character(),
    p = player([a, floor()]);
  const methods = p.physics.apiMethods;
  assert.equal(methods.raycast(0, 4, 0, 0, -1, 0, 10, "hero").entity, "floor");
  assert.equal(methods.moveCharacter("hero", 0, 0, 0).grounded, true);
  p.physics.step();
  assert.equal(p.tick, 0);
  assert.deepEqual(
    Object.keys(methods).sort(),
    [
      "impacts",
      "moveCharacter",
      "moveThirdPerson",
      "orbitCamera",
      "raycast",
      "raycastAll",
      "fireRound",
      "overlapSphere",
      "visionCone",
      "hasLineOfSight",
      "interactionTarget",
      "configureNavigation",
      "findPath",
      "setDestination",
      "stopNavigation",
      "navigationStatus",
    ].sort(),
  );
});

// Real scene fixtures are exported by the local CLI; all assertions run against the current browser source.
const root = fileURLToPath(new URL("../../", import.meta.url)),
  cli = join(root, "target/debug/kardyn");
const canvas = () => ({
  width: 1280,
  height: 720,
  getContext: () => new Proxy({}, { get: () => () => {} }),
});
for (const name of ["bounce-2d", "platformer-2d", "stack-3d"])
  test(`real scene regression: ${name}`, { skip: !existsSync(cli) }, async () => {
    const dir = mkdtempSync(join(tmpdir(), "kardyn-physics-")),
      scenePath = join(root, "examples", name, "scene.toml"),
      replayPath = join(root, "examples", name, "replay.json");
    const originalFetch = globalThis.fetch,
      originalImage = globalThis.Image;
    try {
      execFileSync(cli, ["export", "--web", scenePath, "--out", dir], {
        cwd: root,
        env: { ...process.env, KARDYN_TELEMETRY: "0" },
        stdio: "pipe",
      });
      globalThis.fetch = async (url) => {
        try {
          return new Response(readFileSync(fileURLToPath(url)));
        } catch {
          return new Response(null, { status: 404 });
        }
      };
      globalThis.Image = class {
        set src(v) {
          queueMicrotask(() => this.onload?.());
        }
      };
      const desc = JSON.parse(readFileSync(join(dir, "scene.json"), "utf8")),
        p = new Player(desc, canvas(), pathToFileURL(dir + "/"));
      p.world.log = () => {};
      await p.load(name);
      const replay = existsSync(replayPath) ? JSON.parse(readFileSync(replayPath, "utf8")) : null,
        frames = new Map((replay?.frames ?? []).map((f) => [f.tick, f]));
      const ticks = 120;
      for (let tick = 1; tick <= ticks; tick++) {
        if (frames.has(tick)) {
          const keys = new Set(frames.get(tick).keys_down ?? []);
          p.pressed = new Set([...keys].filter((k) => !p.down.has(k)));
          p.released = new Set([...p.down].filter((k) => !keys.has(k)));
          p.down = keys;
        }
        p.step();
      }
      const native = JSON.parse(
        execFileSync(
          cli,
          [
            "inspect",
            scenePath,
            "--ticks",
            String(ticks),
            ...(replay ? ["--replay", replayPath] : []),
          ],
          {
            cwd: root,
            env: { ...process.env, KARDYN_TELEMETRY: "0" },
            encoding: "utf8",
            stdio: ["ignore", "pipe", "pipe"],
          },
        ),
      );
      assert.equal(p.entities.size, native.entities.length, "entity count matches native replay");
      for (const e of native.entities) {
        const actual = p.entities.get(e.name);
        assert.ok(actual, `${e.name} exists`);
        const distance = Math.hypot(...actual.transform.position.map((v, i) => v - e.position[i]));
        assert.ok(distance <= 2, `${e.name}: native position differs by ${distance}`);
      }
    } finally {
      globalThis.fetch = originalFetch;
      globalThis.Image = originalImage;
      rmSync(dir, { recursive: true, force: true });
    }
  });
test("character classifies walkable slopes and refuses to climb steep faces", () => {
  const gentle = entity("slope", [0, 0, 0], { shape: "plane", normal: [-0.5, Math.sqrt(0.75), 0] }),
    hero = character(),
    p = player([hero, gentle]);
  const walk = moveCharacter(p, "hero", [0.3, 0, 0], { maxSlopeDeg: 45, stepHeight: 0 });
  assert.equal(walk.grounded, true);
  assert.ok(walk.position.y > 0.8);
  assert.ok(walk.groundNormal.y > 0.8);
  const steep = entity("steep", [0, 0, 0], { shape: "plane", normal: [-Math.sqrt(0.75), 0.5, 0] }),
    other = character([-1, 0.8, 0]),
    q = player([other, steep]);
  const blocked = moveCharacter(q, "hero", [2, 0, 0], { maxSlopeDeg: 30, stepHeight: 0 });
  assert.equal(blocked.hitWall, true);
  assert.equal(blocked.grounded, false);
  close(blocked.position.y, 0.8);
});
test("impact flags synchronize with the animation API and clear after recovery or stop", () => {
  const a = sphere("a", [0, 0.55, 0]);
  a.animation = { machine: { parameters: { stunned: false } } };
  a.v = [0, -6, 0];
  const p = player([a, floor()]),
    flags = [];
  p.world.setAnimationParameter = (name, key, value) => flags.push([name, key, value]);
  assert.equal(
    p.physics.impacts.watch("a", { minSpeed: 2, recoveryTicks: 2, parameter: "stunned" }),
    true,
  );
  advance(p);
  assert.equal(a.animation.machine.parameters.stunned, true);
  assert.deepEqual(flags.at(-1), ["a", "stunned", true]);
  advance(p, 2);
  assert.equal(a.animation.machine.parameters.stunned, false);
  assert.equal(p.physics.impacts.stop("a"), true);
});
test("mesh rejects non-manifold edges and routes report unreachable until a valid reconfiguration", () => {
  const p = player(),
    bad = {
      kind: "mesh",
      vertices: [
        [0, 0, 0],
        [1, 0, 0],
        [0, 0, 1],
        [0, 0, -1],
        [2, 0, 1],
      ],
      triangles: [
        [0, 1, 2],
        [1, 0, 3],
        [0, 1, 4],
      ],
    };
  assert.equal(configureNavigation(p, bad), false);
  const a = box("npc", [0.5, 0.5, 0], "kinematic", [0.1, 0.1, 0.1]),
    q = player([a], "2d");
  configureNavigation(q, {
    kind: "grid",
    origin: [0, 0],
    size: [3, 1],
    cellSize: 1,
    blocked: [[1, 0]],
  });
  assert.equal(setDestination(q, "npc", [2.5, 0.5, 0], { speed: 1, radius: 0.1 }), false);
  assert.equal(navigationStatus(q, "npc"), "unreachable");
  assert.equal(q.physics.hasNavigationSurface(), true);
  configureNavigation(q, { kind: "grid", origin: [0, 0], size: [3, 1], cellSize: 1 });
  assert.equal(navigationStatus(q, "npc"), "idle");
});
test("2D raycasts follow Box2D by ignoring the shape containing the ray origin", () => {
  const p = player(
    [box("self", [0, 0, 0]), box("ground", [0, -0.6, 0], "static", [2, 0.1, 1])],
    "2d",
  );
  assert.equal(raycast(p, [0, -0.44, 0], [0, -1, 0], 0.14).entity, "ground");
});

test("3D revolute and fixed joints swing a pendulum through a sensor deterministically", () => {
  const runPendulum = () => {
    const pivot = box("gantry_pivot", [0, 4.35, 0], "static", [0.15, 0.15, 0.15]);
    const arm = box("pendulum_arm", [0.95, 4.35, 0], "dynamic", [0.85, 0.06, 0.06]);
    arm.body.mass = 1.2;
    const head = sphere("pendulum_head", [1.95, 4.35, 0], "dynamic", 0.28);
    head.body.mass = 3.5;
    const gate = entity(
      "sensor_gate",
      [0, 2.4, 0],
      { shape: "box", half_extents: [0.16, 0.45, 0.4], is_sensor: true },
      "static",
    );
    const p = player([pivot, arm, head, gate], "3d", [0, -9.81, 0]);
    p.scene.joints = [
      {
        name: "pendulum_hinge",
        kind: "revolute",
        entity_a: "gantry_pivot",
        entity_b: "pendulum_arm",
        anchor_a: [0, 4.35, 0],
        axis: [0, 0, 1],
      },
      {
        name: "pendulum_weld",
        kind: "fixed",
        entity_a: "pendulum_arm",
        entity_b: "pendulum_head",
        anchor_a: [1.8, 4.35, 0],
      },
    ];
    p.physics = createPhysicsEngine(p);
    let minX = Infinity;
    let maxX = -Infinity;
    let triggers = 0;
    for (let i = 0; i < 240; i++) {
      p.tick++;
      stepPhysics(p, (e) => {
        if (
          (e.entityA === "pendulum_head" && e.entityB === "sensor_gate") ||
          (e.entityB === "pendulum_head" && e.entityA === "sensor_gate")
        )
          triggers++;
      });
      const [hx, hy, hz] = head.transform.position;
      assert.ok(Number.isFinite(hx) && Number.isFinite(hy) && Number.isFinite(hz));
      const radius = Math.hypot(hx, hy - 4.35, hz);
      assert.ok(Math.abs(radius - 1.95) < 0.08, `pendulum radius drifted: ${radius}`);
      minX = Math.min(minX, hx);
      maxX = Math.max(maxX, hx);
    }
    return { minX, maxX, triggers, end: [...head.transform.position] };
  };
  const a = runPendulum();
  const b = runPendulum();
  assert.ok(a.minX < -0.75, `expected swing past -0.75, got ${a.minX}`);
  assert.ok(a.maxX > 0.75, `expected swing past 0.75, got ${a.maxX}`);
  assert.ok(a.triggers >= 1, `expected sensor_gate triggers, got ${a.triggers}`);
  assert.deepEqual(a, b);
});

test("3D and 2D distance joints keep dynamic bodies within configured bounds", () => {
  const anchor = box("anchor", [0, 4, 0], "static", [0.2, 0.2, 0.2]);
  const weight = sphere("weight", [0, 2, 0], "dynamic", 0.25);
  const p = player([anchor, weight], "3d", [0, -9.81, 0]);
  p.scene.joints = [
    {
      name: "tether",
      kind: "distance",
      entity_a: "anchor",
      entity_b: "weight",
      anchor_a: [0, 4, 0],
      anchor_b: [0, 2, 0],
      min_distance: 1.5,
      max_distance: 2.2,
    },
  ];
  p.physics = createPhysicsEngine(p);
  advance(p, 120);
  const dist3d = Math.hypot(
    weight.transform.position[0],
    weight.transform.position[1] - 4,
    weight.transform.position[2],
  );
  assert.ok(dist3d >= 1.45 && dist3d <= 2.3, `3D distance out of range: ${dist3d}`);

  const a2 = box("a2", [0, 3, 0], "static", [0.2, 0.2, 0.2]);
  const b2 = sphere("b2", [1.5, 3, 0], "dynamic", 0.25);
  const q = player([a2, b2], "2d", [0, -9.81, 0]);
  q.scene.joints = [
    {
      name: "hinge2d",
      kind: "revolute",
      entity_a: "a2",
      entity_b: "b2",
      anchor_a: [0, 3, 0],
      axis: [0, 0, 1],
    },
  ];
  q.physics = createPhysicsEngine(q);
  advance(q, 120);
  assert.equal(b2.transform.position[2], 0);
  const dist2d = Math.hypot(b2.transform.position[0], b2.transform.position[1] - 3);
  assert.ok(Math.abs(dist2d - 1.5) < 0.08, `2D revolute radius drifted: ${dist2d}`);
});

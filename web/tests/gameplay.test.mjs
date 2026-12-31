import test from "node:test";
import assert from "node:assert/strict";
import { createGameplayRuntime } from "../gameplay.mjs";

function fixture(mode = "2d", pathname = "/game/") {
  const player = {
    tick: 0,
    data: new Map(),
    base: { pathname },
    scene: { scene: { mode, scenes: ["next.toml"] }, joints: [] },
    navigation: { surface: {} },
    entities: new Map(),
    spawnEntity(s) {
      if (this.entities.has(s.name)) return false;
      this.entities.set(s.name, {
        name: s.name,
        tags: [...(s.tags ?? [])],
        parent: s.parent ?? null,
        transform: {
          position: [...(s.position ?? [0, 0, 0])],
          rotation_deg: [...(s.rotationDeg ?? [0, 0, 0])],
          scale: [1, 1, 1],
        },
        body: { body_type: s.bodyType ?? "dynamic" },
        collider: { layer: s.layer ?? 1, is_sensor: false },
        render: { color: s.color ?? [1, 1, 1, 1] },
        v: [...(s.linearVelocity ?? [0, 0, 0])],
        w: [0, 0, 0],
        health: s.health,
      });
      return true;
    },
  };
  player.spawnEntity({ name: "hero", bodyType: "kinematic" });
  player.spawnEntity({ name: "enemy", position: [2, 0, 0], tags: ["enemy"] });
  const runtime = createGameplayRuntime(player),
    api = runtime.api;
  player.world = { ...api, hasLineOfSight: () => true, isPaused: () => false };
  const step = (paused = false) => {
    player.tick++;
    runtime.step(1 / 60, paused);
  };
  const despawn = (n) => {
    runtime.onDespawn(n);
    player.entities.delete(n);
  };
  return { player, runtime, api, step, despawn };
}
const catalog = (capacity = 2) => ({
  capacity,
  items: {
    cell: { maxStack: 4 },
    blade: { slot: "hand", modifiers: { meleeDamage: 3 } },
    dagger: { maxStack: 2, slot: "hand", modifiers: { meleeDamage: 1 } },
    vest: { slot: "armor", modifiers: { meleeArmor: 4, meleeDamage: -1 } },
  },
});
const burn = () => ({
  id: "burn",
  durationTicks: 4,
  maxStacks: 2,
  pulse: { intervalTicks: 2, damage: 3 },
  modifiers: { guard: -2 },
});
const attack = (extra = {}) => ({ hitbox: { range: 3, halfAngleDeg: 180 }, damage: 4, ...extra });

test("runtime exports the complete integration surface", () => {
  const { api, runtime } = fixture();
  assert.deepEqual(Object.keys(runtime).sort(), [
    "api",
    "attachNetwork",
    "copyInventory",
    "getDebugPrimitives",
    "onDespawn",
    "step",
  ]);
  for (const key of [
    "components",
    "events",
    "pools",
    "inventory",
    "abilities",
    "i18n",
    "debug",
    "network",
    "setHealth",
    "damage",
    "combatState",
    "startMelee",
    "interactionTarget",
    "configureNpc",
    "stopNpc",
    "npcState",
    "saveSlot",
    "loadSlot",
    "loadSlotStatus",
    "setPersistent",
    "preloadScene",
    "setParent",
  ])
    assert.ok(api[key]);
});
test("components copy values, sort queries and clean despawned generations", () => {
  const {
    api: { components: c },
    despawn,
    player,
  } = fixture();
  const value = { nested: [1, null, false] };
  assert.ok(c.set("hero", "stats", value));
  value.nested[0] = 9;
  const read = c.get("hero", "stats");
  read.nested[0] = 8;
  assert.equal(c.get("hero", "stats").nested[0], 1);
  assert.ok(c.set("hero", "active", false));
  assert.ok(c.set("enemy", "stats", 0));
  assert.deepEqual(c.query("stats"), ["enemy", "hero"]);
  assert.deepEqual(c.query("active", "stats"), ["hero"]);
  assert.deepEqual(c.keys("hero"), ["active", "stats"]);
  assert.ok(c.has("hero", "active"));
  assert.deepEqual(c.query(), []);
  assert.deepEqual(c.query(...Array(17).fill("stats")), []);
  assert.ok(c.remove("hero", "active"));
  assert.equal(c.remove("hero", "active"), false);
  despawn("hero");
  player.spawnEntity({ name: "hero" });
  assert.equal(c.get("hero", "stats"), null);
});
test("component validation matches JSON byte, depth and name limits", () => {
  const {
    api: { components: c },
  } = fixture();
  const cycle = {};
  cycle.self = cycle;
  for (const v of [
    null,
    undefined,
    NaN,
    Infinity,
    { bad: undefined },
    [() => {}],
    1n,
    cycle,
    "a".repeat(4095),
    "é".repeat(2048),
  ])
    assert.equal(c.set("hero", "x", v), false);
  assert.ok(c.set("hero", "x", "a".repeat(4094)));
  assert.ok(
    c.set(
      "hero",
      "depth",
      Array.from({ length: 1 }, () => 1),
    ),
  );
  assert.equal(
    c.set(
      "hero",
      "depth",
      Array.from({ length: 17 }).reduce((a) => [a], 0),
    ),
    false,
  );
  for (const key of ["", " ", "\n", "é".repeat(65)]) assert.equal(c.set("hero", key, 1), false);
  assert.equal(c.set("missing", "x", 1), false);
});
test("component per-entity and global limits permit replacement and reclaimed capacity", () => {
  const {
    api: { components: c },
    player,
    despawn,
  } = fixture();
  for (let n = 0; n < 128; n++) {
    const name = `e${n}`;
    player.spawnEntity({ name });
    for (let k = 0; k < 64; k++) assert.ok(c.set(name, `${k}`, 1));
  }
  assert.equal(c.set("hero", "x", 1), false);
  assert.ok(c.set("e0", "0", 2));
  assert.equal(c.set("e0", "extra", 1), false);
  despawn("e1");
  assert.ok(c.set("hero", "x", 1));
});
test("events deliver next tick in emission order with non-destructive detached reads", () => {
  const {
    api: { events: e },
    step,
  } = fixture();
  const payload = { x: 1 };
  assert.ok(e.emit("a", payload));
  payload.x = 2;
  assert.ok(e.emit("b"));
  assert.deepEqual(e.read(), []);
  step();
  assert.deepEqual(e.read(), [
    { tick: 0, topic: "a", payload: { x: 1 } },
    { tick: 0, topic: "b", payload: null },
  ]);
  e.read()[0].payload.x = 8;
  assert.equal(e.read("a")[0].payload.x, 1);
  assert.ok(e.emit("reply", true));
  assert.deepEqual(e.read("reply"), []);
  step(true);
  assert.deepEqual(
    e.read().map((x) => x.topic),
    ["reply"],
  );
  step();
  assert.deepEqual(e.read(), []);
});
test("events enforce per-tick count and payload validation", () => {
  const {
    api: { events: e },
    step,
  } = fixture();
  assert.equal(e.emit("", 1), false);
  assert.equal(e.emit("bad", { x: NaN }), false);
  for (let i = 0; i < 256; i++) assert.ok(e.emit("tick", i));
  assert.equal(e.emit("overflow"), false);
  step();
  assert.equal(e.read().length, 256);
  assert.ok(e.emit("next"));
});
test("pools enforce capacities, reuse slots, reset templates and reject stale leases", () => {
  const {
    api: { pools: p, components, setHealth, combatState },
    player,
  } = fixture();
  assert.ok(
    p.create("shots", {
      capacity: 2,
      prewarm: 2,
      template: { position: [1, 2, 0], health: 7, linearVelocity: [3, 0, 0], scale: [2, 2, 2] },
    }),
  );
  assert.equal(p.acquire("missing"), null);
  const a = p.acquire("shots", { position: [4, 0, 0], health: 3 });
  assert.equal(a, "shots#0v1");
  const b = p.acquire("shots");
  assert.equal(b, "shots#1v1");
  assert.equal(p.acquire("shots"), null);
  components.set(a, "x", 1);
  setHealth(a, 0);
  assert.equal(combatState(a).health, 0);
  assert.ok(p.release(a));
  assert.equal(p.release(a), false);
  assert.equal(p.poolOf(a), null);
  assert.equal(p.isActive(a), false);
  const c = p.acquire("shots");
  assert.equal(c, "shots#0v2");
  assert.deepEqual(player.entities.get(c).transform.position, [1, 2, 0]);
  assert.deepEqual(player.entities.get(c).v, [3, 0, 0]);
  assert.deepEqual(player.entities.get(c).transform.scale, [2, 2, 2]);
  assert.equal(combatState(c).health, 7);
  assert.equal(components.get(c, "x"), null);
  assert.equal(p.poolOf(c), "shots");
  assert.ok(p.isActive(c));
  assert.deepEqual(p.stats("shots"), {
    capacity: 2,
    active: 2,
    available: 0,
    peakActive: 2,
    acquires: 3,
    releases: 1,
    reused: 1,
  });
  assert.equal(p.release("hero"), false);
  assert.equal(p.releaseAll("shots"), 2);
  assert.equal(p.releaseAll("shots"), 0);
  assert.ok(p.destroy("shots"));
  assert.equal(p.destroy("shots"), false);
  assert.equal(p.stats("shots"), null);
  assert.ok(p.create("shots", { capacity: 1 }));
  assert.notEqual(p.acquire("shots"), a);
  assert.deepEqual(p.list(), ["shots"]);
});
test("pool invalid requests are atomic and direct despawn frees a slot", () => {
  const {
    api: { pools: p },
    despawn,
  } = fixture();
  for (const [name, spec] of [
    ["bad#x", { capacity: 1 }],
    [" bad", { capacity: 1 }],
    ["x", { capacity: 0 }],
    ["x", { capacity: 4097 }],
    ["x", { capacity: 2, prewarm: 3 }],
    ["x", { capacity: 1, template: { radius: NaN } }],
    ["x", { capacity: 1, unknown: 2 }],
  ])
    assert.equal(p.create(name, spec), false);
  assert.ok(p.create("x", { capacity: 1 }));
  for (const overrides of [
    { unknown: 1 },
    { health: 1.5 },
    { scale: [0, 1, 1] },
    { position: [Infinity, 0, 0] },
  ])
    assert.equal(p.acquire("x", overrides), null);
  const n = p.acquire("x");
  despawn(n);
  assert.equal(p.stats("x").available, 1);
  assert.ok(p.acquire("x"));
});
test("inventory stacks are compact, sorted and capacity failures are atomic", () => {
  const {
    api: { inventory: i },
  } = fixture();
  assert.ok(i.configure("bag", catalog()));
  assert.ok(i.configure("bag", catalog()));
  assert.equal(i.configure("bag", catalog(3)), false);
  assert.ok(i.add("bag", "cell", 7));
  assert.deepEqual(i.inspect("bag").stacks, [
    { item: "cell", count: 4 },
    { item: "cell", count: 3 },
  ]);
  const before = i.inspect("bag");
  assert.equal(i.add("bag", "blade"), false);
  assert.deepEqual(i.inspect("bag"), before);
  for (const count of [0, -1, 1.5, 0xffffffff]) {
    assert.equal(i.add("bag", "cell", count), false);
    assert.equal(i.remove("bag", "cell", count), false);
  }
  assert.ok(i.remove("bag", "cell", 3));
  assert.equal(i.count("bag", "cell"), 4);
  i.inspect("bag").stacks[0].count = 0;
  assert.equal(i.count("bag", "cell"), 4);
  assert.equal(i.add("bag", "unknown"), false);
  assert.equal(i.inspect("missing"), null);
});
test("equipment swaps consume incoming stack before returning old equipment", () => {
  const {
    api: { inventory: i },
  } = fixture();
  i.configure("hero", catalog(1));
  i.add("hero", "blade");
  assert.equal(i.equip("hero", "armor", "blade"), false);
  assert.ok(i.equip("hero", "hand", "blade"));
  assert.equal(i.count("hero", "blade"), 0);
  i.add("hero", "dagger", 2);
  assert.equal(i.equip("hero", "hand", "dagger"), false);
  assert.equal(i.unequip("hero", "hand"), false);
  i.remove("hero", "dagger");
  assert.ok(i.equip("hero", "hand", "dagger"));
  assert.equal(i.equipped("hero", "hand"), "dagger");
  assert.equal(i.count("hero", "blade"), 1);
  assert.equal(i.modifier("hero", "meleeDamage"), 1);
  assert.equal(i.equip("hero", "hand", "dagger"), false);
});
test("inventory transfers honor destination catalog and modifiers aggregate worn items", () => {
  const {
    api: { inventory: i },
  } = fixture();
  i.configure("hero", catalog(3));
  i.configure("stash", { capacity: 1, items: { cell: { maxStack: 1 } } });
  i.add("hero", "cell", 2);
  const before = i.inspect("hero");
  assert.equal(i.transfer("hero", "stash", "cell", 2), false);
  assert.deepEqual(i.inspect("hero"), before);
  assert.ok(i.transfer("hero", "stash", "cell"));
  assert.equal(i.count("hero", "cell"), 1);
  assert.equal(i.transfer("hero", "hero", "cell"), false);
  for (const [slot, item] of [
    ["hand", "blade"],
    ["armor", "vest"],
  ]) {
    i.add("hero", item);
    i.equip("hero", slot, item);
  }
  assert.equal(i.modifier("hero", "meleeDamage"), 2);
  assert.equal(i.modifier("hero", "meleeArmor"), 4);
  assert.ok(i.unequip("hero", "armor"));
  assert.equal(i.modifier("hero", "meleeArmor"), 0);
});
test("inventory catalog validation is strict and independent of live entity ownership", () => {
  const {
    api: { inventory: i },
  } = fixture();
  for (const c of [
    { capacity: 0, items: { a: {} } },
    { capacity: 257, items: { a: {} } },
    { capacity: 1, items: {} },
    { capacity: 1, items: { a: { maxStack: 0 } } },
    { capacity: 1, items: { a: { modifiers: { x: 1000001 } } } },
    { capacity: 1, items: { a: { unknown: true } } },
  ])
    assert.equal(i.configure("bag", c), false);
  assert.ok(i.configure("not-an-entity", catalog()));
  assert.equal(i.count("missing", "x"), 0);
  assert.equal(i.equipped("missing", "hand"), null);
});
test("effects preserve pulse schedules, cap stacks and expire after final-tick damage", () => {
  const { api: a, step } = fixture();
  a.setHealth("hero", 50);
  assert.ok(a.abilities.apply("hero", burn()));
  step();
  assert.equal(a.abilities.status("hero", "burn").nextPulseTicks, 1);
  assert.ok(a.abilities.apply("hero", burn()));
  assert.ok(a.abilities.apply("hero", burn()));
  assert.equal(a.abilities.modifier("hero", "guard"), -4);
  const active = a.abilities.status("hero", "burn");
  active.spec.modifiers.guard = 99;
  for (const hp of [44, 44, 38, 38]) {
    step();
    assert.equal(a.combatState("hero").health, hp);
  }
  assert.equal(a.abilities.status("hero", "burn"), null);
  assert.equal(a.abilities.modifier("hero", "guard"), 0);
});
test("abilities count cast tick, reject redefinitions and silence, and pause timers", () => {
  const { api: a, step } = fixture();
  a.setHealth("hero", 20);
  const spec = { cooldownTicks: 3, damage: 1 };
  assert.ok(a.abilities.define("hero", "self", spec));
  assert.equal(a.abilities.cast("hero", "self"), "hero");
  assert.equal(a.abilities.cooldown("hero", "self"), 3);
  assert.ok(a.abilities.define("hero", "self", spec));
  assert.equal(a.abilities.define("hero", "self", { ...spec, cooldownTicks: 0 }), false);
  step(true);
  assert.equal(a.abilities.cooldown("hero", "self"), 3);
  assert.equal(a.abilities.cast("hero", "self"), null);
  step();
  assert.equal(a.abilities.cooldown("hero", "self"), 2);
  step();
  step();
  assert.ok(a.abilities.apply("hero", { id: "quiet", durationTicks: 2, silence: true }));
  assert.equal(a.abilities.cast("hero", "self"), null);
  assert.ok(a.abilities.remove("hero", "quiet"));
  assert.equal(a.abilities.cast("hero", "self"), "hero");
  assert.equal(a.abilities.cooldown("missing", "x"), null);
  assert.equal(a.abilities.remove("hero", "missing"), false);
});
test("effect conflicts and invalid effects leave state intact; death resets cooldowns", () => {
  const { api: a } = fixture();
  assert.equal(a.abilities.apply("hero", burn()), false);
  a.setHealth("hero", 10);
  assert.ok(a.abilities.apply("hero", burn()));
  for (const e of [
    { ...burn(), durationTicks: 0 },
    { ...burn(), maxStacks: 0 },
    { ...burn(), durationTicks: 8 },
    { ...burn(), pulse: { intervalTicks: 5, damage: 3 } },
    { ...burn(), modifiers: { x: -2147483648 } },
  ])
    assert.equal(a.abilities.apply("hero", e), false);
  assert.equal(a.abilities.status("hero", "burn").remainingTicks, 4);
  a.abilities.define("hero", "hurt", { damage: 1, cooldownTicks: 10 });
  a.abilities.cast("hero", "hurt");
  a.setHealth("hero", 0);
  assert.equal(a.abilities.cooldown("hero", "hurt"), 0);
  assert.equal(a.abilities.status("hero", "burn"), null);
  assert.equal(a.abilities.cast("hero", "hurt"), null);
});
test("TargetArc uses local facing, inclusive range, tags, layers, visibility and name ties", () => {
  const { api: a, player } = fixture();
  player.spawnEntity({ name: "ant", position: [2, 0, 0], tags: ["enemy"] });
  assert.equal(a.interactionTarget("hero", { range: 2, halfAngleDeg: 0, tag: "enemy" }), "ant");
  player.world.hasLineOfSight = (_, n) => n !== "ant";
  assert.equal(a.interactionTarget("hero", { range: 2, halfAngleDeg: 0, tag: "enemy" }), "enemy");
  assert.equal(a.interactionTarget("hero", { range: 2, layers: 2 }), null);
  player.entities.get("hero").transform.rotation_deg[2] = 180;
  assert.equal(a.interactionTarget("hero", { range: 2 }), null);
  assert.equal(a.interactionTarget("hero", { range: 2, direction: [1, 0, 0] }), "enemy");
  assert.equal(a.interactionTarget("hero", { range: 0 }), null);
  assert.equal(a.interactionTarget("hero", { range: 2, direction: [0, 0, 1] }), null);
});
test("targeted abilities skip ineligible targets and apply effects atomically before damage", () => {
  const { api: a, player } = fixture();
  player.spawnEntity({ name: "closer", position: [1, 0, 0], tags: ["enemy"] });
  a.setHealth("enemy", 10);
  const spec = { cooldownTicks: 2, target: { range: 3, tag: "enemy" }, damage: 2, effect: burn() };
  assert.ok(a.abilities.define("hero", "fire", spec));
  assert.equal(a.abilities.cast("hero", "fire"), "enemy");
  assert.equal(a.combatState("enemy").health, 8);
  a.abilities.define("hero", "conflict", { ...spec, effect: { ...burn(), durationTicks: 6 } });
  assert.equal(a.abilities.cast("hero", "conflict"), null);
  assert.equal(a.combatState("enemy").health, 8);
  assert.equal(a.abilities.cooldown("hero", "conflict"), 0);
});
test("3D local -Z targeting and explicit direction resolve correctly", () => {
  const { api: a, player } = fixture("3d");
  player.entities.get("enemy").transform.position = [0, 0, -2];
  assert.equal(a.interactionTarget("hero", { range: 3 }), "enemy");
  player.entities.get("hero").transform.rotation_deg = [0, 90, 0];
  assert.equal(a.interactionTarget("hero", { range: 3 }), null);
  assert.equal(a.interactionTarget("hero", { range: 3, direction: [0, 0, -1] }), "enemy");
});
test("melee advances windup, active and recovery and strikes each target once", () => {
  const { api: a, step, player } = fixture();
  a.setHealth("enemy", 20);
  assert.ok(
    a.startMelee(
      "hero",
      attack({ windupTicks: 1, activeTicks: 2, recoveryTicks: 1, knockback: 3 }),
    ),
  );
  assert.equal(a.combatState("hero").phase, "windup");
  assert.equal(a.startMelee("hero", attack()), false);
  step();
  assert.equal(a.combatState("hero").phase, "active");
  assert.equal(a.combatState("enemy").health, 20);
  step();
  assert.deepEqual(a.combatState("hero").hits, [{ target: "enemy", damage: 4, remaining: 16 }]);
  assert.equal(player.entities.get("enemy").v[0], 3);
  step();
  assert.equal(a.combatState("hero").phase, "recovery");
  assert.deepEqual(a.combatState("hero").hits, []);
  assert.equal(a.combatState("enemy").health, 16);
  step();
  assert.equal(a.combatState("hero").phase, "idle");
});
test("melee modifiers, armor and simultaneous lethal hits match native order", () => {
  const { api: a, step } = fixture();
  a.setHealth("hero", 5);
  a.setHealth("enemy", 5);
  a.abilities.apply("hero", { id: "power", durationTicks: 1, modifiers: { meleeDamage: 3 } });
  a.abilities.apply("enemy", { id: "armor", durationTicks: 1, modifiers: { meleeArmor: 1 } });
  a.startMelee("hero", attack({ damage: 3 }));
  a.startMelee("enemy", attack({ damage: 5 }));
  step();
  assert.equal(a.combatState("hero").health, 0);
  assert.equal(a.combatState("enemy").health, 0);
  assert.equal(a.combatState("hero").hits[0].damage, 5);
  assert.equal(a.combatState("enemy").hits[0].damage, 5);
});
test("combat validates integer damage and health, clamps damage and supports pause", () => {
  const { api: a, step } = fixture();
  assert.equal(a.damage("hero", 1), null);
  assert.equal(a.setHealth("hero", -1), false);
  assert.equal(a.setHealth("hero", 2.5), false);
  assert.ok(a.setHealth("hero", 2));
  assert.equal(a.damage("hero", 99), 2);
  assert.equal(a.damage("hero", 1), 0);
  assert.equal(a.damage("hero", Infinity), null);
  assert.equal(a.startMelee("hero", attack()), false);
  assert.equal(a.combatState("missing"), null);
  a.setHealth("hero", 10);
  assert.equal(a.startMelee("hero", attack({ activeTicks: 0 })), false);
  assert.ok(a.startMelee("hero", attack()));
  step(true);
  assert.equal(a.combatState("hero").phase, "active");
  assert.ok(a.setHealth("hero", 3));
  assert.equal(a.damage("hero", 1), 1);
});

test("NPC validation requires a solid kinematic root and navigation surface", () => {
  const { api: a, player } = fixture();
  const spec = { speed: 2, radius: 0.3 };
  assert.equal(a.configureNpc("enemy", spec), false);
  assert.equal(a.configureNpc("missing", spec), false);
  player.navigation.surface = null;
  assert.equal(a.configureNpc("hero", spec), false);
  player.navigation.surface = {};
  for (const extra of [
    { speed: 0 },
    { radius: NaN },
    { follow: "hero" },
    { patrol: [[Infinity, 0, 0]] },
    { sight: { range: 4 } },
    { attack: attack() },
    { unknown: 1 },
  ])
    assert.equal(a.configureNpc("hero", { ...spec, ...extra }), false);
  assert.ok(a.configureNpc("hero", spec));
  const before = a.npcState("hero");
  assert.equal(a.configureNpc("hero", { ...spec, speed: -1 }), false);
  assert.deepEqual(a.npcState("hero"), before);
  assert.ok(a.stopNpc("hero"));
  assert.equal(a.stopNpc("hero"), false);
  assert.equal(a.npcState("hero"), null);
});
test("NPC idle, patrol, follow and return decisions use home and waypoint state", () => {
  const { api: a, step, player } = fixture();
  const spec = { speed: 6, radius: 0.3 };
  a.configureNpc("hero", spec);
  step();
  assert.equal(a.npcState("hero").mode, "idle");
  player.entities.get("hero").transform.position[0] = 1;
  step();
  assert.equal(a.npcState("hero").mode, "return");
  assert.ok(player.entities.get("hero").transform.position[0] < 1);
  a.configureNpc("hero", {
    ...spec,
    patrol: [
      [1, 0, 0],
      [2, 0, 0],
    ],
  });
  player.entities.get("hero").transform.position = [1, 0, 0];
  step();
  assert.equal(a.npcState("hero").mode, "patrol");
  assert.equal(a.npcState("hero").waypoint, 1);
  a.configureNpc("hero", { ...spec, follow: "enemy", followDistance: 0.5 });
  step();
  assert.equal(a.npcState("hero").mode, "follow");
  const copy = a.npcState("hero");
  copy.waypoint = 99;
  assert.equal(a.npcState("hero").waypoint, 0);
});
test("NPC sight, memory, guard, chase and retreat do not read hidden new positions", () => {
  const { api: a, step, player } = fixture();
  a.setHealth("hero", 10);
  a.setHealth("enemy", 10);
  const spec = {
    speed: 3,
    radius: 0.3,
    sight: { range: 5, tag: "enemy", halfAngleDeg: 180 },
    followDistance: 1,
    memoryTicks: 2,
    retreatHealth: 2,
  };
  assert.ok(a.configureNpc("hero", spec));
  step();
  assert.equal(a.npcState("hero").mode, "chase");
  assert.equal(a.npcState("hero").target, "enemy");
  player.world.hasLineOfSight = () => false;
  player.entities.get("enemy").transform.position = [50, 0, 0];
  step();
  assert.equal(a.npcState("hero").mode, "search");
  assert.deepEqual(a.npcState("hero").lastSeen, [2, 0, 0]);
  assert.equal(a.npcState("hero").memoryTicks, 1);
  step();
  assert.equal(a.npcState("hero").mode, "search");
  step();
  assert.equal(a.npcState("hero").target, null);
  assert.equal(a.npcState("hero").mode, "return");
  player.world.hasLineOfSight = () => true;
  player.entities.get("enemy").transform.position = [0.5, 0, 0];
  step();
  assert.equal(a.npcState("hero").mode, "guard");
  a.setHealth("hero", 2);
  step();
  assert.equal(a.npcState("hero").mode, "retreat");
  assert.equal(a.npcState("hero").target, null);
  a.setHealth("hero", 0);
  assert.equal(a.npcState("hero").mode, "defeated");
  step();
  assert.equal(a.npcState("hero").cooldownTicks, 0);
});
test("NPC commits to attacks and waits cooldown ticks after recovery", () => {
  const { api: a, step, player } = fixture();
  a.setHealth("hero", 10);
  a.setHealth("enemy", 100);
  assert.ok(
    a.configureNpc("hero", {
      speed: 1,
      radius: 0.3,
      sight: { range: 5, tag: "enemy", halfAngleDeg: 180 },
      attack: attack({ windupTicks: 1, recoveryTicks: 1 }),
      cooldownTicks: 2,
    }),
  );
  step();
  assert.equal(a.npcState("hero").mode, "attack");
  assert.equal(a.npcState("hero").cooldownTicks, 2);
  player.entities.get("enemy").transform.position = [2, 1, 0];
  const facing = [...player.entities.get("hero").transform.rotation_deg];
  step();
  assert.deepEqual(player.entities.get("hero").transform.rotation_deg, facing);
  step();
  assert.equal(a.combatState("hero").phase, "idle");
  step();
  assert.equal(a.npcState("hero").mode, "guard");
  assert.equal(a.npcState("hero").cooldownTicks, 1);
  step();
  assert.equal(a.npcState("hero").mode, "guard");
  step();
  assert.equal(a.npcState("hero").mode, "attack");
});
test("NPC memory rejects a despawned target with a recycled name", () => {
  const { api: a, step, player, despawn } = fixture();
  a.setHealth("enemy", 10);
  a.configureNpc("hero", {
    speed: 1,
    radius: 0.3,
    sight: { range: 5, tag: "enemy" },
    memoryTicks: 10,
  });
  step();
  despawn("enemy");
  player.spawnEntity({ name: "enemy", position: [100, 0, 0] });
  a.setHealth("enemy", 10);
  step();
  assert.equal(a.npcState("hero").target, null);
});
test("i18n normalizes locales and follows exact, language, fallback and literal chain", () => {
  const {
    api: { i18n: i },
  } = fixture();
  assert.equal(i.locale(), "en");
  assert.ok(
    i.configure({
      locale: "ES-mx",
      fallback: "en",
      catalogs: {
        "es-MX": { region: "México" },
        es: { hello: "¡Hola {name}! {missing}", empty: "" },
        en: { fallback: "日本語 🦊", hello: "Hi" },
      },
    }),
  );
  assert.equal(i.locale(), "es-mx");
  assert.equal(i.t("region"), "México");
  assert.equal(i.t("empty"), "");
  assert.equal(i.t("fallback"), "日本語 🦊");
  assert.equal(i.t("hello", { name: "علي {missing}", missing: "✓" }), "¡Hola علي {missing}! ✓");
  assert.equal(i.t("hello", { name: "你" }), "¡Hola 你! {missing}");
  assert.equal(i.t("absent {name}", { name: "x" }), "absent {name}");
  assert.ok(i.setLocale("fr-CA"));
  assert.equal(i.t("hello"), "Hi");
});
test("i18n configuration, parameters and output bounds preserve prior state", () => {
  const {
    api: { i18n: i },
  } = fixture();
  i.configure({ locale: "fr", fallback: "en", catalogs: { fr: { key: "{a}".repeat(9) } } });
  for (const locale of [
    "",
    "e",
    "en_US",
    "en-",
    "en--US",
    " español",
    "中文",
    "en-" + "a".repeat(9),
  ])
    assert.equal(i.setLocale(locale), false);
  for (const c of [
    null,
    [],
    { locale: "en", fallback: "en", catalogs: { EN: {}, en: {} } },
    { locale: "en", fallback: "en", catalogs: { en: { x: 3 } } },
    { locale: "en", fallback: "en", catalogs: {}, other: 0 },
    { locale: "en", fallback: "en", catalogs: { en: { x: "a".repeat(8193) } } },
  ])
    assert.equal(i.configure(c), false);
  assert.equal(i.locale(), "fr");
  assert.equal(i.t("key", { a: "a".repeat(8192) }), "key");
  assert.equal(i.t("key", { a: 42 }), "key");
  assert.equal(
    i.t("key", Object.fromEntries(Array.from({ length: 65 }, (_, n) => [`p${n}`, "x"]))),
    "key",
  );
  assert.equal(i.t("key", { a: "🦊" }), "🦊".repeat(9));
});
test("hierarchy rejects cycles, dynamic children and missing parents", () => {
  const { api: a, player } = fixture();
  player.spawnEntity({ name: "child", bodyType: "kinematic" });
  assert.ok(a.setParent("child", "hero", "hand"));
  assert.equal(player.entities.get("child").parent_bone, "hand");
  assert.equal(a.setParent("hero", "child"), false);
  assert.equal(a.setParent("hero", "hero"), false);
  assert.equal(a.setParent("enemy", "hero"), false);
  assert.equal(a.setParent("child", "missing"), false);
  assert.equal(a.setParent("child", "hero", " "), false);
  assert.ok(a.setParent("child", null));
  assert.equal(player.entities.get("child").parent_bone, null);
});
test("persistent entities are scene roots, exclude runtime spawns and pooled leases", () => {
  const { api: a, player, despawn } = fixture();
  assert.ok(a.setPersistent("hero", true));
  assert.ok(player.persistentEntities.has("hero"));
  assert.ok(a.setPersistent("hero", false));
  player.spawnEntity({ name: "runtime" });
  assert.equal(a.setPersistent("runtime", true), false);
  a.pools.create("x", { capacity: 1 });
  assert.equal(a.setPersistent(a.pools.acquire("x"), true), false);
  player.entities.get("hero").parent = "enemy";
  assert.equal(a.setPersistent("hero", true), false);
  player.entities.get("hero").parent = null;
  player.scene.joints.push({ entity_a: "hero", entity_b: "enemy" });
  assert.equal(a.setPersistent("hero", true), false);
  player.scene.joints = [];
  despawn("hero");
  player.spawnEntity({ name: "hero" });
  assert.equal(a.setPersistent("hero", true), false);
});
test("preload accepts only declared relative paths and one pending scene", () => {
  const { api: a, player } = fixture();
  let prepared = null;
  player.preloadSceneAssets = (path) => {
    prepared = path;
  };
  assert.equal(a.preloadScene("../unknown"), false);
  assert.equal(a.preloadScene("/next.toml"), false);
  assert.ok(a.preloadScene("next.toml"));
  assert.equal(prepared, "next.toml");
  assert.ok(a.preloadScene("next.toml"));
  player.scene.scene.scenes.push("other.toml");
  assert.equal(a.preloadScene("other.toml"), false);
});
test("debug primitives are copied and invalid draws leave overlay data intact", () => {
  const {
    api: { debug: d },
    runtime,
  } = fixture();
  const from = [0, 0, 0];
  d.line(from, [1, 0, 0]);
  from[0] = 9;
  d.box();
  d.sphere();
  assert.deepEqual(
    runtime.getDebugPrimitives().map((p) => p.kind),
    ["line", "box", "sphere"],
  );
  assert.equal(runtime.getDebugPrimitives()[0].from[0], 0);
  runtime.getDebugPrimitives()[0].from[0] = 8;
  assert.equal(runtime.getDebugPrimitives()[0].from[0], 0);
  d.line([NaN, 0, 0], [1, 1, 1]);
  d.sphere([0, 0, 0], 0);
  assert.equal(runtime.getDebugPrimitives().length, 3);
  d.clear();
  assert.deepEqual(runtime.getDebugPrimitives(), []);
});
test("network defaults offline, validates snapshots and copies adapter inputs and output", () => {
  const {
    api: { network: n },
    runtime,
    player,
  } = fixture();
  player.tick = 42;
  assert.deepEqual(n.snapshot(), { online: false, tick: 42, localPlayerId: null, players: [] });
  assert.equal(n.submitInput({ buttons: 1, axes: [0, 0] }), false);
  const snapshot = {
    online: true,
    tick: 8,
    localPlayerId: 2,
    players: [{ playerId: 2, input: { buttons: 1, axes: [0.5, -1] } }],
  };
  let sent;
  runtime.attachNetwork({
    snapshot: () => snapshot,
    submitInput: (input) => {
      sent = input;
      return true;
    },
  });
  n.snapshot().players[0].input.axes[0] = 9;
  assert.equal(snapshot.players[0].input.axes[0], 0.5);
  const input = { buttons: 0xffffffff, axes: [-1, 1] };
  assert.ok(n.submitInput(input));
  sent.axes[0] = 0;
  assert.equal(input.axes[0], -1);
  for (const bad of [
    { buttons: -1, axes: [0, 0] },
    { buttons: 0, axes: [NaN, 0] },
    { buttons: 0, axes: [2, 0] },
    { buttons: 0, axes: [0] },
    { ...input, extra: true },
  ])
    assert.equal(n.submitInput(bad), false);
  snapshot.players.push(snapshot.players[0]);
  assert.equal(n.snapshot().online, false);
  runtime.attachNetwork(null);
  assert.equal(n.snapshot().online, false);
});

function withStorage(fn) {
  const old = Object.getOwnPropertyDescriptor(globalThis, "localStorage"),
    entries = new Map();
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: { getItem: (k) => entries.get(k) ?? null, setItem: (k, v) => entries.set(k, v) },
  });
  try {
    fn(entries);
  } finally {
    if (old) Object.defineProperty(globalThis, "localStorage", old);
    else delete globalThis.localStorage;
  }
}
test("save slots round-trip state and inventory in localStorage with pathname scoping", () =>
  withStorage((entries) => {
    const { api: a, player } = fixture();
    a.inventory.configure("hero", catalog());
    a.inventory.add("hero", "blade");
    a.inventory.equip("hero", "hand", "blade");
    player.data.set("progress", { level: 3 });
    assert.ok(a.saveSlot(" run "));
    assert.ok(entries.has("kardyn.saves:/game/:run"));
    player.data.set("progress", { level: 99 });
    a.inventory.unequip("hero", "hand");
    assert.equal(a.loadSlotStatus("run"), "loaded");
    assert.deepEqual(player.data.get("progress"), { level: 3 });
    assert.equal(a.inventory.equipped("hero", "hand"), "blade");
    assert.equal(fixture("2d", "/other/").api.loadSlotStatus("run"), "missing");
    assert.equal(a.loadSlotStatus("../bad"), "invalid");
  }));
test("invalid, incompatible and future save slots preserve progress and resist overwrite", () =>
  withStorage((entries) => {
    const { api: a, player } = fixture();
    a.inventory.configure("hero", catalog());
    player.data.set("level", 8);
    const key = "kardyn.saves:/game/:run";
    for (const raw of [
      "{broken",
      JSON.stringify({ schema_version: 2, state: {}, inventories: {} }),
      JSON.stringify({
        schema_version: 1,
        state: { level: "1" },
        inventories: { missing: { counts: {}, equipped: {} } },
      }),
      JSON.stringify({ schema_version: 1, state: { level: "undefined" }, inventories: {} }),
      JSON.stringify({
        schema_version: 1,
        state: {},
        inventories: { hero: { counts: { cell: 100 }, equipped: {} } },
      }),
    ]) {
      entries.set(key, raw);
      assert.equal(a.loadSlotStatus("run"), "invalid");
      assert.equal(a.saveSlot("run"), false);
      assert.equal(entries.get(key), raw);
      assert.equal(player.data.get("level"), 8);
    }
  }));
test("legacy saves load read-only content and reset unsaved inventories", () =>
  withStorage((entries) => {
    const { api: a, player } = fixture();
    a.inventory.configure("hero", catalog());
    a.inventory.add("hero", "cell");
    entries.set(
      "kardyn.saves:/game/:old",
      JSON.stringify({ level: "2", schema_version: '"legacy-key"' }),
    );
    assert.ok(a.loadSlot("old"));
    assert.equal(player.data.get("level"), 2);
    assert.equal(player.data.get("schema_version"), "legacy-key");
    assert.equal(a.inventory.count("hero", "cell"), 0);
    assert.equal(a.loadSlotStatus("missing"), "missing");
  }));
test("storage access failures report unavailable without mutating progress", () => {
  const old = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    get() {
      throw Error("disabled");
    },
  });
  try {
    const { api: a, player } = fixture();
    player.data.set("x", 1);
    assert.equal(a.loadSlotStatus("run"), "unavailable");
    assert.equal(a.saveSlot("run"), false);
    assert.equal(player.data.get("x"), 1);
  } finally {
    if (old) Object.defineProperty(globalThis, "localStorage", old);
    else delete globalThis.localStorage;
  }
});
test("absent localStorage uses memory shared by runtimes and scoped by pathname", () => {
  const old = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  delete globalThis.localStorage;
  try {
    const first = fixture("2d", "/memory-test/");
    first.player.data.set("level", 7);
    assert.ok(first.api.saveSlot("run"));
    const second = fixture("2d", "/memory-test/");
    assert.ok(second.api.loadSlot("run"));
    assert.equal(second.player.data.get("level"), 7);
    assert.equal(fixture("2d", "/elsewhere/").api.loadSlotStatus("run"), "missing");
  } finally {
    if (old) Object.defineProperty(globalThis, "localStorage", old);
  }
});

test("pool create is idempotent, descriptors validate and optional overrides inherit", () => {
  const {
    api: { pools: p },
    player,
  } = fixture();
  const spec = { capacity: 1, template: { bodyType: "dynamic", health: 5 } };
  assert.ok(p.create("same", spec));
  assert.ok(p.create("same", spec));
  assert.equal(p.create("same", { capacity: 2 }), false);
  assert.equal(p.create("null", { capacity: 1, template: null }), false);
  assert.equal(p.create("null", { capacity: 1, template: { position: null } }), false);
  for (const template of [
    { emitter: { rate: -1 } },
    { emitter: { profile: { coneDeg: 181 } } },
    { emitter: { profile: { sizeCurve: [{ at: 0, value: 1 }] } } },
    { trail: { lifetime: 0 } },
  ])
    assert.equal(p.create("bad", { capacity: 1, template }), false);
  const lease = p.acquire("same", { position: null, health: null });
  assert.ok(lease);
  assert.equal(player.entities.get(lease).health ?? null, null);
  assert.ok(p.create("visual", { capacity: 1 }));
  const visual = p.acquire("visual");
  assert.equal(player.entities.get(visual).body, null);
  assert.equal(player.entities.get(visual).collider, null);
});
test("pool mesh templates retain resolved material after the source changes or despawns", () => {
  const {
    api: { pools: p },
    player,
    despawn,
  } = fixture("3d");
  player.entities.get("hero").render = {
    mesh: "hero.glb",
    texture: "one.png",
    size: [2, 3, 4],
    hidden: true,
  };
  assert.ok(p.create("meshes", { capacity: 1, template: { meshSource: "hero" } }));
  player.entities.get("hero").render.texture = "two.png";
  despawn("hero");
  const name = p.acquire("meshes");
  assert.ok(name);
  assert.equal(player.entities.get(name).render.texture, "one.png");
  assert.equal(player.entities.get(name).render.hidden, false);
});
test("identifiers that overlap object prototype keys remain ordinary inventory data", () => {
  const { api: a, player } = fixture();
  assert.ok(
    a.inventory.configure(
      "constructor",
      JSON.parse('{"capacity":2,"items":{"__proto__":{"slot":"constructor"},"constructor":{}}}'),
    ),
  );
  assert.ok(a.inventory.add("constructor", "__proto__"));
  assert.ok(a.inventory.equip("constructor", "constructor", "__proto__"));
  assert.ok(a.inventory.unequip("constructor", "constructor"));
  assert.equal(a.inventory.count("constructor", "__proto__"), 1);
  assert.ok(a.inventory.add("constructor", "constructor"));
  assert.equal(a.inventory.count("constructor", "constructor"), 1);
  player.data.set("x", 1);
  assert.ok(a.saveSlot("prototype-keys"));
  assert.ok(a.loadSlot("prototype-keys"));
});
test("a new unpaused tick accepts abilities before the end-of-tick gameplay step", () => {
  const { api: a, step, player } = fixture();
  a.setHealth("hero", 10);
  a.abilities.define("hero", "self", { cooldownTicks: 1, damage: 1 });
  step(true);
  player.tick++;
  assert.equal(a.abilities.cast("hero", "self"), "hero");
});
test("debug primitives expire at the next script tick", () => {
  const { api: a, runtime, player } = fixture();
  a.debug.sphere();
  assert.equal(runtime.getDebugPrimitives().length, 1);
  player.tick++;
  assert.deepEqual(runtime.getDebugPrimitives(), []);
  a.debug.box();
  assert.equal(runtime.getDebugPrimitives().length, 1);
});
test("ability and effect limits allow identical definitions and reject overflowing entries", () => {
  const { api: a } = fixture();
  const spec = { cooldownTicks: 0, effect: { id: "buff", durationTicks: 1 } };
  for (let n = 0; n < 64; n++) assert.ok(a.abilities.define("hero", `a${n}`, spec));
  assert.ok(a.abilities.define("hero", "a0", spec));
  assert.equal(a.abilities.define("hero", "overflow", spec), false);
  for (let n = 0; n < 64; n++)
    assert.ok(a.abilities.apply("hero", { id: `e${n}`, durationTicks: 1 }));
  assert.ok(a.abilities.apply("hero", { id: "e0", durationTicks: 1 }));
  assert.equal(a.abilities.apply("hero", { id: "overflow", durationTicks: 1 }), false);
});
test("pulse damage saturates at u32 and final expiry still deals damage", () => {
  const { api: a, step } = fixture();
  a.setHealth("hero", 0xffffffff);
  for (const id of ["one", "two"]) {
    const effect = {
      id,
      durationTicks: 1,
      maxStacks: 2,
      pulse: { intervalTicks: 1, damage: 0xffffffff },
    };
    a.abilities.apply("hero", effect);
    a.abilities.apply("hero", effect);
  }
  step();
  assert.equal(a.combatState("hero").health, 0);
  assert.equal(a.abilities.status("hero", "one"), null);
});

test("paused ticks clear previous hits without advancing a swing", () => {
  const { api: a, step } = fixture();
  a.setHealth("enemy", 20);
  assert.ok(a.startMelee("hero", attack({ activeTicks: 2 })));
  step();
  assert.equal(a.combatState("hero").hits.length, 1);
  step(true);
  assert.deepEqual(a.combatState("hero").hits, []);
  assert.equal(a.combatState("hero").phase, "active");
  step();
  assert.equal(a.combatState("enemy").health, 16);
});

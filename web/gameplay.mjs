/** Scene-local gameplay services. Call step after script updates and before after-update hooks. */
const bytes = (s) => new TextEncoder().encode(s).length;
const object = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
const own = (v, k) => Object.hasOwn(v, k);
const valueAt = (v, k) => (own(v, k) ? v[k] : undefined);
const put = (o, k, v) =>
  Object.defineProperty(o, k, { value: v, enumerable: true, writable: true, configurable: true });
const uint = (v, max = 0xffffffff) => Number.isInteger(v) && v >= 0 && v <= max;
const id = (s, max = 128) =>
  typeof s === "string" && !!s.trim() && bytes(s) <= max && !/[\x00-\x1f\x7f-\x9f]/u.test(s);
const vector = (v, n = 3) => Array.isArray(v) && v.length === n && v.every(Number.isFinite);
const allowed = (o, keys) => object(o) && Object.keys(o).every((k) => keys.includes(k));
const clone = (v) => structuredClone(v);
const canonical = (v) =>
  JSON.stringify(v, (_, x) =>
    object(x)
      ? Object.fromEntries(
          Object.keys(x)
            .sort()
            .map((k) => [k, x[k]]),
        )
      : x,
  );
const equal = (a, b) => canonical(a) === canonical(b);
function jsonCopy(v, limit = Infinity) {
  try {
    const raw = JSON.stringify(v, (_, x) => {
      if (
        ["undefined", "function", "symbol", "bigint"].includes(typeof x) ||
        (typeof x === "number" && !Number.isFinite(x))
      )
        throw Error();
      return x;
    });
    if (bytes(raw) > limit) return undefined;
    return JSON.parse(raw);
  } catch {
    return undefined;
  }
}
const boundedData = (v) => {
  const walk = (x, d) =>
    (!object(x) && !Array.isArray(x)) || (d < 16 && Object.values(x).every((y) => walk(y, d + 1)));
  const copy = jsonCopy(v, 4096);
  return copy !== undefined && walk(copy, 0) ? copy : undefined;
};
const modsValid = (m, limit) =>
  object(m) &&
  Object.keys(m).length <= 32 &&
  Object.entries(m).every(([k, v]) => id(k) && Number.isInteger(v) && Math.abs(v) <= limit);
const sub = (a, b) => a.map((v, i) => v - b[i]);
const length = (v) => Math.hypot(...v);
const unit = (v) => {
  const n = length(v);
  return n ? v.map((x) => x / n) : [0, 0, 0];
};
// Browser storage has no multi-key transaction. Keep synchronous onInit writes
// private until all hooks succeed and undo completed writes on commit failure.
const memorySlots = new Map();
const memoryStore = {
  getItem: (key) => memorySlots.get(key) ?? null,
  setItem: (key, data) => memorySlots.set(key, data),
  removeItem: (key) => memorySlots.delete(key),
};
export class SceneStorage {
  #staged = null;

  read(key, store = globalThis.localStorage ?? memoryStore) {
    return this.#staged?.get(key)?.value ?? store.getItem(key);
  }

  write(key, value, store = globalThis.localStorage ?? memoryStore) {
    if (!this.#staged) return store.setItem(key, value);
    this.#staged.set(key, { store, value });
  }

  initialize(runHooks) {
    if (this.#staged) throw new Error("Nested scene initialization");
    this.#staged = new Map();
    const written = [];
    try {
      runHooks();
      for (const [key, { store, value }] of this.#staged) {
        const old = store.getItem(key);
        store.setItem(key, value);
        written.push({ store, key, old });
      }
    } catch (error) {
      const failures = [error];
      for (const { store, key, old } of written.reverse()) {
        try {
          if (old == null) store.removeItem(key);
          else store.setItem(key, old);
        } catch (rollback) {
          failures.push(rollback);
        }
      }
      if (failures.length > 1)
        throw new AggregateError(failures, "Could not restore scene storage");
      throw error;
    } finally {
      this.#staged = null;
    }
  }
}

export function createGameplayRuntime(player, progress = null) {
  const rows = new Map(),
    pools = new Map(),
    leases = new Map(),
    catalogs = progress?.catalogs ?? new Map(),
    bags = progress?.bags ?? new Map(),
    combat = new Map(),
    npcs = new Map();
  const storage = player.storage ?? new SceneStorage();
  const initial = new Map(player.entities);
  let current = [],
    pending = [],
    eventTick = player.tick ?? 0,
    paused = false,
    pausedTick = -1,
    adapter = null,
    primitives = [],
    generationFloor = 0;
  let debugTick = player.tick ?? 0;
  const syncDebug = () => {
    const tick = player.tick ?? 0;
    if (tick !== debugTick) {
      primitives = [];
      debugTick = tick;
    }
  };
  let localization = { locale: "en", fallback: "en", catalogs: {} };
  const live = (n) => typeof n === "string" && player.entities.has(n);
  const entity = (n) => player.entities.get(n);
  const flat = () => player.scene?.scene?.mode === "2d";
  const isPaused = () =>
    (paused && pausedTick === (player.tick ?? 0)) || !!player.world?.isPaused?.();
  const position = (n) => {
    const e = entity(n);
    return e ? (player.transform ? player.transform(e) : e.transform.position).slice() : null;
  };
  const planar = (v) => (flat() ? [v[0], v[1], 0] : [v[0], 0, v[2]]);
  const syncEvents = () => {
    const tick = player.tick ?? 0;
    if (tick !== eventTick) {
      current = tick === eventTick + 1 ? pending : [];
      pending = [];
      eventTick = tick;
    }
  };
  const state = (n) => {
    if (!live(n)) return null;
    if (!combat.has(n))
      combat.set(n, {
        health: uint(entity(n).health) ? entity(n).health : null,
        swing: null,
        hits: [],
        learned: new Map(),
        effects: new Map(),
        recoil: [0, 0, 0],
      });
    return combat.get(n);
  };
  const eligible = (n, needsHealth) =>
    live(n) && (state(n).health === null ? !needsHealth : state(n).health > 0);
  const components = {
    set(n, k, v) {
      if (!live(n) || !id(k) || v === null) return false;
      const copy = boundedData(v);
      if (copy === undefined) return false;
      const row = rows.get(n) || new Map();
      if (
        !row.has(k) &&
        (row.size >= 64 || [...rows.values()].reduce((a, r) => a + r.size, 0) >= 8192)
      )
        return false;
      row.set(k, copy);
      rows.set(n, row);
      return true;
    },
    get: (n, k) => (live(n) ? clone(rows.get(n)?.get(k) ?? null) : null),
    has: (n, k) => live(n) && !!rows.get(n)?.has(k),
    remove(n, k) {
      if (!live(n)) return false;
      const result = rows.get(n)?.delete(k) ?? false;
      if (!rows.get(n)?.size) rows.delete(n);
      return result;
    },
    keys: (n) => (live(n) ? [...(rows.get(n)?.keys() || [])].sort() : []),
    query: (...keys) =>
      keys.length >= 1 && keys.length <= 16 && keys.every((k) => typeof k === "string")
        ? [...rows.keys()].filter((n) => live(n) && keys.every((k) => rows.get(n).has(k))).sort()
        : [],
  };
  const events = {
    emit(topic, payload = null) {
      syncEvents();
      const copy = boundedData(payload);
      if (!id(topic) || copy === undefined || pending.length >= 256) return false;
      pending.push({ tick: player.tick ?? 0, topic, payload: copy });
      return true;
    },
    read(topic = null) {
      syncEvents();
      return clone(current.filter((e) => topic === null || e.topic === topic));
    },
  };
  const accepts = (c, b) => {
    if (
      !c ||
      !object(b) ||
      !allowed(b, ["counts", "equipped"]) ||
      !object(b.counts) ||
      !object(b.equipped)
    )
      return false;
    let used = 0;
    for (const [item, count] of Object.entries(b.counts)) {
      if (!own(c.items, item) || !uint(count) || !count) return false;
      used += Math.ceil(count / c.items[item].maxStack);
    }
    return (
      used <= c.capacity &&
      Object.entries(b.equipped).every(
        ([slot, item]) =>
          typeof item === "string" && own(c.items, item) && c.items[item].slot === slot,
      )
    );
  };
  const take = (b, item, count) => {
    if (!uint(count) || !count || (valueAt(b.counts, item) ?? 0) < count) return false;
    b.counts[item] -= count;
    if (!b.counts[item]) delete b.counts[item];
    return true;
  };
  const equip = (n, slot, item) => {
    const c = catalogs.get(n),
      b = bags.get(n);
    if (!c || typeof slot !== "string" || item === (valueAt(b.equipped, slot) ?? null))
      return false;
    const next = clone(b);
    if (
      item !== null &&
      (!own(c.items, item) || c.items[item].slot !== slot || !take(next, item, 1))
    )
      return false;
    const old = valueAt(next.equipped, slot);
    if (old !== undefined) {
      put(next.counts, old, (valueAt(next.counts, old) ?? 0) + 1);
      delete next.equipped[slot];
    }
    if (item !== null)
      Object.defineProperty(next.equipped, slot, {
        value: item,
        enumerable: true,
        writable: true,
        configurable: true,
      });
    if (!accepts(c, next)) return false;
    bags.set(n, next);
    return true;
  };
  const inventory = {
    configure(n, input) {
      if (
        !id(n) ||
        !allowed(input, ["capacity", "items"]) ||
        !uint(input.capacity, 256) ||
        !input.capacity ||
        !object(input.items) ||
        !Object.keys(input.items).length ||
        Object.keys(input.items).length > 1024
      )
        return false;
      const c = jsonCopy(input);
      if (!c) return false;
      for (const [key, item] of Object.entries(c.items)) {
        if (!id(key) || !allowed(item, ["maxStack", "slot", "modifiers"])) return false;
        item.maxStack ??= 1;
        item.slot ??= null;
        item.modifiers ??= {};
        if (
          !uint(item.maxStack, 65535) ||
          !item.maxStack ||
          (item.slot !== null && !id(item.slot)) ||
          !modsValid(item.modifiers, 1000000)
        )
          return false;
      }
      if (catalogs.has(n)) return equal(catalogs.get(n), c);
      if (catalogs.size >= 256) return false;
      catalogs.set(n, c);
      bags.set(n, { counts: Object.create(null), equipped: Object.create(null) });
      return true;
    },
    add(n, item, count = 1) {
      const c = catalogs.get(n),
        b = bags.get(n);
      if (!c || typeof item !== "string" || !own(c.items, item) || !uint(count) || !count)
        return false;
      const next = clone(b),
        total = (valueAt(next.counts, item) ?? 0) + count;
      if (!uint(total)) return false;
      Object.defineProperty(next.counts, item, {
        value: total,
        enumerable: true,
        writable: true,
        configurable: true,
      });
      if (!accepts(c, next)) return false;
      bags.set(n, next);
      return true;
    },
    remove(n, item, count = 1) {
      const b = bags.get(n);
      return !!b && typeof item === "string" && take(b, item, count);
    },
    transfer(from, to, item, count = 1) {
      if (
        from === to ||
        !uint(count) ||
        !count ||
        inventory.count(from, item) < count ||
        !inventory.add(to, item, count)
      )
        return false;
      return inventory.remove(from, item, count);
    },
    equip,
    unequip: (n, slot) => equip(n, slot, null),
    count: (n, item) => (own(bags.get(n)?.counts ?? {}, item) ? bags.get(n).counts[item] : 0),
    equipped: (n, slot) =>
      own(bags.get(n)?.equipped ?? {}, slot) ? bags.get(n).equipped[slot] : null,
    modifier(n, key) {
      return valueAt(inventory.inspect(n)?.modifiers ?? {}, key) ?? 0;
    },
    inspect(n) {
      const c = catalogs.get(n),
        b = bags.get(n);
      if (!c) return null;
      const stacks = [],
        modifiers = Object.create(null);
      for (const item of Object.keys(b.counts).sort())
        for (let left = b.counts[item]; left > 0;) {
          const count = Math.min(left, c.items[item].maxStack);
          stacks.push({ item, count });
          left -= count;
        }
      for (const item of Object.values(b.equipped))
        for (const [k, v] of Object.entries(c.items[item].modifiers))
          modifiers[k] = (modifiers[k] ?? 0) + v;
      return clone({ capacity: c.capacity, stacks, equipped: b.equipped, modifiers });
    },
  };
  function arcSpec(input) {
    if (!allowed(input, ["range", "halfAngleDeg", "direction", "tag", "layers", "occluders"]))
      return null;
    const a = { halfAngleDeg: 60, layers: 0xffffffff, occluders: 0xffffffff, ...input };
    if (
      !Number.isFinite(a.range) ||
      a.range <= 0 ||
      a.range > 10000 ||
      !Number.isFinite(a.halfAngleDeg) ||
      a.halfAngleDeg < 0 ||
      a.halfAngleDeg > 180 ||
      (a.tag != null && (typeof a.tag !== "string" || !a.tag.trim())) ||
      !uint(a.layers) ||
      !uint(a.occluders)
    )
      return null;
    if (
      a.direction != null &&
      (!vector(a.direction) ||
        length(flat() ? [a.direction[0], a.direction[1], 0] : a.direction) < 1e-10)
    )
      return null;
    return clone(a);
  }
  function localRotation(e) {
    const [x, y, z] = e.transform.rotation_deg.map((v) => (v * Math.PI) / 360),
      cx = Math.cos(x),
      cy = Math.cos(y),
      cz = Math.cos(z),
      sx = Math.sin(x),
      sy = Math.sin(y),
      sz = Math.sin(z);
    return [
      sx * cy * cz + cx * sy * sz,
      cx * sy * cz - sx * cy * sz,
      cx * cy * sz + sx * sy * cz,
      cx * cy * cz - sx * sy * sz,
    ];
  }
  function worldRotation(n, seen = new Set()) {
    const e = entity(n);
    if (!e || seen.has(n)) return [0, 0, 0, 1];
    seen.add(n);
    const b = localRotation(e);
    if (!e.parent) return b;
    const a = worldRotation(e.parent, seen);
    return [
      a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
      a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
      a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
      a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ];
  }
  function direction(n, a) {
    if (a.direction) return unit(flat() ? [a.direction[0], a.direction[1], 0] : a.direction);
    const q = worldRotation(n);
    if (flat()) return [1 - 2 * (q[1] ** 2 + q[2] ** 2), 2 * (q[0] * q[1] + q[2] * q[3]), 0];
    return [
      -2 * (q[0] * q[2] + q[1] * q[3]),
      -2 * (q[1] * q[2] - q[0] * q[3]),
      -(1 - 2 * (q[0] ** 2 + q[1] ** 2)),
    ];
  }
  function targets(n, input) {
    const a = arcSpec(input);
    if (!live(n) || !a) return [];
    const origin = position(n),
      dir = direction(n, a),
      cosine = Math.cos((a.halfAngleDeg * Math.PI) / 180);
    return [...player.entities.values()]
      .filter((e) => {
        if (e.name === n || !e.collider || (a.tag != null && !e.tags?.includes(a.tag)))
          return false;
        if (((e.collider.layer ?? 1) & a.layers) === 0) return false;
        let offset = sub(position(e.name), origin);
        if (flat()) offset[2] = 0;
        const distance = length(offset);
        if (
          distance > a.range ||
          offset.reduce((s, x, i) => s + x * dir[i], 0) < (cosine - 1e-6) * distance
        )
          return false;
        return player.world?.hasLineOfSight
          ? player.world.hasLineOfSight(origin, e.name, { layers: a.occluders, exclude: n })
          : true;
      })
      .map((e) => ({ name: e.name, distance: length(sub(position(e.name), origin)) }))
      .sort((a, b) => a.distance - b.distance || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))
      .map((e) => e.name);
  }
  function effectSpec(input) {
    if (!allowed(input, ["id", "durationTicks", "maxStacks", "pulse", "silence", "modifiers"]))
      return null;
    const e = { maxStacks: 1, silence: false, modifiers: {}, ...input };
    if (
      !id(e.id) ||
      !uint(e.durationTicks, 65535) ||
      !e.durationTicks ||
      !uint(e.maxStacks, 255) ||
      !e.maxStacks ||
      typeof e.silence !== "boolean" ||
      !modsValid(e.modifiers, 100000)
    )
      return null;
    if (
      e.pulse != null &&
      (!allowed(e.pulse, ["intervalTicks", "damage"]) ||
        !uint(e.pulse.intervalTicks, e.durationTicks) ||
        !e.pulse.intervalTicks ||
        !uint(e.pulse.damage) ||
        !e.pulse.damage)
    )
      return null;
    if (e.pulse == null) delete e.pulse;
    return clone(e);
  }
  const abilities = {
    define(n, key, input) {
      if (!live(n) || !id(key) || !allowed(input, ["cooldownTicks", "target", "damage", "effect"]))
        return false;
      const spec = { damage: 0, target: null, effect: null, ...input };
      if (
        !uint(spec.cooldownTicks, 65535) ||
        !uint(spec.damage) ||
        (!spec.damage && spec.effect == null)
      )
        return false;
      if (spec.target != null && !(spec.target = arcSpec(spec.target))) return false;
      if (spec.effect != null && !(spec.effect = effectSpec(spec.effect))) return false;
      const s = state(n),
        old = s.learned.get(key);
      if (old) return equal(old.spec, spec);
      if (s.learned.size >= 64) return false;
      s.learned.set(key, { spec: clone(spec), cooldown: 0 });
      return true;
    },
    cast(n, key) {
      if (isPaused() || !live(n)) return null;
      const s = state(n),
        ability = s.learned.get(key);
      if (
        !ability ||
        ability.cooldown ||
        s.health === 0 ||
        [...s.effects.values()].some((e) => e.spec.silence)
      )
        return null;
      const spec = ability.spec,
        needs = spec.damage > 0 || !!spec.effect?.pulse;
      const target = spec.target
        ? targets(n, spec.target).find((t) => eligible(t, needs))
        : eligible(n, needs)
          ? n
          : null;
      if (!target || (spec.effect && !abilities.apply(target, spec.effect))) return null;
      ability.cooldown = spec.cooldownTicks;
      if (spec.damage) damage(target, spec.damage);
      return target;
    },
    cooldown: (n, key) => (live(n) ? (state(n).learned.get(key)?.cooldown ?? null) : null),
    apply(n, input) {
      const e = effectSpec(input);
      if (isPaused() || !e || !eligible(n, !!e.pulse)) return false;
      const s = state(n),
        active = s.effects.get(e.id);
      if (active) {
        if (!equal(active.spec, e)) return false;
        active.remainingTicks = e.durationTicks;
        active.stacks = Math.min(active.stacks + 1, e.maxStacks);
        return true;
      }
      if (s.effects.size >= 64) return false;
      s.effects.set(e.id, {
        spec: e,
        stacks: 1,
        remainingTicks: e.durationTicks,
        nextPulseTicks: e.pulse?.intervalTicks ?? null,
      });
      return true;
    },
    remove: (n, key) => !isPaused() && live(n) && state(n).effects.delete(key),
    status: (n, key) => (live(n) ? clone(state(n).effects.get(key) ?? null) : null),
    modifier: (n, key) =>
      live(n)
        ? [...state(n).effects.values()].reduce(
            (sum, e) => sum + (valueAt(e.spec.modifiers, key) ?? 0) * e.stacks,
            0,
          )
        : 0,
  };
  function defeat(n) {
    const s = state(n);
    s.swing = null;
    s.effects.clear();
    for (const a of s.learned.values()) a.cooldown = 0;
    const npc = npcs.get(n);
    if (npc) {
      forgetTarget(npc);
      npc.state.mode = "defeated";
      npc.state.cooldownTicks = 0;
    }
  }
  function setHealth(n, hp) {
    if (!live(n) || !uint(hp)) return false;
    state(n).health = hp;
    entity(n).health = hp;
    if (!hp) defeat(n);
    return true;
  }
  function damage(n, amount) {
    if (!live(n) || !uint(amount)) return null;
    const s = state(n);
    if (s.health === null) return null;
    const actual = Math.min(s.health, amount);
    setHealth(n, s.health - actual);
    return actual;
  }
  function meleeSpec(input) {
    if (
      !allowed(input, [
        "hitbox",
        "damage",
        "knockback",
        "windupTicks",
        "activeTicks",
        "recoveryTicks",
      ])
    )
      return null;
    const s = { knockback: 0, windupTicks: 0, activeTicks: 1, recoveryTicks: 0, ...input };
    if (
      !(s.hitbox = arcSpec(s.hitbox)) ||
      !uint(s.damage) ||
      !s.damage ||
      !Number.isFinite(s.knockback) ||
      s.knockback < 0 ||
      s.knockback > 10000 ||
      !uint(s.windupTicks, 65535) ||
      !uint(s.activeTicks, 65535) ||
      !s.activeTicks ||
      !uint(s.recoveryTicks, 65535)
    )
      return null;
    return clone(s);
  }
  const phase = (s) =>
    !s
      ? "idle"
      : s.elapsed < s.spec.windupTicks
        ? "windup"
        : s.elapsed < s.spec.windupTicks + s.spec.activeTicks
          ? "active"
          : s.elapsed < s.spec.windupTicks + s.spec.activeTicks + s.spec.recoveryTicks
            ? "recovery"
            : "idle";
  function startMelee(n, input) {
    const spec = meleeSpec(input);
    if (!spec || !live(n) || isPaused()) return false;
    const s = state(n);
    if (s.health === 0 || s.swing) return false;
    s.swing = { spec, elapsed: 0, struck: new Set() };
    return true;
  }
  const combatState = (n) =>
    live(n)
      ? clone({ health: state(n).health, phase: phase(state(n).swing), hits: state(n).hits })
      : null;
  function setParent(child, parent, bone) {
    if (
      !live(child) ||
      entity(child).body?.body_type === "dynamic" ||
      (parent !== null && (!live(parent) || parent === child)) ||
      (bone != null && (typeof bone !== "string" || !bone.trim()))
    )
      return false;
    const visited = new Set([child]);
    for (let cur = parent; cur != null; cur = entity(cur)?.parent) {
      if (visited.has(cur)) return false;
      visited.add(cur);
    }
    const e = entity(child),
      worldPosition = parent === null ? position(child) : null;
    let worldAngles, worldScale;
    if (parent === null && e.parent) {
      const [x, y, z, w] = worldRotation(child),
        m13 = Math.max(-1, Math.min(1, 2 * (x * z + y * w)));
      const ry = Math.asin(m13);
      const rx =
        Math.abs(m13) < 0.9999999
          ? Math.atan2(2 * (x * w - y * z), 1 - 2 * (x * x + y * y))
          : Math.atan2(2 * (y * z + x * w), 1 - 2 * (x * x + z * z));
      const rz =
        Math.abs(m13) < 0.9999999 ? Math.atan2(2 * (z * w - x * y), 1 - 2 * (y * y + z * z)) : 0;
      worldAngles = [rx, ry, rz].map((v) => (v * 180) / Math.PI);
      worldScale = [...e.transform.scale];
      for (let p = e.parent; p && entity(p); p = entity(p).parent)
        worldScale = worldScale.map((v, i) => v * entity(p).transform.scale[i]);
    }
    e.parent = parent;
    e.parent_bone = parent === null ? null : (bone ?? null);
    if (worldPosition) e.transform.position = worldPosition;
    if (worldAngles) e.transform.rotation_deg = worldAngles;
    if (worldScale) e.transform.scale = worldScale;
    return true;
  }
  const templateKeys = [
    "meshSource",
    "tags",
    "position",
    "rotationDeg",
    "scale",
    "bodyType",
    "mass",
    "friction",
    "restitution",
    "linearDamping",
    "angularDamping",
    "gravityScale",
    "fixedRotation",
    "ccd",
    "shape",
    "halfExtents",
    "radius",
    "halfHeight",
    "isSensor",
    "layer",
    "mask",
    "color",
    "emissive",
    "linearVelocity",
    "angularVelocity",
    "castShadow",
    "health",
    "emitter",
    "trail",
    "parent",
    "parentBone",
  ];
  const overrideKeys = [
    "position",
    "rotationDeg",
    "scale",
    "linearVelocity",
    "angularVelocity",
    "color",
    "emissive",
    "health",
    "parent",
    "parentBone",
  ];
  function validParticleDescriptor(input, trail = false) {
    const aliases = {
      color_start: "colorStart",
      color_end: "colorEnd",
      size_start: "sizeStart",
      size_end: "sizeEnd",
      gravity_scale: "gravityScale",
      min_distance: "minDistance",
    };
    if (!object(input)) return false;
    const d = Object.create(null);
    for (const [k, v] of Object.entries(input)) {
      const key = aliases[k] ?? k;
      if (own(d, key)) return false;
      d[key] = v;
    }
    const keys = trail
      ? ["width", "lifetime", "colorStart", "colorEnd", "minDistance", "enabled"]
      : [
          "profile",
          "rate",
          "offset",
          "velocity",
          "spread",
          "colorStart",
          "colorEnd",
          "sizeStart",
          "sizeEnd",
          "lifetime",
          "gravityScale",
          "enabled",
        ];
    if (!allowed(d, keys)) return false;
    for (const [k, v] of Object.entries(d)) {
      if (["offset", "velocity"].includes(k) && !vector(v)) return false;
      if (["colorStart", "colorEnd"].includes(k) && !vector(v, 4)) return false;
      if (
        ["rate", "spread", "sizeStart", "sizeEnd", "width", "minDistance"].includes(k) &&
        (!Number.isFinite(v) || v < 0)
      )
        return false;
      if (
        (k === "lifetime" && (!Number.isFinite(v) || v <= 0)) ||
        (k === "gravityScale" && !Number.isFinite(v)) ||
        (k === "enabled" && typeof v !== "boolean")
      )
        return false;
    }
    if (!trail && d.profile != null) {
      const aliases = { cone_deg: "coneDeg", size_curve: "sizeCurve", color_curve: "colorCurve" },
        profile = {};
      for (const [k, v] of Object.entries(d.profile)) {
        const key = aliases[k] ?? k;
        if (own(profile, key)) return false;
        put(profile, key, v);
      }
      if (
        !allowed(d.profile, [
          "coneDeg",
          "cone_deg",
          "wind",
          "drag",
          "sizeCurve",
          "size_curve",
          "colorCurve",
          "color_curve",
        ])
      )
        return false;
      if (
        (profile.wind !== undefined && !vector(profile.wind)) ||
        (profile.drag !== undefined && (!Number.isFinite(profile.drag) || profile.drag < 0))
      )
        return false;
      if (
        own(profile, "coneDeg") &&
        (!Number.isFinite(profile.coneDeg) ||
          profile.coneDeg < 0 ||
          profile.coneDeg > 180 ||
          length(d.velocity ?? [0, 1, 0]) === 0)
      )
        return false;
      for (const key of ["sizeCurve", "colorCurve"])
        if (profile[key] !== undefined) {
          const curve = profile[key];
          if (
            !Array.isArray(curve) ||
            curve.length > 8 ||
            !curve.every(
              (p, i) =>
                allowed(p, ["at", "value"]) &&
                Number.isFinite(p.at) &&
                p.at > 0 &&
                p.at < 1 &&
                (!i || curve[i - 1].at < p.at) &&
                (key === "colorCurve"
                  ? vector(p.value, 4)
                  : Number.isFinite(p.value) && p.value >= 0),
            )
          )
            return false;
        }
    }
    return true;
  }
  function validTemplate(t, resolved = false) {
    if (!allowed(t, templateKeys) || jsonCopy(t) === undefined) return false;
    for (const k of [
      "tags",
      "position",
      "rotationDeg",
      "scale",
      "mass",
      "friction",
      "restitution",
      "linearDamping",
      "angularDamping",
      "gravityScale",
      "fixedRotation",
      "ccd",
      "isSensor",
      "layer",
      "mask",
      "color",
      "emissive",
      "linearVelocity",
      "angularVelocity",
    ])
      if (own(t, k) && t[k] === null) return false;
    for (const k of [
      "position",
      "rotationDeg",
      "scale",
      "halfExtents",
      "emissive",
      "linearVelocity",
      "angularVelocity",
      "color",
    ])
      if (t[k] != null && !vector(t[k], k === "color" ? 4 : 3)) return false;
    if (
      t.scale?.some((v) => v <= 0) ||
      t.halfExtents?.some((v, i) => v <= 0 && (!flat() || i < 2)) ||
      t.emissive?.some((v) => v < 0)
    )
      return false;
    for (const k of ["mass", "radius", "halfHeight"])
      if (t[k] != null && (!Number.isFinite(t[k]) || t[k] <= 0)) return false;
    for (const k of ["friction", "restitution", "linearDamping", "angularDamping"])
      if (t[k] != null && (!Number.isFinite(t[k]) || t[k] < 0)) return false;
    if (t.gravityScale != null && !Number.isFinite(t.gravityScale)) return false;
    if (
      (t.health != null && !uint(t.health)) ||
      (t.layer != null && !uint(t.layer)) ||
      (t.mask != null && !uint(t.mask))
    )
      return false;
    if (
      (t.emitter != null && !validParticleDescriptor(t.emitter)) ||
      (t.trail != null && !validParticleDescriptor(t.trail, true))
    )
      return false;
    if (
      t.tags != null &&
      (!Array.isArray(t.tags) || t.tags.length > 32 || !t.tags.every((v) => id(v)))
    )
      return false;
    if (t.bodyType != null && !["static", "dynamic", "kinematic"].includes(t.bodyType))
      return false;
    for (const k of ["fixedRotation", "ccd", "isSensor", "castShadow"])
      if (t[k] != null && typeof t[k] !== "boolean") return false;
    if (
      t.shape != null &&
      !(flat() ? ["box", "circle", "capsule"] : ["box", "sphere", "capsule"]).includes(t.shape)
    )
      return false;
    if (
      t.meshSource != null &&
      (flat() || !id(t.meshSource) || (!resolved && !entity(t.meshSource)?.render?.mesh))
    )
      return false;
    if (
      (t.parent != null && (!live(t.parent) || t.bodyType === "dynamic")) ||
      (t.parentBone != null && (!id(t.parentBone) || t.parent == null))
    )
      return false;
    return true;
  }
  function onDespawn(n) {
    rows.delete(n);
    combat.delete(n);
    npcs.delete(n);
    player.persistentEntities?.delete(n);
    initial.delete(n);
    const lease = leases.get(n);
    if (lease) {
      leases.delete(n);
      const p = pools.get(lease.pool);
      if (p) {
        p.active.delete(n);
        p.free.push(lease.slot);
        p.stats.active--;
        p.stats.available++;
        p.stats.releases++;
      }
    }
  }
  const poolApi = {
    create(name, input) {
      if (
        !id(name, 64) ||
        name !== name.trim() ||
        /#|__col_|__tile_/.test(name) ||
        !allowed(input, ["capacity", "prewarm", "template"]) ||
        !uint(input.capacity, 4096) ||
        !input.capacity ||
        !uint(input.prewarm ?? 0, input.capacity)
      )
        return false;
      if (own(input, "template") && !object(input.template)) return false;
      const template = {
        meshSource: null,
        tags: [],
        bodyType: null,
        mass: 1,
        friction: 0.5,
        restitution: 0.2,
        linearDamping: 0.02,
        angularDamping: 0.02,
        gravityScale: 1,
        fixedRotation: false,
        ccd: false,
        shape: null,
        halfExtents: null,
        radius: null,
        halfHeight: null,
        isSensor: false,
        layer: 1,
        mask: 0xffffffff,
        castShadow: null,
        health: null,
        emitter: null,
        trail: null,
        parent: null,
        parentBone: null,
        position: [0, 0, 0],
        rotationDeg: [0, 0, 0],
        scale: [1, 1, 1],
        linearVelocity: [0, 0, 0],
        angularVelocity: [0, 0, 0],
        color: [0.85, 0.85, 0.9, 1],
        emissive: [0, 0, 0],
        ...(input.template ?? {}),
      };
      if (!validTemplate(template)) return false;
      if (pools.has(name)) {
        const p = pools.get(name);
        return (
          p.stats.capacity === input.capacity &&
          p.prewarm === (input.prewarm ?? 0) &&
          equal(p.template, template)
        );
      }
      if (
        pools.size >= 64 ||
        [...pools.values()].reduce((s, p) => s + p.stats.capacity, input.capacity) > 8192
      )
        return false;
      pools.set(name, {
        template: clone(template),
        sourceRender: template.meshSource ? clone(entity(template.meshSource).render) : null,
        free: Array.from({ length: input.capacity }, (_, i) => input.capacity - i - 1),
        slots: Array.from({ length: input.capacity }, () => ({
          generation: generationFloor,
          used: false,
        })),
        active: new Set(),
        prewarm: input.prewarm ?? 0,
        stats: {
          capacity: input.capacity,
          active: 0,
          available: input.capacity,
          peakActive: 0,
          acquires: 0,
          releases: 0,
          reused: 0,
        },
      });
      return true;
    },
    acquire(name, overrides = {}) {
      const p = pools.get(name);
      if (
        !p ||
        !p.free.length ||
        !allowed(overrides, overrideKeys) ||
        jsonCopy(overrides) === undefined
      )
        return null;
      const values = Object.fromEntries(
        Object.entries(overrides).filter(
          ([k, v]) => v !== null || ["health", "parent", "parentBone"].includes(k),
        ),
      );
      const t = { ...clone(p.template), ...clone(values) };
      // Null explicitly clears these optional template fields.
      for (const k of ["health", "parent", "parentBone"]) if (t[k] === null) delete t[k];
      if (!validTemplate(t, true)) return null;
      const slot = p.free[p.free.length - 1],
        record = p.slots[slot],
        entityName = `${name}#${slot}v${record.generation + 1}`;
      if (live(entityName)) return null;
      const shape = t.shape ?? (flat() ? "circle" : "box");
      const spec = {
        ...t,
        meshSource: undefined,
        tags: [...new Set(t.tags)],
        name: entityName,
        shape,
        radius: t.radius ?? (shape === "capsule" ? 0.35 : 0.4),
        halfHeight: t.halfHeight ?? 0.5,
        halfExtents: t.halfExtents ?? [0.5, 0.5, 0.5],
        bodyType: t.bodyType ?? undefined,
      };
      if (!player.spawnEntity?.(spec)) return null;
      const e = entity(entityName);
      if (t.bodyType === null) {
        e.body = null;
        e.collider = null;
      }
      if (p.sourceRender)
        e.render = { ...clone(p.sourceRender), hidden: false, color: clone(t.color) };
      e.transform.scale = [...t.scale];
      e.w = [...t.angularVelocity];
      e.parent_bone = t.parentBone ?? null;
      if (e.body)
        Object.assign(e.body, {
          linear_damping: t.linearDamping ?? 0.02,
          angular_damping: t.angularDamping ?? 0.02,
          gravity_scale: t.gravityScale ?? 1,
          ccd: t.ccd ?? false,
        });
      if (e.collider) e.collider.is_sensor = t.isSensor ?? false;
      if (e.render)
        Object.assign(e.render, {
          emissive: clone(t.emissive),
          cast_shadow: t.castShadow ?? p.sourceRender?.cast_shadow ?? !flat(),
        });
      e.emitter = clone(t.emitter ?? null);
      e.trail = clone(t.trail ?? null);
      p.free.pop();
      record.generation++;
      p.stats.reused += Number(record.used);
      record.used = true;
      p.active.add(entityName);
      leases.set(entityName, { pool: name, slot });
      p.stats.acquires++;
      p.stats.active++;
      p.stats.available--;
      p.stats.peakActive = Math.max(p.stats.peakActive, p.stats.active);
      if (t.health != null) {
        state(entityName).health = t.health;
        e.health = t.health;
      }
      return entityName;
    },
    release(n) {
      if (!live(n) || !leases.has(n)) return false;
      onDespawn(n);
      player.entities.delete(n);
      return true;
    },
    releaseAll(name) {
      const p = pools.get(name);
      if (!p) return 0;
      let count = 0;
      for (const n of [...p.active]) count += Number(poolApi.release(n));
      return count;
    },
    destroy(name) {
      const p = pools.get(name);
      if (!p) return false;
      poolApi.releaseAll(name);
      generationFloor = Math.max(generationFloor, ...p.slots.map((s) => s.generation));
      pools.delete(name);
      return true;
    },
    isActive: (n) => live(n) && leases.has(n),
    poolOf: (n) => (live(n) ? (leases.get(n)?.pool ?? null) : null),
    stats: (name) => clone(pools.get(name)?.stats ?? null),
    list: () => [...pools.keys()].sort(),
  };
  const localeTag = (tag) =>
    typeof tag === "string" && tag.length <= 63 && /^[a-zA-Z]{2,8}(?:-[a-zA-Z0-9]{1,8})*$/.test(tag)
      ? tag.toLowerCase()
      : null;
  const textKey = (k) =>
    typeof k === "string" && k.length > 0 && bytes(k) <= 256 && !/[\x00-\x1f\x7f-\x9f]/u.test(k);
  const i18n = {
    configure(input) {
      const c = jsonCopy(input, 1048576);
      if (
        !allowed(c, ["fallback", "locale", "catalogs"]) ||
        !localeTag(c.locale) ||
        !localeTag(c.fallback) ||
        !object(c.catalogs) ||
        Object.keys(c.catalogs).length > 32
      )
        return false;
      const catalogs = Object.create(null);
      let entries = 0,
        size = 0;
      for (const [tag, catalog] of Object.entries(c.catalogs)) {
        const normalized = localeTag(tag);
        if (!normalized || own(catalogs, normalized) || !object(catalog)) return false;
        entries += Object.keys(catalog).length;
        if (entries > 4096) return false;
        for (const [k, v] of Object.entries(catalog)) {
          if (!textKey(k) || typeof v !== "string" || bytes(v) > 8192) return false;
          size += bytes(k) + bytes(v);
        }
        if (size > 524288) return false;
        catalogs[normalized] = catalog;
      }
      localization = { locale: localeTag(c.locale), fallback: localeTag(c.fallback), catalogs };
      return true;
    },
    setLocale(tag) {
      const normalized = localeTag(tag);
      if (!normalized) return false;
      localization.locale = normalized;
      return true;
    },
    locale: () => localization.locale,
    t(key, params = {}) {
      if (!textKey(key) || !object(params) || Object.keys(params).length > 64) return key;
      let size = 0;
      for (const [k, v] of Object.entries(params)) {
        if (!textKey(k) || typeof v !== "string" || bytes(v) > 8192) return key;
        size += bytes(k) + bytes(v);
      }
      if (size > 65536) return key;
      for (const tag of [
        localization.locale,
        localization.locale.split("-")[0],
        localization.fallback,
      ]) {
        const c = localization.catalogs[tag];
        if (c && own(c, key)) {
          const out = c[key].replace(/\{([^}]*?)\}/g, (all, name) =>
            own(params, name) ? params[name] : all,
          );
          return bytes(out) <= 65536 ? out : key;
        }
      }
      return key;
    },
  };
  function forgetTarget(npc) {
    Object.assign(npc.state, { target: null, memoryTicks: 0, lastSeen: null });
    npc.tracked = null;
  }
  function face(n, delta) {
    if (length(planar(delta)) < 1e-5) return;
    entity(n).transform.rotation_deg = flat()
      ? [0, 0, (Math.atan2(delta[1], delta[0]) * 180) / Math.PI]
      : [0, (Math.atan2(-delta[0], -delta[2]) * 180) / Math.PI, 0];
  }
  function configureNpc(n, input) {
    const e = entity(n);
    if (
      !e ||
      e.body?.body_type !== "kinematic" ||
      e.parent ||
      !e.collider ||
      e.collider.is_sensor ||
      !allowed(input, [
        "speed",
        "radius",
        "patrol",
        "follow",
        "followDistance",
        "sight",
        "attack",
        "memoryTicks",
        "cooldownTicks",
        "retreatHealth",
      ])
    )
      return false;
    // The host owns navigation; reject NPCs until a walkable surface is configured.
    if (
      !player.physics?.hasNavigationSurface?.() &&
      !player.navigation?.surface &&
      !player.navigationSurface &&
      !player.scene?.navigation
    )
      return false;
    const spec = {
      patrol: [],
      follow: null,
      followDistance: 1.5,
      sight: null,
      attack: null,
      memoryTicks: 0,
      cooldownTicks: 0,
      retreatHealth: 0,
      ...input,
    };
    if (
      ![spec.speed, spec.radius, spec.followDistance].every(
        (v) => Number.isFinite(v) && v > 0 && v <= 10000,
      ) ||
      !uint(spec.memoryTicks, 65535) ||
      !uint(spec.cooldownTicks, 65535) ||
      !uint(spec.retreatHealth) ||
      (spec.follow !== null && (!id(spec.follow) || spec.follow === n)) ||
      !Array.isArray(spec.patrol) ||
      spec.patrol.length > 1024 ||
      !spec.patrol.every((p) => vector(p))
    )
      return false;
    if (spec.sight != null && (!(spec.sight = arcSpec(spec.sight)) || spec.sight.tag == null))
      return false;
    if (spec.attack != null) {
      if (
        !spec.sight ||
        !(spec.attack = meleeSpec(spec.attack)) ||
        spec.attack.hitbox.direction != null ||
        (spec.attack.hitbox.tag != null && spec.attack.hitbox.tag !== spec.sight.tag)
      )
        return false;
      spec.attack.hitbox.tag = spec.sight.tag;
      spec.attack.hitbox.layers = (spec.attack.hitbox.layers & spec.sight.layers) >>> 0;
    }
    stopNpc(n);
    npcs.set(n, {
      spec: clone(spec),
      home: position(n),
      tracked: null,
      destination: null,
      retry: 0,
      state: {
        mode: state(n).health === 0 ? "defeated" : "idle",
        target: null,
        waypoint: 0,
        cooldownTicks: 0,
        memoryTicks: 0,
        lastSeen: null,
      },
    });
    return true;
  }
  function stopNpc(n) {
    if (!npcs.delete(n)) return false;
    if (live(n)) state(n).swing = null;
    player.world?.stopNavigation?.(n);
    return true;
  }
  function npcGoal(n, npc) {
    const s = npc.state,
      spec = npc.spec,
      p = position(n),
      c = state(n),
      distance = (goal) => length(planar(sub(goal, p)));
    if (c.health === 0) {
      forgetTarget(npc);
      s.mode = "defeated";
      s.cooldownTicks = 0;
      return null;
    }
    if (c.swing) {
      s.mode = "attack";
      return null;
    }
    const ready = s.cooldownTicks === 0;
    s.cooldownTicks = Math.max(0, s.cooldownTicks - 1);
    if (c.health !== null && c.health <= spec.retreatHealth) {
      forgetTarget(npc);
      s.mode = "retreat";
      return distance(npc.home) > 0.08 ? npc.home : null;
    }
    const visible = spec.sight && targets(n, spec.sight).find((t) => eligible(t, true));
    if (visible) {
      const point = position(visible);
      Object.assign(s, { target: visible, lastSeen: point, memoryTicks: spec.memoryTicks });
      npc.tracked = entity(visible);
      if (length(sub(point, p)) > (spec.attack?.hitbox.range ?? spec.followDistance)) {
        s.mode = "chase";
        return point;
      }
      face(n, sub(point, p));
      s.mode = "guard";
      if (
        ready &&
        spec.attack &&
        targets(n, spec.attack.hitbox).includes(visible) &&
        startMelee(n, spec.attack)
      ) {
        s.mode = "attack";
        s.cooldownTicks = spec.cooldownTicks;
      }
      return null;
    }
    if (
      s.memoryTicks > 0 &&
      s.lastSeen &&
      live(s.target) &&
      entity(s.target) === npc.tracked &&
      eligible(s.target, true)
    ) {
      s.memoryTicks--;
      s.mode = "search";
      return distance(s.lastSeen) > 0.08 ? s.lastSeen : null;
    }
    forgetTarget(npc);
    if (spec.follow && live(spec.follow)) {
      s.mode = "follow";
      const goal = position(spec.follow);
      return distance(goal) > spec.followDistance ? goal : null;
    }
    if (spec.patrol.length) {
      s.mode = "patrol";
      if (distance(spec.patrol[s.waypoint]) <= 0.08)
        s.waypoint = (s.waypoint + 1) % spec.patrol.length;
      return distance(spec.patrol[s.waypoint]) > 0.08 ? spec.patrol[s.waypoint] : null;
    }
    if (distance(npc.home) > 0.08) {
      s.mode = "return";
      return npc.home;
    }
    s.mode = "idle";
    return null;
  }
  function stepNpcs(dt) {
    for (const [n, npc] of npcs) {
      if (!live(n)) continue;
      const previous = npc.state.mode,
        goal = npcGoal(n, npc);
      if (!goal) {
        player.world?.stopNavigation?.(n);
        npc.destination = null;
        continue;
      }
      if (player.world?.setDestination) {
        npc.retry = Math.max(0, npc.retry - 1);
        const changed = !npc.destination || length(sub(goal, npc.destination)) > 0.05;
        if (
          previous !== npc.state.mode ||
          !npc.destination ||
          (!npc.retry && (changed || player.world.navigationStatus?.(n) !== "moving"))
        ) {
          player.world.setDestination(n, goal, { speed: npc.spec.speed, radius: npc.spec.radius });
          npc.destination = [...goal];
          npc.retry = 6;
        }
        continue;
      }
      const delta = planar(sub(goal, position(n))),
        move = unit(delta).map((v) => v * Math.min(length(delta), npc.spec.speed * dt));
      face(n, delta);
      if (player.moveCharacter) player.moveCharacter(n, move);
      else entity(n).transform.position = entity(n).transform.position.map((v, i) => v + move[i]);
    }
  }
  const slotName = (slot) =>
    typeof slot === "string" && /^[A-Za-z0-9_-]{1,64}$/.test(slot.trim()) ? slot.trim() : null;
  const slotKey = (slot) => `kardyn.saves:${player.base?.pathname ?? "/"}:${slot}`;
  function readSlot(slot) {
    try {
      const raw = storage.read(slotKey(slot));
      if (raw === null) return { status: "missing" };
      const saved = JSON.parse(raw);
      let progress;
      if (object(saved) && typeof saved.schema_version === "number") {
        if (
          !allowed(saved, ["schema_version", "state", "inventories"]) ||
          saved.schema_version !== 1
        )
          return { status: "invalid" };
        progress = saved;
      } else if (
        allowed(saved, ["state", "inventories"]) &&
        object(saved.state) &&
        object(saved.inventories)
      )
        progress = saved;
      else if (object(saved) && Object.values(saved).every((v) => typeof v === "string"))
        progress = { state: saved, inventories: {} };
      else return { status: "invalid" };
      if (
        !object(progress.state) ||
        Object.keys(progress.state).length > 1024 ||
        Object.entries(progress.state).some(
          ([k, v]) => !k || typeof v !== "string" || jsonCopy(JSON.parse(v)) === undefined,
        ) ||
        !object(progress.inventories)
      )
        return { status: "invalid" };
      for (const [n, b] of Object.entries(progress.inventories))
        if (!accepts(catalogs.get(n), b)) return { status: "invalid" };
      return { status: "loaded", progress };
    } catch (error) {
      return { status: error instanceof SyntaxError ? "invalid" : "unavailable" };
    }
  }
  function saveSlot(slot) {
    const clean = slotName(slot);
    if (!clean) return false;
    const existing = readSlot(clean);
    if (!["loaded", "missing"].includes(existing.status)) return false;
    const stateData = Object.create(null);
    try {
      if ((player.data?.size ?? 0) > 1024) return false;
      for (const [key, value] of player.data ?? []) {
        if (typeof key !== "string" || !key || jsonCopy(value) === undefined) return false;
        stateData[key] = JSON.stringify(value);
      }
      const raw = JSON.stringify({
        schema_version: 1,
        state: stateData,
        inventories: Object.fromEntries(bags),
      });
      storage.write(slotKey(clean), raw);
      return true;
    } catch {
      return false;
    }
  }
  function loadSlotStatus(slot) {
    const clean = slotName(slot);
    if (!clean) return "invalid";
    const result = readSlot(clean);
    if (result.status !== "loaded") return result.status;
    const data = new Map(Object.entries(result.progress.state).map(([k, v]) => [k, JSON.parse(v)]));
    if (player.data) {
      player.data.clear();
      for (const [k, v] of data) player.data.set(k, v);
    } else player.data = data;
    for (const n of bags.keys())
      bags.set(n, clone(valueAt(result.progress.inventories, n) ?? { counts: {}, equipped: {} }));
    return "loaded";
  }
  function setPersistent(n, enabled) {
    if (!live(n) || typeof enabled !== "boolean") return false;
    if (
      enabled &&
      (initial.get(n) !== entity(n) ||
        entity(n).parent ||
        leases.has(n) ||
        player.scene?.joints?.some((j) => j.entity_a === n || j.entity_b === n))
    )
      return false;
    player.persistentEntities ??= new Set();
    if (enabled) player.persistentEntities.add(n);
    else player.persistentEntities.delete(n);
    return true;
  }
  function preloadScene(path) {
    if (
      typeof path !== "string" ||
      !player.scene?.scene?.scenes?.includes(path) ||
      path.startsWith("/") ||
      /^[A-Za-z][A-Za-z0-9+.-]*:/.test(path)
    )
      return false;
    if (player.preloadedScene) return player.preloadedScene === path;
    player.preloadedScene = path;
    // The transition host may attach a fetch/compile cache here.
    player.preloadSceneAssets?.(path);
    return true;
  }
  const debugColor = [0.15, 1, 0.45, 1];
  const debug = {
    clear() {
      syncDebug();
      primitives = [];
    },
    line(from = [0, 0, 0], to = [0, 0, 0], color = debugColor) {
      syncDebug();
      if (primitives.length < 4096 && vector(from) && vector(to) && vector(color, 4))
        primitives.push(clone({ kind: "line", from, to, color }));
    },
    box(center = [0, 0, 0], halfExtents = [0.5, 0.5, 0.5], color = debugColor) {
      syncDebug();
      if (primitives.length < 4096 && vector(center) && vector(halfExtents) && vector(color, 4))
        primitives.push(clone({ kind: "box", center, halfExtents, color }));
    },
    sphere(center = [0, 0, 0], radius = 0.5, color = debugColor) {
      syncDebug();
      if (
        primitives.length < 4096 &&
        vector(center) &&
        Number.isFinite(radius) &&
        radius > 0 &&
        vector(color, 4)
      )
        primitives.push(clone({ kind: "sphere", center, radius, color }));
    },
  };
  const validInput = (input) =>
    allowed(input, ["buttons", "axes"]) &&
    uint(input.buttons) &&
    vector(input.axes, 2) &&
    input.axes.every((v) => Math.abs(v) <= 1) &&
    jsonCopy(input, 256) !== undefined;
  const offline = () => ({
    online: false,
    tick: player.tick ?? 0,
    localPlayerId: null,
    players: [],
  });
  const network = {
    snapshot() {
      try {
        const s = adapter?.snapshot?.();
        if (
          !allowed(s, ["online", "tick", "localPlayerId", "players"]) ||
          typeof s.online !== "boolean" ||
          !uint(s.tick) ||
          (s.localPlayerId !== null && !uint(s.localPlayerId)) ||
          !Array.isArray(s.players) ||
          s.players.length > 32 ||
          (!s.online && (s.localPlayerId !== null || s.players.length)) ||
          s.players.some(
            (p) => !allowed(p, ["playerId", "input"]) || !uint(p.playerId) || !validInput(p.input),
          ) ||
          new Set(s.players.map((p) => p.playerId)).size !== s.players.length
        )
          return offline();
        return clone(s);
      } catch {
        return offline();
      }
    },
    submitInput(input) {
      if (
        !validInput(input) ||
        !network.snapshot().online ||
        typeof adapter?.submitInput !== "function"
      )
        return false;
      try {
        return adapter.submitInput(clone(input)) === true;
      } catch {
        return false;
      }
    },
  };
  function step(dt, isPausedNow = false) {
    paused = !!isPausedNow;
    pausedTick = player.tick ?? 0;
    syncEvents();
    for (const n of new Set([...rows.keys(), ...combat.keys(), ...leases.keys(), ...npcs.keys()]))
      if (!live(n)) onDespawn(n);
    if (paused) {
      for (const s of combat.values()) s.hits = [];
      return;
    }
    const deltaTime = Number.isFinite(dt) && dt >= 0 ? dt : 0;
    stepNpcs(deltaTime);
    const impacts = [];
    for (const [n, s] of combat) {
      s.hits = [];
      const swing = s.swing;
      if (!swing || !live(n)) continue;
      if (phase(swing) === "active")
        for (const target of targets(n, swing.spec.hitbox)) {
          if (!eligible(target, true) || swing.struck.has(entity(target))) continue;
          swing.struck.add(entity(target));
          const amount = Math.min(
            0xffffffff,
            Math.max(
              0,
              swing.spec.damage +
                abilities.modifier(n, "meleeDamage") -
                abilities.modifier(target, "meleeArmor"),
            ),
          );
          impacts.push({ actor: n, target, amount, push: swing.spec.knockback });
        }
      swing.elapsed++;
      if (phase(swing) === "idle") s.swing = null;
    }
    for (const { actor, target, amount, push } of impacts) {
      const actual = damage(target, amount);
      if (!actual) continue;
      state(actor).hits.push({ target, damage: actual, remaining: state(target).health });
      const e = entity(target);
      if (push > 0 && !e.parent && !e.collider?.is_sensor) {
        const velocity = unit(planar(sub(position(target), position(actor)))).map((v) => v * push);
        if (e.body?.body_type === "dynamic")
          e.v = (e.v ?? [0, 0, 0]).map((v, i) => v + velocity[i]);
        else if (e.body?.body_type === "kinematic")
          state(target).recoil = state(target).recoil.map((v, i) => v + velocity[i]);
      }
    }
    const decay = Math.exp(-12 * deltaTime);
    for (const [n, s] of combat) {
      if (!live(n)) continue;
      if (length(s.recoil) > 0) {
        const move = s.recoil.map((v) => (v * (1 - decay)) / 12);
        let blocked = false;
        if (player.moveCharacter)
          blocked = player.moveCharacter(n, move, { stepHeight: 0 })?.hitWall ?? true;
        else entity(n).transform.position = entity(n).transform.position.map((v, i) => v + move[i]);
        s.recoil =
          blocked || length(s.recoil) * decay < 0.01 ? [0, 0, 0] : s.recoil.map((v) => v * decay);
      }
      for (const a of s.learned.values()) a.cooldown = Math.max(0, a.cooldown - 1);
      let pulseDamage = 0;
      for (const [key, e] of s.effects) {
        if (e.nextPulseTicks !== null && --e.nextPulseTicks === 0) {
          pulseDamage = Math.min(0xffffffff, pulseDamage + e.spec.pulse.damage * e.stacks);
          e.nextPulseTicks = e.spec.pulse.intervalTicks;
        }
        if (--e.remainingTicks === 0) s.effects.delete(key);
      }
      if (pulseDamage) damage(n, pulseDamage);
    }
  }
  const api = {
    components,
    events,
    pools: poolApi,
    inventory,
    abilities,
    i18n,
    debug,
    network,
    setHealth,
    damage,
    combatState,
    startMelee,
    interactionTarget: (n, arc) => targets(n, arc)[0] ?? null,
    configureNpc,
    stopNpc,
    npcState: (n) => (live(n) ? clone(npcs.get(n)?.state ?? null) : null),
    saveSlot,
    loadSlot: (slot) => loadSlotStatus(slot) === "loaded",
    loadSlotStatus,
    setPersistent,
    preloadScene,
    setParent,
  };
  return {
    api,
    step,
    onDespawn,
    copyInventory: () => clone({ catalogs, bags }),
    attachNetwork(value) {
      adapter = value ?? null;
    },
    getDebugPrimitives: () => {
      syncDebug();
      return clone(primitives);
    },
  };
}

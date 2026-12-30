// Deterministic browser physics and fixed-tick spatial services.
const EPS = 1e-8,
  ALL = 0xffffffff,
  RAD = Math.PI / 180;
const add = (a, b) => a.map((v, i) => v + b[i]);
const sub = (a, b) => a.map((v, i) => v - b[i]);
const mul = (a, s) => a.map((v) => v * s);
const dot = (a, b) => a.reduce((s, v, i) => s + v * b[i], 0);
const cross = (a, b) => [
  a[1] * b[2] - a[2] * b[1],
  a[2] * b[0] - a[0] * b[2],
  a[0] * b[1] - a[1] * b[0],
];
const len = (a) => Math.hypot(...a);
const unit = (a, fallback = [0, 1, 0]) => (len(a) > EPS ? mul(a, 1 / len(a)) : [...fallback]);
const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
const finite = (a) => Array.isArray(a) && a.length >= 3 && a.slice(0, 3).every(Number.isFinite);
const vec = (a) => ({ x: a[0], y: a[1], z: a[2] });
const position = (e) => e.transform.position;
const is2d = (p) => p.scene.scene.mode === "2d";
const compareNames = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const sorted = (p) => [...p.entities.values()].sort((a, b) => compareNames(a.name, b.name));
const planar = (p, v) => (is2d(p) ? [v[0], v[1], 0] : [...v]);
const layer = (e) => e.collider.layer ?? 1;
const mask = (e) => e.collider.mask ?? ALL;
const matches = (a, b) => !!(layer(a) & mask(b) && layer(b) & mask(a));
const invMass = (e) => (e.body?.body_type === "dynamic" ? 1 / Math.max(EPS, e.body.mass ?? 1) : 0);
const wrap = (a) => ((((a + Math.PI) % (2 * Math.PI)) + 2 * Math.PI) % (2 * Math.PI)) - Math.PI;
const state = new WeakMap();
const patches = new WeakSet();
function engineState(p) {
  if (!state.has(p))
    state.set(p, {
      watches: new Map(),
      motors: new Map(),
      routes: new Map(),
      surface: null,
      orbit: null,
      contacts: new Set(),
      jointFrames: new WeakMap(),
    });
  return state.get(p);
}
function axes(e, two = false) {
  const [x, y, z] = (e.transform.rotation_deg ?? [0, 0, 0]).map((v) => v * RAD);
  const rotate = (v) => {
    let [a, b, c] = v;
    if (!two) {
      [b, c] = [b * Math.cos(x) - c * Math.sin(x), b * Math.sin(x) + c * Math.cos(x)];
      [a, c] = [a * Math.cos(y) + c * Math.sin(y), -a * Math.sin(y) + c * Math.cos(y)];
    }
    return [a * Math.cos(z) - b * Math.sin(z), a * Math.sin(z) + b * Math.cos(z), c];
  };
  return [
    [1, 0, 0],
    [0, 1, 0],
    [0, 0, 1],
  ].map(rotate);
}
const local = (v, ax) => ax.map((a) => dot(v, a));
const world = (v, ax) => add(add(mul(ax[0], v[0]), mul(ax[1], v[1])), mul(ax[2], v[2]));
function geometry(e, two = false) {
  const c = e.collider,
    scale = (e.transform.scale ?? [1, 1, 1]).map(Math.abs),
    ax = axes(e, two);
  const r =
    (c.radius ?? 0.5) *
    (c.shape === "capsule" && !two
      ? Math.max(scale[0], scale[2])
      : Math.max(scale[0], scale[1], two ? 0 : scale[2]));
  const h =
    c.shape === "capsule"
      ? [r, (c.half_height ?? 0.5) * scale[1] + r, r]
      : (c.half_extents ?? [0.5, 0.5, 0.5]).map((v, i) => v * scale[i]);
  const half = c.shape === "capsule" ? (c.half_height ?? 0.5) * scale[1] : 0;
  return {
    c,
    p: two ? [position(e)[0], position(e)[1], 0] : position(e),
    ax,
    h,
    r,
    half,
    round: ["circle", "sphere", "capsule"].includes(c.shape),
  };
}
function support(g, n, two) {
  if (g.round) return add(g.p, add(mul(n, g.r), mul(g.ax[1], g.half * Math.sign(dot(n, g.ax[1])))));
  return add(
    g.p,
    world(
      g.h.map((h, i) =>
        i === 2 && two
          ? 0
          : h * (Math.abs(dot(n, g.ax[i])) < 1e-7 ? 0 : Math.sign(dot(n, g.ax[i]))),
      ),
      g.ax,
    ),
  );
}
function extent(g, n, two) {
  return g.round
    ? g.r + g.half * Math.abs(dot(n, g.ax[1]))
    : g.h.reduce((s, h, i) => s + (two && i === 2 ? 0 : h * Math.abs(dot(n, g.ax[i]))), 0);
}
function segment(g) {
  return [sub(g.p, mul(g.ax[1], g.half)), add(g.p, mul(g.ax[1], g.half))];
}
function closestSegments(a, b, c, d) {
  const u = sub(b, a),
    v = sub(d, c),
    w = sub(a, c),
    aa = dot(u, u),
    bb = dot(u, v),
    cc = dot(v, v),
    dd = dot(u, w),
    ee = dot(v, w);
  let s = aa > EPS ? clamp((bb * ee - cc * dd) / (aa * cc - bb * bb || aa), 0, 1) : 0;
  let t = cc > EPS ? clamp((bb * s + ee) / cc, 0, 1) : 0;
  s = aa > EPS ? clamp((bb * t - dd) / aa, 0, 1) : 0;
  t = cc > EPS ? clamp((bb * s + ee) / cc, 0, 1) : 0;
  return [add(a, mul(u, s)), add(c, mul(v, t))];
}
function roundBox(a, b, two) {
  const [s, e] = segment(a),
    start = local(sub(s, b.p), b.ax),
    end = local(sub(e, b.p), b.ax),
    d = sub(end, start);
  const near = (t) => {
    const x = add(start, mul(d, t)),
      q = x.map((v, i) => (two && i === 2 ? v : clamp(v, -b.h[i], b.h[i])));
    return { x, q, dist: dot(sub(x, q), sub(x, q)) };
  };
  let lo = 0,
    hi = 1;
  for (let i = 0; i < 40; i++) {
    const l = (lo * 2 + hi) / 3,
      r = (lo + hi * 2) / 3;
    if (near(l).dist < near(r).dist) hi = r;
    else lo = l;
  }
  const q = near((lo + hi) / 2),
    delta = sub(q.x, q.q),
    distance = Math.sqrt(q.dist);
  if (distance >= a.r) return null;
  let normal, depth;
  if (distance > EPS) {
    normal = mul(delta, 1 / distance);
    depth = a.r - distance;
  } else {
    const depths = b.h.map((h, i) => h - Math.abs(q.x[i]));
    const i = depths.slice(0, two ? 2 : 3).indexOf(Math.min(...depths.slice(0, two ? 2 : 3)));
    normal = [0, 0, 0];
    normal[i] = q.x[i] >= 0 ? 1 : -1;
    depth = a.r + depths[i];
  }
  const n = world(normal, b.ax);
  return { n, depth, point: sub(add(b.p, world(q.x, b.ax)), mul(n, a.r - depth * 0.5)) };
}
/** Normal points from b toward a. All geometry uses world units. */
export function contact(player, a, b) {
  if (!a?.collider || !b?.collider) return null;
  const two = is2d(player),
    ga = geometry(a, two),
    gb = geometry(b, two);
  if (ga.c.shape === "plane" && gb.c.shape === "plane") return null;
  if (ga.c.shape === "plane") {
    const h = contact(player, b, a);
    return h ? { ...h, n: mul(h.n, -1) } : null;
  }
  if (gb.c.shape === "plane") {
    const n = unit(world(gb.c.normal ?? [0, 1, 0], gb.ax)),
      depth = extent(ga, n, two) - dot(sub(ga.p, gb.p), n);
    return depth > 0 ? { n, depth, point: support(ga, mul(n, -1), two) } : null;
  }
  if (ga.round && gb.round) {
    const [a0, a1] = segment(ga),
      [b0, b1] = segment(gb),
      [pa, pb] = closestSegments(a0, a1, b0, b1),
      delta = sub(pa, pb),
      distance = len(delta),
      depth = ga.r + gb.r - distance;
    if (depth <= 0) return null;
    const n = unit(delta);
    return { n, depth, point: sub(pa, mul(n, ga.r - depth * 0.5)) };
  }
  if (ga.round) return roundBox(ga, gb, two);
  if (gb.round) {
    const h = roundBox(gb, ga, two);
    return h ? { ...h, n: mul(h.n, -1) } : null;
  }
  const tests = [...ga.ax.slice(0, two ? 2 : 3), ...gb.ax.slice(0, two ? 2 : 3)];
  if (!two)
    for (const x of ga.ax)
      for (const y of gb.ax) {
        const z = cross(x, y);
        if (len(z) > 1e-6) tests.push(unit(z));
      }
  let depth = Infinity,
    n;
  const delta = sub(ga.p, gb.p);
  for (const axis of tests) {
    const overlap = extent(ga, axis, two) + extent(gb, axis, two) - Math.abs(dot(delta, axis));
    if (overlap <= 0) return null;
    if (overlap < depth) {
      depth = overlap;
      n = mul(axis, dot(delta, axis) >= 0 ? 1 : -1);
    }
  }
  // Clamp the contact to both faces' tangential overlap, avoiding arbitrary corner torques.
  const sa = support(ga, mul(n, -1), two),
    sb = support(gb, n, two);
  const onB = add(
    gb.p,
    world(
      local(sub(ga.p, gb.p), gb.ax).map((v, i) => clamp(v, -gb.h[i], gb.h[i])),
      gb.ax,
    ),
  );
  const onA = add(
    ga.p,
    world(
      local(sub(gb.p, ga.p), ga.ax).map((v, i) => clamp(v, -ga.h[i], ga.h[i])),
      ga.ax,
    ),
  );
  const mid = mul(add(onA, onB), 0.5);
  const point = add(mid, mul(n, (dot(sa, n) + dot(sb, n)) * 0.5 - dot(mid, n)));
  return { n, depth, point };
}
export function buildTilemapSpans(scene) {
  const out = [];
  for (const tm of scene.tilemaps ?? []) {
    const solids = new Set(tm.solid_tiles ?? []),
      s = tm.tile_size ?? 1,
      origin = tm.origin ?? [0, 0];
    for (let row = 0; row < tm.height; row++)
      for (let col = 0; col < tm.width;) {
        if (!solids.has(tm.tiles[row * tm.width + col])) {
          col++;
          continue;
        }
        const start = col;
        while (col < tm.width && solids.has(tm.tiles[row * tm.width + col])) col++;
        out.push({
          name: `@tilemap:${tm.name}:${row}:${start}`,
          tilemap: true,
          tags: [],
          transform: {
            position: [
              origin[0] + (start + (col - start) / 2) * s,
              origin[1] + (tm.height - row - 0.5) * s,
              0,
            ],
            rotation_deg: [0, 0, 0],
            scale: [1, 1, 1],
          },
          body: {
            body_type: "static",
            friction: tm.friction ?? 0.5,
            restitution: tm.restitution ?? 0,
          },
          collider: {
            shape: "box",
            half_extents: [((col - start) * s) / 2, s / 2, 0.5],
            layer: 1,
            mask: ALL,
          },
          v: [0, 0, 0],
          w: [0, 0, 0],
        });
      }
  }
  return out;
}
const colliders = (p) => [
  ...sorted(p).filter((e) => e.collider),
  ...(is2d(p) ? buildTilemapSpans(p.scene) : []),
];
function inertiaDiagonal(e, g, two) {
  const m = 1 / invMass(e),
    h = g.h;
  const inertia = g.round
    ? [0.4 * m * g.r * g.r, 0.4 * m * g.r * g.r, 0.4 * m * g.r * g.r]
    : [
        (m * (h[1] ** 2 + h[2] ** 2)) / 3,
        (m * (h[0] ** 2 + h[2] ** 2)) / 3,
        (m * (h[0] ** 2 + h[1] ** 2)) / 3,
      ];
  if (two && g.round) inertia[2] = (m * g.r * g.r) / 2;
  return inertia;
}
function inverseInertia(e, torque, two) {
  if (!invMass(e) || e.body.fixed_rotation || patches.has(e)) return [0, 0, 0];
  const g = geometry(e, two),
    inertia = inertiaDiagonal(e, g, two);
  if (two) return [0, 0, torque[2] / Math.max(EPS, inertia[2])];
  return world(
    local(torque, g.ax).map((v, i) => v / Math.max(EPS, inertia[i])),
    g.ax,
  );
}
function impulse(p, e, j, at) {
  if (!invMass(e)) return;
  e.v = add(e.v ?? [0, 0, 0], mul(j, invMass(e)));
  e.w = add(e.w ?? [0, 0, 0], inverseInertia(e, cross(sub(at, position(e)), j), is2d(p)));
}
function boxManifold(p, a, b, h) {
  if (a.collider.shape !== "box" || b.collider.shape !== "box" || is2d(p)) return [h.point];
  const ga = geometry(a),
    gb = geometry(b),
    align = (g) => Math.max(...g.ax.map((axis) => Math.abs(dot(axis, h.n))));
  const ref = align(ga) >= align(gb) ? ga : gb,
    inc = ref === ga ? gb : ga,
    normal = ref === ga ? mul(h.n, -1) : h.n;
  const index = ref.ax.map((axis) => Math.abs(dot(axis, normal))).indexOf(align(ref));
  if (index < 0 || Math.abs(dot(ref.ax[index], normal)) < 0.999) return [h.point];
  const incIndex = inc.ax.map((axis) => Math.abs(dot(axis, normal))).indexOf(align(inc));
  if (incIndex < 0) return [h.point];
  const side = dot(inc.ax[incIndex], normal) > 0 ? -1 : 1,
    center = add(inc.p, mul(inc.ax[incIndex], inc.h[incIndex] * side)),
    tangents = [0, 1, 2].filter((i) => i !== incIndex);
  let polygon = [
    [-1, -1],
    [1, -1],
    [1, 1],
    [-1, 1],
  ].map(([x, y]) =>
    add(
      center,
      add(
        mul(inc.ax[tangents[0]], inc.h[tangents[0]] * x),
        mul(inc.ax[tangents[1]], inc.h[tangents[1]] * y),
      ),
    ),
  );
  for (const axis of [0, 1, 2].filter((i) => i !== index))
    for (const sign of [-1, 1]) {
      const n = mul(ref.ax[axis], sign),
        limit = dot(ref.p, n) + ref.h[axis],
        clipped = [];
      for (let i = 0; i < polygon.length; i++) {
        const from = polygon[i],
          to = polygon[(i + 1) % polygon.length],
          da = dot(from, n) - limit,
          db = dot(to, n) - limit;
        if (da <= EPS) clipped.push(from);
        if ((da < 0 && db > 0) || (da > 0 && db < 0))
          clipped.push(add(from, mul(sub(to, from), da / (da - db))));
      }
      polygon = clipped;
      if (!polygon.length) return [h.point];
    }
  const face = dot(ref.p, normal) + ref.h[index];
  const points = polygon
    .filter((point) => dot(point, normal) - face <= 0.001)
    .map((point) => add(point, mul(normal, (face - dot(point, normal)) * 0.5)));
  return points.length ? points : [h.point];
}
function resolve(p, a, b, h) {
  const ia = invMass(a),
    ib = invMass(b),
    total = ia + ib;
  if (!total) return;
  const points = boxManifold(p, a, b, h);
  const correction = mul(h.n, (Math.max(0, h.depth - 0.00005) * 0.8) / total);
  if (ia) a.transform.position = add(position(a), mul(correction, ia));
  if (ib) b.transform.position = sub(position(b), mul(correction, ib));
  for (const point of points) resolveVelocity(p, a, b, { ...h, point }, total);
}
function resolveVelocity(p, a, b, h, total) {
  // A flat contact patch resists spin without turning each slide into a corner impulse.
  const flatA = a.collider.shape === "box" && !invMass(b) && h.n[1] > 0.999;
  const flatB = b.collider.shape === "box" && !invMass(a) && h.n[1] < -0.999;
  if (flatA) patches.add(a);
  if (flatB) patches.add(b);
  const ra = sub(h.point, position(a)),
    rb = sub(h.point, position(b));
  const relative = () =>
    sub(
      add(a.v ?? [0, 0, 0], flatA ? [0, 0, 0] : cross(a.w ?? [0, 0, 0], ra)),
      add(b.v ?? [0, 0, 0], flatB ? [0, 0, 0] : cross(b.w ?? [0, 0, 0], rb)),
    );
  if (flatA) a.flatSupport = true;
  if (flatB) b.flatSupport = true;
  const rel = relative(),
    speed = dot(rel, h.n);
  if (speed >= 0) {
    patches.delete(a);
    patches.delete(b);
    return;
  }
  const denom = (n) =>
    total +
    dot(
      n,
      add(
        cross(inverseInertia(a, cross(ra, n), is2d(p)), ra),
        cross(inverseInertia(b, cross(rb, n), is2d(p)), rb),
      ),
    );
  const restitution =
    Math.abs(speed) < 0.5 ? 0 : ((a.body?.restitution ?? 0) + (b.body?.restitution ?? 0)) * 0.5;
  const j = (-(1 + restitution) * speed) / Math.max(EPS, denom(h.n)),
    jn = mul(h.n, j);
  impulse(p, a, jn, h.point);
  impulse(p, b, mul(jn, -1), h.point);
  const after = relative(),
    tangent = sub(after, mul(h.n, dot(after, h.n)));
  if (len(tangent) > EPS) {
    const t = unit(tangent),
      friction = Math.sqrt((a.body?.friction ?? 0.5) * (b.body?.friction ?? 0.5));
    const jt = clamp(-dot(after, t) / Math.max(EPS, denom(t)), -j * friction, j * friction);
    impulse(p, a, mul(t, jt), h.point);
    impulse(p, b, mul(t, -jt), h.point);
  }
  if (flatA) a.flatSupport = true;
  if (flatB) b.flatSupport = true;
  patches.delete(a);
  patches.delete(b);
}
function impactFlag(p, name, watch, value) {
  if (!watch.spec.parameter) return;
  const e = p.entities.get(name),
    params = e?.animation?.machine?.parameters,
    key = watch.spec.parameter;
  if (params && key in params)
    params[key] = typeof params[key] === "object" ? { ...params[key], value } : value;
  p.world?.setAnimationParameter?.(name, key, value);
}
function recordImpact(p, a, b, h, speed) {
  if (speed <= 0) return;
  for (const [actor, other, n] of [
    [a, b, h.n],
    [b, a, mul(h.n, -1)],
  ]) {
    const w = engineState(p).watches.get(actor.name);
    if (!w || speed < w.spec.minSpeed) continue;
    const old = w.current;
    if (
      old?.tick === p.tick &&
      (old.speed > speed || (old.speed === speed && old.other <= other.name))
    )
      continue;
    w.current = {
      tick: p.tick,
      other: other.name,
      speed,
      point: [...h.point],
      normal: [...n],
      remainingTicks: w.spec.recoveryTicks,
    };
    impactFlag(p, actor.name, w, true);
  }
}
// Scene anchors and hinge axes are in world space. Bind both frames once, before
// gravity moves either body, and rebind if a named entity is replaced.
function bindJoint(p, desc, a, b) {
  const two = is2d(p),
    distance = desc.kind === "distance",
    pa = planar(p, desc.anchor_a ?? (distance ? position(a) : desc.anchor_b ?? position(invMass(b) ? a : b))),
    pb = planar(p, distance ? desc.anchor_b ?? position(b) : pa),
    z = [0, 0, 1],
    axis = two ? z : unit(desc.axis ?? z, z),
    ref = unit(cross(Math.abs(axis[1]) < 0.9 ? [0, 1, 0] : [1, 0, 0], axis)),
    target = desc.length ?? len(sub(pb, pa)),
    min = Math.max(0, desc.min_length ?? desc.min_distance ?? target),
    max = Math.max(min, desc.max_length ?? desc.max_distance ?? target);
  function frame(e, anchor) {
    const ax = axes(e, two);
    return {
      offset: local(planar(p, sub(anchor, position(e))), ax),
      axis: local(axis, ax),
      ref: local(ref, ax),
    };
  }
  return {
    a, b, two, distance, min, max,
    fa: frame(a, pa),
    fb: frame(b, pb),
    limits: desc.kind === "fixed" ? [0, 0] : desc.limits_deg?.map((v) => v * RAD),
  };
}

function sceneJoints(p, cache) {
  if (!p.scene.joints?.length) return null;
  const joints = [], connected = new Set(), members = new Set();
  for (const desc of p.scene.joints) {
    if (!["fixed", "revolute", "distance"].includes(desc.kind)) continue;
    const a = p.entities.get(desc.entity_a), b = p.entities.get(desc.entity_b);
    if (!a?.collider || !b?.collider || a === b || !(invMass(a) + invMass(b))) continue;
    let joint = cache.get(desc);
    if (joint?.a !== a || joint.b !== b) {
      joint = bindJoint(p, desc, a, b);
      cache.set(desc, joint);
    }
    joints.push(joint);
    members.add(a);
    members.add(b);
    if (!desc.collide_connected) connected.add([a.name, b.name].sort().join("\0"));
  }
  return { joints, connected, members };
}

// Angular velocities are world-space vectors. Rotate the basis about that
// vector, then convert back to the same XYZ Euler convention used by axes().
function rotateBody(e, axis, angle, two) {
  if (Math.abs(angle) < EPS) return;
  const r = e.transform.rotation_deg ??= [0, 0, 0];
  if (two || (Math.abs(axis[2]) === 1 && !axis[0] && !axis[1])) {
    r[2] += axis[2] * angle / RAD;
    return;
  }
  const c = Math.cos(angle), s = Math.sin(angle),
    [x, y, z] = axes(e).map((v) =>
      add(add(mul(v, c), mul(cross(axis, v), s)), mul(axis, dot(axis, v) * (1 - c))),
    ),
    horizontal = Math.hypot(x[0], x[1]);
  r[0] = horizontal > EPS ? Math.atan2(y[2], z[2]) / RAD : 0;
  r[1] = Math.atan2(-x[2], horizontal) / RAD;
  r[2] = (horizontal > EPS ? Math.atan2(x[1], x[0]) : Math.atan2(-y[0], y[1])) / RAD;
}

// Correct drift separately from impulses so a positional error cannot add energy.
function projectJoint(p, j) {
  const { a, b, fa, fb, two, limits } = j,
    ia = invMass(a), ib = invMass(b),
    wa = a.body?.fixed_rotation ? 0 : ia, wb = b.body?.fixed_rotation ? 0 : ib;
  let ax = axes(a, two), bx = axes(b, two);
  function align(n, angle) {
    if (Math.abs(angle) < EPS || !(wa + wb)) return;
    rotateBody(a, n, angle * wa / (wa + wb), two);
    rotateBody(b, n, -angle * wb / (wa + wb), two);
    ax = axes(a, two);
    bx = axes(b, two);
  }
  if (!j.distance) {
    if (!two) {
      const u = world(fa.axis, ax), v = world(fb.axis, bx), normal = cross(u, v);
      align(unit(normal, world(fa.ref, ax)), Math.atan2(len(normal), dot(u, v)));
    }
    j.axis = world(fa.axis, ax);
    if (limits) {
      const u = world(fa.ref, ax), v = world(fb.ref, bx),
        angle = Math.atan2(dot(j.axis, cross(u, v)), dot(u, v));
      j.angle = clamp(angle, ...limits);
      align(j.axis, angle - j.angle);
    }
  }
  j.ra = world(fa.offset, ax);
  j.rb = world(fb.offset, bx);
  const delta = planar(p, sub(add(position(b), j.rb), add(position(a), j.ra)));
  let correction = delta;
  if (j.distance) {
    j.normal = unit(delta, [1, 0, 0]);
    const d = len(delta);
    j.length = clamp(d, j.min, j.max);
    correction = mul(j.normal, d - j.length);
  }
  if (ia) a.transform.position = add(position(a), mul(correction, ia / (ia + ib)));
  if (ib) b.transform.position = sub(position(b), mul(correction, ib / (ia + ib)));
}

// Each row cancels relative speed along one constrained direction. Precompute
// the angular response once per substep and iterate in scene order.
function solveJointVelocities({ joints, members }, two) {
  const rows = [], inverse = new Map();
  for (const e of members) {
    if (!invMass(e) || e.body.fixed_rotation) continue;
    const g = geometry(e, two), inertia = inertiaDiagonal(e, g, two);
    inverse.set(e, (t) => world(local(t, g.ax).map((v, i) =>
      two && i !== 2 ? 0 : v / Math.max(EPS, inertia[i])), g.ax));
  }
  const zero = [0, 0, 0], basis = [[1, 0, 0], [0, 1, 0], [0, 0, 1]];
  for (const { a, b, ra, rb, axis, angle, limits, distance, normal, length, min, max } of joints) {
    const ia = invMass(a), ib = invMass(b);
    function row(n, angular = false, side = 0) {
      const dir = angular ? zero : n,
        ta = angular ? n : cross(ra, n), tb = angular ? n : cross(rb, n),
        da = inverse.get(a)?.(ta) ?? zero, db = inverse.get(b)?.(tb) ?? zero,
        denom = (angular ? 0 : ia + ib) + dot(ta, da) + dot(tb, db);
      if (denom < EPS) return;
      rows.push(() => {
        const speed = dot(dir, b.v) - dot(dir, a.v) + dot(tb, b.w) - dot(ta, a.w);
        if (Math.abs(speed) < EPS || side * speed < 0) return;
        const impulse = speed / denom;
        for (let i = 0; i < 3; i++) {
          a.v[i] += dir[i] * impulse * ia;
          b.v[i] -= dir[i] * impulse * ib;
          a.w[i] += da[i] * impulse;
          b.w[i] -= db[i] * impulse;
        }
      });
    }
    if (distance && max > EPS) {
      if (length <= min + EPS || length >= max - EPS)
        row(normal, false, min === max ? 0 : length <= min + EPS ? -1 : 1);
      continue;
    }
    for (let i = 0; i < (two ? 2 : 3); i++) row(basis[i]);
    if (distance) continue;
    if (!two) {
      const tangent = unit(cross(axis, Math.abs(axis[1]) < 0.9 ? basis[1] : basis[0]));
      row(tangent, true);
      row(cross(axis, tangent), true);
    }
    if (limits && (angle <= limits[0] + EPS || angle >= limits[1] - EPS))
      row(axis, true, limits[0] === limits[1] ? 0 : angle <= limits[0] + EPS ? -1 : 1);
  }
  for (let pass = 0; pass < 24; pass++) for (const solve of rows) solve();
}

// Box2D reports sensor begins after solid contacts, in shape creation order.
// These are directed overlaps, even between two stationary sensors.
function collectSensorBegins(player, visitors, constraints, contacts, events) {
  for (const sensor of visitors) {
    if (!sensor.collider.is_sensor) continue;
    for (const visitor of visitors) {
      if (
        sensor === visitor ||
        !matches(sensor, visitor) ||
        constraints?.connected.has([sensor.name, visitor.name].sort().join("\0")) ||
        !contact(player, sensor, visitor)
      )
        continue;
      const key = `sensor\0${sensor.name}\0${visitor.name}`;
      contacts.add(key);
      events.set(key, {
        tick: player.tick,
        entityA: sensor.name,
        entityB: visitor.name,
        point: vec(planar(player, position(visitor))),
        normal: vec([0, 0, 0]),
        isSensor: true,
      });
    }
  }
}

/** Advance physics only. The host owns tick increments, scripts and animation. */
export function stepPhysics(player, onCollision) {
  const s = engineState(player),
    dt = player.dt ?? 1 / 60;
  for (const [name, w] of s.watches)
    if (w.current && --w.current.remainingTicks <= 0) {
      w.current = null;
      impactFlag(player, name, w, false);
    }
  stepNavigation(player);
  const bodies = colliders(player),
    constraints = sceneJoints(player, s.jointFrames),
    two = is2d(player),
    hasSensors2d = two && bodies.some((e) => e.collider.is_sensor),
    solverBodies = hasSensors2d ? bodies.filter((e) => !e.collider.is_sensor) : bodies,
    contacts = new Set(),
    events = new Map();
  let count = 1;
  for (const e of bodies) {
    e.v ??= [...(e.body?.linear_velocity ?? [0, 0, 0])];
    e.w ??= [...(e.body?.angular_velocity ?? [0, 0, 0])];
    if (e.collider.shape === "box") e.restAngles ??= [...(e.transform.rotation_deg ?? [0, 0, 0])];
    e.flatSupport = false;
    if (e.body?.ccd && e.body.body_type !== "static") {
      const g = geometry(e, two),
        size = g.round ? g.r : Math.min(...g.h.slice(0, two ? 2 : 3));
      count = Math.max(
        count,
        Math.ceil(
          (len(e.v) * dt + len(player.scene.scene.gravity ?? [0, 0, 0]) * dt * dt) /
            Math.max(0.002, size * 0.4),
        ),
      );
    }
  }
  // Bounded work for malformed scenes; normal CCD travel gets at least 2.5 samples per radius.
  count = Math.min(1024, count);
  const hdt = dt / count;
  for (let substep = 0; substep < count; substep++) {
    for (const e of bodies) {
      if (!e.body || e.body.body_type === "static" || e.parent) continue;
      // Controller-driven kinematics already moved in the script/navigation phase.
      const controlled = s.motors.get(e.name)?.tick === player.tick || s.routes.has(e.name);
      if (e.body.body_type === "dynamic")
        e.v = add(
          e.v,
          mul(
            planar(player, player.scene.scene.gravity ?? [0, -9.81, 0]),
            hdt * (e.body.gravity_scale ?? 1),
          ),
        );
      if (!controlled) e.transform.position = add(position(e), mul(planar(player, e.v), hdt));
      if (!e.body.fixed_rotation) {
        if (!two && constraints?.members.has(e))
          rotateBody(e, unit(e.w), len(e.w) * hdt, two);
        else
          e.transform.rotation_deg = add(
            e.transform.rotation_deg ?? [0, 0, 0],
            mul(two ? [0, 0, e.w[2]] : e.w, hdt / RAD),
          );
      }
      e.v = mul(e.v, 1 / (1 + (e.body.linear_damping ?? 0) * hdt));
      e.w = mul(e.w, 1 / (1 + (e.body.angular_damping ?? 0) * hdt));
    }
    for (let iteration = 0; iteration < 8; iteration++) {
      if (constraints) for (const j of constraints.joints) projectJoint(player, j);
      for (let i = 0; i < solverBodies.length; i++)
        for (let j = i + 1; j < solverBodies.length; j++) {
          const a = solverBodies[i],
            b = solverBodies[j];
          if (
            !matches(a, b) ||
            constraints?.connected.has([a.name, b.name].sort().join("\0")) ||
            (!invMass(a) &&
              !invMass(b) &&
              a.body?.body_type !== "kinematic" &&
              b.body?.body_type !== "kinematic")
          )
            continue;
          const hit = contact(player, a, b);
          if (!hit) continue;
          const key = [a.name, b.name].sort().join("\0"),
            sensor = !!(a.collider.is_sensor || b.collider.is_sensor);
          contacts.add(key);
          if (!events.has(key)) {
            events.set(key, {
              tick: player.tick,
              entityA: a.name,
              entityB: b.name,
              point: vec(hit.point),
              normal: vec(mul(hit.n, -1)),
              isSensor: sensor,
            });
            if (!sensor) recordImpact(player, a, b, hit, Math.max(0, -dot(sub(a.v, b.v), hit.n)));
          }
          if (!sensor) resolve(player, a, b, hit);
        }
    }
    if (constraints) {
      for (const j of constraints.joints) projectJoint(player, j);
      solveJointVelocities(constraints, two);
    }
  }
  for (const e of bodies)
    if (e.flatSupport && !constraints?.members.has(e) && (e.body?.friction ?? 0.5) > 0 && !e.body.fixed_rotation) {
      const damping = Math.exp(-12 * (e.body.friction ?? 0.5) * dt);
      e.w = mul(e.w, damping);
      for (const axis of two ? [2] : [0, 2]) {
        e.transform.rotation_deg[axis] =
          e.restAngles[axis] +
          (e.transform.rotation_deg[axis] - e.restAngles[axis]) * Math.exp(-16 * dt);
        if (Math.abs(e.w[axis]) < 0.001) e.w[axis] = 0;
      }
    }
  if (hasSensors2d) {
    const visitors = [...player.entities.values()].filter((e) => e.collider);
    for (const body of bodies) if (body.tilemap) visitors.push(body);
    collectSensorBegins(player, visitors, constraints, contacts, events);
  }
  for (const [key, event] of events) if (!s.contacts.has(key)) onCollision?.(event);
  s.contacts = contacts;
  player.activeContacts = contacts;
  placeOrbit(player);
}
function rayShape(e, origin, d, maxDistance, two, inflate = 0) {
  const g = geometry(e, two),
    o = local(sub(origin, g.p), g.ax),
    v = local(d, g.ax),
    shape = g.c.shape;
  const make = (t, n) => ({
    entity: e.name,
    point: vec(add(origin, mul(d, t))),
    normal: vec(world(n, g.ax)),
    distance: t,
  });
  if (shape === "plane") {
    const n = unit(g.c.normal ?? [0, 1, 0]),
      den = dot(v, n);
    if (Math.abs(den) < EPS) return null;
    const t = (-dot(o, n) - inflate) / den;
    return t >= 0 && t <= maxDistance ? { ...make(t, mul(n, den < 0 ? 1 : -1)), exit: null } : null;
  }
  let roots = [];
  if (g.round) {
    const r = g.r + inflate;
    const sphere = (center, accept = () => true) => {
      const q = sub(o, center),
        vv = two ? [v[0], v[1], 0] : v,
        qq = two ? [q[0], q[1], 0] : q,
        A = dot(vv, vv),
        b = dot(qq, vv),
        c = dot(qq, qq) - r * r,
        disc = b * b - A * c;
      if (A < EPS || disc < 0) return;
      for (const t of [(-b - Math.sqrt(disc)) / A, (-b + Math.sqrt(disc)) / A]) {
        const pt = add(o, mul(v, t));
        if (accept(pt)) roots.push([t, unit(sub(pt, center))]);
      }
    };
    if (shape === "capsule" && g.half > EPS) {
      sphere([0, -g.half, 0], (p) => p[1] <= -g.half + EPS);
      sphere([0, g.half, 0], (p) => p[1] >= g.half - EPS);
      const A = v[0] ** 2 + (two ? 0 : v[2] ** 2),
        b = o[0] * v[0] + (two ? 0 : o[2] * v[2]),
        c = o[0] ** 2 + (two ? 0 : o[2] ** 2) - r * r,
        disc = b * b - A * c;
      if (A > EPS && disc >= 0)
        for (const t of [(-b - Math.sqrt(disc)) / A, (-b + Math.sqrt(disc)) / A]) {
          const pt = add(o, mul(v, t));
          if (Math.abs(pt[1]) <= g.half + EPS) roots.push([t, unit([pt[0], 0, two ? 0 : pt[2]])]);
        }
    } else sphere([0, 0, 0]);
  } else {
    let enter = -Infinity,
      exit = Infinity,
      en = [0, 0, 0],
      ex = [0, 0, 0];
    for (let i = 0; i < (two ? 2 : 3); i++) {
      const half = g.h[i] + inflate;
      if (Math.abs(v[i]) < EPS) {
        if (Math.abs(o[i]) > half) return null;
        continue;
      }
      let a = (-half - o[i]) / v[i],
        b = (half - o[i]) / v[i],
        na = [0, 0, 0],
        nb = [0, 0, 0];
      na[i] = -1;
      nb[i] = 1;
      if (a > b) {
        [a, b] = [b, a];
        [na, nb] = [nb, na];
      }
      if (a > enter) {
        enter = a;
        en = na;
      }
      if (b < exit) {
        exit = b;
        ex = nb;
      }
      if (enter > exit) return null;
    }
    roots = [
      [enter, en],
      [exit, ex],
    ];
  }
  roots.sort((a, b) => a[0] - b[0]);
  if (!roots.length) return null;
  const entry = roots[0],
    exit = roots.at(-1);
  if (exit[0] < 0 || entry[0] > maxDistance || (two && entry[0] < 0)) return null;
  const start = Math.max(0, entry[0]),
    normal = entry[0] < 0 ? mul(v, -1) : entry[1];
  return {
    ...make(start, unit(normal)),
    exit: exit[0] <= maxDistance && exit[0] >= start ? make(exit[0], exit[1]) : null,
  };
}
function castAll(p, origin, dir, maxDistance, exclude, options = {}) {
  if (
    !finite(origin) ||
    !finite(dir) ||
    !(maxDistance > 0) ||
    !Number.isFinite(maxDistance) ||
    len(planar(p, dir)) < EPS
  )
    return [];
  const d = unit(planar(p, dir)),
    o = planar(p, origin),
    hits = [];
  for (const e of colliders(p)) {
    if (e.name === exclude || e.collider.is_sensor || !(layer(e) & (options.layers ?? ALL)))
      continue;
    const h = rayShape(e, o, d, maxDistance, is2d(p), options.inflate ?? 0);
    if (h) hits.push(h);
  }
  return hits.sort((a, b) => a.distance - b.distance || compareNames(a.entity, b.entity));
}
export function raycastAll(p, origin, dir, maxDistance, ignoreEntity = null) {
  return castAll(p, origin, dir, maxDistance, ignoreEntity);
}
export function raycastSpan(p, origin, dir, maxDistance, ignoreEntity = null) {
  return raycastAll(p, origin, dir, maxDistance, ignoreEntity)[0] ?? null;
}
export function raycast(p, origin, dir, maxDistance, ignoreEntity = null) {
  const span = raycastSpan(p, origin, dir, maxDistance, ignoreEntity);
  if (!span) return null;
  const { exit, ...entry } = span;
  return entry;
}
export function fireRound(p, spec) {
  if (
    !spec ||
    !Number.isFinite(spec.energy) ||
    spec.energy <= 0 ||
    !Number.isFinite(spec.momentum) ||
    spec.momentum < 0 ||
    Object.values(spec.resistanceByTag ?? {}).some((r) => !Number.isFinite(r) || r < 0)
  )
    return [];
  let energy = spec.energy;
  const out = [],
    d = unit(spec.direction);
  for (const span of raycastAll(p, spec.origin, spec.direction, spec.maxDistance, spec.exclude)) {
    const e = p.entities.get(span.entity),
      costs = (e?.tags ?? [])
        .filter((t) => Object.hasOwn(spec.resistanceByTag ?? {}, t))
        .map((t) => spec.resistanceByTag[t]);
    const energyIn = energy;
    energy =
      costs.length && span.exit
        ? Math.max(0, energy - Math.max(...costs) * (span.exit.distance - span.distance))
        : 0;
    const amount =
      spec.momentum * (Math.sqrt(energyIn / spec.energy) - Math.sqrt(energy / spec.energy));
    if (e && amount > 0) impulse(p, e, mul(d, amount), [span.point.x, span.point.y, span.point.z]);
    out.push({
      ...span,
      exit: energy > 0 ? span.exit : null,
      energyIn,
      energyOut: energy,
      impulse: amount,
    });
    if (energy <= 0) break;
  }
  return out;
}
export function overlapSphere(p, origin, radius, options = {}) {
  if (!finite(origin) || !Number.isFinite(radius) || radius < 0) return [];
  const probe = {
    transform: { position: planar(p, origin), scale: [1, 1, 1] },
    collider: { shape: "sphere", radius: Math.max(radius, EPS) },
  };
  return sorted(p)
    .filter(
      (e) =>
        e.collider &&
        e.name !== options.exclude &&
        layer(e) & (options.layers ?? ALL) &&
        contact(p, probe, e),
    )
    .sort(
      (a, b) =>
        len(sub(planar(p, position(a)), planar(p, origin))) -
          len(sub(planar(p, position(b)), planar(p, origin))) || compareNames(a.name, b.name),
    )
    .map((e) => e.name);
}
export const overlap = overlapSphere;
export function hasLineOfSight(p, origin, target, options = {}) {
  const e = p.entities.get(target);
  if (!e || target === options.exclude || !finite(origin)) return false;
  const delta = sub(planar(p, position(e)), planar(p, origin)),
    distance = len(delta);
  if (distance < EPS) return true;
  const hits = castAll(p, origin, delta, distance, options.exclude, {
    layers: options.layers ?? ALL,
  });
  return !hits.length || hits[0].entity === target;
}
export function visionCone(p, origin, direction, radius, halfAngleDeg, options = {}) {
  if (
    !finite(direction) ||
    len(planar(p, direction)) < EPS ||
    !Number.isFinite(halfAngleDeg) ||
    halfAngleDeg < 0 ||
    halfAngleDeg > 180
  )
    return [];
  const d = unit(planar(p, direction)),
    cos = Math.cos(halfAngleDeg * RAD);
  return overlapSphere(p, origin, radius, options).filter((name) => {
    const v = sub(planar(p, position(p.entities.get(name))), planar(p, origin)),
      distance = len(v);
    return (
      distance <= radius &&
      dot(v, d) >= (cos - 1e-6) * distance &&
      hasLineOfSight(p, origin, name, {
        exclude: options.exclude,
        layers: options.occluders ?? ALL,
      })
    );
  });
}
export function interactionTarget(p, actor, arc) {
  const e = p.entities.get(actor);
  if (!e || !arc) return null;
  const direction = arc.direction ?? world(is2d(p) ? [1, 0, 0] : [0, 0, -1], axes(e, is2d(p)));
  return (
    visionCone(p, position(e), direction, arc.range, arc.halfAngleDeg ?? 60, {
      layers: arc.layers,
      occluders: arc.occluders,
      exclude: actor,
    }).find((n) => !arc.tag || (p.entities.get(n).tags ?? []).includes(arc.tag)) ?? null
  );
}
function buildSurface(p, spec) {
  if (!spec) return null;
  const nodes = [],
    links = [],
    two = is2d(p);
  if (spec.kind === "grid" && two) {
    const { origin, size, cellSize: step } = spec,
      [width, height] = size ?? [];
    if (
      !Array.isArray(origin) ||
      !origin.every(Number.isFinite) ||
      origin.length !== 2 ||
      !Number.isInteger(width) ||
      !Number.isInteger(height) ||
      width < 1 ||
      height < 1 ||
      width * height > 262144 ||
      !Number.isFinite(step) ||
      step <= 0
    )
      return null;
    const blocked = new Set();
    for (const [x, y] of spec.blocked ?? []) {
      if (
        !Number.isInteger(x) ||
        !Number.isInteger(y) ||
        x < 0 ||
        y < 0 ||
        x >= width ||
        y >= height
      )
        return null;
      blocked.add(y * width + x);
    }
    for (let i = 0; i < width * height; i++) {
      nodes.push([
        origin[0] + ((i % width) + 0.5) * step,
        origin[1] + (Math.floor(i / width) + 0.5) * step,
        0,
      ]);
      links.push([]);
    }
    for (let i = 0; i < nodes.length; i++)
      if (!blocked.has(i))
        for (const j of [(i + 1) % width ? i + 1 : -1, i + width < nodes.length ? i + width : -1])
          if (j >= 0 && !blocked.has(j)) {
            links[i].push({ to: j, middle: nodes[j], width: step });
            links[j].push({ to: i, middle: nodes[i], width: step });
          }
    return {
      nodes,
      links,
      step,
      locate(point) {
        const x = Math.floor((point[0] - origin[0]) / step),
          y = Math.floor((point[1] - origin[1]) / step),
          id = y * width + x;
        return x < 0 || y < 0 || x >= width || y >= height || blocked.has(id)
          ? null
          : [id, [point[0], point[1], 0]];
      },
    };
  }
  if (spec.kind === "mesh" && !two) {
    const { vertices, triangles } = spec;
    if (
      !Array.isArray(vertices) ||
      !vertices.every(finite) ||
      !Array.isArray(triangles) ||
      !triangles.length ||
      triangles.length > 262144
    )
      return null;
    const edges = new Map(),
      faces = [];
    for (let i = 0; i < triangles.length; i++) {
      const tri = triangles[i];
      if (
        !Array.isArray(tri) ||
        tri.length !== 3 ||
        tri.some((n) => !Number.isInteger(n) || !vertices[n])
      )
        return null;
      const [a, b, c] = tri.map((n) => vertices[n]),
        u = sub(b, a),
        v = sub(c, a),
        area = u[0] * v[2] - u[2] * v[0];
      if (Math.abs(area) < 1e-7) return null;
      nodes.push(mul(add(add(a, b), c), 1 / 3));
      links.push([]);
      faces.push([a, b, c]);
      for (const [l, r] of [
        [tri[0], tri[1]],
        [tri[1], tri[2]],
        [tri[2], tri[0]],
      ]) {
        const key = [l, r].sort((x, y) => x - y).join(":"),
          previous = edges.get(key);
        if (previous === null) return null;
        if (previous !== undefined) {
          const middle = mul(add(vertices[l], vertices[r]), 0.5),
            delta = sub(vertices[l], vertices[r]),
            width = Math.hypot(delta[0], delta[2]);
          links[i].push({ to: previous, middle, width });
          links[previous].push({ to: i, middle, width });
          edges.set(key, null);
        } else edges.set(key, i);
      }
    }
    return {
      nodes,
      links,
      locate(point) {
        let best = null,
          distance = Infinity;
        for (let i = 0; i < faces.length; i++) {
          const [a, b, c] = faces[i],
            u = sub(b, a),
            v = sub(c, a),
            q = sub(point, a),
            det = u[0] * v[2] - u[2] * v[0],
            s = (q[0] * v[2] - q[2] * v[0]) / det,
            t = (u[0] * q[2] - u[2] * q[0]) / det;
          if (s < -1e-5 || t < -1e-5 || s + t > 1.00001) continue;
          const projected = add(a, add(mul(u, s), mul(v, t))),
            d = Math.abs(projected[1] - point[1]);
          if (d < distance) {
            best = [i, projected];
            distance = d;
          }
        }
        return best;
      },
    };
  }
  return null;
}
export function configureNavigation(p, surface) {
  const built = buildSurface(p, surface);
  if (!built) return false;
  const s = engineState(p);
  s.surface = built;
  s.routes.clear();
  return true;
}
export const setNavigationSurface = configureNavigation;
export function findPath(p, start, goal, radius = 0) {
  const surface = engineState(p).surface;
  if (
    !surface ||
    !finite(start) ||
    !finite(goal) ||
    !Number.isFinite(radius) ||
    radius < 0 ||
    (surface.step && radius * 2 > surface.step)
  )
    return null;
  const from = surface.locate(start),
    to = surface.locate(goal);
  if (!from || !to) return null;
  const [first, projected] = from,
    [last, end] = to,
    lift = surface.step ? [0, 0, 0] : [0, start[1] - projected[1], 0];
  const dist = new Map([[first, 0]]),
    parents = new Map(),
    heap = [];
  const compare = (a, b) => a.estimate - b.estimate || b.cost - a.cost || a.node - b.node;
  const push = (item) => {
    heap.push(item);
    let i = heap.length - 1;
    while (i > 0) {
      const parent = (i - 1) >> 1;
      if (compare(heap[parent], item) <= 0) break;
      heap[i] = heap[parent];
      i = parent;
    }
    heap[i] = item;
  };
  const pop = () => {
    const result = heap[0],
      end = heap.pop();
    if (heap.length) {
      let i = 0;
      while (i * 2 + 1 < heap.length) {
        let child = i * 2 + 1;
        if (child + 1 < heap.length && compare(heap[child + 1], heap[child]) < 0) child++;
        if (compare(end, heap[child]) <= 0) break;
        heap[i] = heap[child];
        i = child;
      }
      heap[i] = end;
    }
    return result;
  };
  const estimate = (i) => len(sub(surface.nodes[i], surface.nodes[last]));
  push({ node: first, cost: 0, estimate: estimate(first) });
  while (heap.length) {
    const { node, cost } = pop();
    if (cost > dist.get(node)) continue;
    if (node === last) {
      const path = [add(end, lift)];
      let i = last;
      while (i !== first) {
        const [prev, middle] = parents.get(i);
        const point = add(middle, lift);
        if (len(sub(path.at(-1), point)) > 1e-5) path.push(point);
        i = prev;
      }
      return path.reverse();
    }
    for (const edge of surface.links[node]) {
      if (edge.width < radius * 2) continue;
      const g = cost + len(sub(surface.nodes[node], surface.nodes[edge.to]));
      if (g < (dist.get(edge.to) ?? Infinity)) {
        dist.set(edge.to, g);
        parents.set(edge.to, [node, edge.middle]);
        push({ node: edge.to, cost: g, estimate: g + estimate(edge.to) });
      }
    }
  }
  return null;
}
export function setDestination(p, name, goal, options) {
  const e = p.entities.get(name);
  if (
    !e ||
    e.parent ||
    e.body?.body_type !== "kinematic" ||
    !e.collider ||
    e.collider.is_sensor ||
    !(options?.speed > 0) ||
    !Number.isFinite(options.speed) ||
    !(options.radius > 0) ||
    !Number.isFinite(options.radius)
  )
    return false;
  const path = findPath(p, position(e), goal, options.radius);
  engineState(p).routes.set(name, {
    path: path ?? [],
    next: 0,
    speed: options.speed,
    radius: options.radius,
    status: path ? "moving" : "unreachable",
    stalled: 0,
  });
  return !!path;
}
export function stopNavigation(p, name) {
  return engineState(p).routes.delete(name);
}
export function navigationStatus(p, name) {
  return engineState(p).routes.get(name)?.status ?? "idle";
}
function stepNavigation(p) {
  const actors = [];
  for (const [name, route] of [...engineState(p).routes].sort(([a], [b]) => compareNames(a, b))) {
    const e = p.entities.get(name);
    if (!e || route.status !== "moving") continue;
    const pos = [...position(e)];
    while (route.next < route.path.length && len(sub(route.path[route.next], pos)) < 0.02) {
      route.next++;
      route.stalled = 0;
    }
    if (route.next >= route.path.length) {
      route.status = "arrived";
      continue;
    }
    actors.push({ name, e, route, pos, goal: route.path[route.next] });
  }
  const two = is2d(p),
    cell = Math.max(0.001, ...actors.map((a) => a.route.radius * 3)),
    buckets = new Map();
  const coord = (pos) => [Math.floor(pos[0] / cell), Math.floor(pos[two ? 1 : 2] / cell)];
  for (const actor of actors) {
    const key = coord(actor.pos).join(":"),
      bucket = buckets.get(key) ?? [];
    if (bucket.length < 16) bucket.push(actor);
    buckets.set(key, bucket);
  }
  const deltas = actors.map((a) => {
    const desired = sub(a.goal, a.pos),
      distance = len(desired),
      step = Math.min(a.route.speed * p.dt, distance),
      [cx, cy] = coord(a.pos);
    let push = [0, 0, 0];
    for (let dx = -1; dx <= 1; dx++)
      for (let dy = -1; dy <= 1; dy++)
        for (const b of buckets.get(`${cx + dx}:${cy + dy}`) ?? [])
          if (a !== b) {
            const away = sub(a.pos, b.pos),
              d = len(away),
              margin = 1.5 * (a.route.radius + b.route.radius);
            if (d >= margin) continue;
            const normal = unit(away, a.name < b.name ? [1, 0, 0] : [-1, 0, 0]);
            if (!two) normal[1] = 0;
            let bias = normal;
            if (dot(normal, desired) < 0) {
              const side = two ? [-normal[1], normal[0], 0] : cross(normal, [0, 1, 0]);
              bias = add(bias, mul(side, 0.6));
            }
            push = add(push, mul(bias, 1 - d / margin));
          }
    if (len(push) > 1.5) push = mul(unit(push), 1.5);
    let direction = add(distance > EPS ? mul(desired, 1 / distance) : [0, 0, 0], push);
    if (len(direction) > 1) direction = unit(direction);
    return mul(direction, step);
  });
  actors.forEach((a, i) => {
    const result = moveCharacter(p, a.name, deltas[i], { skinWidth: 0.001, stepHeight: 0 });
    if (!result) {
      a.route.status = "blocked";
      return;
    }
    const after = [result.position.x, result.position.y, result.position.z];
    if (len(sub(after, a.goal)) + 1e-5 < len(sub(a.pos, a.goal))) a.route.stalled = 0;
    else if (++a.route.stalled >= 120) a.route.status = "blocked";
  });
}
/** Swept, subdivided character displacement with slope-aware sliding. */
export function moveCharacter(p, name, delta, options = {}) {
  const e = p.entities.get(name),
    two = is2d(p);
  if (
    !e?.collider ||
    e.collider.is_sensor ||
    e.parent ||
    e.body?.body_type !== "kinematic" ||
    !finite(delta) ||
    Object.values(options).some((v) => !Number.isFinite(v) || v < 0) ||
    options.maxSlopeDeg > 89
  )
    return null;
  const c = e.collider,
    skin = options.skinWidth ?? 0.015,
    stepHeight = options.stepHeight ?? 0.21,
    slope = Math.cos((options.maxSlopeDeg ?? 45) * RAD),
    maxSlides = Math.min(32, Math.floor(options.maxSlides ?? 4));
  const solids = colliders(p).filter((b) => b !== e && !b.collider.is_sensor && matches(e, b));
  const clear = () =>
    !solids.some((b) => {
      const h = contact(p, e, b);
      return h && h.depth > 1e-5;
    });
  const original = [...position(e)];
  if (!two && c.shape === "capsule" && options.capsuleHalfHeight !== undefined) {
    const old = c.half_height ?? 0.5,
      next = options.capsuleHalfHeight,
      sy = Math.abs(e.transform.scale?.[1] ?? 1);
    c.half_height = next;
    e.transform.position[1] += (next - old) * sy;
    if (next > old && !clear()) {
      c.half_height = old;
      e.transform.position = [...original];
    }
  }
  const g = geometry(e, two),
    size = g.round ? g.r : Math.min(...g.h.slice(0, two ? 2 : 3)),
    movement = planar(p, delta),
    steps = Math.min(4096, Math.max(1, Math.ceil(len(movement) / Math.max(0.01, size * 0.35))));
  let grounded = false,
    hitWall = false,
    hitCeiling = false,
    groundNormal = [0, 1, 0];
  const classify = (n) => {
    if (n[1] >= slope) {
      grounded = true;
      groundNormal = n;
    } else if (n[1] < -0.5) hitCeiling = true;
    else hitWall = true;
  };
  for (let i = 0; i < steps; i++) {
    const before = [...position(e)],
      part = mul(movement, 1 / steps);
    e.transform.position = add(before, part);
    for (let slide = 0; slide < maxSlides; slide++) {
      let touched = false;
      for (const b of solids) {
        const h = contact(p, e, b);
        if (!h || h.depth <= 1e-7) continue;
        touched = true;
        if (!two && Math.abs(h.n[1]) < slope && (part[0] || part[2]) && stepHeight > 0) {
          const candidate = [...position(e)],
            up = [candidate[0], before[1] + stepHeight, candidate[2]];
          e.transform.position = up;
          if (clear()) {
            // Settle onto the ledge without raising the character by the full step height.
            let low = 0,
              high = stepHeight;
            for (let j = 0; j < 20; j++) {
              const mid = (low + high) / 2;
              e.transform.position = [up[0], before[1] + mid, up[2]];
              if (clear()) high = mid;
              else low = mid;
            }
            e.transform.position = [up[0], before[1] + high + skin, up[2]];
            grounded = true;
            continue;
          }
          e.transform.position = candidate;
        }
        classify(h.n);
        let correction = mul(h.n, h.depth + skin);
        // Steep faces must not lift the actor into a climb.
        if (h.n[1] > 0 && h.n[1] < slope) {
          const flat = unit([h.n[0], 0, h.n[2]], [1, 0, 0]);
          correction = mul(flat, (h.depth + skin) / Math.max(EPS, dot(flat, h.n)));
        }
        e.transform.position = add(position(e), correction);
      }
      if (!touched) break;
    }
  }
  // A short probe reports support even for a zero-displacement tick.
  const final = [...position(e)];
  e.transform.position = add(final, [0, -Math.max(0.025, skin * 2), 0]);
  for (const b of solids) {
    const h = contact(p, e, b);
    if (h && h.n[1] >= slope) {
      grounded = true;
      groundNormal = h.n;
      break;
    }
  }
  e.transform.position = final;
  return {
    position: vec(final),
    grounded,
    hitWall,
    hitCeiling,
    groundNormal: vec(groundNormal),
    ...(c.shape === "capsule" ? { capsuleHalfHeight: c.half_height ?? 0.5 } : {}),
  };
}
export function moveThirdPerson(p, name, input = {}) {
  const e = p.entities.get(name),
    s = engineState(p);
  if (
    is2d(p) ||
    !e ||
    e.body?.body_type !== "kinematic" ||
    e.parent ||
    e.collider?.is_sensor ||
    !p.tick
  )
    return null;
  const opts = {
    right: 0,
    forward: 0,
    speed: 4,
    sprintSpeed: 7,
    acceleration: 32,
    jumpSpeed: 6,
    gravity: Math.max(0, -(p.scene.scene.gravity?.[1] ?? -9.81)),
    dodgeSpeed: 10,
    dodgeDuration: 0.18,
    dodgeCooldown: 0.6,
    turnSpeed: 12,
    lockStopDistance: 0,
    stepHeight: 0.21,
    maxSlopeDeg: 45,
    ...input,
  };
  if (
    ![opts.right, opts.forward, opts.yaw ?? 0].every(Number.isFinite) ||
    Object.entries(opts).some(
      ([key, v]) =>
        !["right", "forward", "yaw", "jump", "dodge", "sprint"].includes(key) &&
        (!Number.isFinite(v) || v < 0 || v > 10000),
    ) ||
    opts.maxSlopeDeg > 89
  )
    return null;
  const motor = s.motors.get(name) ?? {
    tick: -1,
    horizontal: [0, 0, 0],
    vertical: 0,
    jump: false,
    dodge: false,
    dash: [0, 0, 0],
    remaining: 0,
    cooldown: 0,
  };
  if (motor.tick === p.tick) return null;
  const dt = p.dt,
    rig = s.orbit?.tick === p.tick ? s.orbit : null,
    cameraDir = sub(p.camera?.target ?? [0, 0, -1], p.camera?.position ?? [0, 0, 0]);
  const yaw = opts.yaw ?? rig?.view.yaw ?? Math.atan2(cameraDir[0], -cameraDir[2]),
    front = [Math.sin(yaw), 0, -Math.cos(yaw)],
    right = [Math.cos(yaw), 0, Math.sin(yaw)];
  let wish = add(mul(front, clamp(opts.forward, -1, 1)), mul(right, clamp(opts.right, -1, 1)));
  if (len(wish) > 1) wish = unit(wish);
  const jump = opts.jump && !motor.jump && opts.jumpSpeed > 0,
    dodge =
      opts.dodge &&
      !motor.dodge &&
      motor.cooldown <= 0 &&
      opts.dodgeSpeed > 0 &&
      opts.dodgeDuration > 0;
  const moveOpts = { stepHeight: opts.stepHeight, maxSlopeDeg: opts.maxSlopeDeg },
    before = [...position(e)];
  const grounded = moveCharacter(p, name, [0, 0, 0], moveOpts)?.grounded;
  if ((jump || dodge) && motor.remaining <= 0 && motor.vertical <= 0 && grounded) {
    if (jump) motor.vertical = opts.jumpSpeed;
    else {
      motor.dash = mul(unit(wish, front), opts.dodgeSpeed);
      motor.remaining = opts.dodgeDuration;
      motor.cooldown = opts.dodgeCooldown;
    }
  }
  motor.jump = !!opts.jump;
  motor.dodge = !!opts.dodge;
  motor.tick = p.tick;
  const dodging = motor.remaining > 0;
  let planarDelta;
  if (dodging) {
    motor.horizontal = [0, 0, 0];
    planarDelta = mul(motor.dash, Math.min(motor.remaining, dt));
  } else {
    const goal = mul(wish, opts.sprint ? opts.sprintSpeed : opts.speed),
      difference = sub(goal, motor.horizontal),
      maxChange = opts.acceleration * dt;
    motor.horizontal = add(
      motor.horizontal,
      len(difference) > maxChange ? mul(unit(difference), maxChange) : difference,
    );
    planarDelta = mul(motor.horizontal, dt);
  }
  const targetYaw = rig?.subject === name ? rig.view.targetYaw : undefined;
  const lockFacing =
    targetYaw === undefined ? null : [Math.sin(targetYaw), 0, -Math.cos(targetYaw)];
  if (lockFacing && opts.lockStopDistance > 0) {
    const excess =
      dot(planarDelta, lockFacing) - Math.max(0, rig.targetDistance - opts.lockStopDistance);
    if (excess > 0) {
      planarDelta = sub(planarDelta, mul(lockFacing, excess));
      motor.horizontal = sub(
        motor.horizontal,
        mul(lockFacing, Math.max(0, dot(motor.horizontal, lockFacing))),
      );
    }
  }
  motor.remaining = Math.max(0, motor.remaining - dt);
  motor.cooldown = Math.max(0, motor.cooldown - dt);
  motor.vertical = Math.max(-10000, motor.vertical - opts.gravity * dt);
  const movement = moveCharacter(p, name, add(planarDelta, [0, motor.vertical * dt, 0]), moveOpts);
  if (!movement) return null;
  const velocity = mul(sub(position(e), before), 1 / dt);
  if ((movement.grounded && motor.vertical < 0) || (movement.hitCeiling && motor.vertical > 0))
    motor.vertical = 0;
  if (movement.hitWall) {
    motor.remaining = 0;
    motor.horizontal = [velocity[0], 0, velocity[2]];
  }
  const facing = lockFacing ?? planarDelta;
  if (opts.turnSpeed > 0 && len(facing) > EPS) {
    const current = -(e.transform.rotation_deg?.[1] ?? 0) * RAD,
      next =
        current +
        clamp(
          wrap(Math.atan2(facing[0], -facing[2]) - current),
          -opts.turnSpeed * dt,
          opts.turnSpeed * dt,
        );
    e.transform.rotation_deg = [0, -next / RAD, 0];
  }
  s.motors.set(name, motor);
  return {
    ...movement,
    velocity: vec(velocity),
    planarSpeed: Math.hypot(velocity[0], velocity[2]),
    dodging,
  };
}
export function orbitCamera(p, subject, input = {}) {
  const e = p.entities.get(subject);
  if (is2d(p) || !e) return null;
  const opts = {
    lookX: 0,
    lookY: 0,
    distance: 4.5,
    height: 0.55,
    radius: 0.22,
    response: 14,
    layers: ALL,
    lockYawOffset: 0,
    ...input,
  };
  if (
    ![
      opts.lookX,
      opts.lookY,
      opts.height,
      opts.lockYawOffset,
      opts.yaw ?? 0,
      opts.pitch ?? 0,
      opts.distance,
      opts.radius,
      opts.response,
    ].every(Number.isFinite) ||
    opts.distance < 0.05 ||
    opts.distance > 10000 ||
    opts.radius < 0.001 ||
    opts.radius > 100 ||
    opts.response < 0 ||
    opts.response > 1000 ||
    Math.abs(opts.height) > 10000
  )
    return null;
  const s = engineState(p),
    old = s.orbit?.subject === subject ? s.orbit : null,
    pivot = add(position(e), [0, opts.height, 0]),
    target = p.entities.get(opts.lockTarget),
    delta = target && target !== e ? sub(position(target), pivot) : null,
    locked = !!delta && Math.hypot(delta[0], delta[2]) > 0.001;
  const targetYaw = locked ? Math.atan2(delta[0], -delta[2]) : undefined;
  const goalYaw = wrap(
    locked
      ? targetYaw + wrap(opts.lockYawOffset)
      : wrap(opts.yaw ?? old?.goalYaw ?? 0) + wrap(opts.lookX),
  );
  const goalPitch = clamp(
    locked
      ? Math.atan2(-delta[1], Math.hypot(delta[0], delta[2]))
      : (opts.pitch ?? old?.goalPitch ?? 0.25) + opts.lookY,
    -1.45,
    1.45,
  );
  const t = opts.response === 0 ? 1 : 1 - Math.exp(-opts.response * p.dt),
    view = {
      yaw: old ? wrap(old.view.yaw + wrap(goalYaw - old.view.yaw) * t) : goalYaw,
      pitch: old ? old.view.pitch + (goalPitch - old.view.pitch) * t : goalPitch,
      locked,
      ...(locked ? { targetYaw } : {}),
    };
  s.orbit = {
    tick: p.tick,
    subject,
    input: opts,
    view,
    goalYaw,
    goalPitch,
    arm: old ? old.arm + (opts.distance - old.arm) * t : opts.distance,
    targetDistance: locked ? Math.hypot(delta[0], delta[2]) : undefined,
  };
  return { ...view };
}
function placeOrbit(p) {
  const rig = engineState(p).orbit;
  if (!rig || rig.tick !== p.tick) return;
  const e = p.entities.get(rig.subject);
  if (!e) return;
  const { view, input } = rig,
    pivot = add(position(e), [0, input.height, 0]),
    toward = [
      Math.sin(view.yaw) * Math.cos(view.pitch),
      -Math.sin(view.pitch),
      -Math.cos(view.yaw) * Math.cos(view.pitch),
    ],
    back = mul(toward, -1);
  if (input.layers !== 0) {
    const h = castAll(p, pivot, back, rig.arm, rig.subject, {
      layers: input.layers,
      inflate: input.radius,
    })[0];
    if (h) rig.arm = Math.max(0, h.distance - 0.01);
  }
  p.camera ??= {};
  p.camera.position = add(pivot, mul(back, rig.arm));
  p.camera.target = rig.arm < 0.01 ? add(p.camera.position, toward) : pivot;
  p.camera.up = [0, 1, 0];
}
export function createPhysicsEngine(player) {
  const s = engineState(player);
  const impacts = {
    watch(name, spec) {
      const e = player.entities.get(name),
        params = e?.animation?.machine?.parameters;
      if (
        !e?.body ||
        !e.collider ||
        e.collider.is_sensor ||
        !spec ||
        !Number.isFinite(spec.minSpeed) ||
        spec.minSpeed <= 0 ||
        !Number.isInteger(spec.recoveryTicks) ||
        spec.recoveryTicks <= 0 ||
        (spec.parameter &&
          !(
            typeof params?.[spec.parameter] === "boolean" ||
            params?.[spec.parameter]?.type === "flag"
          ))
      )
        return false;
      this.stop(name);
      const watch = { spec: { ...spec }, current: null };
      s.watches.set(name, watch);
      impactFlag(player, name, watch, false);
      return true;
    },
    get(name) {
      const hit = s.watches.get(name)?.current;
      return hit ? structuredClone(hit) : null;
    },
    stop(name) {
      const watch = s.watches.get(name);
      if (!watch) return false;
      impactFlag(player, name, watch, false);
      return s.watches.delete(name);
    },
  };
  const apiMethods = {
    impacts,
    moveCharacter: (name, dx, dy, dz = 0, opts = {}) =>
      moveCharacter(player, name, [dx, dy, dz], opts),
    moveThirdPerson: (name, input) => moveThirdPerson(player, name, input),
    orbitCamera: (subject, input) => orbitCamera(player, subject, input),
    raycast: (ox, oy, oz, dx, dy, dz, distance, exclude) =>
      raycast(player, [ox, oy, oz], [dx, dy, dz], distance, exclude),
    raycastAll: (ox, oy, oz, dx, dy, dz, distance, exclude) =>
      raycastAll(player, [ox, oy, oz], [dx, dy, dz], distance, exclude),
    fireRound: (spec) => fireRound(player, spec),
    overlapSphere: (origin, radius, options) => overlapSphere(player, origin, radius, options),
    visionCone: (origin, direction, radius, halfAngle, options) =>
      visionCone(player, origin, direction, radius, halfAngle, options),
    hasLineOfSight: (origin, target, options) => hasLineOfSight(player, origin, target, options),
    interactionTarget: (actor, arc) => interactionTarget(player, actor, arc),
    configureNavigation: (surface) => configureNavigation(player, surface),
    findPath: (start, goal, radius) => findPath(player, start, goal, radius),
    setDestination: (name, goal, options) => setDestination(player, name, goal, options),
    stopNavigation: (name) => stopNavigation(player, name),
    navigationStatus: (name) => navigationStatus(player, name),
  };
  return {
    hasNavigationSurface: () => !!s.surface,
    step: (onCollision) => stepPhysics(player, onCollision),
    contact: (a, b) => contact(player, a, b),
    raycast: (origin, direction, distance, exclude) =>
      raycast(player, origin, direction, distance, exclude),
    moveCharacter: (name, delta, options) => moveCharacter(player, name, delta, options),
    moveThirdPerson: (name, input) => moveThirdPerson(player, name, input),
    orbitCamera: (subject, input) => orbitCamera(player, subject, input),
    interactionTarget: (actor, arc) => interactionTarget(player, actor, arc),
    impacts,
    apiMethods,
  };
}

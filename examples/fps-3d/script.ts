import type { WorldApi, Vec3, Decal, RaycastHit, RoundImpact } from "../../sdk/kardyn";

const marks: Decal[] = [];
type V = [number, number, number];
type Color = [number, number, number, number];
const white: Color = [0.97, 0.98, 1, 1],
  amber: Color = [1, 0.69, 0.14, 1],
  ink: Color = [0.023, 0.045, 0.059, 0.88],
  mint: Color = [0.34, 1, 0.83, 1];
const capacity = 12,
  reloadTime = 80;
const armor = [3, 3, 3, 3, 3];
let rounds = capacity,
  reserve = 48,
  score = 0,
  health = 100,
  kills = 0,
  shots = 0;
let yaw = 0,
  pitch = -0.035,
  vy = 0,
  grounded = false,
  stance = 0,
  stride = 0;
let aim = 0,
  kick = 0,
  sway = 0,
  cooldown = 0,
  reload = 0,
  hit = 0,
  hurt = 0,
  flash = 0;
let critical = false,
  headshots = 0,
  arc = 0;
let start = 0;
const weapon = ["carbine", "mag", "bolt"];
let message = "",
  receipt = 0,
  finished = 0;
let reloaded = false,
  jumped = false,
  ducked = false,
  propHit = false,
  moved = false;
const arr = (v: Vec3): V => [v.x, v.y, v.z];
const pad = (v: number) => ("0" + v).slice(-2);
function hud(w: WorldApi) {
  const u = w.ui;
  const seconds = Math.max(
    0,
    Math.ceil(45 - (start ? (finished || w.tick) - start + 1 : 0) / 60),
  );
  u.rect(0.027, 0.044, 0.222, 0.073, ink);
  u.rect(0.027, 0.044, 0.004, 0.073, amber);
  u.text(0.042, 0.054, "07   /   EAST DOCK", 0.68, white);
  u.text(0.042, 0.083, "WARDENS     " + kills + "  /  5", 0.52, amber);
  u.rect(0.754, 0.044, 0.219, 0.073, ink);
  u.text(0.768, 0.055, "SCORE", 0.51, amber);
  u.text(0.768, 0.079, String(score).padStart(5, "0"), 0.72, white);
  u.text(0.955, 0.058, "00:" + pad(seconds), 1, white, "right");
  u.rect(0.027, 0.87, 0.18, 0.083, ink);
  u.rect(0.043, 0.897, 0.018, 0.009, mint);
  u.rect(0.05, 0.885, 0.004, 0.032, mint);
  u.text(0.073, 0.877, String(health), 0.97, white);
  u.text(0.193, 0.89, stance > 0.5 ? "CROUCH" : "ARMOR", 0.51, mint, "right");
  u.bar(0.041, 0.931, 0.152, 0.007, health / 100, [0.2, 0.22, 0.24, 1], mint);
  u.rect(0.786, 0.861, 0.187, 0.092, ink);
  u.text(0.797, 0.878, "K-12", 0.66, white);
  u.text(0.797, 0.91, "AUTO", 0.52, amber);
  u.text(0.914, 0.866, pad(rounds), 1.6, rounds <= 3 ? amber : white, "right");
  u.text(0.96, 0.895, "/ " + pad(reserve), 0.7, white, "right");
  for (let j = 0; j < capacity; j++)
    u.rect(
      0.798 + j * 0.0138,
      0.938,
      0.011,
      0.005,
      j < rounds ? amber : [0.3, 0.32, 0.34, 1],
    );
  if (hurt > 0) {
    const red: Color = [1, 0.07, 0.016, hurt / 30];
    u.rect(0, 0, 1, 0.008, red);
    u.rect(0, 0.992, 1, 0.008, red);
  }
  if (finished && w.tick - finished >= 24) {
    u.rect(0.32, 0.388, 0.36, 0.195, ink);
    u.rect(0.32, 0.388, 0.36, 0.005, amber);
    u.text(
      0.5,
      0.423,
      kills === 5 ? "SECTOR CLEAR" : "DRILL FAILED",
      1.35,
      white,
      "center",
    );
    u.text(
      0.5,
      0.511,
      score + " PTS     /     " + shots + " SHOTS     /     F8  RESTART",
      0.6,
      amber,
      "center",
    );
    return;
  }
  const gap = 0.007 + 0.008 * kick;
  if (aim < 0.79) {
    for (const s of [-1, 1]) {
      u.rect(
        0.499,
        0.5 + s * gap * 1.78 + (s < 0 ? -0.012 : 0),
        0.002,
        0.012,
        white,
      );
      u.rect(0.5 + s * gap + (s < 0 ? -0.007 : 0), 0.4985, 0.007, 0.003, white);
    }
  }
  if (aim > 0.75) {
    // The projected dot stays on the ray as the sight recoils.
    for (const [r, alpha] of [
      [7, 0.13],
      [5, 0.24],
      [3, 1],
    ]) {
      u.rect(0.5 - r / 1280, 0.5 - r / 720, r / 640, r / 360, [
        1,
        0.045,
        0.009,
        alpha,
      ]);
    }
    u.rect(0.4992, 0.4986, 0.0016, 0.0028, [1, 0.91, 0.64, 1]);
  } else u.rect(0.4987, 0.4977, 0.0026, 0.0046, white);
  if (hit > 0)
    for (const sx of [-1, 1])
      for (const sy of [-1, 1])
        for (let i = 0; i < (critical ? 9 : 6); i++) {
          const r = (9 + hit * 0.35 + i * 1.4) / 1280;
          u.rect(
            0.499 + r * sx,
            0.498 + r * sy * 1.78,
            0.0023,
            0.0041,
            critical ? [1, 0.21, 0.04, 1] : white,
          );
        }
  if (receipt > 0) {
    u.rect(0.411, 0.624, 0.178, 0.04, ink);
    if (critical) u.rect(0.411, 0.622, 0.178, 0.003, [1, 0.23, 0.04, 1]);
    u.text(0.5, 0.629, message, 0.68, amber, "center");
  }
  if (reload > 0 || !rounds) {
    u.rect(0.435, 0.72, 0.13, 0.045, ink);
    u.text(
      0.5,
      0.726,
      reload ? "RELOADING" : reserve ? "R   /   RELOAD" : "EMPTY",
      0.61,
      white,
      "center",
    );
    if (reload)
      u.bar(0.435, 0.765, 0.13, 0.004, 1 - reload / reloadTime, ink, amber);
  }
  if (!start && !w.hasReplay)
    u.text(
      0.5,
      0.92,
      "CLICK TO CAPTURE    /    RMB AIM    /    R RELOAD",
      0.62,
      white,
      "center",
    );
}

// Each piece is centered on its own collision volume in the Blender export.
function breakApart(w: WorldApi, name: string, d: V, head: boolean) {
  const unit = w.getEntity(name)!;
  const p = unit.position,
    v = unit.linearVelocity;
  const side = shots % 2 ? 1 : -1;
  if (!w.despawnEntity(name)) throw Error("Warden removal failed");
  function release(
    part: string,
    offset: V,
    half: V,
    mass: number,
    speed: number,
    lift: number,
    lateral: number,
    spin: V,
  ) {
    const id =
      name + "-" + part + (offset[0] === 0 ? "" : offset[0] < 0 ? "-L" : "-R");
    if (
      !w.spawnEntity({
        name: id,
        tags: ["wreckage"],
        meshSource: "part-" + part,
        bodyType: "dynamic",
        mass,
        friction: 0.68,
        restitution: 0.24,
        position: [p.x + offset[0], p.y + offset[1], p.z + offset[2]],
        shape: "box",
        halfExtents: half,
        color: white,
        linearVelocity: [
          v.x + d[0] * speed - d[2] * lateral,
          v.y + lift,
          v.z + d[2] * speed + d[0] * lateral,
        ],
      }) ||
      !w.setAngularVelocity(id, ...spin)
    )
      throw Error("Warden part failed: " + id);
  }
  release(
    "helmet",
    [0, 0.744, 0.067],
    [0.197, 0.17, 0.181],
    2.2,
    head ? 5.7 : 2.9,
    head ? 5.1 : 2.9,
    side * (head ? 2.9 : 1.4),
    [-11, side * 14, side * 8],
  );
  release(
    "core",
    [0, 0.22, 0.023],
    [0.265, 0.325, 0.196],
    10,
    head ? 1.9 : 3.7,
    1.6,
    -side * 0.36,
    [-5, 2, -side * 2],
  );
  for (const sign of [-1, 1]) {
    release(
      "arm",
      [sign * 0.385, 0.18, 0.069],
      [0.105, 0.337, 0.158],
      2.4,
      2.2,
      1.45 + sign * 0.39,
      sign * 2.14,
      [6, sign * 4, -sign * 7],
    );
    release(
      "leg",
      [sign * 0.164, -0.526, 0.035],
      [0.11, 0.396, 0.151],
      3.5,
      0.5,
      0.43,
      sign * 0.73,
      [-3, -sign * 2, sign * 3],
    );
  }
}

function cameraPoint(eye: V, local: V, angle: number): V {
  const [x, y, z] = local;
  const depth = -z * Math.cos(angle) - y * Math.sin(angle);
  return [
    eye[0] + Math.sin(yaw) * depth + Math.cos(yaw) * x,
    eye[1] - z * Math.sin(angle) + y * Math.cos(angle),
    eye[2] - Math.cos(yaw) * depth + Math.sin(yaw) * x,
  ];
}

function fire(w: WorldApi, eye: V, d: V, muzzle: V, angle: number, port: V) {
  rounds--;
  shots++;
  cooldown = 7;
  kick = 1;
  flash = 3;
  w.playSound("shot", 0.83, 0.97 + w.rand() * 0.06);
  for (const side of [-1, 1]) {
    w.spawnParticles({
      cameraSpace: true,
      position: muzzle,
      count: 9,
      spread: 2.6,
      streakSeconds: 0.021,
      velocity: [side * 3.8, 1.17, -2.2],
      color: [5, 1.62, 0.14, 1],
      size: 0.032,
      lifetime: 0.043,
      gravityScale: 0,
    });
  }
  w.spawnParticles({
    cameraSpace: true,
    position: muzzle,
    count: 5,
    velocity: [0, 0.24, -5.4],
    spread: 1.29,
    color: [9, 3.6, 0.95, 1],
    size: 0.074,
    lifetime: 0.043,
    streakSeconds: 0.016,
    gravityScale: 0,
  });
  const brass = "brass" + (shots % 4);
  const s = Math.sin(yaw),
    c = Math.cos(yaw);
  w.setPosition(brass, ...cameraPoint(eye, port, angle));
  w.setRotation(brass, 65, (-yaw * 180) / Math.PI, 21);
  w.setVelocity(brass, 1.94 * c - 0.32 * s, 1.49, 1.94 * s + 0.32 * c);
  w.setAngularVelocity(brass, 23, 31, -17);
  // The standalone web player supports first-hit shots only.
  const impacts = typeof w.fireRound === "function"
    ? w.fireRound({
        origin: eye,
        direction: d,
        maxDistance: 65,
        exclude: "player",
        energy: 100,
        momentum: 41,
        resistanceByTag: { wood: 65, sheet: 130, concrete: 400 },
      })
    : null;
  const h = impacts ? impacts[impacts.length - 1] : w.raycast(...eye, ...d, 65, "player");
  const from = cameraPoint(eye, muzzle, angle);
  const to: V = h
    ? arr(h.point)
    : [eye[0] + d[0] * 65, eye[1] + d[1] * 65, eye[2] + d[2] * 65];
  if (!h || h.distance > 1.25)
    w.spawnParticles({
      count: 1,
      position: to,
      tailOffset: [from[0] - to[0], from[1] - to[1], from[2] - to[2]],
      size: 0.029,
      color: [7, 2.95, 0.31, 0.95],
      spread: 0,
      gravityScale: 0,
      lifetime: 0.058,
    });
  if (impacts) {
    for (const impact of impacts) onImpact(w, impact, d, impact);
  } else if (h) onImpact(w, h, d);
}

function onImpact(w: WorldApi, h: RaycastHit, d: V, round?: RoundImpact) {
  if (round?.exit) {
    w.spawnParticles({
      position: arr(round.exit.point),
      velocity: arr(round.exit.normal),
      color: [4, 2.5, 0.66, 1],
      count: 12,
      spread: 3,
      size: 0.035,
      lifetime: 0.21,
      gravityScale: 1,
    });
    if (w.isTest) w.log("Exit " + h.entity + " at " + round.exit.distance.toFixed(2));
  }
  const point = arr(h.point),
    name = h.entity;
  const bot = /^unit[0-4]$/.test(name),
    prop = name.startsWith("drum") || name.startsWith("case");
  // Browser exports have impact particles but no native decal pass.
  if (
    typeof w.setPostProcess === "function" &&
    /^(slab|boundary|gate|freight|bunker)/.test(name)
  ) {
    if (marks.length === 16) marks.shift();
    marks.push({
      position: point,
      normal: arr(h.normal),
      radius: 0.065,
      depth: 0.09,
      color: [0.04, 0.03, 0.02, 0.95],
    });
    w.setPostProcess({ decals: marks });
  }
  const idx = Number(name.slice(4));
  const zone = bot ? h.point.y - w.getEntity(name)!.position.y : 0;
  const head = zone > 0.58;
  let down = false;
  if (bot && armor[idx] > 0) {
    const damage = (head ? 3 : zone > 0.15 ? 2 : 1) * (round ? round.energyIn / 100 : 1);
    armor[idx] -= damage;
    if (w.isTest) w.log("Damage " + name + " " + damage.toFixed(3));
    down = armor[idx] <= 0;
    if (down) kills++;
    critical = head;
    if (head) headshots++;
    hit = 10;
    receipt = 38;
    const points = down ? (head ? 250 : 150) : 25;
    message =
      (down ? (head ? "HEADSHOT" : "DISABLED") : "ARMOR HIT") +
      "    +" +
      points;
    score += points;
    if (down) w.playSound("down", 0.52);
  }
  if (bot || prop) {
    propHit ||= prop;
    w.playSoundAt("clang", point, 0.71, 0.85 + w.rand() * 0.35, 40);
    if (down) breakApart(w, name, d, head);
    else if (!round && prop) {
      const { position: p, linearVelocity } = w.getEntity(name)!;
      const dx = point[0] - p.x,
        dy = point[1] - p.y,
        dz = point[2] - p.z;
      // Keep the first kick, then reduce follow-up hits during vertical travel.
      const movingVertically = Math.abs(linearVelocity.y) >= 0.1;
      const force = (name.startsWith("case") ? 38 : 31) * (movingVertically ? 0.25 : 1);
      const lift = movingVertically ? 0 : 14;
      const fx = d[0] * force,
        fy = lift + d[1] * force * 0.32,
        fz = d[2] * force;
      w.applyImpulse(name, fx, fy, fz);
      // Off-center impacts transfer angular momentum about the center of mass.
      w.applyAngularImpulse(
        name,
        dy * fz - dz * fy,
        dz * fx - dx * fz,
        dx * fy - dy * fx,
      );
    } else if (!round) w.applyImpulse(name, d[0] * 5, 1, d[2] * 5);
  } else if (!round && name.startsWith("unit"))
    w.applyImpulse(name, d[0] * 6, 3, d[2] * 6);
  arc = 4;
  w.setLight("arc", {
    position: [
      point[0] + h.normal.x * 0.27,
      point[1] + h.normal.y * 0.27,
      point[2] + h.normal.z * 0.27,
    ],
    intensity: down ? 36 : 19,
  });
  w.spawnParticles({
    position: point,
    velocity: [h.normal.x * 2, 1 + h.normal.y * 2, h.normal.z * 2],
    count: down ? 32 : 16,
    spread: down ? 8 : 5.8,
    color: [7, 2.61, 0.29, 1],
    streakSeconds: 0.036,
    size: 0.026,
    lifetime: 0.26,
    gravityScale: 1.5,
  });
  w.spawnParticles({
    position: point,
    velocity: [h.normal.x * 1.4, 1.2 + h.normal.y, h.normal.z * 1.4],
    count: down ? 24 : 11,
    spread: down ? 6 : 3.4,
    color: [4, 1.43, 0.14, 1],
    size: down ? 0.043 : 0.034,
    lifetime: 0.38,
    gravityScale: 1,
  });
  if (w.isTest)
    w.log(
      "Impact " +
        name +
        " at " +
        h.distance.toFixed(2) +
        " m, " +
        score +
        " points",
    );
}

function boltTravel() {
  return [0, 0, 0.008, 0.029, 0.058, 0.078, 0.051, 0.017][cooldown];
}

export function onInit(w: WorldApi) {
  w.playMusic("wind", 0.54, true);
  hud(w);
}
export function onFixedUpdate(w: WorldApi, dt: number) {
  const input = w.input;
  if (
    !start &&
    (input.isMouseDown("left") ||
      input.isMouseDown("right") ||
      input.axis("lookX") ||
      input.axis("lookY") ||
      input.axis("vertical") ||
      input.axis("horizontal") ||
      input.isKeyDown("KeyF"))
  )
    start = w.tick;
  if (arc > 0) w.setLight("arc", { intensity: Math.pow(--arc, 2) * 1.8 });
  if (flash > 0 && --flash === 0) w.setLight("flash", { intensity: 0 });
  if (w.tick === 780 && w.isTest && w.hasReplay) {
    w.assert(jumped && moved && ducked, "Movement and stance coverage");
    w.assert(
      reloaded &&
        propHit &&
        kills === 5 &&
        headshots >= 2 &&
        score >= 750 &&
        w.findByTag("wreckage").length === 30,
      "Live fire, prop, reload and score coverage",
    );
  }
  if (finished) {
    if (cooldown) cooldown--;
    kick *= 0.79;
    for (const part of weapon) {
      w.setRotation(part, 4 * kick, 7 * (1 - aim), 0);
      w.setPosition(
        part,
        0.171 * (1 - aim),
        -0.218 + 0.084 * aim,
        -0.416 +
          0.073 * aim +
          0.056 * kick +
          (part === "bolt" ? boltTravel() : 0),
      );
    }
    hud(w);
    return;
  }
  const mx = input.axis("lookX"),
    my = input.axis("lookY");
  yaw += mx;
  pitch = Math.min(1.45, Math.max(-1.45, pitch - my));
  const s = Math.sin(yaw),
    c = Math.cos(yaw);
  sway = sway * 0.79 + mx * 0.21;
  const forward = input.axis("vertical"),
    side = input.axis("horizontal");
  const crouch = input.isKeyDown("ControlLeft") || input.isKeyDown("KeyC");
  const sprint =
    input.isKeyDown("ShiftLeft") && !crouch && !input.isMouseDown("right");
  const speed =
    (crouch ? 1.75 : sprint ? 5.4 : 3.25) /
    Math.max(1, Math.hypot(forward, side));
  if (grounded && input.wasKeyPressed("Space")) vy = 4.7;
  vy -= 13.4 * dt;
  const move = w.moveCharacter(
    "player",
    (s * forward + c * side) * speed * dt,
    vy * dt,
    (s * side - c * forward) * speed * dt,
    {
      capsuleHalfHeight: crouch ? 0.27 : 0.54,
      stepHeight: 0.21,
      skinWidth: 0.015,
    },
  );
  if (!move) throw Error("Character sweep failed");
  grounded = move.grounded;
  if (grounded || move.hitCeiling) vy = 0;
  jumped ||= move.position.y > 1.2;
  moved ||= move.position.z < 7;
  const low =
    move.capsuleHalfHeight === undefined ? false : move.capsuleHalfHeight < 0.4;
  ducked ||= low;
  stance += ((low ? 1 : 0) - stance) * 0.27;
  const walking = grounded && (forward !== 0 || side !== 0);
  const oldStep = Math.floor(stride / Math.PI);
  if (walking) stride += dt * speed * 2.6;
  if (oldStep !== Math.floor(stride / Math.PI))
    w.playSound("step", 0.4, 0.89 + w.rand() * 0.16);
  const bob = walking ? Math.sin(stride * 2) * 0.012 : 0;
  const eye: V = [
    move.position.x,
    move.position.y + 0.766 + (low ? 0.27 : 0) - stance * 0.54 + bob,
    move.position.z,
  ];
  aim += ((input.isMouseDown("right") && !reload ? 1 : 0) - aim) * 0.24;
  kick *= 0.79;
  const a = pitch + kick * 0.021;
  const d: V = [s * Math.cos(a), Math.sin(a), -c * Math.cos(a)];
  w.setCamera(eye, [eye[0] + d[0], eye[1] + d[1], eye[2] + d[2]]);
  if (cooldown > 0) cooldown--;
  if (hit > 0) hit--;
  if (hurt > 0) hurt--;
  if (receipt > 0) receipt--;
  if (input.wasKeyPressed("KeyR") && rounds < capacity && reserve && !reload)
    reload = reloadTime;
  if (reload) {
    if (reload === 68 || reload === 26 || reload === 9)
      w.playSound("latch", 0.58, reload === 26 ? 0.77 : 1.08);
    if (!--reload) {
      const n = Math.min(capacity - rounds, reserve);
      rounds += n;
      reserve -= n;
      reloaded = true;
    }
  }
  const tilt = Math.pow(Math.sin((reload * Math.PI) / reloadTime), 1.4);
  const x =
    (0.171 - sway * 0.45 + 0.007 * Math.sin(stride)) * (1 - aim) - tilt * 0.039;
  const y =
    -0.218 +
    0.084 * aim +
    bob * 0.74 -
    -0.044 * tilt +
    0.002 * Math.sin(w.tick * 0.052);
  const z = -0.416 + 0.073 * aim + 0.034 * kick - 0.125 * tilt;
  const muzzle: V = [x - 0.084 * (1 - aim), y + 0.048, z - 0.69];
  if (
    rounds &&
    !reload &&
    !cooldown &&
    (input.isMouseDown("left") || input.isKeyDown("KeyF"))
  )
    fire(w, eye, d, muzzle, a, [x + 0.073, y + 0.036, z - 0.005]);
  if (flash) {
    w.setLight("flash", {
      position: cameraPoint(
        eye,
        [muzzle[0] + 0.05, muzzle[1] + 0.1, muzzle[2] + 0.12],
        a,
      ),
      intensity: flash * flash * 3.6,
    });
  }
  const rx = 4 * kick + tilt * 13,
    ry = 7 * (1 - aim) + tilt * 22,
    rz = -36 * tilt - sway * 24;
  const ax = (rx * Math.PI) / 180,
    ay = (ry * Math.PI) / 180;
  for (const part of weapon) {
    const eject = part === "mag" ? Math.pow(tilt, 4) : 0;
    const stroke =
      part === "bolt"
        ? boltTravel() + 0.068 * Math.max(0, 1 - Math.abs(reload - 10) / 5)
        : 0;
    w.setPosition(
      part,
      x - 0.136 * eject + Math.sin(ay) * stroke,
      y - 0.225 * eject - Math.sin(ax) * Math.cos(ay) * stroke,
      z + 0.04 * eject + 0.026 * kick + Math.cos(ax) * Math.cos(ay) * stroke,
    );
    w.setRotation(part, rx, ry, rz);
  }
  // The nearest unobstructed warden returns fire every two seconds.
  if (start && (w.tick - start + 1) % 120 === 0) {
    let nearest = Infinity,
      attacker: V | undefined;
    armor.forEach((hp, i) => {
      if (hp <= 0) return;
      const name = "unit" + i,
        p = w.getEntity(name)!.position;
      const r = w.raycast(
        ...eye,
        p.x - eye[0],
        p.y + 0.32 - eye[1],
        p.z - eye[2],
        35,
        "player",
      );
      if (r?.entity === name && r.distance < nearest) {
        attacker = arr(r.point);
        nearest = r.distance;
      }
    });
    if (attacker) {
      health = Math.max(0, health - 12);
      hurt = 24;
      w.playSoundAt("shot", attacker, 0.53, 0.73, 38);
      w.spawnParticles({
        position: attacker,
        spread: 1.7,
        count: 14,
        color: [4, 0.27, 0.05, 1],
        size: 0.12,
        lifetime: 0.13,
      });
    }
  }
  if (kills === 5 || !health || (start && w.tick - start + 1 >= 2700))
    finished = w.tick;
  hud(w);
}

import type { WorldApi, Vec3 } from "../../sdk/kardyn";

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
let start = 0;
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
  u.rect(
    0.4987,
    0.4977,
    0.0026,
    0.0046,
    aim > 0.75 ? [1, 0.09, 0.02, 1] : white,
  );
  if (hit > 0)
    for (const sx of [-1, 1])
      for (const sy of [-1, 1])
        for (let i = 0; i < 6; i++) {
          const r = 0.007 + i * 0.0012;
          u.rect(0.499 + r * sx, 0.498 + r * sy * 1.78, 0.002, 0.0036, amber);
        }
  if (receipt > 0) {
    u.rect(0.418, 0.624, 0.164, 0.04, ink);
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

function fire(w: WorldApi, eye: V, d: V, muzzle: V) {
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
      count: 10,
      spread: 2.9,
      velocity: [side * 2.8, 1.65, -1.2],
      color: [5, 1.62, 0.14, 1],
      size: 0.121,
      lifetime: 0.066,
      gravityScale: 0,
    });
  }
  const brass = "brass" + (shots % 4);
  const s = Math.sin(yaw),
    c = Math.cos(yaw);
  const offset = 0.245 - 0.13 * aim;
  w.setPosition(
    brass,
    eye[0] + 0.42 * s + offset * c,
    eye[1] - 0.11,
    eye[2] - 0.42 * c + offset * s,
  );
  w.setVelocity(brass, 2.42 * c, 1.75, 2.42 * s);
  w.setAngularVelocity(brass, 11, 18, 6);
  const h = w.raycast(...eye, ...d, 65, "player");
  if (!h) return;
  const point = arr(h.point),
    name = h.entity;
  const bot = name.startsWith("unit"),
    prop = name.startsWith("drum") || name.startsWith("case");
  const idx = Number(name.slice(4));
  const zone = bot ? h.point.y - w.getEntity(name)!.position.y : 0;
  const head = zone > 0.58;
  let down = false;
  if (bot && armor[idx] > 0) {
    armor[idx] -= head ? 3 : zone > 0.15 ? 2 : 1;
    down = armor[idx] <= 0;
    if (down) kills++;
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
    const force = prop ? 39 : down ? 125 : 5;
    w.applyImpulse(name, d[0] * force, down ? 53 : prop ? 23 : 1, d[2] * force);
    if (down || prop)
      w.applyAngularImpulse(name, down ? -43 : -4, prop ? 3 : 9, down ? 15 : 2);
  }
  w.spawnParticles({
    position: point,
    velocity: [h.normal.x * 1.4, 1.2 + h.normal.y, h.normal.z * 1.4],
    count: down ? 58 : 21,
    spread: down ? 6 : 3.4,
    color: [4, 1.43, 0.14, 1],
    size: down ? 0.063 : 0.048,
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
  if (flash > 0 && --flash === 0) w.setLight("flash", { intensity: 0 });
  if (w.tick === 780 && w.isTest && w.hasReplay) {
    w.assert(jumped && moved && ducked, "Movement and stance coverage");
    w.assert(
      reloaded && propHit && kills === 5 && score >= 750,
      "Live fire, prop, reload and score coverage",
    );
  }
  if (finished) {
    kick *= 0.79;
    for (const part of ["carbine", "mag"])
      w.setRotation(part, 4 * kick, 7 * (1 - aim), 0);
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
  const tilt = Math.sin((reload * Math.PI) / reloadTime);
  const x =
    (0.171 - sway * 0.45 + 0.007 * Math.sin(stride)) * (1 - aim) - tilt * 0.039;
  const y =
    -0.218 +
    0.084 * aim +
    bob * 0.74 -
    -0.044 * tilt +
    0.002 * Math.sin(w.tick * 0.052);
  const z = -0.416 + 0.073 * aim + 0.034 * kick - 0.125 * tilt;
  const muzzle: V = [x - 0.084 * (1 - aim), y + 0.05, z - 0.657];
  if (
    rounds &&
    !reload &&
    !cooldown &&
    (input.isMouseDown("left") || input.isKeyDown("KeyF"))
  )
    fire(w, eye, d, muzzle);
  if (flash) {
    const depth = -muzzle[2] * Math.cos(a) - muzzle[1] * Math.sin(a);
    w.setLight("flash", {
      position: [
        eye[0] + s * depth + c * muzzle[0],
        eye[1] - muzzle[2] * Math.sin(a) + muzzle[1] * Math.cos(a),
        eye[2] - c * depth + s * muzzle[0],
      ],
      intensity: flash * 5,
    });
  }
  for (const part of ["carbine", "mag"]) {
    const eject = part === "mag" ? Math.pow(tilt, 4) : 0;
    w.setPosition(
      part,
      x - 0.1 * eject,
      y - 0.22 * eject,
      z + 0.04 * eject + 0.035 * kick,
    );
    w.setRotation(
      part,
      4 * kick + tilt * 13,
      7 * (1 - aim) + tilt * 22,
      -36 * tilt - sway * 24,
    );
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

import type { WorldApi } from "../../sdk/kardyn";

let empTriggered = false;
let empAge = 0.0;
let slotVerified = false;
let vy = 0.0;
let grounded = false;

const TURRET_L: [number, number, number] = [-3.6, 1.35, -2.2];
const TURRET_R: [number, number, number] = [3.6, 1.35, -2.2];

function normalize3(x: number, y: number, z: number): [number, number, number] {
  const len = Math.hypot(x, y, z) || 1.0;
  return [x / len, y / len, z / len];
}

function drawSpotlightGizmo(
  world: WorldApi,
  origin: [number, number, number],
  dir: [number, number, number],
  range: number,
  color: [number, number, number, number],
): void {
  const tip: [number, number, number] = [
    origin[0] + dir[0] * range,
    Math.max(0.06, origin[1] + dir[1] * range),
    origin[2] + dir[2] * range,
  ];
  world.debug.line(origin, tip, color);

  // Project two lateral cone boundary rays for clear spotlight readability.
  const perpX = -dir[2];
  const perpZ = dir[0];
  const spread = range * 0.24;
  const edgeA: [number, number, number] = [tip[0] + perpX * spread, tip[1], tip[2] + perpZ * spread];
  const edgeB: [number, number, number] = [tip[0] - perpX * spread, tip[1], tip[2] - perpZ * spread];
  const dim: [number, number, number, number] = [color[0], color[1], color[2], 0.65];
  world.debug.line(origin, edgeA, dim);
  world.debug.line(origin, edgeB, dim);
  world.debug.line(edgeA, edgeB, dim);
}

function drawHud(world: WorldApi, status: string, alertLevel: number): void {
  world.ui.clear();
  world.ui.rect(0.02, 0.025, 0.35, 0.24, [0.02, 0.03, 0.08, 0.85]);
  world.ui.rect(0.02, 0.025, 0.35, 0.007, empTriggered ? [0.22, 0.92, 1.0, 1.0] : [1.0, 0.28, 0.22, 1.0]);
  world.ui.text(0.034, 0.046, "SENTINEL 3D", 1.5, [0.92, 0.96, 1.0, 1.0]);
  world.ui.text(0.034, 0.088, `MODE  ${status}`, 1.0, empTriggered ? [0.32, 0.95, 1.0, 1.0] : [1.0, 0.56, 0.34, 1.0]);
  world.ui.bar(
    0.034,
    0.124,
    0.31,
    0.022,
    Math.max(0.0, Math.min(1.0, alertLevel)),
    [0.12, 0.14, 0.22, 0.9],
    empTriggered ? [0.24, 0.90, 1.0, 1.0] : [1.0, 0.30, 0.24, 1.0],
  );
  world.ui.text(
    0.034,
    0.162,
    `EMP ${empTriggered ? "ACTIVE" : "ARMED"}  SLOT ${slotVerified ? "OK" : ".."}`,
    1.0,
    [0.98, 0.84, 0.40, 1.0],
  );
  world.ui.text(0.034, 0.204, `TICK ${world.tick}`, 0.95, [0.64, 0.72, 0.86, 1.0]);
}

export function onInit(world: WorldApi): void {
  world.assert(world.getEntity("runner") !== null, "runner must exist");
  world.assert(world.getEntity("turret_l") !== null, "turret_l must exist");
  world.assert(world.getEntity("turret_r") !== null, "turret_r must exist");
  world.state.set("checkpoint", "start");
  world.state.set("slot_verified", false);
  world.playMusic("ambience", 0.24, true, 1.0);
  world.playSoundAt("lock_chime", TURRET_L, 0.7, 0.92, 22.0);
  drawHud(world, "SCANNING", 0.25);
  world.log("sentinel-3d init");
}

export function onFixedUpdate(world: WorldApi, dt: number): void {
  const runner = world.getEntity("runner");
  if (runner === null) {
    return;
  }

  const t = world.elapsedSecs;
  const hAxis = world.input.axis("horizontal");
  const vAxis = world.input.axis("vertical");
  const hasInput = Math.abs(hAxis) > 0.05 || Math.abs(vAxis) > 0.05;

  let moveX = 0.0;
  let moveZ = 0.0;
  const speed = 3.4;

  if (hasInput) {
    moveX = hAxis * speed * dt;
    moveZ = -vAxis * speed * dt;
  } else {
    // Autonomous stealth route: weave from west flank -> central EMP core -> east extract.
    let tx = 4.6;
    let tz = 2.3;
    if (world.tick < 65) {
      tx = -2.2;
      tz = 2.6;
    } else if (world.tick < 135) {
      tx = 0.0;
      tz = 1.45;
    }
    const dx = tx - runner.position.x;
    const dz = tz - runner.position.z;
    const dist = Math.hypot(dx, dz);
    if (dist > 0.06) {
      const step = Math.min(speed * dt, dist);
      moveX = (dx / dist) * step;
      moveZ = (dz / dist) * step;
    }
  }

  vy = Math.max(-14.0, vy - 18.0 * dt);
  const res = world.moveCharacter("runner", moveX, vy * dt, moveZ, {
    maxSlopeDeg: 45,
    stepHeight: 0.3,
    skinWidth: 0.02,
    maxSlides: 4,
  });

  const rx = res !== null ? res.position.x : runner.position.x;
  const ry = res !== null ? res.position.y : runner.position.y;
  const rz = res !== null ? res.position.z : runner.position.z;
  if (res !== null) {
    grounded = res.grounded;
    if (grounded && vy < 0.0) {
      vy = 0.0;
    }
  }

  // Compute live turret tracking angles and sweeping spotlight vectors.
  const sweepOffset = empTriggered ? Math.sin(t * 9.0) * 1.4 * Math.exp(-empAge * 1.4) : Math.sin(t * 1.55) * 1.15;
  const aimLX = rx + sweepOffset;
  const aimLZ = rz;
  const aimRX = rx - sweepOffset * 0.85;
  const aimRZ = rz;

  const yawL = (Math.atan2(aimLX - TURRET_L[0], aimLZ - TURRET_L[2]) * 180.0) / Math.PI;
  const yawR = (Math.atan2(aimRX - TURRET_R[0], aimRZ - TURRET_R[2]) * 180.0) / Math.PI;
  world.setRotation("turret_l", 0.0, yawL, 0.0);
  world.setRotation("turret_r", 0.0, yawR, 0.0);

  const dirL = normalize3(aimLX - TURRET_L[0], 0.2 - TURRET_L[1], aimLZ - TURRET_L[2]);
  const dirR = normalize3(aimRX - TURRET_R[0], 0.2 - TURRET_R[1], aimRZ - TURRET_R[2]);

  const spotIntensity = empTriggered ? 2.2 + 4.0 * Math.min(1.0, empAge * 0.5) : 7.8;
  world.setLight("spot_crimson", {
    position: TURRET_L,
    direction: dirL,
    coneDeg: empTriggered ? 32.0 : 21.0,
    intensity: spotIntensity,
    range: 16.0,
  });
  world.setLight("spot_cyan", {
    position: TURRET_R,
    direction: dirR,
    coneDeg: empTriggered ? 32.0 : 21.0,
    intensity: spotIntensity,
    range: 16.0,
  });

  // Trigger EMP shockwave when runner nears central core or at tick 130.
  const distCore = Math.hypot(rx, rz - 0.6);
  if (!empTriggered && (distCore < 1.25 || world.tick === 130)) {
    empTriggered = true;
    empAge = 0.0;
    world.shakeCamera(0.32, 0.6);
    world.setPostProcess({
      bloomIntensity: 1.35,
      exposure: 1.22,
      fogColor: [0.15, 0.12, 0.28],
    });
    world.setColor("emp_core", 0.24, 0.92, 1.0, 1.0);
    world.setEmissive("emp_core", 0.85, 3.1, 3.8);
    world.setColor("runner", 1.0, 0.84, 0.32, 1.0);
    world.setEmissive("runner", 2.2, 1.45, 0.32);
    world.setLight("emp_beacon", {
      color: [0.25, 0.92, 1.0],
      intensity: 11.0,
      range: 14.0,
    });
    world.spawnParticles({
      position: [0.0, 0.95, 0.6],
      velocity: [0.0, 3.1, 0.0],
      spread: 3.4,
      count: 36,
      color: [0.28, 0.95, 1.0, 1.0],
      size: 0.16,
      lifetime: 0.9,
      gravityScale: 0.55,
    });
    world.playSoundAt("emp_blast", [0.0, 0.9, 0.6], 1.0, 0.94, 24.0);
    world.playSoundAt("lock_chime", TURRET_R, 0.85, 1.32, 24.0);

    // Persist checkpoint via deterministic save slot.
    world.state.set("checkpoint", "emp_triggered");
    world.state.set("emp_tick", world.tick);
    const saved = world.saveSlot("sentinel_cp");
    world.assert(saved, "saveSlot must succeed");
    world.log(`emp shockwave at tick=${world.tick}`);
  }

  if (empTriggered) {
    empAge += dt;
    const decay = Math.exp(-empAge * 2.2);
    world.setPostProcess({
      bloomIntensity: 0.68 + 0.67 * decay,
      exposure: 1.08 + 0.14 * decay,
      fogColor: [0.08 + 0.07 * decay, 0.07 + 0.05 * decay, 0.15 + 0.13 * decay],
    });
    world.setLight("emp_beacon", {
      intensity: 2.8 + 8.2 * decay,
      range: 10.0 + 4.0 * decay,
    });
    const ringRadius = Math.min(4.8, 0.35 + empAge * 5.2);
    const ringHeight = Math.max(0.02, 0.08 * decay);
    world.setScale("emp_ring", ringRadius, ringHeight, ringRadius);
    world.setEmissive("emp_ring", 0.45 * decay, 2.6 * decay, 3.4 * decay);
    world.setColor("emp_ring", 0.20, 0.85, 1.0, Math.max(0.0, Math.min(1.0, decay * 1.15)));
  } else {
    // Subtle pulse on runner visor before EMP.
    const pulse = 0.85 + 0.35 * Math.sin(t * 5.0);
    world.setEmissive("runner", 0.25 * pulse, 0.95 * pulse, 1.4 * pulse);
    if (world.tick === 60) {
      world.playSoundAt("lock_chime", TURRET_R, 0.72, 1.08, 22.0);
    }
  }

  // Verify save slot round-trip restores saved state after mutation.
  if (empTriggered && !slotVerified && world.tick >= 185) {
    world.state.set("checkpoint", "mutated_before_load");
    const loaded = world.loadSlot("sentinel_cp");
    world.assert(loaded, "loadSlot must succeed");
    world.assert(
      world.state.get<string>("checkpoint") === "emp_triggered",
      "loadSlot must restore saved checkpoint state",
    );
    slotVerified = true;
    world.state.set("slot_verified", true);
    world.log("save slot sentinel_cp verified");
  }

  // Smooth framing camera (camera shake adds deterministically on top in runtime).
  const camX = rx * 0.35 + Math.sin(t * 0.42) * 0.9;
  const camY = 4.65 + Math.sin(t * 0.35) * 0.25;
  const camZ = 8.4 - Math.min(1.1, t * 0.22);
  world.setCamera([camX, camY, camZ], [rx * 0.4, 0.85, -0.35]);

  // Immediate-mode 3D debug gizmos (cleared every tick by runtime).
  drawSpotlightGizmo(world, TURRET_L, dirL, 7.6, [1.0, 0.26, 0.24, 1.0]);
  drawSpotlightGizmo(world, TURRET_R, dirR, 7.6, [0.22, 0.90, 1.0, 1.0]);
  world.debug.box([rx, ry, rz], [0.62, 0.62, 0.62], empTriggered ? [1.0, 0.86, 0.32, 1.0] : [0.30, 0.94, 1.0, 1.0]);
  if (empTriggered && empAge < 1.35) {
    world.debug.sphere([0.0, 0.65, 0.6], 0.55 + empAge * 4.2, [0.32, 0.96, 1.0, 1.0]);
  }

  const alertLevel = empTriggered ? Math.max(0.15, Math.exp(-empAge * 0.7)) : 0.35 + 0.5 * Math.abs(Math.sin(t * 1.4));
  drawHud(world, empTriggered ? "EMP OVERRIDE" : "LOCKING", alertLevel);

  if (world.isTest && world.tick === 235) {
    world.assert(empTriggered, "EMP should trigger during autonomous run");
    world.assert(slotVerified, "save slot round-trip should verify");
    world.assert(rx > 2.0, `runner should reach east extract zone, got x=${rx.toFixed(2)}`);
  }
}

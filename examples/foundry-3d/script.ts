import type { CollisionEvent, WorldApi } from "../../sdk/kardyn";

let sensorTriggers = 0;
let orbBounces = 0;
let sparkBursts = 0;
let forgeHeat = 0.35;
let gateFlash = 0.0;
let currentClip: "wave" | "salute" = "wave";
let reticleTarget = "NONE";
let lastSensorTick = -100;
let sawNegativeX = false;
let sawPositiveX = false;
let sawCameraRayHit = false;

export function onInit(world: WorldApi): void {
  world.assert(world.getEntity("forge_anvil") !== null, "forge_anvil must exist");
  world.assert(world.getEntity("pendulum_head") !== null, "pendulum_head must exist");
  world.assert(world.getEntity("sensor_gate") !== null, "sensor_gate must exist");
  world.assert(world.getEntity("robot_arm") !== null, "robot_arm must exist");
  world.playSound("chime", 0.45, 0.92);
  drawHud(world);
  world.log("foundry-3d init");
}

function drawHud(world: WorldApi): void {
  world.ui.clear();
  world.ui.rect(0.02, 0.025, 0.30, 0.245, [0.03, 0.05, 0.10, 0.84]);
  world.ui.rect(0.02, 0.025, 0.30, 0.007, [1.0, 0.48, 0.12, 1.0]);
  world.ui.text(0.034, 0.046, "FOUNDRY 3D", 1.5, [1.0, 0.93, 0.80, 1.0]);
  world.ui.text(
    0.034,
    0.088,
    `GATE ${sensorTriggers}  ORBS ${orbBounces}`,
    1.0,
    [0.52, 0.92, 1.0, 1.0],
  );
  world.ui.text(
    0.034,
    0.118,
    `ANIM ${currentClip.toUpperCase()}`,
    1.0,
    [0.86, 0.74, 1.0, 1.0],
  );
  world.ui.text(0.034, 0.152, "HEAT", 1.0, [1.0, 0.64, 0.30, 1.0]);
  world.ui.bar(
    0.098,
    0.150,
    0.205,
    0.022,
    forgeHeat,
    [0.12, 0.14, 0.20, 0.95],
    [1.0, 0.38 + forgeHeat * 0.42, 0.10, 1.0],
  );
  world.ui.text(0.034, 0.192, `AIM ${reticleTarget}`, 1.0, [0.84, 0.90, 0.96, 1.0]);
  world.ui.text(
    0.034,
    0.224,
    `TICK ${world.tick}  SPARKS ${sparkBursts}`,
    0.95,
    [0.64, 0.72, 0.82, 1.0],
  );
}

export function onFixedUpdate(world: WorldApi, dt: number): void {
  const t = world.elapsedSecs;

  // Smooth orbital camera showcasing sky gradient, CAD anvil, swinging pendulum, and skinned arm.
  const angle = 0.44 + Math.sin(t * 0.55) * 0.42;
  const radius = 8.4;
  const camX = Math.sin(angle) * radius;
  const camZ = Math.cos(angle) * radius;
  const camY = 3.25 + Math.sin(t * 0.7) * 0.22;
  world.setCamera([camX, camY, camZ], [-0.35, 2.0, 0.0]);

  // Verify camera-ray picking through the center reticle (or live pointer when hovering interactively).
  const mouse = world.input.mousePosition();
  const usePointer = mouse.x > 0.01 || mouse.y > 0.01;
  const ray = world.cameraRay(usePointer ? mouse.x : 0.5, usePointer ? mouse.y : 0.5, 16 / 9);
  const hit = world.raycast(
    ray.origin.x,
    ray.origin.y,
    ray.origin.z,
    ray.direction.x,
    ray.direction.y,
    ray.direction.z,
    25.0,
  );
  if (hit !== null) {
    reticleTarget = hit.entity.toUpperCase();
    sawCameraRayHit = true;
  } else {
    reticleTarget = "SKY";
  }

  // Interactive click launches a fresh golden spark burst at the aimed point.
  if (world.input.wasMousePressed("left") && hit !== null) {
    world.spawnParticles({
      position: [hit.point.x, hit.point.y + 0.08, hit.point.z],
      velocity: [0.0, 3.0, 0.0],
      spread: 2.2,
      count: 20,
      color: [1.0, 0.78, 0.26, 1.0],
      size: 0.14,
      lifetime: 0.75,
      gravityScale: 0.6,
    });
    sparkBursts += 1;
    forgeHeat = Math.min(1.0, forgeHeat + 0.2);
    world.playSound("chime", 0.5, 1.32);
  }

  // Track pendulum swing range across both sides of the hinge.
  const head = world.getEntity("pendulum_head");
  if (head !== null) {
    if (head.position.x < -0.75) {
      sawNegativeX = true;
    }
    if (head.position.x > 0.75) {
      sawPositiveX = true;
    }
    // Keep a gentle ember trail behind the heated pendulum hammer.
    if (world.tick % 4 === 0) {
      world.spawnParticles({
        position: [head.position.x, head.position.y, head.position.z],
        velocity: [0.0, 0.45, 0.0],
        spread: 0.55,
        count: 3,
        color: [1.0, 0.42, 0.06, 0.95],
        size: 0.11,
        lifetime: 0.42,
        gravityScale: -0.15,
      });
    }
  }

  // Pulse dynamic forge and gate point lights.
  forgeHeat = Math.max(0.28, forgeHeat - dt * 0.14);
  gateFlash = Math.max(0.0, gateFlash - dt * 2.2);

  const forgeIntensity = 6.2 + forgeHeat * 5.2 + Math.sin(t * 7.0) * 0.85;
  world.setLight("forge_glow", {
    position: [Math.sin(t * 2.4) * 0.12, 1.42 + Math.cos(t * 3.1) * 0.06, 0.0],
    color: [1.0, 0.44 + forgeHeat * 0.16, 0.12],
    intensity: forgeIntensity,
    range: 10.5,
  });
  world.setLight("gate_glow", {
    position: [0.0, 2.40, 0.35],
    color: [0.16 + gateFlash * 0.45, 0.88 + gateFlash * 0.12, 1.0],
    intensity: 3.6 + gateFlash * 8.5,
    range: 8.5 + gateFlash * 3.0,
  });

  // Ambient forge embers rising off the CAD anvil core ring.
  if (world.tick % 8 === 0) {
    world.spawnParticles({
      position: [0.0, 0.92, 0.0],
      velocity: [0.0, 1.55, 0.0],
      spread: 0.85,
      count: 4,
      color: [1.0, 0.42, 0.05, 0.95],
      size: 0.10,
      lifetime: 0.72,
      gravityScale: -0.22,
    });
  }

  drawHud(world);

  // Deterministic Milestone 4 assertions at end of default 240-tick run.
  if (world.tick === 240) {
    world.assert(sawPositiveX && sawNegativeX, "pendulum must swing across both sides of the revolute hinge");
    world.assert(
      sensorTriggers >= 2,
      `expected >= 2 non-blocking sensor_gate overlaps, got ${sensorTriggers}`,
    );
    world.assert(
      orbBounces >= 2,
      `expected >= 2 forge_orb convex_hull anvil bounces, got ${orbBounces}`,
    );
    world.assert(sawCameraRayHit, "cameraRay + raycast must hit arena geometry");
    world.assert(sparkBursts >= 2, `expected >= 2 collision spark bursts, got ${sparkBursts}`);
    const orb = world.getEntity("forge_orb");
    world.assert(
      orb !== null && orb.position.y >= 0.18 && orb.position.y < 3.0,
      `forge_orb must remain resting on arena or anvil, y=${orb?.position.y}`,
    );
    world.log(
      `foundry-3d tick=240 triggers=${sensorTriggers} bounces=${orbBounces} sparks=${sparkBursts} clip=${currentClip}`,
    );
  }
}

export function onCollision(world: WorldApi, event: CollisionEvent): void {
  const involvesSensor = event.entityA === "sensor_gate" || event.entityB === "sensor_gate";
  const involvesPendulum =
    event.entityA === "pendulum_head" ||
    event.entityB === "pendulum_head" ||
    event.entityA === "pendulum_arm" ||
    event.entityB === "pendulum_arm";

  if (involvesSensor && involvesPendulum && event.isSensor) {
    if (world.tick - lastSensorTick >= 15) {
      lastSensorTick = world.tick;
      sensorTriggers += 1;
      gateFlash = 1.0;
      forgeHeat = Math.min(1.0, forgeHeat + 0.32);

      // Smoothly crossfade the skinned robot arm between "wave" and "salute".
      currentClip = currentClip === "wave" ? "salute" : "wave";
      const ok = world.setAnimation("robot_arm", {
        clip: currentClip,
        playing: true,
        looping: true,
        speed: currentClip === "salute" ? 1.15 : 1.0,
        resetTime: true,
        blendDuration: 0.35,
      });
      world.assert(ok, "setAnimation crossfade on robot_arm must succeed");

      world.spawnParticles({
        position: [event.point.x, event.point.y, event.point.z],
        velocity: [0.0, 1.4, 0.0],
        spread: 2.6,
        count: 24,
        color: [0.24, 0.94, 1.0, 1.0],
        size: 0.15,
        lifetime: 0.72,
        gravityScale: 0.35,
      });
      sparkBursts += 1;
      world.playSound("chime", 0.58, 1.0 + (sensorTriggers % 4) * 0.12);
    }
    return;
  }

  if (event.entityA === "forge_orb" || event.entityB === "forge_orb") {
    orbBounces += 1;
    forgeHeat = Math.min(1.0, forgeHeat + 0.25);
    if (orbBounces <= 8) {
      world.spawnParticles({
        position: [event.point.x, event.point.y + 0.05, event.point.z],
        velocity: [0.0, 2.4, 0.0],
        spread: 2.2,
        count: 18,
        color: [1.0, 0.72, 0.20, 1.0],
        size: 0.13,
        lifetime: 0.65,
        gravityScale: 0.85,
      });
      sparkBursts += 1;
      world.playSound("chime", 0.52, 0.84 + orbBounces * 0.07);
    }
  }
}

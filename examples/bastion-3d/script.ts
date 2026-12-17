import type { CollisionEvent, WorldApi } from "../../sdk/kardyn";

let shieldBlocked = false;
let reachedUpperDeck = false;
let bladeStartPos: [number, number, number] = [0, 0, 0];
let maxBladeDisplacement = 0;

export function onInit(world: WorldApi): void {
  const blade = world.getEntity("arm_blade");
  if (blade) {
    bladeStartPos = [blade.position.x, blade.position.y, blade.position.z];
  }
  world.state.set("shieldBlocked", false);
  world.state.set("reachedUpperDeck", false);
}

export function onCollision(world: WorldApi, ev: CollisionEvent): void {
  const pair = `${ev.entityA}:${ev.entityB}`;
  if (
    !shieldBlocked &&
    (pair === "ccd_bolt:shield_wall" || pair === "shield_wall:ccd_bolt")
  ) {
    shieldBlocked = true;
    world.state.set("shieldBlocked", true);
    world.playSoundAt("shield_hit", [ev.point.x, ev.point.y, ev.point.z], 0.9, 1.0, 22.0);
    world.spawnParticles({
      position: [ev.point.x, ev.point.y, ev.point.z],
      velocity: [-4.0, 1.8, 0.0],
      spread: 2.2,
      count: 24,
      color: [1.0, 0.55, 0.18, 1.0],
      size: 0.16,
      lifetime: 0.55,
      gravityScale: 0.35,
    });
  }
}

export function onFixedUpdate(world: WorldApi, dt: number): void {
  const hero = world.getEntity("hero");
  if (!hero) return;

  // Walk hero steadily east up the trimesh ramp onto the raised citadel platform.
  const targetX = 4.6;
  const moveX = hero.position.x < targetX ? Math.min(3.6 * dt, targetX - hero.position.x) : 0.0;
  const res = world.moveCharacter("hero", moveX, -4.5 * dt, 0.0, {
    maxSlopeDeg: 45,
    stepHeight: 0.35,
    skinWidth: 0.02,
    maxSlides: 4,
  });

  if (res && res.position.x > 3.5 && res.position.y > 1.85 && !reachedUpperDeck) {
    reachedUpperDeck = true;
    world.state.set("reachedUpperDeck", true);
    world.playSound("deck_reached", 0.7, 1.0);
  }

  // Track animated bone-socket child displacement.
  const blade = world.getEntity("arm_blade");
  if (blade) {
    const disp = Math.hypot(
      blade.position.x - bladeStartPos[0],
      blade.position.y - bladeStartPos[1],
      blade.position.z - bladeStartPos[2],
    );
    if (disp > maxBladeDisplacement) {
      maxBladeDisplacement = disp;
    }
  }

  // Orbit spotlight slightly over the upper deck and sweep turret yaw smoothly.
  const t = world.elapsedSecs;
  world.setLight("citadel_spot", {
    position: [5.2 + Math.sin(t * 1.4) * 0.9, 5.4, Math.cos(t * 1.1) * 1.1],
  });

  // Render clean normalized HUD telemetry overlay.
  const visor = world.getEntity("hero_visor");
  world.ui.clear();
  world.ui.rect(0.02, 0.03, 0.58, 0.145, [0.04, 0.07, 0.12, 0.80]);
  world.ui.text(0.035, 0.05, "BASTION 3D  TRIMESH + CAPSULE", 1.15, [0.42, 0.92, 1.0, 1.0]);
  world.ui.text(
    0.035,
    0.09,
    `HERO Y ${hero.position.y.toFixed(2)}  TURRETS 6  CCD ${shieldBlocked ? "OK" : "ARMED"}`,
    1.0,
    [0.92, 0.95, 1.0, 1.0],
  );
  world.ui.bar(
    0.035,
    0.134,
    0.55,
    0.022,
    Math.min(1.0, Math.max(0.0, (hero.position.x + 2.6) / 7.2)),
    [0.10, 0.15, 0.22, 0.9],
    [0.18, 0.86, 0.95, 1.0],
  );

  // Verify all Milestone 7 invariants deterministically at tick 160.
  if (world.tick === 160) {
    const bolt = world.getEntity("ccd_bolt");
    const drone = world.getEntity("ghost_drone");
    world.assert(reachedUpperDeck, "capsule hero must ascend trimesh ramp onto upper deck");
    world.assert(
      visor !== null && Math.abs(visor.position.x - (hero.position.x + 0.30)) < 0.05,
      "parented visor must track hero world position",
    );
    world.assert(
      maxBladeDisplacement > 0.15,
      `bone-socketed arm_blade must animate with ElbowJoint (disp=${maxBladeDisplacement.toFixed(3)})`,
    );
    world.assert(
      shieldBlocked && bolt !== null && bolt.position.x < 4.75,
      `CCD bolt must stop at thin layer-1 shield wall without tunneling (x=${bolt?.position.x.toFixed(2)})`,
    );
    world.assert(
      drone !== null && drone.position.x > 6.5,
      `layer-2 ghost drone must pass through layer-1 shield wall (x=${drone?.position.x.toFixed(2)})`,
    );
  }
}

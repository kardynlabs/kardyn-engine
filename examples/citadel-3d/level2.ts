import type { WorldApi } from "../../sdk/kardyn";

let carriedRelics = 0;
let sanctumTicks = 0;
let pulseCount = 0;
let vy = 0.0;
let grounded = false;

export function onInit(world: WorldApi): void {
  const relicsVal = world.state.get<number>("relics");
  const portalVal = world.state.get<boolean>("portalEntered");
  world.assert(relicsVal === 1, `expected carried relics=1 in level2, got ${relicsVal}`);
  world.assert(portalVal === true, "expected portalEntered=true carried into level2");
  carriedRelics = relicsVal ?? 0;
  if (world.getEntity("relic_crystal")) {
    const pickup = world.components.get<{ owner: string; tick: number }>("relic_crystal", "pickup");
    world.assert(pickup?.owner === "hero" && pickup.tick < world.tick, "invalid relic provenance");
    world.setScale("relic_crystal", 1, 1, 1);
    world.setPosition("relic_crystal", 0, 3.1, 0);
  }

  world.playMusic("sanctum_drone", 0.24, true, 1.0, 0.5);
  world.playSoundAt("chime", [-3.0, 1.5, 1.5], 0.95, 1.12, 22.0);
  world.spawnParticles({
    position: [0.0, 3.0, 0.0],
    velocity: [0.0, 2.2, 0.0],
    spread: 3.0,
    count: 36,
    color: [1.0, 0.70, 0.18, 1.0],
    size: 0.16,
    lifetime: 0.95,
    gravityScale: 0.2,
  });
  drawHud(world);
  world.log(`citadel-3d stage2 init relics=${carriedRelics} tick=${world.tick}`);
}

function drawHud(world: WorldApi): void {
  world.ui.clear();
  world.ui.rect(0.02, 0.025, 0.34, 0.225, [0.05, 0.02, 0.06, 0.84]);
  world.ui.rect(0.02, 0.025, 0.34, 0.007, [1.0, 0.62, 0.16, 1.0]);
  world.ui.text(0.034, 0.046, "CITADEL 3D", 1.5, [1.0, 0.94, 0.80, 1.0]);
  world.ui.text(0.034, 0.088, "STAGE 2  SANCTUM", 1.0, [1.0, 0.72, 0.26, 1.0]);
  world.ui.text(0.034, 0.120, `RELICS ${carriedRelics}/1  STATE OK`, 1.0, [0.42, 0.96, 0.74, 1.0]);
  world.ui.text(0.034, 0.152, `PULSES ${pulseCount}  GROUND ${grounded ? "YES" : "AIR"}`, 1.0, [0.76, 0.90, 1.0, 1.0]);
  world.ui.text(0.034, 0.194, `TICK ${world.tick}`, 0.95, [0.74, 0.68, 0.78, 1.0]);
}

export function onFixedUpdate(world: WorldApi, dt: number): void {
  sanctumTicks += 1;
  const t = world.elapsedSecs;

  // Sweep camera smoothly around the glowing CAD sanctum obelisk and beacons.
  const camAngle = 0.55 + sanctumTicks * dt * 0.62;
  const camRadius = 7.4;
  world.setCamera(
    [Math.sin(camAngle) * camRadius, 3.25 + Math.sin(t * 0.9) * 0.25, Math.cos(camAngle) * camRadius],
    [0.0, 1.85, 0.0],
  );

  // Move hero smoothly around the sanctum obelisk using moveCharacter.
  const hero = world.getEntity("hero");
  if (hero !== null) {
    const orbitAngle = sanctumTicks * dt * 1.15;
    const goalX = Math.sin(orbitAngle) * 2.55;
    const goalZ = Math.cos(orbitAngle) * 2.55;
    vy = Math.max(-14.0, vy - 18.0 * dt);
    const dx = (goalX - hero.position.x) * 0.22;
    const dz = (goalZ - hero.position.z) * 0.22;
    const res = world.moveCharacter("hero", dx, vy * dt, dz, {
      maxSlopeDeg: 45,
      stepHeight: 0.3,
    });
    if (res !== null) {
      grounded = res.grounded;
      if (res.grounded && vy < 0.0) {
        vy = 0.0;
      }
    }
  }

  // Pulse solar core light and fire alternating left/right stereo spatial chimes + HDR sparks.
  world.setLight("solar_core_light", {
    intensity: 11.5 + Math.sin(t * 6.0) * 2.4,
    range: 14.5,
  });

  if (sanctumTicks % 32 === 0) {
    pulseCount += 1;
    const fromLeft = pulseCount % 2 === 1;
    const src: [number, number, number] = fromLeft ? [-3.0, 1.8, 1.5] : [3.0, 1.8, -1.5];
    world.playSoundAt("chime", src, 0.95, fromLeft ? 1.15 : 1.35, 22.0, 2.0);
    world.spawnParticles({
      position: [0.0, 2.95, 0.0],
      velocity: [0.0, 1.8, 0.0],
      spread: 2.8,
      count: 22,
      color: fromLeft ? [0.22, 0.92, 1.0, 1.0] : [1.0, 0.68, 0.18, 1.0],
      size: 0.15,
      lifetime: 0.78,
      gravityScale: 0.15,
    });
  }

  if (world.tick % 7 === 0) {
    world.spawnParticles({
      position: [0.0, 2.95, 0.0],
      velocity: [0.0, 1.1, 0.0],
      spread: 1.2,
      count: 4,
      color: [1.0, 0.72, 0.20, 1.0],
      size: 0.12,
      lifetime: 0.65,
      gravityScale: -0.15,
    });
  }

  drawHud(world);

  if (world.tick === 216) world.stopMusic(0.4);
  if (world.tick === 240) {
    world.assert(carriedRelics === 1, "relics state must remain 1 at tick 240");
    world.assert(pulseCount >= 2, `expected >= 2 sanctum spatial pulses, got ${pulseCount}`);
    world.assert(grounded, "hero must stay grounded in sanctum");
    world.log(`citadel-3d complete tick=240 relics=${carriedRelics} pulses=${pulseCount}`);
  }
}

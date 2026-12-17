import type { CollisionEvent, WorldApi } from "../../sdk/kardyn";

let bounces: number = 0;

export function onInit(world: WorldApi): void {
  world.assert(world.getEntity("robot_arm") !== null, "robot_arm skinned entity must exist");
  world.assert(world.getEntity("cad_pedestal") !== null, "cad_pedestal entity must exist");
  const ok = world.setAnimation("robot_arm", {
    clip: "wave",
    playing: true,
    looping: true,
    speed: 1.0,
    resetTime: true,
  });
  world.assert(ok, "setAnimation on robot_arm must succeed");
  world.playSound("chime", 0.55, 1.0);
  world.log("animated-3d init clip=wave");
}

export function onFixedUpdate(world: WorldApi, _dt: number): void {
  const t = world.elapsedSecs;

  // Smooth deterministic studio turntable orbit so shadows, normal relief, and skinning stay clearly visible.
  const angle = 0.68 + t * 0.42;
  const radius = 7.4;
  const camX = Math.sin(angle) * radius;
  const camZ = Math.cos(angle) * radius;
  const camY = 3.45 + Math.sin(t * 0.8) * 0.25;
  world.setCamera([camX, camY, camZ], [0.0, 1.65, 0.0]);

  // Gently hover the emissive beacon above the normal-mapped PBR crate.
  world.setPosition("beacon_orb", -2.25, 1.68 + Math.sin(t * 3.2) * 0.14, 0.85);

  // Switch animation clip to "salute" midway and back to "wave" to exercise runtime clip transitions.
  if (world.tick === 120) {
    const ok = world.setAnimation("robot_arm", {
      clip: "salute",
      playing: true,
      looping: true,
      speed: 1.2,
      resetTime: true,
    });
    world.assert(ok, "switching robot_arm to salute clip must succeed");
    world.playSound("chime", 0.65, 1.25);
    world.log("animated-3d tick=120 switched clip=salute");
  }

  if (world.tick === 180) {
    const orb = world.getEntity("bounce_orb");
    world.assert(
      orb !== null && orb.position.y >= 0.35 && orb.position.y < 2.8,
      `bounce_orb should stay in showcase arena, y=${orb?.position.y}`,
    );
    world.assert(bounces >= 2, `expected >= 2 orb bounces, got ${bounces}`);
    world.log(`animated-3d tick=180 bounces=${bounces} orb_y=${orb!.position.y.toFixed(2)}`);
  }
}

export function onCollision(world: WorldApi, event: CollisionEvent): void {
  if (event.entityA === "bounce_orb" || event.entityB === "bounce_orb") {
    bounces += 1;
    if (bounces <= 5) {
      const pitch = 0.88 + bounces * 0.08;
      world.playSound("chime", 0.6, pitch);
    }
  }
}

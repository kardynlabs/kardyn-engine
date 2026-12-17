import type { WorldApi } from "../../sdk/kardyn";

export function onInit(world: WorldApi): void {
  world.playSound("chime", 0.5, 1.0);
  world.state.set("ssaoEnabled", true);
  world.state.set("spotShadowEnabled", true);
}

export function onFixedUpdate(world: WorldApi, _dt: number): void {
  const t = world.elapsedSecs;

  // Gently orbit the camera to showcase the 3D equirectangular skybox dome, IBL orb,
  // sorted translucent glass panes, alpha-masked bronze lattices, SSAO, and CSM shadows.
  const camAngle = Math.sin(t * 0.55) * 0.38;
  const radius = 11.4;
  const cx = Math.sin(camAngle) * radius;
  const cz = Math.cos(camAngle) * radius;
  const cy = 4.0 + Math.sin(t * 0.9) * 0.35;
  world.setCamera([cx, cy, cz], [0.0, 1.85, -1.4]);

  // Sweep the shadow-casting spotlight gently across the guardian on the dais.
  const sx = Math.sin(t * 1.1) * 2.2;
  world.setLight("sanctuary_spot", {
    position: [sx, 6.2, 1.5],
    direction: [-sx * 0.32, -0.92, -0.39],
    shadowCaster: true,
  });

  // Levitate the reflective metallic IBL orb gently.
  world.setPosition("ibl_orb", 0.0, 3.35 + Math.sin(t * 1.6) * 0.22, -3.2);

  // Subtle ambient ember particles rising near the altar.
  if (world.tick % 12 === 0) {
    world.spawnParticles({
      position: [(world.rand() - 0.5) * 3.2, 0.9, -1.2 + (world.rand() - 0.5) * 2.2],
      velocity: [0.0, 0.9, 0.0],
      spread: 0.25,
      count: 2,
      color: [1.0, 0.78, 0.38, 0.85],
      size: 0.09,
      lifetime: 1.6,
      gravityScale: -0.04,
    });
  }

  world.ui.clear();
  world.ui.rect(0.02, 0.03, 0.70, 0.115, [0.04, 0.05, 0.09, 0.78]);
  world.ui.text(
    0.035,
    0.048,
    "SANCTUARY 3D  CSM + IBL + SSAO + GPU SKIN",
    1.0,
    [1.0, 0.82, 0.52, 1.0],
  );
  world.ui.text(
    0.035,
    0.088,
    "SKYBOX  SPOT SHADOW  ALPHA MASK  SORTED GLASS",
    0.9,
    [0.86, 0.92, 1.0, 1.0],
  );

  if (world.tick === 120) {
    const orb = world.getEntity("ibl_orb");
    const arm = world.getEntity("guardian_arm");
    world.assert(orb !== null && orb.position.y > 3.0, "ibl_orb must stay levitating above altar");
    world.assert(arm !== null, "GPU-skinned guardian_arm must exist");
  }
}

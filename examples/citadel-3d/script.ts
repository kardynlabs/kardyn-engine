import type { WorldApi } from "../../sdk/kardyn";

let relics = 0;
let climbedStairs = false;
let transitioned = false;
let vy = 0.0;
let grounded = false;

export function onInit(world: WorldApi): void {
  world.assert(world.getEntity("hero") !== null, "hero entity must exist");
  world.assert(world.getEntity("portal_core") !== null, "portal_core must exist");
  world.preloadScene("level2.toml");
  world.state.set("relics", 0);
  world.state.set("portalEntered", false);
  world.state.set("stage1Climbed", false);
  world.playMusic("ambience", 0.22, true, 1.0);
  world.playSoundAt("chime", [-1.4, 1.15, 1.4], 0.85, 0.95, 22.0);
  drawHud(world);
  world.log("citadel-3d stage1 init");
}

function drawHud(world: WorldApi): void {
  world.ui.clear();
  world.ui.rect(0.02, 0.025, 0.33, 0.225, [0.02, 0.04, 0.09, 0.84]);
  world.ui.rect(0.02, 0.025, 0.33, 0.007, [0.18, 0.90, 1.0, 1.0]);
  world.ui.text(0.034, 0.046, "CITADEL 3D", 1.5, [0.86, 0.96, 1.0, 1.0]);
  world.ui.text(0.034, 0.088, "STAGE 1  COURTYARD", 1.0, [0.35, 0.92, 1.0, 1.0]);
  world.ui.text(0.034, 0.120, `RELICS ${relics}/1  STAIRS ${climbedStairs ? "OK" : ".."}`, 1.0, [1.0, 0.80, 0.36, 1.0]);
  world.ui.text(0.034, 0.152, `GROUND ${grounded ? "YES" : "AIR"}`, 1.0, [0.68, 0.95, 0.72, 1.0]);
  world.ui.text(0.034, 0.194, `TICK ${world.tick}`, 0.95, [0.64, 0.72, 0.84, 1.0]);
}

export function onFixedUpdate(world: WorldApi, dt: number): void {
  const hero = world.getEntity("hero");
  if (hero === null) {
    return;
  }

  // Interactive WASD / gamepad left-stick control, or scripted autonomous tour when idle.
  const hAxis = world.input.axis("horizontal");
  const vAxis = world.input.axis("vertical");
  const hasLiveInput = Math.abs(hAxis) > 0.05 || Math.abs(vAxis) > 0.05;

  let moveX = 0.0;
  let moveZ = 0.0;
  const speed = 3.8;

  if (hasLiveInput) {
    moveX = hAxis * speed * dt;
    moveZ = -vAxis * speed * dt;
  } else {
    // Autonomous showcase path: walk to golden relic, then climb courtyard stairs into cyan portal.
    const targetX = relics === 0 ? -1.4 : 0.0;
    const targetZ = relics === 0 ? 1.4 : -3.15;
    const dx = targetX - hero.position.x;
    const dz = targetZ - hero.position.z;
    const dist = Math.hypot(dx, dz);
    if (dist > 0.05) {
      const step = Math.min(speed * dt, dist);
      moveX = (dx / dist) * step;
      moveZ = (dz / dist) * step;
    }
  }

  // Apply gravity and jump when grounded.
  if (grounded && (world.input.wasKeyPressed("Space") || world.input.wasKeyPressed("GamepadSouth"))) {
    vy = 6.5;
  }
  vy = Math.max(-14.0, vy - 18.0 * dt);

  const res = world.moveCharacter("hero", moveX, vy * dt, moveZ, {
    maxSlopeDeg: 45,
    stepHeight: 0.35,
    skinWidth: 0.02,
    maxSlides: 4,
  });

  if (res !== null) {
    grounded = res.grounded;
    if (res.grounded && vy < 0.0) {
      vy = 0.0;
    }
    if (res.position.y > 0.82 && res.grounded) {
      climbedStairs = true;
      world.state.set("stage1Climbed", true);
    }

    // Smooth third-person trailing camera framing both hero and glowing portal archway.
    const t = world.elapsedSecs;
    const camX = res.position.x * 0.65 - 1.8 + Math.sin(t * 0.6) * 0.45;
    const camY = res.position.y + 2.85;
    const camZ = res.position.z + 5.2;
    world.setCamera([camX, camY, camZ], [res.position.x * 0.35, res.position.y + 0.9, res.position.z - 2.2]);

    world.setLight("hero_aura", {
      position: [res.position.x, res.position.y + 0.7, res.position.z],
      intensity: 3.4,
      range: 6.5,
    });

    // Collect floating golden relic crystal.
    if (relics === 0) {
      const relic = world.getEntity("relic_crystal");
      if (relic !== null) {
        const hoverY = 1.15 + Math.sin(t * 4.2) * 0.14;
        world.setPosition("relic_crystal", -1.4, hoverY, 1.4);
        const distRelic = Math.hypot(res.position.x + 1.4, res.position.z - 1.4);
        if (distRelic < 0.72) {
          relics = 1;
          world.state.set("relics", 1);
          if (world.setPersistent("relic_crystal", true)) {
            world.components.set("relic_crystal", "pickup", { tick: world.tick, owner: "hero" });
            world.events.emit("collected", "relic_crystal");
          } else {
            world.despawnEntity("relic_crystal");
          }
          world.setLight("relic_glow", { intensity: 0.0, range: 1.0 });
          world.playSoundAt("chime", [-1.4, 1.2, 1.4], 1.0, 1.25, 22.0);
          world.spawnParticles({
            position: [-1.4, 1.25, 1.4],
            velocity: [0.0, 2.8, 0.0],
            spread: 2.4,
            count: 28,
            color: [1.0, 0.74, 0.18, 1.0],
            size: 0.15,
            lifetime: 0.85,
            gravityScale: 0.35,
          });
          world.log("citadel-3d collected relic=1");
        }
      }
    }

    if (world.events.read<string>("collected").some(event => event.payload === "relic_crystal")) {
      world.setScale("relic_crystal", 0.55, 0.55, 0.55);
    }
    if (relics > 0) {
      world.setPosition("relic_crystal", res.position.x, res.position.y + 1.06 + 0.08 * Math.sin(5 * t), res.position.z);
    }

    // Pulse portal glow and emit shimmering cyan portal mist.
    world.setLight("portal_glow", {
      intensity: 9.5 + Math.sin(t * 5.0) * 1.8,
      range: 12.5,
    });
    if (world.tick % 6 === 0) {
      world.spawnParticles({
        position: [0.0, 1.55, -3.15],
        velocity: [0.0, 0.9, 0.25],
        spread: 0.95,
        count: 4,
        color: [0.18, 0.92, 1.0, 1.0],
        size: 0.13,
        lifetime: 0.68,
        gravityScale: -0.08,
      });
    }

    // Enter portal archway after collecting relic -> transition seamlessly to Level 2.
    if (!transitioned && relics >= 1) {
      const distPortal = Math.hypot(res.position.x, res.position.z + 3.15);
      if (distPortal < 0.78) {
        transitioned = true;
        world.assert(climbedStairs, "hero must climb courtyard stairs using moveCharacter stepHeight");
        world.state.set("portalEntered", true);
        world.state.set("transitionTick", world.tick);
        world.playSoundAt("chime", [0.0, 1.8, -3.2], 1.0, 1.5, 24.0);
        const ok = world.loadScene("level2.toml");
        world.assert(ok, "world.loadScene('level2.toml') must succeed");
        world.log(`citadel-3d stage1 -> level2 at tick=${world.tick}`);
      }
    }
  }

  drawHud(world);

  if (world.isTest && world.tick >= 240) {
    world.assert(false, "citadel-3d stage1 must transition into level2.toml before tick 240");
  }
}

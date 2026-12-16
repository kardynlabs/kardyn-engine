import type { WorldApi } from "../../sdk/kardyn";
import {
  COIN_COLLECT_RADIUS,
  GROUND_RAY_DISTANCE,
  GROUND_RAY_OFFSET_Y,
  JUMP_SPEED,
  MOVE_SPEED,
} from "./constants";

let collected: number = 0;

function isGrounded(world: WorldApi, x: number, y: number): boolean {
  const offsets = [0, -0.3, 0.3];
  for (const dx of offsets) {
    const hit = world.raycast(
      x + dx,
      y - GROUND_RAY_OFFSET_Y,
      0,
      0,
      -1,
      0,
      GROUND_RAY_DISTANCE,
    );
    if (hit !== null && hit.entity !== "player") {
      return true;
    }
  }
  return false;
}

export function onInit(world: WorldApi): void {
  const player = world.getEntity("player");
  world.assert(player !== null, "player must exist");
  const coins = world.findByTag("coin");
  world.assert(coins.length === 3, `expected 3 prefab coins, got ${coins.length}`);
  world.log(`platformer-2d init coins=${coins.length}`);
}

export function onFixedUpdate(world: WorldApi, _dt: number): void {
  const player = world.getEntity("player");
  if (player === null) return;

  // Horizontal movement from input axis.
  const moveX = world.input.axis("horizontal");
  const targetVx = moveX * MOVE_SPEED;
  const vx = player.linearVelocity.x + (targetVx - player.linearVelocity.x) * 0.35;
  let vy = player.linearVelocity.y;

  const grounded = isGrounded(world, player.position.x, player.position.y);

  if (grounded && world.input.wasKeyPressed("Space")) {
    vy = JUMP_SPEED;
    world.playSound("jump", 0.85, 1.0);
    world.log(`jump at tick=${world.tick} x=${player.position.x.toFixed(2)}`);
  }

  world.setVelocity("player", vx, vy, 0);

  // Collect nearby prefab coins and despawn them cleanly.
  for (const coin of world.findByTag("coin")) {
    const dx = coin.position.x - player.position.x;
    const dy = coin.position.y - player.position.y;
    if (dx * dx + dy * dy < COIN_COLLECT_RADIUS * COIN_COLLECT_RADIUS) {
      if (world.despawnEntity(coin.name)) {
        collected += 1;
        world.playSound("coin", 0.9, 1.0 + collected * 0.12);
        world.log(`collected ${coin.name} total=${collected} at tick=${world.tick}`);
      }
    }
  }

  world.assert(player.position.y > -4.0, `player fell into pit at tick=${world.tick}`);

  if (world.hasReplay && world.tick === 210) {
    world.log(
      `finish x=${player.position.x.toFixed(2)} y=${player.position.y.toFixed(2)} coins=${collected}`,
    );
    world.assert(collected === 3, `expected all 3 collected coins during replay, got ${collected}`);
    world.assert(
      player.position.x > 5.0,
      `expected player on goal platform, x=${player.position.x.toFixed(2)}`,
    );
  }
}

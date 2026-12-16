import type { WorldApi } from "../../sdk/kardyn";

let collected: number = 0;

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
  const targetVx = moveX * 5.6;
  const vx = player.linearVelocity.x + (targetVx - player.linearVelocity.x) * 0.35;
  let vy = player.linearVelocity.y;

  // Ground check via downward raycast just beneath player feet.
  const groundHit = world.raycast(
    player.position.x,
    player.position.y - 0.50,
    0,
    0,
    -1,
    0,
    0.22,
  );
  const grounded = groundHit !== null;

  if (grounded && world.input.wasKeyPressed("Space")) {
    vy = 10.6;
    world.playSound("jump", 0.85, 1.0);
    world.log(`jump at tick=${world.tick} x=${player.position.x.toFixed(2)}`);
  }

  world.setVelocity("player", vx, vy, 0);

  // Collect nearby prefab coins and despawn them cleanly.
  for (const coin of world.findByTag("coin")) {
    const dx = coin.position.x - player.position.x;
    const dy = coin.position.y - player.position.y;
    if (dx * dx + dy * dy < 0.85 * 0.85) {
      if (world.despawnEntity(coin.name)) {
        collected += 1;
        world.playSound("coin", 0.9, 1.0 + collected * 0.12);
        world.log(`collected ${coin.name} total=${collected} at tick=${world.tick}`);
      }
    }
  }

  world.assert(player.position.y > -4.0, `player fell into pit at tick=${world.tick}`);

  if (world.tick === 210) {
    world.log(
      `finish x=${player.position.x.toFixed(2)} y=${player.position.y.toFixed(2)} coins=${collected}`,
    );
    world.assert(collected === 3, `expected all 3 collected coins during replay, got ${collected}`);
    world.assert(player.position.x > 5.0, `expected player on goal platform, x=${player.position.x.toFixed(2)}`);
  }
}

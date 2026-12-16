import type { CollisionEvent, WorldApi } from "../../sdk/kardyn";

let bounceCount: number = 0;
let kickedRed: boolean = false;

export function onInit(world: WorldApi): void {
  const red = world.getEntity("ball_red");
  const teal = world.getEntity("ball_teal");
  world.assert(red !== null && teal !== null, "both 2D balls must exist");
  const sample = world.rand();
  world.log(`bounce-2d init seed_sample=${sample.toFixed(4)}`);
}

export function onFixedUpdate(world: WorldApi, _dt: number): void {
  const red = world.getEntity("ball_red");
  const teal = world.getEntity("ball_teal");
  world.assert(red !== null && red.position.y > -1.5, "ball_red fell below floor");
  world.assert(teal !== null && teal.position.y > -1.5, "ball_teal fell below floor");

  if (world.tick === 60 && red !== null) {
    const hit = world.raycast(red.position.x, red.position.y + 1.0, 0, 0, -1, 0, 12.0);
    world.assert(hit !== null, "downward raycast from above ball_red must hit");
  }

  if (world.tick === 150) {
    world.assert(bounceCount >= 2, `expected >= 2 collisions, got ${bounceCount}`);
    world.log(`bounce-2d tick=150 collisions=${bounceCount}`);
  }
}

export function onCollision(world: WorldApi, event: CollisionEvent): void {
  bounceCount += 1;
  if (bounceCount <= 5) {
    world.log(`collision #${bounceCount} t=${event.tick} ${event.entityA}<->${event.entityB}`);
  }
  if (!kickedRed && (event.entityA === "ball_red" || event.entityB === "ball_red")) {
    kickedRed = true;
    world.applyImpulse("ball_red", 1.2, 0.4, 0);
  }
}

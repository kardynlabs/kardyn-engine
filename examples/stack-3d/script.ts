import type { CollisionEvent, WorldApi } from "../../sdk/kardyn";

let contactCount: number = 0;
let strikerImpactedCrate: boolean = false;

export function onInit(world: WorldApi): void {
  const entities = world.listEntities();
  world.assert(entities.length === 6, `expected 6 entities, got ${entities.length}`);
  world.log(`stack-3d init entities=${entities.length}`);
}

export function onFixedUpdate(world: WorldApi, _dt: number): void {
  for (const ent of world.listEntities()) {
    if (ent.name !== "floor") {
      world.assert(ent.position.y >= -0.05, `${ent.name} tunneled below floor: y=${ent.position.y}`);
    }
  }

  if (world.tick === 20) {
    const hit = world.raycast(0.0, 8.0, 0.0, 0.0, -1.0, 0.0, 20.0);
    world.assert(hit !== null && hit.distance < 8.0, "downward raycast must hit stack before floor");
    if (hit !== null) {
      world.log(`raycast t=20 hit=${hit.entity} dist=${hit.distance.toFixed(2)}`);
    }
  }

  if (world.tick === 180) {
    const top = world.getEntity("crate_top");
    world.assert(strikerImpactedCrate, "striker_sphere should impact the stack");
    world.assert(top !== null && Math.abs(top.position.x) > 0.2, "crate_top should be displaced by impact");
    world.assert(contactCount >= 5, `expected >= 5 contacts, got ${contactCount}`);
    world.log(`stack-3d tick=180 contacts=${contactCount} crate_top_x=${top!.position.x.toFixed(2)}`);
  }
}

export function onCollision(world: WorldApi, event: CollisionEvent): void {
  contactCount += 1;
  if (
    (event.entityA === "striker_sphere" && event.entityB.startsWith("crate_")) ||
    (event.entityB === "striker_sphere" && event.entityA.startsWith("crate_"))
  ) {
    strikerImpactedCrate = true;
  }
  if (contactCount <= 6) {
    world.log(`contact #${contactCount} t=${event.tick} ${event.entityA}<->${event.entityB}`);
  }
}

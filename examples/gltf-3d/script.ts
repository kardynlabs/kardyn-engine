import type { CollisionEvent, WorldApi } from "../../sdk/kardyn";

let contacts: number = 0;

export function onInit(world: WorldApi): void {
  const crates = world.findByTag("crate");
  world.assert(crates.length === 2, `expected 2 prefab crates, got ${crates.length}`);
  world.assert(world.getEntity("crystal_beacon") !== null, "crystal_beacon glTF entity must exist");
  world.log(`gltf-3d init prefab_crates=${crates.length}`);
}

export function onFixedUpdate(world: WorldApi, _dt: number): void {
  // Bob the glTF crystal smoothly above its pedestal.
  const y = 1.65 + Math.sin(world.tick * 0.08) * 0.18;
  world.setPosition("crystal_beacon", 0.0, y, 0.0);

  // Dynamically spawn a small accent cube at tick 20 and verify it falls cleanly.
  if (world.tick === 20) {
    const ok = world.spawnEntity({
      name: "spawned_cube",
      tags: ["dynamic_prop"],
      position: [1.6, 3.2, 1.3],
      bodyType: "dynamic",
      mass: 1.0,
      friction: 0.5,
      restitution: 0.25,
      shape: "box",
      halfExtents: [0.36, 0.36, 0.36],
      color: [0.92, 0.35, 0.56, 1.0],
    });
    world.assert(ok, "runtime spawnEntity must succeed");
    world.playSound("spawn", 0.7, 1.0);
  }

  if (world.tick === 120) {
    const spawned = world.getEntity("spawned_cube");
    world.assert(spawned !== null && spawned.position.y >= 0.3 && spawned.position.y < 1.0,
      `spawned_cube should rest near floor, y=${spawned?.position.y}`);
    world.assert(contacts >= 3, `expected >= 3 contacts, got ${contacts}`);
    world.log(`gltf-3d tick=120 contacts=${contacts} spawned_y=${spawned!.position.y.toFixed(2)}`);
  }
}

export function onCollision(world: WorldApi, event: CollisionEvent): void {
  contacts += 1;
  if (contacts <= 4) {
    world.log(`contact #${contacts} t=${event.tick} ${event.entityA}<->${event.entityB}`);
  }
}

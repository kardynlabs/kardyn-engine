// Type definitions for the Kardyn scripting runtime.

export interface Vec3 {
  x: number;
  y: number;
  z: number;
}

export interface Quat {
  x: number;
  y: number;
  z: number;
  w: number;
}

export interface EntityState {
  name: string;
  position: Vec3;
  rotation: Quat;
  linearVelocity: Vec3;
  angularVelocity: Vec3;
}

export interface CollisionEvent {
  tick: number;
  entityA: string;
  entityB: string;
  point: Vec3;
  normal: Vec3;
}

export interface RaycastHit {
  entity: string;
  point: Vec3;
  normal: Vec3;
  distance: number;
}

export interface WorldApi {
  readonly tick: number;
  readonly dt: number;
  readonly elapsedSecs: number;

  getEntity(name: string): EntityState | null;
  listEntities(): EntityState[];

  setPosition(name: string, x: number, y: number, z?: number): void;
  setVelocity(name: string, x: number, y: number, z?: number): void;
  applyImpulse(name: string, x: number, y: number, z?: number): void;

  raycast(
    ox: number,
    oy: number,
    oz: number,
    dx: number,
    dy: number,
    dz: number,
    maxDistance: number,
  ): RaycastHit | null;

  rand(): number;
  log(message: string): void;
  assert(condition: boolean, message: string): void;
}

export interface KardynScript {
  onInit?(world: WorldApi): void;
  onFixedUpdate?(world: WorldApi, dt: number): void;
  onCollision?(world: WorldApi, event: CollisionEvent): void;
}

declare global {
  function onInit(world: WorldApi): void;
  function onFixedUpdate(world: WorldApi, dt: number): void;
  function onCollision(world: WorldApi, event: CollisionEvent): void;
}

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
  tags: string[];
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

export interface InputApi {
  isKeyDown(key: string): boolean;
  wasKeyPressed(key: string): boolean;
  wasKeyReleased(key: string): boolean;
  axis(name: string): number;
}

export interface SpawnEntitySpec {
  name: string;
  tags?: string[];
  position?: [number, number, number];
  rotationDeg?: [number, number, number];
  bodyType?: "static" | "dynamic" | "kinematic";
  mass?: number;
  friction?: number;
  restitution?: number;
  fixedRotation?: boolean;
  shape?: "box" | "circle" | "sphere";
  halfExtents?: [number, number, number];
  radius?: number;
  color?: [number, number, number, number];
  linearVelocity?: [number, number, number];
}

export interface AnimationControlSpec {
  clip?: string;
  playing?: boolean;
  looping?: boolean;
  speed?: number;
  resetTime?: boolean;
}

export interface WorldApi {
  readonly tick: number;
  readonly dt: number;
  readonly elapsedSecs: number;
  readonly hasReplay: boolean;
  readonly isTest: boolean;
  readonly input: InputApi;

  getEntity(name: string): EntityState | null;
  listEntities(): EntityState[];
  findByTag(tag: string): EntityState[];

  setPosition(name: string, x: number, y: number, z?: number): boolean;
  setVelocity(name: string, x: number, y: number, z?: number): boolean;
  applyImpulse(name: string, x: number, y: number, z?: number): boolean;

  spawnEntity(spec: SpawnEntitySpec): boolean;
  despawnEntity(name: string): boolean;

  setCamera(
    position: [number, number, number],
    target: [number, number, number],
    orthoHeight?: number,
  ): void;

  playSound(clip: string, volume?: number, pitch?: number): void;
  setAnimation(name: string, spec: AnimationControlSpec): boolean;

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

// Type definitions for the Kardyn scripting runtime.
//
// Target availability and stability annotations (v0.24):
// - `@target desktop, web`: available in desktop builds (`kardyn run`, `kardyn test`,
//   `kardyn export --native`) and browser exports (`kardyn export --web`).
// - `@target desktop`: desktop runtime only; refused by `kardyn validate --target web`.
//   Browser-absent visual hooks (`setCameraFov`, `setPostProcess`, `setEmitter`, `setTrail`) may be
//   shared across targets when guarded with `typeof world.<method> === "function"`
//   or optional chaining (`world.<method>?.(...)`).
// - `@stability stable-candidate`: candidate v1.0 contract backed by deterministic
//   headless verification and starter templates across desktop and web.
// - `@stability experimental`: preview or desktop-specialized surface whose parameters,
//   solver behavior, or wire protocol may evolve before v1.0.

/**
 * Desktop particle controls shared by persistent emitters and native bursts.
 * Browser bursts ignore `profile`.
 * @target desktop
 * @stability experimental
 */
export interface ParticleProfile {
  /** Half-angle from 0 to 180 degrees about velocity. Spread varies speed by ±spread. */
  coneDeg?: number;
  /** World or camera-space acceleration in units per second squared. */
  wind?: [number, number, number];
  /** Nonnegative exponential damping in inverse seconds. */
  drag?: number;
  /** Up to eight absolute sizes at increasing normalized ages strictly between 0 and 1. */
  sizeCurve?: { at: number; value: number }[];
  /** Up to eight RGBA values at increasing normalized ages strictly between 0 and 1. */
  colorCurve?: { at: number; value: [number, number, number, number] }[];
}

/**
 * Continuous particles attached to an entity. Offset and velocity use entity local space; lifetimes use seconds.
 * @target desktop
 * @stability experimental
 */
export interface ParticleEmitterDesc {
  profile?: ParticleProfile;
  /** Particles per second, accumulated on fixed simulation ticks. */
  rate?: number;
  offset?: [number, number, number];
  velocity?: [number, number, number];
  spread?: number;
  colorStart?: [number, number, number, number];
  colorEnd?: [number, number, number, number];
  sizeStart?: number;
  sizeEnd?: number;
  lifetime?: number;
  gravityScale?: number;
  enabled?: boolean;
}
/**
 * World-space motion ribbon retained for a fixed lifetime.
 * @target desktop
 * @stability experimental
 */
export interface TrailDesc {
  width?: number;
  lifetime?: number;
  colorStart?: [number, number, number, number];
  colorEnd?: [number, number, number, number];
  minDistance?: number;
  enabled?: boolean;
}
export interface Vec2 {
  x: number;
  y: number;
}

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

export interface Ray {
  origin: Vec3;
  direction: Vec3;
}

export interface EntityState {
  name: string;
  tags: string[];
  position: Vec3;
  rotation: Quat;
  linearVelocity: Vec3;
  angularVelocity: Vec3;
}

/**
 * Contact response measured before the physics solver runs.
 * @target desktop, web
 * @stability experimental
 */
export interface Impact {
  tick: number;
  other: string;
  speed: number;
  point: [number, number, number];
  normal: [number, number, number];
  remainingTicks: number;
}

/**
 * Pre-solver contact speed watches and optional animation parameter triggers.
 * @target desktop, web
 * @stability experimental
 */
export interface ImpactApi {
  watch(entity: string, spec: { minSpeed: number; recoveryTicks: number; parameter?: string }): boolean;
  get(entity: string): Impact | null;
  stop(entity: string): boolean;
}

export interface CollisionEvent {
  tick: number;
  entityA: string;
  entityB: string;
  point: Vec3;
  normal: Vec3;
  isSensor: boolean;
}

export interface RaycastHit {
  entity: string;
  point: Vec3;
  normal: Vec3;
  distance: number;
}

/**
 * Entry fields match raycast. A clipped or open surface has no exit.
 * @target desktop, web
 * @stability experimental
 */
export interface RaySpan extends RaycastHit {
  exit: RaycastHit | null;
}

export type NavPoint = [number, number, number];

/**
 * Walkable 2D grid or 3D triangle navigation surface.
 * @target desktop, web
 * @stability experimental
 */
export type NavigationSurface =
  | { kind: "grid"; origin: [number, number]; size: [number, number]; cellSize: number;
      blocked?: [number, number][] }
  | { kind: "mesh"; vertices: NavPoint[]; triangles: [number, number, number][] };

export interface SpatialFilter {
  /** Collision layer bits to include. Defaults to all layers. */
  layers?: number;
  exclude?: string;
}

/**
 * 3D ballistic round parameters for multi-surface penetration and impulse transfer.
 * @target desktop, web
 * @stability experimental
 */
export interface RoundSpec {
  origin: [number, number, number];
  direction: [number, number, number];
  maxDistance: number;
  exclude?: string;
  energy: number;
  momentum: number;
  /** Energy per world unit. Strongest matching tag wins. Untagged cover stops the round. */
  resistanceByTag: Record<string, number>;
}

/** The exit is null when the round stops in the material. */
export interface RoundImpact extends RaySpan {
  energyIn: number;
  energyOut: number;
  impulse: number;
}

export interface CharacterMoveOptions {
  /** Resize a 3D kinematic capsule, retaining foot position and checking overhead clearance. */
  capsuleHalfHeight?: number;
  maxSlopeDeg?: number;
  stepHeight?: number;
  skinWidth?: number;
  maxSlides?: number;
}

export interface CharacterMoveResult {
  /** Actual half height after the clearance check. */
  capsuleHalfHeight?: number;
  position: Vec3;
  grounded: boolean;
  hitWall: boolean;
  hitCeiling: boolean;
  groundNormal: Vec3;
}

/**
 * 3D character motor input. Supply intent each fixed tick. Positive forward faces -Z at yaw zero.
 * Browser physics runs a JavaScript approximation of the native Jolt 3D sweep.
 * @target desktop, web
 * @stability experimental
 */
export interface ThirdPersonInput {
  right?: number;
  forward?: number;
  /** Radians, positive to the right. Defaults to the active camera heading. */
  yaw?: number;
  sprint?: boolean;
  /** Jump and dodge fire on the rising edge while grounded. */
  jump?: boolean;
  dodge?: boolean;
  speed?: number;
  sprintSpeed?: number;
  acceleration?: number;
  jumpSpeed?: number;
  /** Downward acceleration. Defaults to the scene's downward gravity. */
  gravity?: number;
  dodgeSpeed?: number;
  dodgeDuration?: number;
  dodgeCooldown?: number;
  /** Radians per second. Set to zero to leave orientation to the game. */
  turnSpeed?: number;
  /** Minimum horizontal approach distance while locked. Zero disables the limit. */
  lockStopDistance?: number;
  stepHeight?: number;
  maxSlopeDeg?: number;
}

/**
 * Result of a 3D third-person character motor step.
 * @target desktop, web
 * @stability experimental
 */
export interface ThirdPersonResult extends CharacterMoveResult {
  /** Actual displacement per second after collision response. */
  velocity: Vec3;
  planarSpeed: number;
  dodging: boolean;
}

/**
 * 3D collision-aware orbit camera input. All angles in radians. Look deltas are per tick.
 * @target desktop, web
 * @stability experimental
 */
export interface OrbitCameraInput {
  yaw?: number;
  pitch?: number;
  lookX?: number;
  lookY?: number;
  distance?: number;
  height?: number;
  /** Sphere radius for camera clearance. */
  radius?: number;
  /** Smoothing rate in inverse seconds. Set to zero for an immediate response. */
  response?: number;
  /** Collision layer mask. Zero disables collision. */
  layers?: number;
  lockTarget?: string | null;
  /** View angle in radians relative to the target heading. */
  lockYawOffset?: number;
}

/**
 * Resolved heading and lock state from `world.orbitCamera`.
 * @target desktop, web
 * @stability experimental
 */
export interface OrbitView {
  yaw: number;
  pitch: number;
  locked: boolean;
  /** Unsmoothed heading toward the lock target, independent of the camera offset. */
  targetYaw?: number;
}

/**
 * Key-value gameplay state carried across `world.loadScene` transitions and included in save slots.
 * @target desktop, web
 * @stability stable-candidate
 */
export interface StateApi {
  get<T = unknown>(key: string): T | null;
  set(key: string, value: unknown): void;
  delete(key: string): boolean;
  keys(): string[];
  clear(): void;
}

/**
 * Immediate-mode world-space debug primitives cleared on each simulation tick.
 * @target desktop, web
 * @stability stable-candidate
 */
export interface DebugApi {
  clear(): void;
  line(
    from: [number, number, number],
    to: [number, number, number],
    color?: [number, number, number, number],
  ): void;
  box(
    center: [number, number, number],
    halfExtents: [number, number, number],
    color?: [number, number, number, number],
  ): void;
  sphere(
    center: [number, number, number],
    radius: number,
    color?: [number, number, number, number],
  ): void;
}

/**
 * Circular world-space decal projected onto 3D geometry in the desktop renderer.
 * @target desktop
 * @stability experimental
 */
export interface Decal {
  position: [number, number, number];
  normal: [number, number, number];
  radius: number;
  depth: number;
  color: [number, number, number, number];
}

/**
 * Runtime 3D post-processing and decal parameters for `world.setPostProcess`.
 * @target desktop
 * @stability experimental
 */
export interface PostProcessSpec {
  /** Directional contact shadow strength in [0, 1]. */
  contactShadows?: number;
  /** Replace the active world projections, up to 16. Pass [] to clear. */
  decals?: Decal[];
  tonemap?: boolean;
  exposure?: number;
  bloomIntensity?: number;
  bloomThreshold?: number;
  fogColor?: [number, number, number] | null;
  fogStart?: number;
  fogEnd?: number;
  ssaoIntensity?: number;
  ssaoRadius?: number;
}

export type MouseButton = "left" | "right" | "middle" | "MouseLeft" | "MouseRight" | "MouseMiddle";

/** Action names mapped to OR-combined native key, mouse, or gamepad button names. */
export type InputBindings = Record<string, string[]>;
export interface InputProfiles {
  version: 1;
  active: string;
  profiles: Record<string, InputBindings>;
}

/**
 * Fixed-tick keyboard, mouse, controller, and action-profile queries.
 * @target desktop, web
 * @stability stable-candidate
 */
export interface InputApi {
  /** Define or replace a complete profile atomically. Up to 16 profiles and 256 actions each. */
  defineProfile(name: string, bindings: InputBindings): boolean;
  /** Apply a profile immediately. Changed actions have no synthetic edges this tick. */
  switchProfile(name: string): boolean;
  /** Rebind an existing profile. [] removes the action. */
  rebindProfile(profile: string, action: string, keys: string[]): boolean;
  activeProfile(): string;
  /** Sorted profile names. New states start with "default". */
  profiles(): string[];
  /** Versioned JSON suitable for explicit persistence via settings or application storage. */
  exportProfiles(): string;
  /** Atomically replace all profiles from version 1 JSON. Invalid input leaves state intact. */
  importProfiles(json: string): boolean;
  /** Replace digital bindings in the active profile and resync changed edges this tick. [] clears it. */
  bindAction(name: string, keys: string[]): boolean;
  isActionDown(name: string): boolean;
  wasActionPressed(name: string): boolean;
  wasActionReleased(name: string): boolean;
  /** Controller pulse on Linux and Windows XInput. Strength 0..1, seconds 0..5, capped at the maximum.
   * Zero cancels. Negative or non-finite values are ignored. Unsupported hosts do nothing. */
  rumble(strength: number, durationSeconds: number): void;
  isKeyDown(key: string): boolean;
  wasKeyPressed(key: string): boolean;
  wasKeyReleased(key: string): boolean;
  /** touchControls is 1 on mobile hosts. With camera.pointer_lock, lookX and lookY give relative mouse motion in radians per tick. */
  axis(name: string): number;
  isMouseDown(button: MouseButton): boolean;
  wasMousePressed(button: MouseButton): boolean;
  wasMouseReleased(button: MouseButton): boolean;
  mousePosition(): Vec2;
  mouseDelta(): Vec2;
  scrollDelta(): Vec2;
}

export type TextAlign = "left" | "center" | "right";
export type AudioBus = "master" | "sfx" | "music" | "ambience" | "voice" | "ui";
export type AudioSubBus = Exclude<AudioBus, "master">;

export type AudioBusFilterSpec =
  | {
      mode: "off";
      /** Optional ramp duration in seconds ([0, 60], default 0). */
      fadeSeconds?: number;
    }
  | {
      mode: "lowPass" | "highPass" | "bandPass";
      /** Cutoff or center frequency in Hz ([20, 20000]). */
      cutoffHz: number;
      /** Filter resonance Q ([0.5, 10], default 0.7071). */
      q?: number;
      /** Wet/dry blend ([0, 1], default 1). */
      mix?: number;
      /** Optional parameter ramp duration in seconds ([0, 60], default 0). */
      fadeSeconds?: number;
    };

export type AudioAuxEffectSpec =
  | {
      mode: "off";
      /** Optional return fade-out duration in seconds ([0, 60], default 0). */
      fadeSeconds?: number;
    }
  | {
      mode: "delay";
      /** Delay time in seconds ([0.01, 1.0], default 0.25). */
      delaySeconds?: number;
      /** Feedback gain ([0, 0.85], default 0.35). */
      feedback?: number;
      /** Feedback low-pass damping cutoff in Hz ([200, 20000], default 6000). */
      dampingHz?: number;
      /** Stereo ping-pong cross-feedback ([0, 1], default 0.25). */
      crossFeed?: number;
      /** Return gain into master ([0, 1], default 1). */
      returnGain?: number;
      /** Optional return gain ramp duration in seconds ([0, 60], default 0). */
      fadeSeconds?: number;
    }
  | {
      mode: "room";
      /** Room size scale factor ([0.25, 2.0], default 1.0). */
      roomSize?: number;
      /** Decay feedback ([0, 0.85], default 0.55). */
      feedback?: number;
      /** High-frequency damping cutoff in Hz ([200, 20000], default 4500). */
      dampingHz?: number;
      /** Return gain into master ([0, 1], default 1). */
      returnGain?: number;
      /** Optional return gain ramp duration in seconds ([0, 60], default 0). */
      fadeSeconds?: number;
    };

export type MusicTransitionMode = "crossfade" | "fadeOutIn" | "replace";
export type MusicFadeCurve = "linear" | "equalPower";
export type MusicContinuity = "restart" | "syncTime";

export interface MusicTransitionSpec {
  clip: string;
  /** Target linear volume ((0, 2], default 0.6). */
  volume?: number;
  /** Loop playback until stopped or replaced (default true). */
  looping?: boolean;
  /** Playback rate multiplier ([0.125, 8], default 1). */
  pitch?: number;
  /** Transition duration in seconds ([0, 60], default 0.5). */
  fadeSeconds?: number;
  /** Transition overlap behavior (default "crossfade"). */
  mode?: MusicTransitionMode;
  /** Fade envelope shape (default "equalPower"). */
  curve?: MusicFadeCurve;
  /** Playback position policy for the incoming track (default "restart"). */
  continuity?: MusicContinuity;
}

export type MenuTheme = "dark" | "light" | "contrast";
export interface MenuChoiceOption { value: string; text: string }

export type MenuWidget =
  | { kind: "input"; id: string; text: string; value: string; maxLength?: number }
  | { kind: "scroll"; height: number; child: MenuWidget }
  | { kind: "panel"; theme?: MenuTheme; disabled?: boolean; child: MenuWidget }
  | { kind: "toggle"; id: string; text: string; value: boolean; onText?: string; offText?: string }
  | { kind: "choice"; id: string; text: string; value: string; options: MenuChoiceOption[] }
  | { kind: "flex"; row?: boolean; gap?: number; weights?: number[]; children: MenuWidget[] }
  | { kind: "grid"; columns: number; gap?: number; children: MenuWidget[] }
  | { kind: "label"; text: string; size?: number }
  | { kind: "button"; id: string; text: string }
  | { kind: "slider"; id: string; text: string; value: number; step?: number };

export interface MenuSpec {
  width: number;
  height: number;
  /** Freeze world simulation while input and script ticks continue. */
  pause?: boolean;
  root: MenuWidget;
}

export type MenuAction =
  | { kind: "press"; id: string }
  | { kind: "change"; id: string; value: number }
  | { kind: "toggle"; id: string; value: boolean }
  | { kind: "select"; id: string; value: string }
  | { kind: "edit"; id: string; value: string }
  | { kind: "submit"; id: string; value: string };

/**
 * Normalized screen-space HUD drawing and retained flex/grid menus on desktop and web.
 * @target desktop, web
 * @stability stable-candidate
 */
export interface HudApi {
  /** Open or replace the active menu layout on desktop and web. Set once when opening; pass null to close. */
  setMenu(spec: MenuSpec | null): boolean;
  /** The action for this tick, including edited or submitted text input values. */
  menuAction(): MenuAction | null;
  clear(): void;
  rect(x: number, y: number, w: number, h: number, color?: [number, number, number, number]): void;
  /**
   * Draw a filled panel with an inset border. On desktop, borderPx defaults to 2
   * and is clamped to 0 through 24 pixels. The optional roundness
   * sets the corner radius as a fraction of the shorter side in pixels, clamped
   * to 0 through 0.5. Zero (the default) keeps square corners. At 0.5 a square
   * becomes a circle and a rectangle becomes a pill. Web panels stay square.
   * Desktop skips the panel if either numeric style argument is non-finite.
   * @stability stable-candidate
   */
  panel(
    x: number,
    y: number,
    w: number,
    h: number,
    fillColor?: [number, number, number, number],
    borderColor?: [number, number, number, number],
    borderPx?: number,
    roundness?: number,
  ): void;
  bar(
    x: number,
    y: number,
    w: number,
    h: number,
    value: number,
    bgColor?: [number, number, number, number],
    fillColor?: [number, number, number, number],
  ): void;
  text(
    x: number,
    y: number,
    text: string,
    scale?: number,
    color?: [number, number, number, number],
    align?: TextAlign,
  ): void;
}

export interface SpawnEntitySpec {
  /** Reuse the mesh and size of a named 3D scene entity, including hidden templates. */
  meshSource?: string;
  name: string;
  tags?: string[];
  position?: [number, number, number];
  rotationDeg?: [number, number, number];
  bodyType?: "static" | "dynamic" | "kinematic";
  mass?: number;
  friction?: number;
  restitution?: number;
  fixedRotation?: boolean;
  ccd?: boolean;
  shape?: "box" | "circle" | "sphere" | "capsule";
  halfExtents?: [number, number, number];
  radius?: number;
  halfHeight?: number;
  layer?: number;
  mask?: number;
  color?: [number, number, number, number];
  linearVelocity?: [number, number, number];
  parent?: string;
  parentBone?: string;
}

/**
 * 2D or 3D targeting arc from the actor origin to visible collider centers.
 * @target desktop, web
 * @stability stable-candidate
 */
export interface TargetArc {
  range: number;
  /** Defaults to 60 degrees. Use 180 for all directions. */
  halfAngleDeg?: number;
  /** World direction. Defaults to local +X in 2D and local -Z in 3D. */
  direction?: [number, number, number];
  tag?: string;
  layers?: number;
  occluders?: number;
}

export interface EffectSpec {
  id: string;
  durationTicks: number;
  maxStacks?: number;
  pulse?: { intervalTicks: number; damage: number };
  silence?: boolean;
  /** meleeDamage and meleeArmor affect native contact. Other keys are game-defined. */
  modifiers?: Record<string, number>;
}

export interface AbilitySpec {
  cooldownTicks: number;
  /** Omit to cast on the owner. */
  target?: TargetArc;
  damage?: number;
  effect?: EffectSpec;
}

export interface ActiveEffect {
  spec: EffectSpec;
  stacks: number;
  remainingTicks: number;
  nextPulseTicks: number | null;
}

/**
 * 2D and 3D abilities, fixed-tick cooldowns, and status effects. Durations count unpaused simulation ticks including the cast tick.
 * @target desktop, web
 * @stability stable-candidate
 */
export interface AbilityApi {
  define(actor: string, id: string, spec: AbilitySpec): boolean;
  /** Returns the affected entity, or null if the cast failed. */
  cast(actor: string, id: string): string | null;
  /** Unknown actor or ability returns null. A ready timer returns zero. */
  cooldown(actor: string, id: string): number | null;
  apply(actor: string, effect: EffectSpec): boolean;
  remove(actor: string, id: string): boolean;
  status(actor: string, id: string): ActiveEffect | null;
  modifier(actor: string, key: string): number;
}

export interface MeleeSpec {
  hitbox: TargetArc;
  damage: number;
  /** Added speed away from the attacker. */
  knockback?: number;
  windupTicks?: number;
  activeTicks?: number;
  recoveryTicks?: number;
}

/**
 * Kinematic NPC behavior on a configured navigation surface.
 * @target desktop, web
 * @stability experimental
 */
export interface NpcSpec {
  speed: number;
  radius: number;
  patrol?: [number, number, number][];
  follow?: string;
  /** Defaults to 1.5 world units. */
  followDistance?: number;
  /** Acquire living targets with this tag. Omit for peaceful movement. */
  sight?: TargetArc & {tag: string};
  /** Inherits the sight tag. The actor faces the target before winding up. */
  attack?: MeleeSpec;
  /** Pursue the last seen position after losing sight. */
  memoryTicks?: number;
  /** Additional ticks after recovery before another attack. */
  cooldownTicks?: number;
  /** Return to the starting point at or below this health. */
  retreatHealth?: number;
}

export interface NpcState {
  mode: "idle" | "patrol" | "follow" | "chase" | "search" | "attack"
    | "guard" | "retreat" | "return" | "defeated";
  target: string | null;
  waypoint: number;
  cooldownTicks: number;
  memoryTicks: number;
  lastSeen: [number, number, number] | null;
}

export interface CombatState {
  health: number | null;
  phase: "idle" | "windup" | "active" | "recovery";
  /** Hits resolved during the last completed simulation step. */
  hits: { target: string; damage: number; remaining: number }[];
}

/**
 * glTF pose blend trees and masked bone layers driven by the base clip clock.
 * @target desktop, web
 * @stability experimental
 */
export interface AnimationMix {
  tree?: {
    value: number;
    /** Two to sixteen points in strictly increasing threshold order. */
    points: { at: number; clip: string }[];
  };
  /** Later layers override earlier layers on the same animated channels. */
  layers?: {
    clip: string;
    bones: string[];
    descendants?: boolean;
    weight: number;
    speed?: number;
    /** Seconds relative to the scaled base playback time. */
    offset?: number;
    looping?: boolean;
  }[];
}

/**
 * Three consecutive glTF nodes for 3D two-bone IK. Pole and target are mesh-local points.
 * @target desktop, web
 * @stability experimental
 */
export type IKChain = {
  root: string;
  mid: string;
  tip: string;
  pole: [number, number, number];
  /** Rotation influence from 0 to 1, default 1. */
  weight?: number;
} & (
  | { target: [number, number, number]; ground?: never }
  | {
      target?: never;
      /** Probe from above the animated tip to below it, in world units. */
      ground: { above: number; below: number; offset?: number; align?: boolean; layers?: number };
    }
);

export interface AnimationCue {
  name: string;
  /** Clip time in seconds. */
  time: number;
}

/**
 * Root-motion extraction and detached clip cue configuration.
 * @target desktop, web
 * @stability experimental
 */
export interface AnimationMotionSpec {
  /** Extract horizontal movement from a glTF scene root. Include local Y with vertical. */
  root?: { node: string; vertical?: boolean };
  /** Named base clips. Events use (0, duration] and markers use [0, duration). */
  clips?: Record<string, { events?: AnimationCue[]; markers?: AnimationCue[] }>;
}

export interface AnimationControlSpec {
  clip?: string;
  playing?: boolean;
  looping?: boolean;
  speed?: number;
  resetTime?: boolean;
  /** Crossfade seconds from the visible outgoing pose, including interrupted transitions. */
  blendDuration?: number;
}

export interface PointLightSpec {
  position?: [number, number, number];
  color?: [number, number, number];
  intensity?: number;
  range?: number;
  direction?: [number, number, number] | null;
  coneDeg?: number | null;
  shadowCaster?: boolean;
}

export interface ParticleBurstSpec {
  /** Desktop-only velocity cone, wind, drag, and lifetime curves. Ignored by the browser player. @target desktop @stability experimental */
  profile?: ParticleProfile;
  /** Render a 3D ribbon from this offset to each particle. */
  tailOffset?: [number, number, number];
  /** Extend each 3D ribbon backwards along its velocity by this duration. */
  streakSeconds?: number;
  /** Use camera-relative positions and velocities with the foreground depth range. */
  cameraSpace?: boolean;
  position?: [number, number, number];
  velocity?: [number, number, number];
  spread?: number;
  count?: number;
  color?: [number, number, number, number];
  size?: number;
  lifetime?: number;
  gravityScale?: number;
}

export interface InventoryCatalog {
  /** Number of backpack stacks, from 1 to 256. */
  capacity: number;
  items: Record<string, {
    maxStack?: number;
    slot?: string;
    modifiers?: Record<string, number>;
  }>;
}

export interface InventoryView {
  capacity: number;
  stacks: { item: string; count: number }[];
  equipped: Record<string, string | undefined>;
  modifiers: Record<string, number | undefined>;
}

/**
 * 2D and 3D item stacks and equipment slots on desktop and web. Mutations are atomic. Counts exclude worn equipment.
 * @target desktop, web
 * @stability stable-candidate
 */
export interface InventoryApi {
  configure(owner: string, catalog: InventoryCatalog): boolean;
  add(owner: string, item: string, count?: number): boolean;
  remove(owner: string, item: string, count?: number): boolean;
  transfer(from: string, to: string, item: string, count?: number): boolean;
  equip(owner: string, slot: string, item: string): boolean;
  unequip(owner: string, slot: string): boolean;
  inspect(owner: string): InventoryView | null;
  count(owner: string, item: string): number;
  equipped(owner: string, slot: string): string | null;
  modifier(owner: string, key: string): number;
}

/**
 * Per-entity JSON components on desktop and web. Each value is copied and must fit in 4096 bytes of JSON.
 * @target desktop, web
 * @stability stable-candidate
 */
export interface ComponentApi {
  set(entity: string, key: string, value: unknown): boolean;
  get<T = unknown>(entity: string, key: string): T | null;
  has(entity: string, key: string): boolean;
  remove(entity: string, key: string): boolean;
  keys(entity: string): string[];
  /** Names of live entities with all 1 to 16 requested components, sorted by name. */
  query(...keys: string[]): string[];
}

export interface GameEvent<T = unknown> {
  /** Tick when the event was emitted. */
  tick: number;
  topic: string;
  payload: T;
}

/**
 * Scene-local fixed-tick event bus on desktop and web. All readers see the same events for one tick after emission.
 * @target desktop, web
 * @stability stable-candidate
 */
export interface EventApi {
  emit(topic: string, payload?: unknown): boolean;
  read<T = unknown>(topic?: string): GameEvent<T>[];
}

export interface PoolTemplate {
  /** Reuse the mesh, size and material of a named 3D scene entity, including hidden templates. */
  meshSource?: string;
  tags?: string[];
  position?: [number, number, number];
  rotationDeg?: [number, number, number];
  scale?: [number, number, number];
  bodyType?: "static" | "dynamic" | "kinematic";
  mass?: number;
  friction?: number;
  restitution?: number;
  linearDamping?: number;
  angularDamping?: number;
  gravityScale?: number;
  fixedRotation?: boolean;
  ccd?: boolean;
  shape?: "box" | "circle" | "sphere" | "capsule";
  halfExtents?: [number, number, number];
  radius?: number;
  halfHeight?: number;
  isSensor?: boolean;
  layer?: number;
  mask?: number;
  color?: [number, number, number, number];
  emissive?: [number, number, number];
  linearVelocity?: [number, number, number];
  angularVelocity?: [number, number, number];
  castShadow?: boolean;
  health?: number;
  emitter?: ParticleEmitterDesc;
  trail?: TrailDesc;
  parent?: string;
  parentBone?: string;
}

export interface PoolSpec {
  /** Fixed slot capacity, from 1 to 4096. */
  capacity: number;
  /** Optional number of slot buffers to pre-allocate at creation (0 to capacity). */
  prewarm?: number;
  template?: PoolTemplate;
}

export interface PoolAcquireSpec {
  position?: [number, number, number];
  rotationDeg?: [number, number, number];
  scale?: [number, number, number];
  linearVelocity?: [number, number, number];
  angularVelocity?: [number, number, number];
  color?: [number, number, number, number];
  emissive?: [number, number, number];
  health?: number | null;
  parent?: string | null;
  parentBone?: string | null;
}

export interface PoolStats {
  capacity: number;
  active: number;
  available: number;
  peakActive: number;
  acquires: number;
  releases: number;
  reused: number;
}

/**
 * 2D and 3D scene-local entity pools on desktop and web. Pooled entities are not persistent across scenes.
 * @target desktop, web
 * @stability stable-candidate
 */
export interface PoolApi {
  create(pool: string, spec: PoolSpec): boolean;
  /** Acquire a slot and spawn a live entity reset to the template, or null when full or invalid. */
  acquire(pool: string, overrides?: PoolAcquireSpec): string | null;
  /** Despawn a live pooled entity and return its slot. Rejects stale, repeated or non-pooled names. */
  release(entity: string): boolean;
  /** Despawn all active entities in the pool and return how many were released. */
  releaseAll(pool: string): number;
  /** Despawn all active entities in the pool and remove the pool definition. */
  destroy(pool: string): boolean;
  isActive(entity: string): boolean;
  poolOf(entity: string): string | null;
  stats(pool: string): PoolStats | null;
  list(): string[];
}

/** Catalog replacements are atomic. Locale tags use ASCII hyphen-separated subtags. */
export interface LocalizationConfig {
  fallback: string;
  locale: string;
  catalogs: Record<string, Record<string, string>>;
}
/**
 * String localization catalogs with deterministic fallback and single-pass interpolation.
 * @target desktop, web
 * @stability stable-candidate
 */
export interface LocalizationApi {
  configure(config: LocalizationConfig): boolean;
  setLocale(locale: string): boolean;
  /** Current normalized lowercase locale; defaults to en. */
  locale(): string;
  /** Exact locale, primary language, fallback, then literal key. Missing placeholders stay visible. */
  t(key: string, params?: Record<string, string>): string;
}

/** Host-supplied data for one fixed tick. No transport is exposed to scripts. */
export interface NetworkInput { buttons: number; axes: [number, number]; }
export interface NetworkPlayerInput { playerId: number; input: NetworkInput; }
export interface NetworkSnapshot {
  online: boolean;
  tick: number;
  localPlayerId: number | null;
  players: NetworkPlayerInput[];
}
/**
 * Fixed-tick multiplayer input session bridge (`kardyn host` on desktop and `?ws=` on web).
 * @target desktop, web
 * @stability experimental
 */
export interface NetworkApi {
  snapshot(): NetworkSnapshot;
  /** Replace this tick's local input. Returns false offline or for invalid input. */
  submitInput(input: NetworkInput): boolean;
}

/**
 * Simulation and presentation surface passed to `KardynScript` lifecycle hooks.
 * Members default to `@target desktop, web` and `@stability stable-candidate` unless annotated otherwise.
 * @target desktop, web
 * @stability stable-candidate
 */
export interface WorldApi {
  readonly tick: number;
  readonly dt: number;
  readonly elapsedSecs: number;
  readonly hasReplay: boolean;
  readonly isTest: boolean;
  /** A retained menu with `pause: true` is currently suspending gameplay. @target desktop, web @stability stable-candidate */
  isPaused(): boolean;
  /** Hosted multiplayer input session preview. @target desktop, web @stability experimental */
  readonly network: NetworkApi;
  /** Digital bindings, profiles, pointer state, and axes. @target desktop, web @stability stable-candidate */
  readonly input: InputApi;
  /** Normalized HUD primitives and retained menus. @target desktop, web @stability stable-candidate */
  readonly ui: HudApi;
  /** Scene-carried key-value gameplay state. @target desktop, web @stability stable-candidate */
  readonly state: StateApi;
  /** Pre-solver contact watches. @target desktop, web @stability experimental */
  readonly impacts: ImpactApi;
  /** Per-entity JSON components. @target desktop, web @stability stable-candidate */
  readonly components: ComponentApi;
  /** One-tick scene event bus. @target desktop, web @stability stable-candidate */
  readonly events: EventApi;
  /** Fixed-capacity scene-local entity pools. @target desktop, web @stability stable-candidate */
  readonly pools: PoolApi;
  /** Item stacks and equipment slots. @target desktop, web @stability stable-candidate */
  readonly inventory: InventoryApi;
  /** Cooldown abilities and status effects. @target desktop, web @stability stable-candidate */
  readonly abilities: AbilityApi;
  /** String catalogs with deterministic fallback and single-pass interpolation. @target desktop, web @stability stable-candidate */
  readonly i18n: LocalizationApi;
  /** Small string preferences independent of save slots. Tests and replays use memory. @target desktop, web @stability stable-candidate */
  readonly settings: {
    get(key: string): string | null;
    set(key: string, value: string): boolean;
  };
  /** Immediate-mode world-space debug lines, boxes, and spheres. @target desktop, web @stability stable-candidate */
  readonly debug: DebugApi;

  getEntity(name: string): EntityState | null;
  listEntities(): EntityState[];
  findByTag(tag: string): EntityState[];

  setPosition(name: string, x: number, y: number, z?: number): boolean;
  setRotation(name: string, rxDeg: number, ryDeg: number, rzDeg: number): boolean;
  setScale(name: string, sx: number, sy: number, sz: number): boolean;
  setColor(name: string, r: number, g: number, b: number, a?: number): boolean;
  setEmissive(name: string, r: number, g: number, b: number): boolean;
  setVelocity(name: string, x: number, y: number, z?: number): boolean;
  applyImpulse(name: string, x: number, y: number, z?: number): boolean;
  setAngularVelocity(name: string, wx: number, wy: number, wz?: number): boolean;
  applyAngularImpulse(name: string, tx: number, ty: number, tz?: number): boolean;
  /**
   * 3D collision-aware orbit camera. Request before movement; placement resolves after physics.
   * Browser physics approximates camera clearance against JavaScript collider shapes.
   * @target desktop, web
   * @stability experimental
   */
  orbitCamera(subject: string, input: OrbitCameraInput): OrbitView | null;
  /**
   * 3D character motor. Call once per fixed tick for an unparented, kinematic 3D character.
   * Browser physics runs a JavaScript approximation of the native Jolt 3D sweep.
   * @target desktop, web
   * @stability experimental
   */
  moveThirdPerson(name: string, input: ThirdPersonInput): ThirdPersonResult | null;
  /** Swept kinematic character movement on desktop and web. @target desktop, web @stability stable-candidate */
  moveCharacter(
    name: string,
    dx: number,
    dy: number,
    dz?: number,
    options?: CharacterMoveOptions,
  ): CharacterMoveResult | null;

  spawnEntity(spec: SpawnEntitySpec): boolean;
  despawnEntity(name: string): boolean;
  setParent(child: string, parent: string | null, bone?: string): boolean;

  setCamera(
    position: [number, number, number],
    target: [number, number, number],
    orthoHeight?: number,
  ): void;
  /**
   * Set the vertical field of view without moving the 3D camera or changing
   * its aspect fitting. Only finite angles strictly between 1 and 179 degrees
   * apply. Ignored in 2D. Use `world.setCameraFov?.(degrees)` in shared scripts.
   * @target desktop
   * @stability stable-candidate
   */
  setCameraFov?(degrees: number): void;
  shakeCamera(intensity: number, duration: number): void;
  /**
   * Desktop 3D post-processing and projected decals (`undefined` in the browser player).
   * Refused by `kardyn validate --target web` unless guarded.
   * @target desktop
   * @stability experimental
   */
  setPostProcess(spec: PostProcessSpec): void;
  cameraRay(normX: number, normY: number, aspect?: number): Ray;

  playSound(clip: string, volume?: number, pitch?: number, bus?: AudioSubBus): void;
  playSoundAt(
    clip: string,
    position: [number, number, number],
    volume?: number,
    pitch?: number,
    maxDistance?: number,
    /** Full-volume radius. Values outside [0, maxDistance) use 0. */
    radius?: number,
    bus?: AudioSubBus,
  ): void;
  /** Replaces music immediately. Omitted, non-positive and non-finite fades are instant. */
  playMusic(clip: string, volume?: number, looping?: boolean, pitch?: number, fadeInSeconds?: number): void;
  /** Fade from the current gain. Omitted, non-positive and non-finite fades are instant. */
  stopMusic(fadeOutSeconds?: number): void;
  /** Transition music with crossfade or fade-out-in, curve, and optional time continuity. @target desktop, web @stability stable-candidate */
  transitionMusic(spec: MusicTransitionSpec): boolean;
  /** Set linear bus volume in [0, 2]. Optional fadeSeconds in [0, 60] ramps from the current gain. */
  setAudioBusVolume(bus: AudioBus, volume: number, fadeSeconds?: number): boolean;
  getAudioBusVolume(bus: AudioBus): number;
  /** Configure a per-bus filter, or pass null to bypass. Invalid input preserves the current filter. @target desktop, web @stability stable-candidate */
  setAudioBusFilter(bus: AudioBus, spec: AudioBusFilterSpec | null): boolean;
  getAudioBusFilter(bus: AudioBus): AudioBusFilterSpec;
  /** Set a sub-bus send level in [0, 1] to the shared aux effect bus. Rejects "master". @target desktop, web @stability stable-candidate */
  setAudioBusSend(bus: AudioSubBus, level: number, fadeSeconds?: number): boolean;
  getAudioBusSend(bus: AudioSubBus): number;
  /** Configure the shared stereo aux effect ("delay" or "room"), or pass null to disable. @target desktop, web @stability stable-candidate */
  setAudioAuxEffect(spec: AudioAuxEffectSpec | null): boolean;
  getAudioAuxEffect(): AudioAuxEffectSpec;
  /** Prepare one declared scene in advance (worker on desktop, descriptor prefetch on web). Activate with loadScene. @target desktop, web @stability stable-candidate */
  preloadScene(relativePath: string): boolean;
  /** Carry a scene-defined root and its components across same-mode scene changes. @target desktop, web @stability stable-candidate */
  setPersistent(name: string, enabled: boolean): boolean;
  /** Queue a transition at the end of this tick. Wait for a matching preload if necessary. @target desktop, web @stability stable-candidate */
  loadScene(relativePath: string): boolean;
  /** Protects unreadable, incompatible and future-format slots from overwrite. Tests and replays use memory. @target desktop, web @stability stable-candidate */
  saveSlot(slot: string): boolean;
  /** Register saved inventory owners first. A failed load preserves current progress. @target desktop, web @stability stable-candidate */
  loadSlot(slot: string): boolean;
  /** Loads once. Initialize new progress only for a missing slot. @target desktop, web @stability stable-candidate */
  loadSlotStatus(slot: string): "loaded" | "missing" | "invalid" | "unavailable";
  /** Name of the active machine state at the last completed tick, or null for manual playback. @target desktop, web @stability stable-candidate */
  animationState(name: string): string | null;
  /** Replace root-motion and clip event tracks, or pass null to disable. @target desktop, web @stability experimental */
  setAnimationMotion(name: string, spec: AnimationMotionSpec | null): boolean;
  /** Detached events from the last animation step, in chronological order. @target desktop, web @stability experimental */
  animationEvents(name: string): (AnimationCue & { clip: string })[];
  /** World-space movement applied during the last animation step, or null if disabled. @target desktop, web @stability experimental */
  rootMotion(name: string): [number, number, number] | null;
  /** Update a declared input. Transitions run after onFixedUpdate. @target desktop, web @stability stable-candidate */
  setAnimationParameter(name: string, key: string, value: boolean | number): boolean;
  /** Supplying a clip takes over playback from the machine. @target desktop, web @stability stable-candidate */
  setAnimation(name: string, spec: AnimationControlSpec): boolean;
  /**
   * 3D two-bone inverse kinematics. Replace up to eight disjoint chains atomically; pass [] to clear.
   * @target desktop, web
   * @stability experimental
   */
  setIK(name: string, chains: IKChain[]): boolean;
  /** Replace a pose blend tree or masked layers, or pass null to show the underlying clip. @target desktop, web @stability experimental */
  setAnimationMix(name: string, mix: AnimationMix | null): boolean;
  /** Update the active blend-tree parameter. @target desktop, web @stability experimental */
  setAnimationBlendValue(name: string, value: number): boolean;
  /** Layer index starts at zero. Weight ranges from zero to one. @target desktop, web @stability experimental */
  setAnimationLayerWeight(name: string, index: number, weight: number): boolean;
  /** Scenes declare up to 64 named lights; browser WebGPU and WebGL mesh shaders evaluate the first four. @target desktop, web @stability stable-candidate */
  setLight(name: string, spec: PointLightSpec): boolean;
  /**
   * Desktop persistent entity particle emitter (`undefined` in the browser player).
   * Refused by `kardyn validate --target web` unless guarded.
   * @target desktop
   * @stability experimental
   */
  setEmitter(name: string, spec: ParticleEmitterDesc | null): boolean;
  /**
   * Desktop world-space motion ribbon trail (`undefined` in the browser player).
   * Refused by `kardyn validate --target web` unless guarded.
   * @target desktop
   * @stability experimental
   */
  setTrail(name: string, spec: TrailDesc | null): boolean;
  /** One-shot particle burst on desktop and web (browser bursts ignore `spec.profile`). @target desktop, web @stability stable-candidate */
  spawnParticles(spec: ParticleBurstSpec): boolean;

  /** First-hit solid raycast on desktop and web. @target desktop, web @stability stable-candidate */
  raycast(
    ox: number,
    oy: number,
    oz: number,
    dx: number,
    dy: number,
    dz: number,
    maxDistance: number,
    /** 3D body to exclude, such as the shooter. */
    exclude?: string,
  ): RaycastHit | null;

  /** 3D solid entry/exit intersections, nearest first. Sensors are skipped. @target desktop, web @stability experimental */
  raycastAll(
    ox: number, oy: number, oz: number,
    dx: number, dy: number, dz: number,
    maxDistance: number, exclude?: string,
  ): RaySpan[];
  /** Resolve a 3D ballistic shot and apply point impulses to dynamic bodies. @target desktop, web @stability experimental */
  fireRound(spec: RoundSpec): RoundImpact[];
  /** Closest matching visible entity, with names breaking distance ties. @target desktop, web @stability stable-candidate */
  interactionTarget(actor: string, arc: TargetArc): string | null;
  /** Starts one attack. Each target takes damage at most once per swing. @target desktop, web @stability stable-candidate */
  startMelee(actor: string, spec: MeleeSpec): boolean;
  combatState(name: string): CombatState | null;
  setHealth(name: string, points: number): boolean;
  /** Actual points removed, or null for invalid input or an entity without health. */
  damage(name: string, amount: number): number | null;

  /** Collider overlaps, sorted by distance to center then name. Includes sensors. @target desktop, web @stability stable-candidate */
  overlapSphere(origin: [number, number, number], radius: number, options?: SpatialFilter): string[];
  /** Visible centers within the inclusive cone. Occluders default to all solid layers. @target desktop, web @stability stable-candidate */
  visionCone(origin: [number, number, number], direction: [number, number, number], radius: number,
    halfAngleDeg: number, options?: SpatialFilter & { occluders?: number }): string[];
  /** Cast to the named target. The layer filter selects possible blockers. @target desktop, web @stability stable-candidate */
  hasLineOfSight(origin: [number, number, number], target: string, options?: SpatialFilter): boolean;

  /** Take control of a solid root kinematic body after configuring navigation. @target desktop, web @stability experimental */
  configureNpc(name: string, spec: NpcSpec): boolean;
  /** Release an NPC controller and stop its active route. @target desktop, web @stability experimental */
  stopNpc(name: string): boolean;
  /** Current NPC controller state, or null when unconfigured. @target desktop, web @stability experimental */
  npcState(name: string): NpcState | null;
  /** Replace the walkable surface and stop all current routes on success. @target desktop, web @stability experimental */
  configureNavigation(surface: NavigationSurface): boolean;
  /** Waypoints after start, including the projected destination. Null if unreachable. @target desktop, web @stability experimental */
  findPath(start: NavPoint, goal: NavPoint, radius?: number): NavPoint[] | null;
  /** Follow a path with a kinematic body. Speed is in world units per second. @target desktop, web @stability experimental */
  setDestination(name: string, goal: NavPoint, options: { speed: number; radius: number }): boolean;
  /** Cancel an active navigation route. @target desktop, web @stability experimental */
  stopNavigation(name: string): boolean;
  /** Current route status for a named actor. @target desktop, web @stability experimental */
  navigationStatus(name: string): "idle" | "moving" | "arrived" | "unreachable" | "blocked";

  rand(): number;
  log(message: string): void;
  assert(condition: boolean, message: string): void;
}

/**
 * Script module lifecycle hooks invoked by desktop and browser runtimes.
 * @target desktop, web
 * @stability stable-candidate
 */
export interface KardynScript {
  onInit?(world: WorldApi): void;
  onFixedUpdate?(world: WorldApi, dt: number): void;
  /** After combat, physics, animation and collision callbacks on each unpaused tick. */
  onAfterFixedUpdate?(world: WorldApi, dt: number): void;
  onCollision?(world: WorldApi, event: CollisionEvent): void;
}

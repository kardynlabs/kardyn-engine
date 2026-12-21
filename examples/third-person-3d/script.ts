import { initAbilities, showAbilities, updateAbilities } from "./abilities.ts";
import type { WorldApi } from "../../sdk/kardyn";
import { damage, idleGlow, initKit, jumpSpeed, showKit, updateKit } from "./equipment.ts";

let lastHealth = 0;
let locked = false;
let distance = 4.6;
let flash = 0;
let cameraHeight = 1.12;
let fallTick = 0;
const fallDuration = 17;
const hoverY = 1.17;
// At full tilt the thruster extends 0.4194 below the center. The lane is at 0.008.
const restingY = 0.4275;
let action = "";
let trail = false;
let cleared = false;
let outOfReach = 0;

export function onInit(w: WorldApi) {
  initKit(w);
  initAbilities(w);
  w.input.bindAction("jump", ["Space", "GamepadSouth"]);
  w.input.bindAction("sprint", ["Shift", "GamepadLB"]);
  w.input.bindAction("dodge", ["KeyQ", "GamepadEast"]);
  w.input.bindAction("use", ["KeyF", "GamepadNorth"]);
  w.input.bindAction("attack", ["KeyJ", "MouseLeft", "GamepadWest"]);
  w.input.bindAction("lock", ["KeyE", "GamepadRB"]);
  w.orbitCamera("courier", { distance, pitch: 0.23, height: 1.12 });
}

export function onFixedUpdate(w: WorldApi, dt: number) {
  if (w.isPaused()) return;
  const input = w.input;
  const combat = w.combatState("courier")!;
  updateKit(w, combat.phase === "idle");
  let hp = w.combatState("drone")!.health!;
  if (!hp && input.wasActionPressed("use")) {
    const target = w.interactionTarget("courier", { range: 3.2, halfAngleDeg: 75, tag: "training" });
    if (target) {
      w.setHealth(target, 3);
      hp = 3;
      cleared = false;
      outOfReach = 0;
      locked = true;
      w.setColor("iris", 1, 0.1, 0.03, 1);
      w.setEmissive("iris", 3, 0.12, 0.02);
      w.setColor("thruster", 0.05, 0.97, 0.83, 1);
      w.setEmissive("thruster", 0.06, 1.5, 1.1);
      w.playSound("armed", 0.8, 1);
    } else outOfReach = 50;
  }
  const next = cleared ? Math.min(fallDuration, fallTick + 1) : Math.max(0, fallTick - 1);
  if (next !== fallTick) {
    fallTick = next;
    const tilt = fallTick / fallDuration;
    const y = hoverY - (hoverY - restingY) * tilt * tilt;
    const drone = w.getEntity("drone")!.position;
    w.moveCharacter("drone", 0, y - drone.y, 0, { stepHeight: 0 });
    w.setRotation("drone", tilt * 36, 0, tilt * 18);
  }
  lastHealth = hp;
  updateAbilities(w);
  if (input.wasActionPressed("lock")) locked = !locked;
  distance = Math.max(4, Math.min(8, distance - input.scrollDelta().y * 0.4));
  // Track the hover height while the drone powers back up.
  if (locked && hp) {
    const drone = w.getEntity("drone")!.position;
    w.setPosition("aim", drone.x, 1.64, drone.z);
  }
  if (combat.phase === "idle") {
    cameraHeight = (hp && locked) || cleared ? Math.max(0.89, cameraHeight - 0.018) : Math.min(1.12, cameraHeight + 0.018);
  }
  const view = w.orbitCamera("courier", {
    lookX: input.axis("lookX") + input.axis("gamepad_rx") * 2.5 * dt,
    lookY: input.axis("lookY") - input.axis("gamepad_ry") * 2 * dt,
    distance,
    height: cameraHeight,
    response: hp && locked ? 4 : 14,
    lockYawOffset: hp ? -1.55 : 0,
    lockTarget: locked ? (hp ? "aim" : "beacon") : null,
  });
  const ready = combat.phase === "idle";
  const motion = w.moveThirdPerson("courier", {
    yaw: hp ? view?.targetYaw : undefined,
    right: input.axis("horizontal") || input.axis("gamepad_lx"),
    forward: input.axis("vertical") || input.axis("gamepad_ly"),
    sprint: input.isActionDown("sprint"),
    jump: ready && input.isActionDown("jump"),
    dodge: ready && input.isActionDown("dodge"),
    jumpSpeed,
    lockStopDistance: hp ? (damage > 1 ? 1.16 : 1.09) : 0,
  });
  if (!view || !motion) {
    w.assert(false, "The course needs a 3D camera and a kinematic courier");
    return;
  }
  const started = ready && motion.grounded && !motion.dodging && input.wasActionPressed("attack")
    && w.startMelee("courier", {
      hitbox: { range: 1.45, halfAngleDeg: 55, tag: "training" },
      damage, knockback: 4, windupTicks: 8, activeTicks: 4, recoveryTicks: 15,
    });
  if (started) {
    if (w.animationState("courier") === "strike") w.setAnimation("courier", { resetTime: true });
    trail = true;
    w.setTrail("gauntlet", { width: 0.12, lifetime: 0.09, colorStart: [0.06, 1, 1, 1], colorEnd: [0.05, 0.45, 1, 0] });
    w.setEmissive("gauntlet", 0.06, 2.8, 3);
  } else if (trail && combat.phase === "recovery") {
    trail = false;
    w.setTrail("gauntlet", null);
    idleGlow(w);
  }
  w.setAnimationParameter("courier", "attacking", started || !ready);
  w.setAnimationParameter("courier", "speed", motion.planarSpeed);
  w.setAnimationParameter("courier", "grounded", motion.grounded);
  w.setAnimationParameter("courier", "dodging", motion.dodging);
  // The post-step phase describes the next tick. Label the action that ran.
  action = started ? "WINDUP" : !ready ? combat.phase.toUpperCase() : motion.hitWall ? "CONTACT" : "";
}

export function onAfterFixedUpdate(w: WorldApi) {
  const combat = w.combatState("courier")!;
  const hp = w.combatState("drone")!.health!;
  if (hp < lastHealth) {
    const punched = combat.hits.some(hit => hit.target === "drone");
    const p = w.getEntity(punched ? "gauntlet" : "drone")!.position;
    w.spawnParticles({
      position: [p.x, p.y + (punched ? 0 : 0.28), p.z],
      count: punched ? 38 : 12,
      color: punched ? [0.32, 2.4, 3, 1] : [3, 0.62, 0.08, 1],
      size: punched ? 0.036 : 0.023, spread: punched ? 4.1 : 1.6,
      lifetime: 0.21, gravityScale: punched ? 0.45 : -0.5, streakSeconds: 0.032,
    });
    if (punched) {
      w.playSound("strike", 0.9, hp ? 1 : 0.8);
      w.input.rumble(0.45, 0.09);
      flash = 6;
      w.setEmissive("drone", 0.22, 1.5, 2.1);
    }
    if (!hp) {
      locked = false;
      cleared = true;
      w.playSound("shutdown", 0.35, 1);
      w.setEmissive("iris", 0, 0, 0);
      w.setColor("iris", 0.02, 0.05, 0.08, 1);
      w.setEmissive("thruster", 0, 0, 0);
      w.setColor("thruster", 0.04, 0.08, 0.12, 1);
    }
  }
  if (flash > 0 && --flash === 0) w.setEmissive("drone", 0, 0, 0);
  showAbilities(w);
  const state = action || (w.animationState("courier") ?? "idle").toUpperCase();
  w.ui.rect(0.035, 0.046, 0.93, 0.065, [0.012, 0.033, 0.059, 0.86]);
  w.ui.rect(0.035, 0.046, 0.005, 0.065, [1, 0.41, 0.09, 1]);
  w.ui.text(0.055, 0.062, "BEACON   /   03", 0.78, [1, 0.91, 0.72, 1]);
  w.ui.text(0.5, 0.062, state, 0.72, [1, 1, 1, 1], "center");
  w.ui.text(0.945, 0.062, locked ? "E   /   LOCKED" : "E   /   FREE", 0.72,
    [0.32, 1, 0.92, 1], "right");
  if (hp) {
    w.ui.bar(0.395, 0.122, 0.21, 0.015, hp / 3, [0.03, 0.05, 0.08, 0.9], [1, 0.35, 0.08, 1]);
  }
  showKit(w);
  const prompt = outOfReach > 0 ? "Face the drone and move closer" :
    hp ? "J   Strike       E   Toggle lock       Q   Dodge" :
    cleared ? "DRILL CLEAR       F   Restart" : "SHIFT   Sprint     SPACE   Jump     Q   Dodge     F   Arm drone     J   Strike";
  if (outOfReach > 0) outOfReach--;
  w.ui.rect(0.205, 0.914, 0.59, 0.056, [0.012, 0.033, 0.059, 0.86]);
  w.ui.text(0.5, 0.93, prompt, 0.7,
    [1, 1, 1, 1], "center");
}

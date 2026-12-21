import type { WorldApi } from "../../sdk/kardyn";

let locked = false;
let distance = 4.6;
let flash = 0;
let trail = false;
let cleared = false;
let outOfReach = 0;

export function onInit(w: WorldApi) {
  w.input.bindAction("jump", ["Space", "GamepadSouth"]);
  w.input.bindAction("sprint", ["Shift", "GamepadLB"]);
  w.input.bindAction("dodge", ["KeyQ", "GamepadEast"]);
  w.input.bindAction("use", ["KeyF", "GamepadNorth"]);
  w.input.bindAction("attack", ["KeyJ", "MouseLeft", "GamepadWest"]);
  w.input.bindAction("lock", ["KeyE", "GamepadRB"]);
  w.orbitCamera("courier", { distance, pitch: 0.23, height: 1.12 });
}

export function onFixedUpdate(w: WorldApi, dt: number) {
  const input = w.input;
  const combat = w.combatState("courier")!;
  let hp = w.combatState("drone")!.health!;
  if (combat.hits.length) {
    const p = w.getEntity("drone")!.position;
    w.spawnParticles({
      position: [p.x, p.y, p.z], count: hp ? 24 : 52,
      color: [3, 1, 0.14, 1], size: 0.038, spread: 3.8,
      lifetime: 0.32, gravityScale: 0.45, streakSeconds: 0.035,
    });
    w.playSound("strike", 0.8, hp ? 1 : 0.65);
    input.rumble(0.45, 0.09);
    flash = 6;
    w.setEmissive("drone", 1.7, 0.4, 0.03);
    if (!hp) {
      locked = false;
      cleared = true;
      w.setEmissive("iris", 0.1, 1, 1);
    }
  }
  if (flash > 0 && --flash === 0) w.setEmissive("drone", 0, 0, 0);
  if (!hp && input.wasActionPressed("use")) {
    const target = w.interactionTarget("courier", { range: 3.2, halfAngleDeg: 75, tag: "training" });
    if (target) {
      w.setHealth(target, 3);
      hp = 3;
      cleared = false;
      outOfReach = 0;
      locked = true;
      w.setEmissive("iris", 3, 0.12, 0.02);
      w.playSound("armed", 0.8, 1);
    } else outOfReach = 50;
  }
  if (input.wasActionPressed("lock")) locked = !locked;
  distance = Math.max(4, Math.min(8, distance - input.scrollDelta().y * 0.4));
  const view = w.orbitCamera("courier", {
    lookX: input.axis("lookX") + input.axis("gamepad_rx") * 2.5 * dt,
    lookY: input.axis("lookY") - input.axis("gamepad_ry") * 2 * dt,
    distance,
    height: hp && locked ? 0.89 : 1.12,
    lockYawOffset: hp ? -1.22 : 0,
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
    jumpSpeed: 7,
  });
  if (!view || !motion) {
    w.assert(false, "The course needs a 3D camera and a kinematic courier");
    return;
  }
  const started = ready && motion.grounded && !motion.dodging && input.wasActionPressed("attack")
    && w.startMelee("courier", {
      hitbox: { range: 1.45, halfAngleDeg: 55, tag: "training" },
      damage: 1, knockback: 4, windupTicks: 8, activeTicks: 4, recoveryTicks: 15,
    });
  if (started) {
    if (w.animationState("courier") === "strike") w.setAnimation("courier", { resetTime: true });
    trail = true;
    w.setTrail("gauntlet", { width: 0.12, lifetime: 0.09, colorStart: [0.06, 1, 1, 1], colorEnd: [0.05, 0.45, 1, 0] });
    w.setEmissive("gauntlet", 0.06, 2.8, 3);
  } else if (trail && combat.phase === "recovery") {
    trail = false;
    w.setTrail("gauntlet", null);
    w.setEmissive("gauntlet", 0.02, 0.25, 0.3);
  }
  w.setAnimationParameter("courier", "attacking", started || !ready);
  w.setAnimationParameter("courier", "speed", motion.planarSpeed);
  w.setAnimationParameter("courier", "grounded", motion.grounded);
  w.setAnimationParameter("courier", "dodging", motion.dodging);
  const state = started ? "WINDUP" : !ready ? combat.phase.toUpperCase() : motion.hitWall ? "CONTACT" : (w.animationState("courier") ?? "idle").toUpperCase();
  w.ui.rect(0.035, 0.046, 0.93, 0.065, [0.012, 0.033, 0.059, 0.86]);
  w.ui.rect(0.035, 0.046, 0.005, 0.065, [1, 0.41, 0.09, 1]);
  w.ui.text(0.055, 0.062, "BEACON   /   03", 0.78, [1, 0.91, 0.72, 1]);
  w.ui.text(0.5, 0.062, state, 0.72, [1, 1, 1, 1], "center");
  w.ui.text(0.945, 0.062, view.locked ? "E   /   LOCKED" : "E   /   FREE", 0.72,
    [0.32, 1, 0.92, 1], "right");
  if (hp) {
    w.ui.bar(0.395, 0.122, 0.21, 0.015, hp / 3, [0.03, 0.05, 0.08, 0.9], [1, 0.35, 0.08, 1]);
  }
  const prompt = outOfReach > 0 ? "Face the drone and move closer" :
    hp ? "J   Strike       E   Toggle lock       Q   Dodge" :
    cleared ? "DRILL CLEAR       F   Restart" : "SHIFT   Sprint     SPACE   Jump     Q   Dodge     F   Arm drone     J   Strike";
  if (outOfReach > 0) outOfReach--;
  w.ui.rect(0.205, 0.914, 0.59, 0.056, [0.012, 0.033, 0.059, 0.86]);
  w.ui.text(0.5, 0.93, prompt, 0.7,
    [1, 1, 1, 1], "center");
}

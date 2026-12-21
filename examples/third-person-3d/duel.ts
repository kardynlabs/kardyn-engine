import type { WorldApi } from "../../sdk/kardyn";

let pilotHurt = 0;
let sentryHurt = 0;
let warning = false;

export function onInit(w: WorldApi) {
  w.input.bindAction("strike", ["KeyJ", "MouseLeft", "GamepadWest"]);
  w.input.bindAction("roll", ["KeyQ", "GamepadEast"]);
  w.assert(w.configureNavigation({
    kind: "mesh", vertices: [[-10, 0, -3], [0, 0, 9], [10, 0, -3]], triangles: [[0, 1, 2]],
  }), "Missing arena floor");
  w.assert(w.configureNpc("sentry", {
    speed: 2.6, radius: 0.35, patrol: [[3.4, 0, 0], [1.6, 0, 0]],
    sight: { tag: "pilot", range: 4, halfAngleDeg: 180 },
    memoryTicks: 36, cooldownTicks: 28,
    attack: {
      hitbox: { range: 1.00, halfAngleDeg: 45 },
      damage: 1, knockback: 4, windupTicks: 14, activeTicks: 4, recoveryTicks: 22,
    },
  }), "Missing sentry");
}

function impact(w: WorldApi, name: string, remaining: number) {
  const p = w.getEntity(name)!.position;
  w.spawnParticles({
    position: [p.x, p.y + 0.25, p.z], count: remaining ? 18 : 48,
    color: [3, 1.1, 0.2, 1], size: 0.033, spread: 3.4,
    lifetime: 0.28, gravityScale: 0.38, streakSeconds: 0.04,
  });
  w.playSound("impact", 0.9, remaining ? 1 : 0.62);
  w.input.rumble(0.42, 0.1);
}

export function onFixedUpdate(w: WorldApi) {
  const player = w.combatState("pilot")!;
  const guard = w.combatState("sentry")!;
  const npc = w.npcState("sentry");
  const hp = player.health!, enemy = guard.health!;
  const over = !hp || !enemy;
  if (!hp && enemy && npc) w.stopNpc("sentry");
  if (player.hits.length) {
    impact(w, "sentry", enemy);
    sentryHurt = 12;
  }
  if (guard.hits.length) {
    impact(w, "pilot", hp);
    pilotHurt = 12;
  }
  const tell = guard.phase === "windup";
  if (tell && !warning) w.playSound("tell", 0.8);
  warning = tell;
  w.setEmissive("sentry", tell ? 0.36 : 0, tell ? 0.052 : 0, 0);
  const ready = !over && player.phase === "idle" && pilotHurt === 0;
  const motion = w.moveThirdPerson("pilot", {
    yaw: Math.PI / 2, turnSpeed: 0,
    forward: ready ? w.input.axis("horizontal") || w.input.axis("gamepad_lx") : 0,
    dodge: ready && w.input.isActionDown("roll"), speed: 3.6,
  });
  const started = ready && !motion?.dodging && w.input.wasActionPressed("strike")
    && w.startMelee("pilot", {
      hitbox: { range: 1.08, halfAngleDeg: 50, tag: "sentry" },
      damage: 1, knockback: 3, windupTicks: 8, activeTicks: 4, recoveryTicks: 15,
    });
  w.setAnimationParameter("pilot", "moving", (motion?.planarSpeed ?? 0) > 0.1);
  w.setAnimationParameter("pilot", "attacking", started || player.phase !== "idle");
  w.setAnimationParameter("pilot", "dodge", motion?.dodging ?? false);
  w.setAnimationParameter("pilot", "hurt", pilotHurt > 0);
  w.setAnimationParameter("pilot", "down", !hp);
  w.setAnimationParameter("sentry", "moving", w.navigationStatus("sentry") === "moving");
  w.setAnimationParameter("sentry", "attacking", guard.phase !== "idle");
  w.setAnimationParameter("sentry", "hurt", sentryHurt > 0);
  w.setAnimationParameter("sentry", "down", !enemy);
  if (pilotHurt) pilotHurt--;
  if (sentryHurt) sentryHurt--;

  const left = w.getEntity("pilot")!.position.x, right = w.getEntity("sentry")!.position.x;
  const center = (left + right) / 2;
  w.setCamera([center, 1.65, 3.45 + (right - left) * 0.58], [center, 0.9, 0]);
  w.ui.rect(0.04, 0.05, 0.92, 0.1, [0.012, 0.02, 0.05, 0.9]);
  w.ui.text(0.065, 0.065, "01    /    PILOT", 0.78, [0.22, 1, 1, 1]);
  w.ui.text(0.935, 0.065, "SENTRY    /    02", 0.78, [1, 0.44, 0.31, 1], "right");
  w.ui.bar(0.065, 0.11, 0.32, 0.016, hp / 3, [0.1, 0.15, 0.22, 1], [0.03, 1, 1, 1]);
  w.ui.bar(0.615, 0.11, 0.32, 0.016, enemy / 3, [0.1, 0.15, 0.22, 1], [1, 0.21, 0.09, 1]);
  const label = over ? (!hp && !enemy ? "DRAW" : hp ? "VICTORY" : "DEFEAT") :
    tell ? "WINDUP" : npc?.mode.toUpperCase() ?? "IDLE";
  w.ui.text(0.5, 0.08, label, 0.92, tell ? [1, 0.5, 0.16, 1] : [1, 1, 1, 1], "center");
  w.ui.rect(0.21, 0.89, 0.58, 0.066, [0.012, 0.02, 0.05, 0.87]);
  w.ui.text(0.5, 0.906, over ? "F8    /    Rematch" : "A D    Move       Q    Roll       J    Strike",
    0.77, [1, 1, 1, 1], "center");
}

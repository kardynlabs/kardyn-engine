import type { WorldApi } from "../../sdk/kardyn";

const cooldown = 120;
let hint = "";
let hintTicks = 0;

export function initAbilities(w: WorldApi) {
  w.input.bindAction("ignite", ["KeyK", "GamepadL3"]);
  w.input.bindAction("overdrive", ["KeyL", "GamepadR3"]);
  w.assert(w.abilities.define("courier", "ignite", {
    cooldownTicks: cooldown,
    target: { range: 4, halfAngleDeg: 80, tag: "training" },
    effect: { id: "burn", durationTicks: 90, pulse: { intervalTicks: 30, damage: 1 } },
  }), "Invalid ignite");
  w.assert(w.abilities.define("courier", "overdrive", {
    cooldownTicks: cooldown,
    effect: { id: "boost", durationTicks: 60, modifiers: { meleeDamage: 1 } },
  }), "Invalid overdrive");
}

function cast(w: WorldApi, id: string) {
  const target = w.abilities.cast("courier", id);
  if (!target) {
    hint = w.abilities.cooldown("courier", id) ? "Recharging" : "Aim at an armed drone";
    hintTicks = 30;
    return;
  }
  hintTicks = 0;
  const p = w.getEntity(target)!.position;
  w.spawnParticles({
    position: [p.x, p.y, p.z], count: 36, lifetime: 0.4, size: 0.045,
    color: id === "ignite" ? [4, 0.52, 0.05, 1] : [0.06, 2.4, 3, 1],
    gravityScale: -0.18, spread: 2.6, streakSeconds: 0.06,
  });
}

export function updateAbilities(w: WorldApi) {
  if (w.input.wasActionPressed("ignite")) cast(w, "ignite");
  if (w.input.wasActionPressed("overdrive")) cast(w, "overdrive");
}

export function showAbilities(w: WorldApi) {
  const burn = w.abilities.status("drone", "burn");
  const boost = w.abilities.status("courier", "boost");
  if (burn && w.tick % 4 === 0) {
    const p = w.getEntity("drone")!.position;
    w.spawnParticles({
      position: [p.x, p.y + 0.26, p.z], count: 6, lifetime: 0.32, size: 0.042,
      color: [4, 0.45, 0.04, 1], gravityScale: -0.85, spread: 1.8, streakSeconds: 0.04,
    });
  }
  const ignite = w.abilities.cooldown("courier", "ignite")!;
  const drive = w.abilities.cooldown("courier", "overdrive")!;
  const ui = w.ui;
  const timer = (ticks: number) => ticks ? Math.max(0.1, ticks * w.dt).toFixed(1) + "s" : "READY";
  ui.rect(0.726, 0.13, 0.239, 0.139, [0.012, 0.033, 0.059, 0.91]);
  ui.text(0.74, 0.14, "K   IGNITE", 0.62, [1, 0.8, 0.6, 1]);
  ui.text(0.95, 0.14, timer(ignite), 0.62, [1, 0.8, 0.6, 1], "right");
  ui.bar(0.74, 0.18, 0.21, 0.009, 1 - ignite / cooldown, [0.08, 0.14, 0.19, 1], [1, 0.35, 0.08, 1]);
  ui.text(0.74, 0.205, "L   OVERDRIVE", 0.62, [0.32, 1, 0.92, 1]);
  ui.text(0.95, 0.205, timer(drive), 0.62, [0.32, 1, 0.92, 1], "right");
  ui.bar(0.74, 0.245, 0.21, 0.009, 1 - drive / cooldown, [0.08, 0.14, 0.19, 1], [0.06, 0.9, 0.82, 1]);
  if (burn || boost || hintTicks > 0) {
    ui.rect(0.37, 0.16, 0.26, 0.05, [0.012, 0.033, 0.059, 0.91]);
    const active = (burn ? "BURN   " : "") + (boost ? "+1 STRIKE" : "");
    ui.text(0.5, 0.172, hintTicks ? hint : active, 0.62, [1, 0.91, 0.72, 1], "center");
    if (hintTicks) hintTicks--;
  }
}

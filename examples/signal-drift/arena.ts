import type { WorldApi } from "../../sdk/kardyn";
import {
  best, centered, contrast, coral, gold, ice, keys, menu, mint, restoreVolume, slider, stations,
} from "./shared";

const dashCooldown = 72;
const dashDuration = 8;
const step = 0.075; // 4.5 units per second at 60 fixed ticks.
const start = { x: -4.8, y: -2.7 };

function newRun() {
  return {
    ...start, ticks: 0, cores: 0, hits: 0, score: 0, shield: 0, cooldown: 0,
    facing: 0, finishing: 0,
  };
}

let run = newRun();
let volume = 80;
let highContrast = false;

function draw(w: WorldApi, badge = ""): void {
  const { ui } = w;
  ui.text(0.05, 0.04, `CORES   ${run.cores} / ${stations.length}`, 1.1, gold);
  centered(w, 0.04, `Score: ${run.score}`, 1.1);
  ui.text(0.95, 0.04, `Hits: ${run.hits}`, 1.1, run.shield ? coral : ice, "right");
  if (badge) centered(w, 0.085, badge, 0.75, mint);
  ui.text(0.05, 0.91, "SPACE / DASH", 0.82, mint);
  ui.bar(0.05, 0.95, 0.18, 0.012, 1 - run.cooldown / dashCooldown, [0.08, 0.2, 0.3, 1], mint);
  centered(w, 0.92, w.isPaused() ? "PAUSED" : "WASD / Arrows move     P pause", 0.85);
  ui.text(0.95, 0.92, `Ticks: ${run.ticks}`, 0.85, ice, "right");
}

function placeCore(w: WorldApi): void {
  const [x, y] = stations[run.cores];
  w.setPosition("core", x, y);
  w.setPosition("core_glow", x, y);
}

function placePlayer(w: WorldApi): void {
  const { x, y, facing } = run;
  w.setPosition("player_glow", x, y);
  w.setPosition("player", x, y);
  w.setRotation("player", 0, 0, 45 + facing * 180 / Math.PI);
  w.setPosition("cockpit", x + 0.09 * Math.cos(facing), y + 0.09 * Math.sin(facing));
  const flash = run.shield > 0 && run.shield % 12 < 6;
  w.setColor("player", ...(flash ? coral : highContrast ? ice : mint));
  const scale = run.cooldown > dashCooldown - dashDuration ? 1.4 : 1;
  w.setScale("player_glow", scale, scale, 1);
}

// Each patrol is a triangle wave between the end markers on its rail.
function patrol(w: WorldApi, name: string, x: number, period: number, offset: number): void {
  const phase = ((run.ticks + offset) % period) / period;
  const y = 3.5 - 14 * Math.abs(phase - 0.5);
  w.setPosition(name, x, y);
  w.setPosition(name + "_glow", x, y);
  w.setPosition(name + "_visor", x, y);
  if (!run.shield && Math.hypot(x - run.x, y - run.y) <= 0.69) {
    run.shield = 60;
    run.hits++;
    run.score = Math.max(0, run.score - 35);
    w.playSound("alert");
  }
}

function collect(w: WorldApi): void {
  const [x, y] = stations[run.cores];
  const pulse = 1 + 0.15 * Math.sin(run.ticks * 0.14);
  w.setScale("core_glow", pulse, pulse, 1);
  if (Math.hypot(x - run.x, y - run.y) > 0.62) return;
  run.cores++;
  run.score += 100;
  w.playSound("pickup");
  w.spawnParticles({ position: [x, y, 0], count: 18, size: 0.06, color: gold,
    lifetime: 0.32, spread: 3.5, gravityScale: 0 });
  if (run.cores < stations.length) {
    placeCore(w);
    return;
  }

  run.score += Math.max(0, 600 - run.ticks) + (run.hits === 0 ? 150 : 0);
  w.state.set("last_score", run.score);
  w.state.set("last_ticks", run.ticks);
  w.state.set("last_hits", run.hits);
  const recordSaved = run.score <= best(w) || w.settings.set(keys.best, String(run.score));
  const saved = w.saveSlot("latest");
  w.state.set("save_failed", !recordSaved || !saved);
  w.setColor("core", 0, 0, 0, 0);
  w.setColor("core_glow", 0, 0, 0, 0);
  run.finishing = 19;
}

function pause(w: WorldApi): boolean {
  const toggle = w.input.wasKeyPressed("KeyP");
  if (!w.isPaused()) {
    if (!toggle) return false;
    menu(w, 254, [
      { kind: "label", text: "Run paused", size: 24 },
      { kind: "button", id: "resume", text: "Resume" },
      slider(volume),
      { kind: "button", id: "title", text: "Return to Title" },
    ]);
    return true;
  }

  const action = w.ui.menuAction();
  if (action?.kind === "change") {
    volume = action.value;
    w.setAudioBusVolume("master", volume / 100);
  }
  if (toggle || action?.id === "resume" || action?.id === "title") {
    w.settings.set(keys.volume, String(volume));
    w.ui.setMenu(null);
    if (action?.id === "title") w.assert(w.loadScene("scene.toml"), "Return to title");
  }
  return true;
}

export function onInit(w: WorldApi): void {
  run = newRun();
  volume = restoreVolume(w);
  highContrast = contrast(w);
  if (highContrast) {
    w.setColor("core", 1, 1, 0);
    for (const side of ["north", "south", "east", "west"]) w.setColor("wall_" + side, ...ice);
  }
  placeCore(w);
  placePlayer(w);
  patrol(w, "drone_a", -2.4, 224, 28);
  patrol(w, "drone_b", 2.4, 208, 188);
  draw(w);
}

export function onFixedUpdate(w: WorldApi): void {
  if (run.finishing) {
    // Separate the final pickup and clear cues before changing scenes.
    run.finishing--;
    if (run.finishing === 12) w.playSound("clear");
    if (!run.finishing) w.assert(w.loadScene("summary.toml"), "Show run summary");
    draw(w);
    return;
  }
  if (pause(w)) {
    draw(w);
    return;
  }

  run.ticks++;
  run.shield = Math.max(0, run.shield - 1);
  run.cooldown = Math.max(0, run.cooldown - 1);
  const dx = w.input.axis("horizontal");
  const dy = w.input.axis("vertical");
  const length = Math.max(1, Math.hypot(dx, dy));
  const dash = w.input.wasKeyPressed("Space");
  const session = w.network.snapshot();
  if (session.online) {
    w.network.submitInput({ buttons: dash ? 1 : 0, axes: [dx / length, dy / length] });
  }
  if (dx || dy) run.facing = Math.atan2(dy, dx);
  if (dash && !run.cooldown && (dx || dy)) {
    run.cooldown = dashCooldown;
    w.playSound("dash");
  }
  const speed = step * (run.cooldown > dashCooldown - dashDuration ? 3 : 1);
  run.x = Math.max(-6.44, Math.min(6.44, run.x + speed * dx / length));
  run.y = Math.max(-3.64, Math.min(3.64, run.y + speed * dy / length));
  patrol(w, "drone_a", -2.4, 224, 28);
  patrol(w, "drone_b", 2.4, 208, 188);
  placePlayer(w);
  collect(w);
  draw(w, session.online ? `ONLINE P${session.localPlayerId ?? "?"}` : "");
}

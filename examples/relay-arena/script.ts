import type { NetworkSnapshot, WorldApi } from "../../sdk/kardyn";

type Color = [number, number, number, number];

interface Rover {
  x: number;
  y: number;
  facing: number;
  score: number;
  captures: number;
  dashCooldown: number;
  dashActive: number;
  dashDirX: number;
  dashDirY: number;
}

interface Beacon {
  pointIndex: number;
  x: number;
  y: number;
}

interface SlotControl {
  ax: number;
  ay: number;
  dash: boolean;
}

const ARENA_X = 6.5;
const ARENA_Y = 3.6;
const BASE_STEP = 0.08;
const DASH_MULTIPLIER = 2.6;
const DASH_DURATION = 8;
const DASH_COOLDOWN = 48;
const CAPTURE_RADIUS = 0.62;
const ROUND_TICKS = 240;

const BUTTON_DASH = 1;
const BUTTON_REMATCH = 2;

const ICE: Color = [0.92, 0.97, 1, 1];
const MUTED: Color = [0.62, 0.76, 0.88, 1];
const GOLD: Color = [1, 0.84, 0.22, 1];
const BAR_BG: Color = [0.08, 0.18, 0.28, 1];
const PANEL_BG: Color = [0.03, 0.07, 0.14, 0.92];
const PANEL_BORDER: Color = [0.18, 0.72, 0.88, 1];

const ROVER_COLORS: Color[] = [
  [0.16, 0.96, 0.92, 1], // P0 cyan
  [1.0, 0.72, 0.18, 1],  // P1 amber
  [0.96, 0.28, 0.78, 1], // P2 magenta
  [0.48, 0.98, 0.28, 1], // P3 lime
];

const ROVER_SPAWNS: [number, number, number][] = [
  [-4.4, 2.2, 0],
  [4.4, 2.2, Math.PI],
  [-4.4, -2.2, 0],
  [4.4, -2.2, Math.PI],
];

const BEACON_POINTS: [number, number][] = [
  [0.0, 0.0],
  [-2.6, 2.2],
  [2.6, -2.2],
  [2.6, 2.2],
  [-2.6, -2.2],
  [0.0, 2.7],
  [0.0, -2.7],
  [-5.2, 0.0],
  [5.2, 0.0],
  [-3.6, 1.1],
  [3.6, -1.1],
  [-1.6, -1.4],
];

const INITIAL_BEACON_INDICES = [1, 2, 0];

let rovers: Rover[] = [];
let beacons: Beacon[] = [];
let beaconCursor = 3;
let matchTick = 0;
let roundComplete = false;
let onlineActive = false;
let lastServerTick = -1;

function clamp(v: number, lo: number, hi: number): number {
  return Math.max(lo, Math.min(hi, v));
}

function resetMatch(): void {
  rovers = ROVER_SPAWNS.map(([x, y, facing]) => ({
    x,
    y,
    facing,
    score: 0,
    captures: 0,
    dashCooldown: 0,
    dashActive: 0,
    dashDirX: Math.cos(facing),
    dashDirY: Math.sin(facing),
  }));
  beacons = INITIAL_BEACON_INDICES.map((pointIndex) => {
    const [x, y] = BEACON_POINTS[pointIndex];
    return { pointIndex, x, y };
  });
  beaconCursor = 3;
  matchTick = 0;
  roundComplete = false;
}

function readLocalAxes(w: WorldApi): [number, number] {
  const rawX = w.input.axis("horizontal");
  const rawY = w.input.axis("vertical");
  const len = Math.hypot(rawX, rawY);
  if (len > 1) {
    return [rawX / len, rawY / len];
  }
  return [clamp(rawX, -1, 1), clamp(rawY, -1, 1)];
}

function computeBotInput(slot: number): SlotControl {
  const rover = rovers[slot];
  // Assign a deterministic preferred beacon per slot with nearest-beacon fallback.
  let bestBeacon = beacons[(slot + Math.floor(matchTick / 80)) % beacons.length];
  let bestScore = Infinity;
  for (let i = 0; i < beacons.length; i++) {
    const b = beacons[i];
    const dist = Math.hypot(b.x - rover.x, b.y - rover.y);
    const slotBias = i === slot % beacons.length ? -0.65 : 0;
    const metric = dist + slotBias;
    if (metric < bestScore) {
      bestScore = metric;
      bestBeacon = b;
    }
  }
  const dx = bestBeacon.x - rover.x;
  const dy = bestBeacon.y - rover.y;
  const dist = Math.hypot(dx, dy);
  const ax = dist > 0.05 ? dx / dist : 0;
  const ay = dist > 0.05 ? dy / dist : 0;
  const dash =
    dist > 2.1 &&
    rover.dashCooldown === 0 &&
    (matchTick + slot * 19) % 56 === 0;
  return { ax, ay, dash };
}

function respawnBeacon(beaconIndex: number, capturerX: number, capturerY: number): void {
  const total = BEACON_POINTS.length;
  for (let tries = 0; tries < total; tries++) {
    const candidate = (beaconCursor + tries) % total;
    const occupied = beacons.some(
      (b, idx) => idx !== beaconIndex && b.pointIndex === candidate,
    );
    if (occupied) continue;
    const [cx, cy] = BEACON_POINTS[candidate];
    if (Math.hypot(cx - capturerX, cy - capturerY) < 1.35) continue;
    beacons[beaconIndex] = { pointIndex: candidate, x: cx, y: cy };
    beaconCursor = (candidate + 1) % total;
    return;
  }
  const fallback = beaconCursor % total;
  const [fx, fy] = BEACON_POINTS[fallback];
  beacons[beaconIndex] = { pointIndex: fallback, x: fx, y: fy };
  beaconCursor = (fallback + 1) % total;
}

function stepArena(w: WorldApi, controls: SlotControl[]): void {
  if (roundComplete) return;

  matchTick++;

  for (let i = 0; i < rovers.length; i++) {
    const r = rovers[i];
    const ctrl = controls[i];
    const len = Math.hypot(ctrl.ax, ctrl.ay);
    const nx = len > 1 ? ctrl.ax / len : ctrl.ax;
    const ny = len > 1 ? ctrl.ay / len : ctrl.ay;

    if (r.dashCooldown > 0) r.dashCooldown--;
    if (r.dashActive > 0) r.dashActive--;

    if (Math.abs(nx) > 0.01 || Math.abs(ny) > 0.01) {
      r.facing = Math.atan2(ny, nx);
    }

    if (ctrl.dash && r.dashCooldown === 0) {
      r.dashCooldown = DASH_COOLDOWN;
      r.dashActive = DASH_DURATION;
      if (len > 0.05) {
        r.dashDirX = nx / Math.max(len, 1e-6);
        r.dashDirY = ny / Math.max(len, 1e-6);
      } else {
        r.dashDirX = Math.cos(r.facing);
        r.dashDirY = Math.sin(r.facing);
      }
      w.playSound("dash", 0.85, 0.96 + i * 0.05);
    }

    let moveX = nx * BASE_STEP;
    let moveY = ny * BASE_STEP;
    if (r.dashActive > 0) {
      moveX = r.dashDirX * BASE_STEP * DASH_MULTIPLIER;
      moveY = r.dashDirY * BASE_STEP * DASH_MULTIPLIER;
    }

    r.x = clamp(r.x + moveX, -ARENA_X, ARENA_X);
    r.y = clamp(r.y + moveY, -ARENA_Y, ARENA_Y);
  }

  // Deterministic beacon capture resolution (nearest rover; lowest slot breaks ties).
  for (let bIdx = 0; bIdx < beacons.length; bIdx++) {
    const b = beacons[bIdx];
    let winner = -1;
    let bestDist = CAPTURE_RADIUS;
    for (let i = 0; i < rovers.length; i++) {
      const d = Math.hypot(rovers[i].x - b.x, rovers[i].y - b.y);
      if (d <= bestDist) {
        bestDist = d;
        winner = i;
      }
    }
    if (winner >= 0) {
      const capX = b.x;
      const capY = b.y;
      rovers[winner].score += 100;
      rovers[winner].captures += 1;
      w.playSound("capture", 1.0, 0.95 + bIdx * 0.08);
      w.spawnParticles({
        position: [capX, capY, 0],
        count: 14,
        size: 0.06,
        color: ROVER_COLORS[winner],
        lifetime: 0.28,
        spread: 3.0,
        gravityScale: 0,
      });
      respawnBeacon(bIdx, rovers[winner].x, rovers[winner].y);
    }
  }

  if (matchTick >= ROUND_TICKS) {
    roundComplete = true;
    w.playSound("round_end");
  }
}

function syncEntities(w: WorldApi): void {
  const pulse = 1 + 0.14 * Math.sin(matchTick * 0.16);
  const spinDeg = (45 + matchTick * 1.5) % 360;
  for (let bIdx = 0; bIdx < beacons.length; bIdx++) {
    const b = beacons[bIdx];
    w.setPosition(`beacon_${bIdx}`, b.x, b.y, 0);
    w.setRotation(`beacon_${bIdx}`, 0, 0, spinDeg);
    w.setPosition(`beacon_${bIdx}_glow`, b.x, b.y, 0);
    w.setScale(`beacon_${bIdx}_glow`, pulse, pulse, 1);
  }
  for (let i = 0; i < rovers.length; i++) {
    const r = rovers[i];
    const deg = (r.facing * 180) / Math.PI;
    const glowScale = r.dashActive > 0 ? 1.45 : 1.0;
    w.setPosition(`rover_${i}`, r.x, r.y, 0);
    w.setRotation(`rover_${i}`, 0, 0, deg);
    w.setPosition(`rover_${i}_glow`, r.x, r.y, 0);
    w.setScale(`rover_${i}_glow`, glowScale, glowScale, 1);
    w.setPosition(
      `rover_${i}_core`,
      r.x + 0.11 * Math.cos(r.facing),
      r.y + 0.11 * Math.sin(r.facing),
      0,
    );
  }
}

function findLeader(): { slot: number; score: number; total: number } {
  let slot = 0;
  let score = rovers[0].score;
  let total = 0;
  for (let i = 0; i < rovers.length; i++) {
    total += rovers[i].score;
    if (rovers[i].score > score) {
      score = rovers[i].score;
      slot = i;
    }
  }
  return { slot, score, total };
}

function syncState(w: WorldApi, session: NetworkSnapshot): void {
  const { slot, total } = findLeader();
  w.state.set("mode", session.online ? "online" : "offline");
  w.state.set("match_tick", matchTick);
  w.state.set(
    "scores",
    rovers.map((r) => r.score),
  );
  w.state.set("total_score", total);
  w.state.set("leader", slot);
  w.state.set("complete", roundComplete);
}

function drawHud(w: WorldApi, session: NetworkSnapshot): void {
  const { ui } = w;
  const connected = session.online ? session.players.length : 0;
  const localSlot = session.online ? (session.localPlayerId ?? 0) : 0;
  const modeLabel = session.online
    ? `ONLINE ${connected}P`
    : "OFFLINE 1P + 3 BOTS";
  const { slot: leaderSlot, score: leaderScore, total } = findLeader();

  ui.text(0.04, 0.035, modeLabel, 0.95, session.online ? ROVER_COLORS[0] : GOLD);
  ui.text(0.5, 0.035, `YOU: P${localSlot}`, 0.95, ICE, "center");
  ui.text(0.96, 0.035, `TICK ${matchTick} / ${ROUND_TICKS}`, 0.95, ICE, "right");

  const slotXs = [0.14, 0.38, 0.62, 0.86];
  for (let i = 0; i < rovers.length; i++) {
    ui.text(slotXs[i], 0.09, `P${i}: ${rovers[i].score}`, 0.95, ROVER_COLORS[i], "center");
  }

  const localRover = rovers[clamp(localSlot, 0, rovers.length - 1)];
  ui.text(0.04, 0.90, "SPACE DASH", 0.78, ROVER_COLORS[clamp(localSlot, 0, 3)]);
  ui.bar(
    0.04,
    0.942,
    0.16,
    0.012,
    1 - localRover.dashCooldown / DASH_COOLDOWN,
    BAR_BG,
    ROVER_COLORS[clamp(localSlot, 0, 3)],
  );

  const footer =
    session.online && connected === 0
      ? "WAITING FOR PLAYERS..."
      : "WASD / ARROWS MOVE   SPACE DASH   R REMATCH";
  ui.text(0.5, 0.915, footer, 0.78, MUTED, "center");
  ui.text(0.96, 0.915, `TOTAL: ${total}`, 0.85, GOLD, "right");

  if (roundComplete) {
    ui.panel(0.27, 0.33, 0.46, 0.32, PANEL_BG, PANEL_BORDER, 2);
    ui.text(0.5, 0.385, "ARENA COMPLETE", 1.35, GOLD, "center");
    ui.text(
      0.5,
      0.465,
      `LEADER: P${leaderSlot} (${leaderScore})`,
      1.05,
      ROVER_COLORS[leaderSlot],
      "center",
    );
    ui.text(0.5, 0.53, `TOTAL SCORE: ${total}`, 0.95, ICE, "center");
    ui.text(0.5, 0.59, "PRESS R FOR REMATCH", 0.8, MUTED, "center");
  }
}

export function onInit(w: WorldApi): void {
  onlineActive = false;
  lastServerTick = -1;
  resetMatch();
  syncEntities(w);
  const session = w.network.snapshot();
  syncState(w, session);
  drawHud(w, session);
}

export function onFixedUpdate(w: WorldApi): void {
  const session = w.network.snapshot();
  const [ax, ay] = readLocalAxes(w);
  const dashPressed = w.input.wasKeyPressed("Space") || w.input.isKeyDown("Space");
  const rematchPressed = w.input.wasKeyPressed("KeyR") || w.input.isKeyDown("KeyR");
  const localButtons =
    (dashPressed ? BUTTON_DASH : 0) | (rematchPressed ? BUTTON_REMATCH : 0);

  if (session.online) {
    w.network.submitInput({ buttons: localButtons, axes: [ax, ay] });

    if (session.players.length > 0) {
      if (!onlineActive || session.tick < lastServerTick) {
        resetMatch();
        onlineActive = true;
        lastServerTick = -1;
      }

      if (session.tick > lastServerTick) {
        const steps =
          lastServerTick < 0 ? 1 : Math.min(4, session.tick - lastServerTick);
        lastServerTick = session.tick;

        const connectedMap = new Map<number, { buttons: number; axes: [number, number] }>();
        let anyRematch = false;
        for (const entry of session.players) {
          connectedMap.set(entry.playerId, entry.input);
          if ((entry.input.buttons & BUTTON_REMATCH) !== 0) {
            anyRematch = true;
          }
        }

        if (roundComplete && anyRematch) {
          resetMatch();
        } else {
          for (let s = 0; s < steps; s++) {
            const controls: SlotControl[] = [];
            for (let slot = 0; slot < rovers.length; slot++) {
              const netInput = connectedMap.get(slot);
              if (netInput) {
                controls.push({
                  ax: clamp(netInput.axes[0], -1, 1),
                  ay: clamp(netInput.axes[1], -1, 1),
                  dash: (netInput.buttons & BUTTON_DASH) !== 0,
                });
              } else {
                controls.push(computeBotInput(slot));
              }
            }
            stepArena(w, controls);
          }
        }
      }
    }
  } else {
    if (onlineActive) {
      resetMatch();
      onlineActive = false;
      lastServerTick = -1;
    }

    if (roundComplete && rematchPressed) {
      resetMatch();
    } else if (!roundComplete) {
      const controls: SlotControl[] = [
        { ax, ay, dash: dashPressed },
        computeBotInput(1),
        computeBotInput(2),
        computeBotInput(3),
      ];
      stepArena(w, controls);
    }
  }

  syncEntities(w);
  syncState(w, session);
  drawHud(w, session);
}

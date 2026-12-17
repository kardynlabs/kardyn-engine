import type { CollisionEvent, WorldApi } from "../../sdk/kardyn";

type GamePhase = "title" | "playing" | "gameover";

interface PipeSlot {
  index: number;
  x: number;
  gapY: number;
  scored: boolean;
}

interface SceneryItem {
  name: string;
  x: number;
  y: number;
  z: number;
}

const BIRD_X = -3.0;
const PIPE_COUNT = 5;
const PIPE_SPACING = 6.2;
const PIPE_SPEED = 4.6;
const GAP_HALF = 1.48;
const PIPE_HALF_H = 3.9;
const FLAP_VEL = 7.45;
const GROUND_TOP_Y = -3.55;

// Curated opening wave heights for exciting, readable 3D flight rhythm, then seeded random.
const OPENING_GAPS: number[] = [0.55, 1.70, -0.25, 1.45, -0.35, 1.25, 0.25];

let phase: GamePhase = "title";
let score = 0;
let best = 0;
let flapAnimTicks = 0;
let scorePopTicks = 0;
let coinFlashTicks = 0;
let gameOverTicks = 0;
let pipesSpawned = 0;
let birdPitchDeg = 0;
let birdBankDeg = 0;
let wingAngleDeg = 0;
let camYOffset = 0;

let groundX = [-12.0, 0.0, 12.0, 24.0];
let hills: SceneryItem[] = [
  { name: "hill_0", x: -14.0, y: -4.1, z: -9.8 },
  { name: "hill_1", x: -4.0, y: -4.3, z: -11.4 },
  { name: "hill_2", x: 6.5, y: -4.0, z: -9.4 },
  { name: "hill_3", x: 16.5, y: -4.2, z: -12.0 },
  { name: "hill_4", x: 26.5, y: -4.1, z: -10.2 },
  { name: "hill_5", x: 36.5, y: -4.3, z: -11.6 },
];
let towers: SceneryItem[] = [
  { name: "tower_0", x: -18.0, y: -5.8, z: -19.0 },
  { name: "tower_1", x: -10.0, y: -5.8, z: -21.5 },
  { name: "tower_2", x: -2.0, y: -5.8, z: -18.5 },
  { name: "tower_3", x: 6.5, y: -5.8, z: -22.5 },
  { name: "tower_4", x: 15.0, y: -5.8, z: -19.5 },
  { name: "tower_5", x: 23.5, y: -5.8, z: -21.0 },
  { name: "tower_6", x: 32.0, y: -5.8, z: -18.8 },
];
let clouds: SceneryItem[] = [
  { name: "cloud_0", x: -13.0, y: 4.4, z: -10.5 },
  { name: "cloud_1", x: -3.0, y: 5.4, z: -14.5 },
  { name: "cloud_2", x: 7.5, y: 4.1, z: -9.2 },
  { name: "cloud_3", x: 17.0, y: 5.8, z: -15.5 },
  { name: "cloud_4", x: 26.0, y: 4.7, z: -11.5 },
  { name: "cloud_5", x: 35.5, y: 5.2, z: -13.5 },
];
let pipes: PipeSlot[] = [];

function nextGapY(world: WorldApi): number {
  const idx = pipesSpawned;
  pipesSpawned += 1;
  if (idx < OPENING_GAPS.length) {
    return OPENING_GAPS[idx];
  }
  return -0.55 + world.rand() * 2.45;
}

function syncPipeEntities(world: WorldApi, slot: PipeSlot): void {
  const topCenterY = slot.gapY + GAP_HALF + PIPE_HALF_H;
  const botCenterY = slot.gapY - GAP_HALF - PIPE_HALF_H;

  world.setPosition(`pipe_${slot.index}_top`, slot.x, topCenterY, 0.0);
  world.setPosition(`pipe_${slot.index}_bot`, slot.x, botCenterY, 0.0);

  if (!slot.scored) {
    const bobY = slot.gapY + Math.sin(world.elapsedSecs * 4.8 + slot.index * 1.4) * 0.16;
    const spinDeg = (world.elapsedSecs * 185.0 + slot.index * 64.0) % 360.0;
    world.setPosition(`coin_${slot.index}`, slot.x, bobY, 0.0);
    world.setRotation(`coin_${slot.index}`, 0.0, spinDeg, 0.0);
  } else {
    world.setPosition(`coin_${slot.index}`, slot.x, -50.0, 0.0);
  }
}

function resetPipes(world: WorldApi): void {
  pipesSpawned = 0;
  pipes = [];
  for (let i = 0; i < PIPE_COUNT; i++) {
    const slot: PipeSlot = {
      index: i,
      x: 7.8 + i * PIPE_SPACING,
      gapY: nextGapY(world),
      scored: false,
    };
    pipes.push(slot);
    syncPipeEntities(world, slot);
  }
}

function positionTitlePipes(world: WorldApi): void {
  // Show upcoming pipes down the 3D runway during title screen for instant 3D perspective depth.
  const previewGaps = [0.55, 1.50, -0.05, 1.35, 0.45];
  for (let i = 0; i < PIPE_COUNT; i++) {
    const x = 7.9 + i * PIPE_SPACING;
    const g = previewGaps[i];
    world.setPosition(`pipe_${i}_top`, x, g + GAP_HALF + PIPE_HALF_H, 0.0);
    world.setPosition(`pipe_${i}_bot`, x, g - GAP_HALF - PIPE_HALF_H, 0.0);
    const bobY = g + Math.sin(world.elapsedSecs * 4.5 + i * 1.3) * 0.15;
    const spinDeg = (world.elapsedSecs * 170.0 + i * 55.0) % 360.0;
    world.setPosition(`coin_${i}`, x, bobY, 0.0);
    world.setRotation(`coin_${i}`, 0.0, spinDeg, 0.0);
  }
}

function syncBirdRig(
  world: WorldApi,
  x: number,
  y: number,
  pitchDeg: number,
  bankDeg: number,
  wingDeg: number,
): void {
  world.setPosition("bird_rig", x, y, 0.0);
  world.setRotation("bird_rig", bankDeg, 0.0, pitchDeg);
  world.setRotation("bird_wing_l", wingDeg, 0.0, 0.0);
  world.setRotation("bird_wing_r", -wingDeg, 0.0, 0.0);
  world.setLight("bird_rim", {
    position: [x - 0.3, y - 0.6, 2.4],
    color: [1.0, 0.93, 0.76],
    intensity: 3.2,
    range: 5.5,
  });
}

function updateDynamicCamera(world: WorldApi, birdY: number): void {
  const targetOffset = Math.max(-0.45, Math.min(0.65, birdY * 0.14));
  camYOffset += (targetOffset - camYOffset) * 0.08;
  world.setCamera(
    [-4.6, 1.65 + camYOffset, 12.2],
    [1.2, 0.25 + camYOffset * 0.65, -0.4],
  );
}

function updateCoinLight(world: WorldApi): void {
  if (coinFlashTicks > 0) {
    coinFlashTicks -= 1;
  }
  let targetX = 8.0;
  let targetY = 0.6;
  let bestDist = 999.0;
  for (const slot of pipes) {
    if (!slot.scored && slot.x >= BIRD_X - 0.5) {
      const d = slot.x - BIRD_X;
      if (d < bestDist) {
        bestDist = d;
        targetX = slot.x;
        targetY = slot.gapY;
      }
    }
  }
  const intensity = coinFlashTicks > 0 ? 15.0 : 6.5;
  world.setLight("coin_glow", {
    position: [targetX, targetY, 0.95],
    color: [1.0, 0.86, 0.28],
    intensity,
    range: 7.2,
  });
}

function flapBird(world: WorldApi): void {
  world.setVelocity("bird", 0.0, FLAP_VEL, 0.0);
  flapAnimTicks = 15;
  world.playSound("flap", 0.85, 0.96 + world.rand() * 0.12);

  const b = world.getEntity("bird");
  if (b !== null) {
    world.spawnParticles({
      position: [b.position.x - 0.35, b.position.y - 0.10, 0.0],
      velocity: [-2.6, -1.2, 0.0],
      spread: 1.5,
      count: 7,
      color: [1.0, 0.96, 0.80, 0.94],
      size: 0.14,
      lifetime: 0.36,
      gravityScale: 0.25,
    });
  }
}

function scrollEnvironment(world: WorldApi, dt: number, speedScale: number): void {
  const gNames = ["ground_0", "ground_1", "ground_2", "ground_3"];
  for (let i = 0; i < 4; i++) {
    groundX[i] -= PIPE_SPEED * speedScale * dt;
    if (groundX[i] <= -20.0) {
      groundX[i] += 48.0;
    }
    world.setPosition(gNames[i], groundX[i], GROUND_TOP_Y, 0.0);
  }

  const scrollLayer = (items: SceneryItem[], speed: number, minX: number, wrapSpan: number) => {
    for (const item of items) {
      item.x -= speed * speedScale * dt;
      if (item.x < minX) {
        item.x += wrapSpan;
      }
      world.setPosition(item.name, item.x, item.y, item.z);
    }
  };

  scrollLayer(hills, PIPE_SPEED * 0.42, -20.0, 62.0);
  scrollLayer(towers, PIPE_SPEED * 0.20, -24.0, 60.0);
  scrollLayer(clouds, PIPE_SPEED * 0.14, -20.0, 60.0);
}

function triggerGameOver(world: WorldApi): void {
  if (phase !== "playing") {
    return;
  }
  phase = "gameover";
  gameOverTicks = 0;
  if (score > best) {
    best = score;
    world.state.set("best_score", best);
  }
  world.shakeCamera(0.45, 0.42);
  world.playSound("hit", 1.0, 1.0);
  world.setAudioBusVolume("music", 0.28);

  const b = world.getEntity("bird");
  if (b !== null) {
    world.setVelocity("bird", 0.0, Math.min(b.linearVelocity.y, 1.6), 0.0);
    world.spawnParticles({
      position: [b.position.x, b.position.y, 0.0],
      velocity: [-0.9, 2.4, 0.5],
      spread: 4.8,
      count: 28,
      color: [1.0, 0.84, 0.24, 1.0],
      size: 0.19,
      lifetime: 0.72,
      gravityScale: 0.55,
    });
  }
  world.log(`game_over score=${score} best=${best} tick=${world.tick}`);
}

function medalLabel(s: number): string {
  if (s >= 6) return "GOLD MEDAL";
  if (s >= 4) return "SILVER MEDAL";
  if (s >= 2) return "BRONZE MEDAL";
  return "ROOKIE FLYER";
}

function drawHud(world: WorldApi): void {
  if (phase === "title") {
    world.ui.panel(
      0.21,
      0.065,
      0.58,
      0.195,
      [0.04, 0.09, 0.17, 0.88],
      [1.0, 0.82, 0.26, 0.98],
      3.0,
    );
    world.ui.text(0.50, 0.094, "FLAPPY KARDYN 3D", 2.15, [1.0, 0.89, 0.34, 1.0], "center");
    world.ui.text(
      0.50,
      0.196,
      "BUILT WITH KARDYN ENGINE  |  RAPIER3D + WGPU PBR + CSM SHADOWS",
      0.68,
      [0.86, 0.95, 1.0, 0.96],
      "center",
    );

    const pulse = 0.76 + 0.24 * Math.sin(world.elapsedSecs * 5.2);
    world.ui.panel(
      0.32,
      0.74,
      0.36,
      0.088,
      [0.04, 0.09, 0.17, 0.86],
      [0.32, 0.90, 0.62, pulse],
      2.5,
    );
    world.ui.text(0.50, 0.764, "PRESS SPACE TO FLY", 1.10, [0.96, 1.0, 0.98, pulse], "center");
    return;
  }

  if (phase === "playing") {
    const popFactor = scorePopTicks > 0 ? 1.0 + (scorePopTicks / 12.0) * 0.18 : 1.0;
    const digitScale = 1.92 * popFactor;
    const digitY = 0.044 - (popFactor - 1.0) * 0.032;
    world.ui.panel(
      0.435,
      0.026,
      0.13,
      0.125,
      [0.05, 0.10, 0.18, 0.86],
      [1.0, 0.84, 0.30, 0.96],
      2.5,
    );
    world.ui.text(
      0.50,
      digitY,
      `${score}`,
      digitScale,
      [1.0, 0.96, 0.84, 1.0],
      "center",
    );

    world.ui.panel(
      0.02,
      0.028,
      0.21,
      0.056,
      [0.05, 0.09, 0.15, 0.76],
      [0.45, 0.84, 1.0, 0.78],
      1.5,
    );
    world.ui.text(0.125, 0.041, "KARDYN 3D ENGINE", 0.74, [0.92, 0.97, 1.0, 0.96], "center");
    return;
  }

  // Game Over scoreboard card
  world.ui.panel(
    0.29,
    0.20,
    0.42,
    0.46,
    [0.05, 0.09, 0.16, 0.94],
    [1.0, 0.82, 0.28, 0.98],
    3.0,
  );
  world.ui.text(0.50, 0.235, "GAME OVER", 2.02, [1.0, 0.44, 0.34, 1.0], "center");
  world.ui.text(0.50, 0.335, medalLabel(score), 1.05, [1.0, 0.86, 0.34, 1.0], "center");

  world.ui.panel(
    0.34,
    0.405,
    0.32,
    0.135,
    [0.09, 0.15, 0.25, 0.95],
    [0.36, 0.76, 1.0, 0.82],
    2.0,
  );
  world.ui.text(0.42, 0.424, "SCORE", 0.74, [0.76, 0.88, 1.0, 0.92], "center");
  world.ui.text(0.42, 0.464, `${score}`, 1.62, [1.0, 1.0, 1.0, 1.0], "center");
  world.ui.text(0.58, 0.424, "BEST", 0.74, [0.76, 0.88, 1.0, 0.92], "center");
  world.ui.text(0.58, 0.464, `${best}`, 1.62, [1.0, 0.90, 0.38, 1.0], "center");

  world.ui.text(
    0.50,
    0.588,
    "PRESS SPACE OR R TO PLAY AGAIN",
    0.86,
    [0.88, 0.96, 1.0, 0.96],
    "center",
  );
}

export function onInit(world: WorldApi): void {
  const savedBest = world.state.get<number>("best_score");
  best = savedBest !== null ? savedBest : 0;
  phase = "title";
  score = 0;
  flapAnimTicks = 0;
  scorePopTicks = 0;
  coinFlashTicks = 0;
  gameOverTicks = 0;
  birdPitchDeg = 0;
  birdBankDeg = 0;
  wingAngleDeg = 0;
  camYOffset = 0;
  positionTitlePipes(world);
  world.setPosition("bird", BIRD_X, 0.75, 0.0);
  world.setVelocity("bird", 0.0, 0.0, 0.0);
  syncBirdRig(world, BIRD_X, 0.75, 0.0, 6.0, 0.0);
  world.setAudioBusVolume("master", 1.0);
  world.setAudioBusVolume("sfx", 1.0);
  world.setAudioBusVolume("music", 0.9);
  world.playMusic("music", 0.55, true, 1.0);
}

export function onFixedUpdate(world: WorldApi, dt: number): void {
  const flapPressed =
    world.input.wasKeyPressed("Space") ||
    world.input.wasKeyPressed("ArrowUp") ||
    world.input.wasKeyPressed("KeyW") ||
    world.input.wasMousePressed("left");
  const restartPressed = world.input.wasKeyPressed("KeyR");

  if (phase === "title") {
    scrollEnvironment(world, dt, 0.72);
    positionTitlePipes(world);
    const hoverY = 0.75 + Math.sin(world.elapsedSecs * 4.6) * 0.28;
    const hoverPitch = Math.cos(world.elapsedSecs * 4.6) * 10.0;
    const hoverBank = 6.0 + Math.sin(world.elapsedSecs * 2.3) * 5.0;
    const hoverWing = Math.sin(world.elapsedSecs * 16.0) * 34.0;
    world.setPosition("bird", BIRD_X, hoverY, 0.0);
    world.setVelocity("bird", 0.0, 0.0, 0.0);
    syncBirdRig(world, BIRD_X, hoverY, hoverPitch, hoverBank, hoverWing);
    updateDynamicCamera(world, hoverY);

    if (flapPressed) {
      phase = "playing";
      score = 0;
      resetPipes(world);
      world.setAudioBusVolume("music", 1.0);
      flapBird(world);
      world.log(`flight_started tick=${world.tick}`);
    }
    drawHud(world);
    return;
  }

  if (phase === "playing") {
    scrollEnvironment(world, dt, 1.0);

    if (flapPressed) {
      flapBird(world);
    }

    // Move pipes left and recycle smoothly off the left edge.
    let maxPipeX = -999.0;
    for (const slot of pipes) {
      if (slot.x > maxPipeX) {
        maxPipeX = slot.x;
      }
    }
    for (const slot of pipes) {
      slot.x -= PIPE_SPEED * dt;
      if (!slot.scored && slot.x < BIRD_X + 0.42) {
        slot.scored = true;
        score += 1;
        if (score > best) {
          best = score;
        }
        scorePopTicks = 12;
        coinFlashTicks = 8;
        world.playSoundAt("score", [slot.x, slot.gapY, 0.0], 0.98, 1.0, 18.0);
        world.spawnParticles({
          position: [slot.x, slot.gapY, 0.2],
          velocity: [0.5, 2.2, 0.3],
          spread: 4.5,
          count: 30,
          color: [1.0, 0.88, 0.16, 1.0],
          size: 0.24,
          lifetime: 0.65,
          gravityScale: 0.16,
        });
        world.log(`scored=${score} tick=${world.tick}`);
      }
      if (slot.x < -14.0) {
        maxPipeX += PIPE_SPACING;
        slot.x = maxPipeX;
        slot.gapY = nextGapY(world);
        slot.scored = false;
      }
      syncPipeEntities(world, slot);
    }

    updateCoinLight(world);

    const b = world.getEntity("bird");
    if (b !== null) {
      // Lock X and Z to the flight lane while Rapier3D drives Y gravity and 3D collisions.
      const clampedY = Math.min(b.position.y, 4.75);
      if (Math.abs(b.position.x - BIRD_X) > 0.001 || Math.abs(b.position.z) > 0.001 || b.position.y > 4.75) {
        world.setPosition("bird", BIRD_X, clampedY, 0.0);
      }
      const vy = b.linearVelocity.y;
      const targetPitch = Math.max(-64.0, Math.min(28.0, vy * 4.8));
      const targetBank = Math.max(-10.0, Math.min(14.0, vy * 1.4));
      birdPitchDeg += (targetPitch - birdPitchDeg) * 0.24;
      birdBankDeg += (targetBank - birdBankDeg) * 0.16;

      let targetWing = Math.sin(world.elapsedSecs * 15.0) * 18.0;
      if (flapAnimTicks > 0) {
        flapAnimTicks -= 1;
        const t = flapAnimTicks / 15.0;
        targetWing = Math.sin(t * Math.PI * 2.0) * 52.0;
      } else if (vy < -3.5) {
        targetWing = -16.0;
      }
      wingAngleDeg += (targetWing - wingAngleDeg) * 0.42;

      syncBirdRig(world, BIRD_X, clampedY, birdPitchDeg, birdBankDeg, wingAngleDeg);
      updateDynamicCamera(world, clampedY);
    }

    if (scorePopTicks > 0) {
      scorePopTicks -= 1;
    }

    drawHud(world);
    return;
  }

  // Game Over phase: bird tumbles down onto the 3D grass track; allow restart after brief lockout.
  gameOverTicks += 1;
  const b = world.getEntity("bird");
  if (b !== null) {
    const restFloor = GROUND_TOP_Y + 0.44;
    const restingY = Math.max(b.position.y, restFloor);
    if (b.position.y <= restFloor + 0.02) {
      world.setPosition("bird", BIRD_X, restFloor, 0.0);
      world.setVelocity("bird", 0.0, 0.0, 0.0);
    } else {
      world.setPosition("bird", BIRD_X, restingY, 0.0);
    }
    birdPitchDeg += (-78.0 - birdPitchDeg) * 0.16;
    birdBankDeg += (24.0 - birdBankDeg) * 0.12;
    wingAngleDeg += (-22.0 - wingAngleDeg) * 0.2;
    syncBirdRig(world, BIRD_X, restingY, birdPitchDeg, birdBankDeg, wingAngleDeg);
    updateDynamicCamera(world, restingY);
  }

  if (gameOverTicks > 28 && (flapPressed || restartPressed)) {
    phase = "playing";
    score = 0;
    birdPitchDeg = 0;
    birdBankDeg = 0;
    world.setPosition("bird", BIRD_X, 0.75, 0.0);
    world.setVelocity("bird", 0.0, 0.0, 0.0);
    resetPipes(world);
    world.setAudioBusVolume("music", 1.0);
    flapBird(world);
  }

  if (world.isTest && world.hasReplay && world.tick === 900) {
    world.assert(score >= 5, `expected showcase replay to score >= 5, got ${score}`);
    world.assert(phase === "gameover", `expected showcase replay to finish on gameover, got ${phase}`);
  }

  drawHud(world);
}

export function onCollision(world: WorldApi, event: CollisionEvent): void {
  if (phase !== "playing") {
    return;
  }
  const hitBird = event.entityA === "bird" || event.entityB === "bird";
  const other = event.entityA === "bird" ? event.entityB : event.entityA;
  if (hitBird && other !== "ceiling") {
    triggerGameOver(world);
  }
}

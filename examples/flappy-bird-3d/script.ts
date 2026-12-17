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
const GAP_HALF = 1.62;
const PIPE_HALF_H = 3.9;
const FLAP_VEL = 7.45;
const GROUND_TOP_Y = -3.55;
const GAMEOVER_HUD_DELAY_TICKS = 96;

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
let camXFollow = 0;

// Genuine 3D rigid-body post-impact telemetry verified in headless tests
let impactPos = { x: BIRD_X, y: 0.75, z: 0.0 };
let maxPostImpactAngSpeed = 0;
let postImpactGroundContacts = 0;
let postImpactRollDist = 0;
let prevPostPos = { x: BIRD_X, y: 0.75, z: 0.0 };

let groundX = [-12.0, 0.0, 12.0, 24.0];
let fences: SceneryItem[] = [
  { name: "fence_0", x: -14.0, y: GROUND_TOP_Y, z: -2.55 },
  { name: "fence_1", x: -10.0, y: GROUND_TOP_Y, z: -2.55 },
  { name: "fence_2", x: -6.0, y: GROUND_TOP_Y, z: -2.55 },
  { name: "fence_3", x: -2.0, y: GROUND_TOP_Y, z: -2.55 },
  { name: "fence_4", x: 2.0, y: GROUND_TOP_Y, z: -2.55 },
  { name: "fence_5", x: 6.0, y: GROUND_TOP_Y, z: -2.55 },
  { name: "fence_6", x: 10.0, y: GROUND_TOP_Y, z: -2.55 },
  { name: "fence_7", x: 14.0, y: GROUND_TOP_Y, z: -2.55 },
  { name: "fence_8", x: 18.0, y: GROUND_TOP_Y, z: -2.55 },
  { name: "fence_9", x: 22.0, y: GROUND_TOP_Y, z: -2.55 },
];
let trees: SceneryItem[] = [
  { name: "tree_0", x: -12.0, y: GROUND_TOP_Y, z: -5.4 },
  { name: "tree_1", x: -3.5, y: GROUND_TOP_Y, z: -6.4 },
  { name: "tree_2", x: 5.0, y: GROUND_TOP_Y, z: -5.2 },
  { name: "tree_3", x: 13.5, y: GROUND_TOP_Y, z: -6.8 },
  { name: "tree_4", x: 22.5, y: GROUND_TOP_Y, z: -5.6 },
  { name: "tree_5", x: 31.0, y: GROUND_TOP_Y, z: -6.2 },
];
let hills: SceneryItem[] = [
  { name: "hill_0", x: -14.0, y: -4.1, z: -11.2 },
  { name: "hill_1", x: -4.0, y: -4.3, z: -12.8 },
  { name: "hill_2", x: 6.5, y: -4.0, z: -10.8 },
  { name: "hill_3", x: 16.5, y: -4.2, z: -13.4 },
  { name: "hill_4", x: 26.5, y: -4.1, z: -11.6 },
  { name: "hill_5", x: 36.5, y: -4.3, z: -12.9 },
];
let towers: SceneryItem[] = [
  { name: "tower_0", x: -18.0, y: -5.8, z: -21.0 },
  { name: "tower_1", x: -10.0, y: -5.8, z: -23.5 },
  { name: "tower_2", x: -2.0, y: -5.8, z: -20.5 },
  { name: "tower_3", x: 6.5, y: -5.8, z: -24.5 },
  { name: "tower_4", x: 15.0, y: -5.8, z: -21.5 },
  { name: "tower_5", x: 23.5, y: -5.8, z: -23.0 },
  { name: "tower_6", x: 32.0, y: -5.8, z: -20.8 },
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

function syncPipeEntities(world: WorldApi, slot: PipeSlot, moving: boolean): void {
  const topCenterY = slot.gapY + GAP_HALF + PIPE_HALF_H;
  const botCenterY = slot.gapY - GAP_HALF - PIPE_HALF_H;
  const vx = moving ? -PIPE_SPEED : 0.0;

  world.setPosition(`pipe_${slot.index}_top`, slot.x, topCenterY, 0.0);
  world.setVelocity(`pipe_${slot.index}_top`, vx, 0.0, 0.0);
  world.setPosition(`pipe_${slot.index}_bot`, slot.x, botCenterY, 0.0);
  world.setVelocity(`pipe_${slot.index}_bot`, vx, 0.0, 0.0);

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
    syncPipeEntities(world, slot, true);
  }
}

function stopPipeVelocities(world: WorldApi): void {
  for (const slot of pipes) {
    world.setVelocity(`pipe_${slot.index}_top`, 0.0, 0.0, 0.0);
    world.setVelocity(`pipe_${slot.index}_bot`, 0.0, 0.0, 0.0);
  }
}

function positionTitlePipes(world: WorldApi): void {
  const previewGaps = [0.55, 1.50, -0.05, 1.35, 0.45];
  for (let i = 0; i < PIPE_COUNT; i++) {
    const x = 7.9 + i * PIPE_SPACING;
    const g = previewGaps[i];
    world.setPosition(`pipe_${i}_top`, x, g + GAP_HALF + PIPE_HALF_H, 0.0);
    world.setVelocity(`pipe_${i}_top`, 0.0, 0.0, 0.0);
    world.setPosition(`pipe_${i}_bot`, x, g - GAP_HALF - PIPE_HALF_H, 0.0);
    world.setVelocity(`pipe_${i}_bot`, 0.0, 0.0, 0.0);
    const bobY = g + Math.sin(world.elapsedSecs * 4.5 + i * 1.3) * 0.15;
    const spinDeg = (world.elapsedSecs * 170.0 + i * 55.0) % 360.0;
    world.setPosition(`coin_${i}`, x, bobY, 0.0);
    world.setRotation(`coin_${i}`, 0.0, spinDeg, 0.0);
  }
}

function syncFlightPose(
  world: WorldApi,
  x: number,
  y: number,
  pitchDeg: number,
  bankDeg: number,
  wingDeg: number,
): void {
  world.setRotation("bird", bankDeg, 0.0, pitchDeg);
  world.setAngularVelocity("bird", 0.0, 0.0, 0.0);
  world.setRotation("bird_wing_l", wingDeg, 0.0, 0.0);
  world.setRotation("bird_wing_r", -wingDeg, 0.0, 0.0);
  world.setLight("bird_rim", {
    position: [x - 0.3, y - 0.5, 2.4],
    color: [1.0, 0.93, 0.76],
    intensity: 3.0,
    range: 5.5,
  });
}

function updateDynamicCamera(world: WorldApi, birdX: number, birdY: number, crashFollow: boolean): void {
  const targetY = crashFollow
    ? Math.max(-1.1, Math.min(0.45, birdY * 0.24))
    : Math.max(-0.45, Math.min(0.65, birdY * 0.15));
  const targetX = crashFollow
    ? Math.max(-3.6, Math.min(1.5, (birdX - BIRD_X) * 0.55))
    : 0.0;
  camYOffset += (targetY - camYOffset) * 0.08;
  camXFollow += (targetX - camXFollow) * 0.08;
  world.setCamera(
    [-4.6 + camXFollow, 1.65 + camYOffset, 12.2],
    [1.2 + camXFollow * 0.85, 0.25 + camYOffset * 0.65, -0.4],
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
  const intensity = coinFlashTicks > 0 ? 16.0 : 6.8;
  world.setLight("coin_glow", {
    position: [targetX, targetY, 0.95],
    color: [1.0, 0.86, 0.26],
    intensity,
    range: 7.4,
  });
}

function flapBird(world: WorldApi): void {
  world.setVelocity("bird", 0.0, FLAP_VEL, 0.0);
  flapAnimTicks = 15;
  world.playSound("flap", 0.85, 0.96 + world.rand() * 0.12);

  const b = world.getEntity("bird");
  if (b !== null) {
    world.spawnParticles({
      position: [b.position.x - 0.38, b.position.y - 0.10, 0.0],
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

  scrollLayer(fences, PIPE_SPEED, -18.0, 40.0);
  scrollLayer(trees, PIPE_SPEED * 0.88, -18.0, 52.0);
  scrollLayer(hills, PIPE_SPEED * 0.42, -20.0, 62.0);
  scrollLayer(towers, PIPE_SPEED * 0.20, -24.0, 60.0);
  scrollLayer(clouds, PIPE_SPEED * 0.14, -20.0, 60.0);
}

function triggerGameOver(world: WorldApi, event: CollisionEvent, other: string): void {
  if (phase !== "playing") {
    return;
  }
  phase = "gameover";
  gameOverTicks = 0;
  maxPostImpactAngSpeed = 0;
  postImpactGroundContacts = 0;
  postImpactRollDist = 0;

  if (score > best) {
    best = score;
    world.state.set("best_score", best);
  }

  // Freeze scrolling pipes so the bird physically deflects off the struck pipe and tumbles onto the platform.
  stopPipeVelocities(world);
  world.shakeCamera(0.45, 0.42);
  world.playSound("hit", 1.0, 1.0);
  world.setAudioBusVolume("music", 0.28);

  const b = world.getEntity("bird");
  if (b !== null) {
    impactPos = { x: b.position.x, y: b.position.y, z: b.position.z };
    prevPostPos = { x: b.position.x, y: b.position.y, z: b.position.z };

    // Let Jolt3D's native 6-DOF convex-hull collision response govern the deflection, bounce, tumble,
    // and natural settling on the runway. Only impart a minimal Z glance on pipe contact so the
    // tumble stays framed diagonally toward the camera instead of strictly planar.
    const isPipe = other.startsWith("pipe_");
    if (isPipe) {
      world.applyImpulse("bird", 0.0, 0.35, 0.48);
    } else {
      // Ground strike while flying forward at PIPE_SPEED: transfer forward flight momentum into tumble.
      world.applyImpulse("bird", 2.8, 0.6, 0.25);
    }

    world.spawnParticles({
      position: [b.position.x, b.position.y, b.position.z],
      velocity: [-1.1, 2.5, 0.6],
      spread: 4.8,
      count: 30,
      color: [1.0, 0.84, 0.24, 1.0],
      size: 0.19,
      lifetime: 0.72,
      gravityScale: 0.55,
    });
  }
  world.log(`game_over other=${other} score=${score} best=${best} tick=${world.tick}`);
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
      "BUILT WITH KARDYN ENGINE  |  JOLT3D PHYSICS + WGPU PBR + PCF SHADOWS",
      0.66,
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

  if (phase === "playing" || gameOverTicks < GAMEOVER_HUD_DELAY_TICKS) {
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

  // Game Over scoreboard card (shown cleanly after the real-physics tumble, bounce, and roll settles)
  world.ui.panel(
    0.29,
    0.16,
    0.42,
    0.44,
    [0.05, 0.09, 0.16, 0.94],
    [1.0, 0.82, 0.28, 0.98],
    3.0,
  );
  world.ui.text(0.50, 0.195, "GAME OVER", 2.02, [1.0, 0.44, 0.34, 1.0], "center");
  world.ui.text(0.50, 0.292, medalLabel(score), 1.05, [1.0, 0.86, 0.34, 1.0], "center");

  world.ui.panel(
    0.34,
    0.360,
    0.32,
    0.132,
    [0.09, 0.15, 0.25, 0.95],
    [0.36, 0.76, 1.0, 0.82],
    2.0,
  );
  world.ui.text(0.42, 0.378, "SCORE", 0.74, [0.76, 0.88, 1.0, 0.92], "center");
  world.ui.text(0.42, 0.418, `${score}`, 1.62, [1.0, 1.0, 1.0, 1.0], "center");
  world.ui.text(0.58, 0.378, "BEST", 0.74, [0.76, 0.88, 1.0, 0.92], "center");
  world.ui.text(0.58, 0.418, `${best}`, 1.62, [1.0, 0.90, 0.38, 1.0], "center");

  world.ui.text(
    0.50,
    0.538,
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
  camXFollow = 0;
  maxPostImpactAngSpeed = 0;
  postImpactGroundContacts = 0;
  postImpactRollDist = 0;

  positionTitlePipes(world);
  world.setPosition("bird", BIRD_X, 0.75, 0.0);
  world.setVelocity("bird", 0.0, 0.0, 0.0);
  syncFlightPose(world, BIRD_X, 0.75, 0.0, 6.0, 0.0);
  world.setAudioBusVolume("master", 1.0);
  world.setAudioBusVolume("sfx", 1.0);
  world.setAudioBusVolume("music", 0.9);
  world.playMusic("music", 0.55, true, 1.0);
}

function runReplayAssertions(world: WorldApi): void {
  if (!world.isTest || !world.hasReplay || world.tick !== 900) {
    return;
  }
  world.assert(score >= 5, `expected showcase replay to score >= 5, got ${score}`);
  world.assert(phase === "gameover", `expected showcase replay to finish on gameover, got ${phase}`);
  world.assert(
    maxPostImpactAngSpeed > 3.0,
    `expected genuine 3D rigid-body tumble (angSpeed > 3), got ${maxPostImpactAngSpeed.toFixed(2)}`,
  );
  world.assert(
    postImpactGroundContacts >= 1,
    `expected genuine 3D ground bounce contact, got ${postImpactGroundContacts}`,
  );
  world.assert(
    postImpactRollDist > 0.6,
    `expected genuine 3D deflection/roll distance > 0.6m, got ${postImpactRollDist.toFixed(2)}`,
  );
  const fb = world.getEntity("bird");
  world.assert(fb !== null, "expected bird entity to exist at tick 900");
  if (fb !== null) {
    const linSpeed = Math.hypot(fb.linearVelocity.x, fb.linearVelocity.y, fb.linearVelocity.z);
    const angSpeed = Math.hypot(fb.angularVelocity.x, fb.angularVelocity.y, fb.angularVelocity.z);
    world.assert(
      fb.position.y > GROUND_TOP_Y - 0.05 && fb.position.y < GROUND_TOP_Y + 0.85,
      `expected bird to settle cleanly on the 3D runway platform, got y=${fb.position.y.toFixed(2)}`,
    );
    world.assert(
      linSpeed < 0.60,
      `expected bird linear velocity to settle (< 0.60 m/s), got ${linSpeed.toFixed(2)} m/s`,
    );
    world.assert(
      angSpeed < 0.90,
      `expected bird angular velocity to settle (< 0.90 rad/s), got ${angSpeed.toFixed(2)} rad/s`,
    );
    const disp = Math.hypot(fb.position.x - impactPos.x, fb.position.z - impactPos.z);
    world.log(
      `physics_summary maxAng=${maxPostImpactAngSpeed.toFixed(2)} bounces=${postImpactGroundContacts} rollDist=${postImpactRollDist.toFixed(2)} disp=${disp.toFixed(2)} endLin=${linSpeed.toFixed(2)} endAng=${angSpeed.toFixed(2)} finalPos=(${fb.position.x.toFixed(2)},${fb.position.y.toFixed(2)},${fb.position.z.toFixed(2)})`,
    );
  }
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
    syncFlightPose(world, BIRD_X, hoverY, hoverPitch, hoverBank, hoverWing);
    updateDynamicCamera(world, BIRD_X, hoverY, false);

    if (flapPressed) {
      phase = "playing";
      score = 0;
      resetPipes(world);
      world.setAudioBusVolume("music", 1.0);
      flapBird(world);
      world.log(`flight_started tick=${world.tick}`);
    }
    runReplayAssertions(world);
    drawHud(world);
    return;
  }

  if (phase === "playing") {
    scrollEnvironment(world, dt, 1.0);

    if (flapPressed) {
      flapBird(world);
    }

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
      syncPipeEntities(world, slot, true);
    }

    updateCoinLight(world);

    const b = world.getEntity("bird");
    if (b !== null) {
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

      syncFlightPose(world, BIRD_X, clampedY, birdPitchDeg, birdBankDeg, wingAngleDeg);
      updateDynamicCamera(world, BIRD_X, clampedY, false);
    }

    if (scorePopTicks > 0) {
      scorePopTicks -= 1;
    }

    runReplayAssertions(world);
    drawHud(world);
    return;
  }

  // Game Over phase: 100% genuine 6-DOF Jolt3D rigid-body physics!
  // Zero position/rotation/velocity overrides on "bird": it deflects, falls, bounces, tumbles, rolls, and settles naturally.
  gameOverTicks += 1;

  // Keep uncollected coins gently spinning in the background while world stops scrolling.
  for (const slot of pipes) {
    if (!slot.scored) {
      const bobY = slot.gapY + Math.sin(world.elapsedSecs * 4.8 + slot.index * 1.4) * 0.16;
      const spinDeg = (world.elapsedSecs * 185.0 + slot.index * 64.0) % 360.0;
      world.setPosition(`coin_${slot.index}`, slot.x, bobY, 0.0);
      world.setRotation(`coin_${slot.index}`, 0.0, spinDeg, 0.0);
    }
  }

  const b = world.getEntity("bird");
  if (b !== null) {
    const wx = b.angularVelocity.x;
    const wy = b.angularVelocity.y;
    const wz = b.angularVelocity.z;
    const angSpeed = Math.sqrt(wx * wx + wy * wy + wz * wz);
    if (angSpeed > maxPostImpactAngSpeed) {
      maxPostImpactAngSpeed = angSpeed;
    }
    const dx = b.position.x - prevPostPos.x;
    const dz = b.position.z - prevPostPos.z;
    postImpactRollDist += Math.sqrt(dx * dx + dz * dz);
    prevPostPos = { x: b.position.x, y: b.position.y, z: b.position.z };

    // Wings relax passively toward body as the 6-DOF rigid body tumbles & rolls.
    wingAngleDeg += (-10.0 - wingAngleDeg) * 0.10;
    world.setRotation("bird_wing_l", wingAngleDeg, 0.0, 0.0);
    world.setRotation("bird_wing_r", -wingAngleDeg, 0.0, 0.0);
    world.setLight("bird_rim", {
      position: [b.position.x, b.position.y + 0.5, b.position.z + 2.2],
      color: [1.0, 0.93, 0.76],
      intensity: 3.0,
      range: 5.5,
    });
    updateDynamicCamera(world, b.position.x, b.position.y, true);
  }

  if (gameOverTicks > GAMEOVER_HUD_DELAY_TICKS + 18 && (flapPressed || restartPressed)) {
    phase = "playing";
    score = 0;
    birdPitchDeg = 0;
    birdBankDeg = 0;
    world.setPosition("bird", BIRD_X, 0.75, 0.0);
    world.setVelocity("bird", 0.0, 0.0, 0.0);
    world.setAngularVelocity("bird", 0.0, 0.0, 0.0);
    world.setRotation("bird", 0.0, 0.0, 0.0);
    resetPipes(world);
    world.setAudioBusVolume("music", 1.0);
    flapBird(world);
  }

  runReplayAssertions(world);
  drawHud(world);
}

export function onCollision(world: WorldApi, event: CollisionEvent): void {
  const hitBird = event.entityA === "bird" || event.entityB === "bird";
  if (!hitBird) {
    return;
  }
  const other = event.entityA === "bird" ? event.entityB : event.entityA;

  if (phase === "playing") {
    triggerGameOver(world, event, other);
    return;
  }

  if (phase === "gameover" && (other === "ground_collider" || other === "curb_front_col" || other === "curb_back_col")) {
    postImpactGroundContacts += 1;
    const b = world.getEntity("bird");
    if (b !== null) {
      const impactSpeed = Math.abs(b.linearVelocity.y) + Math.abs(b.linearVelocity.z) * 0.5;
      if (impactSpeed > 1.8 && postImpactGroundContacts <= 4) {
        const vol = Math.min(0.65, impactSpeed * 0.08);
        world.playSoundAt("hit", [b.position.x, b.position.y, b.position.z], vol, 1.15, 16.0);
        world.spawnParticles({
          position: [b.position.x, GROUND_TOP_Y + 0.08, b.position.z],
          velocity: [b.linearVelocity.x * 0.25, 1.4, b.linearVelocity.z * 0.25],
          spread: 2.2,
          count: 10,
          color: [0.68, 0.82, 0.42, 0.85],
          size: 0.11,
          lifetime: 0.42,
          gravityScale: 0.45,
        });
      }
    }
  }
}

import type { CollisionEvent, WorldApi } from "../../sdk/kardyn";

type GamePhase = "title" | "playing" | "gameover";

interface PipeSlot {
  index: number;
  x: number;
  gapY: number;
  scored: boolean;
}

const BIRD_X = -3.0;
const PIPE_COUNT = 5;
const PIPE_SPACING = 5.4;
const PIPE_SPEED = 4.4;
const GAP_HALF = 1.42;
const SHAFT_HALF_H = 3.6;
const CAP_HALF_H = 0.30;
const FLAP_VEL = 7.4;

// Curated opening wave heights for exciting, varied rhythm, then seeded random thereafter.
const OPENING_GAPS: number[] = [0.45, 1.65, -0.35, 1.35, -0.55, 1.15, 0.10];

let phase: GamePhase = "title";
let score = 0;
let best = 0;
let flapAnimTicks = 0;
let scorePopTicks = 0;
let gameOverTicks = 0;
let pipesSpawned = 0;
let birdPitchDeg = 0;

let cloudX = [0.0, 19.2];
let cityX = [0.0, 19.2];
let hillX = [0.0, 19.2];
let groundX = [-11.2, 0.0, 11.2];
let pipes: PipeSlot[] = [];

function nextGapY(world: WorldApi): number {
  const idx = pipesSpawned;
  pipesSpawned += 1;
  if (idx < OPENING_GAPS.length) {
    return OPENING_GAPS[idx];
  }
  return -0.75 + world.rand() * 2.55;
}

function syncPipeEntities(world: WorldApi, slot: PipeSlot): void {
  const topCapY = slot.gapY + GAP_HALF + CAP_HALF_H;
  const topBodyY = topCapY + SHAFT_HALF_H - 0.12;
  const botCapY = slot.gapY - GAP_HALF - CAP_HALF_H;
  const botBodyY = botCapY - SHAFT_HALF_H + 0.12;

  world.setPosition(`pipe_${slot.index}_top`, slot.x, topBodyY, 0);
  world.setPosition(`pipe_${slot.index}_bot`, slot.x, botBodyY, 0);
  world.setPosition(`pipe_${slot.index}_top_cap`, slot.x, topCapY, 0);
  world.setPosition(`pipe_${slot.index}_bot_cap`, slot.x, botCapY, 0);

  if (!slot.scored) {
    const bobY = slot.gapY + Math.sin(world.elapsedSecs * 5.2 + slot.index * 1.4) * 0.16;
    const spinX = 0.24 + 0.76 * Math.abs(Math.cos(world.elapsedSecs * 4.0 + slot.index * 0.9));
    world.setPosition(`coin_${slot.index}`, slot.x, bobY, 0);
    world.setScale(`coin_${slot.index}`, spinX, 1.0, 1.0);
  } else {
    world.setPosition(`coin_${slot.index}`, slot.x, -50.0, 0);
  }
}

function resetPipes(world: WorldApi): void {
  pipesSpawned = 0;
  pipes = [];
  for (let i = 0; i < PIPE_COUNT; i++) {
    const slot: PipeSlot = {
      index: i,
      x: 7.4 + i * PIPE_SPACING,
      gapY: nextGapY(world),
      scored: false,
    };
    pipes.push(slot);
    syncPipeEntities(world, slot);
  }
}

function hidePipesOffscreen(world: WorldApi): void {
  for (let i = 0; i < PIPE_COUNT; i++) {
    const x = 14.0 + i * PIPE_SPACING;
    world.setPosition(`pipe_${i}_top`, x, 5.5, 0);
    world.setPosition(`pipe_${i}_bot`, x, -4.5, 0);
    world.setPosition(`pipe_${i}_top_cap`, x, 2.0, 0);
    world.setPosition(`pipe_${i}_bot_cap`, x, -1.0, 0);
    world.setPosition(`coin_${i}`, x, -50.0, 0);
  }
}

function syncBirdSprites(world: WorldApi, x: number, y: number, pitchDeg: number, frame: 0 | 1 | 2): void {
  const names = ["bird_up", "bird_mid", "bird_down"];
  for (let i = 0; i < 3; i++) {
    if (i === frame) {
      world.setPosition(names[i], x, y, 0);
      world.setRotation(names[i], 0, 0, pitchDeg);
    } else {
      world.setPosition(names[i], x, -50.0, 0);
    }
  }
}

function flapBird(world: WorldApi): void {
  world.setVelocity("bird", 0, FLAP_VEL, 0);
  flapAnimTicks = 14;
  world.playSound("flap", 0.85, 0.96 + world.rand() * 0.12);

  const b = world.getEntity("bird");
  if (b !== null) {
    world.spawnParticles({
      position: [b.position.x - 0.35, b.position.y - 0.12, 0.2],
      velocity: [-2.4, -1.1, 0.0],
      spread: 1.4,
      count: 6,
      color: [1.0, 0.96, 0.82, 0.92],
      size: 0.14,
      lifetime: 0.34,
      gravityScale: 0.25,
    });
  }
}

function scrollParallax(world: WorldApi, dt: number, speedScale: number): void {
  const movePair = (arr: number[], speed: number, span: number, names: [string, string], y: number) => {
    for (let i = 0; i < 2; i++) {
      arr[i] -= speed * speedScale * dt;
      if (arr[i] <= -span) {
        arr[i] += span * 2.0;
      }
      world.setPosition(names[i], arr[i], y, 0);
    }
  };

  movePair(cloudX, 0.50, 19.2, ["clouds_a", "clouds_b"], -0.35);
  movePair(cityX, 1.15, 19.2, ["city_a", "city_b"], -1.25);
  movePair(hillX, 2.35, 19.2, ["hills_a", "hills_b"], -2.10);

  const gNames = ["ground_a", "ground_b", "ground_c"];
  for (let i = 0; i < 3; i++) {
    groundX[i] -= PIPE_SPEED * speedScale * dt;
    if (groundX[i] <= -16.8) {
      groundX[i] += 33.6;
    }
    world.setPosition(gNames[i], groundX[i], -4.85, 0);
  }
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
  world.shakeCamera(0.32, 0.34);
  world.playSound("hit", 1.0, 1.0);
  world.setAudioBusVolume("music", 0.28);

  const b = world.getEntity("bird");
  if (b !== null) {
    world.setVelocity("bird", 0, Math.min(b.linearVelocity.y, 1.5), 0);
    world.spawnParticles({
      position: [b.position.x, b.position.y, 0.25],
      velocity: [-0.8, 2.2, 0.0],
      spread: 4.5,
      count: 24,
      color: [1.0, 0.85, 0.28, 1.0],
      size: 0.18,
      lifetime: 0.65,
      gravityScale: 0.6,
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
      0.24,
      0.075,
      0.52,
      0.195,
      [0.05, 0.10, 0.18, 0.90],
      [1.0, 0.82, 0.26, 0.98],
      3.0,
    );
    world.ui.text(0.50, 0.105, "FLAPPY KARDYN", 2.20, [1.0, 0.88, 0.32, 1.0], "center");
    world.ui.text(
      0.50,
      0.205,
      "BUILT WITH KARDYN ENGINE  |  BOX2D + WGPU + TYPESCRIPT",
      0.72,
      [0.86, 0.95, 1.0, 0.96],
      "center",
    );

    const pulse = 0.76 + 0.24 * Math.sin(world.elapsedSecs * 5.2);
    world.ui.panel(
      0.32,
      0.73,
      0.36,
      0.088,
      [0.05, 0.10, 0.17, 0.88],
      [0.32, 0.88, 0.62, pulse],
      2.5,
    );
    world.ui.text(0.50, 0.755, "PRESS SPACE TO FLY", 1.12, [0.96, 1.0, 0.98, pulse], "center");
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
      0.19,
      0.056,
      [0.05, 0.09, 0.15, 0.76],
      [0.45, 0.82, 1.0, 0.75],
      1.5,
    );
    world.ui.text(0.115, 0.041, "KARDYN ENGINE", 0.76, [0.92, 0.97, 1.0, 0.96], "center");
    return;
  }

  // Game Over scoreboard card
  world.ui.panel(
    0.29,
    0.20,
    0.42,
    0.46,
    [0.05, 0.09, 0.16, 0.95],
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
  gameOverTicks = 0;
  birdPitchDeg = 0;
  hidePipesOffscreen(world);
  world.setPosition("bird", BIRD_X, 0.65, 0);
  world.setVelocity("bird", 0, 0, 0);
  syncBirdSprites(world, BIRD_X, 0.65, 0, 1);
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

  if (phase === "title") {
    scrollParallax(world, dt, 0.80);
    const hoverY = 0.65 + Math.sin(world.elapsedSecs * 4.8) * 0.28;
    const hoverPitch = Math.cos(world.elapsedSecs * 4.8) * 10.0;
    world.setPosition("bird", BIRD_X, hoverY, 0);
    world.setVelocity("bird", 0, 0, 0);
    const cycle = Math.floor(world.tick / 7) % 4;
    const frame: 0 | 1 | 2 = cycle === 0 ? 0 : cycle === 2 ? 2 : 1;
    syncBirdSprites(world, BIRD_X, hoverY, hoverPitch, frame);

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
    scrollParallax(world, dt, 1.0);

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
      if (!slot.scored && slot.x < BIRD_X + 0.35) {
        slot.scored = true;
        score += 1;
        if (score > best) {
          best = score;
        }
        scorePopTicks = 12;
        world.playSound("score", 0.95, 1.0);
        world.spawnParticles({
          position: [slot.x, slot.gapY, 0.25],
          velocity: [0.4, 1.8, 0.0],
          spread: 3.6,
          count: 18,
          color: [1.0, 0.90, 0.24, 1.0],
          size: 0.16,
          lifetime: 0.55,
          gravityScale: 0.15,
        });
        world.log(`scored=${score} tick=${world.tick}`);
      }
      if (slot.x < -11.0) {
        maxPipeX += PIPE_SPACING;
        slot.x = maxPipeX;
        slot.gapY = nextGapY(world);
        slot.scored = false;
      }
      syncPipeEntities(world, slot);
    }

    const b = world.getEntity("bird");
    if (b !== null) {
      // Lock horizontal X so bird stays crisp at BIRD_X while Box2D handles Y gravity & collision.
      const clampedY = Math.min(b.position.y, 4.55);
      if (Math.abs(b.position.x - BIRD_X) > 0.001 || b.position.y > 4.55) {
        world.setPosition("bird", BIRD_X, clampedY, 0);
      }
      const vy = b.linearVelocity.y;
      const targetPitch = Math.max(-68.0, Math.min(28.0, vy * 5.0));
      birdPitchDeg += (targetPitch - birdPitchDeg) * 0.26;

      let frame: 0 | 1 | 2 = 1;
      if (flapAnimTicks > 0) {
        flapAnimTicks -= 1;
        frame = flapAnimTicks > 9 ? 2 : flapAnimTicks > 4 ? 0 : 1;
      } else if (vy < -3.0) {
        frame = 1;
      } else {
        const c = Math.floor(world.tick / 6) % 4;
        frame = c === 0 ? 0 : c === 2 ? 2 : 1;
      }
      syncBirdSprites(world, BIRD_X, clampedY, birdPitchDeg, frame);
    }

    if (scorePopTicks > 0) {
      scorePopTicks -= 1;
    }

    drawHud(world);
    return;
  }

  // Game Over phase: bird tumbles down onto the grass; allow restart after brief lockout.
  gameOverTicks += 1;
  const b = world.getEntity("bird");
  if (b !== null) {
    const restingY = Math.max(b.position.y, -2.92);
    if (b.position.y <= -2.90) {
      world.setPosition("bird", BIRD_X, -2.92, 0);
      world.setVelocity("bird", 0, 0, 0);
    } else {
      world.setPosition("bird", BIRD_X, restingY, 0);
    }
    birdPitchDeg += (-82.0 - birdPitchDeg) * 0.16;
    syncBirdSprites(world, BIRD_X, restingY, birdPitchDeg, 1);
  }

  if (gameOverTicks > 28 && flapPressed) {
    phase = "playing";
    score = 0;
    birdPitchDeg = 0;
    world.setPosition("bird", BIRD_X, 0.65, 0);
    world.setVelocity("bird", 0, 0, 0);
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

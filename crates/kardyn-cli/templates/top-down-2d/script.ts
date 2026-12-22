import type { WorldApi } from "./sdk/kardyn";

// Relay Garden: carry a spark between the garden's relay stations.
const SPEED = 4;
const LIMIT_X = 5.6; // Inner wall edge minus the player's radius.
const LIMIT_Y = 3.6;
const STATIONS: [number, number][] = [[2, 0], [2, 2], [-2, 2], [-2, -2], [2, -2]];
let score = 0;

function drawHud(world: WorldApi): void {
  // HUD coordinates are fractions of the viewport.
  world.ui.text(0.05, 0.035, `Score: ${score}`, 1.15, [1, 0.88, 0.48, 1], "left");
  world.ui.text(0.95, 0.035, "RELAY GARDEN", 1.15, [0.55, 1, 0.8, 1], "right");
  world.ui.text(0.5, 0.925, "WASD / arrows to move    Collect the golden spark", 0.85, [0.9, 1, 1, 1], "center");
}

export function onInit(world: WorldApi): void {
  score = 0;
  world.assert(world.getEntity("player") !== null, "player must exist");
  world.assert(world.getEntity("spark") !== null, "spark must exist");
  drawHud(world);
}

export function onFixedUpdate(world: WorldApi, dt: number): void {
  const player = world.getEntity("player");
  const spark = world.getEntity("spark");
  if (player === null || spark === null) return;

  const dx = world.input.axis("horizontal");
  const dy = world.input.axis("vertical");
  const divisor = Math.max(1, Math.hypot(dx, dy));
  const x = Math.max(-LIMIT_X, Math.min(LIMIT_X, player.position.x + dx / divisor * SPEED * dt));
  const y = Math.max(-LIMIT_Y, Math.min(LIMIT_Y, player.position.y + dy / divisor * SPEED * dt));
  world.setPosition("player", x, y, 0);

  if (Math.hypot(x - spark.position.x, y - spark.position.y) <= 0.65) {
    score += 1;
    const next = STATIONS[score % STATIONS.length];
    world.setPosition("spark", next[0], next[1], 0);
  }
  drawHud(world);
  world.assert(Math.abs(x) <= LIMIT_X && Math.abs(y) <= LIMIT_Y, "player stays inside garden");
}

import type { WorldApi, NavPoint } from "../../sdk/kardyn";

// Two lanes share edges with the loading bays. The reactor has no walkable faces.
const vertices: NavPoint[] = [
  [-5.5, 0, -3.3],
  [-2, 0, -3.3],
  [2, 0, -3.3],
  [5.5, 0, -3.3],
  [-5.5, 0, -1.5],
  [-2, 0, -1.5],
  [2, 0, -1.5],
  [5.5, 0, -1.5],
  [-5.5, 0, 1.5],
  [-2, 0, 1.5],
  [2, 0, 1.5],
  [5.5, 0, 1.5],
  [-5.5, 0, 3.3],
  [-2, 0, 3.3],
  [2, 0, 3.3],
  [5.5, 0, 3.3],
];
let launched = 0,
  score = 0,
  cooldown = 0,
  finished = false;
const mint: [number, number, number, number] = [0.11, 0.94, 1, 1];
const gold: [number, number, number, number] = [1, 0.48, 0.14, 1];
const white: [number, number, number, number] = [0.93, 0.97, 1, 1];

export function onInit(w: WorldApi) {
  w.input.bindAction("launch", ["Space", "GamepadSouth"]);
  w.input.bindAction("pause", ["KeyP", "GamepadStart"]);
  const volume = Number(w.settings.get("master") ?? "1");
  if (volume >= 0 && volume < 1) w.setAudioBusVolume("master", volume);
  w.assert(
    w.configureNavigation({
      kind: "mesh",
      vertices,
      triangles: [
        [0, 1, 5],
        [0, 5, 4],
        [1, 2, 6],
        [1, 6, 5],
        [2, 3, 7],
        [2, 7, 6],
        [4, 5, 9],
        [4, 9, 8],
        [6, 7, 11],
        [6, 11, 10],
        [8, 9, 13],
        [8, 13, 12],
        [9, 10, 14],
        [9, 14, 13],
        [10, 11, 15],
        [10, 15, 14],
      ],
    }),
    "Walkable deck",
  );
}

let paused = false;
let pausedTicks = 0;
let lastPreview = -10;

function openSettings(w: WorldApi) {
  paused = w.ui.setMenu({
    width: 440,
    height: 334,
    pause: true,
    root: {
      kind: "flex",
      gap: 10,
      weights: [2, 4, 8, 5, 2],
      children: [
        { kind: "label", text: "RELAY   /   07", size: 14 },
        { kind: "label", text: "Game paused", size: 32 },
        {
          kind: "slider",
          id: "volume",
          text: "Master volume",
          value: Math.round(w.getAudioBusVolume("master") * 100),
          step: 10,
        },
        {
          kind: "grid",
          columns: 2,
          children: [
            { kind: "button", id: "resume", text: "Resume" },
            { kind: "button", id: "reset", text: "Reset sound" },
          ],
        },
        { kind: "label", text: "Tab to select    /    P to resume", size: 14 },
      ],
    },
  });
  w.assert(paused, "Open settings");
}

export function onFixedUpdate(w: WorldApi) {
  const wasPaused = paused;
  const toggle = w.input.wasActionPressed("pause");
  if (paused) {
    const action = w.ui.menuAction();
    if (toggle || action?.id === "resume") {
      w.settings.set("master", String(w.getAudioBusVolume("master")));
      w.ui.setMenu(null);
      paused = false;
    } else if (action) {
      const volume = action.kind === "change" ? action.value / 100 : 1;
      w.setAudioBusVolume("master", volume);
      if (action.id === "reset") openSettings(w);
      if (w.tick - lastPreview >= 10) {
        w.playSound("relay", 0.65, 1);
        lastPreview = w.tick;
      }
    }
  } else if (toggle) {
    openSettings(w);
  }
  if (paused) {
    pausedTicks++;
    return;
  }
  const aim = ((w.tick - pausedTicks) % 90) / 45 - 1;
  if (cooldown > 0) cooldown--;
  if (
    !finished &&
    launched < 3 &&
    !cooldown &&
    !wasPaused &&
    w.input.wasActionPressed("launch")
  ) {
    cooldown = 15;
    const hits = w.fireRound({
      origin: [aim, 2.36, 3.5],
      direction: [0, 0, -1],
      maxDistance: 5,
      energy: 20,
      momentum: 17,
      resistanceByTag: {},
    });
    if (hits[0]?.entity === "chest") {
      w.input.rumble(0.35, 0.1);
      const goal: NavPoint = [4.7, 0, (launched - 1) * 1.28];
      const name = "bot" + launched;
      w.assert(
        w.setDestination(name, goal, { speed: 3.5, radius: 0.245 }),
        "Route to the east bay",
      );
      const point = hits[0].point;
      w.spawnParticles({
        position: [point.x, point.y, point.z],
        count: 28,
        color: [3, 1, 0.07, 1],
        size: 0.04,
        lifetime: 0.37,
        spread: 3,
      });
      score += Math.abs(aim) < 0.08 ? 200 : 100;
      w.playSound("relay", 0.85, [1, 1.25, 1.5][launched]);
      launched++;
    } else {
      w.playSound("miss", 0.7, 1);
      score = Math.max(0, score - 25);
    }
  }
  const parked = w.overlapSphere([4.7, 0.29, 0], 1.42, { layers: 2 }).length;
  if (
    !finished &&
    launched === 3 &&
    parked === 3 &&
    w.navigationStatus("bot0") === "arrived" &&
    w.navigationStatus("bot1") === "arrived" &&
    w.navigationStatus("bot2") === "arrived"
  ) {
    finished = true;
    w.playSound("relay", 1, 2);
    w.setLight("east", { color: [0.04, 1, 0.54], intensity: 12 });
    w.log("Relay complete at tick " + w.tick);
  }
  if (w.isTest && w.tick === 600 && w.hasReplay)
    w.assert(finished, "All three couriers must dock");
  w.ui.rect(0.04, 0.045, 0.92, 0.079, [0.01, 0.03, 0.055, 0.92]);
  w.ui.text(0.063, 0.068, "RELAY   /   07", 0.85, mint);
  w.ui.text(0.5, 0.068, "DOCKED   " + parked + " / 3", 0.8, white, "center");
  w.ui.text(
    0.936,
    0.068,
    String(score).padStart(4, "0") + "   PTS",
    0.85,
    gold,
    "right",
  );
  const touch = w.input.axis("touchControls") > 0;
  if (!touch) w.ui.text(0.063, 0.14, "P   /   PAUSE", 0.62, white);
  if (launched < 3) {
    w.ui.rect(0.31, 0.864, 0.38, 0.025, [0.01, 0.03, 0.055, 1]);
    w.ui.rect(0.443, 0.864, 0.114, 0.025, gold);
    w.ui.rect(0.495 + aim * 0.19, 0.854, 0.01, 0.045, white);
  }
  w.ui.text(
    0.5,
    0.921,
    finished
      ? "RELAY COMPLETE"
      : launched === 3
        ? "COURIERS IN TRANSIT"
        : touch
          ? "TAP A IN THE ORANGE ZONE"
          : "SPACE   /   HIT THE ORANGE ZONE",
    0.85,
    finished ? mint : white,
    "center",
  );
}

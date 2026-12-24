import type { WorldApi } from "../../sdk/kardyn";
import { backdrop, best, centered, gold, menu, mint, restoreVolume } from "./shared";

function draw(w: WorldApi): void {
  backdrop(w, "SIGNAL LOCKED", true);
  const score = w.state.get<number>("last_score") ?? 0;
  const ticks = w.state.get<number>("last_ticks") ?? 0;
  const hits = w.state.get<number>("last_hits") ?? 0;
  centered(w, 0.2, `Score: ${score}`, 1.55);
  centered(w, 0.27, `Best: ${best(w)}`, 1.1, gold);
  centered(w, 0.72, `Ticks: ${ticks}`, 1.1, mint);
  centered(w, 0.78, `Hits: ${hits}`, 1.1);
  if (w.state.get("save_failed")) centered(w, 0.89, "Could not save this run", 0.85);
}

export function onInit(w: WorldApi): void {
  restoreVolume(w);
  menu(w, 132, [
    { kind: "button", id: "again", text: "Play Again" },
    { kind: "button", id: "title", text: "Title & Settings" },
  ]);
  draw(w);
}

export function onFixedUpdate(w: WorldApi): void {
  const action = w.ui.menuAction();
  if (action?.id === "again") w.assert(w.loadScene("arena.toml"), "Restart arena");
  if (action?.id === "title") w.assert(w.loadScene("scene.toml"), "Return to title");
  draw(w);
}

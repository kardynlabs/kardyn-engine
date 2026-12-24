import type { WorldApi } from "../../sdk/kardyn";
import { backdrop, best, centered, contrast, gold, keys, menu, mint, restoreVolume, slider } from "./shared";

let starting = 0;
let volume = 80;

function open(w: WorldApi): void {
  menu(w, 264, [
    { kind: "button", id: "play", text: "Start Run" },
    slider(volume),
    { kind: "button", id: "preview", text: "Test Audio" },
    { kind: "toggle", id: "contrast", text: "High Contrast", value: contrast(w) },
  ]);
}

function draw(w: WorldApi): void {
  backdrop(w, "SIGNAL DRIFT", false);
  centered(w, 0.165, `Best: ${best(w)}`, 1.05, gold);
  centered(w, 0.83, "Collect five gold cores. Dodge the red drones.", 1, mint);
  centered(w, 0.9, "Arrows/Tab navigate, Enter start", 0.85);
  const pulse = 1 + 0.14 * Math.sin(w.tick * 0.075);
  w.setScale("west_field", pulse, pulse, 1);
  w.setScale("east_field", pulse, pulse, 1);
}

export function onInit(w: WorldApi): void {
  starting = 0;
  volume = restoreVolume(w);
  open(w);
  draw(w);
}

export function onFixedUpdate(w: WorldApi): void {
  const action = w.ui.menuAction();
  if (starting > 0) {
    if (--starting === 0) w.assert(w.loadScene("arena.toml"), "Load arena");
  } else if (action?.id === "play") {
    w.ui.setMenu(null);
    w.playSound("start");
    starting = 8; // Let the cue finish before the browser replaces its audio context.
  } else if (action?.id === "preview") {
    w.playSound("chime");
  } else if (action?.kind === "change") {
    volume = action.value;
    w.setAudioBusVolume("master", volume / 100);
    w.settings.set(keys.volume, String(volume));
  } else if (action?.kind === "toggle") {
    w.settings.set(keys.contrast, action.value ? "on" : "off");
    open(w);
  }
  draw(w);
}

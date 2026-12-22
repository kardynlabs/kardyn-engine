import type { MenuWidget, WorldApi } from "../../sdk/kardyn";

const buses = ["master", "music", "sfx"] as const;
type Mix = Record<typeof buses[number], number> & { preview: boolean; tone: "bass" | "chime" };
const labels = { master: "Master", music: "Music", sfx: "Effects" };
const defaults: Mix = { master: 80, music: 60, sfx: 70, preview: true, tone: "chime" };
const key = "soundcheck.mix";
let saved: Mix;
let draft: Mix;
let lastPreview = -10;

function load(w: WorldApi): Mix {
  const raw = w.settings.get(key);
  if (raw) {
    try {
      const data = JSON.parse(raw);
      if (data && buses.every(b => Number.isInteger(data[b]) && data[b] >= 0 && data[b] <= 100)) {
        return {
          master: data.master, music: data.music, sfx: data.sfx,
          preview: data.preview !== false, tone: data.tone === "bass" ? "bass" : "chime",
        };
      }
    } catch {
      // Keep an unreadable preference untouched until the user chooses Apply.
    }
  }
  return { ...defaults };
}

function open(w: WorldApi, mix: Mix, hint = "Adjust a level to preview") {
  draft = { ...mix };
  for (const bus of buses) w.setAudioBusVolume(bus, draft[bus] / 100);
  const controls: MenuWidget[] = buses.map(id => ({
    kind: "slider", id, text: labels[id], value: draft[id], step: 5,
  }));
  w.assert(w.ui.setMenu({
    width: 440, height: 480, pause: true,
    root: { kind: "panel", theme: "dark", child: {
      kind: "flex", gap: 8, weights: [4, 2, 7, 7, 7, 5, 5, 5],
      children: [
        { kind: "label", text: "Soundcheck", size: 30 },
        { kind: "label", text: hint, size: 14 },
        ...controls,
        { kind: "toggle", id: "preview", text: "Preview", value: draft.preview },
        { kind: "choice", id: "tone", text: "Tone", value: draft.tone, options: [
          { value: "chime", text: "Chime" }, { value: "bass", text: "Bass" },
        ] },
        { kind: "grid", columns: 3, gap: 8, children: [
          { kind: "button", id: "apply", text: "Apply" },
          { kind: "button", id: "reset", text: "Reset" },
          { kind: "button", id: "cancel", text: "Cancel" },
        ] },
      ],
    } },
  }), "Open audio settings");
}

export function onInit(w: WorldApi) {
  w.input.bindAction("settings", ["KeyP", "GamepadStart"]);
  saved = load(w);
  open(w, saved);
}

export function onFixedUpdate(w: WorldApi) {
  const action = w.ui.menuAction();
  const toggle = w.input.wasActionPressed("settings");
  if (!w.isPaused()) {
    if (toggle) open(w, saved);
  } else if (toggle || action?.id === "cancel") {
    for (const bus of buses) w.setAudioBusVolume(bus, saved[bus] / 100);
    w.ui.setMenu(null);
  } else if (action?.id === "apply") {
    if (w.settings.set(key, JSON.stringify(draft))) {
      saved = { ...draft };
      w.ui.setMenu(null);
    } else {
      open(w, draft, "Save failed. Retry or cancel.");
    }
  } else if (action?.id === "reset") {
    open(w, defaults);
  } else if (action?.kind === "toggle") {
    draft.preview = action.value;
  } else if (action?.kind === "select") {
    draft.tone = action.value === "bass" ? "bass" : "chime";
  } else if (action?.kind === "change") {
    const bus = buses.find(b => b === action.id);
    if (bus) {
      draft[bus] = action.value;
      w.setAudioBusVolume(bus, action.value / 100);
      if (draft.preview && w.tick - lastPreview >= 8) {
        if (bus === "sfx") w.playSound(draft.tone);
        else w.playMusic(draft.tone, 1, false);
        lastPreview = w.tick;
      }
    }
  }

  // Keep the regular HUD active underneath the native overlay.
  w.ui.text(0.5, 0.06, "AUDIO   /   01", 0.85, [0.31, 0.94, 0.82, 1], "center");
  if (!w.isPaused()) {
    buses.forEach((bus, index) => {
      const y = 0.35 + index * 0.12;
      w.ui.text(0.24, y, labels[bus], 0.95, [0.92, 0.97, 1, 1], "left");
      w.ui.bar(0.44, y, 0.32, 0.025, saved[bus] / 100,
        [0.09, 0.16, 0.22, 1], [0.31, 0.94, 0.82, 1]);
    });
    w.ui.text(0.5, 0.84, "P   /   Open settings", 0.8, [0.92, 0.97, 1, 1], "center");
  }
}

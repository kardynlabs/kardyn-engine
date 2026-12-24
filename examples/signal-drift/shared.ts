import type { MenuWidget, WorldApi } from "../../sdk/kardyn";

export const stations: [number, number][] = [
  [4.8, -2.7], [4.8, 2.7], [-4.8, 2.7], [-4.8, 0], [0, 0],
];
export const keys = {
  volume: "signal_drift_volume",
  contrast: "signal_drift_contrast",
  best: "signal_drift_best",
};

type Color = [number, number, number, number];
export const ice: Color = [0.92, 0.98, 1, 1];
export const mint: Color = [0.16, 1, 0.86, 1];
export const gold: Color = [1, 0.78, 0.18, 1];
export const coral: Color = [1, 0.24, 0.35, 1];

export function best(w: WorldApi): number {
  const value = Number(w.settings.get(keys.best));
  return Number.isSafeInteger(value) && value > 0 ? value : 0;
}

export function contrast(w: WorldApi): boolean {
  return w.settings.get(keys.contrast) === "on";
}

export function restoreVolume(w: WorldApi): number {
  const value = Number(w.settings.get(keys.volume) ?? "80");
  const volume = Number.isInteger(value) && value >= 0 && value <= 100 ? value : 80;
  w.setAudioBusVolume("master", volume / 100);
  return volume;
}

export function slider(value: number): MenuWidget {
  return { kind: "slider", id: "volume", text: "Master Volume", value, step: 5 };
}

export function menu(w: WorldApi, height: number, children: MenuWidget[]): void {
  w.assert(w.ui.setMenu({
    width: 360, height, pause: true,
    root: { kind: "panel", theme: contrast(w) ? "contrast" : "dark",
      child: { kind: "flex", gap: 8, children } },
  }), "Open Signal Drift menu");
}

export function centered(w: WorldApi, y: number, text: string, scale = 1, color = ice): void {
  w.ui.text(0.5, y, text, scale, color, "center");
}

// Keep the five relay lights outside the centered menu.
export function backdrop(w: WorldApi, heading: string, locked: boolean): void {
  const line: Color = [0.17, 0.56, 0.72, contrast(w) ? 0.42 : 0.2];
  for (let i = 1; i < 16; i++) w.ui.rect(i / 16, 0.2, 0.001, 0.6, line);
  for (let i = 2; i <= 8; i++) w.ui.rect(0.035, i / 10, 0.93, 0.0015, line);
  for (let i = 0; i < stations.length; i++) {
    const lit = locked || i === Math.floor(w.tick / 15) % stations.length;
    w.ui.rect(0.427 + i * 0.031, 0.048, 0.022, 0.008, lit ? gold : mint);
  }
  centered(w, 0.082, heading, 2.15, locked ? gold : ice);
}

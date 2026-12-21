import type { WorldApi } from "../../sdk/kardyn";

export function onInit(w: WorldApi) {
  for (let index = 0; index < 8; index++) {
    w.assert(w.setEmitter("lamp-" + index, {
      rate: 14, velocity: [0, 1.65, 0], spread: 0.45, lifetime: 1.1,
      sizeStart: 0.015, sizeEnd: 0, gravityScale: 0.08,
      colorStart: [3, 1.1, 0.26, 1], colorEnd: [1, 0.18, 0.07, 0],
      profile: {
        coneDeg: 13, drag: 0.6, wind: [0.5, 0, 0],
        sizeCurve: [{ at: 0.22, value: 0.027 }],
        colorCurve: [{ at: 0.45, value: [2.2, 0.62, 0.15, 0.85] }],
      },
    }), "Invalid vent emitter");
  }
  const floor = w.raycast(0, 5, 0, 0, -1, 0, 10);
  w.assert(floor?.entity === "ridge" && floor.point.y < 0, "Expected a submerged crater floor");
}

export function onFixedUpdate(w: WorldApi) {
  const t = w.elapsedSecs;
  w.setPosition("probe", Math.sin(1.5 * t) * 0.6, 1.6 + Math.sin(3 * t) * 0.17, 0);
}

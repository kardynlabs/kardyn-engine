import type { WorldApi } from "../../sdk/kardyn";

let reacted = false;
let pulses = 0;
export function onInit(w: WorldApi) {
  const feet = ["L", "R"].map(side => ({
    root: "hip" + side, mid: "knee" + side, tip: "ankle" + side,
    pole: [0, -0.4, -1] as [number, number, number],
    ground: { above: 0.35, below: 0.3, offset: 0.12, layers: 2 },
  }));
  w.assert(w.setIK("courier", feet), "Invalid foot chains");
  w.assert(w.setAnimationMix("courier", {
    tree: { value: 0.2, points: [{ at: 0, clip: "idle" }, { at: 1, clip: "walk" }] },
    layers: [{ clip: "strike", bones: ["shoulderR"], descendants: true, weight: 0.35 }],
  }), "Invalid guard pose");
  w.assert(w.setAnimationMotion("courier", {
    clips: { flinch: { events: [{ name: "flash", time: 0.05 }] } },
  }), "Invalid reaction cue");
  w.assert(w.impacts.watch("courier", { minSpeed: 4, recoveryTicks: 24, parameter: "hit" }),
    "Expected a solid body with the hit parameter");
}

export function onAfterFixedUpdate(w: WorldApi) {
  const hit = w.impacts.get("courier");
  if (hit?.tick === w.tick) {
    w.assert(hit.other === "ball" && hit.speed > 8 && hit.normal[0] > 0.99, "Unexpected impact");
    w.assert(w.animationState("courier") === "brace", "Delayed reaction");
    reacted = true;
  }
  for (const event of w.animationEvents("courier")) {
    if (event.name !== "flash" || !hit) continue;
    pulses++;
    w.spawnParticles({
      position: hit.point, count: 16, lifetime: 0.22, size: 0.025,
      color: [3, 1, 0.14, 1], gravityScale: 0, spread: 1.8,
    });
  }
  if (w.tick === 70) {
    w.assert(pulses === 1, "Expected one flash from the flinch clip");
    w.assert(reacted && !hit && w.animationState("courier") === "idle", "Expected recovery");
  }
}

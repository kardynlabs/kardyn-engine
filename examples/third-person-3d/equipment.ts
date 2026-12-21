import type { WorldApi } from "../../sdk/kardyn";

const items = {
  pulse: { slot: "hand", modifiers: { damage: 1 } },
  vest: { slot: "armor", modifiers: { jump: 1 } },
};
const slot = "beacon-kit";
let open = false;
let unsaved = false;
let hint = "";
let ticks = 0;
let powered = false;
let armored = false;
let packed = false;
let capacityLabel = "";
export let jumpSpeed = 7;
export let damage = 1;

export function idleGlow(w: WorldApi) {
  if (powered) w.setEmissive("gauntlet", 2, 0.36, 0.02);
  else w.setEmissive("gauntlet", 0.02, 0.25, 0.3);
}

function refresh(w: WorldApi) {
  const kit = w.inventory.inspect("courier")!;
  capacityLabel = "PACK   " + kit.stacks.length + " / " + kit.capacity;
  powered = kit.equipped.hand === "pulse";
  armored = kit.equipped.armor === "vest";
  jumpSpeed = 7 + (kit.modifiers.jump ?? 0);
  damage = 1 + (kit.modifiers.damage ?? 0);
  packed = w.inventory.count("courier", "pulse") > 0;
  const size = powered ? 1.7 : 1;
  w.setScale("gauntlet", size, size, size);
  idleGlow(w);
  const drop = w.state.get<number[]>("drop");
  const [x, y, z] = Array.isArray(drop) && drop.length === 3 && drop.every(Number.isFinite)
    ? drop : [1.1, 0.72, 5.25];
  w.setPosition("pulse", x, packed || powered ? -50 : y, z);
}

export function initKit(w: WorldApi) {
  const bag = w.inventory;
  w.assert(bag.configure("courier", { capacity: 2, items }) &&
    bag.configure("ground", { capacity: 1, items: { pulse: items.pulse } }), "Invalid kit catalog");
  if (!w.isTest && !w.hasReplay) {
    const status = w.loadSlotStatus(slot);
    if (status === "invalid" || status === "unavailable") w.state.set("kitReadFailed", true);
  }
  if (!w.state.get("kit")) {
    bag.add("ground", "pulse");
    bag.add("courier", "vest");
    w.state.set("kit", true);
  }
  refresh(w);
}

export function updateKit(w: WorldApi, idle: boolean) {
  // A script reload keeps the native bag and skips onInit.
  if (!capacityLabel) refresh(w);
  const input = w.input;
  if (input.wasKeyPressed("KeyI")) open = !open;
  const bag = w.inventory;
  let changed = false;
  if (input.wasKeyPressed("KeyG")) {
    const target = w.interactionTarget("courier", { range: 2, halfAngleDeg: 180, tag: "pickup" });
    changed = !!target && bag.transfer("ground", "courier", "pulse");
    hint = packed || powered ? "Pulse already collected" : "Move closer to the orange cube";
  } else if (input.wasKeyPressed("KeyH")) {
    changed = idle && (powered ? bag.unequip("courier", "hand") : bag.equip("courier", "hand", "pulse"));
    hint = idle ? "G   Pick up the pulse first" : "Finish the strike first";
  } else if (input.wasKeyPressed("KeyV")) {
    hint = "No space for the vest";
    changed = armored ? bag.unequip("courier", "armor") : bag.equip("courier", "armor", "vest");
  } else if (input.wasKeyPressed("KeyX")) {
    changed = bag.transfer("courier", "ground", "pulse");
    if (changed) {
      const p = w.getEntity("courier")!.position;
      w.state.set("drop", [p.x, p.y, p.z]);
    }
    hint = powered ? "H   Unequip before dropping" : "No pulse in pack";
  } else return;
  ticks = changed ? 0 : 80;
  if (changed) {
    refresh(w);
    open = true;
    unsaved = !w.isTest && !w.hasReplay && (w.state.get("kitReadFailed") === true || !w.saveSlot(slot));
  }
}

export function showKit(w: WorldApi) {
  const ui = w.ui;
  const white: [number, number, number, number] = [0.94, 0.97, 1, 1];
  const cyan: [number, number, number, number] = [0.32, 1, 0.92, 1];
  const label = powered ? "PULSE   /   " + damage + " DMG" : packed ? "H   EQUIP PULSE" : "G   PICK UP PULSE";
  ui.rect(0.035, 0.13, 0.246, open ? 0.216 : 0.049, [0.012, 0.033, 0.059, 0.91]);
  ui.text(0.05, 0.143, "I   KIT       " + label, 0.62, cyan);
  if (open) {
    ui.rect(0.05, 0.18, 0.214, 0.003, [0.17, 0.39, 0.44, 1]);
    ui.text(0.05, 0.196, powered ? "H   Remove pulse" : packed ? "H   Equip pulse" : "Hand   /   Empty", 0.62, white);
    ui.text(0.05, 0.232, armored ? "V   Remove lift vest" : "V   Lift vest   +1 jump", 0.62, white);
    ui.text(0.05, 0.268, packed ? "X   Drop pulse" : powered ? "Jump speed   /   " + jumpSpeed : "G   Pick up pulse", 0.62, white);
    ui.text(0.05, 0.304, capacityLabel, 0.59, cyan);
  }
  if (unsaved || ticks > 0) {
    ui.text(0.5, 0.84, unsaved ? "Could not save kit" : hint, 0.72, [1, 0.76, 0.42, 1], "center");
    if (ticks > 0) ticks--;
  }
}

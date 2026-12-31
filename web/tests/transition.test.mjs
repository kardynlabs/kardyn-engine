import test from "node:test";
import assert from "node:assert/strict";
import { Player } from "../kardyn.js";

const base = new URL("https://example.org/game/");
const scene = () => ({
  scene: {
    name: "start",
    mode: "2d",
    fixed_dt: 1 / 60,
    gravity: [0, 0, 0],
    scenes: ["next.toml", "other.toml"],
  },
  entities: [],
  scripts: [],
  audio: [],
});
const make = () => new Player(scene(), { width: 320, height: 240 }, base);

test("an init transition runs one complete source tick and stops catch-up", async (t) => {
  const source = make();
  const trace = [];
  source.hooks.push({
    onInit(w) {
      trace.push(["init", w.tick]);
      assert.ok(w.loadScene("next.toml"));
    },
    onFixedUpdate(w) { trace.push(["fixed", w.tick]); },
    onAfterFixedUpdate(w) { trace.push(["after", w.tick]); },
  });
  await source.load();
  assert.ok(!source.nextScene);
  assert.equal(source.advanceFrame(source.dt / 2), 0);
  assert.ok(!source.nextScene);
  assert.equal(source.advanceFrame(source.dt * 5), 1);
  assert.deepEqual(trace, [["init", 0], ["fixed", 1], ["after", 1]]);
  assert.equal(source.nextScene.href, new URL("assets/next.json", base).href);
  assert.equal(source.advanceFrame(source.dt), 0);
  const destination = scene();
  destination.scripts.push({
    path: "data:text/javascript," + encodeURIComponent(`
      export function onInit(w) {
        w.assert(w.tick === 1, "destination activation tick");
        w.loadScene("other.toml");
      }
    `),
  });
  t.mock.method(globalThis, "fetch", async () => Response.json(destination));
  const next = await source.transition(source.nextScene);
  assert.ok(!next.nextScene);
  assert.equal(next.advanceFrame(next.dt * 4), 1);
  assert.equal(next.tick, 2);
  assert.equal(next.nextScene.href, new URL("assets/other.json", base).href);
});

test("a fixed hook can replace a transition requested in init", async () => {
  const source = make();
  source.hooks.push({
    onInit(w) { w.loadScene("next.toml"); },
    onFixedUpdate(w) { w.loadScene("other.toml"); },
  });
  await source.load();
  source.step();
  assert.equal(source.nextScene.href, new URL("assets/other.json", base).href);
});

for (const editing of [false, true]) {
  test(`scene transition preserves ${editing ? "captured" : "held"} buttons without a second press`, async (t) => {
    const original = Object.getOwnPropertyDescriptor(globalThis, "navigator");
    t.after(() => {
      if (original) Object.defineProperty(globalThis, "navigator", original);
      else delete globalThis.navigator;
    });
    let down = true;
    Object.defineProperty(globalThis, "navigator", {
      configurable: true,
      value: { getGamepads: () => [{ buttons: [Number(down)] }] },
    });
    const source = make();
    await source.load();
    if (editing) assert.ok(source.world.ui.setMenu({
      width: 320, height: 240, pause: false,
      root: { kind: "input", id: "name", text: "Name", value: "", maxLength: 10 },
    }));
    source.down.add("KeyD");
    source.down.add("MouseLeft");
    const keys = ["KeyD", "MouseLeft", "GamepadSouth"];
    source.hooks.push({
      onFixedUpdate({ input }) {
        for (const key of keys) assert.equal(input.wasKeyPressed(key), !editing, key);
      },
    });
    source.step();
    const destination = scene();
    destination.scripts.push({
      path: "data:text/javascript," + encodeURIComponent(`
        export function onInit(w) {
          for (const key of ${JSON.stringify(keys)}) {
            w.assert(w.input.isKeyDown(key) === ${!editing}, "init held " + key);
            w.assert(!w.input.wasKeyPressed(key), "init press " + key);
          }
        }
      `),
    });
    t.mock.method(globalThis, "fetch", async () => Response.json(destination));
    assert.ok(source.world.loadScene("next.toml"));
    const next = await source.transition(source.nextScene);
    next.hooks.push({
      onFixedUpdate({ input, tick }) {
        for (const key of keys) {
          assert.equal(input.isKeyDown(key), (tick === 2 && !editing) || tick === 4, key);
          assert.equal(input.wasKeyPressed(key), tick === 4, key);
          assert.equal(input.wasKeyReleased(key), tick === 3 && !editing, key);
        }
      },
    });
    next.step();
    down = false;
    next.down.clear();
    next.step();
    down = true;
    next.down.add("KeyD");
    next.down.add("MouseLeft");
    next.step();
  });
}

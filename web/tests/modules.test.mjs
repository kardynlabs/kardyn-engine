import assert from "node:assert/strict";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, sep } from "node:path";
import { pathToFileURL } from "node:url";
import test from "node:test";
import { Player } from "../kardyn.js";

test("a scene shares cyclic imports across entries and resets them on restart", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "kardyn-modules-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const base = pathToFileURL(dir + sep);
  const shared = new URL("shared.mjs", base);
  await writeFile(shared, `
    import { step } from "./bridge.mjs";
    let count = 0;
    export function next() { return count += step; }
  `);
  await writeFile(new URL("bridge.mjs", base), `
    export { next } from "./shared.mjs";
    export const step = 1;
  `);
  for (const name of ["shared", "bridge"]) {
    await writeFile(new URL(name + "-entry.mjs", base), `
      import { next } from "./${name}.mjs";
      export function onInit(w) { w.state.set("${name}", next()); }
    `);
  }
  const create = () => new Player({
    scene: { name: "test", mode: "2d", fixed_dt: 1 / 60, gravity: [0, 0, 0] },
    entities: [],
    asset_base: "./",
    isolate_modules: true,
    scripts: [{ path: "shared-entry.mjs" }, { path: "bridge-entry.mjs" }],
  }, { width: 320, height: 240 }, base);
  const run = async () => {
    const p = create();
    try {
      await p.load("same-run-id");
      assert.equal(p.world.state.get("shared"), 1);
      assert.equal(p.world.state.get("bridge"), 2);
    } finally {
      p.dispose();
    }
  };
  await Promise.all([run(), run()]);
  const failed = create();
  failed.scene.scripts.push({ path: "missing.mjs" });
  await assert.rejects(failed.load(), { code: "ERR_MODULE_NOT_FOUND" });
  failed.dispose();
  await run();
  assert.equal((await import(shared)).next(), 1);
});

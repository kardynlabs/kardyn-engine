import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { parseGltfRig, loadGltfRig, createAnimationSystem } from "../animation.mjs";

const armURL = new URL("../../examples/animated-3d/assets/robot_arm.gltf", import.meta.url);
const courierURL = new URL("../../examples/third-person-3d/assets/courier.glb", import.meta.url);
const fileFetch = async (url) => ({
  ok: true,
  arrayBuffer: async () => {
    const b = await readFile(fileURLToPath(url));
    return b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength);
  },
});
const arm = await loadGltfRig(armURL, fileFetch);
const courier = await loadGltfRig(courierURL, fileFetch);
const distance = (a, b) => Math.hypot(...a.map((v, i) => v - b[i]));
const near = (a, b, epsilon = 1e-5) => assert.ok(distance(a, b) < epsilon, `${a} != ${b}`);
function setup(rig = arm, animation = { clip: "wave", looping: true }) {
  const actor = {
    name: "actor",
    render: { mesh: "actor.gltf" },
    transform: { position: [0, 0, 0], rotation_deg: [0, 0, 0], scale: [1, 1, 1] },
    animation,
  };
  const player = { entities: new Map([["actor", actor]]) };
  const system = createAnimationSystem(player);
  system.registerRig("actor.gltf", rig);
  system.step(0);
  return { actor, player, system, api: system.api };
}
const points = (actor) => actor.skinnedTriangles.flatMap((t) => t.points.flat());
const maxDiff = (a, b) => Math.max(...a.map((v, i) => Math.abs(v - b[i])));
const pos = (system, bone) => system.getBoneWorldTransform("actor", bone).position;

test("real glTF and GLB parse rigs, animation channels, skin weights and material data", () => {
  assert.equal(arm.skins.length, 1);
  assert.deepEqual(
    arm.animations.map((a) => a.name),
    ["wave", "salute"],
  );
  assert.ok(arm.primitives.some((p) => p.joints && p.weights && p.normals));
  assert.equal(arm.skins[0].inverseBindMatrices.length, 3);
  assert.ok(courier.animations.some((a) => a.name === "strike"));
  assert.ok(courier.primitives.length > 10);
  assert.ok(courier.nodes.some((n) => n.name === "fistR"));
});

test("parse accepts fetched JSON and supplied buffers without downloading again", async () => {
  let count = 0;
  const reused = await parseGltfRig(arm.gltf, (uri, index) => {
    count++;
    return arm.buffers[index];
  });
  assert.equal(count, arm.buffers.length);
  assert.deepEqual(reused.animations, arm.animations);
  assert.deepEqual(reused.primitives, arm.primitives);
});

test("both real assets deform across ticks and publish renderer triangles", () => {
  for (const [rig, clip] of [
    [arm, "wave"],
    [courier, "walk"],
  ]) {
    const { actor, player, system } = setup(rig, { clip });
    const before = points(actor);
    system.step(0.25);
    const after = points(actor);
    assert.ok(maxDiff(before, after) > 1e-3);
    assert.equal(player.skinnedMeshes.get("actor"), actor.skinnedTriangles);
    for (const triangle of actor.skinnedTriangles) {
      assert.equal(triangle.points.length, 3);
      assert.equal(triangle.normals.length, 3);
      assert.ok(triangle.points.flat().every(Number.isFinite));
      for (const n of triangle.normals)
        assert.ok(Math.abs(Math.hypot(...n) - 1) < 1e-5 || Math.hypot(...n) === 0);
      assert.equal(triangle.color.length, 4);
    }
  }
});

test("playback pause, speed, nonlooping clamp and detached debug state", () => {
  const { system, api, actor } = setup();
  assert.equal(api.setAnimation("actor", { speed: 2 }), true);
  system.step(0.25);
  assert.equal(system.getAnimationState("actor").time, 0.5);
  api.setAnimation("actor", { playing: false });
  const before = points(actor);
  system.step(1);
  assert.deepEqual(points(actor), before);
  const duration = system.getAnimationState("actor").duration;
  api.setAnimation("actor", { playing: true, looping: false });
  system.step(100);
  assert.equal(system.getAnimationState("actor").time, duration);
  assert.equal(api.animationState("actor"), null);
  assert.equal(api.setAnimation("actor", { clip: "missing" }), false);
  assert.equal(api.setAnimation("actor", { speed: NaN }), false);
  assert.equal(api.setAnimation("missing", { clip: "wave" }), false);
  const debug = system.getAnimationState("actor");
  debug.parameters.test = true;
  assert.deepEqual(system.getAnimationState("actor").parameters, {});
});

test("crossfade preserves visible pose at switch and when interrupted", () => {
  const { system, api, actor } = setup();
  system.step(0.35);
  const outgoing = points(actor);
  assert.ok(api.playAnimation("actor", { clip: "salute", resetTime: true, blendDuration: 1 }));
  system.step(0);
  near(points(actor), outgoing);
  system.step(0.25);
  const visible = points(actor);
  assert.ok(maxDiff(outgoing, visible) > 1e-3);
  api.playAnimation("actor", { clip: "wave", resetTime: true, blendDuration: 0.5 });
  system.step(0);
  near(points(actor), visible);
  system.step(0.5);
  const reference = setup(arm, { clip: "wave", time: 0.5 });
  near(points(actor), points(reference.actor));
});

test("1D tree synchronizes clips by phase, interpolates, and clamps thresholds", () => {
  const { system, api, actor } = setup();
  system.step(0.3);
  const tree = {
    value: 0,
    points: [
      { at: 0, clip: "wave" },
      { at: 2, clip: "salute" },
    ],
  };
  assert.ok(api.setAnimationMix("actor", { tree }));
  system.step(0);
  const left = points(actor);
  api.setAnimationBlendValue("actor", 2);
  system.step(0);
  const right = points(actor);
  assert.ok(maxDiff(left, right) > 1e-3);
  api.setAnimationBlendValue("actor", 1);
  system.step(0);
  const middle = points(actor);
  assert.ok(maxDiff(left, middle) > 1e-3 && maxDiff(right, middle) > 1e-3);
  api.setAnimationBlendValue("actor", -100);
  system.step(0);
  near(points(actor), left);
  api.setAnimationBlendValue("actor", 100);
  system.step(0);
  near(points(actor), right);
  assert.equal(
    api.setAnimationMix("actor", {
      tree: {
        ...tree,
        points: [
          { at: 0, clip: "wave" },
          { at: 0, clip: "salute" },
        ],
      },
    }),
    false,
  );
  assert.equal(api.setAnimationBlendValue("actor", Infinity), false);
});

test("courier masked override changes right hand while preserving left ankle", () => {
  const { system, api } = setup(courier, { clip: "walk", time: 0.2, playing: false });
  const hand = pos(system, "fistR"),
    ankle = pos(system, "ankleL");
  assert.ok(
    api.setAnimationMix("actor", {
      layers: [
        {
          clip: "strike",
          bones: ["shoulderR"],
          descendants: true,
          weight: 1,
          speed: 0,
          offset: 0.3,
          looping: false,
        },
      ],
    }),
  );
  system.step(0);
  assert.ok(distance(hand, pos(system, "fistR")) > 1e-3);
  near(ankle, pos(system, "ankleL"));
  assert.ok(api.setAnimationLayerWeight("actor", 0, 0));
  system.step(0);
  near(hand, pos(system, "fistR"));
  assert.equal(api.setAnimationLayerWeight("actor", 0, 1.1), false);
  assert.equal(
    api.setAnimationMix("actor", { layers: [{ clip: "strike", bones: ["absent"], weight: 1 }] }),
    false,
  );
  assert.ok(api.setAnimationMix("actor", null));
});

test("machine parameters choose clips, return SDK state strings and manual clips take over", () => {
  const animation = {
    machine: {
      initial: "idle",
      parameters: { speed: 0, grounded: true },
      blend_duration: 0.1,
      states: { idle: { clip: "idle" }, walk: { clip: "walk" } },
      transitions: [{ to: "walk", when: { speed: { min: 0.1 } } }, { to: "idle" }],
    },
  };
  const { system, api } = setup(courier, animation);
  assert.equal(api.animationState("actor"), "idle");
  assert.ok(api.setAnimationParameter("actor", "speed", 1));
  system.step(0.1);
  assert.equal(api.animationState("actor"), "walk");
  assert.equal(system.getAnimationState("actor").clip, "walk");
  assert.equal(api.setAnimationParameter("actor", "speed", true), false);
  assert.equal(api.setAnimationParameter("actor", "missing", 1), false);
  assert.ok(api.setAnimationParameter("actor", "speed", 0));
  system.step(0.1);
  assert.equal(api.animationState("actor"), "idle");
  api.setAnimation("actor", { clip: "run" });
  assert.equal(api.animationState("actor"), null);
});

test("events and markers fire chronologically over (previous, current], including loop crossings", () => {
  const { system, api } = setup();
  const duration = system.getAnimationState("actor").duration;
  assert.ok(
    api.setAnimationMotion("actor", {
      clips: {
        wave: {
          events: [
            { name: "late", time: duration },
            { name: "early", time: 0.2 },
          ],
          markers: [
            { name: "start", time: 0 },
            { name: "middle", time: 0.5 },
          ],
        },
      },
    }),
  );
  system.step(0.2);
  assert.deepEqual(
    api.animationEvents("actor").map((c) => c.name),
    ["early"],
  );
  system.step(0.3);
  assert.deepEqual(
    api.animationEvents("actor").map((c) => c.name),
    ["middle"],
  );
  system.step(duration - 0.5 + 0.21);
  assert.deepEqual(
    api.animationEvents("actor").map((c) => c.name),
    ["late", "start", "early"],
  );
  const events = api.animationEvents("actor");
  events[0].name = "changed";
  assert.equal(api.animationEvents("actor")[0].name, "late");
  system.step(0);
  assert.deepEqual(api.animationEvents("actor"), []);
  assert.ok(api.setAnimationMotion("actor", null));
  assert.equal(api.rootMotion("actor"), null);
});

test("root motion extracts continuous translation across loops, rotates and scales world movement", () => {
  // The shipped robot has rotation clips; add a root translation track to that real rig.
  const rig = copyRig(arm),
    clip = rig.animations[0],
    d = clip.duration;
  clip.channels.push({
    node: 1,
    path: "translation",
    times: [0, d],
    values: [
      [0, 0, 0],
      [2, 1, 0],
    ],
    interpolation: "LINEAR",
  });
  const { system, api, actor } = setup(rig);
  actor.transform.rotation_deg = [0, 90, 0];
  actor.transform.scale = [2, 2, 2];
  assert.ok(api.setAnimationMotion("actor", { root: { node: "BaseJoint" } }));
  system.step(d * 1.5);
  near(api.rootMotion("actor"), [0, 0, -6]);
  near(actor.transform.position, [0, 0, -6]);
  near(pos(system, "BaseJoint"), [0, 1, -6]);
  assert.ok(api.setAnimationMotion("actor", { root: { node: "BaseJoint", vertical: true } }));
  system.step(d * 0.5);
  near(api.rootMotion("actor"), [0, 1, -2]);
  assert.equal(api.setAnimationMotion("actor", { root: { node: "ShoulderJoint" } }), false);
});
function copyRig(rig) {
  return structuredClone(rig);
}

test("two-bone IK reaches targets, maintains lengths, weights and finite unreachable poses", () => {
  const { system, api } = setup(arm, { clip: "wave", playing: false, time: 0.25 });
  const initial = pos(system, "ElbowJoint");
  const chain = {
    root: "BaseJoint",
    mid: "ShoulderJoint",
    tip: "ElbowJoint",
    pole: [0, 0, 1],
    target: [1, 0.75, 0],
    weight: 1,
  };
  assert.ok(api.setIK("actor", [chain]));
  system.step(0);
  near(pos(system, "ElbowJoint"), chain.target);
  assert.ok(
    Math.abs(distance(pos(system, "BaseJoint"), pos(system, "ShoulderJoint")) - 0.42) < 1e-5,
  );
  assert.ok(
    Math.abs(distance(pos(system, "ShoulderJoint"), pos(system, "ElbowJoint")) - 1.3) < 1e-5,
  );
  assert.ok(pos(system, "ShoulderJoint")[2] > 0);
  api.setIK("actor", [{ ...chain, weight: 0 }]);
  system.step(0);
  near(initial, pos(system, "ElbowJoint"));
  api.setIK("actor", [{ ...chain, target: [100, 100, 100] }]);
  system.step(0);
  assert.ok(pos(system, "ElbowJoint").every(Number.isFinite));
  assert.equal(api.setIK("actor", [chain, chain]), false);
  assert.equal(api.setIK("actor", [{ ...chain, mid: "absent" }]), false);
  assert.ok(api.setIK("actor", []));
});

test("ground IK invokes callback and uses contact in actor model space", () => {
  const { system, api, player } = setup(arm, { clip: "wave", playing: false });
  let probe;
  player.animationRaycast = (...args) => {
    probe = args;
    return { point: [1, 0.75, 0], normal: [0, 1, 0] };
  };
  assert.ok(
    api.setIK("actor", [
      {
        root: "BaseJoint",
        mid: "ShoulderJoint",
        tip: "ElbowJoint",
        pole: [0, 0, 1],
        ground: { above: 2, below: 2, offset: 0, align: true },
      },
    ]),
  );
  system.step(0);
  assert.ok(probe);
  assert.equal(probe[2], 4);
  assert.equal(probe[3], "actor");
  near(pos(system, "ElbowJoint"), [1, 0.75, 0]);
});

test("bone lookup includes entity hierarchy, model scale, and current mixed pose", () => {
  const { system, player, actor } = setup();
  actor.transform.position = [2, 3, 4];
  actor.transform.scale = [2, 2, 2];
  actor.parent = "parent";
  player.entities.set("parent", {
    name: "parent",
    transform: { position: [5, 0, 0], rotation_deg: [0, 0, 90], scale: [1, 1, 1] },
  });
  const bone = system.getBoneWorldTransform("actor", "ShoulderJoint");
  near(bone.position, [5 - (3 + 0.84), 2, 4]);
  assert.equal(bone.matrix.length, 16);
  near(bone.scale, [2, 2, 2]);
  assert.equal(system.getBoneWorldTransform("actor", "missing"), null);
  assert.equal(system.getBoneWorldTransform("missing", "ShoulderJoint"), null);
  player.entities.delete("actor");
  system.step(0);
  assert.equal(player.skinnedMeshes.has("actor"), false);
});

test("STEP and CUBICSPLINE channels parse and evaluate, including quaternion normalization", async () => {
  const gltf = structuredClone(arm.gltf),
    bufferIndex = gltf.buffers.length;
  const data = new Float32Array([0, 1, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0]);
  gltf.buffers.push({ byteLength: data.byteLength });
  const bv = gltf.bufferViews.length,
    ac = gltf.accessors.length;
  gltf.bufferViews.push(
    { buffer: bufferIndex, byteOffset: 0, byteLength: 8 },
    { buffer: bufferIndex, byteOffset: 8, byteLength: 72 },
  );
  gltf.accessors.push(
    { bufferView: bv, componentType: 5126, count: 2, type: "SCALAR" },
    { bufferView: bv + 1, componentType: 5126, count: 6, type: "VEC3" },
  );
  gltf.animations.push({
    name: "cubic",
    samplers: [{ input: ac, output: ac + 1, interpolation: "CUBICSPLINE" }],
    channels: [{ sampler: 0, target: { node: 1, path: "translation" } }],
  });
  const rig = await parseGltfRig(gltf, (_, i) => (i === bufferIndex ? data : arm.buffers[i]));
  const { system } = setup(rig, { clip: "cubic", time: 0.5, playing: false });
  // Hermite with a two-unit outgoing tangent and zero incoming tangent.
  near(pos(system, "BaseJoint"), [2.25, 0, 0]);
  const step = copyRig(rig);
  step.animations.at(-1).channels[0] = {
    ...step.animations.at(-1).channels[0],
    interpolation: "STEP",
    values: [
      [1, 0, 0],
      [4, 0, 0],
    ],
  };
  const held = setup(step, { clip: "cubic", time: 0.5, playing: false });
  near(pos(held.system, "BaseJoint"), [1, 0, 0]);
  step.animations.at(-1).channels[0] = {
    node: 1,
    path: "rotation",
    times: [0, 1],
    interpolation: "CUBICSPLINE",
    values: [
      [0, 0, 0, 0],
      [0, 0, 0, 1],
      [0, 0, 0, 0],
      [0, 0, 0, 0],
      [0, 0, 1, 0],
      [0, 0, 0, 0],
    ],
  };
  const rotated = setup(step, { clip: "cubic", time: 0.5, playing: false });
  assert.ok(
    Math.abs(
      Math.hypot(...rotated.system.getBoneWorldTransform("actor", "BaseJoint").rotation) - 1,
    ) < 1e-6,
  );
});

test("loader handles strided normalized weights/colors and sparse attributes", async () => {
  const gltf = structuredClone(arm.gltf),
    bi = gltf.buffers.length,
    bv = gltf.bufferViews.length,
    ac = gltf.accessors.length;
  // Three interleaved normalized weight/color tuples and a sparse position replacement.
  const data = new Uint8Array(44),
    view = new DataView(data.buffer);
  for (let i = 0; i < 3; i++) data.set([255, 0, 0, 0, 128, 255, 0, 255], i * 8);
  data[24] = 1;
  view.setFloat32(28, 7, true);
  view.setFloat32(32, 8, true);
  view.setFloat32(36, 9, true);
  gltf.buffers.push({ byteLength: data.length });
  gltf.bufferViews.push(
    { buffer: bi, byteOffset: 0, byteLength: 24, byteStride: 8 },
    { buffer: bi, byteOffset: 24, byteLength: 1 },
    { buffer: bi, byteOffset: 28, byteLength: 12 },
  );
  gltf.accessors.push(
    { bufferView: bv, componentType: 5121, normalized: true, count: 3, type: "VEC4" },
    {
      bufferView: bv,
      byteOffset: 4,
      componentType: 5121,
      normalized: true,
      count: 3,
      type: "VEC4",
    },
    {
      componentType: 5126,
      count: 3,
      type: "VEC3",
      sparse: {
        count: 1,
        indices: { bufferView: bv + 1, componentType: 5121 },
        values: { bufferView: bv + 2 },
      },
    },
  );
  const primitive = gltf.meshes[0].primitives[0];
  primitive.attributes.WEIGHTS_0 = ac;
  primitive.attributes.COLOR_0 = ac + 1;
  primitive.attributes.POSITION = ac + 2;
  delete primitive.indices;
  const rig = await parseGltfRig(gltf, (_, i) => (i === bi ? data : arm.buffers[i]));
  assert.deepEqual(rig.primitives[0].weights[0], [1, 0, 0, 0]);
  near(rig.primitives[0].colors[0], [128 / 255, 1, 0, 1]);
  assert.deepEqual(rig.primitives[0].positions, [
    [0, 0, 0],
    [7, 8, 9],
    [0, 0, 0],
  ]);
});

test("matrix-authored nodes preserve their rest transform", async () => {
  const gltf = structuredClone(arm.gltf);
  delete gltf.nodes[1].translation;
  gltf.nodes[1].matrix = [0, 2, 0, 0, -3, 0, 0, 0, 0, 0, 4, 0, 5, 6, 7, 1];
  const rig = await parseGltfRig(gltf, (_, i) => arm.buffers[i]);
  const { system } = setup(rig, { clip: "wave", playing: false });
  near(pos(system, "BaseJoint"), [5, 6, 7]);
  near(pos(system, "ShoulderJoint"), [5 - 1.26, 6, 7]);
  near(system.getBoneWorldTransform("actor", "BaseJoint").scale, [2, 3, 4]);
});

test("ground probe also accepts SDK Vec3 objects from player.raycast", () => {
  const { system, api, player } = setup(arm, { clip: "wave", playing: false });
  player.raycast = () => ({ point: { x: 1, y: 0.75, z: 0 }, normal: { x: 0, y: 1, z: 0 } });
  assert.ok(
    api.setIK("actor", [
      {
        root: "BaseJoint",
        mid: "ShoulderJoint",
        tip: "ElbowJoint",
        pole: [0, 0, 1],
        ground: { above: 2, below: 2, align: true },
      },
    ]),
  );
  system.step(0);
  near(pos(system, "ElbowJoint"), [1, 0.75, 0]);
});

test("malformed GLB headers, truncated buffers and cyclic rigs reject", async () => {
  const bad = new Uint32Array([0x46546c67, 1, 12]);
  await assert.rejects(parseGltfRig(bad), /Invalid GLB/);
  await assert.rejects(
    parseGltfRig(arm.gltf, () => new ArrayBuffer(0)),
    /Truncated glTF buffer/,
  );
  const gltf = structuredClone(arm.gltf);
  gltf.nodes[3].children = [1];
  await assert.rejects(
    parseGltfRig(gltf, (_, i) => arm.buffers[i]),
    /Cyclic/,
  );
});

test("a paused tick clears motion feedback without advancing playback", () => {
  const { system, api } = setup();
  assert.ok(api.setAnimationMotion("actor", {
    clips: { wave: { events: [{ name: "beat", time: 0.1 }] } },
  }));
  system.step(0.2);
  assert.equal(api.animationEvents("actor").length, 1);
  const before = system.getAnimationState("actor");
  system.clearFeedback();
  assert.deepEqual(system.getAnimationState("actor"), before);
  assert.deepEqual(api.animationEvents("actor"), []);
  assert.deepEqual(api.rootMotion("actor"), [0, 0, 0]);
});

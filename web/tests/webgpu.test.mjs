import test from "node:test";
import assert from "node:assert/strict";
import { Player, MeshRenderer, initMeshRenderer } from "../kardyn.js";
import {
  WEBGPU_SHADER_SOURCE,
  VERTEX_FLOATS,
  SCENE_UNIFORM_FLOATS,
  SCENE_UNIFORM_BYTES,
  DRAW_UNIFORM_BYTES,
  GPU_BUFFER_USAGE,
  GPU_TEXTURE_USAGE,
  alignUp,
  packMeshBatches,
  repackBatchVertices,
  selectRendererPreference,
  writeSceneUniforms,
  writeDrawUniforms,
  createWebGPUMeshRenderer,
} from "../webgpu.mjs";

const makeTransform = (position = [0, 0, 0], rotation = [0, 0, 0], scale = [1, 1, 1]) => ({
  position: [...position],
  rotation_deg: [...rotation],
  scale: [...scale],
});

const makeScene = (entities = [], mode = "3d", extra = {}) => ({
  scene: {
    name: "webgpu-test",
    mode,
    fixed_dt: 1 / 60,
    gravity: [0, -10, 0],
    seed: 7,
    background: [0.05, 0.08, 0.12, 1],
    scenes: [],
    ...(extra.scene || {}),
  },
  camera: extra.camera || {
    position: [0, 2, 6],
    target: [0, 0, 0],
    fov_deg: 50,
  },
  lighting: extra.lighting || { direction: [-0.4, -1, -0.5] },
  lights: extra.lights || [],
  entities,
  scripts: [],
  audio: [],
});

function makeTriangle(p0, p1, p2, extra = {}) {
  return {
    points: [p0, p1, p2],
    color: extra.color || [0.8, 0.4, 0.2, 1],
    uv: extra.uv || [
      [0, 0],
      [1, 0],
      [0, 1],
    ],
    texture: extra.texture || null,
    ...(extra.normals ? { normals: extra.normals } : {}),
    ...(extra.vertexIndices ? { vertexIndices: extra.vertexIndices } : {}),
  };
}

function createFake2DCanvas() {
  const calls = [];
  const ctx = {
    clearRect: (...args) => calls.push(["clearRect", args]),
    fillRect: (...args) => calls.push(["fillRect", args]),
    createLinearGradient: () => ({ addColorStop() {} }),
    drawImage: (...args) => calls.push(["drawImage", args]),
    beginPath: () => calls.push(["beginPath"]),
    moveTo: (...args) => calls.push(["moveTo", args]),
    lineTo: (...args) => calls.push(["lineTo", args]),
    closePath: () => calls.push(["closePath"]),
    fill: () => calls.push(["fill"]),
    stroke: () => calls.push(["stroke"]),
    arc: (...args) => calls.push(["arc", args]),
    save: () => {},
    restore: () => {},
    clip: () => {},
    transform: () => {},
    translate: () => {},
    rotate: () => {},
    fillText: () => {},
    strokeRect: () => {},
    set fillStyle(v) {
      calls.push(["fillStyle", v]);
    },
  };
  return {
    width: 1280,
    height: 720,
    dataset: {},
    calls,
    getContext: (kind) => (kind === "2d" ? ctx : null),
  };
}

function createFakeWebGLContext() {
  const log = {
    buffers: [],
    deletedBuffers: [],
    bufferDataCalls: [],
    bufferSubDataCalls: [],
    drawArraysCalls: [],
    clears: [],
    textures: [],
    deletedTextures: [],
    deletedPrograms: 0,
  };
  const gl = {
    VERTEX_SHADER: 0x8b31,
    FRAGMENT_SHADER: 0x8b30,
    COMPILE_STATUS: 0x8b81,
    LINK_STATUS: 0x8b82,
    DEPTH_TEST: 0x0b71,
    BLEND: 0x0be2,
    SRC_ALPHA: 0x0302,
    ONE_MINUS_SRC_ALPHA: 0x0303,
    ARRAY_BUFFER: 0x8892,
    STATIC_DRAW: 0x88e4,
    DYNAMIC_DRAW: 0x88e8,
    FLOAT: 0x1406,
    COLOR_BUFFER_BIT: 0x4000,
    DEPTH_BUFFER_BIT: 0x0100,
    TEXTURE_2D: 0x0de1,
    RGBA: 0x1908,
    UNSIGNED_BYTE: 0x1401,
    TEXTURE_MIN_FILTER: 0x2801,
    TEXTURE_WRAP_S: 0x2802,
    TEXTURE_WRAP_T: 0x2803,
    LINEAR: 0x2601,
    REPEAT: 0x2901,
    CLAMP_TO_EDGE: 0x812f,
    TRIANGLES: 0x0004,
    _boundBuffer: null,
    createShader: () => ({}),
    shaderSource: () => {},
    compileShader: () => {},
    getShaderParameter: () => true,
    getShaderInfoLog: () => "",
    createProgram: () => ({ id: "gl-program" }),
    attachShader: () => {},
    linkProgram: () => {},
    getProgramParameter: () => true,
    getProgramInfoLog: () => "",
    useProgram: () => {},
    getUniformLocation: (_, name) => name,
    getAttribLocation: (_, name) => ({ position: 0, normal: 1, color: 2, uv: 3 })[name] ?? 0,
    enableVertexAttribArray: () => {},
    vertexAttribPointer: () => {},
    uniform1f: () => {},
    uniform3fv: () => {},
    uniform4fv: () => {},
    uniformMatrix3fv: () => {},
    enable: () => {},
    blendFunc: () => {},
    viewport: () => {},
    clearColor: () => {},
    clear: (mask) => log.clears.push(mask),
    createBuffer: () => {
      const buf = { id: log.buffers.length + 1, bytes: null };
      log.buffers.push(buf);
      return buf;
    },
    bindBuffer: (_, buf) => {
      gl._boundBuffer = buf;
    },
    bufferData: (_, data, usage) => {
      const copy = new Float32Array(
        data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength),
      );
      if (gl._boundBuffer) gl._boundBuffer.bytes = copy;
      log.bufferDataCalls.push({ buffer: gl._boundBuffer, length: copy.length, usage });
    },
    bufferSubData: (_, offset, data) => {
      const copy = new Float32Array(
        data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength),
      );
      if (gl._boundBuffer) gl._boundBuffer.bytes = copy;
      log.bufferSubDataCalls.push({ buffer: gl._boundBuffer, offset, data: copy });
    },
    deleteBuffer: (buf) => log.deletedBuffers.push(buf),
    createTexture: () => {
      const tex = { id: log.textures.length + 1 };
      log.textures.push(tex);
      return tex;
    },
    bindTexture: () => {},
    texImage2D: () => {},
    texParameteri: () => {},
    deleteTexture: (tex) => log.deletedTextures.push(tex),
    deleteProgram: () => {
      log.deletedPrograms++;
    },
    drawArrays: (mode, first, count) => log.drawArraysCalls.push({ mode, first, count }),
  };
  return { gl, log };
}

function createFakeWebGPU(config = {}) {
  let resolveLost;
  const lostPromise = new Promise((resolve) => {
    resolveLost = resolve;
  });

  const log = {
    adapterRequests: [],
    deviceRequests: 0,
    configured: [],
    unconfigured: 0,
    shaderModules: [],
    bindGroupLayouts: [],
    pipelineDescriptors: [],
    buffers: [],
    destroyedBuffers: [],
    doubleDestroyedBuffers: 0,
    bufferWrites: [],
    textures: [],
    destroyedTextures: [],
    doubleDestroyedTextures: 0,
    textureWrites: [],
    externalImageCopies: [],
    samplers: [],
    bindGroups: [],
    passes: [],
    submits: 0,
    deviceDestroyed: false,
    deviceDestroyCount: 0,
  };

  let nextId = 1;
  let createBufferCalls = 0;
  let createTextureCalls = 0;
  let createBindGroupCalls = 0;
  const errorScopes = [];
  const listeners = new Map();

  const queue = {
    writeBuffer(buffer, bufferOffset, data, dataOffset = 0, size) {
      let view;
      if (ArrayBuffer.isView(data)) {
        const elemSize = data.BYTES_PER_ELEMENT || 1;
        const start = data.byteOffset + dataOffset * elemSize;
        const byteLen =
          size === undefined ? data.byteLength - dataOffset * elemSize : size * elemSize;
        view = new Uint8Array(data.buffer, start, byteLen);
      } else {
        const byteLen = size === undefined ? data.byteLength - dataOffset : size;
        view = new Uint8Array(data, dataOffset, byteLen);
      }
      assert.equal(view.byteLength % 4, 0, "writeBuffer byteLength must be 4-byte aligned");
      assert.ok(
        bufferOffset + view.byteLength <= buffer.size,
        `writeBuffer overflow: ${bufferOffset} + ${view.byteLength} > ${buffer.size}`,
      );
      buffer.bytes.set(view, bufferOffset);
      log.bufferWrites.push({
        buffer,
        bufferOffset,
        byteLength: view.byteLength,
        snapshot: new Float32Array(
          buffer.bytes.slice(bufferOffset, bufferOffset + view.byteLength).buffer,
        ),
      });
    },
    writeTexture(dest, data, layout, size) {
      if (config.failWriteTexture) {
        throw new Error(
          typeof config.failWriteTexture === "string"
            ? config.failWriteTexture
            : "writeTexture failed",
        );
      }
      log.textureWrites.push({ dest, data, layout, size });
    },
    copyExternalImageToTexture(src, dest, size) {
      if (config.failExternalImageCopy) {
        throw new Error("copyExternalImageToTexture failed");
      }
      assert.ok(
        (dest.texture.usage & GPU_TEXTURE_USAGE.RENDER_ATTACHMENT) !== 0,
        "copyExternalImageToTexture destination must include RENDER_ATTACHMENT",
      );
      log.externalImageCopies.push({ src, dest, size });
    },
    submit(commandBuffers) {
      log.submits++;
      if (config.failOnSubmit) throw new Error(config.failOnSubmit);
      return commandBuffers;
    },
  };

  const device = {
    limits: {
      minUniformBufferOffsetAlignment: config.minUniformBufferOffsetAlignment ?? 256,
      maxTextureDimension2D: config.maxTextureDimension2D ?? 8192,
    },
    lost: lostPromise,
    queue,
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, new Set());
      listeners.get(type).add(fn);
    },
    removeEventListener(type, fn) {
      listeners.get(type)?.delete(fn);
    },
    pushErrorScope(filter) {
      errorScopes.push({ filter, error: null });
    },
    async popErrorScope() {
      const scope = errorScopes.pop();
      return scope?.error || null;
    },
    createShaderModule(desc) {
      log.shaderModules.push(desc);
      return {
        id: nextId++,
        code: desc.code,
        async getCompilationInfo() {
          return {
            messages: config.shaderCompileError
              ? [{ type: "error", message: config.shaderCompileError }]
              : [],
          };
        },
      };
    },
    createBindGroupLayout(desc) {
      const layout = { id: nextId++, ...desc };
      log.bindGroupLayouts.push(layout);
      return layout;
    },
    createPipelineLayout(desc) {
      return { id: nextId++, ...desc };
    },
    createRenderPipeline(desc) {
      log.pipelineDescriptors.push(desc);
      if (config.failMsaaPipeline && desc.multisample?.count > 1) {
        throw new Error("MSAA unsupported");
      }
      if (config.validationErrorOnPipeline) {
        if (errorScopes.length) {
          errorScopes[errorScopes.length - 1].error = {
            message: config.validationErrorOnPipeline,
          };
        }
      }
      return { id: nextId++, desc };
    },
    createRenderPipelineAsync: config.syncPipelineOnly
      ? undefined
      : async function (desc) {
          log.pipelineDescriptors.push(desc);
          if (typeof config.onPipelineAsync === "function") {
            await config.onPipelineAsync(desc);
          }
          if (config.failMsaaPipeline && desc.multisample?.count > 1) {
            throw new Error("MSAA pipeline unsupported");
          }
          if (config.validationErrorOnPipeline) {
            if (errorScopes.length) {
              errorScopes[errorScopes.length - 1].error = {
                message: config.validationErrorOnPipeline,
              };
            }
          }
          return { id: nextId++, desc };
        },
    createBuffer(desc) {
      createBufferCalls++;
      if (typeof config.failCreateBuffer === "function") {
        const reason = config.failCreateBuffer(desc, createBufferCalls);
        if (reason) throw new Error(typeof reason === "string" ? reason : "createBuffer failed");
      }
      assert.ok(desc.size > 0 && desc.size % 4 === 0, "buffer size must be positive multiple of 4");
      const buffer = {
        id: nextId++,
        size: desc.size,
        usage: desc.usage,
        bytes: new Uint8Array(desc.size),
        destroyed: false,
        destroy() {
          if (this.destroyed) {
            log.doubleDestroyedBuffers++;
            return;
          }
          this.destroyed = true;
          log.destroyedBuffers.push(this);
        },
      };
      log.buffers.push(buffer);
      return buffer;
    },
    createTexture(desc) {
      createTextureCalls++;
      if (typeof config.failCreateTexture === "function") {
        const reason = config.failCreateTexture(desc, createTextureCalls);
        if (reason) throw new Error(typeof reason === "string" ? reason : "createTexture failed");
      }
      const [w, h] = Array.isArray(desc.size) ? desc.size : [desc.size.width, desc.size.height];
      assert.ok(w > 0 && h > 0, "texture dimensions must be positive");
      assert.ok(
        w <= device.limits.maxTextureDimension2D && h <= device.limits.maxTextureDimension2D,
        `texture ${w}x${h} exceeds maxTextureDimension2D=${device.limits.maxTextureDimension2D}`,
      );
      const texture = {
        id: nextId++,
        width: w,
        height: h,
        format: desc.format,
        sampleCount: desc.sampleCount ?? 1,
        usage: desc.usage,
        destroyed: false,
        createView: () => ({ id: nextId++, textureId: texture.id, format: desc.format }),
        destroy() {
          if (this.destroyed) {
            log.doubleDestroyedTextures++;
            return;
          }
          this.destroyed = true;
          log.destroyedTextures.push(this);
        },
      };
      log.textures.push(texture);
      return texture;
    },
    createSampler(desc) {
      const sampler = { id: nextId++, ...desc };
      log.samplers.push(sampler);
      return sampler;
    },
    createBindGroup(desc) {
      createBindGroupCalls++;
      if (typeof config.failCreateBindGroup === "function") {
        const reason = config.failCreateBindGroup(desc, createBindGroupCalls);
        if (reason) throw new Error(typeof reason === "string" ? reason : "createBindGroup failed");
      }
      const group = { id: nextId++, ...desc };
      log.bindGroups.push(group);
      return group;
    },
    createCommandEncoder() {
      const encoderPasses = [];
      return {
        beginRenderPass(desc) {
          const record = {
            desc,
            pipeline: null,
            bindGroups: [],
            vertexBuffers: [],
            draws: [],
            ended: false,
          };
          encoderPasses.push(record);
          log.passes.push(record);
          return {
            setPipeline(p) {
              record.pipeline = p;
            },
            setBindGroup(index, group, dynamicOffsets) {
              record.bindGroups.push({
                index,
                group,
                dynamicOffsets: dynamicOffsets ? [...dynamicOffsets] : null,
              });
            },
            setVertexBuffer(slot, buffer) {
              record.vertexBuffers.push({ slot, buffer });
            },
            draw(vertexCount, instanceCount = 1) {
              record.draws.push({ vertexCount, instanceCount });
            },
            end() {
              record.ended = true;
            },
          };
        },
        finish() {
          return { passes: encoderPasses };
        },
      };
    },
    destroy() {
      log.deviceDestroyed = true;
      log.deviceDestroyCount++;
      resolveLost({ reason: "destroyed", message: "device destroyed" });
    },
  };

  const gpu = {
    getPreferredCanvasFormat: () => config.preferredFormat || "bgra8unorm",
    async requestAdapter(options) {
      log.adapterRequests.push(options ?? null);
      if (config.rejectAdapter) throw new Error(config.rejectAdapter);
      if (config.nullAdapter) return null;
      return {
        async requestDevice() {
          log.deviceRequests++;
          if (config.rejectDevice) throw new Error(config.rejectDevice);
          if (config.nullDevice) return null;
          return device;
        },
      };
    },
  };

  function createWebGPUCanvas(options = {}) {
    let lockedContext = null;
    const webglBundle = options.webgl === false ? null : createFakeWebGLContext();
    const canvas = {
      width: 300,
      height: 150,
      webglLog: webglBundle?.log || null,
      getContext(kind) {
        if (lockedContext && lockedContext !== kind) return null;
        if (kind === "webgpu") {
          if (config.nullContext) return null;
          lockedContext = "webgpu";
          return {
            configure(cfg) {
              if (config.failConfigure) throw new Error(config.failConfigure);
              log.configured.push(cfg);
            },
            unconfigure() {
              log.unconfigured++;
              if (config.failUnconfigure) {
                throw new Error(
                  typeof config.failUnconfigure === "string"
                    ? config.failUnconfigure
                    : "unconfigure failed",
                );
              }
            },
            getCurrentTexture() {
              if (config.failGetCurrentTexture) {
                throw new Error(config.failGetCurrentTexture);
              }
              const override =
                typeof config.swapchainSize === "function"
                  ? config.swapchainSize(canvas)
                  : config.swapchainSize;
              return {
                id: nextId++,
                width: override?.width ?? canvas.width,
                height: override?.height ?? canvas.height,
                isSwapchain: true,
                createView: () => ({ id: nextId++, isSwapchain: true }),
              };
            },
          };
        }
        if (kind === "webgl") {
          if (!webglBundle) return null;
          lockedContext = "webgl";
          return webglBundle.gl;
        }
        return null;
      },
    };
    return canvas;
  }

  return {
    gpu,
    device,
    log,
    createCanvas: createWebGPUCanvas,
    liveBuffers: () => log.buffers.filter((b) => !b.destroyed),
    liveTextures: () => log.textures.filter((t) => !t.destroyed),
    activeListenerCount: (type) => listeners.get(type)?.size ?? 0,
    triggerDeviceLost(reason = "unknown", message = "GPU reset") {
      resolveLost({ reason, message });
    },
    emitUncapturedError(err) {
      for (const fn of listeners.get("uncapturederror") || []) {
        fn({ error: err });
      }
    },
  };
}

function assertApproxArray(actual, expected, eps = 1e-5) {
  assert.equal(actual.length, expected.length);
  for (let i = 0; i < expected.length; i++) {
    assert.ok(
      Math.abs(actual[i] - expected[i]) <= eps,
      `index ${i}: expected ${expected[i]}, got ${actual[i]}`,
    );
  }
}

test("WGSL shader and uniform layout match WebGPU [0, 1] depth and scene/entity math", () => {
  assert.match(WEBGPU_SHADER_SOURCE, /fn vs_main/);
  assert.match(WEBGPU_SHADER_SOURCE, /fn fs_main/);
  assert.match(WEBGPU_SHADER_SOURCE, /@group\(0\) @binding\(0\)/);
  assert.match(WEBGPU_SHADER_SOURCE, /@group\(1\) @binding\(0\)/);
  assert.match(WEBGPU_SHADER_SOURCE, /@group\(2\) @binding\(1\)/);
  assert.match(WEBGPU_SHADER_SOURCE, /1\.00004 \* z - 0\.0400016/);
  assert.match(WEBGPU_SHADER_SOURCE, /discard;/);

  // Near plane z=0.04 maps to NDC 0.0; far plane z=1000.04 maps to NDC 1.0.
  const ndcZ = (z) => (1.00004 * z - 0.0400016) / z;
  assert.ok(Math.abs(ndcZ(0.04) - 0.0) < 1e-6);
  assert.ok(Math.abs(ndcZ(1000.04) - 1.0) < 1e-6);
  assert.equal(alignUp(DRAW_UNIFORM_BYTES, 256), 256);
  assert.equal(alignUp(DRAW_UNIFORM_BYTES, 512), 512);

  const sceneDesc = makeScene(
    [
      {
        name: "cube",
        transform: makeTransform([1, 2, -3], [0, 90, 0], [2, 3, 4]),
        render: { mesh: "cube.glb", emissive: [0.5, 0.25, 0.1], color: [1, 1, 1, 1] },
      },
    ],
    "3d",
    {
      camera: { position: [0, 2, 6], target: [0, 2, 0], fov_deg: 60, fit_aspect: 1.5 },
      lighting: { direction: [0, -1, 0] },
      lights: [{ position: [3, 4, 5], color: [1, 0.5, 0.2], intensity: 2.5, range: 12 }],
    },
  );
  const player = new Player(sceneDesc, createFake2DCanvas());
  const sceneUniforms = new Float32Array(SCENE_UNIFORM_FLOATS);
  const frame = writeSceneUniforms(sceneUniforms, player, 450, 900);
  // Portrait aspect (0.5) < fit_aspect (1.5) scales focal by 0.5 / 1.5.
  const expectedFocal = 0.5 / 1.5 / Math.tan((60 * Math.PI) / 360);
  assert.ok(Math.abs(sceneUniforms[3] - expectedFocal) < 1e-5);
  assert.equal(sceneUniforms[7], 0.5);
  // Light direction is negated & normalized: (0, 1, 0).
  assertApproxArray([...sceneUniforms.slice(16, 19)], [0, 1, 0]);
  // First point light position/intensity and color/range.
  assertApproxArray([...sceneUniforms.slice(20, 24)], [3, 4, 5, 2.5]);
  assertApproxArray([...sceneUniforms.slice(36, 40)], [1, 0.5, 0.2, 12]);
  // Unused light slot defaults to range 1 and intensity 0.
  assert.equal(sceneUniforms[27], 0);
  assert.equal(sceneUniforms[43], 1);

  const entity = player.entities.get("cube");
  entity.tint = [0.2, 0.4, 0.6, 0.8];
  const drawUniforms = new Float32Array(20);
  writeDrawUniforms(drawUniforms, 0, entity, player, frame, false);
  // Origin stored in .w of basis0..basis2.
  assert.ok(Math.abs(drawUniforms[3] - 1) < 1e-5);
  assert.ok(Math.abs(drawUniforms[7] - 2) < 1e-5);
  assert.ok(Math.abs(drawUniforms[11] - -3) < 1e-5);
  // Emissive + overrideEnabled + overrideColor.
  assertApproxArray([...drawUniforms.slice(12, 16)], [0.5, 0.25, 0.1, 1]);
  assertApproxArray([...drawUniforms.slice(16, 20)], [0.2, 0.4, 0.6, 0.8]);
});

test("WebGPU renders world + camera-space passes, textures, MSAA resolve, and Player dispatch", async () => {
  const fakeGpu = createFakeWebGPU();
  const potImage = { width: 64, height: 64, tag: "pot" };
  const npotImage = { width: 50, height: 30, data: new Uint8Array(50 * 30 * 4), tag: "npot" };
  const worldMesh = [
    makeTriangle([0, 0, 0], [1, 0, 0], [0, 1, 0], { texture: potImage }),
    makeTriangle([0, 0, 0], [0, 1, 0], [0, 0, 1], { texture: npotImage }),
    makeTriangle([1, 0, 0], [1, 1, 0], [1, 0, 1]),
  ];
  const weaponMesh = [makeTriangle([0, 0, 0], [0.2, 0, 0], [0, 0.2, 0])];

  const mainCanvas = createFake2DCanvas();
  const player = new Player(
    makeScene([
      {
        name: "prop",
        transform: makeTransform([0, 0, 0]),
        render: { mesh: "prop.glb", color: [1, 1, 1, 1] },
      },
      {
        name: "hidden",
        transform: makeTransform([0, 0, 0]),
        render: { mesh: "prop.glb", hidden: true },
      },
      {
        name: "invisible",
        transform: makeTransform([0, 0, 0]),
        render: { mesh: "prop.glb", color: [1, 1, 1, 0] },
      },
      {
        name: "viewmodel",
        transform: makeTransform([0.2, -0.2, -0.6]),
        render: { mesh: "weapon.glb", camera_space: true, color: [1, 1, 1, 1] },
      },
    ]),
    mainCanvas,
  );
  player.meshes.set("prop.glb", worldMesh);
  player.meshes.set("weapon.glb", weaponMesh);

  await initMeshRenderer(player, {
    gpu: fakeGpu.gpu,
    createCanvas: () => fakeGpu.createCanvas(),
  });
  assert.equal(player.rendererBackend, "webgpu");
  assert.equal(player.meshRenderer.sampleCount, 4);
  assert.equal(fakeGpu.log.configured[0].alphaMode, "premultiplied");
  assert.equal(fakeGpu.log.bindGroupLayouts[1].entries[0].buffer.hasDynamicOffset, true);

  player.render();
  assert.equal(fakeGpu.log.submits, 1);
  // Two passes: Pass 1 clears & stores MSAA color; Pass 2 loads color, clears depth, resolves to swapchain.
  assert.equal(fakeGpu.log.passes.length, 2);
  const [worldPass, camPass] = fakeGpu.log.passes;
  assert.equal(worldPass.desc.colorAttachments[0].loadOp, "clear");
  assert.equal(worldPass.desc.colorAttachments[0].storeOp, "store");
  assert.equal(worldPass.desc.colorAttachments[0].resolveTarget, undefined);
  assert.equal(worldPass.desc.depthStencilAttachment.depthLoadOp, "clear");
  assert.equal(worldPass.draws.length, 3);
  assert.deepEqual(
    worldPass.bindGroups.filter((b) => b.index === 1).map((b) => b.dynamicOffsets),
    [[0]],
  );

  assert.equal(camPass.desc.colorAttachments[0].loadOp, "load");
  assert.equal(camPass.desc.colorAttachments[0].storeOp, "discard");
  assert.equal(camPass.desc.colorAttachments[0].resolveTarget.isSwapchain, true);
  assert.equal(camPass.desc.depthStencilAttachment.depthLoadOp, "clear");
  assert.equal(camPass.draws.length, 1);
  assert.deepEqual(
    camPass.bindGroups.filter((b) => b.index === 1).map((b) => b.dynamicOffsets),
    [[256]],
  );

  // POT image uploaded via copyExternalImageToTexture (repeat sampler), raw NPOT image via writeTexture (clamp sampler).
  assert.equal(fakeGpu.log.externalImageCopies.length, 1);
  assert.equal(fakeGpu.log.externalImageCopies[0].src.source, potImage);
  // 1x1 white texture + NPOT ImageData texture = 2 writeTexture calls.
  assert.equal(fakeGpu.log.textureWrites.length, 2);
  const textureBindGroups = fakeGpu.log.bindGroups.filter(
    (g) => g.entries.length === 2 && g.entries[0].resource?.addressModeU,
  );
  // whiteBindGroup (clamp) + potImage (repeat) + npotImage (clamp).
  assert.deepEqual(
    textureBindGroups.map((g) => g.entries[0].resource.addressModeU),
    ["clamp-to-edge", "repeat", "clamp-to-edge"],
  );

  // Player.render composited the WebGPU canvas via drawImage and did NOT software-paint the meshes.
  assert.equal(mainCanvas.calls.filter(([name]) => name === "drawImage").length, 1);
  assert.equal(mainCanvas.calls.filter(([name]) => name === "moveTo").length, 0);

  // Removing camera-space entity switches back to a single pass that resolves directly.
  player.entities.delete("viewmodel");
  fakeGpu.log.passes.length = 0;
  player.render();
  assert.equal(fakeGpu.log.passes.length, 1);
  assert.equal(fakeGpu.log.passes[0].desc.colorAttachments[0].resolveTarget.isSwapchain, true);
  assert.equal(fakeGpu.log.passes[0].desc.colorAttachments[0].storeOp, "discard");

  player.meshRenderer.dispose();
  assert.equal(fakeGpu.log.deviceDestroyed, true);
  assert.equal(fakeGpu.log.unconfigured, 1);
});

test("WebGPU falls back from 4x MSAA to 1x when MSAA pipeline creation fails", async () => {
  const fakeGpu = createFakeWebGPU({ failMsaaPipeline: true });
  const renderer = await createWebGPUMeshRenderer({
    gpu: fakeGpu.gpu,
    createCanvas: () => fakeGpu.createCanvas(),
  });
  assert.equal(renderer.sampleCount, 1);
  assert.deepEqual(
    fakeGpu.log.pipelineDescriptors.map((d) => d.multisample.count),
    [4, 1],
  );
  const player = new Player(
    makeScene([{ name: "a", transform: makeTransform(), render: { mesh: "m.glb" } }]),
    createFake2DCanvas(),
  );
  player.meshes.set("m.glb", [makeTriangle([0, 0, 0], [1, 0, 0], [0, 1, 0])]);
  renderer.draw(player, 640, 360);
  assert.equal(renderer.msaaTexture, null);
  assert.equal(fakeGpu.log.passes[0].desc.colorAttachments[0].view.isSwapchain, true);
  renderer.dispose();
});

test("WebGPU grows dynamic uniform buffer past 64 entities and respects custom alignment", async () => {
  const fakeGpu = createFakeWebGPU({ minUniformBufferOffsetAlignment: 512 });
  const entities = Array.from({ length: 80 }, (_, i) => ({
    name: `e${i}`,
    transform: makeTransform([i, 0, -5]),
    render: { mesh: "shared.glb", color: [1, 1, 1, 1] },
  }));
  const player = new Player(makeScene(entities), createFake2DCanvas());
  player.meshes.set("shared.glb", [makeTriangle([0, 0, 0], [1, 0, 0], [0, 1, 0])]);
  const renderer = await createWebGPUMeshRenderer({
    gpu: fakeGpu.gpu,
    createCanvas: () => fakeGpu.createCanvas(),
  });
  assert.equal(renderer.drawStride, 512);
  const initialUniformBuffer = renderer.drawUniformBuffer;

  renderer.draw(player, 800, 600);
  assert.equal(renderer.drawCapacity, 128);
  assert.equal(initialUniformBuffer.destroyed, true);
  assert.equal(fakeGpu.log.passes[0].draws.length, 80);

  const offsets = fakeGpu.log.passes[0].bindGroups
    .filter((b) => b.index === 1)
    .map((b) => b.dynamicOffsets[0]);
  assert.equal(offsets.length, 80);
  assert.equal(offsets[0], 0);
  assert.equal(offsets[79], 79 * 512);

  // Verify entity 79's origin.x == 79 in the uploaded draw uniform buffer.
  const uploaded = new Float32Array(renderer.drawUniformBuffer.bytes.buffer);
  assert.equal(uploaded[(79 * 512) / 4 + 3], 79);
  renderer.dispose();
});

test("WebGPU reuses attachment textures across same-size draws, recreates on resize, and handles zero size", async () => {
  const fakeGpu = createFakeWebGPU();
  const player = new Player(
    makeScene([{ name: "a", transform: makeTransform(), render: { mesh: "m.glb" } }]),
    createFake2DCanvas(),
  );
  player.meshes.set("m.glb", [makeTriangle([0, 0, 0], [1, 0, 0], [0, 1, 0])]);
  const renderer = await createWebGPUMeshRenderer({
    gpu: fakeGpu.gpu,
    createCanvas: () => fakeGpu.createCanvas(),
  });

  // Zero-dimension draw is a clean no-op without allocating 0x0 GPU textures.
  renderer.draw(player, 0, 720);
  assert.equal(fakeGpu.log.submits, 0);

  renderer.draw(player, 640.8, 360.2);
  const depth1 = renderer.depthTexture;
  const msaa1 = renderer.msaaTexture;
  assert.equal(depth1.width, 640);
  assert.equal(depth1.height, 360);

  // Same dimensions reuse depth and MSAA textures.
  renderer.draw(player, 640, 360);
  assert.equal(renderer.depthTexture, depth1);
  assert.equal(renderer.msaaTexture, msaa1);
  assert.equal(depth1.destroyed, false);

  // Resizing destroys previous attachments and allocates new ones.
  renderer.draw(player, 1024, 576);
  assert.equal(depth1.destroyed, true);
  assert.equal(msaa1.destroyed, true);
  assert.equal(renderer.depthTexture.width, 1024);
  assert.equal(renderer.depthTexture.height, 576);
  renderer.dispose();
});

test("Fallback chain covers missing navigator.gpu, null/rejected adapter, device/context/shader errors, and Canvas 2D fallback", async () => {
  const makePlayerWithMesh = () => {
    const mainCanvas = createFake2DCanvas();
    const player = new Player(
      makeScene([
        {
          name: "box",
          transform: makeTransform([0, 0, 0]),
          render: { mesh: "box.glb", color: [1, 0, 0, 1] },
        },
      ]),
      mainCanvas,
    );
    player.meshes.set("box.glb", [makeTriangle([-1, -1, 0], [1, -1, 0], [0, 1, 0])]);
    return { player, mainCanvas };
  };

  // 1. Missing GPU -> WebGL fallback.
  {
    const { player } = makePlayerWithMesh();
    const fakeGpu = createFakeWebGPU();
    await initMeshRenderer(player, {
      gpu: null,
      createCanvas: () => fakeGpu.createCanvas(),
    });
    assert.equal(player.rendererBackend, "webgl");
    assert.ok(player.meshRenderer instanceof MeshRenderer);
    player.meshRenderer.dispose();
  }

  // 2. Null adapter (retried without options) -> WebGL fallback.
  {
    const { player } = makePlayerWithMesh();
    const fakeGpu = createFakeWebGPU({ nullAdapter: true });
    await initMeshRenderer(player, {
      gpu: fakeGpu.gpu,
      createCanvas: () => fakeGpu.createCanvas(),
    });
    assert.equal(fakeGpu.log.adapterRequests.length, 2);
    assert.equal(player.rendererBackend, "webgl");
    player.meshRenderer.dispose();
  }

  // 3. Rejected adapter, rejected device, null context, shader compile error, pipeline validation error -> all fall back to WebGL.
  for (const failureConfig of [
    { rejectAdapter: "adapter blocked" },
    { rejectDevice: "device OOM" },
    { nullDevice: true },
    { nullContext: true },
    { failConfigure: "bad format" },
    { shaderCompileError: "WGSL syntax error" },
    { validationErrorOnPipeline: "pipeline invalid" },
  ]) {
    const { player } = makePlayerWithMesh();
    const fakeGpu = createFakeWebGPU(failureConfig);
    await initMeshRenderer(player, {
      gpu: fakeGpu.gpu,
      createCanvas: () => fakeGpu.createCanvas(),
    });
    assert.equal(
      player.rendererBackend,
      "webgl",
      `expected WebGL fallback for ${JSON.stringify(failureConfig)}`,
    );
    if (
      fakeGpu.log.deviceRequests > 0 &&
      !failureConfig.rejectDevice &&
      !failureConfig.nullDevice
    ) {
      assert.equal(
        fakeGpu.log.deviceDestroyed,
        true,
        "failed WebGPU init must destroy partial device",
      );
    }
    player.meshRenderer.dispose();
  }

  // 4. Both WebGPU and WebGL unavailable -> Canvas 2D fallback renders mesh triangles.
  {
    const { player, mainCanvas } = makePlayerWithMesh();
    const fakeGpu = createFakeWebGPU({ nullAdapter: true });
    await initMeshRenderer(player, {
      gpu: fakeGpu.gpu,
      createCanvas: () => fakeGpu.createCanvas({ webgl: false }),
    });
    assert.equal(player.rendererBackend, "canvas");
    assert.equal(player.meshRenderer, null);
    player.render();
    assert.ok(
      mainCanvas.calls.some(([name]) => name === "moveTo"),
      "Canvas 2D software painter must draw mesh triangles when GPU renderers fail",
    );
  }

  // 5. Renderer preference selection (explicit > query > scene > auto) & 2D mode skip.
  assert.equal(
    selectRendererPreference({ scene: { renderer: "webgl" } }, "canvas", "?renderer=webgpu"),
    "canvas",
  );
  assert.equal(
    selectRendererPreference({ scene: { renderer: "webgl" } }, null, "?renderer=webgpu"),
    "webgpu",
  );
  assert.equal(selectRendererPreference({ scene: { renderer: "webgl" } }, null, ""), "webgl");
  assert.equal(selectRendererPreference({ scene: {} }, null, "?renderer=unknown"), "auto");

  {
    const { player } = makePlayerWithMesh();
    const fakeGpu = createFakeWebGPU();
    await initMeshRenderer(player, {
      gpu: fakeGpu.gpu,
      search: "?renderer=webgl",
      createCanvas: () => fakeGpu.createCanvas(),
    });
    assert.equal(player.rendererBackend, "webgl");
    assert.equal(fakeGpu.log.adapterRequests.length, 0);
    player.meshRenderer.dispose();
  }

  {
    const { player } = makePlayerWithMesh();
    const fakeGpu = createFakeWebGPU();
    await initMeshRenderer(player, {
      gpu: fakeGpu.gpu,
      renderer: "canvas",
      createCanvas: () => fakeGpu.createCanvas(),
    });
    assert.equal(player.rendererBackend, "canvas");
    assert.equal(player.meshRenderer, null);
  }

  {
    const player2d = new Player(makeScene([], "2d"), createFake2DCanvas());
    const fakeGpu = createFakeWebGPU();
    await initMeshRenderer(player2d, {
      gpu: fakeGpu.gpu,
      force: true,
      createCanvas: () => fakeGpu.createCanvas(),
    });
    assert.equal(player2d.rendererBackend, "canvas");
    assert.equal(fakeGpu.log.adapterRequests.length, 0);
  }
});

test("host device destruction triggers a fallback, renderer disposal does not", async () => {
  for (const byHost of [false, true]) {
    const fakeGpu = createFakeWebGPU();
    const player = new Player(makeScene([]), createFake2DCanvas());
    const renderer = await initMeshRenderer(player, {
      force: true,
      gpu: fakeGpu.gpu,
      createCanvas: () => fakeGpu.createCanvas(),
    });
    assert.equal(player.rendererBackend, "webgpu");
    if (byHost) renderer.device.destroy();
    else renderer.dispose();
    await Promise.resolve();
    await Promise.resolve();
    assert.equal(renderer.lost, byHost);
    assert.equal(renderer.disposed, true);
    assert.equal(fakeGpu.log.deviceDestroyCount, 1);
    assert.equal(fakeGpu.liveBuffers().length, 0);
    assert.equal(fakeGpu.liveTextures().length, 0);
    if (byHost) assert.equal(player.rendererBackend, "webgl");
    else assert.equal(player.meshRenderer, renderer);
    player.dispose();
  }
});

test("Runtime WebGPU device loss and draw errors downgrade seamlessly to WebGL and Canvas 2D", async () => {
  // Case A: device.lost triggers automatic fallback from WebGPU -> WebGL.
  {
    const mainCanvas = createFake2DCanvas();
    const fakeGpu = createFakeWebGPU();
    const player = new Player(
      makeScene([{ name: "box", transform: makeTransform(), render: { mesh: "box.glb" } }]),
      mainCanvas,
    );
    player.meshes.set("box.glb", [makeTriangle([-1, -1, 0], [1, -1, 0], [0, 1, 0])]);

    await initMeshRenderer(player, {
      gpu: fakeGpu.gpu,
      createCanvas: () => fakeGpu.createCanvas(),
    });
    assert.equal(player.rendererBackend, "webgpu");
    player.render();
    assert.equal(fakeGpu.log.submits, 1);

    fakeGpu.triggerDeviceLost("unknown", "GPU reset");
    await Promise.resolve();
    await Promise.resolve();

    assert.equal(player.rendererBackend, "webgl");
    assert.equal(mainCanvas.dataset.renderer, "webgl");
    assert.ok(player.meshRenderer instanceof MeshRenderer);
    player.render();
    assert.equal(player.meshRenderer.canvas.webglLog.drawArraysCalls.length, 1);
    const webgl = player.meshRenderer;
    webgl.gl.isContextLost = () => true;
    mainCanvas.calls.length = 0;
    player.render();
    assert.equal(webgl.disposed, true);
    assert.equal(player.meshRenderer, null);
    assert.equal(player.rendererBackend, "canvas");
    assert.equal(mainCanvas.dataset.renderer, "canvas");
    assert.ok(mainCanvas.calls.some(([name]) => name === "moveTo"), "lost WebGL must draw Canvas triangles immediately");
  }

  // Case B: draw throws when WebGL is also unavailable -> immediate same-frame Canvas 2D fallback.
  {
    const mainCanvas = createFake2DCanvas();
    const fakeGpu = createFakeWebGPU({ failGetCurrentTexture: "surface lost" });
    const player = new Player(
      makeScene([{ name: "box", transform: makeTransform(), render: { mesh: "box.glb" } }]),
      mainCanvas,
    );
    player.meshes.set("box.glb", [makeTriangle([-1, -1, 0], [1, -1, 0], [0, 1, 0])]);

    await initMeshRenderer(player, {
      gpu: fakeGpu.gpu,
      createCanvas: () => fakeGpu.createCanvas({ webgl: false }),
    });
    assert.equal(player.rendererBackend, "webgpu");

    player.render();
    assert.equal(player.rendererBackend, "canvas");
    assert.equal(player.meshRenderer, null);
    assert.equal(mainCanvas.dataset.renderer, "canvas");
    assert.ok(
      mainCanvas.calls.some(([name]) => name === "moveTo"),
      "same frame must fall back to Canvas 2D triangles",
    );
  }
});

test("Optional skinning updates mesh vertices in-place across WebGPU, WebGL, and Canvas fallback without leaking buffers", async () => {
  const texA = { width: 32, height: 32, tag: "A" };
  const texB = { width: 32, height: 32, tag: "B" };
  // Indexed 4-vertex quad split across two texture batches.
  const baseMesh = [
    makeTriangle([0, 0, 0], [1, 0, 0], [1, 1, 0], {
      texture: texA,
      vertexIndices: [0, 1, 2],
    }),
    makeTriangle([0, 0, 0], [1, 1, 0], [0, 1, 0], {
      texture: texB,
      vertexIndices: [0, 2, 3],
    }),
  ];

  // Unit check for indexed vertex repacking + flat normal recomputation.
  const batches = packMeshBatches(baseMesh);
  assert.equal(batches.length, 2);
  const deformedIndexed = new Float32Array([0, 0, 2, 1, 0, 2, 1, 1, 2, 0, 1, 2]);
  for (const b of batches) {
    assert.equal(repackBatchVertices(b, deformedIndexed, null, baseMesh.length), true);
  }
  // Check vertex 0 z moved to 2 while color & UV stayed intact.
  assert.equal(batches[0].data[2], 2);
  assertApproxArray([...batches[0].data.slice(6, 10)], [0.8, 0.4, 0.2, 1]);
  assertApproxArray([...batches[0].data.slice(10, 12)], [0, 0]);
  // Check batch 1 vertex 2 (index 3 -> [0, 1, 2]).
  assertApproxArray(
    [...batches[1].data.slice(VERTEX_FLOATS * 2, VERTEX_FLOATS * 2 + 3)],
    [0, 1, 2],
  );

  // WebGPU per-entity skinning: entity A uses skinnedVertices (versioned) while entity B shares static baseMesh.
  const fakeGpu = createFakeWebGPU();
  const player = new Player(
    makeScene([
      { name: "hero", transform: makeTransform([-2, 0, 0]), render: { mesh: "char.glb" } },
      { name: "statue", transform: makeTransform([2, 0, 0]), render: { mesh: "char.glb" } },
    ]),
    createFake2DCanvas(),
  );
  player.meshes.set("char.glb", baseMesh);
  const hero = player.entities.get("hero");
  const skinPos = new Float32Array([0, 0, 0, 1, 0, 0, 1, 2, 0, 0, 2, 0]);
  const skinNorm = new Float32Array([0, 0, 1, 0, 0, 1, 0, 1, 0, 0, 1, 0]);
  hero.skinnedVertices = { positions: skinPos, normals: skinNorm, version: 1 };

  await initMeshRenderer(player, {
    gpu: fakeGpu.gpu,
    createCanvas: () => fakeGpu.createCanvas(),
  });
  const renderer = player.meshRenderer;
  player.render();

  const vertexBuffersAfterFrame1 = fakeGpu.log.buffers.filter(
    (b) => (b.usage & GPU_BUFFER_USAGE.VERTEX) !== 0,
  );
  // 2 batches for static char.glb + 2 batches for entity:hero:char.glb = 4 vertex buffers.
  assert.equal(vertexBuffersAfterFrame1.length, 4);

  // Frame 2 with unchanged version -> ZERO extra vertex buffer writes or allocations.
  const writesBeforeFrame2 = fakeGpu.log.bufferWrites.filter(
    (w) => (w.buffer.usage & GPU_BUFFER_USAGE.VERTEX) !== 0,
  ).length;
  player.render();
  const writesAfterFrame2 = fakeGpu.log.bufferWrites.filter(
    (w) => (w.buffer.usage & GPU_BUFFER_USAGE.VERTEX) !== 0,
  ).length;
  assert.equal(writesAfterFrame2, writesBeforeFrame2);

  // Frame 3: deform pose and bump version -> in-place writeBuffer, ZERO new vertex buffers.
  skinPos[7] = 3.5; // vertex 2 y -> 3.5
  hero.skinnedVertices.version = 2;
  player.render();
  const vertexBuffersAfterFrame3 = fakeGpu.log.buffers.filter(
    (b) => (b.usage & GPU_BUFFER_USAGE.VERTEX) !== 0,
  );
  assert.equal(vertexBuffersAfterFrame3.length, 4);
  const heroVertexWrites = fakeGpu.log.bufferWrites.filter(
    (w) => (w.buffer.usage & GPU_BUFFER_USAGE.VERTEX) !== 0,
  );
  assert.equal(heroVertexWrites.length, writesAfterFrame2 + 2);
  // Verify updated vertex 2 y == 3.5 and explicit normal (0, 1, 0) uploaded to GPU buffer.
  const latestBatch0 = heroVertexWrites[heroVertexWrites.length - 2].snapshot;
  assert.equal(latestBatch0[VERTEX_FLOATS * 2 + 1], 3.5);
  assert.deepEqual(
    [...latestBatch0.slice(VERTEX_FLOATS * 2 + 3, VERTEX_FLOATS * 2 + 6)],
    [0, 1, 0],
  );
  // Static statue buffer still has original vertex 2 y == 1.
  const statueEntry = renderer.cache.get("char.glb");
  assert.equal(statueEntry.batches[0].data[VERTEX_FLOATS * 2 + 1], 1);

  // Replacing skinnedTriangles across multiple animation frames reuses buffers with zero leaks.
  delete hero.skinnedVertices;
  for (let frame = 0; frame < 5; frame++) {
    hero.skinnedTriangles = [makeTriangle([0, 0, 0], [1, frame, 0], [0, 1, 0])];
    player.render();
  }
  const vertexBuffersAfterAnim = fakeGpu.log.buffers.filter(
    (b) => (b.usage & GPU_BUFFER_USAGE.VERTEX) !== 0,
  );
  // Only 1 new buffer created when switching topology from 2-batch to 1-batch, reused across all 5 frames.
  assert.equal(vertexBuffersAfterAnim.length, 5);

  // Explicit updateMeshVertices API updates static mesh in-place.
  assert.equal(renderer.updateMeshVertices("char.glb", deformedIndexed), true);
  assert.equal(renderer.cache.get("char.glb").batches[0].data[2], 2);
  assert.equal(renderer.invalidateMesh("char.glb"), true);
  assert.equal(renderer.cache.has("char.glb"), false);
  renderer.dispose();

  // Verify WebGL MeshRenderer also supports in-place skinnedVertices via bufferSubData.
  const glPlayer = new Player(
    makeScene([{ name: "hero", transform: makeTransform(), render: { mesh: "char.glb" } }]),
    createFake2DCanvas(),
  );
  glPlayer.meshes.set("char.glb", baseMesh);
  const glHero = glPlayer.entities.get("hero");
  const glPos = new Float32Array([0, 0, 0, 1, 0, 0, 1, 1.5, 0, 0, 1.5, 0]);
  glHero.skinnedVertices = glPos;
  await initMeshRenderer(glPlayer, {
    renderer: "webgl",
    createCanvas: () => fakeGpu.createCanvas(),
  });
  assert.equal(glPlayer.rendererBackend, "webgl");
  glPlayer.render();
  const glLog = glPlayer.meshRenderer.canvas.webglLog;
  assert.equal(glLog.buffers.length, 2);
  glPos[7] = 4.25;
  glPlayer.render();
  assert.equal(glLog.buffers.length, 2, "WebGL must reuse VBOs for skinned updates");
  assert.equal(glLog.bufferSubDataCalls.length, 2);
  assert.equal(glLog.bufferSubDataCalls[0].data[VERTEX_FLOATS * 2 + 1], 4.25);
  glPlayer.meshRenderer.dispose();

  // Verify Canvas 2D fallback renders entity.skinnedTriangles when GPU renderers are disabled.
  const canvas2d = createFake2DCanvas();
  const softPlayer = new Player(
    makeScene([{ name: "hero", transform: makeTransform(), render: { mesh: "char.glb" } }]),
    canvas2d,
  );
  softPlayer.entities.get("hero").skinnedTriangles = [
    makeTriangle([-1, -1, 0], [1, -1, 0], [0, 1, 0]),
  ];
  await initMeshRenderer(softPlayer, { renderer: "canvas" });
  softPlayer.render();
  assert.ok(canvas2d.calls.some(([name]) => name === "moveTo"));
});

test("Player.load() auto-selects WebGPU from global navigator.gpu and falls back when globals reject", async (t) => {
  const origDoc = Object.getOwnPropertyDescriptor(globalThis, "document");
  const origNav = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  t.after(() => {
    if (origDoc) Object.defineProperty(globalThis, "document", origDoc);
    else delete globalThis.document;
    if (origNav) Object.defineProperty(globalThis, "navigator", origNav);
    else delete globalThis.navigator;
  });

  const fakeGpu = createFakeWebGPU();
  Object.defineProperty(globalThis, "document", {
    value: { createElement: (tag) => (tag === "canvas" ? fakeGpu.createCanvas() : {}) },
    configurable: true,
  });
  Object.defineProperty(globalThis, "navigator", {
    value: { gpu: fakeGpu.gpu },
    configurable: true,
  });

  const mainCanvas = createFake2DCanvas();
  const player = new Player(makeScene([], "3d"), mainCanvas);
  player.meshes.set("preloaded.glb", [makeTriangle([0, 0, 0], [1, 0, 0], [0, 1, 0])]);
  player.entities.set("prop", {
    name: "prop",
    transform: makeTransform([0, 0, -2]),
    render: { color: [1, 1, 1, 1] },
  });
  // Populate render.mesh after loadMesh scan isn't needed by using scene with no remote URLs.
  await player.load();
  assert.equal(player.rendererBackend, "webgpu");
  player.entities.get("prop").render.mesh = "preloaded.glb";
  player.render();
  assert.equal(fakeGpu.log.submits, 1);
  player.meshRenderer.dispose();

  // Now simulate unsupported navigator.gpu -> Player.load() falls back to WebGL.
  Object.defineProperty(globalThis, "navigator", {
    value: {},
    configurable: true,
  });
  const glPlayer = new Player(makeScene([], "3d"), createFake2DCanvas());
  glPlayer.meshes.set("preloaded.glb", [makeTriangle([0, 0, 0], [1, 0, 0], [0, 1, 0])]);
  await glPlayer.load();
  assert.equal(glPlayer.rendererBackend, "webgl");
  glPlayer.meshRenderer.dispose();
});

test("resolveEntityMesh hook, expanded multi-batch updates, topology rebuilds, and uncapturederror cleanup", async () => {
  const fakeGpu = createFakeWebGPU();
  const errors = [];
  const renderer = await createWebGPUMeshRenderer({
    gpu: fakeGpu.gpu,
    createCanvas: () => fakeGpu.createCanvas(),
    onUncapturedError: (err) => errors.push(err),
  });

  fakeGpu.emitUncapturedError(new Error("transient warning"));
  assert.equal(errors.length, 1);

  const tex1 = { width: 16, height: 16 };
  const tex2 = { width: 16, height: 16 };
  const multiMesh = [
    makeTriangle([0, 0, 0], [1, 0, 0], [0, 1, 0], { texture: tex1 }),
    makeTriangle([2, 0, 0], [3, 0, 0], [2, 1, 0], { texture: tex2 }),
  ];
  const player = new Player(
    makeScene([{ name: "rig", transform: makeTransform(), render: { mesh: "rig.glb" } }]),
    createFake2DCanvas(),
  );
  player.meshes.set("rig.glb", multiMesh);

  let poseVersion = 1;
  const expandedPositions = new Float32Array([
    0, 0, 1, 1, 0, 1, 0, 1, 1, 2, 0, 5, 3, 0, 5, 2, 1, 5,
  ]);
  player.resolveEntityMesh = (entity) =>
    entity.name === "rig"
      ? {
          key: "rig-skinned",
          triangles: multiMesh,
          positions: expandedPositions,
          version: poseVersion,
        }
      : null;

  renderer.draw(player, 320, 180);
  const rigEntry = renderer.cache.get("rig-skinned");
  assert.equal(rigEntry.batches.length, 2);
  assert.equal(rigEntry.batches[0].data[2], 1);
  assert.equal(rigEntry.batches[1].data[2], 5);

  // Update expanded positions via version bump.
  expandedPositions[11] = 9; // second triangle vertex 0 z -> 9
  poseVersion = 2;
  renderer.draw(player, 320, 180);
  assert.equal(rigEntry.batches[1].data[2], 9);

  // Topology change via updateMeshVertices destroys old vertex buffers and rebuilds.
  const prevBuf0 = rigEntry.batches[0].vertexBuffer;
  const prevBuf1 = rigEntry.batches[1].vertexBuffer;
  assert.equal(
    renderer.updateMeshVertices("rig-skinned", [makeTriangle([0, 0, 0], [1, 0, 0], [0, 1, 0])]),
    true,
  );
  assert.equal(prevBuf0.destroyed, true);
  assert.equal(prevBuf1.destroyed, true);
  assert.equal(renderer.cache.get("rig-skinned").batches.length, 1);

  renderer.dispose();
  fakeGpu.emitUncapturedError(new Error("after dispose"));
  assert.equal(errors.length, 1, "uncapturederror listener must be removed on dispose");
});

test("Repeated resize keeps live attachment textures bounded, handles swapchain mismatch, clamps limits, and recovers from partial allocation failure", async () => {
  // 1. Repeated resizes + zero/non-finite collapse leave zero leaked attachment textures.
  {
    const fakeGpu = createFakeWebGPU({ maxTextureDimension2D: 2048 });
    const player = new Player(
      makeScene([{ name: "a", transform: makeTransform(), render: { mesh: "m.glb" } }]),
      createFake2DCanvas(),
    );
    player.meshes.set("m.glb", [makeTriangle([0, 0, 0], [1, 0, 0], [0, 1, 0])]);
    const renderer = await createWebGPUMeshRenderer({
      gpu: fakeGpu.gpu,
      createCanvas: () => fakeGpu.createCanvas(),
    });

    const sizes = [
      [640, 360],
      [800, 600],
      [1280, 720],
      [1920, 1080],
      [3000, 2500], // exceeds maxTextureDimension2D -> clamped to 2048x2048
      [1024, 576],
    ];
    for (let round = 0; round < 10; round++) {
      for (const [w, h] of sizes) {
        renderer.draw(player, w, h);
        const liveAttachments = fakeGpu
          .liveTextures()
          .filter((t) => (t.usage & GPU_TEXTURE_USAGE.RENDER_ATTACHMENT) !== 0);
        assert.equal(liveAttachments.length, 2, "must keep only 1 depth + 1 MSAA live");
      }
    }
    // 60 unique resizes -> 120 attachment textures created, 118 destroyed, 2 live.
    const attachmentCreated = fakeGpu.log.textures.filter(
      (t) => (t.usage & GPU_TEXTURE_USAGE.RENDER_ATTACHMENT) !== 0,
    );
    assert.equal(attachmentCreated.length, 120);
    assert.equal(
      attachmentCreated.filter((t) => t.destroyed).length,
      118,
    );
    assert.equal(fakeGpu.log.doubleDestroyedTextures, 0);

    // Oversized draw clamped cleanly to maxTextureDimension2D.
    renderer.draw(player, 4096, 3000);
    assert.equal(renderer.depthTexture.width, 2048);
    assert.equal(renderer.depthTexture.height, 2048);

    // Zero or non-finite dimensions release attachment textures cleanly.
    renderer.draw(player, 0, 720);
    assert.equal(renderer.depthTexture, null);
    assert.equal(renderer.msaaTexture, null);
    assert.equal(
      fakeGpu.liveTextures().filter((t) => (t.usage & GPU_TEXTURE_USAGE.RENDER_ATTACHMENT) !== 0)
        .length,
      0,
    );
    renderer.draw(player, Infinity, 720);
    assert.equal(renderer.depthTexture, null);

    renderer.dispose();
    assert.equal(fakeGpu.liveBuffers().length, 0);
    assert.equal(fakeGpu.liveTextures().length, 0);
  }

  // 2. Swapchain size differing from requested canvas size allocates attachments once, not every frame.
  {
    const fakeGpu = createFakeWebGPU({
      swapchainSize: { width: 640, height: 360 },
    });
    const player = new Player(
      makeScene([{ name: "a", transform: makeTransform(), render: { mesh: "m.glb" } }]),
      createFake2DCanvas(),
    );
    player.meshes.set("m.glb", [makeTriangle([0, 0, 0], [1, 0, 0], [0, 1, 0])]);
    const renderer = await createWebGPUMeshRenderer({
      gpu: fakeGpu.gpu,
      createCanvas: () => fakeGpu.createCanvas(),
    });

    for (let i = 0; i < 30; i++) {
      renderer.draw(player, 1280, 720);
    }
    const attachmentTextures = fakeGpu.log.textures.filter(
      (t) => (t.usage & GPU_TEXTURE_USAGE.RENDER_ATTACHMENT) !== 0,
    );
    // Previously this thrashed 4 attachment textures per frame (120 created); now strictly 2 total.
    assert.equal(attachmentTextures.length, 2);
    assert.equal(attachmentTextures[0].width, 640);
    assert.equal(attachmentTextures[0].height, 360);
    assert.equal(fakeGpu.log.destroyedTextures.length, 0);
    renderer.dispose();
    assert.equal(fakeGpu.liveTextures().length, 0);
  }

  // 3. Partial failure in ensureAttachmentTextures destroys newly created depth texture and recovers.
  {
    let failNextMsaa = false;
    const fakeGpu = createFakeWebGPU({
      failCreateTexture: (desc) => {
        if (failNextMsaa && desc.format !== "depth24plus" && (desc.sampleCount ?? 1) > 1) {
          failNextMsaa = false;
          return "MSAA OOM";
        }
        return false;
      },
    });
    const player = new Player(
      makeScene([{ name: "a", transform: makeTransform(), render: { mesh: "m.glb" } }]),
      createFake2DCanvas(),
    );
    player.meshes.set("m.glb", [makeTriangle([0, 0, 0], [1, 0, 0], [0, 1, 0])]);
    const renderer = await createWebGPUMeshRenderer({
      gpu: fakeGpu.gpu,
      createCanvas: () => fakeGpu.createCanvas(),
    });

    renderer.draw(player, 640, 360);
    failNextMsaa = true;
    assert.throws(() => renderer.draw(player, 1920, 1080), /MSAA OOM/);
    // Both previous attachments and the partial depth texture must be destroyed.
    const liveAttachments = fakeGpu
      .liveTextures()
      .filter((t) => (t.usage & GPU_TEXTURE_USAGE.RENDER_ATTACHMENT) !== 0);
    assert.equal(liveAttachments.length, 0);
    assert.equal(renderer.depthTexture, null);
    assert.equal(renderer.targetWidth, 0);

    // Subsequent draw at original size allocates clean attachments instead of using destroyed ones.
    renderer.draw(player, 640, 360);
    assert.equal(renderer.depthTexture.destroyed, false);
    assert.equal(renderer.msaaTexture.destroyed, false);
    renderer.dispose();
    assert.equal(fakeGpu.liveTextures().length, 0);
    assert.equal(fakeGpu.log.doubleDestroyedTextures, 0);
  }
});

test("Device loss releases all GPU resources and listeners immediately, aborts mid-init loss, and avoids leaks across repeated loss cycles", async () => {
  // 1. Standalone device.lost (without caller calling dispose, and with throwing onDeviceLost).
  {
    const fakeGpu = createFakeWebGPU();
    const tex = { width: 32, height: 32, tag: "hero-tex" };
    const player = new Player(
      makeScene([{ name: "hero", transform: makeTransform(), render: { mesh: "hero.glb" } }]),
      createFake2DCanvas(),
    );
    player.meshes.set("hero.glb", [
      makeTriangle([0, 0, 0], [1, 0, 0], [0, 1, 0], { texture: tex }),
    ]);

    let lostCallbacks = 0;
    const errors = [];
    const renderer = await createWebGPUMeshRenderer({
      gpu: fakeGpu.gpu,
      createCanvas: () => fakeGpu.createCanvas(),
      onUncapturedError: (e) => errors.push(e),
      onDeviceLost: () => {
        lostCallbacks++;
        throw new Error("user callback threw");
      },
    });
    renderer.draw(player, 640, 360);
    assert.ok(fakeGpu.liveBuffers().length >= 3);
    assert.ok(fakeGpu.liveTextures().length >= 4);
    assert.equal(fakeGpu.activeListenerCount("uncapturederror"), 1);

    fakeGpu.triggerDeviceLost("unknown", "driver TDR");
    await Promise.resolve();
    await Promise.resolve();

    assert.equal(renderer.lost, true);
    assert.equal(lostCallbacks, 1);
    assert.equal(fakeGpu.liveBuffers().length, 0, "all buffers must be destroyed on device loss");
    assert.equal(fakeGpu.liveTextures().length, 0, "all textures must be destroyed on device loss");
    assert.equal(fakeGpu.activeListenerCount("uncapturederror"), 0);
    assert.equal(fakeGpu.log.unconfigured, 1);
    assert.equal(renderer.cache.size, 0);
    assert.equal(renderer.textures.size, 0);

    fakeGpu.emitUncapturedError(new Error("late error"));
    assert.equal(errors.length, 0);
    assert.throws(() => renderer.draw(player, 640, 360), /driver TDR/);

    // Subsequent dispose is idempotent: no double destroy, no double unconfigure.
    renderer.dispose();
    renderer.dispose();
    assert.equal(fakeGpu.log.doubleDestroyedBuffers, 0);
    assert.equal(fakeGpu.log.doubleDestroyedTextures, 0);
    assert.equal(fakeGpu.log.unconfigured, 1);
    assert.equal(fakeGpu.log.deviceDestroyCount, 1);
  }

  // 2. Device lost mid-async initialization aborts cleanly without allocating static resources.
  {
    let triggerLost;
    const fakeGpu = createFakeWebGPU({
      onPipelineAsync: async () => {
        triggerLost("unknown", "lost during pipeline compile");
        await Promise.resolve();
      },
    });
    triggerLost = fakeGpu.triggerDeviceLost;

    let lostCallbackFired = false;
    await assert.rejects(
      createWebGPUMeshRenderer({
        gpu: fakeGpu.gpu,
        createCanvas: () => fakeGpu.createCanvas(),
        onDeviceLost: () => {
          lostCallbackFired = true;
        },
      }),
      /lost during pipeline compile/,
    );
    await Promise.resolve();
    assert.equal(lostCallbackFired, false);
    assert.equal(fakeGpu.log.buffers.length, 0);
    assert.equal(fakeGpu.log.textures.length, 0);
    assert.equal(fakeGpu.log.unconfigured, 1);
    assert.equal(fakeGpu.log.deviceDestroyed, true);
  }

  // 3. Repeated device-loss + recreation cycles leave zero cumulative leaked resources.
  for (let cycle = 0; cycle < 10; cycle++) {
    const fakeGpu = createFakeWebGPU();
    const player = new Player(
      makeScene([{ name: "a", transform: makeTransform(), render: { mesh: "m.glb" } }]),
      createFake2DCanvas(),
    );
    player.meshes.set("m.glb", [
      makeTriangle([0, 0, 0], [1, 0, 0], [0, 1, 0], { texture: { width: 16, height: 16 } }),
    ]);
    const renderer = await createWebGPUMeshRenderer({
      gpu: fakeGpu.gpu,
      createCanvas: () => fakeGpu.createCanvas(),
      onUncapturedError: () => {},
    });
    renderer.draw(player, 320, 180);
    fakeGpu.triggerDeviceLost("unknown", `cycle-${cycle}`);
    await Promise.resolve();
    await Promise.resolve();
    assert.equal(fakeGpu.liveBuffers().length, 0);
    assert.equal(fakeGpu.liveTextures().length, 0);
    assert.equal(fakeGpu.activeListenerCount("uncapturederror"), 0);
    renderer.dispose();
    assert.equal(fakeGpu.log.doubleDestroyedBuffers, 0);
    assert.equal(fakeGpu.log.doubleDestroyedTextures, 0);
  }
});

test("Failed initialization and runtime allocation failures avoid wasted allocations and leak zero GPU resources", async () => {
  // 1. Pipeline validation failure allocates zero buffers, textures, samplers, or texture writes.
  {
    const fakeGpu = createFakeWebGPU({ validationErrorOnPipeline: "pipeline rejected" });
    await assert.rejects(
      createWebGPUMeshRenderer({
        gpu: fakeGpu.gpu,
        createCanvas: () => fakeGpu.createCanvas(),
      }),
      /pipeline rejected/,
    );
    assert.equal(fakeGpu.log.buffers.length, 0);
    assert.equal(fakeGpu.log.textures.length, 0);
    assert.equal(fakeGpu.log.samplers.length, 0);
    assert.equal(fakeGpu.log.textureWrites.length, 0);
    assert.equal(fakeGpu.log.unconfigured, 1);
    assert.equal(fakeGpu.log.deviceDestroyed, true);
  }

  // 2. Context configure failure destroys device without calling unconfigure.
  {
    const fakeGpu = createFakeWebGPU({ failConfigure: "unsupported format" });
    await assert.rejects(
      createWebGPUMeshRenderer({
        gpu: fakeGpu.gpu,
        createCanvas: () => fakeGpu.createCanvas(),
      }),
      /unsupported format/,
    );
    assert.equal(fakeGpu.log.unconfigured, 0);
    assert.equal(fakeGpu.log.deviceDestroyed, true);
  }

  // 3. Partial failures during static resource setup destroy every earlier buffer/texture even if unconfigure throws.
  const partialConfigs = [
    { failCreateBuffer: (_desc, n) => (n === 2 ? "draw buffer OOM" : false), failUnconfigure: true },
    { failCreateBindGroup: (_desc, n) => (n === 2 ? "draw bindGroup invalid" : false) },
    { failCreateTexture: () => "white texture OOM" },
    { failWriteTexture: "white upload failed" },
    { failCreateBindGroup: (_desc, n) => (n === 3 ? "white bindGroup invalid" : false) },
  ];
  for (const cfg of partialConfigs) {
    const fakeGpu = createFakeWebGPU(cfg);
    await assert.rejects(
      createWebGPUMeshRenderer({
        gpu: fakeGpu.gpu,
        createCanvas: () => fakeGpu.createCanvas(),
      }),
    );
    assert.equal(
      fakeGpu.liveBuffers().length,
      0,
      `leaked buffers for config ${JSON.stringify(cfg)}`,
    );
    assert.equal(
      fakeGpu.liveTextures().length,
      0,
      `leaked textures for config ${JSON.stringify(cfg)}`,
    );
    assert.equal(fakeGpu.log.deviceDestroyed, true);
  }

  // 4. Texture upload failure in getTextureBindGroup destroys the temporary texture; ensureDrawUniformCapacity failure preserves old buffer.
  {
    let failGrowBindGroup = false;
    const fakeGpu = createFakeWebGPU({
      failExternalImageCopy: true,
      failCreateBindGroup: () => (failGrowBindGroup ? "grow bindGroup failed" : false),
    });
    const renderer = await createWebGPUMeshRenderer({
      gpu: fakeGpu.gpu,
      createCanvas: () => fakeGpu.createCanvas(),
    });
    assert.throws(
      () => renderer.getTextureBindGroup({ width: 32, height: 32 }),
      /copyExternalImageToTexture failed/,
    );
    // Only the 1x1 white texture remains live; failed upload texture was destroyed.
    assert.equal(fakeGpu.liveTextures().length, 1);

    const prevDrawBuf = renderer.drawUniformBuffer;
    const prevCapacity = renderer.drawCapacity;
    failGrowBindGroup = true;
    assert.throws(() => renderer.ensureDrawUniformCapacity(200), /grow bindGroup failed/);
    assert.equal(renderer.drawUniformBuffer, prevDrawBuf);
    assert.equal(renderer.drawCapacity, prevCapacity);
    assert.equal(prevDrawBuf.destroyed, false);
    // Only sceneUniformBuffer and the preserved drawUniformBuffer remain live.
    assert.equal(fakeGpu.liveBuffers().length, 2);

    renderer.dispose();
    assert.equal(fakeGpu.liveBuffers().length, 0);
    assert.equal(fakeGpu.liveTextures().length, 0);
  }
});

test("Animated mesh churn frees despawned entity buffers and textures, reuses buffers across fluctuating triangle counts, and handles empty-to-nonempty transitions", async () => {
  // 1. Spawn/despawn churn with unique textures via both world.despawnEntity(name) and player.entities.delete(name).
  {
    const fakeGpu = createFakeWebGPU();
    const sharedTex = { width: 32, height: 32, tag: "shared" };
    const staticMesh = [makeTriangle([0, 0, 0], [1, 0, 0], [0, 1, 0], { texture: sharedTex })];
    const player = new Player(
      makeScene([{ name: "floor", transform: makeTransform(), render: { mesh: "floor.glb" } }]),
      createFake2DCanvas(),
    );
    player.meshes.set("floor.glb", staticMesh);

    await initMeshRenderer(player, {
      gpu: fakeGpu.gpu,
      createCanvas: () => fakeGpu.createCanvas(),
    });
    const renderer = player.meshRenderer;
    player.render();

    const baseLiveBuffers = fakeGpu.liveBuffers().length;
    const baseLiveTextures = fakeGpu.liveTextures().length;

    for (let i = 0; i < 40; i++) {
      const name = `enemy_${i}`;
      const enemyTex = { width: 16, height: 16, tag: name };
      player.entities.set(name, {
        name,
        transform: makeTransform([i, 0, -4]),
        render: { mesh: "floor.glb", color: [1, 1, 1, 1] },
        skinnedTriangles: [
          makeTriangle([0, 0, 0], [1, 0, 0], [0, 1, 0], { texture: enemyTex }),
          makeTriangle([1, 0, 0], [2, 0, 0], [1, 1, 0], { texture: sharedTex }),
        ],
      });
      player.render();

      if (i % 2 === 0) {
        // Real despawn path in kardyn.js calls invalidateMesh(entityName).
        assert.equal(player.world.despawnEntity(name), true);
        assert.equal(renderer.cache.has(`entity:${name}:floor.glb`), false);
        assert.equal(renderer.textures.has(enemyTex), false);
      } else {
        // Direct deletion without invalidateMesh is pruned automatically on the next draw.
        player.entities.delete(name);
        player.render();
        assert.equal(renderer.cache.has(`entity:${name}:floor.glb`), false);
        assert.equal(renderer.textures.has(enemyTex), false);
      }
      // Shared texture used by static floor must remain cached and undestroyed.
      assert.equal(renderer.textures.has(sharedTex), true);
    }

    assert.equal(renderer.entityCacheKeys.size, 0);
    assert.equal(renderer.cache.size, 1);
    assert.equal(fakeGpu.liveBuffers().length, baseLiveBuffers);
    assert.equal(fakeGpu.liveTextures().length, baseLiveTextures);

    // Switching an entity from skinned back to static or to a new mesh immediately frees its old entity cache.
    const heroTex = { width: 16, height: 16, tag: "hero" };
    player.entities.set("hero", {
      name: "hero",
      transform: makeTransform([0, 0, -2]),
      render: { mesh: "floor.glb", color: [1, 1, 1, 1] },
      skinnedTriangles: [makeTriangle([0, 0, 0], [1, 0, 0], [0, 1, 0], { texture: heroTex })],
    });
    player.render();
    assert.equal(renderer.textures.has(heroTex), true);
    delete player.entities.get("hero").skinnedTriangles;
    player.render();
    assert.equal(renderer.entityCacheKeys.size, 0);
    assert.equal(renderer.textures.has(heroTex), false);
    assert.equal(fakeGpu.liveBuffers().length, baseLiveBuffers);
    assert.equal(fakeGpu.liveTextures().length, baseLiveTextures);

    renderer.dispose();
    assert.equal(fakeGpu.liveBuffers().length, 0);
    assert.equal(fakeGpu.liveTextures().length, 0);
  }

  // 2. Fluctuating triangle counts reuse vertex buffers with geometric growth, shrink after large spikes, and recover from empty [].
  {
    const fakeGpu = createFakeWebGPU();
    const player = new Player(
      makeScene([{ name: "ribbon", transform: makeTransform(), render: { mesh: "ribbon.glb" } }]),
      createFake2DCanvas(),
    );
    const ribbon = player.entities.get("ribbon");
    const makeTris = (n, offset = 0) =>
      Array.from({ length: n }, (_, i) =>
        makeTriangle([i + offset, 0, 0], [i + 1 + offset, 0, 0], [i + offset, 1, 0]),
      );

    const renderer = await createWebGPUMeshRenderer({
      gpu: fakeGpu.gpu,
      createCanvas: () => fakeGpu.createCanvas(),
    });

    // Empty first frame -> non-empty second frame must rebuild and draw instead of staying stuck empty.
    ribbon.skinnedTriangles = [];
    renderer.draw(player, 640, 360);
    assert.equal(fakeGpu.log.passes[0].draws.length, 0);

    ribbon.skinnedTriangles = makeTris(8);
    renderer.draw(player, 640, 360);
    assert.equal(fakeGpu.log.passes[1].draws.length, 1);
    assert.equal(fakeGpu.log.passes[1].draws[0].vertexCount, 24);

    // Fluctuate across 20 frames between 4 and 16 triangles -> geometric growth allocates at most 2 buffers total.
    const counts = [10, 6, 12, 8, 15, 7, 14, 9, 16, 5, 11, 13, 6, 16, 8, 12, 4, 15, 9, 14];
    for (let f = 0; f < counts.length; f++) {
      ribbon.skinnedTriangles = makeTris(counts[f], f * 0.1);
      renderer.draw(player, 640, 360);
    }
    const vertexBuffersAfterFluctuation = fakeGpu.log.buffers.filter(
      (b) => (b.usage & GPU_BUFFER_USAGE.VERTEX) !== 0,
    );
    // Initial (8 tris) -> geometric grow (16 tris) covers all 20 frames without further buffer churn.
    assert.equal(vertexBuffersAfterFluctuation.length, 2);
    assert.equal(
      vertexBuffersAfterFluctuation.filter((b) => !b.destroyed).length,
      1,
    );

    // Large transient spike (200 tris = 28,800 bytes) then drop back to 4 tris reclaims oversized buffer.
    ribbon.skinnedTriangles = makeTris(200);
    renderer.draw(player, 640, 360);
    const spikeCapacity = renderer.cache.get("entity:ribbon:ribbon.glb").batches[0].capacityBytes;
    assert.ok(spikeCapacity >= 200 * 3 * VERTEX_FLOATS * 4);

    ribbon.skinnedTriangles = makeTris(4);
    renderer.draw(player, 640, 360);
    const shrunkCapacity = renderer.cache.get("entity:ribbon:ribbon.glb").batches[0].capacityBytes;
    assert.ok(shrunkCapacity < spikeCapacity / 2, "must shrink oversized dynamic vertex buffer");
    assert.equal(
      fakeGpu.liveBuffers().filter((b) => (b.usage & GPU_BUFFER_USAGE.VERTEX) !== 0).length,
      1,
    );

    renderer.dispose();
  }
});

test("Avoidable per-frame work: uniform dirty tracking, vertex buffer deduplication, unchanged skin skips, camera shake, and single-pass camera-space draws", async () => {
  const fakeGpu = createFakeWebGPU();
  const sharedMesh = [makeTriangle([0, 0, 0], [1, 0, 0], [0, 1, 0])];
  const entities = Array.from({ length: 20 }, (_, i) => ({
    name: `prop_${i}`,
    transform: makeTransform([i, 0, -5]),
    render: { mesh: "shared.glb", color: [1, 1, 1, 1] },
  }));
  const player = new Player(makeScene(entities), createFake2DCanvas());
  player.meshes.set("shared.glb", sharedMesh);

  const renderer = await createWebGPUMeshRenderer({
    gpu: fakeGpu.gpu,
    createCanvas: () => fakeGpu.createCanvas(),
  });

  // Frame 1: initial scene + draw uniform upload.
  renderer.draw(player, 800, 600);
  const uniformWritesAfterFrame1 = fakeGpu.log.bufferWrites.filter(
    (w) => (w.buffer.usage & GPU_BUFFER_USAGE.UNIFORM) !== 0,
  ).length;
  assert.equal(uniformWritesAfterFrame1, 2);
  // 20 entities sharing 1 mesh bind the vertex buffer only ONCE per pass (not 20 times).
  assert.equal(fakeGpu.log.passes[0].vertexBuffers.length, 1);
  assert.equal(fakeGpu.log.passes[0].draws.length, 20);

  // Frames 2..10 with identical camera & entity transforms: ZERO uniform writeBuffer calls.
  for (let i = 0; i < 9; i++) {
    renderer.draw(player, 800, 600);
  }
  const uniformWritesAfterIdle = fakeGpu.log.bufferWrites.filter(
    (w) => (w.buffer.usage & GPU_BUFFER_USAGE.UNIFORM) !== 0,
  ).length;
  assert.equal(uniformWritesAfterIdle, uniformWritesAfterFrame1);

  // Moving ONLY entity 12 uploads ONLY 80 bytes at slot 12 (not all 20 slots = 5,120 bytes).
  player.entities.get("prop_12").transform.position[1] = 3.25;
  renderer.draw(player, 800, 600);
  const drawWrites = fakeGpu.log.bufferWrites.filter((w) => w.buffer === renderer.drawUniformBuffer);
  const lastDrawWrite = drawWrites[drawWrites.length - 1];
  assert.equal(lastDrawWrite.bufferOffset, 12 * renderer.drawStride);
  assert.equal(lastDrawWrite.byteLength, DRAW_UNIFORM_BYTES);
  assert.equal(lastDrawWrite.snapshot[7], 3.25);

  // Camera shake via player.renderCamera updates scene uniform buffer immediately.
  const sceneWritesBeforeShake = fakeGpu.log.bufferWrites.filter(
    (w) => w.buffer === renderer.sceneUniformBuffer,
  ).length;
  player.shake = { intensity: 1, remaining: 0.25, duration: 0.25, offset: [0.5, -0.25, 0] };
  renderer.draw(player, 800, 600);
  const sceneWritesAfterShake = fakeGpu.log.bufferWrites.filter(
    (w) => w.buffer === renderer.sceneUniformBuffer,
  );
  assert.equal(sceneWritesAfterShake.length, sceneWritesBeforeShake + 1);
  assert.equal(sceneWritesAfterShake[sceneWritesAfterShake.length - 1].snapshot[0], 0.5);
  assert.equal(sceneWritesAfterShake[sceneWritesAfterShake.length - 1].snapshot[1], 1.75);
  player.shake = { intensity: 0, remaining: 0, duration: 0, offset: null };

  // Fresh skinnedTriangles arrays with identical float64 vertex values skip redundant GPU vertex writes.
  const texA = { width: 16, height: 16, tag: "A" };
  const texB = { width: 16, height: 16, tag: "B" };
  player.entities.set("npc", {
    name: "npc",
    transform: makeTransform([0, 0, -3]),
    render: { mesh: "npc.glb", color: [1, 1, 1, 1] },
    skinnedTriangles: [
      makeTriangle([0.1, 0.2, 0.3], [1.1, 0.2, 0.3], [0.1, 1.2, 0.3], {
        texture: texA,
        color: [0.8, 0.4, 0.2, 1],
      }),
      makeTriangle([2.1, 0.2, 0.3], [3.1, 0.2, 0.3], [2.1, 1.2, 0.3], {
        texture: texB,
        color: [0.8, 0.4, 0.2, 1],
      }),
    ],
  });
  renderer.draw(player, 800, 600);
  const npcVertexWritesAfterFirst = fakeGpu.log.bufferWrites.filter(
    (w) => (w.buffer.usage & GPU_BUFFER_USAGE.VERTEX) !== 0,
  ).length;

  for (let frame = 0; frame < 8; frame++) {
    player.entities.get("npc").skinnedTriangles = [
      makeTriangle([0.1, 0.2, 0.3], [1.1, 0.2, 0.3], [0.1, 1.2, 0.3], {
        texture: texA,
        color: [0.8, 0.4, 0.2, 1],
      }),
      makeTriangle([2.1, 0.2, 0.3], [3.1, 0.2, 0.3], [2.1, 1.2, 0.3], {
        texture: texB,
        color: [0.8, 0.4, 0.2, 1],
      }),
    ];
    renderer.draw(player, 800, 600);
  }
  const npcVertexWritesAfterUnchanged = fakeGpu.log.bufferWrites.filter(
    (w) => (w.buffer.usage & GPU_BUFFER_USAGE.VERTEX) !== 0,
  ).length;
  assert.equal(
    npcVertexWritesAfterUnchanged,
    npcVertexWritesAfterFirst,
    "identical skinnedTriangles frames must skip GPU writeBuffer",
  );

  // Deforming ONLY batch 1 uploads ONLY 1 batch (not both).
  player.entities.get("npc").skinnedTriangles = [
    makeTriangle([0.1, 0.2, 0.3], [1.1, 0.2, 0.3], [0.1, 1.2, 0.3], {
      texture: texA,
      color: [0.8, 0.4, 0.2, 1],
    }),
    makeTriangle([2.1, 0.9, 0.3], [3.1, 0.2, 0.3], [2.1, 1.2, 0.3], {
      texture: texB,
      color: [0.8, 0.4, 0.2, 1],
    }),
  ];
  renderer.draw(player, 800, 600);
  const npcVertexWritesAfterPartial = fakeGpu.log.bufferWrites.filter(
    (w) => (w.buffer.usage & GPU_BUFFER_USAGE.VERTEX) !== 0,
  ).length;
  assert.equal(npcVertexWritesAfterPartial, npcVertexWritesAfterUnchanged + 1);

  // Camera-space-only scene collapses into a single clear+resolve render pass.
  const camOnlyPlayer = new Player(
    makeScene([
      {
        name: "viewmodel",
        transform: makeTransform([0.2, -0.3, -0.7], [10, 20, 0], [1, 1, 1]),
        render: { mesh: "shared.glb", camera_space: true, color: [1, 1, 1, 1] },
      },
    ]),
    createFake2DCanvas(),
  );
  camOnlyPlayer.meshes.set("shared.glb", sharedMesh);
  fakeGpu.log.passes.length = 0;
  renderer.draw(camOnlyPlayer, 800, 600);
  assert.equal(fakeGpu.log.passes.length, 1);
  assert.equal(fakeGpu.log.passes[0].desc.colorAttachments[0].loadOp, "clear");
  assert.equal(fakeGpu.log.passes[0].desc.colorAttachments[0].resolveTarget.isSwapchain, true);
  assert.equal(fakeGpu.log.passes[0].draws.length, 1);

  // Verify writeDrawUniforms camera-space math against explicit camToWorld basis projection.
  const pitchedPlayer = new Player(
    makeScene(
      [
        {
          name: "vm",
          transform: makeTransform([0.5, -0.25, -1.5], [0, 0, 0], [2, 3, 4]),
          render: { mesh: "shared.glb", camera_space: true },
        },
      ],
      "3d",
      { camera: { position: [1, 2, 3], target: [1, 1, -1], fov_deg: 50 } },
    ),
    createFake2DCanvas(),
  );
  const sceneBuf = new Float32Array(SCENE_UNIFORM_FLOATS);
  const frame = writeSceneUniforms(sceneBuf, pitchedPlayer, 800, 600);
  const drawBuf = new Float32Array(20);
  writeDrawUniforms(drawBuf, 0, pitchedPlayer.entities.get("vm"), pitchedPlayer, frame, true);
  const expectedOrigin = [
    frame.eye[0] + frame.right[0] * 0.5 + frame.up[0] * -0.25 - frame.forward[0] * -1.5,
    frame.eye[1] + frame.right[1] * 0.5 + frame.up[1] * -0.25 - frame.forward[1] * -1.5,
    frame.eye[2] + frame.right[2] * 0.5 + frame.up[2] * -0.25 - frame.forward[2] * -1.5,
  ];
  assertApproxArray([drawBuf[3], drawBuf[7], drawBuf[11]], expectedOrigin);
  assertApproxArray(
    [drawBuf[0], drawBuf[1], drawBuf[2]],
    frame.right.map((v) => v * 2),
  );
  assertApproxArray(
    [drawBuf[4], drawBuf[5], drawBuf[6]],
    frame.up.map((v) => v * 3),
  );
  assertApproxArray(
    [drawBuf[8], drawBuf[9], drawBuf[10]],
    frame.forward.map((v) => -v * 4),
  );

  renderer.dispose();
});

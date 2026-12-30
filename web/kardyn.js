import { createPhysicsEngine } from "./physics.mjs";
import { createAnimationSystem, parseGltfRig } from "./animation.mjs";
import { createGameplayRuntime, SceneStorage } from "./gameplay.mjs";
import { createScriptSessionClient, createWorldNetworkAdapter } from "./net.mjs";
import { createUiAudioInput } from "./ui_audio_input.mjs";

// Query strings on entry scripts alone do not reset imported helpers. Keep
// one module map per activation, sharing dependencies across script entries.
async function loadSceneModules(player, urls, cacheBust) {
  let load = (url) => import(url);
  let hooks;
  if (player.scene.isolate_modules && urls.length) {
    if (typeof document !== "undefined") {
      const frame = document.createElement("iframe");
      frame.hidden = true;
      player.moduleFrame = frame;
      document.body.append(frame);
      await new Promise((resolve, reject) => {
        const loader = frame.contentDocument.createElement("script");
        loader.onload = resolve;
        loader.onerror = () => reject(new Error("Cannot load scene script loader"));
        loader.src = new URL("./script_loader.js", import.meta.url).href;
        frame.contentDocument.head.append(loader);
      });
      load = frame.contentWindow.importSceneScript;
    } else {
      // The Node replay harness has no windows. Propagate a unique URL key
      // through just this graph while resolving its static imports.
      const { registerHooks } = await import("node:module");
      const id = crypto.randomUUID();
      const key = "__kardynScene";
      for (const url of urls) url.searchParams.set(key, id);
      hooks = registerHooks({
        resolve(specifier, context, nextResolve) {
          const result = nextResolve(specifier, context);
          if (!context.parentURL?.startsWith("file:") ||
              new URL(context.parentURL).searchParams.get(key) !== id ||
              !result.url.startsWith("file:")) return result;
          const target = new URL(result.url);
          target.searchParams.set(key, id);
          return { ...result, url: target.href };
        },
      });
    }
  } else if (cacheBust) {
    for (const url of urls) url.searchParams.set("run", cacheBust);
  }
  try {
    const modules = [];
    for (const url of urls) modules.push(await load(url.href));
    return modules;
  } finally {
    hooks?.deregister();
  }
}

// Dependency-free scene player. Simulation uses a fixed clock independent of rendering.
function finiteTuple(value, length) {
  if (!Array.isArray(value) || value.length !== length) return false;
  for (let i = 0; i < length; i++) if (!Number.isFinite(value[i])) return false;
  return true;
}
const vec = (a = [0, 0, 0]) => ({ x: a[0], y: a[1], z: a[2] });
const add = (a, b) => a.map((v, i) => v + b[i]);
const sub = (a, b) => a.map((v, i) => v - b[i]);
const dot = (a, b) => a.reduce((v, x, i) => v + x * b[i], 0);
const mul = (a, s) => a.map((v) => v * s);
const focalScale = (camera, aspect) => {
  const tangent = Math.tan(((camera.fov_deg || 50) * Math.PI) / 360);
  return Math.min(1, aspect / (camera.fit_aspect || aspect)) / tangent;
};
const unit = (a) => mul(a, 1 / (Math.hypot(...a) || 1));
const cross = (a, b) => [
  a[1] * b[2] - a[2] * b[1],
  a[2] * b[0] - a[0] * b[2],
  a[0] * b[1] - a[1] * b[0],
];
const clamp = (x, a = 0, b = 1) => Math.max(a, Math.min(b, x));
const css = (c = [1, 1, 1, 1]) =>
  `rgba(${c
    .slice(0, 3)
    .map((v) => Math.round(clamp(v) * 255))
    .join(",")},${c[3] ?? 1})`;
function rotate(p, degrees) {
  let [x, y, z] = p;
  for (let i = 0; i < 3; i++) {
    const c = Math.cos((degrees[i] * Math.PI) / 180),
      s = Math.sin((degrees[i] * Math.PI) / 180);
    if (i === 0) [y, z] = [y * c - z * s, y * s + z * c];
    if (i === 1) [x, z] = [x * c + z * s, -x * s + z * c];
    if (i === 2) [x, y] = [x * c - y * s, x * s + y * c];
  }
  return [x, y, z];
}
function quaternion(d) {
  const [x, y, z] = d.map((v) => (v * Math.PI) / 360),
    c = [Math.cos(x), Math.cos(y), Math.cos(z)],
    s = [Math.sin(x), Math.sin(y), Math.sin(z)];
  return {
    x: s[0] * c[1] * c[2] + c[0] * s[1] * s[2],
    y: c[0] * s[1] * c[2] - s[0] * c[1] * s[2],
    z: c[0] * c[1] * s[2] + s[0] * s[1] * c[2],
    w: c[0] * c[1] * c[2] - s[0] * s[1] * s[2],
  };
}
async function fetchOK(url) {
  const r = await fetch(url);
  if (!r.ok) throw new Error(`HTTP ${r.status}: ${url}`);
  return r;
}
const imageAt = (url) =>
  new Promise((resolve, reject) => {
    const i = new Image();
    i.onload = () => resolve(i);
    i.onerror = () => reject(new Error(`Image failed: ${url}`));
    i.src = url;
  });

// Load static glTF/GLB geometry, node transforms, base colors and embedded/external textures.
async function loadMesh(url, animation, path) {
  const bytes = await (await fetchOK(url)).arrayBuffer();
  let gltf, binary;
  if (new DataView(bytes).getUint32(0, true) === 0x46546c67) {
    const v = new DataView(bytes);
    for (let p = 12; p < bytes.byteLength;) {
      const n = v.getUint32(p, true),
        type = v.getUint32(p + 4, true),
        chunk = bytes.slice(p + 8, p + 8 + n);
      if (type === 0x4e4f534a)
        gltf = JSON.parse(new TextDecoder().decode(chunk));
      if (type === 0x004e4942) binary = chunk;
      p += 8 + n;
    }
  } else gltf = JSON.parse(new TextDecoder().decode(bytes));
  const buffers = await Promise.all(
    (gltf.buffers || []).map((b) =>
      b.uri
        ? fetchOK(new URL(b.uri, url)).then((r) => r.arrayBuffer())
        : binary,
    ),
  );
  const access = (index) => {
    const a = gltf.accessors[index],
      b = gltf.bufferViews[a.bufferView],
      data = new DataView(buffers[b.buffer]);
    const n = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4, MAT4: 16 }[a.type],
      sizes = { 5120: 1, 5121: 1, 5122: 2, 5123: 2, 5125: 4, 5126: 4 };
    const size = sizes[a.componentType],
      stride = b.byteStride || size * n,
      offset = (b.byteOffset || 0) + (a.byteOffset || 0);
    const read = {
      5120: "getInt8",
      5121: "getUint8",
      5122: "getInt16",
      5123: "getUint16",
      5125: "getUint32",
      5126: "getFloat32",
    }[a.componentType];
    return Array.from({ length: a.count }, (_, i) =>
      Array.from({ length: n }, (_, j) =>
        data[read](offset + i * stride + j * size, true),
      ),
    );
  };
  const images = await Promise.all(
    (gltf.images || []).map(async (im) => {
      if (im.uri) return imageAt(new URL(im.uri, url).href);
      const b = gltf.bufferViews[im.bufferView],
        blob = new Blob(
          [
            buffers[b.buffer].slice(
              b.byteOffset || 0,
              (b.byteOffset || 0) + b.byteLength,
            ),
          ],
          { type: im.mimeType },
        );
      const u = URL.createObjectURL(blob);
      try {
        return await imageAt(u);
      } finally {
        URL.revokeObjectURL(u);
      }
    }),
  );
  if (gltf.skins?.length || gltf.animations?.length) {
    const rig = await parseGltfRig(gltf, (_, i) => buffers[i]);
    rig.textures = (gltf.textures || []).map((t) => images[t.source]);
    animation.registerRig(path, rig);
  }
  const triangles = [];
  const transform = (p, node) => {
    if (node.matrix) {
      const m = node.matrix;
      return [0, 1, 2].map(
        (i) => m[i] * p[0] + m[i + 4] * p[1] + m[i + 8] * p[2] + m[i + 12],
      );
    }
    let v = p.map((x, i) => x * (node.scale?.[i] ?? 1));
    if (node.rotation) {
      const q = node.rotation,
        t = mul(cross(q.slice(0, 3), v), 2);
      v = add(v, add(mul(t, q[3]), cross(q.slice(0, 3), t)));
    }
    return add(v, node.translation || [0, 0, 0]);
  };
  function visit(index, parents = []) {
    const node = gltf.nodes[index],
      chain = [node, ...parents];
    for (const primitive of gltf.meshes?.[node.mesh]?.primitives || []) {
      if (primitive.mode !== undefined && primitive.mode !== 4) continue;
      const points = access(primitive.attributes.POSITION).map((p) =>
        chain.reduce(transform, p),
      );
      const indices =
        primitive.indices === undefined
          ? points.map((_, i) => i)
          : access(primitive.indices).flat();
      const uv =
        primitive.attributes.TEXCOORD_0 === undefined
          ? null
          : access(primitive.attributes.TEXCOORD_0);
      const material =
        gltf.materials?.[primitive.material]?.pbrMetallicRoughness || {};
      const texture =
        images[gltf.textures?.[material.baseColorTexture?.index]?.source];
      for (let i = 0; i < indices.length; i += 3) {
        const ids = indices.slice(i, i + 3);
        triangles.push({
          points: ids.map((j) => points[j]),
          uv: uv && ids.map((j) => uv[j]),
          color: material.baseColorFactor || [0.8, 0.85, 0.9, 1],
          texture,
        });
      }
    }
    for (const child of node.children || []) visit(child, chain);
  }
  for (const root of gltf.scenes?.[gltf.scene || 0]?.nodes || []) visit(root);
  return triangles;
}

const RENDERER_PREFERENCES = new Set(["auto", "webgpu", "webgl", "canvas"]);
const MESH_VERTEX_FLOATS = 12;

function selectRendererPreference(
  scene,
  explicit = null,
  search = globalThis.location?.search ?? "",
) {
  const norm = (value) => {
    if (typeof value !== "string") return null;
    const lowered = value.trim().toLowerCase();
    return RENDERER_PREFERENCES.has(lowered) ? lowered : null;
  };
  const fromExplicit = norm(explicit);
  if (fromExplicit) return fromExplicit;
  if (typeof search === "string" && search.length > 0) {
    try {
      const fromQuery = norm(new URLSearchParams(search).get("renderer"));
      if (fromQuery) return fromQuery;
    } catch {
      // Ignore malformed query strings.
    }
  }
  return norm(scene?.scene?.renderer) || "auto";
}

function resolveMeshInput(player, entity) {
  const r = entity?.render;
  if (!r) return null;
  if (typeof player.resolveEntityMesh === "function") {
    const resolved = player.resolveEntityMesh(entity);
    if (resolved) {
      if (Array.isArray(resolved)) {
        return {
          cacheKey: `entity:${entity.name}:${r.mesh || ""}`,
          triangles: resolved,
          vertices: null,
          normals: null,
          version: resolved.version ?? entity.skinVersion ?? r.meshVersion,
          dynamic: !!resolved.dynamic,
          dirty: !!resolved.dirty,
          markClean: () => {
            if (resolved.dirty) resolved.dirty = false;
          },
        };
      }
      const triangles = resolved.triangles || player.meshes.get(r.mesh) || null;
      if (triangles) {
        return {
          cacheKey: resolved.key ?? `entity:${entity.name}:${r.mesh || ""}`,
          triangles,
          vertices: resolved.positions || resolved.vertices || null,
          normals: resolved.normals || null,
          version:
            resolved.version ??
            entity.skinVersion ??
            r.meshVersion ??
            triangles.version,
          dynamic: !!resolved.dynamic || !!triangles.dynamic,
          dirty: !!resolved.dirty || !!triangles.dirty,
          markClean: () => {
            if (resolved.dirty) resolved.dirty = false;
            if (triangles.dirty) triangles.dirty = false;
          },
        };
      }
    }
  }
  const skinnedTriangles =
    entity.skinnedTriangles ||
    r.skinnedTriangles ||
    player.skinnedMeshes?.get?.(entity.name) ||
    null;
  if (skinnedTriangles) {
    return {
      cacheKey: `entity:${entity.name}:${r.mesh || ""}`,
      triangles: skinnedTriangles,
      vertices: null,
      normals: null,
      version: entity.skinVersion ?? r.meshVersion ?? skinnedTriangles.version,
      dynamic: !!skinnedTriangles.dynamic,
      dirty: !!skinnedTriangles.dirty,
      markClean: () => {
        if (skinnedTriangles.dirty) skinnedTriangles.dirty = false;
      },
    };
  }
  const baseMesh = r.mesh ? player.meshes.get(r.mesh) : null;
  const skinnedVertices =
    entity.skinnedVertices ||
    r.skinnedVertices ||
    player.skinnedVertices?.get?.(entity.name) ||
    null;
  if (baseMesh && skinnedVertices) {
    const positions =
      ArrayBuffer.isView(skinnedVertices) || Array.isArray(skinnedVertices)
        ? skinnedVertices
        : skinnedVertices.positions || skinnedVertices.vertices;
    if (positions) {
      const version =
        skinnedVertices.version ??
        entity.skinVersion ??
        r.meshVersion ??
        baseMesh.version;
      return {
        cacheKey: `entity:${entity.name}:${r.mesh}`,
        triangles: baseMesh,
        vertices: positions,
        normals: skinnedVertices.normals || null,
        version,
        dynamic:
          skinnedVertices.dynamic !== undefined
            ? !!skinnedVertices.dynamic
            : version === undefined && skinnedVertices.dirty === undefined,
        dirty: !!skinnedVertices.dirty,
        markClean: () => {
          if (skinnedVertices.dirty) skinnedVertices.dirty = false;
        },
      };
    }
  }
  if (!baseMesh) return null;
  return {
    cacheKey: r.mesh,
    triangles: baseMesh,
    vertices: null,
    normals: null,
    version: baseMesh.version ?? r.meshVersion,
    dynamic: !!baseMesh.dynamic,
    dirty: !!baseMesh.dirty,
    markClean: () => {
      if (baseMesh.dirty) baseMesh.dirty = false;
    },
  };
}

function writeMeshTriangle(data, baseFloat, t) {
  const pts = t.points;
  const computed =
    !t.normals && !t.normal
      ? unit(cross(sub(pts[1], pts[0]), sub(pts[2], pts[0])))
      : null;
  const color = t.color || [0.8, 0.85, 0.9, 1];
  for (let i = 0; i < 3; i++) {
    const o = baseFloat + i * MESH_VERTEX_FLOATS;
    const p = pts[i];
    const n = t.normals?.[i] || t.normal || computed;
    const uv = t.uv?.[i];
    data[o + 0] = p[0];
    data[o + 1] = p[1];
    data[o + 2] = p[2];
    data[o + 3] = n[0];
    data[o + 4] = n[1];
    data[o + 5] = n[2];
    data[o + 6] = color[0];
    data[o + 7] = color[1];
    data[o + 8] = color[2];
    data[o + 9] = color[3] ?? 1;
    data[o + 10] = uv ? uv[0] : 0;
    data[o + 11] = uv ? uv[1] : 0;
  }
}

function repackMeshBatch(batch, source, normals, totalTriangles) {
  if (!source) return false;
  if (
    Array.isArray(source) &&
    (source.length === 0 || typeof source[0] === "object")
  ) {
    if (totalTriangles > 0 && source.length !== totalTriangles) return false;
    for (let k = 0; k < batch.triangleIndices.length; k++) {
      const t = source[batch.triangleIndices[k]];
      if (!t || (t.texture || null) !== batch.image) return false;
      writeMeshTriangle(batch.data, k * 3 * MESH_VERTEX_FLOATS, t);
    }
    return true;
  }
  const positions =
    ArrayBuffer.isView(source) || typeof source[0] === "number"
      ? source
      : source.positions || source.vertices;
  const normalSource = normals || source.normals || null;
  if (!positions || typeof positions.length !== "number") return false;
  const expandedFloats = (totalTriangles || batch.triangleIndices.length) * 9;
  const hasVertexIndices =
    batch.vertexIndices !== null && batch.maxVertexIndex >= 0;
  const indexedFloats = hasVertexIndices ? (batch.maxVertexIndex + 1) * 3 : 0;
  const useVertexIndices =
    hasVertexIndices &&
    source?.indexed !== false &&
    (source?.indexed === true ||
      positions.length < expandedFloats ||
      positions.length === indexedFloats) &&
    positions.length >= indexedFloats;
  if (!useVertexIndices && positions.length < expandedFloats) return false;
  const hasNormals =
    normalSource &&
    typeof normalSource.length === "number" &&
    normalSource.length >= (useVertexIndices ? indexedFloats : expandedFloats);
  const data = batch.data;
  const triIndices = batch.triangleIndices;
  const vIndices = batch.vertexIndices;
  const p0 = [0, 0, 0],
    p1 = [0, 0, 0],
    p2 = [0, 0, 0];
  for (let k = 0; k < triIndices.length; k++) {
    const ti = triIndices[k];
    const base = k * 3 * MESH_VERTEX_FLOATS;
    const i0 = (useVertexIndices ? vIndices[k * 3] : ti * 3) * 3;
    const i1 = (useVertexIndices ? vIndices[k * 3 + 1] : ti * 3 + 1) * 3;
    const i2 = (useVertexIndices ? vIndices[k * 3 + 2] : ti * 3 + 2) * 3;
    p0[0] = positions[i0];
    p0[1] = positions[i0 + 1];
    p0[2] = positions[i0 + 2];
    p1[0] = positions[i1];
    p1[1] = positions[i1 + 1];
    p1[2] = positions[i1 + 2];
    p2[0] = positions[i2];
    p2[1] = positions[i2 + 1];
    p2[2] = positions[i2 + 2];
    data[base + 0] = p0[0];
    data[base + 1] = p0[1];
    data[base + 2] = p0[2];
    data[base + MESH_VERTEX_FLOATS + 0] = p1[0];
    data[base + MESH_VERTEX_FLOATS + 1] = p1[1];
    data[base + MESH_VERTEX_FLOATS + 2] = p1[2];
    data[base + MESH_VERTEX_FLOATS * 2 + 0] = p2[0];
    data[base + MESH_VERTEX_FLOATS * 2 + 1] = p2[1];
    data[base + MESH_VERTEX_FLOATS * 2 + 2] = p2[2];
    if (hasNormals) {
      data[base + 3] = normalSource[i0];
      data[base + 4] = normalSource[i0 + 1];
      data[base + 5] = normalSource[i0 + 2];
      data[base + MESH_VERTEX_FLOATS + 3] = normalSource[i1];
      data[base + MESH_VERTEX_FLOATS + 4] = normalSource[i1 + 1];
      data[base + MESH_VERTEX_FLOATS + 5] = normalSource[i1 + 2];
      data[base + MESH_VERTEX_FLOATS * 2 + 3] = normalSource[i2];
      data[base + MESH_VERTEX_FLOATS * 2 + 4] = normalSource[i2 + 1];
      data[base + MESH_VERTEX_FLOATS * 2 + 5] = normalSource[i2 + 2];
    } else {
      const n = unit(cross(sub(p1, p0), sub(p2, p0)));
      for (let c = 0; c < 3; c++) {
        const o = base + c * MESH_VERTEX_FLOATS;
        data[o + 3] = n[0];
        data[o + 4] = n[1];
        data[o + 5] = n[2];
      }
    }
  }
  return true;
}

// WebGL fallback renderer for 3D meshes when WebGPU is unavailable; Canvas supplies the HUD.
export class MeshRenderer {
  constructor(options = {}) {
    this.backend = "webgl";
    this.canvas =
      options.webglCanvas ||
      options.canvas ||
      (typeof options.createCanvas === "function"
        ? options.createCanvas()
        : document.createElement("canvas"));
    const gl = this.canvas?.getContext?.("webgl", {
      alpha: true,
      antialias: true,
      premultipliedAlpha: false,
    });
    if (!gl) throw new Error("WebGL unavailable");
    this.gl = gl;
    this.cache = new Map();
    this.textures = new Map();
    this.disposed = false;
    const shader = (type, source) => {
      const s = gl.createShader(type);
      gl.shaderSource(s, source);
      gl.compileShader(s);
      if (!gl.getShaderParameter(s, gl.COMPILE_STATUS))
        throw new Error(gl.getShaderInfoLog(s));
      return s;
    };
    const program = gl.createProgram();
    gl.attachShader(
      program,
      shader(
        gl.VERTEX_SHADER,
        `
      attribute vec3 position, normal; attribute vec4 color; attribute vec2 uv;
      uniform mat3 basis; uniform vec3 origin, eye, right, up, forward;
      uniform float focal, aspect; varying vec4 tint; varying vec2 texcoord;
      varying vec3 worldNormal, worldPosition;
      void main(){vec3 p=basis*position+origin;vec3 d=p-eye;float z=dot(d,forward);
        gl_Position=vec4(dot(d,right)*focal/aspect,dot(d,up)*focal,1.00008*z-.0800032,z);
        worldPosition=p;worldNormal=normalize(basis*normal);tint=color;texcoord=uv;}
    `,
      ),
    );
    gl.attachShader(
      program,
      shader(
        gl.FRAGMENT_SHADER,
        `
      precision mediump float; varying vec4 tint; varying vec2 texcoord;
      varying vec3 worldNormal, worldPosition; uniform vec3 light, emissive;
      uniform vec4 overrideColor; uniform float overrideEnabled, textured;
      uniform sampler2D image; uniform vec3 lightPosition[4], lightColor[4];
      uniform vec4 lightStrength, lightRange;
      void main(){vec3 n=normalize(worldNormal);float shade=.4+.6*abs(dot(n,light));
        vec4 c=mix(tint,overrideColor,overrideEnabled);vec3 illumination=vec3(shade);
        for(int i=0;i<4;i++){vec3 d=lightPosition[i]-worldPosition;float attenuation=max(0.,1.-length(d)/max(.01,lightRange[i]));
          illumination+=lightColor[i]*lightStrength[i]*.06*attenuation*max(0.,dot(n,normalize(d)));}
        if(textured>.5)c*=texture2D(image,texcoord);
        if(c.a<.02)discard;gl_FragColor=vec4(c.rgb*illumination+emissive*.2,c.a);}
    `,
      ),
    );
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS))
      throw new Error(gl.getProgramInfoLog(program));
    this.program = program;
    gl.useProgram(program);
    this.uniform = (n, kind, ...v) =>
      gl[kind](gl.getUniformLocation(program, n), ...v);
    gl.enable(gl.DEPTH_TEST);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
  }
  handlesEntity(player, entity) {
    return resolveMeshInput(player, entity) !== null;
  }
  uploadBatch(batch, dynamic = false) {
    const gl = this.gl;
    gl.bindBuffer(gl.ARRAY_BUFFER, batch.buffer);
    if (
      dynamic &&
      batch.capacityBytes >= batch.data.byteLength &&
      typeof gl.bufferSubData === "function"
    ) {
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, batch.data);
    } else {
      gl.bufferData(
        gl.ARRAY_BUFFER,
        batch.data,
        dynamic ? gl.DYNAMIC_DRAW : gl.STATIC_DRAW,
      );
      batch.capacityBytes = batch.data.byteLength;
    }
  }
  buildEntry(triangles, meta = {}) {
    const groups = new Map(),
      gl = this.gl;
    for (let ti = 0; ti < triangles.length; ti++) {
      const t = triangles[ti];
      const key = t.texture || null;
      let group = groups.get(key);
      if (!group) {
        group = { triangles: [], triangleIndices: [], hasVertexIndices: true };
        groups.set(key, group);
      }
      group.triangles.push(t);
      group.triangleIndices.push(ti);
      if (!Array.isArray(t.vertexIndices) || t.vertexIndices.length < 3)
        group.hasVertexIndices = false;
    }
    const batches = [];
    for (const [image, group] of groups) {
      const triCount = group.triangles.length;
      if (!triCount) continue;
      const count = triCount * 3;
      const data = new Float32Array(count * MESH_VERTEX_FLOATS);
      const triangleIndices = Uint32Array.from(group.triangleIndices);
      const vertexIndices = group.hasVertexIndices
        ? new Uint32Array(count)
        : null;
      let maxVertexIndex = -1;
      for (let k = 0; k < triCount; k++) {
        const t = group.triangles[k];
        writeMeshTriangle(data, k * 3 * MESH_VERTEX_FLOATS, t);
        if (vertexIndices) {
          for (let c = 0; c < 3; c++) {
            const vi = t.vertexIndices[c] >>> 0;
            vertexIndices[k * 3 + c] = vi;
            if (vi > maxVertexIndex) maxVertexIndex = vi;
          }
        }
      }
      const buffer = gl.createBuffer();
      const batch = {
        buffer,
        image,
        count,
        data,
        capacityBytes: 0,
        triangleIndices,
        vertexIndices,
        maxVertexIndex,
      };
      if (meta.vertices) {
        repackMeshBatch(
          batch,
          meta.vertices,
          meta.normals || null,
          triangles.length,
        );
      }
      this.uploadBatch(batch, !!meta.dynamic);
      batches.push(batch);
    }
    return {
      batches,
      triangleCount: triangles.length,
      baseTriangles: triangles,
      lastTriangles: triangles,
      lastVertices: meta.vertices ?? null,
      lastNormals: meta.normals ?? null,
      version: meta.version,
    };
  }
  destroyEntry(entry) {
    if (!entry) return;
    for (const batch of entry.batches) {
      this.gl.deleteBuffer?.(batch.buffer);
    }
  }
  batches(triangles, key = triangles) {
    const existing = this.cache.get(key);
    if (existing) return existing.batches;
    const entry = this.buildEntry(triangles);
    this.cache.set(key, entry);
    return entry.batches;
  }
  updateMeshVertices(key, source, normals = null) {
    const entry = this.cache.get(key);
    if (!entry) return false;
    for (const batch of entry.batches) {
      if (!repackMeshBatch(batch, source, normals, entry.triangleCount)) {
        if (
          Array.isArray(source) &&
          (source.length === 0 || typeof source[0] === "object")
        ) {
          this.destroyEntry(entry);
          this.cache.set(key, this.buildEntry(source, { dynamic: true }));
          return true;
        }
        return false;
      }
      this.uploadBatch(batch, true);
    }
    return true;
  }
  invalidateMesh(key) {
    const entry = this.cache.get(key);
    if (!entry) return false;
    this.destroyEntry(entry);
    this.cache.delete(key);
    return true;
  }
  resolveBatches(player, entity) {
    const input = resolveMeshInput(player, entity);
    if (!input) return null;
    let entry = this.cache.get(input.cacheKey);
    if (!entry) {
      entry = this.buildEntry(input.triangles, {
        vertices: input.vertices,
        normals: input.normals,
        version: input.version,
        dynamic: input.dynamic || input.vertices !== null,
      });
      this.cache.set(input.cacheKey, entry);
      input.markClean();
      return entry.batches;
    }
    const baseChanged =
      entry.baseTriangles !== input.triangles && input.vertices !== null;
    const trianglesChanged =
      entry.lastTriangles !== input.triangles && input.vertices === null;
    const verticesChanged =
      input.vertices !== null &&
      (entry.lastVertices !== input.vertices ||
        entry.lastNormals !== input.normals);
    const versionChanged =
      input.version !== undefined && input.version !== entry.version;
    if (
      baseChanged ||
      trianglesChanged ||
      verticesChanged ||
      versionChanged ||
      input.dirty ||
      input.dynamic
    ) {
      if (baseChanged) {
        this.destroyEntry(entry);
        entry = this.buildEntry(input.triangles, {
          vertices: input.vertices,
          normals: input.normals,
          version: input.version,
          dynamic: true,
        });
        this.cache.set(input.cacheKey, entry);
      } else {
        const source = input.vertices || input.triangles;
        let inPlaceOk = true;
        for (const batch of entry.batches) {
          if (
            !repackMeshBatch(batch, source, input.normals, entry.triangleCount)
          ) {
            inPlaceOk = false;
            break;
          }
        }
        if (inPlaceOk) {
          for (const batch of entry.batches) this.uploadBatch(batch, true);
          entry.lastTriangles = input.triangles;
          entry.lastVertices = input.vertices;
          entry.lastNormals = input.normals;
          entry.version = input.version;
        } else {
          this.destroyEntry(entry);
          entry = this.buildEntry(input.triangles, {
            vertices: input.vertices,
            normals: input.normals,
            version: input.version,
            dynamic: true,
          });
          this.cache.set(input.cacheKey, entry);
        }
      }
      input.markClean();
    }
    return entry.batches;
  }
  draw(player, width, height) {
    if (this.disposed) throw new Error("WebGL renderer disposed");
    if (this.gl.isContextLost?.()) throw new Error("WebGL context lost");
    const w = Math.floor(width),
      h = Math.floor(height);
    if (!(w > 0) || !(h > 0)) return this.canvas;
    const gl = this.gl,
      u = this.uniform;
    if (this.canvas.width !== w) this.canvas.width = w;
    if (this.canvas.height !== h) this.canvas.height = h;
    gl.viewport(0, 0, w, h);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    gl.useProgram(this.program);
    const camera = player.renderCamera ?? player.camera,
      forward = unit(sub(camera.target, camera.position)),
      right = unit(cross(forward, [0, 1, 0])),
      up = cross(right, forward);
    for (const [n, v] of Object.entries({
      eye: camera.position,
      forward,
      right,
      up,
      light: unit(
        mul(player.scene.lighting?.direction || [-0.4, -1, -0.5], -1),
      ),
    }))
      u(n, "uniform3fv", v);
    u("focal", "uniform1f", focalScale(camera, w / h));
    u("aspect", "uniform1f", w / h);
    const lights = (player.scene.lights || []).slice(0, 4);
    u(
      "lightPosition[0]",
      "uniform3fv",
      Array.from(
        { length: 4 },
        (_, i) => lights[i]?.position || [0, 0, 0],
      ).flat(),
    );
    u(
      "lightColor[0]",
      "uniform3fv",
      Array.from({ length: 4 }, (_, i) => lights[i]?.color || [0, 0, 0]).flat(),
    );
    u(
      "lightStrength",
      "uniform4fv",
      Array.from({ length: 4 }, (_, i) => lights[i]?.intensity || 0),
    );
    u(
      "lightRange",
      "uniform4fv",
      Array.from({ length: 4 }, (_, i) => lights[i]?.range || 1),
    );
    const camToWorld = (local) =>
      add(
        camera.position,
        add(
          mul(right, local[0]),
          add(mul(up, local[1]), mul(forward, -local[2])),
        ),
      );
    const drawEntity = (e, camSpace) => {
      const r = e.render;
      if (!r || r.hidden || (r.color?.[3] ?? 1) === 0) return;
      const batches = this.resolveBatches(player, e);
      if (!batches || !batches.length) return;
      const xform = (pt) =>
        camSpace
          ? camToWorld(player.transform(e, pt))
          : player.transform(e, pt);
      const origin = xform([0, 0, 0]),
        basis = [
          [1, 0, 0],
          [0, 1, 0],
          [0, 0, 1],
        ].flatMap((p) => sub(xform(p), origin));
      u("origin", "uniform3fv", origin);
      u("basis", "uniformMatrix3fv", false, basis);
      u("emissive", "uniform3fv", r.emissive || [0, 0, 0]);
      u("overrideColor", "uniform4fv", e.tint || [1, 1, 1, 1]);
      u("overrideEnabled", "uniform1f", e.tint ? 1 : 0);
      for (const batch of batches) {
        gl.bindBuffer(gl.ARRAY_BUFFER, batch.buffer);
        for (const [name, size, offset] of [
          ["position", 3, 0],
          ["normal", 3, 12],
          ["color", 4, 24],
          ["uv", 2, 40],
        ]) {
          const a = gl.getAttribLocation(this.program, name);
          gl.enableVertexAttribArray(a);
          gl.vertexAttribPointer(a, size, gl.FLOAT, false, 48, offset);
        }
        u("textured", "uniform1f", batch.image ? 1 : 0);
        if (batch.image) {
          let texture = this.textures.get(batch.image);
          if (!texture) {
            const isPot = (n) => n > 0 && (n & (n - 1)) === 0;
            const wrap =
              isPot(batch.image.width) && isPot(batch.image.height)
                ? gl.REPEAT
                : gl.CLAMP_TO_EDGE;
            texture = gl.createTexture();
            gl.bindTexture(gl.TEXTURE_2D, texture);
            gl.texImage2D(
              gl.TEXTURE_2D,
              0,
              gl.RGBA,
              gl.RGBA,
              gl.UNSIGNED_BYTE,
              batch.image,
            );
            gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
            gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, wrap);
            gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, wrap);
            this.textures.set(batch.image, texture);
          }
          gl.bindTexture(gl.TEXTURE_2D, texture);
        }
        gl.drawArrays(gl.TRIANGLES, 0, batch.count);
      }
    };
    const camEntities = [];
    for (const e of player.entities.values()) {
      if (e.render?.camera_space) camEntities.push(e);
      else drawEntity(e, false);
    }
    if (camEntities.length) {
      gl.clear(gl.DEPTH_BUFFER_BIT);
      for (const e of camEntities) drawEntity(e, true);
    }
    return this.canvas;
  }
  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    for (const entry of this.cache.values()) this.destroyEntry(entry);
    this.cache.clear();
    for (const tex of this.textures.values()) this.gl.deleteTexture?.(tex);
    this.textures.clear();
    this.gl.deleteProgram?.(this.program);
  }
  destroy() {
    this.dispose();
  }
}

function fallbackMeshRenderer(player, error, options = {}) {
  const previous = player.meshRenderer;
  const previousBackend =
    previous?.backend || player.rendererBackend || "canvas";
  player.meshRenderer = null;
  try {
    previous?.dispose?.();
  } catch {
    // Ignore cleanup errors from a lost renderer.
  }
  if (error?.message) {
    console.warn(`${previousBackend} renderer fallback: ${error.message}`);
  }
  const preference = selectRendererPreference(
    player.scene,
    options.renderer ?? player.rendererPreference,
    options.search,
  );
  if (previousBackend === "webgpu" && preference !== "canvas") {
    try {
      const webglOptions = { ...options };
      if (!webglOptions.webglCanvas && webglOptions.canvas) {
        delete webglOptions.canvas;
      }
      const webgl = new MeshRenderer(webglOptions);
      player.meshRenderer = webgl;
      player.rendererBackend = webgl.backend || "webgl";
      if (player.canvas?.dataset) {
        player.canvas.dataset.renderer = player.rendererBackend;
      }
      return webgl;
    } catch (glError) {
      if (glError?.message) console.warn(glError.message);
    }
  }
  player.rendererBackend = "canvas";
  if (player.canvas?.dataset) player.canvas.dataset.renderer = "canvas";
  return null;
}

export async function initMeshRenderer(player, options = {}) {
  player.meshRenderer?.dispose?.();
  player.meshRenderer = null;
  player._rendererOptions = options;
  const hasSurface =
    typeof document !== "undefined" ||
    typeof options.createCanvas === "function" ||
    !!options.canvas ||
    !!options.webgpuCanvas ||
    !!options.webglCanvas;
  if (
    player.scene.scene.mode !== "3d" ||
    !hasSurface ||
    (!player.meshes.size && !options.force)
  ) {
    player.rendererBackend = "canvas";
    return null;
  }
  const preference = selectRendererPreference(
    player.scene,
    options.renderer ?? player.rendererPreference,
    options.search,
  );
  if (preference === "canvas") {
    player.rendererBackend = "canvas";
    return null;
  }
  let webgpuClaimedCanvas = false;
  if (preference === "auto" || preference === "webgpu") {
    try {
      const mod = options.webgpuModule || (await import("./webgpu.mjs"));
      webgpuClaimedCanvas = !!options.canvas && !options.webgpuCanvas;
      const renderer = await mod.createWebGPUMeshRenderer({
        gpu: options.gpu,
        canvas: options.webgpuCanvas || options.canvas,
        createCanvas: options.createCanvas,
        powerPreference: options.powerPreference,
        sampleCount: options.sampleCount,
        onDeviceLost: (info) => {
          if (player.meshRenderer === renderer) {
            fallbackMeshRenderer(
              player,
              new Error(info?.message || info?.reason || "WebGPU device lost"),
              options,
            );
          }
        },
      });
      player.meshRenderer = renderer;
      player.rendererBackend = renderer.backend || "webgpu";
      return renderer;
    } catch (error) {
      if (error?.message) {
        console.warn(`WebGPU mesh renderer fallback: ${error.message}`);
      }
    }
  }
  try {
    const webglOptions = { ...options };
    if (
      webgpuClaimedCanvas &&
      !webglOptions.webglCanvas &&
      (typeof document !== "undefined" ||
        typeof options.createCanvas === "function")
    ) {
      delete webglOptions.canvas;
    }
    const renderer = new MeshRenderer(webglOptions);
    player.meshRenderer = renderer;
    player.rendererBackend = renderer.backend || "webgl";
    return renderer;
  } catch (error) {
    if (error?.message) console.warn(error.message);
  }
  player.meshRenderer = null;
  player.rendererBackend = "canvas";
  return null;
}

function drawMeshRendererFrame(player, width, height) {
  if (!player.meshRenderer) return null;
  try {
    return player.meshRenderer.draw(player, width, height);
  } catch (error) {
    const fallback = fallbackMeshRenderer(
      player,
      error,
      player._rendererOptions,
    );
    if (fallback) {
      try {
        return fallback.draw(player, width, height);
      } catch (fallbackError) {
        fallbackMeshRenderer(player, fallbackError, player._rendererOptions);
      }
    }
    return null;
  }
}

// Match kardyn-core's SplitMix64 seeding and Xoshiro256** stream.
// BigUint64Array stores wrap on assignment. Intermediate products need
// explicit wrapping before a right shift can move high bits back into range.
const u64 = (n) => BigInt.asUintN(64, n);
const rotateLeft = (n, bits) => u64((n << bits) | (n >> (64n - bits)));
function seedRng(seed) {
  const state = new BigUint64Array(4);
  for (let i = 0; i < state.length; i++) {
    seed = u64(seed + 0x9e3779b97f4a7c15n);
    let z = u64((seed ^ (seed >> 30n)) * 0xbf58476d1ce4e5b9n);
    z = u64((z ^ (z >> 27n)) * 0x94d049bb133111ebn);
    state[i] = z ^ (z >> 31n);
  }
  return state;
}

function scriptSession(options) {
  const query = new URLSearchParams(globalThis.location?.search);
  const url = options.ws ?? query.get("ws");
  if (!url) return null;
  return createScriptSessionClient({
    url,
    capacity: Number(options.players ?? query.get("players") ?? 2),
    WebSocket: options.WebSocket,
  });
}

const offlineNetwork = {
  snapshot: () => ({ online: false, tick: 0, localPlayerId: null, players: [] }),
};

export class Player {
  constructor(
    scene,
    canvas,
    base = new URL("./", import.meta.url),
    previous = null,
    options = {},
  ) {
    this.scene = structuredClone(scene);
    this.canvas = canvas;
    this.base = base;
    this.assetBase = new URL(scene.asset_base || "assets/", base);
    this.entities = new Map(
      scene.entities.map((e) => [
        e.name,
        {
          ...structuredClone(e),
          v: [...(e.body?.linear_velocity || [0, 0, 0])],
          w: [...(e.body?.angular_velocity || [0, 0, 0])],
        },
      ]),
    );
    this.camera = structuredClone(
      scene.camera || {
        position: [0, 4, 10],
        target: [0, 0, 0],
        fov_deg: 50,
        ortho_height: 12,
      },
    );
    this.followOffset = sub(this.camera.position, this.camera.target);
    this.dt = scene.scene.fixed_dt;
    if (!Number.isFinite(this.dt) || this.dt <= 0 || this.dt > 0.5)
      throw new Error("Invalid scene fixed_dt");
    this.tick = previous?.tick ?? 0;
    this.accumulator = 0;
    const seed = u64(
      BigInt(scene.seed_u64 ?? scene.scene.seed ?? 0) + BigInt(this.tick),
    );
    this.seed = String(seed);
    this.rng = seedRng(seed);
    this.hooks = [];
    this.hud = [];
    this.particles = [];
    this.images = new Map();
    this.meshes = new Map();
    this.clips = new Map();
    this.activeContacts = new Set();
    this.down = new Set();
    this.previousDown = new Set();
    this.pressed = new Set();
    this.released = new Set();
    this.mouse = { x: 0, y: 0 };
    this.delta = { x: 0, y: 0 };
    this.look = { x: 0, y: 0 };
    this.scroll = { x: 0, y: 0 };
    this.audio = null;
    this.buses = { master: 1, sfx: 1, music: 1 };
    this.busNodes = {};
    this.music = null;
    this.musicGeneration = 0;
    this.shake = { intensity: 0, remaining: 0, duration: 0, offset: null };
    this.data = new Map();
    if (previous) {
      this.data = structuredClone(previous.data);
      this.down = new Set(previous.down);
      this.previousDown = new Set(this.down);
      this.mouse = { ...previous.mouse };
      this.pixelRatio = previous.pixelRatio;
      this.persistentEntities = new Set(previous.persistentEntities);
      for (const name of this.persistentEntities) {
        if (
          previous.scene.scene.mode !== scene.scene.mode ||
          this.entities.has(name)
        )
          throw new Error(
            "Cannot carry entity into destination scene: " + name,
          );
        const { skinnedTriangles, ...source } = previous.entities.get(name);
        const actor = structuredClone(source);
        for (const part of [actor.render, actor.collider]) {
          for (const key of ["texture", "mesh"]) {
            if (part?.[key])
              part[key] = new URL(part[key], previous.assetBase).href;
          }
        }
        this.entities.set(name, actor);
      }
    }
    this.physics = createPhysicsEngine(this);
    this.animation = createAnimationSystem(this);
    this.storage = new SceneStorage();
    this.gameplay = createGameplayRuntime(
      this,
      previous?.gameplay.copyInventory(),
    );
    this.controls = createUiAudioInput(this, previous?.controls);
    this.world = this.makeWorld();
    if (previous) {
      for (const name of this.persistentEntities) {
        const components = previous.world.components;
        for (const key of components.keys(name))
          this.world.components.set(name, key, components.get(name, key));
      }
    }
    this.setNetworkClient(previous ? previous.netClient : scriptSession(options));
  }
  setNetworkClient(client) {
    this.netClient = client;
    this.gameplay.attachNetwork(
      client ? createWorldNetworkAdapter(client) : offlineNetwork,
    );
  }
  sceneUrl(path) {
    return new URL(path.replace(/\.toml$/, ".json"), this.assetBase);
  }
  preloadSceneAssets(path) {
    const url = this.sceneUrl(path);
    if (this.preload?.href === url.href) return;
    const request = fetchOK(url).then((response) => response.json());
    this.preload = { href: url.href, request };
    // Observe an early rejection even if the game never activates this scene.
    request.catch(() => {
      if (this.preload?.request === request) {
        this.preload = null;
        this.preloadedScene = null;
      }
    });
  }
  async transition(url, cacheBust) {
    const pending = this.preload;
    this.preload = null;
    this.preloadedScene = null;
    const scene =
      pending?.href === url.href
        ? await pending.request
        : await (await fetchOK(url)).json();
    const next = new Player(scene, this.canvas, this.base, this);
    next.world.isTest = this.world.isTest;
    next.world.hasReplay = this.world.hasReplay;
    try {
      await next.load(cacheBust);
      // Input events still go to the source while destination assets load.
      next.down = new Set(this.down);
      next.previousDown = new Set(next.down);
      next.mouse = { ...this.mouse };
      // The destination borrows the session until its scripts initialize.
      this.setNetworkClient(null);
      return next;
    } catch (error) {
      next.setNetworkClient(null);
      next.dispose();
      throw error;
    }
  }
  dispose() {
    this.moduleFrame?.remove();
    this.moduleFrame = null;
    this.netClient?.leave();
    this.setNetworkClient(null);
    this.stopMusic();
    this.controls.audio.dispose();
    if (this.audio) void this.audio.close();
    this.meshRenderer?.dispose?.();
  }
  rand() {
    const s = this.rng;
    const result = u64(rotateLeft(u64(s[1] * 5n), 7n) * 9n);
    const t = s[1] << 17n;
    s[2] ^= s[0];
    s[3] ^= s[1];
    s[1] ^= s[2];
    s[0] ^= s[3];
    s[2] ^= t;
    s[3] = rotateLeft(s[3], 45n);
    return Number(result >> 40n) / 16777216;
  }
  view(e) {
    return e
      ? {
          name: e.name,
          tags: [...(e.tags || [])],
          position: vec(e.transform.position),
          rotation: quaternion(e.transform.rotation_deg),
          linearVelocity: vec(e.v),
          angularVelocity: vec(e.w),
        }
      : null;
  }
  cameraFrame() {
    const eye = this.camera.position || [0, 0, 0],
      target = this.camera.target || [0, 0, -1],
      forward = unit(sub(target, eye)),
      right = unit(cross(forward, [0, 1, 0])),
      up = cross(right, forward);
    return { eye, forward, right, up };
  }
  cameraToWorld(local) {
    const { eye, forward, right, up } = this.cameraFrame();
    return add(
      eye,
      add(
        mul(right, local[0]),
        add(mul(up, local[1]), mul(forward, -local[2])),
      ),
    );
  }
  cameraDirToWorld(local) {
    const { forward, right, up } = this.cameraFrame();
    return add(
      mul(right, local[0]),
      add(mul(up, local[1]), mul(forward, -local[2])),
    );
  }
  change(n, fn) {
    const e = this.entities.get(n);
    if (!e) return false;
    fn(e);
    return true;
  }
  makeWorld() {
    // Linked scenes in one export share a base URL and the same preferences.
    const settingsKey = "kardyn.settings:" + this.base.pathname;
    const bytes = (str) => new TextEncoder().encode(str).length;
    let settings = Object.create(null);
    let readable = false;
    const validSetting = (key, value) =>
      typeof key === "string" &&
      key.length > 0 &&
      bytes(key) <= 128 &&
      typeof value === "string" &&
      bytes(value) <= 4096;
    try {
      const raw = globalThis.localStorage?.getItem(settingsKey);
      if (raw == null) readable = true;
      else if (bytes(raw) <= 65536) {
        const data = JSON.parse(raw);
        if (
          data &&
          typeof data === "object" &&
          !Array.isArray(data) &&
          Object.entries(data).every(([k, v]) => validSetting(k, v))
        ) {
          Object.assign(settings, data);
          readable = true;
        }
      }
    } catch {
      // Leave unreadable preferences intact for recovery.
    }
    const p = this;
    return {
      ...this.physics.apiMethods,
      ...this.animation.api,
      ...this.gameplay.api,
      ...this.controls.audio,
      get tick() {
        return p.tick;
      },
      get dt() {
        return p.dt;
      },
      get elapsedSecs() {
        return p.tick * p.dt;
      },
      hasReplay: false,
      isTest: false,
      settings: {
        get(key) {
          return typeof settings[key] === "string" ? settings[key] : null;
        },
        set(key, value) {
          if (!readable || !validSetting(key, value)) return false;
          if (settings[key] === value) return true;
          const next = Object.assign(Object.create(null), settings, {
            [key]: value,
          });
          const data = JSON.stringify(next);
          if (bytes(data) > 65536) return false;
          try {
            if (!globalThis.localStorage) return false;
            p.storage.write(settingsKey, data, globalThis.localStorage);
            settings = next;
            return true;
          } catch {
            return false;
          }
        },
      },
      input: this.controls.input,
      isPaused: this.controls.menu.isPaused,
      ui: Object.fromEntries(
        ["rect", "panel", "bar", "text"]
          .map((k) => [k, (...args) => p.hud.push([k, args])])
          .concat([
            ["setMenu", this.controls.menu.setMenu],
            ["menuAction", this.controls.menu.menuAction],
            [
              "clear",
              () => {
                p.hud = [];
              },
            ],
          ]),
      ),
      state: {
        get: (k) => structuredClone(p.data.get(k) ?? null),
        set: (k, v) => p.data.set(k, structuredClone(v)),
        delete: (k) => p.data.delete(k),
        keys: () => [...p.data.keys()].sort(),
        clear: () => p.data.clear(),
      },
      getEntity: (n) => p.view(p.entities.get(n)),
      listEntities: () => [...p.entities.values()].map((e) => p.view(e)),
      findByTag: (t) =>
        [...p.entities.values()]
          .filter((e) => e.tags?.includes(t))
          .map((e) => p.view(e)),
      setPosition: (n, x, y, z = 0) =>
        p.change(n, (e) => (e.transform.position = [x, y, z])),
      setRotation: (n, ...r) =>
        p.change(n, (e) => {
          e.transform.rotation_deg = r;
          e.restAngles = undefined;
        }),
      setScale: (n, ...s) => p.change(n, (e) => (e.transform.scale = s)),
      setColor: (n, r, g, b, a = 1) =>
        p.change(n, (e) => {
          if (e.render) {
            e.render.color = [r, g, b, a];
            e.tint = [r, g, b, a];
          }
        }),
      setEmissive: (n, ...v) =>
        p.change(n, (e) => {
          if (e.render) e.render.emissive = v;
        }),
      setVelocity: (n, x, y, z = 0) => p.change(n, (e) => (e.v = [x, y, z])),
      setAngularVelocity: (n, x, y, z = 0) =>
        p.change(n, (e) => (e.w = [x, y, z])),
      applyImpulse: (n, x, y, z = 0) =>
        p.change(
          n,
          (e) => (e.v = add(e.v, mul([x, y, z], 1 / (e.body?.mass || 1)))),
        ),
      applyAngularImpulse: (n, x, y, z = 0) =>
        p.change(
          n,
          (e) => (e.w = add(e.w, mul([x, y, z], 1 / (e.body?.mass || 1)))),
        ),
      spawnEntity: (spec) => p.spawnEntity(spec),
      despawnEntity: (n) => {
        if (!p.entities.delete(n)) return false;
        p.gameplay.onDespawn(n);
        p.animation.onDespawn?.(n);
        p.skinnedMeshes.delete(n);
        p.meshRenderer?.invalidateMesh?.(n);
        return true;
      },
      cameraRay: (x, y, aspect) => p.cameraRay(x, y, aspect),
      setCamera: (position, target, orthoHeight) =>
        Object.assign(p.camera, {
          position,
          target,
          ...(orthoHeight === undefined ? {} : { ortho_height: orthoHeight }),
        }),
      shakeCamera: (i, d) => {
        if (!Number.isFinite(i) || !Number.isFinite(d) || i <= 0 || d <= 0)
          return;
        const shake = p.shake;
        shake.intensity = Math.max(shake.intensity, Math.min(i, 5));
        shake.duration = Math.fround(Math.min(d, 10));
        shake.remaining = Math.max(shake.remaining, shake.duration);
      },
      setLight: (n, s) => {
        const light = p.scene.lights.find((l) => l.name === n);
        if (!light) return false;
        Object.assign(light, s);
        return true;
      },
      spawnParticles: (s) => {
        s ??= {};
        if (typeof s !== "object") return false;
        const requested = s.count ?? 12,
          spread = s.spread ?? 1.5,
          lifetime = s.lifetime ?? 0.6,
          size = s.size ?? 0.16,
          gravity = s.gravityScale ?? 0.4,
          streakSeconds = s.streakSeconds ?? 0;
        if (
          !Number.isFinite(requested) ||
          requested < 0 ||
          requested > 0xffffffff ||
          !Number.isFinite(size) ||
          size <= 0 ||
          !Number.isFinite(gravity) ||
          !Number.isFinite(streakSeconds) ||
          streakSeconds < 0 ||
          (s.position !== undefined && !finiteTuple(s.position, 3)) ||
          (s.velocity !== undefined && !finiteTuple(s.velocity, 3)) ||
          (s.tailOffset !== undefined && !finiteTuple(s.tailOffset, 3)) ||
          (s.color !== undefined && !finiteTuple(s.color, 4)) ||
          !Number.isFinite(spread) ||
          spread < 0 ||
          !Number.isFinite(lifetime) ||
          lifetime <= 0
        )
          return false;
        const count = Math.max(1, Math.min(Math.trunc(requested), 128));
        const excess = p.particles.length + count - 1024;
        if (excess > 0) p.particles.splice(0, excess);
        for (let i = 0; i < count; i++) {
          const direction = [
            p.rand() * 2 - 1,
            p.rand() * 2 - 1,
            p.scene.scene.mode === "2d" ? 0 : p.rand() * 2 - 1,
          ];
          if (!direction.some(Boolean)) direction[1] = 1;
          const basePos = s.position || [0, 0, 0],
            jitter = mul(unit(direction), p.rand() * spread),
            life = lifetime * (0.75 + p.rand() * 0.5),
            rawVel = add(s.velocity || [0, 0, 0], jitter),
            pos = s.cameraSpace ? p.cameraToWorld(basePos) : [...basePos],
            vel = s.cameraSpace ? p.cameraDirToWorld(rawVel) : rawVel;
          p.particles.push({
            p: pos,
            v: vel,
            life,
            total: life,
            color: s.color ? [...s.color] : [1, 0.72, 0.25, 1],
            size,
            gravity,
            tailOffset: s.tailOffset ? [...s.tailOffset] : null,
            streakSeconds,
          });
        }
        return true;
      },
      loadScene: (path) => {
        if (typeof path !== "string" || !p.scene.scene.scenes?.includes(path))
          return false;
        p.nextScene = p.sceneUrl(path);
        return true;
      },
      rand: () => p.rand(),
      log: (message) => console.log(message),
      assert: (condition, message) => {
        if (!condition) throw new Error(message);
      },
    };
  }
  async load(cacheBust = "") {
    const imagePaths = new Set(),
      meshPaths = new Set();
    for (const e of this.entities.values()) {
      if (e.render?.texture) imagePaths.add(e.render.texture);
      if (e.render?.mesh) meshPaths.add(e.render.mesh);
      if (e.collider?.mesh) meshPaths.add(e.collider.mesh);
    }
    for (const map of this.scene.tilemaps || [])
      if (map.texture) imagePaths.add(map.texture);
    if (this.scene.lighting?.skybox) imagePaths.add(this.scene.lighting.skybox);
    await Promise.all(
      [...imagePaths].map(async (path) =>
        this.images.set(path, await imageAt(new URL(path, this.assetBase))),
      ),
    );
    await Promise.all(
      [...meshPaths].map(async (path) =>
        this.meshes.set(
          path,
          await loadMesh(new URL(path, this.assetBase), this.animation, path),
        ),
      ),
    );
    await initMeshRenderer(this, this._rendererOptions);
    // Mesh bounds also supply collision extents for convex hull approximations.
    for (const e of this.entities.values())
      if (e.collider?.mesh) {
        const points = this.meshes
          .get(e.collider.mesh)
          .flatMap((t) => t.points);
        e.collider.half_extents = [0, 1, 2].map((i) =>
          Math.max(0.01, ...points.map((v) => Math.abs(v[i]))),
        );
      }
    await Promise.all(
      (this.scene.audio || []).map(async (clip) => {
        if (clip.path && clip.stream === true)
          this.clips.set(clip.name, {
            ...clip,
            url: new URL(clip.path, this.assetBase).href,
            stream: true,
            gain: clip.gain ?? 1,
            path: clip.path,
          });
        else if (clip.path)
          this.clips.set(clip.name, {
            ...clip,
            bytes: await (
              await fetchOK(new URL(clip.path, this.assetBase))
            ).arrayBuffer(),
          });
        else if (Number.isFinite(clip.frequency_hz) && clip.frequency_hz > 0)
          this.clips.set(clip.name, { ...clip });
      }),
    );
    const urls = this.scene.scripts.map((s) => new URL(s.path, this.assetBase));
    try {
      const modules = await loadSceneModules(this, urls, cacheBust);
      for (const mod of modules) {
        const hooks = {};
        for (const name of ["onInit", "onFixedUpdate", "onCollision", "onAfterFixedUpdate"]) {
          const fn = typeof mod[name] === "function" ? mod[name] : mod.default?.[name];
          if (typeof fn === "function") hooks[name] = fn;
        }
        this.hooks.push(hooks);
      }
      this.storage.initialize(() => {
        this.hooks.forEach((h) => h.onInit?.(this.world));
        this.followCamera();
      });
    } catch (error) {
      this.moduleFrame?.remove();
      this.moduleFrame = null;
      throw error;
    }
    // Native scene changes commit at the end of a fixed tick, even when
    // requested during initialization. A later hook can replace this request.
    if (this.nextScene) {
      this.initialSceneRequest = this.nextScene;
      this.nextScene = null;
    }
  }
  spawnEntity(spec) {
    if (!spec?.name || this.entities.has(spec.name)) return false;
    const src = spec.meshSource ? this.entities.get(spec.meshSource) : null;
    if (spec.meshSource && !src?.render?.mesh) return false;
    const render = src
      ? {
          ...structuredClone(src.render),
          hidden: false,
          color: spec.color || src.render.color || [1, 1, 1, 1],
        }
      : {
          primitive: spec.shape || "box",
          color: spec.color || [0.85, 0.85, 0.9, 1],
          size: spec.halfExtents || [
            spec.radius || 0.5,
            spec.halfHeight || spec.radius || 0.5,
            spec.radius || 0.5,
          ],
          hidden: false,
        };
    const collider = spec.shape
      ? {
          shape: spec.shape,
          half_extents: spec.halfExtents,
          radius: spec.radius,
          half_height: spec.halfHeight,
          is_sensor: !!spec.isSensor,
          layer: spec.layer ?? 1,
          mask: spec.mask ?? 0xffffffff,
        }
      : null;
    const body = spec.bodyType
      ? {
          body_type: spec.bodyType,
          mass: spec.mass ?? 1,
          friction: spec.friction ?? 0.5,
          restitution: spec.restitution ?? 0.2,
          linear_damping: spec.linearDamping ?? 0.02,
          angular_damping: spec.angularDamping ?? 0.02,
          gravity_scale: spec.gravityScale ?? 1,
          ccd: !!spec.ccd,
          fixed_rotation: !!spec.fixedRotation,
        }
      : null;
    this.entities.set(spec.name, {
      name: spec.name,
      tags: [...(spec.tags || [])],
      parent: spec.parent || null,
      parent_bone: spec.parentBone ?? null,
      health: spec.health ?? null,
      transform: {
        position: [...(spec.position || [0, 0, 0])],
        rotation_deg: [...(spec.rotationDeg || [0, 0, 0])],
        scale: [...(spec.scale || [1, 1, 1])],
      },
      body,
      collider,
      render,
      v: [...(spec.linearVelocity || [0, 0, 0])],
      w: [...(spec.angularVelocity || [0, 0, 0])],
    });
    return true;
  }
  moveCharacter(name, delta, options = {}) {
    return this.world.moveCharacter(name, ...delta, options);
  }
  raycast(origin, dir, maxDistance, ignoreEntity = null) {
    return this.world.raycast(...origin, ...dir, maxDistance, ignoreEntity);
  }
  cameraRay(x, y, aspect) {
    const ratio = Number.isFinite(aspect) && aspect > 1e-4 ? aspect : 4 / 3;
    const nx = Number.isFinite(x) ? 2 * clamp(x) - 1 : 0;
    const ny = Number.isFinite(y) ? 1 - 2 * clamp(y) : 0;
    if (this.scene.scene.mode === "2d") {
      const [cx, cy] = this.camera.target,
        h = this.camera.ortho_height * 0.5;
      return {
        origin: vec([cx + nx * ratio * h, cy + ny * h, 0]),
        direction: vec([0, 0, -1]),
      };
    }
    const { eye, forward, right, up } = this.cameraFrame();
    const spread = 1 / focalScale(this.camera, ratio);
    const offset = add(mul(right, nx * ratio * spread), mul(up, ny * spread));
    return { origin: vec(eye), direction: vec(unit(add(forward, offset))) };
  }
  unlockAudio() {
    this.controls.audio.unlockAudio();
  }
  stopMusic(fade = 0) {
    this.controls.audio.stopMusic(fade);
  }
  transform(e, p = [0, 0, 0], seen = new Set()) {
    if (seen.has(e.name)) return p;
    seen.add(e.name);
    p = add(
      rotate(
        p.map((v, i) => v * e.transform.scale[i]),
        e.transform.rotation_deg,
      ),
      e.transform.position,
    );
    if (e.parent && e.parent_bone) {
      const bone = this.animation.getBoneWorldTransform(
        e.parent,
        e.parent_bone,
      );
      if (bone) {
        const m = bone.matrix;
        return [0, 1, 2].map(
          (i) => m[i] * p[0] + m[i + 4] * p[1] + m[i + 8] * p[2] + m[i + 12],
        );
      }
    }
    return e.parent && this.entities.has(e.parent)
      ? this.transform(this.entities.get(e.parent), p, seen)
      : p;
  }
  contact(a, b) {
    return this.physics.contact(a, b);
  }
  // Match the native simulation clock's catch-up limit after a suspended tab.
  advanceFrame(seconds) {
    if (!Number.isFinite(seconds) || seconds <= 0 || this.nextScene) return 0;
    const limit = 8;
    this.accumulator += Math.min(seconds, this.dt * limit);
    let steps = 0;
    while (!this.nextScene && this.accumulator >= this.dt && steps < limit) {
      this.step();
      this.accumulator -= this.dt;
      steps++;
    }
    if (this.nextScene) this.accumulator = 0;
    else if (this.accumulator >= this.dt) this.accumulator %= this.dt;
    return steps;
  }
  step() {
    this.tick++;
    // Consume the previous submission and receive state before scripts run.
    this.netClient?.step();
    this.hud = [];
    const editing = this.controls.step({
      width: this.canvas.width,
      height: this.canvas.height,
      devicePixelRatio: this.pixelRatio ?? 1,
      safeArea: this.safeArea ?? {},
    });
    this.controls.input.prepareGameplay(editing);
    this.hooks.forEach((h) => h.onFixedUpdate?.(this.world, this.dt));
    const paused = this.world.isPaused();
    this.gameplay.step(this.dt, paused);
    if (paused) {
      this.animation.clearFeedback();
    } else {
      this.animation.step(this.dt);
      const collisions = [];
      this.physics.step((event) => collisions.push(event));
      for (const p of this.particles) {
        p.life -= this.dt;
        p.v = add(p.v, mul(this.scene.scene.gravity, this.dt * p.gravity));
        p.p = add(p.p, mul(p.v, this.dt));
      }
      this.particles = this.particles.filter((p) => p.life > 0);
      this.advanceShake();
      for (const event of collisions)
        this.hooks.forEach((h) => h.onCollision?.(this.world, event));
      this.hooks.forEach((h) => h.onAfterFixedUpdate?.(this.world, this.dt));
    }
    this.followCamera();
    if (this.initialSceneRequest) {
      this.nextScene ??= this.initialSceneRequest;
      this.initialSceneRequest = null;
    }
    this.previousDown = new Set(this.down);
    this.pressed.clear();
    this.released.clear();
    this.delta = { x: 0, y: 0 };
    this.look = { x: 0, y: 0 };
    this.scroll = { x: 0, y: 0 };
  }
  advanceShake() {
    const shake = this.shake;
    if (shake.remaining <= 0) return;
    const amp =
      shake.intensity * Math.min(1, shake.remaining / shake.duration) ** 2;
    const sample = () => (this.rand() * 2 - 1) * amp;
    shake.offset = [
      sample(),
      sample(),
      this.scene.scene.mode === "3d" ? sample() * 0.5 : 0,
    ];
    shake.remaining = Math.max(
      0,
      Math.fround(shake.remaining - Math.fround(this.dt)),
    );
    if (!shake.remaining) {
      shake.intensity = 0;
      shake.offset = null;
    }
  }
  get renderCamera() {
    const { offset } = this.shake;
    if (!offset) return this.camera;
    return {
      ...this.camera,
      position: add(this.camera.position, offset),
      target: add(this.camera.target, mul(offset, 0.5)),
    };
  }
  followCamera() {
    const { follow, follow_offset } = this.camera;
    const target = follow && this.entities.get(follow);
    if (!target) return;
    const position = this.transform(target);
    if (this.scene.scene.mode === "2d") {
      const [x, y] = add(position, follow_offset ?? [0, 0, 0]);
      this.camera.target = [x, y, 0];
      this.camera.position = [x, y, this.camera.position[2]];
    } else {
      this.camera.target = position;
      this.camera.position = add(position, follow_offset ?? this.followOffset);
    }
  }
  drawTiles(ctx, project, width, height) {
    for (const map of this.scene.tilemaps || []) {
      // Tile IDs are one-based. Row zero is at the top, the origin at bottom left.
      const [x, bottom, scale] = project([...map.origin, 0]);
      const size = scale * map.tile_size,
        y = bottom - size * map.height;
      const image = this.images.get(map.texture);
      const cols = map.atlas_cols || 1,
        rows = map.atlas_rows || 1;
      const endRow = Math.min(map.height, Math.ceil((height - y) / size));
      const endCol = Math.min(map.width, Math.ceil((width - x) / size));
      const startCol = Math.max(0, Math.floor(-x / size));
      ctx.save();
      for (let row = Math.max(0, Math.floor(-y / size)); row < endRow; row++) {
        const top = Math.round(y + row * size),
          h = Math.round(y + (row + 1) * size) - top;
        for (let col = startCol; col < endCol; col++) {
          const id = map.tiles[row * map.width + col];
          if (!id) continue;
          const left = Math.round(x + col * size),
            w = Math.round(x + (col + 1) * size) - left;
          const color = map.palette?.[id] ?? [0.45, 0.52, 0.62, 1];
          if (image) {
            const frame = map.atlas_cols ? id - 1 : 0;
            const sw = image.width / cols,
              sh = image.height / rows;
            ctx.globalAlpha = color[3];
            ctx.drawImage(
              image,
              (frame % cols) * sw,
              Math.floor(frame / cols) * sh,
              sw,
              sh,
              left,
              top,
              w,
              h,
            );
          } else {
            ctx.fillStyle = css(color);
            ctx.fillRect(left, top, w, h);
          }
        }
      }
      ctx.restore();
    }
  }
  drawDebug(ctx, project) {
    const primitives = this.gameplay.getDebugPrimitives();
    if (!primitives.length) return;
    ctx.save();
    ctx.lineWidth = this.pixelRatio || 1;
    const segment = (a, b) => {
      if (!a || !b) return;
      ctx.moveTo(a[0], a[1]);
      ctx.lineTo(b[0], b[1]);
    };
    for (const shape of primitives) {
      ctx.strokeStyle = css(shape.color);
      ctx.beginPath();
      if (shape.kind === "line") {
        segment(project(shape.from), project(shape.to));
      } else if (shape.kind === "sphere") {
        const center = project(shape.center);
        if (center)
          ctx.arc(
            center[0],
            center[1],
            shape.radius * center[2],
            0,
            2 * Math.PI,
          );
      } else {
        const corners = Array.from({ length: 8 }, (_, i) =>
          project(
            shape.center.map(
              (v, k) => v + (i & (1 << k) ? 1 : -1) * shape.halfExtents[k],
            ),
          ),
        );
        for (let i = 0; i < 8; i++)
          for (const axis of [1, 2, 4])
            if (!(i & axis)) segment(corners[i], corners[i | axis]);
      }
      ctx.stroke();
    }
    ctx.restore();
  }
  render() {
    const canvas = this.canvas,
      ctx = canvas.getContext("2d"),
      width = canvas.width,
      height = canvas.height,
      mode = this.scene.scene.mode;
    ctx.clearRect(0, 0, width, height);
    ctx.fillStyle = css(this.scene.scene.background);
    ctx.fillRect(0, 0, width, height);
    if (this.scene.lighting) {
      const gradient = ctx.createLinearGradient(0, 0, 0, height);
      gradient.addColorStop(
        0,
        css(this.scene.lighting.sky_top || this.scene.scene.background),
      );
      gradient.addColorStop(
        1,
        css(this.scene.lighting.sky_horizon || this.scene.scene.background),
      );
      ctx.fillStyle = gradient;
      ctx.fillRect(0, 0, width, height);
    }
    const skybox = this.images.get(this.scene.lighting?.skybox);
    if (skybox) ctx.drawImage(skybox, 0, 0, width, height);
    const camera = this.renderCamera,
      forward = unit(sub(camera.target, camera.position)),
      right = unit(cross(forward, [0, 1, 0])),
      up = cross(right, forward),
      focal = (height / 2) * focalScale(camera, width / height);
    const project = (p) => {
      if (mode === "2d") {
        const s = height / camera.ortho_height;
        return [
          width / 2 + (p[0] - camera.target[0]) * s,
          height / 2 - (p[1] - camera.target[1]) * s,
          s,
          p[2],
        ];
      }
      const d = sub(p, camera.position),
        z = dot(d, forward);
      if (z < 0.1) return null;
      return [
        width / 2 + (dot(d, right) * focal) / z,
        height / 2 - (dot(d, up) * focal) / z,
        focal / z,
        z,
      ];
    };
    if (this.meshRenderer) {
      const meshCanvas = drawMeshRendererFrame(this, width, height);
      if (meshCanvas) ctx.drawImage(meshCanvas, 0, 0);
    }
    if (mode === "2d") this.drawTiles(ctx, project, width, height);
    const faces = [];
    for (const e of this.entities.values()) {
      const r = e.render;
      if (!r || r.hidden || (r.color?.[3] ?? 1) === 0) continue;
      const origin = r.camera_space
          ? this.cameraToWorld(this.transform(e))
          : this.transform(e),
        p = project(origin);
      if (!p) continue;
      if (mode === "2d") {
        const size = r.size ||
            e.collider?.half_extents || [
              e.collider?.radius || 0.5,
              e.collider?.radius || 0.5,
              0.5,
            ],
          s = e.transform.scale,
          im = this.images.get(r.texture),
          w = size[0] * 2 * p[2] * s[0],
          h = size[1] * 2 * p[2] * s[1];
        ctx.save();
        ctx.translate(p[0], p[1]);
        ctx.rotate((-e.transform.rotation_deg[2] * Math.PI) / 180);
        ctx.globalAlpha = r.color?.[3] ?? 1;
        if (im) {
          const a = r.atlas;
          if (a) {
            const columns = a.cols ?? a.columns ?? 1,
              rows = a.rows || 1,
              frame = a.index ?? a.frame ?? 0,
              sw = im.width / columns,
              sh = im.height / rows;
            ctx.drawImage(
              im,
              (frame % columns) * sw,
              Math.floor(frame / columns) * sh,
              sw,
              sh,
              -w / 2,
              -h / 2,
              w,
              h,
            );
          } else ctx.drawImage(im, -w / 2, -h / 2, w, h);
        } else {
          ctx.fillStyle = css(r.color);
          if (["circle", "sphere"].includes(r.primitive)) {
            ctx.beginPath();
            ctx.ellipse(0, 0, w / 2, h / 2, 0, 0, Math.PI * 2);
            ctx.fill();
          } else ctx.fillRect(-w / 2, -h / 2, w, h);
        }
        ctx.restore();
        continue;
      }
      if (
        this.meshRenderer &&
        (this.meshes.has(r.mesh) || this.meshRenderer.handlesEntity?.(this, e))
      )
        continue;
      let triangles =
        e.skinnedTriangles ||
        r.skinnedTriangles ||
        this.skinnedMeshes?.get?.(e.name) ||
        this.meshes.get(r.mesh);
      if (!triangles) {
        const size = r.size || e.collider?.half_extents || [0.5, 0.5, 0.5];
        if (["sphere", "circle", "capsule"].includes(r.primitive)) {
          triangles = [];
          for (let lat = 0; lat < 8; lat++)
            for (let lon = 0; lon < 12; lon++) {
              const point = (a, b) => [
                  Math.cos(b) * Math.sin(a) * size[0],
                  Math.cos(a) * size[0],
                  Math.sin(b) * Math.sin(a) * size[0],
                ],
                a = (lat * Math.PI) / 8,
                b = (lon * Math.PI) / 6,
                c = ((lat + 1) * Math.PI) / 8,
                d = ((lon + 1) * Math.PI) / 6;
              for (const points of [
                [point(a, b), point(c, b), point(c, d)],
                [point(a, b), point(c, d), point(a, d)],
              ])
                triangles.push({ points, color: r.color });
            }
        } else {
          const v = Array.from({ length: 8 }, (_, i) =>
            size.map((n, j) => n * (i & (1 << j) ? 1 : -1)),
          );
          triangles = [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
          ].flatMap((ids) =>
            [
              [0, 1, 2],
              [0, 2, 3],
            ].map((t) => ({ points: t.map((i) => v[ids[i]]), color: r.color })),
          );
        }
      }
      for (const t of triangles) {
        const world = t.points.map((v) =>
            r.camera_space
              ? this.cameraToWorld(this.transform(e, v))
              : this.transform(e, v),
          ),
          screen = world.map(project);
        if (screen.some((v) => !v)) continue;
        const normal = unit(
            cross(sub(world[1], world[0]), sub(world[2], world[0])),
          ),
          light = unit(
            mul(this.scene.lighting?.direction || [-0.4, -1, -0.5], -1),
          );
        let shade = 0.38 + 0.62 * Math.abs(dot(normal, light));
        const center = mul(world.reduce(add, [0, 0, 0]), 1 / 3);
        for (const l of this.scene.lights || []) {
          const d = sub(l.position, center);
          shade +=
            Math.max(0, dot(normal, unit(d))) *
            (l.intensity || 1) *
            0.06 *
            clamp(1 - Math.hypot(...d) / (l.range || 10));
        }
        const color = (e.tint || t.color || r.color || [0.8, 0.85, 0.9, 1]).map(
          (v, i) =>
            i < 3 ? clamp(v * shade + (r.emissive?.[i] || 0) * 0.2) : v,
        );
        faces.push({
          screen,
          color,
          depth: screen.reduce((s, v) => s + v[3], 0) / 3,
          texture: t.texture,
          uv: t.uv,
        });
      }
    }
    faces.sort((a, b) => b.depth - a.depth);
    for (const face of faces) {
      const q = face.screen;
      ctx.beginPath();
      ctx.moveTo(q[0][0], q[0][1]);
      ctx.lineTo(q[1][0], q[1][1]);
      ctx.lineTo(q[2][0], q[2][1]);
      ctx.closePath();
      ctx.fillStyle = css(face.color);
      ctx.fill();
      if (face.texture && face.uv) {
        const im = face.texture,
          u = face.uv.map((v) => [v[0] * im.width, v[1] * im.height]);
        const det =
          u[0][0] * (u[1][1] - u[2][1]) +
          u[1][0] * (u[2][1] - u[0][1]) +
          u[2][0] * (u[0][1] - u[1][1]);
        if (Math.abs(det) > 0.0001) {
          const solve = (k) => [
            (q[0][k] * (u[1][1] - u[2][1]) +
              q[1][k] * (u[2][1] - u[0][1]) +
              q[2][k] * (u[0][1] - u[1][1])) /
              det,
            (q[0][k] * (u[2][0] - u[1][0]) +
              q[1][k] * (u[0][0] - u[2][0]) +
              q[2][k] * (u[1][0] - u[0][0])) /
              det,
            (q[0][k] * (u[1][0] * u[2][1] - u[2][0] * u[1][1]) +
              q[1][k] * (u[2][0] * u[0][1] - u[0][0] * u[2][1]) +
              q[2][k] * (u[0][0] * u[1][1] - u[1][0] * u[0][1])) /
              det,
          ];
          const x = solve(0),
            y = solve(1);
          ctx.save();
          ctx.clip();
          ctx.transform(x[0], y[0], x[1], y[1], x[2], y[2]);
          ctx.globalAlpha = face.color[3] ?? 1;
          ctx.drawImage(im, 0, 0);
          ctx.restore();
        }
      }
    }
    for (const particle of this.particles) {
      const p = project(particle.p);
      if (!p) continue;
      const alpha = ((particle.color[3] ?? 1) * particle.life) / particle.total,
        col = css([...particle.color.slice(0, 3), alpha]);
      const tail = particle.tailOffset
        ? add(particle.p, particle.tailOffset)
        : particle.streakSeconds > 0
          ? sub(particle.p, mul(particle.v, particle.streakSeconds))
          : null;
      if (tail) {
        const q = project(tail);
        if (q) {
          ctx.strokeStyle = col;
          ctx.lineWidth = Math.max(1, particle.size * p[2] * 2);
          ctx.beginPath();
          ctx.moveTo(p[0], p[1]);
          ctx.lineTo(q[0], q[1]);
          ctx.stroke();
          continue;
        }
      }
      ctx.fillStyle = col;
      ctx.beginPath();
      ctx.arc(p[0], p[1], Math.max(0.5, particle.size * p[2]), 0, Math.PI * 2);
      ctx.fill();
    }
    this.drawDebug(ctx, project);
    for (const [kind, a] of this.hud) {
      const [x, y, w, h] = a;
      if (kind === "text") {
        ctx.fillStyle = css(a[4]);
        ctx.textAlign = a[5] || "left";
        ctx.textBaseline = "top";
        ctx.font = `700 ${(a[3] ?? 1) * Math.min(width, height) * 0.026}px system-ui,sans-serif`;
        ctx.fillText(String(w), x * width, y * height);
        continue;
      }
      ctx.fillStyle = css(kind === "bar" ? a[5] : a[4]);
      ctx.fillRect(x * width, y * height, w * width, h * height);
      if (kind === "panel") {
        ctx.strokeStyle = css(a[5]);
        ctx.lineWidth = ((a[6] ?? 1) * height) / 720;
        ctx.strokeRect(x * width, y * height, w * width, h * height);
      }
      if (kind === "bar") {
        ctx.fillStyle = css(a[6]);
        ctx.fillRect(
          x * width,
          y * height,
          w * width * clamp(a[4]),
          h * height,
        );
      }
    }
    this.controls.renderMenu(
      ctx,
      width,
      height,
      this.safeArea ?? {},
      this.pixelRatio ?? 1,
    );
  }
}

async function boot() {
  const canvas = document.getElementById("viewport"),
    status = document.getElementById("status"),
    restartBtn = document.getElementById("restart"),
    hint = document.querySelector("footer span");
  let player,
    last = null,
    runCount = 0;
  let loading = false;
  function resize() {
    if (!player) return;
    const ratio = Math.min(2, window.devicePixelRatio || 1);
    const { width, height } = canvas.getBoundingClientRect();
    player.pixelRatio = ratio;
    canvas.width = Math.max(1, Math.round(width * ratio));
    canvas.height = Math.max(1, Math.round(height * ratio));
  }
  async function start(url) {
    if (loading) return;
    loading = true;
    const run = String(++runCount);
    let next;
    try {
      if (url) {
        next = await player.transition(url, run);
      } else {
        const entry = await fetchOK(new URL("scene.json", import.meta.url));
        next = new Player(await entry.json(), canvas);
        await next.load(run);
      }
    } catch (error) {
      next?.dispose();
      throw error;
    } finally {
      loading = false;
    }
    const resumeAudio = player?.audio?.state === "running";
    player?.dispose();
    player = next;
    if (resumeAudio) player.unlockAudio();
    const scene = player.scene;
    resize();
    if (canvas?.dataset)
      canvas.dataset.renderer = player.rendererBackend || "canvas";
    const isFps = !!scene.camera?.pointer_lock;
    status.textContent = scene.scene.name;
    if (restartBtn)
      restartBtn.textContent = isFps ? "Restart (F8)" : "Restart (R)";
    if (hint)
      hint.textContent = isFps
        ? "Click to lock mouse. WASD move, LMB shoot, RMB aim, R reload, Space jump, C crouch, F8 restart."
        : /flappy/i.test(scene.scene.name)
          ? "Space / click / touch to flap. R to restart."
          : "Use the scene controls. F8 to restart.";
    canvas.setAttribute(
      "aria-label",
      scene.scene.name + ". " + (hint?.textContent ?? ""),
    );
    canvas.focus();
    last = null;
  }
  const key = (k, down) => {
    if (!player) return;
    if (down) {
      if (!player.down.has(k)) player.pressed.add(k);
      player.down.add(k);
    } else {
      player.down.delete(k);
      player.released.add(k);
    }
  };
  canvas.addEventListener("compositionend", (e) => {
    if (player?.controls.menu.isEditing())
      player.controls.applyTextInput(e.data);
  });
  window.addEventListener("keydown", (e) => {
    if (!player || e.isComposing) return;
    const menu = player.controls.menu;
    if (
      menu.isEditing() &&
      !e.ctrlKey &&
      !e.metaKey &&
      !e.altKey &&
      [...e.key].length === 1
    ) {
      e.preventDefault();
      player.controls.applyTextInput(e.key);
      return;
    }
    if (menu.isOpen() && ["Tab", "Home", "End", "Backspace"].includes(e.code))
      e.preventDefault();
    if (
      [
        "Space",
        "ArrowUp",
        "ArrowDown",
        "ArrowLeft",
        "ArrowRight",
        "F8",
      ].includes(e.code)
    )
      e.preventDefault();
    player?.unlockAudio();
    key(e.code, true);
    if (e.code === "F8" && !e.repeat) {
      void start().catch(fail);
      return;
    }
    if (
      e.code === "KeyR" &&
      !menu.isOpen() &&
      !e.repeat &&
      !player?.scene?.camera?.pointer_lock
    ) {
      void start().catch(fail);
    }
  });
  window.addEventListener("keyup", (e) => key(e.code, false));
  const button = (e) =>
    ["MouseLeft", "MouseMiddle", "MouseRight"][e.button] || "MouseLeft";
  function updatePointer(e) {
    if (e.pointerType === "touch") player?.controls.input.setTouch(true);
    if (!player) return;
    const r = canvas.getBoundingClientRect();
    if (!r.width || !r.height) return;
    const next = {
      x: (e.clientX - r.left) / r.width,
      y: (e.clientY - r.top) / r.height,
    };
    player.delta = { x: next.x - player.mouse.x, y: next.y - player.mouse.y };
    player.mouse = next;
  }
  canvas.addEventListener("pointerdown", (e) => {
    updatePointer(e);
    e.preventDefault();
    canvas.focus();
    const isFps = !!player?.scene?.camera?.pointer_lock;
    if (isFps && document.pointerLockElement !== canvas) {
      try {
        canvas.requestPointerLock?.()?.catch(() => {});
      } catch {
        // Fallback drag look remains active if pointer lock is unavailable.
      }
    } else if (!isFps) {
      canvas.setPointerCapture(e.pointerId);
    }
    player?.unlockAudio();
    key(button(e), true);
  });
  canvas.addEventListener("pointerup", (e) => {
    updatePointer(e);
    key(button(e), false);
  });
  canvas.addEventListener("pointercancel", (e) => key(button(e), false));
  canvas.addEventListener("contextmenu", (e) => e.preventDefault());
  document.addEventListener("mousemove", (e) => {
    if (!player || document.pointerLockElement !== canvas) return;
    player.look.x += e.movementX * 0.002;
    player.look.y += e.movementY * 0.002;
  });
  canvas.addEventListener("pointermove", (e) => {
    if (!player) return;
    updatePointer(e);
    if (
      player.scene?.camera?.pointer_lock &&
      document.pointerLockElement !== canvas &&
      (e.buttons & 1 || e.buttons & 2)
    ) {
      player.look.x += e.movementX * 0.003;
      player.look.y += e.movementY * 0.003;
    }
  });
  canvas.addEventListener(
    "wheel",
    (e) => {
      if (!player) return;
      updatePointer(e);
      const menu = player.controls.menu.isOpen();
      if (menu) e.preventDefault();
      const scale =
        e.deltaMode === 0 ? 1 : e.deltaMode === 1 ? 16 : canvas.clientHeight;
      player.scroll.x += e.deltaX * scale;
      player.scroll.y += e.deltaY * scale;
    },
    { passive: false },
  );
  window.addEventListener("blur", () => {
    player?.down.clear();
    player?.pressed.clear();
    last = null;
    if (player) player.accumulator = 0;
  });
  restartBtn.onclick = () => {
    void start().catch(fail);
  };
  await start();
  new ResizeObserver(resize).observe(canvas);
  window.addEventListener("resize", resize);
  function frame(now) {
    try {
      if (loading) {
        last = null;
        requestAnimationFrame(frame);
        return;
      }
      if (last !== null) player.advanceFrame((now - last) / 1000);
      last = now;
      player.render();
      if (player.nextScene) {
        const url = player.nextScene;
        player.nextScene = null;
        void start(url)
          .catch(fail)
          .finally(() => {
            last = null;
            requestAnimationFrame(frame);
          });
        return;
      }
      requestAnimationFrame(frame);
    } catch (error) {
      fail(error);
    }
  }
  requestAnimationFrame(frame);
}
function fail(error) {
  console.error(error);
  const status = document.getElementById("status");
  if (status) status.textContent = error.message;
}
if (typeof document !== "undefined") boot().catch(fail);

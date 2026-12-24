// WebGPU 3D mesh renderer for the Kardyn web runner.
// Uses explicit bind groups, dynamic entity uniform offsets, optional MSAA,
// two-pass camera-space depth clearing, and in-place vertex updates for skinning.

export const VERTEX_FLOATS = 12;
export const VERTEX_STRIDE = VERTEX_FLOATS * 4;
export const SCENE_UNIFORM_FLOATS = 52;
export const SCENE_UNIFORM_BYTES = SCENE_UNIFORM_FLOATS * 4;
export const DRAW_UNIFORM_FLOATS = 20;
export const DRAW_UNIFORM_BYTES = DRAW_UNIFORM_FLOATS * 4;

export const GPU_BUFFER_USAGE = Object.freeze({
  COPY_SRC: 0x0004,
  COPY_DST: 0x0008,
  VERTEX: 0x0020,
  UNIFORM: 0x0040,
});

export const GPU_TEXTURE_USAGE = Object.freeze({
  COPY_SRC: 0x01,
  COPY_DST: 0x02,
  TEXTURE_BINDING: 0x04,
  RENDER_ATTACHMENT: 0x10,
});

export const GPU_SHADER_STAGE = Object.freeze({
  VERTEX: 0x1,
  FRAGMENT: 0x2,
});

const RENDERER_PREFERENCES = new Set(["auto", "webgpu", "webgl", "canvas"]);
const DEFAULT_COLOR = [0.8, 0.85, 0.9, 1];
const DEFAULT_LIGHT_DIR = [-0.4, -1, -0.5];
const DEFAULT_TARGET = [0, 0, -1];
const ZERO_3 = [0, 0, 0];
const UNIT_ORIGIN = [0, 0, 0];
const UNIT_X = [1, 0, 0];
const UNIT_Y = [0, 1, 0];
const UNIT_Z = [0, 0, 1];
const INITIAL_DRAW_CAPACITY = 64;
const VERTEX_BUFFER_SHRINK_THRESHOLD = 4096;
const DEFAULT_MAX_TEXTURE_DIM = 8192;

const bufferUsage = (name) => globalThis.GPUBufferUsage?.[name] ?? GPU_BUFFER_USAGE[name];
const textureUsage = (name) => globalThis.GPUTextureUsage?.[name] ?? GPU_TEXTURE_USAGE[name];
const shaderStage = (name) => globalThis.GPUShaderStage?.[name] ?? GPU_SHADER_STAGE[name];

const isPowerOfTwo = (n) => n > 0 && (n & (n - 1)) === 0;

function safeDestroy(resource) {
  if (!resource || typeof resource.destroy !== "function") return;
  try {
    resource.destroy();
  } catch {
    // Ignore cleanup errors from lost or already-destroyed resources.
  }
}

export function alignUp(value, alignment) {
  const a = Math.max(1, alignment | 0);
  return Math.ceil(value / a) * a;
}

export function focalScale(camera, aspect) {
  const tangent = Math.tan(((camera?.fov_deg || 50) * Math.PI) / 360);
  return Math.min(1, aspect / (camera?.fit_aspect || aspect)) / tangent;
}

export function normalizeRendererPreference(value) {
  if (typeof value !== "string") return null;
  const lowered = value.trim().toLowerCase();
  return RENDERER_PREFERENCES.has(lowered) ? lowered : null;
}

export function selectRendererPreference(
  scene,
  explicit = null,
  search = globalThis.location?.search ?? "",
) {
  const fromExplicit = normalizeRendererPreference(explicit);
  if (fromExplicit) return fromExplicit;
  if (typeof search === "string" && search.length > 0) {
    try {
      const fromQuery = normalizeRendererPreference(new URLSearchParams(search).get("renderer"));
      if (fromQuery) return fromQuery;
    } catch {
      // Ignore malformed query strings.
    }
  }
  const fromScene = normalizeRendererPreference(scene?.scene?.renderer);
  if (fromScene) return fromScene;
  return "auto";
}

export const WEBGPU_SHADER_SOURCE = /* wgsl */ `
struct SceneUniforms {
  eye_focal: vec4<f32>,
  right_aspect: vec4<f32>,
  up_pad: vec4<f32>,
  forward_pad: vec4<f32>,
  light_dir_pad: vec4<f32>,
  light_pos_strength: array<vec4<f32>, 4>,
  light_color_range: array<vec4<f32>, 4>,
}

struct DrawUniforms {
  basis0: vec4<f32>,
  basis1: vec4<f32>,
  basis2: vec4<f32>,
  emissive_override: vec4<f32>,
  override_color: vec4<f32>,
}

@group(0) @binding(0) var<uniform> scene: SceneUniforms;
@group(1) @binding(0) var<uniform> draw: DrawUniforms;
@group(2) @binding(0) var imageSampler: sampler;
@group(2) @binding(1) var imageTex: texture_2d<f32>;

struct VertexInput {
  @location(0) position: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) color: vec4<f32>,
  @location(3) uv: vec2<f32>,
}

struct VertexOutput {
  @builtin(position) clip_position: vec4<f32>,
  @location(0) tint: vec4<f32>,
  @location(1) texcoord: vec2<f32>,
  @location(2) world_normal: vec3<f32>,
  @location(3) world_position: vec3<f32>,
}

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
  var out: VertexOutput;
  let basis = mat3x3<f32>(draw.basis0.xyz, draw.basis1.xyz, draw.basis2.xyz);
  let origin = vec3<f32>(draw.basis0.w, draw.basis1.w, draw.basis2.w);
  let p = basis * input.position + origin;
  let d = p - scene.eye_focal.xyz;
  let z = dot(d, scene.forward_pad.xyz);
  let focal = scene.eye_focal.w;
  let aspect = scene.right_aspect.w;
  // WebGPU clip-space depth maps [near=0.04, far=1000.04] onto [0, 1].
  out.clip_position = vec4<f32>(
    dot(d, scene.right_aspect.xyz) * focal / aspect,
    dot(d, scene.up_pad.xyz) * focal,
    1.00004 * z - 0.0400016,
    z,
  );
  out.world_position = p;
  let transformed_normal = basis * input.normal;
  let n_len = length(transformed_normal);
  out.world_normal = select(vec3<f32>(0.0, 1.0, 0.0), transformed_normal / max(n_len, 1e-6), n_len > 1e-6);
  out.tint = input.color;
  out.texcoord = input.uv;
  return out;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
  let n_len = length(input.world_normal);
  let n = select(vec3<f32>(0.0, 1.0, 0.0), input.world_normal / max(n_len, 1e-6), n_len > 1e-6);
  let shade = 0.4 + 0.6 * abs(dot(n, scene.light_dir_pad.xyz));
  var c = mix(input.tint, draw.override_color, draw.emissive_override.w);
  var illumination = vec3<f32>(shade);
  for (var i: u32 = 0u; i < 4u; i = i + 1u) {
    let d = scene.light_pos_strength[i].xyz - input.world_position;
    let dist = length(d);
    let range = max(0.01, scene.light_color_range[i].w);
    let attenuation = max(0.0, 1.0 - dist / range);
    let ldir = select(vec3<f32>(0.0), d / max(dist, 1e-6), dist > 1e-6);
    illumination += scene.light_color_range[i].xyz * scene.light_pos_strength[i].w * 0.06 * attenuation * max(0.0, dot(n, ldir));
  }
  c *= textureSample(imageTex, imageSampler, input.texcoord);
  if (c.a < 0.02) {
    discard;
  }
  return vec4<f32>(c.rgb * illumination + draw.emissive_override.xyz * 0.2, c.a);
}
`;

function writeTriangleToFloatArray(data, baseFloat, triangle, trackDiff = false) {
  const pts = triangle.points;
  const p0 = pts[0];
  const p1 = pts[1];
  const p2 = pts[2];
  const triNormals = triangle.normals;
  const triNormal = triangle.normal;
  let fnx = 0;
  let fny = 0;
  let fnz = 0;
  if (!triNormals && !triNormal) {
    const e1x = p1[0] - p0[0];
    const e1y = p1[1] - p0[1];
    const e1z = p1[2] - p0[2];
    const e2x = p2[0] - p0[0];
    const e2y = p2[1] - p0[1];
    const e2z = p2[2] - p0[2];
    const cx = e1y * e2z - e1z * e2y;
    const cy = e1z * e2x - e1x * e2z;
    const cz = e1x * e2y - e1y * e2x;
    const len = Math.hypot(cx, cy, cz);
    if (len > 0) {
      fnx = cx / len;
      fny = cy / len;
      fnz = cz / len;
    }
  }
  const color = triangle.color || DEFAULT_COLOR;
  const c0 = color[0];
  const c1 = color[1];
  const c2 = color[2];
  const c3 = color[3] ?? 1;
  const uvs = triangle.uv;

  if (!trackDiff) {
    for (let i = 0; i < 3; i++) {
      const o = baseFloat + i * VERTEX_FLOATS;
      const p = pts[i];
      const n = triNormals ? triNormals[i] || triNormal : triNormal;
      const uv = uvs ? uvs[i] : null;
      data[o + 0] = p[0];
      data[o + 1] = p[1];
      data[o + 2] = p[2];
      data[o + 3] = n ? n[0] : fnx;
      data[o + 4] = n ? n[1] : fny;
      data[o + 5] = n ? n[2] : fnz;
      data[o + 6] = c0;
      data[o + 7] = c1;
      data[o + 8] = c2;
      data[o + 9] = c3;
      data[o + 10] = uv ? uv[0] : 0;
      data[o + 11] = uv ? uv[1] : 0;
    }
    return true;
  }

  let changed = false;
  const fc0 = Math.fround(c0);
  const fc1 = Math.fround(c1);
  const fc2 = Math.fround(c2);
  const fc3 = Math.fround(c3);
  const ffnx = Math.fround(fnx);
  const ffny = Math.fround(fny);
  const ffnz = Math.fround(fnz);
  for (let i = 0; i < 3; i++) {
    const o = baseFloat + i * VERTEX_FLOATS;
    const p = pts[i];
    const n = triNormals ? triNormals[i] || triNormal : triNormal;
    const uv = uvs ? uvs[i] : null;
    const v0 = Math.fround(p[0]);
    const v1 = Math.fround(p[1]);
    const v2 = Math.fround(p[2]);
    const v3 = n ? Math.fround(n[0]) : ffnx;
    const v4 = n ? Math.fround(n[1]) : ffny;
    const v5 = n ? Math.fround(n[2]) : ffnz;
    const v10 = uv ? Math.fround(uv[0]) : 0;
    const v11 = uv ? Math.fround(uv[1]) : 0;

    if (
      data[o + 0] !== v0 ||
      data[o + 1] !== v1 ||
      data[o + 2] !== v2 ||
      data[o + 3] !== v3 ||
      data[o + 4] !== v4 ||
      data[o + 5] !== v5 ||
      data[o + 6] !== fc0 ||
      data[o + 7] !== fc1 ||
      data[o + 8] !== fc2 ||
      data[o + 9] !== fc3 ||
      data[o + 10] !== v10 ||
      data[o + 11] !== v11
    ) {
      changed = true;
      data[o + 0] = v0;
      data[o + 1] = v1;
      data[o + 2] = v2;
      data[o + 3] = v3;
      data[o + 4] = v4;
      data[o + 5] = v5;
      data[o + 6] = fc0;
      data[o + 7] = fc1;
      data[o + 8] = fc2;
      data[o + 9] = fc3;
      data[o + 10] = v10;
      data[o + 11] = v11;
    }
  }
  return changed;
}

function packMeshBatchesInternal(triangles, reuseByImage = null) {
  const groups = new Map();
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
    if (!Array.isArray(t.vertexIndices) || t.vertexIndices.length < 3) {
      group.hasVertexIndices = false;
    }
  }
  const batches = [];
  for (const [image, group] of groups) {
    const triCount = group.triangles.length;
    if (triCount === 0) continue;
    const count = triCount * 3;
    const neededFloats = count * VERTEX_FLOATS;
    const neededBytes = neededFloats * 4;
    const prevBatch = reuseByImage ? reuseByImage.get(image) : null;
    if (prevBatch) reuseByImage.delete(image);

    let data;
    if (
      prevBatch?.data &&
      prevBatch.data.length >= neededFloats &&
      (prevBatch.data.byteLength <= VERTEX_BUFFER_SHRINK_THRESHOLD ||
        neededBytes > prevBatch.data.byteLength / 4)
    ) {
      data = prevBatch.data;
    } else {
      data = new Float32Array(neededFloats);
    }

    let triangleIndices;
    if (prevBatch?.triangleIndices && prevBatch.triangleIndices.length === triCount) {
      triangleIndices = prevBatch.triangleIndices;
      for (let k = 0; k < triCount; k++) {
        triangleIndices[k] = group.triangleIndices[k];
      }
    } else {
      triangleIndices = Uint32Array.from(group.triangleIndices);
    }

    let vertexIndices = null;
    if (group.hasVertexIndices) {
      if (prevBatch?.vertexIndices && prevBatch.vertexIndices.length === count) {
        vertexIndices = prevBatch.vertexIndices;
      } else {
        vertexIndices = new Uint32Array(count);
      }
    }

    let maxVertexIndex = -1;
    for (let k = 0; k < triCount; k++) {
      const t = group.triangles[k];
      writeTriangleToFloatArray(data, k * 3 * VERTEX_FLOATS, t, false);
      if (vertexIndices) {
        for (let c = 0; c < 3; c++) {
          const vi = t.vertexIndices[c] >>> 0;
          vertexIndices[k * 3 + c] = vi;
          if (vi > maxVertexIndex) maxVertexIndex = vi;
        }
      }
    }
    const batch = {
      image,
      data,
      count,
      triangleIndices,
      vertexIndices,
      maxVertexIndex,
      bindGroup: prevBatch?.bindGroup || null,
    };
    if (prevBatch?.vertexBuffer) {
      batch.vertexBuffer = prevBatch.vertexBuffer;
      batch.capacityBytes = prevBatch.capacityBytes || 0;
      prevBatch.vertexBuffer = null;
      prevBatch.capacityBytes = 0;
    }
    batches.push(batch);
  }
  return batches;
}

export function packMeshBatches(triangles) {
  return packMeshBatchesInternal(triangles, null);
}

// Returns 0 on topology mismatch, 1 when repacked with identical floats, 2 when modified.
function repackBatchVerticesDetailed(batch, source, normals = null, totalTriangles = 0) {
  if (!source) return 0;
  if (Array.isArray(source) && (source.length === 0 || typeof source[0] === "object")) {
    const triIndices = batch.triangleIndices;
    if (totalTriangles > 0 && source.length !== totalTriangles) return 0;
    let changed = false;
    for (let k = 0; k < triIndices.length; k++) {
      const t = source[triIndices[k]];
      if (!t || (t.texture || null) !== batch.image) return 0;
      if (writeTriangleToFloatArray(batch.data, k * 3 * VERTEX_FLOATS, t, true)) {
        changed = true;
      }
    }
    return changed ? 2 : 1;
  }

  const positions =
    ArrayBuffer.isView(source) || typeof source[0] === "number"
      ? source
      : source.positions || source.vertices;
  const normalSource = normals || source.normals || null;
  if (!positions || typeof positions.length !== "number") return 0;

  const expandedFloats = (totalTriangles || batch.triangleIndices.length) * 9;
  const hasVertexIndices = batch.vertexIndices !== null && batch.maxVertexIndex >= 0;
  const indexedFloats = hasVertexIndices ? (batch.maxVertexIndex + 1) * 3 : 0;
  const useVertexIndices =
    hasVertexIndices &&
    source?.indexed !== false &&
    (source?.indexed === true ||
      positions.length < expandedFloats ||
      positions.length === indexedFloats) &&
    positions.length >= indexedFloats;

  if (!useVertexIndices && positions.length < expandedFloats) return 0;

  const hasNormals =
    normalSource &&
    typeof normalSource.length === "number" &&
    normalSource.length >= (useVertexIndices ? (batch.maxVertexIndex + 1) * 3 : expandedFloats);

  const data = batch.data;
  const triIndices = batch.triangleIndices;
  const vIndices = batch.vertexIndices;
  let changed = false;

  for (let k = 0; k < triIndices.length; k++) {
    const ti = triIndices[k];
    const base = k * 3 * VERTEX_FLOATS;
    const i0 = (useVertexIndices ? vIndices[k * 3] : ti * 3) * 3;
    const i1 = (useVertexIndices ? vIndices[k * 3 + 1] : ti * 3 + 1) * 3;
    const i2 = (useVertexIndices ? vIndices[k * 3 + 2] : ti * 3 + 2) * 3;

    const p0x = Math.fround(positions[i0]);
    const p0y = Math.fround(positions[i0 + 1]);
    const p0z = Math.fround(positions[i0 + 2]);
    const p1x = Math.fround(positions[i1]);
    const p1y = Math.fround(positions[i1 + 1]);
    const p1z = Math.fround(positions[i1 + 2]);
    const p2x = Math.fround(positions[i2]);
    const p2y = Math.fround(positions[i2 + 1]);
    const p2z = Math.fround(positions[i2 + 2]);

    let n0x, n0y, n0z, n1x, n1y, n1z, n2x, n2y, n2z;
    if (hasNormals) {
      n0x = Math.fround(normalSource[i0]);
      n0y = Math.fround(normalSource[i0 + 1]);
      n0z = Math.fround(normalSource[i0 + 2]);
      n1x = Math.fround(normalSource[i1]);
      n1y = Math.fround(normalSource[i1 + 1]);
      n1z = Math.fround(normalSource[i1 + 2]);
      n2x = Math.fround(normalSource[i2]);
      n2y = Math.fround(normalSource[i2 + 1]);
      n2z = Math.fround(normalSource[i2 + 2]);
    } else {
      const e1x = p1x - p0x;
      const e1y = p1y - p0y;
      const e1z = p1z - p0z;
      const e2x = p2x - p0x;
      const e2y = p2y - p0y;
      const e2z = p2z - p0z;
      const cx = e1y * e2z - e1z * e2y;
      const cy = e1z * e2x - e1x * e2z;
      const cz = e1x * e2y - e1y * e2x;
      const len = Math.hypot(cx, cy, cz);
      const fnx = len > 0 ? Math.fround(cx / len) : 0;
      const fny = len > 0 ? Math.fround(cy / len) : 0;
      const fnz = len > 0 ? Math.fround(cz / len) : 0;
      n0x = n1x = n2x = fnx;
      n0y = n1y = n2y = fny;
      n0z = n1z = n2z = fnz;
    }

    const o1 = base + VERTEX_FLOATS;
    const o2 = base + VERTEX_FLOATS * 2;
    if (
      data[base + 0] !== p0x ||
      data[base + 1] !== p0y ||
      data[base + 2] !== p0z ||
      data[base + 3] !== n0x ||
      data[base + 4] !== n0y ||
      data[base + 5] !== n0z ||
      data[o1 + 0] !== p1x ||
      data[o1 + 1] !== p1y ||
      data[o1 + 2] !== p1z ||
      data[o1 + 3] !== n1x ||
      data[o1 + 4] !== n1y ||
      data[o1 + 5] !== n1z ||
      data[o2 + 0] !== p2x ||
      data[o2 + 1] !== p2y ||
      data[o2 + 2] !== p2z ||
      data[o2 + 3] !== n2x ||
      data[o2 + 4] !== n2y ||
      data[o2 + 5] !== n2z
    ) {
      changed = true;
      data[base + 0] = p0x;
      data[base + 1] = p0y;
      data[base + 2] = p0z;
      data[base + 3] = n0x;
      data[base + 4] = n0y;
      data[base + 5] = n0z;
      data[o1 + 0] = p1x;
      data[o1 + 1] = p1y;
      data[o1 + 2] = p1z;
      data[o1 + 3] = n1x;
      data[o1 + 4] = n1y;
      data[o1 + 5] = n1z;
      data[o2 + 0] = p2x;
      data[o2 + 1] = p2y;
      data[o2 + 2] = p2z;
      data[o2 + 3] = n2x;
      data[o2 + 4] = n2y;
      data[o2 + 5] = n2z;
    }
  }
  return changed ? 2 : 1;
}

export function repackBatchVertices(batch, source, normals = null, totalTriangles = 0) {
  return repackBatchVerticesDetailed(batch, source, normals, totalTriangles) !== 0;
}

function fillEntityMeshInput(player, entity, out) {
  const r = entity?.render;
  if (!r) return null;

  if (typeof player.resolveEntityMesh === "function") {
    const resolved = player.resolveEntityMesh(entity);
    if (resolved) {
      if (Array.isArray(resolved)) {
        out.cacheKey = `entity:${entity.name}:${r.mesh || ""}`;
        out.triangles = resolved;
        out.vertices = null;
        out.normals = null;
        out.version = resolved.version ?? entity.skinVersion ?? r.meshVersion;
        out.dynamic = !!resolved.dynamic;
        out.dirty = !!resolved.dirty;
        out.entityScoped = true;
        out.dirtyTarget0 = resolved;
        out.dirtyTarget1 = null;
        return out;
      }
      const triangles = resolved.triangles || player.meshes.get(r.mesh) || null;
      if (triangles) {
        out.cacheKey = resolved.key ?? `entity:${entity.name}:${r.mesh || ""}`;
        out.triangles = triangles;
        out.vertices = resolved.positions || resolved.vertices || null;
        out.normals = resolved.normals || null;
        out.version = resolved.version ?? entity.skinVersion ?? r.meshVersion ?? triangles.version;
        out.dynamic = !!resolved.dynamic || !!triangles.dynamic;
        out.dirty = !!resolved.dirty || !!triangles.dirty;
        out.entityScoped = true;
        out.dirtyTarget0 = resolved;
        out.dirtyTarget1 = triangles;
        return out;
      }
    }
  }

  const skinnedTriangles =
    entity.skinnedTriangles ||
    r.skinnedTriangles ||
    player.skinnedMeshes?.get?.(entity.name) ||
    null;
  if (skinnedTriangles) {
    out.cacheKey = `entity:${entity.name}:${r.mesh || ""}`;
    out.triangles = skinnedTriangles;
    out.vertices = null;
    out.normals = null;
    out.version = entity.skinVersion ?? r.meshVersion ?? skinnedTriangles.version;
    out.dynamic = !!skinnedTriangles.dynamic;
    out.dirty = !!skinnedTriangles.dirty;
    out.entityScoped = true;
    out.dirtyTarget0 = skinnedTriangles;
    out.dirtyTarget1 = null;
    return out;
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
        skinnedVertices.version ?? entity.skinVersion ?? r.meshVersion ?? baseMesh.version;
      out.cacheKey = `entity:${entity.name}:${r.mesh}`;
      out.triangles = baseMesh;
      out.vertices = positions;
      out.normals = skinnedVertices.normals || null;
      out.version = version;
      out.dynamic =
        skinnedVertices.dynamic !== undefined
          ? !!skinnedVertices.dynamic
          : version === undefined && skinnedVertices.dirty === undefined;
      out.dirty = !!skinnedVertices.dirty;
      out.entityScoped = true;
      out.dirtyTarget0 = skinnedVertices;
      out.dirtyTarget1 = null;
      return out;
    }
  }

  if (!baseMesh) return null;
  out.cacheKey = r.mesh;
  out.triangles = baseMesh;
  out.vertices = null;
  out.normals = null;
  out.version = baseMesh.version ?? r.meshVersion;
  out.dynamic = !!baseMesh.dynamic;
  out.dirty = !!baseMesh.dirty;
  out.entityScoped = false;
  out.dirtyTarget0 = baseMesh;
  out.dirtyTarget1 = null;
  return out;
}

function clearMeshInputDirty(input) {
  if (input.dirtyTarget0?.dirty) input.dirtyTarget0.dirty = false;
  if (input.dirtyTarget1?.dirty) input.dirtyTarget1.dirty = false;
}

export function resolveEntityMeshInput(player, entity) {
  const filled = fillEntityMeshInput(player, entity, {});
  if (!filled) return null;
  const target0 = filled.dirtyTarget0;
  const target1 = filled.dirtyTarget1;
  return {
    cacheKey: filled.cacheKey,
    triangles: filled.triangles,
    vertices: filled.vertices,
    normals: filled.normals,
    version: filled.version,
    dynamic: filled.dynamic,
    dirty: filled.dirty,
    markClean: () => {
      if (target0?.dirty) target0.dirty = false;
      if (target1?.dirty) target1.dirty = false;
    },
  };
}

function fillCameraFrame(out, camera) {
  const eye = camera?.position || ZERO_3;
  const target = camera?.target || DEFAULT_TARGET;
  const ex = eye[0];
  const ey = eye[1];
  const ez = eye[2];

  let fx = target[0] - ex;
  let fy = target[1] - ey;
  let fz = target[2] - ez;
  const flen = Math.hypot(fx, fy, fz);
  if (flen > 0) {
    fx /= flen;
    fy /= flen;
    fz /= flen;
  } else {
    fx = 0;
    fy = 0;
    fz = 0;
  }

  let rx = -fz;
  let rz = fx;
  const rlen = Math.hypot(rx, rz);
  if (rlen > 0) {
    rx /= rlen;
    rz /= rlen;
  } else {
    rx = 0;
    rz = 0;
  }

  out.eye[0] = ex;
  out.eye[1] = ey;
  out.eye[2] = ez;
  out.forward[0] = fx;
  out.forward[1] = fy;
  out.forward[2] = fz;
  out.right[0] = rx;
  out.right[1] = 0;
  out.right[2] = rz;
  out.up[0] = -rz * fy;
  out.up[1] = rz * fx - rx * fz;
  out.up[2] = rx * fy;
  return out;
}

export function computeCameraFrame(camera) {
  return fillCameraFrame(
    { eye: [0, 0, 0], forward: [0, 0, 0], right: [0, 0, 0], up: [0, 0, 0] },
    camera,
  );
}

export function writeSceneUniforms(
  target,
  player,
  width,
  height,
  frame = null,
  cameraOverride = null,
) {
  const camera = cameraOverride ?? player.renderCamera ?? player.camera;
  const cam = frame || computeCameraFrame(camera);
  const { eye, forward, right, up } = cam;
  const aspect = width / Math.max(1, height);
  const focal = focalScale(camera, aspect);
  const rawLight = player.scene.lighting?.direction || DEFAULT_LIGHT_DIR;
  const lx = -rawLight[0];
  const ly = -rawLight[1];
  const lz = -rawLight[2];
  const llen = Math.hypot(lx, ly, lz);

  target[0] = eye[0];
  target[1] = eye[1];
  target[2] = eye[2];
  target[3] = focal;

  target[4] = right[0];
  target[5] = right[1];
  target[6] = right[2];
  target[7] = aspect;

  target[8] = up[0];
  target[9] = up[1];
  target[10] = up[2];
  target[11] = 0;

  target[12] = forward[0];
  target[13] = forward[1];
  target[14] = forward[2];
  target[15] = 0;

  target[16] = llen > 0 ? lx / llen : 0;
  target[17] = llen > 0 ? ly / llen : 0;
  target[18] = llen > 0 ? lz / llen : 0;
  target[19] = 0;

  const lights = player.scene.lights;
  const lightCount = lights ? Math.min(4, lights.length) : 0;
  for (let i = 0; i < 4; i++) {
    const light = i < lightCount ? lights[i] : null;
    const posOffset = 20 + i * 4;
    const pos = light?.position;
    target[posOffset + 0] = pos ? pos[0] : 0;
    target[posOffset + 1] = pos ? pos[1] : 0;
    target[posOffset + 2] = pos ? pos[2] : 0;
    target[posOffset + 3] = light?.intensity || 0;

    const colOffset = 36 + i * 4;
    const col = light?.color;
    target[colOffset + 0] = col ? col[0] : 0;
    target[colOffset + 1] = col ? col[1] : 0;
    target[colOffset + 2] = col ? col[2] : 0;
    target[colOffset + 3] = light?.range || 1;
  }
  return cam;
}

export function writeDrawUniforms(target, floatOffset, entity, player, cameraFrame, camSpace) {
  const o = player.transform(entity, UNIT_ORIGIN);
  const px = player.transform(entity, UNIT_X);
  const py = player.transform(entity, UNIT_Y);
  const pz = player.transform(entity, UNIT_Z);

  const ox = o[0];
  const oy = o[1];
  const oz = o[2];
  const d0x = px[0] - ox;
  const d0y = px[1] - oy;
  const d0z = px[2] - oz;
  const d1x = py[0] - ox;
  const d1y = py[1] - oy;
  const d1z = py[2] - oz;
  const d2x = pz[0] - ox;
  const d2y = pz[1] - oy;
  const d2z = pz[2] - oz;

  if (camSpace) {
    const { eye, forward, right, up } = cameraFrame;
    const rx = right[0];
    const ry = right[1];
    const rz = right[2];
    const ux = up[0];
    const uy = up[1];
    const uz = up[2];
    const fx = forward[0];
    const fy = forward[1];
    const fz = forward[2];

    target[floatOffset + 0] = rx * d0x + ux * d0y - fx * d0z;
    target[floatOffset + 1] = ry * d0x + uy * d0y - fy * d0z;
    target[floatOffset + 2] = rz * d0x + uz * d0y - fz * d0z;
    target[floatOffset + 3] = eye[0] + rx * ox + ux * oy - fx * oz;

    target[floatOffset + 4] = rx * d1x + ux * d1y - fx * d1z;
    target[floatOffset + 5] = ry * d1x + uy * d1y - fy * d1z;
    target[floatOffset + 6] = rz * d1x + uz * d1y - fz * d1z;
    target[floatOffset + 7] = eye[1] + ry * ox + uy * oy - fy * oz;

    target[floatOffset + 8] = rx * d2x + ux * d2y - fx * d2z;
    target[floatOffset + 9] = ry * d2x + uy * d2y - fy * d2z;
    target[floatOffset + 10] = rz * d2x + uz * d2y - fz * d2z;
    target[floatOffset + 11] = eye[2] + rz * ox + uz * oy - fz * oz;
  } else {
    target[floatOffset + 0] = d0x;
    target[floatOffset + 1] = d0y;
    target[floatOffset + 2] = d0z;
    target[floatOffset + 3] = ox;

    target[floatOffset + 4] = d1x;
    target[floatOffset + 5] = d1y;
    target[floatOffset + 6] = d1z;
    target[floatOffset + 7] = oy;

    target[floatOffset + 8] = d2x;
    target[floatOffset + 9] = d2y;
    target[floatOffset + 10] = d2z;
    target[floatOffset + 11] = oz;
  }

  const emissive = entity.render?.emissive;
  target[floatOffset + 12] = emissive ? emissive[0] || 0 : 0;
  target[floatOffset + 13] = emissive ? emissive[1] || 0 : 0;
  target[floatOffset + 14] = emissive ? emissive[2] || 0 : 0;

  const tint = entity.tint;
  target[floatOffset + 15] = tint ? 1 : 0;
  target[floatOffset + 16] = tint ? (tint[0] ?? 1) : 1;
  target[floatOffset + 17] = tint ? (tint[1] ?? 1) : 1;
  target[floatOffset + 18] = tint ? (tint[2] ?? 1) : 1;
  target[floatOffset + 19] = tint ? (tint[3] ?? 1) : 1;
}

export class WebGPUMeshRenderer {
  constructor(resources) {
    this.backend = "webgpu";
    this.canvas = resources.canvas;
    this.context = resources.context;
    this.adapter = resources.adapter;
    this.device = resources.device;
    this.format = resources.format;
    this.sampleCount = resources.sampleCount;
    this.pipeline = resources.pipeline;
    this.sceneBindGroup = resources.sceneBindGroup;
    this.sceneUniformBuffer = resources.sceneUniformBuffer;
    this.drawBindGroupLayout = resources.drawBindGroupLayout;
    this.textureBindGroupLayout = resources.textureBindGroupLayout;
    this.repeatSampler = resources.repeatSampler;
    this.clampSampler = resources.clampSampler;
    this.whiteTexture = resources.whiteTexture;
    this.whiteBindGroup = resources.whiteBindGroup;
    this.drawStride = resources.drawStride;
    this.drawStrideFloats = this.drawStride / 4;
    this.drawCapacity = resources.drawCapacity || INITIAL_DRAW_CAPACITY;
    this.drawUniformData = new Float32Array(this.drawCapacity * this.drawStrideFloats);
    if (resources.drawUniformBuffer && resources.drawBindGroup) {
      this.drawUniformBuffer = resources.drawUniformBuffer;
      this.drawBindGroup = resources.drawBindGroup;
    } else {
      let createdBuffer = null;
      try {
        createdBuffer = this.device.createBuffer({
          size: this.drawCapacity * this.drawStride,
          usage: bufferUsage("UNIFORM") | bufferUsage("COPY_DST"),
        });
        this.drawBindGroup = this.createDrawBindGroup(createdBuffer);
        this.drawUniformBuffer = createdBuffer;
      } catch (error) {
        safeDestroy(createdBuffer);
        throw error;
      }
    }
    this.sceneUniformData = new Float32Array(SCENE_UNIFORM_FLOATS);
    this._sceneUniformPrev = new Float32Array(SCENE_UNIFORM_FLOATS);
    this._sceneUniformUploaded = false;
    this._drawUniformUploadedSlots = 0;
    this._drawScratch = new Float32Array(DRAW_UNIFORM_FLOATS);
    this._cameraFrame = {
      eye: [0, 0, 0],
      forward: [0, 0, 0],
      right: [0, 0, 0],
      up: [0, 0, 0],
    };
    this._dynamicOffset = [0];
    this._worldEntities = [];
    this._worldBatches = [];
    this._worldSlots = [];
    this._camEntities = [];
    this._camBatches = [];
    this._camSlots = [];
    this._meshInput = {
      cacheKey: null,
      triangles: null,
      vertices: null,
      normals: null,
      version: undefined,
      dynamic: false,
      dirty: false,
      entityScoped: false,
      dirtyTarget0: null,
      dirtyTarget1: null,
    };
    this.cache = new Map();
    this.entityCacheKeys = new Map();
    this.textures = new Map();
    this.textureRefs = new Map();
    this.depthTexture = null;
    this.depthView = null;
    this.msaaTexture = null;
    this.msaaView = null;
    this.targetWidth = 0;
    this.targetHeight = 0;
    this.lost = false;
    this.lostReason = null;
    this.disposed = false;
    this._contextConfigured = resources.contextConfigured !== false;
    this._deviceDestroyed = false;
    this.onDeviceLost = resources.onDeviceLost || null;
    this.onUncapturedError = resources.onUncapturedError || null;
    this._uncapturedErrorListener = null;

    if (this.onUncapturedError && typeof this.device.addEventListener === "function") {
      this._uncapturedErrorListener = (event) => {
        if (!this.disposed && !this.lost) this.onUncapturedError?.(event?.error || event);
      };
      this.device.addEventListener("uncapturederror", this._uncapturedErrorListener);
    }

    if (this.device.lost && typeof this.device.lost.then === "function") {
      const handleDeviceLost = (info) => {
        // dispose() marks this renderer before destroying its device. A device
        // destroyed by the host while still in use needs a working fallback.
        if (this.disposed || this.lost) return;
        if (info?.reason === "destroyed") this._deviceDestroyed = true;
        this.lost = true;
        this.lostReason = info?.message || info?.reason || "WebGPU device lost";
        const callback = this.onDeviceLost;
        this.onDeviceLost = null;
        this.releaseResources({ destroyDevice: false });
        try {
          callback?.(info);
        } catch {
          // Keep device-loss handling from producing unhandled promise rejections.
        }
      };
      this.device.lost.then(handleDeviceLost, (err) => {
        handleDeviceLost({
          reason: "unknown",
          message: err?.message || "WebGPU device lost",
        });
      });
    }
  }

  createDrawBindGroup(buffer) {
    return this.device.createBindGroup({
      layout: this.drawBindGroupLayout,
      entries: [
        {
          binding: 0,
          resource: {
            buffer,
            offset: 0,
            size: DRAW_UNIFORM_BYTES,
          },
        },
      ],
    });
  }

  handlesEntity(player, entity) {
    const r = entity?.render;
    if (!r) return false;
    if (r.mesh && player.meshes?.get?.(r.mesh)) return true;
    if (
      entity.skinnedTriangles ||
      r.skinnedTriangles ||
      player.skinnedMeshes?.get?.(entity.name)
    ) {
      return true;
    }
    if (typeof player.resolveEntityMesh === "function") {
      const resolved = player.resolveEntityMesh(entity);
      if (resolved) {
        if (Array.isArray(resolved)) return true;
        if (resolved.triangles || (r.mesh && player.meshes?.get?.(r.mesh))) return true;
      }
    }
    return false;
  }

  clampDimension(value) {
    const v = Math.floor(value);
    if (!Number.isFinite(v) || v <= 0) return 0;
    const maxDim = this.device?.limits?.maxTextureDimension2D || DEFAULT_MAX_TEXTURE_DIM;
    return Math.min(v, maxDim);
  }

  releaseAttachmentTextures() {
    safeDestroy(this.depthTexture);
    safeDestroy(this.msaaTexture);
    this.depthTexture = null;
    this.depthView = null;
    this.msaaTexture = null;
    this.msaaView = null;
    this.targetWidth = 0;
    this.targetHeight = 0;
  }

  ensureAttachmentTextures(width, height) {
    if (
      this.depthTexture &&
      this.targetWidth === width &&
      this.targetHeight === height &&
      (this.sampleCount === 1 || this.msaaTexture)
    ) {
      return;
    }
    this.releaseAttachmentTextures();
    let nextDepth = null;
    let nextDepthView = null;
    let nextMsaa = null;
    let nextMsaaView = null;
    try {
      nextDepth = this.device.createTexture({
        size: [width, height, 1],
        sampleCount: this.sampleCount,
        format: "depth24plus",
        usage: textureUsage("RENDER_ATTACHMENT"),
      });
      nextDepthView = nextDepth.createView();
      if (this.sampleCount > 1) {
        nextMsaa = this.device.createTexture({
          size: [width, height, 1],
          sampleCount: this.sampleCount,
          format: this.format,
          usage: textureUsage("RENDER_ATTACHMENT"),
        });
        nextMsaaView = nextMsaa.createView();
      }
    } catch (error) {
      safeDestroy(nextMsaa);
      safeDestroy(nextDepth);
      throw error;
    }
    this.depthTexture = nextDepth;
    this.depthView = nextDepthView;
    this.msaaTexture = nextMsaa;
    this.msaaView = nextMsaaView;
    this.targetWidth = width;
    this.targetHeight = height;
  }

  ensureTargets(width, height) {
    if (this.disposed || this.lost) {
      throw new Error(this.lostReason || "WebGPU device is unavailable");
    }
    const w = this.clampDimension(width);
    const h = this.clampDimension(height);
    if (w === 0 || h === 0) {
      this.releaseAttachmentTextures();
      return;
    }
    if (this.canvas.width !== w) this.canvas.width = w;
    if (this.canvas.height !== h) this.canvas.height = h;
    this.ensureAttachmentTextures(w, h);
  }

  ensureDrawUniformCapacity(entityCount) {
    if (entityCount <= this.drawCapacity) return;
    let next = this.drawCapacity;
    while (next < entityCount) next *= 2;
    let nextBuffer = null;
    let nextBindGroup = null;
    let nextData = null;
    try {
      nextData = new Float32Array(next * this.drawStrideFloats);
      nextBuffer = this.device.createBuffer({
        size: next * this.drawStride,
        usage: bufferUsage("UNIFORM") | bufferUsage("COPY_DST"),
      });
      nextBindGroup = this.createDrawBindGroup(nextBuffer);
    } catch (error) {
      safeDestroy(nextBuffer);
      throw error;
    }
    safeDestroy(this.drawUniformBuffer);
    this.drawCapacity = next;
    this.drawUniformData = nextData;
    this.drawUniformBuffer = nextBuffer;
    this.drawBindGroup = nextBindGroup;
    this._drawUniformUploadedSlots = 0;
  }

  uploadBatchBuffer(batch, grow = false) {
    const neededFloats = (batch.count ?? batch.data.length / VERTEX_FLOATS) * VERTEX_FLOATS;
    const neededBytes = neededFloats * 4;
    if (neededBytes <= 0) return;
    const mustGrow = !batch.vertexBuffer || neededBytes > (batch.capacityBytes || 0);
    const shouldShrink =
      !mustGrow &&
      batch.capacityBytes > VERTEX_BUFFER_SHRINK_THRESHOLD &&
      neededBytes <= batch.capacityBytes / 4;
    if (mustGrow || shouldShrink) {
      const nextBytes = mustGrow
        ? grow && batch.capacityBytes > 0
          ? Math.max(neededBytes, batch.capacityBytes * 2)
          : neededBytes
        : Math.max(neededBytes * 2, VERTEX_BUFFER_SHRINK_THRESHOLD);
      const prevBuffer = batch.vertexBuffer;
      const nextBuffer = this.device.createBuffer({
        size: nextBytes,
        usage: bufferUsage("VERTEX") | bufferUsage("COPY_DST"),
      });
      safeDestroy(prevBuffer);
      batch.vertexBuffer = nextBuffer;
      batch.capacityBytes = nextBytes;
    }
    this.device.queue.writeBuffer(batch.vertexBuffer, 0, batch.data, 0, neededFloats);
  }

  retainBatchImages(batches) {
    for (let i = 0; i < batches.length; i++) {
      const img = batches[i].image;
      if (!img) continue;
      this.textureRefs.set(img, (this.textureRefs.get(img) || 0) + 1);
    }
  }

  releaseBatchImages(batches) {
    for (let i = 0; i < batches.length; i++) {
      const img = batches[i].image;
      if (!img) continue;
      const next = (this.textureRefs.get(img) || 0) - 1;
      if (next > 0) {
        this.textureRefs.set(img, next);
      } else {
        this.textureRefs.delete(img);
        const texEntry = this.textures.get(img);
        if (texEntry) {
          safeDestroy(texEntry.texture);
          this.textures.delete(img);
        }
      }
    }
  }

  buildCacheEntry(triangles, meta = {}) {
    const packed = packMeshBatchesInternal(triangles, null);
    try {
      for (const batch of packed) {
        if (meta.vertices) {
          repackBatchVerticesDetailed(batch, meta.vertices, meta.normals || null, triangles.length);
        }
        this.uploadBatchBuffer(batch, false);
      }
    } catch (error) {
      for (const batch of packed) {
        safeDestroy(batch.vertexBuffer);
        batch.vertexBuffer = null;
        batch.capacityBytes = 0;
      }
      throw error;
    }
    this.retainBatchImages(packed);
    return {
      batches: packed,
      triangleCount: triangles.length,
      baseTriangles: triangles,
      lastTriangles: triangles,
      lastVertices: meta.vertices ?? null,
      lastNormals: meta.normals ?? null,
      version: meta.version,
      entityScoped: !!meta.entityScoped,
    };
  }

  rebuildCacheEntry(prevEntry, cacheKey, triangles, meta = {}) {
    const prevBatches = prevEntry.batches;
    const reuseByImage = new Map();
    for (let i = 0; i < prevBatches.length; i++) {
      reuseByImage.set(prevBatches[i].image, prevBatches[i]);
    }
    const packed = packMeshBatchesInternal(triangles, reuseByImage);
    try {
      for (const batch of packed) {
        if (meta.vertices) {
          repackBatchVerticesDetailed(batch, meta.vertices, meta.normals || null, triangles.length);
        }
        this.uploadBatchBuffer(batch, true);
      }
    } catch (error) {
      for (const batch of packed) {
        safeDestroy(batch.vertexBuffer);
        batch.vertexBuffer = null;
        batch.capacityBytes = 0;
      }
      for (const leftover of reuseByImage.values()) {
        safeDestroy(leftover.vertexBuffer);
        leftover.vertexBuffer = null;
        leftover.capacityBytes = 0;
      }
      if (this.cache.get(cacheKey) === prevEntry) {
        this.cache.delete(cacheKey);
      }
      this.releaseBatchImages(prevBatches);
      throw error;
    }
    for (const leftover of reuseByImage.values()) {
      safeDestroy(leftover.vertexBuffer);
      leftover.vertexBuffer = null;
      leftover.capacityBytes = 0;
      leftover.bindGroup = null;
    }
    this.retainBatchImages(packed);
    this.releaseBatchImages(prevBatches);
    return {
      batches: packed,
      triangleCount: triangles.length,
      baseTriangles: triangles,
      lastTriangles: triangles,
      lastVertices: meta.vertices ?? null,
      lastNormals: meta.normals ?? null,
      version: meta.version,
      entityScoped: meta.entityScoped !== undefined ? !!meta.entityScoped : prevEntry.entityScoped,
    };
  }

  destroyEntry(entry) {
    if (!entry) return;
    for (const batch of entry.batches) {
      safeDestroy(batch.vertexBuffer);
      batch.vertexBuffer = null;
      batch.capacityBytes = 0;
      batch.bindGroup = null;
    }
    this.releaseBatchImages(entry.batches);
  }

  releaseEntityCacheKey(entityName) {
    const key = this.entityCacheKeys.get(entityName);
    if (key === undefined) return false;
    this.entityCacheKeys.delete(entityName);
    for (const otherKey of this.entityCacheKeys.values()) {
      if (otherKey === key) return false;
    }
    const entry = this.cache.get(key);
    if (entry && entry.entityScoped) {
      this.cache.delete(key);
      this.destroyEntry(entry);
      return true;
    }
    return false;
  }

  pruneStaleEntityCaches(player) {
    if (this.entityCacheKeys.size === 0) return;
    for (const entityName of this.entityCacheKeys.keys()) {
      if (!player.entities.has(entityName)) {
        this.releaseEntityCacheKey(entityName);
      }
    }
  }

  batches(triangles, key = triangles) {
    if (this.disposed || this.lost) {
      throw new Error(this.lostReason || "WebGPU device is unavailable");
    }
    const existing = this.cache.get(key);
    if (existing) return existing.batches;
    const entry = this.buildCacheEntry(triangles);
    this.cache.set(key, entry);
    return entry.batches;
  }

  updateMeshVertices(key, source, normals = null) {
    if (this.disposed || this.lost) return false;
    const entry = this.cache.get(key);
    if (!entry) return false;
    const isTriArray = Array.isArray(source) && (source.length === 0 || typeof source[0] === "object");
    let inPlaceOk = !(isTriArray && source.length !== entry.triangleCount);
    if (inPlaceOk) {
      for (const batch of entry.batches) {
        const status = repackBatchVerticesDetailed(batch, source, normals, entry.triangleCount);
        if (status === 0) {
          inPlaceOk = false;
          break;
        }
        batch._dirty = status === 2 || !batch.vertexBuffer;
      }
    }
    if (inPlaceOk) {
      for (const batch of entry.batches) {
        if (batch._dirty) {
          this.uploadBatchBuffer(batch, true);
          batch._dirty = false;
        }
      }
      if (isTriArray) entry.lastTriangles = source;
      return true;
    }
    if (isTriArray) {
      const rebuilt = this.rebuildCacheEntry(entry, key, source, {
        entityScoped: entry.entityScoped,
      });
      this.cache.set(key, rebuilt);
      return true;
    }
    return false;
  }

  invalidateMesh(key) {
    let removed = false;
    const entry = this.cache.get(key);
    if (entry) {
      this.cache.delete(key);
      this.destroyEntry(entry);
      for (const [entityName, mappedKey] of this.entityCacheKeys) {
        if (mappedKey === key) this.entityCacheKeys.delete(entityName);
      }
      removed = true;
    }
    if (this.entityCacheKeys.has(key)) {
      if (this.releaseEntityCacheKey(key)) removed = true;
    }
    return removed;
  }

  resolveBatches(player, entity) {
    const input = fillEntityMeshInput(player, entity, this._meshInput);
    if (!input) {
      if (this.entityCacheKeys.size > 0 && this.entityCacheKeys.has(entity.name)) {
        this.releaseEntityCacheKey(entity.name);
      }
      return null;
    }

    const cacheKey = input.cacheKey;
    const entityScoped = input.entityScoped;
    if (entityScoped) {
      const prevKey = this.entityCacheKeys.get(entity.name);
      if (prevKey !== undefined && prevKey !== cacheKey) {
        this.releaseEntityCacheKey(entity.name);
      }
      this.entityCacheKeys.set(entity.name, cacheKey);
    } else if (this.entityCacheKeys.size > 0 && this.entityCacheKeys.has(entity.name)) {
      this.releaseEntityCacheKey(entity.name);
    }

    let entry = this.cache.get(cacheKey);
    try {
      if (!entry) {
        entry = this.buildCacheEntry(input.triangles, {
          vertices: input.vertices,
          normals: input.normals,
          version: input.version,
          entityScoped,
        });
        this.cache.set(cacheKey, entry);
        clearMeshInputDirty(input);
        return entry.batches;
      }

      if (!entityScoped && entry.entityScoped) {
        entry.entityScoped = false;
      }

      const baseChanged = entry.baseTriangles !== input.triangles && input.vertices !== null;
      const trianglesChanged = entry.lastTriangles !== input.triangles && input.vertices === null;
      const verticesChanged =
        input.vertices !== null &&
        (entry.lastVertices !== input.vertices || entry.lastNormals !== input.normals);
      const versionChanged = input.version !== undefined && input.version !== entry.version;
      const needsUpdate =
        baseChanged ||
        trianglesChanged ||
        verticesChanged ||
        versionChanged ||
        input.dirty ||
        input.dynamic;

      if (needsUpdate) {
        if (baseChanged) {
          entry = this.rebuildCacheEntry(entry, cacheKey, input.triangles, {
            vertices: input.vertices,
            normals: input.normals,
            version: input.version,
            entityScoped: entry.entityScoped,
          });
          this.cache.set(cacheKey, entry);
        } else {
          const source = input.vertices || input.triangles;
          const isTriArray =
            Array.isArray(source) && (source.length === 0 || typeof source[0] === "object");
          let inPlaceOk = !(isTriArray && source.length !== entry.triangleCount);
          if (inPlaceOk) {
            for (const batch of entry.batches) {
              const status = repackBatchVerticesDetailed(
                batch,
                source,
                input.normals,
                entry.triangleCount,
              );
              if (status === 0) {
                inPlaceOk = false;
                break;
              }
              batch._dirty = status === 2 || !batch.vertexBuffer;
            }
          }
          if (inPlaceOk) {
            for (const batch of entry.batches) {
              if (batch._dirty) {
                this.uploadBatchBuffer(batch, true);
                batch._dirty = false;
              }
            }
            entry.lastTriangles = input.triangles;
            entry.lastVertices = input.vertices;
            entry.lastNormals = input.normals;
            entry.version = input.version;
          } else {
            entry = this.rebuildCacheEntry(entry, cacheKey, input.triangles, {
              vertices: input.vertices,
              normals: input.normals,
              version: input.version,
              entityScoped: entry.entityScoped,
            });
            this.cache.set(cacheKey, entry);
          }
        }
        clearMeshInputDirty(input);
      }

      return entry.batches;
    } finally {
      this._meshInput.triangles = null;
      this._meshInput.vertices = null;
      this._meshInput.normals = null;
      this._meshInput.dirtyTarget0 = null;
      this._meshInput.dirtyTarget1 = null;
    }
  }

  getTextureBindGroup(image) {
    if (!image) return this.whiteBindGroup;
    const cached = this.textures.get(image);
    if (cached) return cached.bindGroup;

    const width = image.naturalWidth || image.videoWidth || image.width || 0;
    const height = image.naturalHeight || image.videoHeight || image.height || 0;
    if (width <= 0 || height <= 0) return this.whiteBindGroup;

    const texture = this.device.createTexture({
      size: [width, height, 1],
      format: "rgba8unorm",
      usage:
        textureUsage("TEXTURE_BINDING") |
        textureUsage("COPY_DST") |
        textureUsage("RENDER_ATTACHMENT"),
    });

    try {
      if (ArrayBuffer.isView(image.data) && image.data.byteLength >= width * height * 4) {
        this.device.queue.writeTexture(
          { texture },
          image.data,
          { bytesPerRow: width * 4, rowsPerImage: height },
          { width, height, depthOrArrayLayers: 1 },
        );
      } else if (typeof this.device.queue.copyExternalImageToTexture === "function") {
        try {
          this.device.queue.copyExternalImageToTexture(
            { source: image, flipY: false },
            { texture },
            { width, height, depthOrArrayLayers: 1 },
          );
        } catch (copyError) {
          if (typeof document !== "undefined") {
            const temp = document.createElement("canvas");
            temp.width = width;
            temp.height = height;
            try {
              const ctx = temp.getContext("2d");
              if (!ctx) throw copyError;
              ctx.drawImage(image, 0, 0, width, height);
              const pixels = ctx.getImageData(0, 0, width, height);
              this.device.queue.writeTexture(
                { texture },
                pixels.data,
                { bytesPerRow: width * 4, rowsPerImage: height },
                { width, height, depthOrArrayLayers: 1 },
              );
            } finally {
              temp.width = 0;
              temp.height = 0;
            }
          } else {
            throw copyError;
          }
        }
      } else {
        safeDestroy(texture);
        return this.whiteBindGroup;
      }

      const sampler =
        isPowerOfTwo(width) && isPowerOfTwo(height) ? this.repeatSampler : this.clampSampler;
      const bindGroup = this.device.createBindGroup({
        layout: this.textureBindGroupLayout,
        entries: [
          { binding: 0, resource: sampler },
          { binding: 1, resource: texture.createView() },
        ],
      });
      this.textures.set(image, { texture, bindGroup });
      return bindGroup;
    } catch (error) {
      safeDestroy(texture);
      throw error;
    }
  }

  resolveBatchBindGroup(batch) {
    if (!batch.image) {
      batch.bindGroup = this.whiteBindGroup;
      return this.whiteBindGroup;
    }
    const group = this.getTextureBindGroup(batch.image);
    if (this.textures.has(batch.image)) {
      batch.bindGroup = group;
    }
    return group;
  }

  recordPass(pass, batchesList, slots) {
    const count = batchesList.length;
    if (count === 0) return;
    pass.setPipeline(this.pipeline);
    pass.setBindGroup(0, this.sceneBindGroup);
    let activeTexGroup = null;
    let activeVertexBuffer = null;
    const dynOffset = this._dynamicOffset;
    const stride = this.drawStride;
    for (let i = 0; i < count; i++) {
      dynOffset[0] = slots[i] * stride;
      pass.setBindGroup(1, this.drawBindGroup, dynOffset);
      const batches = batchesList[i];
      for (let b = 0; b < batches.length; b++) {
        const batch = batches[b];
        if (batch.count <= 0) continue;
        const texGroup = batch.bindGroup || this.resolveBatchBindGroup(batch);
        if (texGroup !== activeTexGroup) {
          pass.setBindGroup(2, texGroup);
          activeTexGroup = texGroup;
        }
        if (batch.vertexBuffer !== activeVertexBuffer) {
          pass.setVertexBuffer(0, batch.vertexBuffer);
          activeVertexBuffer = batch.vertexBuffer;
        }
        pass.draw(batch.count);
      }
    }
  }

  draw(player, width, height) {
    if (this.disposed || this.lost) {
      throw new Error(this.lostReason || "WebGPU device is unavailable");
    }
    const w = this.clampDimension(width);
    const h = this.clampDimension(height);
    if (w === 0 || h === 0) {
      this.releaseAttachmentTextures();
      this.pruneStaleEntityCaches(player);
      return this.canvas;
    }

    if (this.canvas.width !== w) this.canvas.width = w;
    if (this.canvas.height !== h) this.canvas.height = h;

    const swapchainTexture = this.context.getCurrentTexture();
    const targetW = this.clampDimension(swapchainTexture?.width || w);
    const targetH = this.clampDimension(swapchainTexture?.height || h);
    if (targetW === 0 || targetH === 0) {
      this.releaseAttachmentTextures();
      this.pruneStaleEntityCaches(player);
      return this.canvas;
    }

    this.ensureAttachmentTextures(targetW, targetH);

    const camera = player.renderCamera ?? player.camera;
    const cameraFrame = fillCameraFrame(this._cameraFrame, camera);
    writeSceneUniforms(this.sceneUniformData, player, targetW, targetH, cameraFrame, camera);
    let sceneDirty = !this._sceneUniformUploaded;
    const sceneCur = this.sceneUniformData;
    const scenePrev = this._sceneUniformPrev;
    if (!sceneDirty) {
      for (let i = 0; i < SCENE_UNIFORM_FLOATS; i++) {
        if (sceneCur[i] !== scenePrev[i]) {
          sceneDirty = true;
          break;
        }
      }
    }
    if (sceneDirty) {
      this.device.queue.writeBuffer(this.sceneUniformBuffer, 0, sceneCur);
      scenePrev.set(sceneCur);
      this._sceneUniformUploaded = true;
    }

    const worldEntities = this._worldEntities;
    const worldBatches = this._worldBatches;
    const worldSlots = this._worldSlots;
    const camEntities = this._camEntities;
    const camBatches = this._camBatches;
    const camSlots = this._camSlots;
    worldEntities.length = 0;
    worldBatches.length = 0;
    worldSlots.length = 0;
    camEntities.length = 0;
    camBatches.length = 0;
    camSlots.length = 0;

    try {
      for (const entity of player.entities.values()) {
        const r = entity.render;
        if (!r) {
          if (this.entityCacheKeys.size > 0 && this.entityCacheKeys.has(entity.name)) {
            this.releaseEntityCacheKey(entity.name);
          }
          continue;
        }
        if (r.hidden || (r.color?.[3] ?? 1) === 0) continue;
        const batches = this.resolveBatches(player, entity);
        if (!batches || batches.length === 0) continue;
        if (r.camera_space) {
          camEntities.push(entity);
          camBatches.push(batches);
        } else {
          worldEntities.push(entity);
          worldBatches.push(batches);
        }
      }

      this.pruneStaleEntityCaches(player);

      const worldCount = worldEntities.length;
      const camCount = camEntities.length;
      const totalEntities = worldCount + camCount;
      if (totalEntities > 0) {
        this.ensureDrawUniformCapacity(totalEntities);
        const drawData = this.drawUniformData;
        const scratch = this._drawScratch;
        const strideFloats = this.drawStrideFloats;
        const uploadedSlots = this._drawUniformUploadedSlots;
        let minDirtySlot = totalEntities;
        let maxDirtySlot = -1;
        let slot = 0;

        for (let i = 0; i < worldCount; i++) {
          worldSlots.push(slot);
          writeDrawUniforms(scratch, 0, worldEntities[i], player, cameraFrame, false);
          const base = slot * strideFloats;
          let dirty = slot >= uploadedSlots;
          if (!dirty) {
            for (let f = 0; f < DRAW_UNIFORM_FLOATS; f++) {
              if (drawData[base + f] !== scratch[f]) {
                dirty = true;
                break;
              }
            }
          }
          if (dirty) {
            drawData.set(scratch, base);
            if (slot < minDirtySlot) minDirtySlot = slot;
            if (slot > maxDirtySlot) maxDirtySlot = slot;
          }
          slot++;
        }

        for (let i = 0; i < camCount; i++) {
          camSlots.push(slot);
          writeDrawUniforms(scratch, 0, camEntities[i], player, cameraFrame, true);
          const base = slot * strideFloats;
          let dirty = slot >= uploadedSlots;
          if (!dirty) {
            for (let f = 0; f < DRAW_UNIFORM_FLOATS; f++) {
              if (drawData[base + f] !== scratch[f]) {
                dirty = true;
                break;
              }
            }
          }
          if (dirty) {
            drawData.set(scratch, base);
            if (slot < minDirtySlot) minDirtySlot = slot;
            if (slot > maxDirtySlot) maxDirtySlot = slot;
          }
          slot++;
        }

        if (minDirtySlot <= maxDirtySlot) {
          const byteOffset = minDirtySlot * this.drawStride;
          const floatOffset = minDirtySlot * strideFloats;
          const floatCount =
            (maxDirtySlot - minDirtySlot) * strideFloats + DRAW_UNIFORM_FLOATS;
          this.device.queue.writeBuffer(
            this.drawUniformBuffer,
            byteOffset,
            drawData,
            floatOffset,
            floatCount,
          );
          if (maxDirtySlot + 1 > this._drawUniformUploadedSlots) {
            this._drawUniformUploadedSlots = maxDirtySlot + 1;
          }
        }
      }

      const swapchainView = swapchainTexture.createView();
      const encoder = this.device.createCommandEncoder();
      const hasWorldPass = worldCount > 0 || camCount === 0;
      const hasCamPass = camCount > 0;
      const twoPasses = hasWorldPass && hasCamPass;

      if (hasWorldPass) {
        const worldColorAttachment =
          this.sampleCount > 1
            ? {
                view: this.msaaView,
                ...(twoPasses ? {} : { resolveTarget: swapchainView }),
                clearValue: { r: 0, g: 0, b: 0, a: 0 },
                loadOp: "clear",
                storeOp: twoPasses ? "store" : "discard",
              }
            : {
                view: swapchainView,
                clearValue: { r: 0, g: 0, b: 0, a: 0 },
                loadOp: "clear",
                storeOp: "store",
              };

        const worldPass = encoder.beginRenderPass({
          colorAttachments: [worldColorAttachment],
          depthStencilAttachment: {
            view: this.depthView,
            depthClearValue: 1.0,
            depthLoadOp: "clear",
            depthStoreOp: "discard",
          },
        });
        this.recordPass(worldPass, worldBatches, worldSlots);
        worldPass.end();
      }

      if (hasCamPass) {
        const camColorAttachment =
          this.sampleCount > 1
            ? {
                view: this.msaaView,
                resolveTarget: swapchainView,
                ...(twoPasses ? {} : { clearValue: { r: 0, g: 0, b: 0, a: 0 } }),
                loadOp: twoPasses ? "load" : "clear",
                storeOp: "discard",
              }
            : {
                view: swapchainView,
                ...(twoPasses ? {} : { clearValue: { r: 0, g: 0, b: 0, a: 0 } }),
                loadOp: twoPasses ? "load" : "clear",
                storeOp: "store",
              };
        const camPass = encoder.beginRenderPass({
          colorAttachments: [camColorAttachment],
          depthStencilAttachment: {
            view: this.depthView,
            depthClearValue: 1.0,
            depthLoadOp: "clear",
            depthStoreOp: "discard",
          },
        });
        this.recordPass(camPass, camBatches, camSlots);
        camPass.end();
      }

      this.device.queue.submit([encoder.finish()]);
      return this.canvas;
    } finally {
      worldEntities.length = 0;
      worldBatches.length = 0;
      worldSlots.length = 0;
      camEntities.length = 0;
      camBatches.length = 0;
      camSlots.length = 0;
    }
  }

  releaseResources({ destroyDevice = false } = {}) {
    for (const entry of this.cache.values()) {
      for (const batch of entry.batches) {
        safeDestroy(batch.vertexBuffer);
        batch.vertexBuffer = null;
        batch.capacityBytes = 0;
        batch.bindGroup = null;
      }
    }
    this.cache.clear();
    this.entityCacheKeys.clear();
    this.textureRefs.clear();
    for (const entry of this.textures.values()) {
      safeDestroy(entry.texture);
    }
    this.textures.clear();
    this.releaseAttachmentTextures();
    safeDestroy(this.sceneUniformBuffer);
    safeDestroy(this.drawUniformBuffer);
    safeDestroy(this.whiteTexture);
    this.sceneUniformBuffer = null;
    this.drawUniformBuffer = null;
    this.whiteTexture = null;
    this.sceneBindGroup = null;
    this.drawBindGroup = null;
    this.whiteBindGroup = null;
    this.drawBindGroupLayout = null;
    this.textureBindGroupLayout = null;
    this.repeatSampler = null;
    this.clampSampler = null;
    this.pipeline = null;
    this.drawUniformData = null;
    this.sceneUniformData = null;
    this._sceneUniformPrev = null;
    this._drawScratch = null;
    this._sceneUniformUploaded = false;
    this._drawUniformUploadedSlots = 0;
    this.onUncapturedError = null;
    if (this._uncapturedErrorListener && typeof this.device?.removeEventListener === "function") {
      try {
        this.device.removeEventListener("uncapturederror", this._uncapturedErrorListener);
      } catch {
        // Ignore listener removal errors from lost devices.
      }
      this._uncapturedErrorListener = null;
    }
    if (this._contextConfigured) {
      this._contextConfigured = false;
      try {
        this.context?.unconfigure?.();
      } catch {
        // Ignore unconfigure errors from detached or lost contexts.
      }
    }
    if (destroyDevice && !this._deviceDestroyed) {
      this._deviceDestroyed = true;
      safeDestroy(this.device);
    }
  }

  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    this.onDeviceLost = null;
    this.releaseResources({ destroyDevice: true });
  }

  destroy() {
    this.dispose();
  }
}

async function runWithErrorScope(device, fn) {
  const hasScopes =
    typeof device.pushErrorScope === "function" && typeof device.popErrorScope === "function";
  if (hasScopes) {
    device.pushErrorScope("out-of-memory");
    device.pushErrorScope("validation");
  }
  let result;
  let caught = null;
  try {
    result = await fn();
  } catch (error) {
    caught = error;
  }
  let validationError = null;
  let oomError = null;
  if (hasScopes) {
    try {
      validationError = await device.popErrorScope();
    } catch {
      // Ignore scope pop errors if the device already failed.
    }
    try {
      oomError = await device.popErrorScope();
    } catch {
      // Ignore scope pop errors if the device already failed.
    }
  }
  if (caught) throw caught;
  const gpuError = validationError || oomError;
  if (gpuError) {
    throw new Error(gpuError.message || "WebGPU validation error");
  }
  return result;
}

function makePipelineDescriptor(pipelineLayout, shaderModule, format, sampleCount) {
  return {
    layout: pipelineLayout,
    vertex: {
      module: shaderModule,
      entryPoint: "vs_main",
      buffers: [
        {
          arrayStride: VERTEX_STRIDE,
          stepMode: "vertex",
          attributes: [
            { shaderLocation: 0, offset: 0, format: "float32x3" },
            { shaderLocation: 1, offset: 12, format: "float32x3" },
            { shaderLocation: 2, offset: 24, format: "float32x4" },
            { shaderLocation: 3, offset: 40, format: "float32x2" },
          ],
        },
      ],
    },
    fragment: {
      module: shaderModule,
      entryPoint: "fs_main",
      targets: [
        {
          format,
          blend: {
            color: {
              srcFactor: "src-alpha",
              dstFactor: "one-minus-src-alpha",
              operation: "add",
            },
            alpha: {
              srcFactor: "one",
              dstFactor: "one-minus-src-alpha",
              operation: "add",
            },
          },
        },
      ],
    },
    primitive: {
      topology: "triangle-list",
      cullMode: "none",
    },
    depthStencil: {
      format: "depth24plus",
      depthWriteEnabled: true,
      depthCompare: "less",
    },
    multisample: {
      count: sampleCount,
    },
  };
}

export async function createWebGPUMeshRenderer(options = {}) {
  const gpu = options.gpu ?? globalThis.navigator?.gpu;
  if (!gpu || typeof gpu.requestAdapter !== "function") {
    throw new Error("WebGPU unavailable");
  }

  let adapter = await gpu.requestAdapter({
    powerPreference: options.powerPreference || "high-performance",
  });
  if (!adapter) {
    adapter = await gpu.requestAdapter();
  }
  if (!adapter || typeof adapter.requestDevice !== "function") {
    throw new Error("WebGPU adapter unavailable");
  }

  const device = await adapter.requestDevice();
  if (!device) {
    throw new Error("WebGPU device unavailable");
  }

  let context = null;
  let contextConfigured = false;
  let sceneUniformBuffer = null;
  let drawUniformBuffer = null;
  let whiteTexture = null;
  let deviceLost = false;
  let deviceLostReason = null;

  if (device.lost && typeof device.lost.then === "function") {
    device.lost.then(
      (info) => {
        deviceLost = true;
        deviceLostReason = info?.message || info?.reason || "WebGPU device lost";
      },
      (err) => {
        deviceLost = true;
        deviceLostReason = err?.message || "WebGPU device lost";
      },
    );
  }

  const assertDeviceAlive = () => {
    if (deviceLost) {
      throw new Error(deviceLostReason || "WebGPU device lost");
    }
  };

  try {
    const canvas =
      options.canvas ||
      (typeof options.createCanvas === "function"
        ? options.createCanvas()
        : typeof document !== "undefined"
          ? document.createElement("canvas")
          : null);
    if (!canvas || typeof canvas.getContext !== "function") {
      throw new Error("WebGPU canvas unavailable");
    }

    context = canvas.getContext("webgpu");
    if (!context || typeof context.configure !== "function") {
      throw new Error("WebGPU context unavailable");
    }

    const format =
      typeof gpu.getPreferredCanvasFormat === "function"
        ? gpu.getPreferredCanvasFormat()
        : "bgra8unorm";

    context.configure({
      device,
      format,
      alphaMode: "premultiplied",
      usage: textureUsage("RENDER_ATTACHMENT"),
    });
    contextConfigured = true;

    const minAlign = device.limits?.minUniformBufferOffsetAlignment || 256;
    const drawStride = alignUp(DRAW_UNIFORM_BYTES, minAlign);

    const layouts = await runWithErrorScope(device, async () => {
      const shaderModule = device.createShaderModule({
        code: WEBGPU_SHADER_SOURCE,
      });
      if (typeof shaderModule.getCompilationInfo === "function") {
        const info = await shaderModule.getCompilationInfo();
        const errors = (info?.messages || []).filter((m) => m.type === "error");
        if (errors.length > 0) {
          throw new Error(errors.map((m) => m.message).join("; ") || "WGSL compilation failed");
        }
      }
      assertDeviceAlive();

      const sceneBindGroupLayout = device.createBindGroupLayout({
        entries: [
          {
            binding: 0,
            visibility: shaderStage("VERTEX") | shaderStage("FRAGMENT"),
            buffer: {
              type: "uniform",
              minBindingSize: SCENE_UNIFORM_BYTES,
            },
          },
        ],
      });

      const drawBindGroupLayout = device.createBindGroupLayout({
        entries: [
          {
            binding: 0,
            visibility: shaderStage("VERTEX") | shaderStage("FRAGMENT"),
            buffer: {
              type: "uniform",
              hasDynamicOffset: true,
              minBindingSize: DRAW_UNIFORM_BYTES,
            },
          },
        ],
      });

      const textureBindGroupLayout = device.createBindGroupLayout({
        entries: [
          {
            binding: 0,
            visibility: shaderStage("FRAGMENT"),
            sampler: { type: "filtering" },
          },
          {
            binding: 1,
            visibility: shaderStage("FRAGMENT"),
            texture: { sampleType: "float", viewDimension: "2d" },
          },
        ],
      });

      const pipelineLayout = device.createPipelineLayout({
        bindGroupLayouts: [sceneBindGroupLayout, drawBindGroupLayout, textureBindGroupLayout],
      });

      return {
        shaderModule,
        pipelineLayout,
        sceneBindGroupLayout,
        drawBindGroupLayout,
        textureBindGroupLayout,
      };
    });

    const requestedSamples = options.sampleCount === 1 ? 1 : 4;
    const sampleCandidates = requestedSamples > 1 ? [requestedSamples, 1] : [1];
    let pipeline = null;
    let sampleCount = 1;
    let lastPipelineError = null;
    for (const candidate of sampleCandidates) {
      assertDeviceAlive();
      try {
        pipeline = await runWithErrorScope(device, async () => {
          const desc = makePipelineDescriptor(
            layouts.pipelineLayout,
            layouts.shaderModule,
            format,
            candidate,
          );
          if (typeof device.createRenderPipelineAsync === "function") {
            return await device.createRenderPipelineAsync(desc);
          }
          return device.createRenderPipeline(desc);
        });
        sampleCount = candidate;
        break;
      } catch (error) {
        lastPipelineError = error;
      }
    }
    assertDeviceAlive();
    if (!pipeline) {
      throw lastPipelineError || new Error("WebGPU render pipeline creation failed");
    }

    const staticResources = await runWithErrorScope(device, () => {
      sceneUniformBuffer = device.createBuffer({
        size: SCENE_UNIFORM_BYTES,
        usage: bufferUsage("UNIFORM") | bufferUsage("COPY_DST"),
      });

      const sceneBindGroup = device.createBindGroup({
        layout: layouts.sceneBindGroupLayout,
        entries: [
          {
            binding: 0,
            resource: {
              buffer: sceneUniformBuffer,
              offset: 0,
              size: SCENE_UNIFORM_BYTES,
            },
          },
        ],
      });

      drawUniformBuffer = device.createBuffer({
        size: INITIAL_DRAW_CAPACITY * drawStride,
        usage: bufferUsage("UNIFORM") | bufferUsage("COPY_DST"),
      });

      const drawBindGroup = device.createBindGroup({
        layout: layouts.drawBindGroupLayout,
        entries: [
          {
            binding: 0,
            resource: {
              buffer: drawUniformBuffer,
              offset: 0,
              size: DRAW_UNIFORM_BYTES,
            },
          },
        ],
      });

      const repeatSampler = device.createSampler({
        magFilter: "linear",
        minFilter: "linear",
        addressModeU: "repeat",
        addressModeV: "repeat",
      });

      const clampSampler = device.createSampler({
        magFilter: "linear",
        minFilter: "linear",
        addressModeU: "clamp-to-edge",
        addressModeV: "clamp-to-edge",
      });

      whiteTexture = device.createTexture({
        size: [1, 1, 1],
        format: "rgba8unorm",
        usage: textureUsage("TEXTURE_BINDING") | textureUsage("COPY_DST"),
      });
      device.queue.writeTexture(
        { texture: whiteTexture },
        new Uint8Array([255, 255, 255, 255]),
        { bytesPerRow: 4, rowsPerImage: 1 },
        { width: 1, height: 1, depthOrArrayLayers: 1 },
      );

      const whiteBindGroup = device.createBindGroup({
        layout: layouts.textureBindGroupLayout,
        entries: [
          { binding: 0, resource: clampSampler },
          { binding: 1, resource: whiteTexture.createView() },
        ],
      });

      return {
        sceneBindGroup,
        drawBindGroup,
        repeatSampler,
        clampSampler,
        whiteBindGroup,
      };
    });

    assertDeviceAlive();

    return new WebGPUMeshRenderer({
      canvas,
      context,
      contextConfigured,
      adapter,
      device,
      format,
      sampleCount,
      pipeline,
      sceneBindGroup: staticResources.sceneBindGroup,
      sceneUniformBuffer,
      drawUniformBuffer,
      drawBindGroup: staticResources.drawBindGroup,
      drawCapacity: INITIAL_DRAW_CAPACITY,
      drawBindGroupLayout: layouts.drawBindGroupLayout,
      textureBindGroupLayout: layouts.textureBindGroupLayout,
      repeatSampler: staticResources.repeatSampler,
      clampSampler: staticResources.clampSampler,
      whiteTexture,
      whiteBindGroup: staticResources.whiteBindGroup,
      drawStride,
      onDeviceLost: options.onDeviceLost,
      onUncapturedError: options.onUncapturedError,
    });
  } catch (error) {
    safeDestroy(whiteTexture);
    safeDestroy(drawUniformBuffer);
    safeDestroy(sceneUniformBuffer);
    if (contextConfigured) {
      try {
        context?.unconfigure?.();
      } catch {
        // Ignore unconfigure errors during failed initialization cleanup.
      }
    }
    safeDestroy(device);
    throw error;
  }
}

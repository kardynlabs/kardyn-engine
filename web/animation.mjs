// glTF animation, pose mixing and CPU skinning shared by browser renderers.
const I = () => [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
const add = (a, b) => a.map((v, i) => v + b[i]);
const sub = (a, b) => a.map((v, i) => v - b[i]);
const mul = (a, k) => a.map((v) => v * k);
const dot = (a, b) => a.reduce((s, v, i) => s + v * b[i], 0);
const cross = (a, b) => [
  a[1] * b[2] - a[2] * b[1],
  a[2] * b[0] - a[0] * b[2],
  a[0] * b[1] - a[1] * b[0],
];
const norm = (a) => mul(a, 1 / (Math.hypot(...a) || 1));
const clamp = (v, a = 0, b = 1) => Math.max(a, Math.min(b, v));
const lerp = (a, b, t) => a.map((v, i) => v + (b[i] - v) * t);
const finiteVector = (v, n = 3) => Array.isArray(v) && v.length === n && v.every(Number.isFinite);
const copy = (v) => structuredClone(v);
const vector = (v) => (Array.isArray(v) ? v : [v.x, v.y, v.z]);
function mm(a, b) {
  return Array.from({ length: 16 }, (_, i) => {
    const r = i % 4,
      c = i - r;
    return a[r] * b[c] + a[r + 4] * b[c + 1] + a[r + 8] * b[c + 2] + a[r + 12] * b[c + 3];
  });
}
const point = (m, p, w = 1) =>
  [0, 1, 2].map((i) => m[i] * p[0] + m[i + 4] * p[1] + m[i + 8] * p[2] + m[i + 12] * w);
function inverse(m) {
  const a = m[0],
    b = m[4],
    c = m[8],
    d = m[1],
    e = m[5],
    f = m[9],
    g = m[2],
    h = m[6],
    i = m[10];
  const det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
  if (Math.abs(det) < 1e-15) return I();
  const k = 1 / det;
  const out = [
    (e * i - f * h) * k,
    (f * g - d * i) * k,
    (d * h - e * g) * k,
    0,
    (c * h - b * i) * k,
    (a * i - c * g) * k,
    (b * g - a * h) * k,
    0,
    (b * f - c * e) * k,
    (c * d - a * f) * k,
    (a * e - b * d) * k,
    0,
    0,
    0,
    0,
    1,
  ];
  out.splice(12, 3, ...mul(point(out, m.slice(12, 15), 0), -1));
  return out;
}
function normal(m, n) {
  const inv = inverse(m);
  return [0, 1, 2].map((i) => dot(inv.slice(i * 4, i * 4 + 3), n));
}
function qm(a, b) {
  const [x, y, z, w] = a,
    [u, v, s, t] = b;
  return [
    w * u + x * t + y * s - z * v,
    w * v - x * s + y * t + z * u,
    w * s + x * v - y * u + z * t,
    w * t - x * u - y * v - z * s,
  ];
}
function slerp(a, b, t) {
  let d = dot(a, b);
  if (d < 0) {
    b = mul(b, -1);
    d = -d;
  }
  if (d > 0.9995) return norm(lerp(a, b, t));
  const angle = Math.acos(clamp(d, -1, 1)),
    s = Math.sin(angle);
  return add(mul(a, Math.sin((1 - t) * angle) / s), mul(b, Math.sin(t * angle) / s));
}
function arc(a, b) {
  a = norm(a);
  b = norm(b);
  if (dot(a, b) < -0.999999)
    return [...norm(cross(a, Math.abs(a[0]) < 0.9 ? [1, 0, 0] : [0, 1, 0])), 0];
  return norm([...cross(a, b), 1 + dot(a, b)]);
}
function trs(t, q, s) {
  const [x, y, z, w] = q,
    xx = x * x,
    yy = y * y,
    zz = z * z;
  return [
    (1 - 2 * (yy + zz)) * s[0],
    2 * (x * y + z * w) * s[0],
    2 * (x * z - y * w) * s[0],
    0,
    2 * (x * y - z * w) * s[1],
    (1 - 2 * (xx + zz)) * s[1],
    2 * (y * z + x * w) * s[1],
    0,
    2 * (x * z + y * w) * s[2],
    2 * (y * z - x * w) * s[2],
    (1 - 2 * (xx + yy)) * s[2],
    0,
    ...t,
    1,
  ];
}
function decompose(m) {
  const t = m.slice(12, 15),
    s = [0, 4, 8].map((i) => Math.hypot(...m.slice(i, i + 3)));
  if (dot(cross(m.slice(0, 3), m.slice(4, 7)), m.slice(8, 11)) < 0) s[0] *= -1;
  const r = m.map((v, i) => (i % 4 < 3 && i < 12 ? v / (s[Math.floor(i / 4)] || 1) : v));
  let q;
  const tr = r[0] + r[5] + r[10];
  if (tr > 0) {
    const k = Math.sqrt(tr + 1) * 2;
    q = [(r[6] - r[9]) / k, (r[8] - r[2]) / k, (r[1] - r[4]) / k, k / 4];
  } else {
    const j = r[0] > r[5] && r[0] > r[10] ? 0 : r[5] > r[10] ? 1 : 2;
    const a = (j + 1) % 3,
      b = (j + 2) % 3,
      k = Math.sqrt(1 + r[j * 5] - r[a * 5] - r[b * 5]) * 2;
    q = [0, 0, 0, 0];
    q[j] = k / 4;
    q[a] = (r[j * 4 + a] + r[a * 4 + j]) / k;
    q[b] = (r[j * 4 + b] + r[b * 4 + j]) / k;
    q[3] = (r[a * 4 + b] - r[b * 4 + a]) / k;
  }
  return { translation: t, rotation: norm(q), scale: s };
}
function bytes(value) {
  if (value instanceof ArrayBuffer) return value;
  if (ArrayBuffer.isView(value))
    return value.buffer.slice(value.byteOffset, value.byteOffset + value.byteLength);
  throw new Error("Expected glTF buffer bytes");
}
function dataUri(uri) {
  const comma = uri.indexOf(","),
    data = uri.slice(comma + 1);
  return /;base64/i.test(uri.slice(0, comma))
    ? Uint8Array.from(atob(data), (c) => c.charCodeAt(0)).buffer
    : new TextEncoder().encode(decodeURIComponent(data)).buffer;
}

/** Resolve external buffers with (uri, bufferIndex); accepts JSON, UTF-8 bytes or GLB. */
export async function parseGltfRig(bufferOrJson, resolveBuffer) {
  let gltf, binary;
  if (typeof bufferOrJson === "string") gltf = JSON.parse(bufferOrJson);
  else if (bufferOrJson instanceof ArrayBuffer || ArrayBuffer.isView(bufferOrJson)) {
    const b = bytes(bufferOrJson),
      view = new DataView(b);
    if (b.byteLength >= 12 && view.getUint32(0, true) === 0x46546c67) {
      if (view.getUint32(4, true) !== 2 || view.getUint32(8, true) !== b.byteLength)
        throw new Error("Invalid GLB 2.0 header");
      for (let p = 12; p < b.byteLength;) {
        if (p + 8 > b.byteLength) throw new Error("Truncated GLB chunk");
        const n = view.getUint32(p, true),
          type = view.getUint32(p + 4, true);
        if (p + 8 + n > b.byteLength) throw new Error("Truncated GLB payload");
        if (type === 0x4e4f534a)
          gltf = JSON.parse(
            new TextDecoder().decode(b.slice(p + 8, p + 8 + n)).replace(/\0+$/, ""),
          );
        if (type === 0x004e4942) binary = b.slice(p + 8, p + 8 + n);
        p += 8 + n;
      }
    } else gltf = JSON.parse(new TextDecoder().decode(b));
  } else gltf = bufferOrJson;
  if (!gltf || gltf.asset?.version !== "2.0") throw new Error("Expected glTF 2.0");
  const buffers = await Promise.all(
    (gltf.buffers || []).map(async (b, i) => {
      const result = resolveBuffer ? await resolveBuffer(b.uri, i) : undefined;
      const out = bytes(
        result ?? (b.uri?.startsWith("data:") ? dataUri(b.uri) : !b.uri ? binary : undefined),
      );
      if (out.byteLength < b.byteLength) throw new Error(`Truncated glTF buffer ${i}`);
      return out;
    }),
  );
  const sizes = { 5120: 1, 5121: 1, 5122: 2, 5123: 2, 5125: 4, 5126: 4 };
  const readers = {
    5120: "getInt8",
    5121: "getUint8",
    5122: "getInt16",
    5123: "getUint16",
    5125: "getUint32",
    5126: "getFloat32",
  };
  const widths = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4, MAT2: 4, MAT3: 9, MAT4: 16 };
  const accessors = new Map();
  function access(index) {
    if (accessors.has(index)) return accessors.get(index);
    const a = gltf.accessors?.[index];
    if (!a || !sizes[a.componentType] || !widths[a.type])
      throw new Error(`Invalid accessor ${index}`);
    const n = widths[a.type],
      size = sizes[a.componentType];
    const read = (viewIndex, offset, count, width, type, stride) => {
      const v = gltf.bufferViews[viewIndex];
      if (!v || !buffers[v.buffer]) throw new Error("Missing glTF bufferView");
      const view = new DataView(buffers[v.buffer]);
      const step = stride || sizes[type] * width,
        base = (v.byteOffset || 0) + offset;
      if (offset + (count - 1) * step + width * sizes[type] > v.byteLength)
        throw new Error("Accessor exceeds bufferView");
      return Array.from({ length: count }, (_, i) =>
        Array.from({ length: width }, (_, j) =>
          view[readers[type]](base + i * step + j * sizes[type], true),
        ),
      );
    };
    let values =
      a.bufferView === undefined
        ? Array.from({ length: a.count }, () => Array(n).fill(0))
        : read(
            a.bufferView,
            a.byteOffset || 0,
            a.count,
            n,
            a.componentType,
            gltf.bufferViews[a.bufferView].byteStride,
          );
    if (a.sparse) {
      const s = a.sparse,
        ids = read(
          s.indices.bufferView,
          s.indices.byteOffset || 0,
          s.count,
          1,
          s.indices.componentType,
        );
      const vals = read(s.values.bufferView, s.values.byteOffset || 0, s.count, n, a.componentType);
      ids.forEach(([id], i) => {
        if (id >= a.count) throw new Error("Sparse index out of range");
        values[id] = vals[i];
      });
    }
    if (a.normalized && a.componentType !== 5126) {
      const max = { 5120: 127, 5121: 255, 5122: 32767, 5123: 65535, 5125: 4294967295 }[
        a.componentType
      ];
      values = values.map((v) => v.map((x) => Math.max(-1, x / max)));
    }
    accessors.set(index, values);
    return values;
  }
  const nodes = (gltf.nodes || []).map((n, i) => ({
    ...n,
    name: n.name ?? `node_${i}`,
    parent: -1,
    children: [...(n.children || [])],
    ...(n.matrix
      ? decompose(n.matrix)
      : {
          translation: n.translation || [0, 0, 0],
          rotation: n.rotation || [0, 0, 0, 1],
          scale: n.scale || [1, 1, 1],
        }),
  }));
  for (let i = 0; i < nodes.length; i++)
    for (const child of nodes[i].children) {
      if (!nodes[child] || nodes[child].parent !== -1)
        throw new Error("Invalid glTF node hierarchy");
      nodes[child].parent = i;
    }
  for (let i = 0; i < nodes.length; i++) {
    const seen = new Set();
    for (let p = i; p !== -1; p = nodes[p].parent) {
      if (seen.has(p)) throw new Error("Cyclic glTF nodes");
      seen.add(p);
    }
  }
  const skins = (gltf.skins || []).map((s) => ({
    ...s,
    inverseBindMatrices:
      s.inverseBindMatrices === undefined ? s.joints.map(I) : access(s.inverseBindMatrices),
  }));
  const animations = (gltf.animations || []).map((a, i) => {
    const channels = a.channels
      .filter((c) => ["translation", "rotation", "scale"].includes(c.target.path))
      .map((c) => {
        const s = a.samplers[c.sampler];
        return {
          node: c.target.node,
          path: c.target.path,
          times: access(s.input).flat(),
          values: access(s.output),
          interpolation: s.interpolation || "LINEAR",
        };
      });
    return {
      name: a.name ?? `animation_${i}`,
      channels,
      duration: Math.max(0, ...channels.flatMap((c) => c.times)),
    };
  });
  const roots =
    gltf.scenes?.[gltf.scene || 0]?.nodes || nodes.flatMap((n, i) => (n.parent === -1 ? [i] : []));
  const active = new Set();
  const visit = (i) => {
    if (active.has(i)) return;
    active.add(i);
    nodes[i].children.forEach(visit);
  };
  roots.forEach(visit);
  const primitives = [];
  nodes.forEach((node, nodeIndex) => {
    if (!active.has(nodeIndex)) return;
    for (const p of gltf.meshes?.[node.mesh]?.primitives || []) {
      if (p.mode !== undefined && p.mode !== 4) continue;
      const attr = p.attributes,
        positions = access(attr.POSITION),
        get = (name) => (attr[name] === undefined ? null : access(attr[name]));
      const material = gltf.materials?.[p.material]?.pbrMetallicRoughness || {};
      primitives.push({
        node: nodeIndex,
        skin: node.skin,
        positions,
        normals: get("NORMAL"),
        uv: get("TEXCOORD_0"),
        colors: get("COLOR_0"),
        joints: get("JOINTS_0"),
        weights: get("WEIGHTS_0"),
        indices: p.indices === undefined ? positions.map((_, i) => i) : access(p.indices).flat(),
        color: material.baseColorFactor || [1, 1, 1, 1],
        textureIndex: material.baseColorTexture?.index,
      });
    }
  });
  return { nodes, skins, animations, primitives, roots, gltf, buffers, textures: [] };
}

/** Fetch a rig and optional browser-decodable base color textures. */
export async function loadGltfRig(url, fetchFn = globalThis.fetch) {
  const base = new URL(url, globalThis.location?.href || "file:///");
  const fetchBytes = async (path) => {
    const r = await fetchFn(path);
    if (r.ok === false) throw new Error(`glTF fetch failed: ${r.status} ${path}`);
    return r.arrayBuffer();
  };
  const rig = await parseGltfRig(await fetchBytes(base.href), (uri) =>
    uri
      ? uri.startsWith("data:")
        ? dataUri(uri)
        : fetchBytes(new URL(uri, base).href)
      : undefined,
  );
  if (typeof createImageBitmap === "function") {
    const images = await Promise.all(
      (rig.gltf.images || []).map(async (im) => {
        let b;
        if (im.uri)
          b = im.uri.startsWith("data:")
            ? dataUri(im.uri)
            : await fetchBytes(new URL(im.uri, base).href);
        else {
          const v = rig.gltf.bufferViews[im.bufferView];
          b = rig.buffers[v.buffer].slice(v.byteOffset || 0, (v.byteOffset || 0) + v.byteLength);
        }
        return createImageBitmap(
          new Blob([b], { type: im.mimeType || "application/octet-stream" }),
        );
      }),
    );
    rig.textures = (rig.gltf.textures || []).map((t) => images[t.source]);
  }
  return rig;
}

function sample(channel, t) {
  const { times, values, interpolation } = channel,
    n = times.length;
  if (!n) return channel.path === "rotation" ? [0, 0, 0, 1] : [0, 0, 0];
  const cubic = interpolation === "CUBICSPLINE",
    value = (i) => values[cubic ? i * 3 + 1 : i];
  if (t <= times[0]) return [...value(0)];
  if (t >= times[n - 1]) return [...value(n - 1)];
  let lo = 0,
    hi = n - 1;
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1;
    if (times[mid] <= t) lo = mid;
    else hi = mid;
  }
  if (interpolation === "STEP") return [...value(lo)];
  const span = times[hi] - times[lo],
    f = (t - times[lo]) / span,
    a = value(lo),
    b = value(hi);
  if (cubic) {
    const f2 = f * f,
      f3 = f2 * f;
    const out = a.map(
      (v, i) =>
        (2 * f3 - 3 * f2 + 1) * v +
        (f3 - 2 * f2 + f) * span * values[lo * 3 + 2][i] +
        (-2 * f3 + 3 * f2) * b[i] +
        (f3 - f2) * span * values[hi * 3][i],
    );
    return channel.path === "rotation" ? norm(out) : out;
  }
  return channel.path === "rotation" ? slerp(a, b, f) : lerp(a, b, f);
}
const clipTime = (t, d, loop) => (d > 0 ? (loop ? ((t % d) + d) % d : clamp(t, 0, d)) : 0);
const clipFor = (rig, name) => {
  const clips = rig.animations.filter((c) => c.name === name);
  return clips.length === 1 ? clips[0] : null;
};
const boneFor = (rig, name) => {
  const matches = rig.nodes.flatMap((n, i) => (n.name === name ? [i] : []));
  return matches.length === 1 ? matches[0] : -1;
};
function restPose(rig) {
  return rig.nodes.map((n) => ({
    translation: [...n.translation],
    rotation: [...n.rotation],
    scale: [...n.scale],
  }));
}
function clipPose(rig, clip, t, loop) {
  const pose = restPose(rig);
  if (clip)
    for (const c of clip.channels)
      pose[c.node][c.path] = sample(c, clipTime(t, clip.duration, loop));
  return pose;
}
function blendPose(a, b, w) {
  return a.map((p, i) => ({
    translation: lerp(p.translation, b[i].translation, w),
    rotation: slerp(p.rotation, b[i].rotation, w),
    scale: lerp(p.scale, b[i].scale, w),
  }));
}
function maskFor(rig, layer) {
  const mask = new Set(),
    visit = (i) => {
      if (mask.has(i)) return;
      mask.add(i);
      if (layer.descendants) rig.nodes[i].children.forEach(visit);
    };
  for (const name of layer.bones) {
    const i = boneFor(rig, name);
    if (i < 0) return null;
    visit(i);
  }
  return mask;
}
function mixedPose(rig, s) {
  const base = clipFor(rig, s.clip);
  let pose = clipPose(rig, base, s.time, s.looping);
  if (s.mix?.tree && base?.duration > 0) {
    const { points, value } = s.mix.tree;
    let r = points.findIndex((p) => p.at >= value);
    if (r < 0) r = points.length - 1;
    const l = Math.max(0, r - 1),
      a = points[l],
      b = points[r],
      w = l === r ? 0 : clamp((value - a.at) / (b.at - a.at));
    const phase = clipTime(s.time, base.duration, s.looping) / base.duration;
    const left = clipFor(rig, a.clip),
      right = clipFor(rig, b.clip);
    pose = blendPose(
      clipPose(rig, left, phase * left.duration, false),
      clipPose(rig, right, phase * right.duration, false),
      w,
    );
  }
  for (const layer of s.mix?.layers || []) {
    const clip = clipFor(rig, layer.clip),
      mask = maskFor(rig, layer),
      t = clipTime(
        s.time * (layer.speed ?? 1) + (layer.offset ?? 0),
        clip.duration,
        layer.looping ?? true,
      );
    for (const ch of clip.channels)
      if (mask.has(ch.node)) {
        const old = pose[ch.node][ch.path],
          v = sample(ch, t);
        pose[ch.node][ch.path] =
          ch.path === "rotation" ? slerp(old, v, layer.weight) : lerp(old, v, layer.weight);
      }
  }
  return s.fade ? blendPose(s.fade.pose, pose, clamp(s.fade.elapsed / s.fade.duration)) : pose;
}
function worldPose(rig, locals) {
  const out = [];
  const get = (i) =>
    (out[i] ||= rig.nodes[i].parent < 0 ? locals[i] : mm(get(rig.nodes[i].parent), locals[i]));
  rig.nodes.forEach((_, i) => get(i));
  return out;
}
function skinTriangles(rig, world) {
  const palettes = rig.skins.map((s) =>
    s.joints.map((j, i) => mm(world[j], s.inverseBindMatrices[i] || I())),
  );
  const triangles = [];
  for (const p of rig.primitives) {
    const positions = [],
      normals = [];
    const palette = palettes[p.skin];
    for (let i = 0; i < p.positions.length; i++) {
      let pos = [0, 0, 0],
        n = [0, 0, 0],
        total = 0;
      if (palette && p.joints && p.weights)
        for (let k = 0; k < 4; k++) {
          const w = p.weights[i][k],
            m = palette[p.joints[i][k]];
          if (!m || !w) continue;
          pos = add(pos, mul(point(m, p.positions[i]), w));
          if (p.normals) n = add(n, mul(normal(m, p.normals[i]), w));
          total += w;
        }
      if (total > 0) {
        pos = mul(pos, 1 / total);
        n = norm(n);
      } else {
        pos = point(world[p.node], p.positions[i]);
        if (p.normals) n = norm(normal(world[p.node], p.normals[i]));
      }
      positions.push(pos);
      normals.push(n);
    }
    for (let i = 0; i + 2 < p.indices.length; i += 3) {
      const ids = p.indices.slice(i, i + 3),
        points = ids.map((j) => positions[j]);
      const face = norm(cross(sub(points[1], points[0]), sub(points[2], points[0])));
      const color = [...p.color];
      if (p.colors)
        for (let k = 0; k < 4; k++)
          color[k] *= ids.reduce((s, j) => s + (p.colors[j][k] ?? 1), 0) / 3;
      triangles.push({
        points,
        normals: p.normals ? ids.map((j) => normals[j]) : [face, face, face],
        uv: p.uv ? ids.map((j) => p.uv[j]) : null,
        color,
        texture: p.texture ?? rig.textures[p.textureIndex],
      });
    }
  }
  return triangles;
}
function entityMatrix(player, e, seen = new Set()) {
  if (!e || seen.has(e)) return I();
  seen.add(e);
  const t = e.transform || {},
    deg = t.rotation_deg || e.rotationDeg || [0, 0, 0];
  let q = [0, 0, 0, 1];
  for (let i = 0; i < 3; i++) {
    const h = (deg[i] * Math.PI) / 360,
      a = [0, 0, 0, Math.cos(h)];
    a[i] = Math.sin(h);
    q = qm(a, q);
  }
  const scale = t.scale || [1, 1, 1],
    size = e.render?.size || [1, 1, 1];
  const local = trs(
    t.position || [0, 0, 0],
    q,
    scale.map((v, i) => v * size[i]),
  );
  return e.parent ? mm(entityMatrix(player, player.entities.get(e.parent), seen), local) : local;
}
function applyIK(rig, world, chains, player, entity) {
  function rotateBranch(i, q) {
    const pivot = world[i].slice(12, 15),
      rotation = trs([0, 0, 0], q, [1, 1, 1]);
    const delta = trs(sub(pivot, point(rotation, pivot, 0)), q, [1, 1, 1]);
    const visit = (j) => {
      world[j] = mm(delta, world[j]);
      rig.nodes[j].children.forEach(visit);
    };
    visit(i);
  }
  for (const chain of chains) {
    const weight = chain.weight ?? 1;
    if (weight === 0) continue;
    const [a, b, c] = ["root", "mid", "tip"].map((k) => boneFor(rig, chain[k]));
    const start = world[a].slice(12, 15),
      mid = world[b].slice(12, 15),
      end = world[c].slice(12, 15);
    let target = chain.target,
      hit,
      model;
    if (chain.ground) {
      const g = chain.ground;
      model = entityMatrix(player, entity);
      const origin = add(point(model, end), [0, g.above, 0]);
      const probe = player.animationRaycast || player.raycast?.bind(player);
      hit = probe?.(origin, [0, -1, 0], g.above + g.below, entity.name, g.layers);
      if (hit?.point)
        target = point(
          inverse(model),
          add(
            vector(hit.point),
            mul(norm(hit.normal ? vector(hit.normal) : [0, 1, 0]), g.offset || 0),
          ),
        );
    }
    if (!target) continue;
    const upper = Math.hypot(...sub(mid, start)),
      lower = Math.hypot(...sub(end, mid)),
      delta = sub(target, start);
    const axis = Math.hypot(...delta) > 1e-10 ? norm(delta) : norm(sub(end, start));
    const direction = Math.hypot(...axis) > 0 ? axis : [0, 1, 0];
    const project = (v) => sub(v, mul(direction, dot(v, direction)));
    let bend = project(sub(chain.pole, start));
    if (Math.hypot(...bend) < 1e-8) bend = project(sub(mid, start));
    if (Math.hypot(...bend) < 1e-8)
      bend = cross(direction, Math.abs(direction[0]) < 0.9 ? [1, 0, 0] : [0, 1, 0]);
    bend = norm(bend);
    const distance = clamp(Math.hypot(...delta), Math.abs(upper - lower), upper + lower);
    const along =
      distance > 1e-10
        ? clamp(
            (distance * distance + upper * upper - lower * lower) / (2 * distance),
            -upper,
            upper,
          )
        : 0;
    const elbow = add(
      start,
      add(mul(direction, along), mul(bend, Math.sqrt(Math.max(0, upper * upper - along * along)))),
    );
    const goal = add(start, mul(direction, distance)),
      up = world[c].slice(4, 7);
    const first = slerp([0, 0, 0, 1], arc(sub(mid, start), sub(elbow, start)), weight);
    // Compute the lower swing from the fully solved first swing, then weight both.
    const fullFirst = arc(sub(mid, start), sub(elbow, start));
    const fullSecond = arc(
      point(trs([0, 0, 0], fullFirst, [1, 1, 1]), sub(end, mid), 0),
      sub(goal, elbow),
    );
    const second = slerp([0, 0, 0, 1], fullSecond, weight);
    rotateBranch(a, first);
    rotateBranch(b, second);
    if (hit) {
      const inherited = qm(second, first),
        undo = [-inherited[0], -inherited[1], -inherited[2], inherited[3]];
      const tilt = chain.ground.align
        ? slerp(
            [0, 0, 0, 1],
            arc(up, normal(inverse(model), hit.normal ? vector(hit.normal) : [0, 1, 0])),
            weight,
          )
        : [0, 0, 0, 1];
      rotateBranch(c, qm(tilt, undo));
    }
  }
}

/** Attach to a Player; no renderer or DOM dependency. */
export function createAnimationSystem(player) {
  const rigs = new Map(),
    states = new Map();
  player.skinnedMeshes ||= new Map();
  const entityFor = (e) => (typeof e === "string" ? player.entities.get(e) : e);
  function stateFor(name) {
    const e = entityFor(name);
    if (!e) return null;
    const rig = rigs.get(e.render?.mesh || e.mesh);
    if (!rig) return null;
    let s = states.get(e.name);
    if (!s || s.entity !== e || s.rig !== rig) {
      const a = e.animation || {},
        machine = a.machine ? copy(a.machine) : null,
        initial = machine?.states?.[machine.initial];
      s = {
        entity: e,
        rig,
        clip: initial?.clip ?? a.clip ?? rig.animations[0]?.name ?? null,
        time: a.time || 0,
        playing: a.playing ?? true,
        looping: initial?.looping ?? a.looping ?? true,
        speed: initial?.speed ?? a.speed ?? 1,
        parameters: copy(machine?.parameters || {}),
        machine,
        machineState: machine?.initial ?? null,
        mix: null,
        motion: null,
        chains: [],
        events: [],
        delta: null,
        fade: null,
        world: null,
        dirty: true,
      };
      states.set(e.name, s);
    }
    return s;
  }
  function transition(s, spec, manual = true) {
    const changed = spec.clip !== undefined;
    if (changed && !clipFor(s.rig, spec.clip)) return false;
    if (spec.speed !== undefined && (!Number.isFinite(spec.speed) || spec.speed < 0)) return false;
    const duration = spec.blendDuration ?? spec.blend_duration ?? 0;
    if (!Number.isFinite(duration) || duration < 0) return false;
    for (const k of ["playing", "looping", "resetTime"])
      if (spec[k] !== undefined && typeof spec[k] !== "boolean") return false;
    if (changed) {
      const outgoing = mixedPose(s.rig, s);
      if (manual) {
        s.machine = null;
        s.machineState = null;
      }
      s.clip = spec.clip;
      s.mix = null;
      s.fade = duration > 0 ? { pose: outgoing, duration, elapsed: 0 } : null;
    }
    for (const k of ["playing", "looping", "speed"]) if (spec[k] !== undefined) s[k] = spec[k];
    if (spec.resetTime) s.time = 0;
    s.dirty = true;
    return true;
  }
  const playAnimation = (name, spec) => {
    const s = stateFor(name);
    return !!s && !!spec && transition(s, spec);
  };
  function selectMachine(s) {
    const m = s.machine;
    if (!m) return;
    const rule = (m.transitions || []).find(
      (t) =>
        (!t.from || t.from === s.machineState) &&
        (!(t.on_finish ?? t.onFinish) ||
          (!s.looping && s.time >= (clipFor(s.rig, s.clip)?.duration || 0))) &&
        Object.entries(t.when || {}).every(([k, c]) =>
          typeof c === "boolean"
            ? s.parameters[k] === c
            : typeof s.parameters[k] === "number" &&
              (c.min === undefined || s.parameters[k] >= c.min) &&
              (c.max === undefined || s.parameters[k] < c.max),
        ),
    );
    if (!rule || rule.to === s.machineState) return;
    const next = m.states[rule.to];
    if (!next) return;
    const oldDuration = clipFor(s.rig, s.clip)?.duration || 0,
      newDuration = clipFor(s.rig, next.clip)?.duration || 0;
    const synced =
      (rule.sync_phase ?? rule.syncPhase) && s.looping && next.looping !== false && oldDuration > 0;
    const nextTime = synced ? (clipTime(s.time, oldDuration, true) / oldDuration) * newDuration : 0;
    if (
      transition(
        s,
        {
          clip: next.clip,
          looping: next.looping ?? true,
          speed: next.speed ?? 1,
          resetTime: true,
          blendDuration:
            rule.blend_duration ?? rule.blendDuration ?? m.blend_duration ?? m.blendDuration ?? 0,
        },
        false,
      )
    ) {
      s.time = nextTime;
      s.machineState = rule.to;
    }
  }
  function setAnimationMix(name, mix) {
    const s = stateFor(name);
    if (!s) return false;
    if (mix === null) {
      s.mix = null;
      s.dirty = true;
      return true;
    }
    if (!mix || (!mix.tree && !mix.layers?.length)) return false;
    const tree = mix.tree;
    if (
      tree &&
      (!Number.isFinite(tree.value) ||
        !Array.isArray(tree.points) ||
        tree.points.length < 2 ||
        tree.points.length > 16 ||
        tree.points.some(
          (p, i) =>
            !Number.isFinite(p.at) ||
            !clipFor(s.rig, p.clip) ||
            (i > 0 && p.at <= tree.points[i - 1].at),
        ))
    )
      return false;
    const layers = mix.layers || [];
    if (!Array.isArray(layers) || layers.length > 8) return false;
    for (const layer of layers) {
      const clip = clipFor(s.rig, layer.clip);
      if (
        !clip ||
        !Array.isArray(layer.bones) ||
        !layer.bones.length ||
        layer.bones.length > 64 ||
        !Number.isFinite(layer.weight) ||
        layer.weight < 0 ||
        layer.weight > 1 ||
        !Number.isFinite(layer.speed ?? 1) ||
        (layer.speed ?? 1) < 0 ||
        !Number.isFinite(layer.offset ?? 0)
      )
        return false;
      const mask = maskFor(s.rig, layer);
      if (!mask || !clip.channels.some((ch) => mask.has(ch.node))) return false;
    }
    s.mix = copy(mix);
    s.dirty = true;
    return true;
  }
  function setAnimationMotion(name, spec) {
    const s = stateFor(name);
    if (!s) return false;
    if (spec === null) {
      s.motion = null;
      s.delta = null;
      s.events = [];
      s.dirty = true;
      return true;
    }
    if (!spec || (!spec.root && !Object.keys(spec.clips || {}).length)) return false;
    if (spec.root) {
      const i = boneFor(s.rig, spec.root.node);
      if (i < 0 || s.rig.nodes[i].parent >= 0 || s.entity.parent) return false;
    }
    let count = 0;
    for (const [name, track] of Object.entries(spec.clips || {})) {
      const clip = clipFor(s.rig, name);
      if (!clip || clip.duration <= 0) return false;
      for (const kind of ["events", "markers"]) {
        const cues = track[kind] || [];
        if (!Array.isArray(cues)) return false;
        count += cues.length;
        if (
          cues.some(
            (c) =>
              typeof c.name !== "string" ||
              !c.name.trim() ||
              !Number.isFinite(c.time) ||
              (kind === "events"
                ? c.time <= 0 || c.time > clip.duration
                : c.time < 0 || c.time >= clip.duration),
          )
        )
          return false;
        if (kind === "markers" && new Set(cues.map((c) => c.name)).size !== cues.length)
          return false;
      }
    }
    if (count > 256) return false;
    s.motion = copy(spec);
    s.delta = [0, 0, 0];
    s.dirty = true;
    return true;
  }
  function setIK(name, chains) {
    const s = stateFor(name);
    if (!s || !Array.isArray(chains) || chains.length > 8) return false;
    const used = new Set();
    for (const c of chains) {
      const ids = ["root", "mid", "tip"].map((k) => boneFor(s.rig, c[k]));
      if (
        ids.some((i) => i < 0 || used.has(i)) ||
        s.rig.nodes[ids[1]].parent !== ids[0] ||
        s.rig.nodes[ids[2]].parent !== ids[1]
      )
        return false;
      if (ids.slice(1).some((i) => Math.hypot(...s.rig.nodes[i].translation) < 1e-8)) return false;
      if (
        !finiteVector(c.pole) ||
        !Number.isFinite(c.weight ?? 1) ||
        (c.weight ?? 1) < 0 ||
        (c.weight ?? 1) > 1
      )
        return false;
      if (
        c.ground
          ? c.target !== undefined ||
            !Number.isFinite(c.ground.above) ||
            !Number.isFinite(c.ground.below) ||
            c.ground.above < 0 ||
            c.ground.below < 0 ||
            !Number.isFinite(c.ground.offset ?? 0)
          : !finiteVector(c.target)
      )
        return false;
      ids.forEach((i) => used.add(i));
    }
    s.chains = copy(chains);
    s.dirty = true;
    return true;
  }
  function motionStep(s, from, to) {
    s.events = [];
    s.delta = s.motion ? [0, 0, 0] : null;
    const clip = clipFor(s.rig, s.clip),
      duration = clip?.duration;
    if (!s.motion || !duration || to <= from) return;
    const track = s.motion.clips?.[s.clip],
      hits = [];
    for (const cue of [...(track?.events || []), ...(track?.markers || [])]) {
      const first = s.looping ? Math.floor((from - cue.time) / duration) + 1 : 0;
      const last = s.looping ? Math.floor((to - cue.time) / duration) : 0;
      for (let k = first; k <= last && k < first + 256; k++) {
        const absolute = cue.time + k * duration;
        if (absolute > from && absolute <= to) hits.push({ absolute, cue });
      }
    }
    hits.sort((a, b) => a.absolute - b.absolute);
    s.events = hits.slice(0, 256).map(({ cue }) => ({ ...cue, clip: s.clip }));
    if (s.motion.root) {
      const root = s.motion.root,
        i = boneFor(s.rig, root.node),
        ch = clip.channels.find((c) => c.node === i && c.path === "translation");
      if (ch) {
        const at = (t) => {
          if (!s.looping) return sample(ch, clamp(t, 0, duration));
          const cycles = Math.floor(t / duration),
            local = t - cycles * duration;
          return add(sample(ch, local), mul(sub(sample(ch, duration), sample(ch, 0)), cycles));
        };
        let delta = sub(at(to), at(from));
        if (!root.vertical) delta[1] = 0;
        delta = point(entityMatrix(player, s.entity), delta, 0);
        s.entity.transform ||= {};
        const t = s.entity.transform;
        t.position = add(t.position || [0, 0, 0], delta);
        s.delta = delta;
      }
    }
  }
  function evaluate(s) {
    const pose = mixedPose(s.rig, s);
    if (s.motion?.root) {
      const root = s.motion.root,
        i = boneFor(s.rig, root.node),
        rest = s.rig.nodes[i].translation;
      pose[i].translation[0] = rest[0];
      pose[i].translation[2] = rest[2];
      if (root.vertical) pose[i].translation[1] = rest[1];
    }
    s.world = worldPose(
      s.rig,
      pose.map((p, i) => {
        const node = s.rig.nodes[i];
        // Preserve matrix-authored nodes exactly when no animated channel changed them.
        return node.matrix &&
          JSON.stringify(p) ===
            JSON.stringify({
              translation: node.translation,
              rotation: node.rotation,
              scale: node.scale,
            })
          ? node.matrix
          : trs(p.translation, p.rotation, p.scale);
      }),
    );
    applyIK(s.rig, s.world, s.chains, player, s.entity);
    const triangles = skinTriangles(s.rig, s.world);
    s.entity.skinnedTriangles = triangles;
    player.skinnedMeshes.set(s.entity.name, triangles);
    s.dirty = false;
  }
  function getBoneWorldTransform(name, bone) {
    const s = stateFor(name);
    if (!s) return null;
    const i = boneFor(s.rig, bone);
    if (i < 0) return null;
    if (s.dirty || !s.world) evaluate(s);
    const matrix = mm(entityMatrix(player, s.entity), s.world[i]),
      d = decompose(matrix);
    return { position: d.translation, rotation: d.rotation, scale: d.scale, matrix };
  }
  const api = {
    playAnimation,
    setAnimation: playAnimation,
    animationState: (name) => stateFor(name)?.machineState ?? null,
    setAnimationParameter(name, key, value) {
      const s = stateFor(name);
      if (
        !s ||
        !s.machine ||
        !Object.hasOwn(s.parameters, key) ||
        typeof s.parameters[key] !== typeof value ||
        !(typeof value === "boolean" || Number.isFinite(value))
      )
        return false;
      s.parameters[key] = value;
      return true;
    },
    setAnimationMix,
    setAnimationBlendValue(name, value) {
      const s = stateFor(name);
      if (!s?.mix?.tree || !Number.isFinite(value)) return false;
      s.mix.tree.value = value;
      s.dirty = true;
      return true;
    },
    setAnimationLayerWeight(name, index, weight) {
      const s = stateFor(name),
        layer = s?.mix?.layers?.[index];
      if (
        !layer ||
        !Number.isInteger(index) ||
        !Number.isFinite(weight) ||
        weight < 0 ||
        weight > 1
      )
        return false;
      layer.weight = weight;
      s.dirty = true;
      return true;
    },
    setAnimationMotion,
    animationEvents: (name) => copy(stateFor(name)?.events || []),
    rootMotion: (name) => {
      const d = stateFor(name)?.delta;
      return d ? [...d] : null;
    },
    setIK,
  };
  return {
    api,
    registerRig(meshPath, rig) {
      rigs.set(meshPath, rig);
      return rig;
    },
    getAnimationState(name) {
      const s = stateFor(name);
      return s
        ? {
            clip: s.clip,
            time: s.time,
            duration: clipFor(s.rig, s.clip)?.duration || 0,
            playing: s.playing,
            looping: s.looping,
            speed: s.speed,
            parameters: copy(s.parameters),
            state: s.machineState,
          }
        : null;
    },
    getBoneWorldTransform,
    clearFeedback() {
      for (const s of states.values()) {
        s.events = [];
        s.delta = s.motion ? [0, 0, 0] : null;
      }
    },
    step(dt) {
      if (!Number.isFinite(dt) || dt < 0)
        throw new RangeError("Animation dt must be finite and nonnegative");
      for (const [name, s] of states)
        if (
          player.entities.get(name) !== s.entity ||
          !rigs.has(s.entity.render?.mesh || s.entity.mesh)
        ) {
          states.delete(name);
          player.skinnedMeshes.delete(name);
          delete s.entity.skinnedTriangles;
        }
      for (const e of player.entities.values()) {
        const s = stateFor(e);
        if (!s) continue;
        if (s.playing) selectMachine(s);
        const from = s.time;
        if (s.playing) s.time += dt * s.speed;
        if (!s.looping) s.time = Math.min(s.time, clipFor(s.rig, s.clip)?.duration || 0);
        if (s.fade && s.playing) {
          s.fade.elapsed += dt;
          if (s.fade.elapsed >= s.fade.duration) s.fade = null;
        }
        motionStep(s, from, s.time);
        evaluate(s);
      }
    },
  };
}

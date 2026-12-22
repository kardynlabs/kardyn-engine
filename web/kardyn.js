// Dependency-free scene player. Simulation uses a fixed clock independent of rendering.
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
// The browser uses axis-aligned boxes. Ease a tumbling box back onto the
// nearer of its two horizontal faces with a critically damped correction.
function settleTilt(degrees, rate, friction, dt) {
  const tilt = degrees - 180 * Math.round(degrees / 180);
  return (
    rate * (1 - friction) - (((tilt * Math.PI) / 180) * friction ** 2) / dt
  );
}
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
async function loadMesh(url) {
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

// WebGL batches keep detailed exported meshes interactive; Canvas supplies the HUD.
class MeshRenderer {
  constructor() {
    this.canvas = document.createElement("canvas");
    const gl = this.canvas.getContext("webgl", {
      alpha: true,
      antialias: true,
      premultipliedAlpha: false,
    });
    if (!gl) throw new Error("WebGL unavailable");
    this.gl = gl;
    this.cache = new Map();
    this.textures = new Map();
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
  batches(triangles) {
    if (this.cache.has(triangles)) return this.cache.get(triangles);
    const groups = new Map(),
      gl = this.gl;
    for (const t of triangles) {
      const key = t.texture || null;
      if (!groups.has(key)) groups.set(key, []);
      const data = groups.get(key),
        normal = unit(
          cross(sub(t.points[1], t.points[0]), sub(t.points[2], t.points[0])),
        );
      t.points.forEach((p, i) =>
        data.push(...p, ...normal, ...t.color, ...(t.uv?.[i] || [0, 0])),
      );
    }
    const batches = [...groups].map(([image, data]) => {
      const buffer = gl.createBuffer();
      gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(data), gl.STATIC_DRAW);
      return { buffer, image, count: data.length / 12 };
    });
    this.cache.set(triangles, batches);
    return batches;
  }
  draw(player, width, height) {
    const gl = this.gl,
      u = this.uniform;
    if (this.canvas.width !== width) this.canvas.width = width;
    if (this.canvas.height !== height) this.canvas.height = height;
    gl.viewport(0, 0, width, height);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    gl.useProgram(this.program);
    const camera = player.camera,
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
    u("focal", "uniform1f", focalScale(camera, width / height));
    u("aspect", "uniform1f", width / height);
    const lights = player.scene.lights.slice(0, 4);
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
      const r = e.render,
        mesh = player.meshes.get(r?.mesh);
      if (!mesh || r.hidden || (r.color?.[3] ?? 1) === 0) return;
      const xform = (pt) =>
        camSpace ? camToWorld(player.transform(e, pt)) : player.transform(e, pt);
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
      for (const batch of this.batches(mesh)) {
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
}

export class Player {
  constructor(scene, canvas, base = new URL("./", import.meta.url)) {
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
    this.dt = scene.scene.fixed_dt;
    this.tick = 0;
    this.seed = scene.scene.seed >>> 0;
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
    this.shake = [0, 0];
    this.data = new Map();
    this.world = this.makeWorld();
  }
  rand() {
    let t = (this.seed = (this.seed + 0x6d2b79f5) >>> 0);
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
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
      add(mul(right, local[0]), add(mul(up, local[1]), mul(forward, -local[2]))),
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
    const bindings = new Map();
    const active = (name, keys) => bindings.get(name)?.some((k) => keys.has(k)) ?? false;
    // Linked scenes in one export share a base URL and the same preferences.
    const settingsKey = "kardyn.settings:" + this.base.pathname;
    const bytes = (str) => new TextEncoder().encode(str).length;
    let settings = Object.create(null);
    try {
      const raw = globalThis.localStorage?.getItem(settingsKey);
      if (raw && bytes(raw) <= 65536) {
        const data = JSON.parse(raw);
        if (data && typeof data === "object" && !Array.isArray(data) &&
            Object.values(data).every((v) => typeof v === "string")) {
          Object.assign(settings, data);
        }
      }
    } catch { /* Some hosts disable browser storage. */ }
    const p = this,
      mouse = (b) =>
        ({ left: "MouseLeft", right: "MouseRight", middle: "MouseMiddle" })[
          b
        ] || b;
    return {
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
          if (typeof key !== "string" || typeof value !== "string" ||
              !key || bytes(key) > 128 || bytes(value) > 4096) return false;
          if (settings[key] === value) return true;
          const next = Object.assign(Object.create(null), settings, { [key]: value });
          const data = JSON.stringify(next);
          if (bytes(data) > 65536) return false;
          try {
            if (!globalThis.localStorage) return false;
            globalThis.localStorage.setItem(settingsKey, data);
            settings = next;
            return true;
          } catch { return false; }
        },
      },
      input: {
        bindAction(name, keys) {
          if (!name || bytes(name) > 64 || keys.length > 16 ||
              keys.some((k) => !k || bytes(k) > 64)) return false;
          if (!keys.length) bindings.delete(name);
          else {
            if (bindings.size >= 256 && !bindings.has(name)) return false;
            bindings.set(name, [...keys]);
          }
          return true;
        },
        isActionDown: (name) => active(name, p.down),
        wasActionPressed: (name) => active(name, p.down) && !active(name, p.previousDown),
        wasActionReleased: (name) => !active(name, p.down) && active(name, p.previousDown),
        rumble() {},
        isKeyDown: (k) => p.down.has(k),
        wasKeyPressed: (k) => p.pressed.has(k),
        wasKeyReleased: (k) => p.released.has(k),
        axis: (n) => {
          if (n === "lookX") return p.look.x;
          if (n === "lookY") return p.look.y;
          if (n === "horizontal")
            return (
              Number(p.down.has("KeyD") || p.down.has("ArrowRight")) -
              Number(p.down.has("KeyA") || p.down.has("ArrowLeft"))
            );
          if (n === "vertical")
            return (
              Number(p.down.has("KeyW") || p.down.has("ArrowUp")) -
              Number(p.down.has("KeyS") || p.down.has("ArrowDown"))
            );
          return 0;
        },
        isMouseDown: (b) => p.down.has(mouse(b)),
        wasMousePressed: (b) => p.pressed.has(mouse(b)),
        wasMouseReleased: (b) => p.released.has(mouse(b)),
        mousePosition: () => ({ ...p.mouse }),
        mouseDelta: () => ({ ...p.delta }),
        scrollDelta: () => ({ ...p.scroll }),
      },
      isPaused: () => false,
      ui: Object.fromEntries(
        ["rect", "panel", "bar", "text"]
          .map((k) => [k, (...args) => p.hud.push([k, args])])
          .concat([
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
      despawnEntity: (n) => p.entities.delete(n),
      // Native third-person controls require the Jolt runtime.
      moveThirdPerson: () => null,
      interactionTarget: () => null,
      startMelee: () => false,
      configureNpc: () => false,
      stopNpc: () => false,
      npcState: () => null,
      abilities: {
        define: () => false,
        cast: () => null,
        cooldown: () => null,
        apply: () => false,
        remove: () => false,
        status: () => null,
        modifier: () => 0,
      },
      inventory: {
        configure: () => false,
        add: () => false,
        remove: () => false,
        transfer: () => false,
        equip: () => false,
        unequip: () => false,
        inspect: () => null,
        count: () => 0,
        equipped: () => null,
        modifier: () => 0,
      },
      combatState: () => null,
      setHealth: () => false,
      damage: () => null,
      animationState: () => null,
      setAnimationMotion: () => false,
      animationEvents: () => [],
      rootMotion: () => null,
      setIK: () => false,
      setAnimationParameter: () => false,
      setAnimationMix: () => false,
      setAnimationBlendValue: () => false,
      setAnimationLayerWeight: () => false,
      orbitCamera: () => null,
      moveCharacter: (n, dx, dy, dz = 0, options = {}) =>
        p.moveCharacter(n, [dx, dy, dz], options),
      raycast: (ox, oy, oz, dx, dy, dz, maxDist, ignoreEntity = null) =>
        p.raycast([ox, oy, oz], [dx, dy, dz], maxDist, ignoreEntity),
      setCamera: (position, target, orthoHeight) =>
        Object.assign(p.camera, {
          position,
          target,
          ...(orthoHeight === undefined ? {} : { ortho_height: orthoHeight }),
        }),
      shakeCamera: (i, d) => {
        p.shake = [i, d];
      },
      setLight: (n, s) => {
        const light = p.scene.lights.find((l) => l.name === n);
        if (!light) return false;
        Object.assign(light, s);
        return true;
      },
      spawnParticles: (s) => {
        const count = Math.min(s.count ?? 12, 1000);
        for (let i = 0; i < count; i++) {
          const basePos = s.position || [0, 0, 0],
            jitter = [0, 1, 2].map(() => (p.rand() - 0.5) * (s.spread ?? 1.5)),
            rawVel = add(s.velocity || [0, 0, 0], jitter),
            pos = s.cameraSpace ? p.cameraToWorld(basePos) : [...basePos],
            vel = s.cameraSpace ? p.cameraDirToWorld(rawVel) : rawVel;
          p.particles.push({
            p: pos,
            v: vel,
            life: s.lifetime ?? 0.6,
            total: s.lifetime ?? 0.6,
            color: s.color || [1, 0.72, 0.25, 1],
            size: s.size ?? 0.16,
            gravity: s.gravityScale ?? 0.4,
            tailOffset: s.tailOffset ? [...s.tailOffset] : null,
            streakSeconds: s.streakSeconds ?? 0,
          });
        }
        return true;
      },
      playSound: (n, v = 1, r = 1) => {
        void p.sound(n, v, r, false);
      },
      playSoundAt: (n, pos, v = 1, r = 1, d = 20, radius = 0) => {
        void p.sound(n, v, r, false, pos, d, false, 0, radius);
      },
      playMusic: (n, v = 1, loop = true, r = 1, fade = 0) => {
        p.stopMusic();
        void p.sound(n, v, r, true, null, 20, loop, fade);
      },
      stopMusic: (fade = 0) => p.stopMusic(fade),
      setAudioBusVolume: (b, v) => {
        if (!(b in p.buses)) return false;
        p.buses[b] = clamp(v, 0, 4);
        if (p.busNodes[b]) p.busNodes[b].gain.value = p.buses[b];
        return true;
      },
      getAudioBusVolume: (b) => p.buses[b] ?? 1,
      saveSlot: () => false,
      loadSlot: () => false,
      loadSlotStatus: () => "unavailable",
      pools: {
        create: () => false, acquire: () => null, release: () => false,
        releaseAll: () => 0, destroy: () => false, isActive: () => false,
        poolOf: () => null, stats: () => null, list: () => [],
      },
      preloadScene: () => false,
      setPersistent: () => false,
      impacts: { watch: () => false, stop: () => false, get: () => null },
      components: {
        set: () => false, get: () => null, has: () => false, remove: () => false,
        keys: () => [], query: () => [],
      },
      events: { emit: () => false, read: () => [] },
      loadScene: (path) => {
        const target = new URL(path.replace(/\.toml$/, ".json"), p.assetBase);
        if (!p.scene.scene.scenes.includes(path)) return false;
        p.nextScene = target;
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
    if (this.scene.lighting?.skybox) imagePaths.add(this.scene.lighting.skybox);
    await Promise.all(
      [...imagePaths].map(async (path) =>
        this.images.set(path, await imageAt(new URL(path, this.assetBase))),
      ),
    );
    await Promise.all(
      [...meshPaths].map(async (path) =>
        this.meshes.set(path, await loadMesh(new URL(path, this.assetBase))),
      ),
    );
    if (
      this.scene.scene.mode === "3d" &&
      typeof document !== "undefined" &&
      this.meshes.size
    ) {
      try {
        this.meshRenderer = new MeshRenderer();
      } catch (error) {
        console.warn(error.message);
      }
    }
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
        if (clip.path)
          this.clips.set(clip.name, {
            ...clip,
            bytes: await (
              await fetchOK(new URL(clip.path, this.assetBase))
            ).arrayBuffer(),
          });
      }),
    );
    for (const s of this.scene.scripts) {
      const modUrl = new URL(s.path, this.assetBase);
      if (cacheBust) modUrl.searchParams.set("run", cacheBust);
      this.hooks.push(await import(modUrl.href));
    }
    this.hooks.forEach((h) => h.onInit?.(this.world));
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
          is_sensor: false,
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
          linear_damping: 0.02,
          angular_damping: 0.02,
          gravity_scale: 1,
          fixed_rotation: !!spec.fixedRotation,
        }
      : null;
    this.entities.set(spec.name, {
      name: spec.name,
      tags: [...(spec.tags || [])],
      parent: spec.parent || null,
      transform: {
        position: [...(spec.position || [0, 0, 0])],
        rotation_deg: [...(spec.rotationDeg || [0, 0, 0])],
        scale: [1, 1, 1],
      },
      body,
      collider,
      render,
      v: [...(spec.linearVelocity || [0, 0, 0])],
      w: [0, 0, 0],
    });
    return true;
  }
  moveCharacter(name, delta, options = {}) {
    const e = this.entities.get(name);
    if (!e || !e.collider) return null;
    const c = e.collider,
      skin = options.skinWidth ?? 0.015,
      stepHeight = options.stepHeight ?? 0.21;
    let hh = c.half_height ?? 0.54;
    const radius = c.radius ?? 0.29,
      reqHh = options.capsuleHalfHeight ?? hh;
    const pos = [...e.transform.position];
    const solids = [...this.entities.values()].filter(
      (b) =>
        b !== e &&
        b.collider &&
        !b.collider.is_sensor &&
        b.body?.body_type === "static" &&
        (c.layer & b.collider.mask) &&
        (b.collider.layer & c.mask),
    );
    const overlapsBox = (p, halfY, b) => {
      const bp = b.transform.position,
        bh = this.half(b);
      return (
        Math.abs(p[0] - bp[0]) < radius + bh[0] - 1e-4 &&
        Math.abs(p[1] - bp[1]) < halfY + bh[1] - 1e-4 &&
        Math.abs(p[2] - bp[2]) < radius + bh[2] - 1e-4
      );
    };
    const clearAt = (p, halfY) => !solids.some((b) => overlapsBox(p, halfY, b));
    if (c.shape === "capsule" && Math.abs(reqHh - hh) > 1e-4) {
      const nextHalfY = reqHh + radius;
      const candidate = [pos[0], pos[1] + (reqHh - hh), pos[2]];
      if (reqHh < hh || clearAt(candidate, nextHalfY)) {
        pos[1] = candidate[1];
        hh = reqHh;
        c.half_height = hh;
      }
    }
    const halfY = c.shape === "capsule" ? hh + radius : this.half(e)[1];
    let grounded = false,
      hitWall = false,
      hitCeiling = false,
      groundNormal = [0, 1, 0];
    // Horizontal sweep with wall slide and low-ledge step-up.
    for (const axis of [0, 2]) {
      const move = delta[axis];
      if (!move) continue;
      const next = [...pos];
      next[axis] += move;
      let blocked = false;
      for (const b of solids) {
        if (!overlapsBox(next, halfY, b)) continue;
        const bp = b.transform.position,
          bh = this.half(b),
          top = bp[1] + bh[1],
          feet = pos[1] - halfY;
        if (top - feet > 0 && top - feet <= stepHeight + 0.02) {
          const stepped = [next[0], top + halfY + 0.001, next[2]];
          if (clearAt(stepped, halfY)) {
            pos[0] = stepped[0];
            pos[1] = stepped[1];
            pos[2] = stepped[2];
            grounded = true;
            blocked = false;
            break;
          }
        }
        blocked = true;
        hitWall = true;
        next[axis] =
          move > 0
            ? bp[axis] - bh[axis] - radius - skin
            : bp[axis] + bh[axis] + radius + skin;
      }
      if (!blocked || clearAt(next, halfY)) pos[axis] = next[axis];
    }
    // Vertical sweep for floor grounding and ceiling stops.
    if (delta[1]) {
      const next = [pos[0], pos[1] + delta[1], pos[2]];
      for (const b of solids) {
        if (!overlapsBox(next, halfY, b)) continue;
        const bp = b.transform.position,
          bh = this.half(b);
        if (delta[1] <= 0) {
          next[1] = bp[1] + bh[1] + halfY;
          grounded = true;
          groundNormal = [0, 1, 0];
        } else {
          next[1] = bp[1] - bh[1] - halfY - skin;
          hitCeiling = true;
        }
      }
      pos[1] = next[1];
    }
    // Check if resting directly on a supporting floor surface.
    if (!grounded) {
      const probe = [pos[0], pos[1] - 0.025, pos[2]];
      if (!clearAt(probe, halfY)) {
        grounded = true;
        groundNormal = [0, 1, 0];
      }
    }
    e.transform.position = pos;
    return {
      position: vec(pos),
      grounded,
      hitWall,
      hitCeiling,
      groundNormal: vec(groundNormal),
      capsuleHalfHeight: c.shape === "capsule" ? hh : undefined,
    };
  }
  raycast(origin, dir, maxDistance, ignoreEntity = null) {
    const len = Math.hypot(...dir);
    if (len < 1e-8 || !(maxDistance > 0)) return null;
    const d = mul(dir, 1 / len);
    let best = null;
    for (const e of this.entities.values()) {
      if (!e.collider || e.collider.is_sensor || e.name === ignoreEntity)
        continue;
      const c = e.collider,
        p = e.transform.position,
        h = this.half(e);
      if (c.shape === "plane") {
        const n = c.normal || [0, 1, 0],
          denom = dot(n, d);
        if (Math.abs(denom) < 1e-6) continue;
        const t = dot(sub(p, origin), n) / denom;
        if (t >= 0 && t <= maxDistance && (!best || t < best.t))
          best = {
            name: e.name,
            t,
            normal: denom < 0 ? n : mul(n, -1),
          };
        continue;
      }
      if (c.shape === "sphere" || c.shape === "circle") {
        const r = h[0],
          oc = sub(origin, p),
          b = dot(oc, d),
          cc = dot(oc, oc) - r * r,
          disc = b * b - cc;
        if (disc < 0) continue;
        const t = -b - Math.sqrt(disc);
        if (t >= 0 && t <= maxDistance && (!best || t < best.t)) {
          const hitPt = add(origin, mul(d, t));
          best = { name: e.name, t, normal: unit(sub(hitPt, p)) };
        }
        continue;
      }
      // Oriented box / capsule AABB slab test.
      const invRot = mul(e.transform.rotation_deg || [0, 0, 0], -1),
        lo = rotate(sub(origin, p), invRot),
        ld = rotate(d, invRot);
      let tmin = 0,
        tmax = maxDistance,
        hitAxis = -1,
        hitSign = 1;
      for (let i = 0; i < 3; i++) {
        if (Math.abs(ld[i]) < 1e-8) {
          if (lo[i] < -h[i] || lo[i] > h[i]) {
            tmin = Infinity;
            break;
          }
          continue;
        }
        let t1 = (-h[i] - lo[i]) / ld[i],
          t2 = (h[i] - lo[i]) / ld[i],
          sign = -1;
        if (t1 > t2) {
          [t1, t2] = [t2, t1];
          sign = 1;
        }
        if (t1 > tmin) {
          tmin = t1;
          hitAxis = i;
          hitSign = sign;
        }
        tmax = Math.min(tmax, t2);
        if (tmin > tmax) break;
      }
      if (tmin <= tmax && tmin >= 0 && tmin <= maxDistance && (!best || tmin < best.t)) {
        const ln = [0, 0, 0];
        if (hitAxis >= 0) ln[hitAxis] = hitSign;
        else ln[1] = 1;
        best = {
          name: e.name,
          t: tmin,
          normal: unit(rotate(ln, e.transform.rotation_deg || [0, 0, 0])),
        };
      }
    }
    if (!best) return null;
    const pt = add(origin, mul(d, best.t));
    return {
      entity: best.name,
      point: vec(pt),
      normal: vec(best.normal),
      distance: best.t,
    };
  }
  unlockAudio() {
    if (!this.audio) {
      const C = globalThis.AudioContext || globalThis.webkitAudioContext;
      if (!C) return;
      this.audio = new C();
      for (const b of ["master", "sfx", "music"]) {
        const n = this.audio.createGain();
        n.gain.value = this.buses[b];
        this.busNodes[b] = n;
      }
      this.busNodes.master.connect(this.audio.destination);
      this.busNodes.sfx.connect(this.busNodes.master);
      this.busNodes.music.connect(this.busNodes.master);
    }
    void this.audio.resume();
    if (this.pendingMusic) {
      const args = this.pendingMusic;
      this.pendingMusic = null;
      void this.sound(...args);
    }
  }
  stopMusic(fade = 0) {
    this.musicGeneration++;
    this.pendingMusic = null;
    if (!this.music) return;
    if (Number.isFinite(fade) && fade > 0) {
      const now = this.audio.currentTime;
      const { gain, start, end, from, to } = this.musicRamp;
      const value = end <= now ? to : from + (to - from) * clamp((now - start) / (end - start));
      gain.cancelScheduledValues(now);
      gain.setValueAtTime(value, now);
      gain.linearRampToValueAtTime(0, now + fade);
      this.musicRamp = { gain, start: now, end: now + fade, from: value, to: 0 };
      this.music.stop(now + fade);
    } else {
      this.music.stop();
      this.music = this.musicRamp = null;
    }
  }
  async sound(
    name,
    volume,
    pitch,
    music,
    pos = null,
    distance = 20,
    loop = true,
    fade = 0,
    radius = 0,
  ) {
    if (!this.audio) {
      if (music)
        this.pendingMusic = [name, volume, pitch, music, pos, distance, loop, fade, radius];
      return;
    }
    const clip = this.clips.get(name);
    if (!clip) return;
    const generation = this.musicGeneration;
    try {
      clip.buffer ??= this.audio.decodeAudioData(clip.bytes.slice(0));
      const buffer = await clip.buffer;
      if (music && generation !== this.musicGeneration) return;
      const s = this.audio.createBufferSource(),
        g = this.audio.createGain();
      s.buffer = buffer;
      s.playbackRate.value = pitch;
      s.loop = music && loop;
      const range = Number.isFinite(distance) && distance > 0 ? Math.max(0.1, distance) : 20;
      const near = radius >= 0 && radius < range ? radius : 0;
      const delta = pos && sub(pos, this.camera.position);
      const falloff = pos ? clamp((Math.hypot(...delta) - near) / (range - near)) : 0;
      const volumeGain = volume * (clip.gain ?? 1) * (1 - falloff) ** 2;
      g.gain.value = volumeGain;
      s.connect(g);
      if (pos && this.audio.createStereoPanner) {
        const pan = this.audio.createStereoPanner();
        const right = unit(cross(sub(this.camera.target, this.camera.position), this.camera.up ?? [0, 1, 0]));
        pan.pan.value = clamp(dot(unit(delta), right), -1, 1);
        g.connect(pan);
        pan.connect(this.busNodes.sfx);
      } else g.connect(this.busNodes[music ? "music" : "sfx"]);
      if (music) {
        const now = this.audio.currentTime;
        const duration = Number.isFinite(fade) && fade > 0 ? fade : 0;
        if (duration) {
          g.gain.setValueAtTime(0, now);
          g.gain.linearRampToValueAtTime(volumeGain, now + duration);
        }
        this.music = s;
        this.musicRamp = { gain: g.gain, start: now, end: now + duration, from: 0, to: volumeGain };
        s.onended = () => {
          if (this.music === s) this.music = this.musicRamp = null;
        };
      }
      s.start();
    } catch (error) {
      console.warn(`Audio ${name}: ${error.message}`);
    }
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
    return e.parent && this.entities.has(e.parent)
      ? this.transform(this.entities.get(e.parent), p, seen)
      : p;
  }
  half(e) {
    const c = e.collider;
    if (c.shape === "capsule") {
      const r = c.radius || 0.35,
        hh = c.half_height ?? 0.5;
      return [r, hh + r, r].map((v, i) => v * Math.abs(e.transform.scale[i]));
    }
    return (
      c.half_extents || [c.radius || 0.5, c.radius || 0.5, c.radius || 0.5]
    ).map((v, i) => v * Math.abs(e.transform.scale[i]));
  }
  contact(a, b) {
    const c = a.collider,
      d = b.collider,
      pa = a.transform.position,
      pb = b.transform.position,
      dim = this.scene.scene.mode === "2d" ? 2 : 3,
      ha = this.half(a),
      hb = this.half(b);
    if (d.shape === "plane") {
      const n = d.normal,
        depth =
          dot(sub(pa, pb), n) -
          ha.reduce((s, v, i) => s + Math.abs(n[i]) * v, 0);
      return depth < 0 ? { n, depth: -depth } : null;
    }
    const round = (s) => ["sphere", "circle"].includes(s);
    if (round(c.shape)) {
      const diff = sub(pa, pb);
      let near;
      if (round(d.shape)) {
        const length = Math.hypot(...diff.slice(0, dim)),
          depth = ha[0] + hb[0] - length;
        return depth > 0
          ? { n: length ? mul(diff, 1 / length) : [0, 1, 0], depth }
          : null;
      }
      near = diff.map((v, i) => (i < dim ? clamp(v, -hb[i], hb[i]) : v));
      const delta = sub(diff, near),
        length = Math.hypot(...delta.slice(0, dim));
      if (length > 0)
        return length < ha[0]
          ? { n: mul(delta, 1 / length), depth: ha[0] - length }
          : null;
    }
    const overlaps = ha.map((v, i) => v + hb[i] - Math.abs(pa[i] - pb[i]));
    if (overlaps.slice(0, dim).some((v) => v <= 0)) return null;
    const axis = overlaps.indexOf(Math.min(...overlaps.slice(0, dim))),
      n = [0, 0, 0];
    n[axis] = pa[axis] >= pb[axis] ? 1 : -1;
    return { n, depth: overlaps[axis] };
  }
  step() {
    this.tick++;
    this.hud = [];
    this.hooks.forEach((h) => h.onFixedUpdate?.(this.world, this.dt));
    const bodies = [...this.entities.values()].filter(
        (e) => e.body && e.collider,
      ),
      contacts = new Set();
    for (const a of bodies) {
      if (a.body.body_type === "static") continue;
      if (a.body.body_type === "dynamic")
        a.v = add(
          a.v,
          mul(this.scene.scene.gravity, this.dt * (a.body.gravity_scale ?? 1)),
        );
      a.transform.position = add(a.transform.position, mul(a.v, this.dt));
      if (!a.body.fixed_rotation) {
        if (
          (a.w[0] || a.w[2]) &&
          a.collider.shape === "box" &&
          this.scene.scene.mode === "3d"
        )
          a.restAngles ??= a.transform.rotation_deg;
        a.transform.rotation_deg = add(
          a.transform.rotation_deg,
          mul(a.w, (this.dt * 180) / Math.PI),
        );
      }
      a.v = mul(a.v, 1 / (1 + (a.body.linear_damping || 0) * this.dt));
      a.w = mul(a.w, 1 / (1 + (a.body.angular_damping || 0) * this.dt));
    }
    for (const a of bodies.filter((e) => e.body.body_type === "dynamic"))
      for (const b of bodies) {
        if (
          a === b ||
          !(a.collider.layer & b.collider.mask) ||
          !(b.collider.layer & a.collider.mask)
        )
          continue;
        const hit = this.contact(a, b);
        if (!hit) continue;
        const key = [a.name, b.name].sort().join("\0");
        contacts.add(key);
        const sensor = a.collider.is_sensor || b.collider.is_sensor;
        if (!sensor) {
          a.transform.position = add(
            a.transform.position,
            mul(hit.n, hit.depth + 0.0001),
          );
          const rel = sub(a.v, b.v),
            speed = dot(rel, hit.n);
          if (speed < 0) {
            a.v = sub(
              a.v,
              mul(
                hit.n,
                speed *
                  (1 +
                    Math.max(a.body.restitution || 0, b.body.restitution || 0)),
              ),
            );
            const tangent = sub(rel, mul(hit.n, speed)),
              friction = clamp((a.body.friction ?? 0.5) * this.dt * 9, 0, 0.18);
            a.v = sub(a.v, mul(tangent, friction));
            if (!a.body.fixed_rotation && friction > 0) {
              // A flat support resists spin. Only round shapes roll toward
              // the surface speed. Never add the full slide speed every tick.
              a.w = mul(a.w, 1 - friction);
              if (["circle", "sphere"].includes(a.collider.shape)) {
                const radius = Math.max(this.half(a)[0], 1e-6);
                a.w = add(a.w, mul(cross(hit.n, tangent), friction / radius));
              } else if (a.restAngles && hit.n[1] > 0.999) {
                const tilt = sub(a.transform.rotation_deg, a.restAngles);
                a.w[0] = settleTilt(tilt[0], a.w[0], friction, this.dt);
                a.w[2] = settleTilt(tilt[2], a.w[2], friction, this.dt);
              }
            }
          }
        }
        if (!this.activeContacts.has(key)) {
          const event = {
            tick: this.tick,
            entityA: a.name,
            entityB: b.name,
            normal: vec(hit.n),
            point: vec(a.transform.position),
            isSensor: !!sensor,
          };
          this.hooks.forEach((h) => h.onCollision?.(this.world, event));
        }
      }
    this.activeContacts = contacts;
    for (const p of this.particles) {
      p.life -= this.dt;
      p.v = add(p.v, mul(this.scene.scene.gravity, this.dt * p.gravity));
      p.p = add(p.p, mul(p.v, this.dt));
    }
    this.particles = this.particles.filter((p) => p.life > 0);
    this.shake[1] -= this.dt;
    this.hooks.forEach((h) => h.onAfterFixedUpdate?.(this.world, this.dt));
    this.previousDown = new Set(this.down);
    this.pressed.clear();
    this.released.clear();
    this.delta = { x: 0, y: 0 };
    this.look = { x: 0, y: 0 };
    this.scroll = { x: 0, y: 0 };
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
    const camera = this.camera,
      forward = unit(sub(camera.target, camera.position)),
      right = unit(cross(forward, [0, 1, 0])),
      up = cross(right, forward),
      focal = (height / 2) * focalScale(camera, width / height);
    const offset =
      this.shake[1] > 0
        ? Math.sin(this.tick * 17) * this.shake[0] * height * 0.015
        : 0;
    const project = (p) => {
      if (mode === "2d") {
        const s = height / camera.ortho_height;
        return [
          width / 2 + (p[0] - camera.target[0]) * s + offset,
          height / 2 - (p[1] - camera.target[1]) * s,
          s,
          p[2],
        ];
      }
      const d = sub(p, camera.position),
        z = dot(d, forward);
      if (z < 0.1) return null;
      return [
        width / 2 + (dot(d, right) * focal) / z + offset,
        height / 2 - (dot(d, up) * focal) / z,
        focal / z,
        z,
      ];
    };
    if (this.meshRenderer)
      ctx.drawImage(this.meshRenderer.draw(this, width, height), offset, 0);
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
            const columns = a.columns || 1,
              rows = a.rows || 1,
              frame = a.frame || 0,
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
      if (this.meshRenderer && this.meshes.has(r.mesh)) continue;
      let triangles = this.meshes.get(r.mesh);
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
  }
}

async function boot() {
  const canvas = document.getElementById("viewport"),
    status = document.getElementById("status"),
    restartBtn = document.getElementById("restart"),
    hint = document.querySelector("footer span");
  let player,
    accumulator = 0,
    last = 0,
    runCount = 0;
  async function start(
    url = new URL("scene.json", import.meta.url),
    freshModule = false,
  ) {
    player?.stopMusic();
    if (player?.audio) void player.audio.close();
    const scene = await (await fetchOK(url)).json();
    player = new Player(scene, canvas, new URL("./", import.meta.url));
    await player.load(freshModule ? String(++runCount) : "");
    const isFps = !!scene.camera?.pointer_lock;
    status.textContent = scene.scene.name;
    if (restartBtn)
      restartBtn.textContent = isFps ? "Restart (F8)" : "Restart (R)";
    if (hint)
      hint.textContent = isFps
        ? "Click to lock mouse. WASD move, LMB shoot, RMB aim, R reload, Space jump, C crouch, F8 restart."
        : "Space / click / touch to flap. R to restart.";
    canvas.focus();
    accumulator = 0;
    last = 0;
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
  window.addEventListener("keydown", (e) => {
    if (
      ["Space", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "F8"].includes(
        e.code,
      )
    )
      e.preventDefault();
    player?.unlockAudio();
    key(e.code, true);
    if (e.code === "F8" && !e.repeat) {
      void start(undefined, true).catch(fail);
      return;
    }
    if (e.code === "KeyR" && !e.repeat && !player?.scene?.camera?.pointer_lock) {
      player?.hooks.forEach((h) => h.onInit?.(player.world));
      player?.pressed.clear();
    }
  });
  window.addEventListener("keyup", (e) => key(e.code, false));
  const button = (e) =>
    ["MouseLeft", "MouseMiddle", "MouseRight"][e.button] || "MouseLeft";
  canvas.addEventListener("pointerdown", (e) => {
    e.preventDefault();
    canvas.focus();
    const isFps = !!player?.scene?.camera?.pointer_lock;
    if (isFps && document.pointerLockElement !== canvas) {
      try {
        canvas.requestPointerLock?.();
      } catch {
        // Fallback drag look remains active if pointer lock is unavailable.
      }
    } else if (!isFps) {
      canvas.setPointerCapture(e.pointerId);
    }
    player?.unlockAudio();
    key(button(e), true);
  });
  canvas.addEventListener("pointerup", (e) => key(button(e), false));
  canvas.addEventListener("pointercancel", (e) => key(button(e), false));
  canvas.addEventListener("contextmenu", (e) => e.preventDefault());
  document.addEventListener("mousemove", (e) => {
    if (!player || document.pointerLockElement !== canvas) return;
    player.look.x += e.movementX * 0.002;
    player.look.y += e.movementY * 0.002;
  });
  canvas.addEventListener("pointermove", (e) => {
    if (!player) return;
    const r = canvas.getBoundingClientRect(),
      next = {
        x: (e.clientX - r.left) / r.width,
        y: (e.clientY - r.top) / r.height,
      };
    player.delta = { x: next.x - player.mouse.x, y: next.y - player.mouse.y };
    player.mouse = next;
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
      if (player) player.scroll = { x: e.deltaX, y: e.deltaY };
    },
    { passive: true },
  );
  window.addEventListener("blur", () => {
    player?.down.clear();
    player?.pressed.clear();
    last = 0;
    accumulator = 0;
  });
  restartBtn.onclick = () => {
    player?.unlockAudio();
    if (player?.scene?.camera?.pointer_lock) {
      void start(undefined, true).catch(fail);
    } else {
      player?.hooks.forEach((h) => h.onInit?.(player.world));
      canvas.focus();
    }
  };
  await start();
  function frame(now) {
    try {
      accumulator += last ? Math.min(0.1, (now - last) / 1000) : 0;
      last = now;
      while (accumulator >= player.dt) {
        player.step();
        accumulator -= player.dt;
      }
      player.render();
      if (player.nextScene) {
        const url = player.nextScene;
        player.nextScene = null;
        void start(url)
          .then(() => requestAnimationFrame(frame))
          .catch(fail);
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

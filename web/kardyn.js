const PRESETS = {
  arena3d: `[scene]
name = "web-spotlight-arena"
mode = "3d"
gravity = [0.0, -9.81, 0.0]
fixed_dt = 0.016666668
seed = 2026
background = [0.04, 0.06, 0.12, 1.0]

[camera]
position = [0.0, 5.5, 10.5]
target = [0.0, 1.0, 0.0]
fov_deg = 48.0

[lighting]
sky_top = [0.04, 0.08, 0.22]
sky_horizon = [0.34, 0.17, 0.22]
direction = [-0.45, -0.82, -0.35]

[post_process]
bloom_intensity = 0.65
tonemap = true
fog_start = 9.0
fog_end = 26.0

[[lights]]
name = "spot_crimson"
position = [-3.2, 3.0, -1.6]
direction = [0.52, -0.58, 0.62]
cone_deg = 26.0
color = [1.0, 0.26, 0.22]
intensity = 2.8
range = 12.0

[[lights]]
name = "spot_cyan"
position = [3.2, 3.0, -1.6]
direction = [-0.52, -0.58, 0.62]
cone_deg = 26.0
color = [0.22, 0.85, 1.0]
intensity = 2.6
range = 12.0

[[entities]]
name = "deck"
[entities.transform]
position = [0.0, -0.25, 0.0]
[entities.render]
primitive = "box"
size = [10.0, 0.5, 8.0]
color = [0.16, 0.20, 0.28, 1.0]
metallic = 0.7
roughness = 0.28

[[entities]]
name = "turret_left"
[entities.transform]
position = [-3.2, 1.1, -1.6]
[entities.render]
primitive = "box"
size = [1.1, 2.2, 1.1]
color = [0.85, 0.32, 0.28, 1.0]

[[entities]]
name = "turret_right"
[entities.transform]
position = [3.2, 1.1, -1.6]
[entities.render]
primitive = "box"
size = [1.1, 2.2, 1.1]
color = [0.24, 0.78, 0.96, 1.0]

[[entities]]
name = "runner"
[entities.transform]
position = [0.0, 0.9, 1.8]
[entities.render]
primitive = "sphere"
size = [1.2, 1.2, 1.2]
color = [0.98, 0.80, 0.34, 1.0]

[[entities]]
name = "barrier_mid"
[entities.transform]
position = [0.0, 0.65, -0.6]
[entities.render]
primitive = "box"
size = [2.6, 1.3, 0.7]
color = [0.32, 0.42, 0.56, 1.0]
`,
  platformer2d: `[scene]
name = "web-tilemap-2d"
mode = "2d"
gravity = [0.0, -24.0, 0.0]
fixed_dt = 0.016666668
seed = 1337
background = [0.07, 0.11, 0.19, 1.0]

[camera]
ortho_height = 9.0
target = [0.0, 1.0, 0.0]

[[tilemaps]]
name = "ground"
tile_size = 1.0
origin = [-5.0, -2.5]
width = 10
height = 5
solid_tiles = [1, 2]
tiles = [
  0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
  0, 0, 0, 2, 2, 2, 0, 0, 0, 0,
  0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
  2, 2, 0, 0, 0, 0, 0, 0, 2, 2,
  1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
]

[tilemaps.palette]
"1" = [0.28, 0.42, 0.62, 1.0]
"2" = [0.42, 0.58, 0.78, 1.0]

[[entities]]
name = "hero"
[entities.transform]
position = [-2.5, 0.8, 0.0]
[entities.render]
primitive = "box"
size = [0.85, 1.2, 1.0]
color = [0.28, 0.84, 0.98, 1.0]

[[entities]]
name = "coin_a"
[entities.transform]
position = [0.0, 2.2, 0.0]
[entities.render]
primitive = "circle"
size = [0.65, 0.65, 1.0]
color = [0.99, 0.82, 0.25, 1.0]

[[entities]]
name = "coin_b"
[entities.transform]
position = [3.5, 0.5, 0.0]
[entities.render]
primitive = "circle"
size = [0.65, 0.65, 1.0]
color = [0.99, 0.82, 0.25, 1.0]
`
};

const decoder = new TextDecoder();
const encoder = new TextEncoder();

let wasm = null;
let audioCtx = null;
let currentScene = null;
let orbitYaw = 0.35;
let orbitPitch = 0.36;
let animTime = 0;

function readUtf8(ptr, len) {
  if (!ptr || len <= 0) return "";
  return decoder.decode(new Uint8Array(wasm.memory.buffer, ptr, len));
}

async function loadKardynWasm(url = "./kardyn_wasm.wasm") {
  const response = await fetch(url);
  if (!response.ok) {
    throw new Error(`HTTP ${response.status} loading ${url}. Run ./scripts/build-web.sh first.`);
  }
  let instance;
  if (WebAssembly.instantiateStreaming) {
    try {
      ({ instance } = await WebAssembly.instantiateStreaming(response.clone(), {}));
    } catch {
      const bytes = await response.arrayBuffer();
      ({ instance } = await WebAssembly.instantiate(bytes, {}));
    }
  } else {
    const bytes = await response.arrayBuffer();
    ({ instance } = await WebAssembly.instantiate(bytes, {}));
  }
  return instance.exports;
}

function parseSceneToml(tomlText) {
  const bytes = encoder.encode(tomlText);
  const ptr = wasm.kardyn_alloc(bytes.length);
  if (!ptr) {
    return { ok: false, error: "failed to allocate WASM input buffer" };
  }
  try {
    new Uint8Array(wasm.memory.buffer, ptr, bytes.length).set(bytes);
    const outLen = wasm.kardyn_parse_scene_toml_json(ptr, bytes.length);
    if (outLen < 0) {
      const err = readUtf8(wasm.kardyn_error_ptr(), wasm.kardyn_error_len());
      return { ok: false, error: err || "scene validation failed" };
    }
    const json = readUtf8(wasm.kardyn_result_ptr(), wasm.kardyn_result_len());
    return { ok: true, scene: JSON.parse(json) };
  } finally {
    wasm.kardyn_free(ptr, bytes.length);
  }
}

function playStereoTone(freqHz, pan, durationSecs = 0.24) {
  if (!wasm) return;
  if (!audioCtx) {
    const AudioContextCtor = window.AudioContext || window.webkitAudioContext;
    if (!AudioContextCtor) return;
    audioCtx = new AudioContextCtor();
  }
  if (audioCtx.state === "suspended") {
    audioCtx.resume();
  }
  const sampleRate = Math.round(audioCtx.sampleRate || 44100);
  const frames = wasm.kardyn_mix_stereo_tone_f32(freqHz, pan, durationSecs, sampleRate);
  if (frames <= 0) return;

  const pcmPtr = wasm.kardyn_pcm_ptr();
  const interleaved = new Float32Array(wasm.memory.buffer, pcmPtr, frames * 2);
  const buffer = audioCtx.createBuffer(2, frames, sampleRate);
  const chL = buffer.getChannelData(0);
  const chR = buffer.getChannelData(1);
  for (let i = 0; i < frames; i++) {
    chL[i] = interleaved[i * 2];
    chR[i] = interleaved[i * 2 + 1];
  }
  const source = audioCtx.createBufferSource();
  source.buffer = buffer;
  source.connect(audioCtx.destination);
  source.start();
}

function rgbaCss(col, alphaScale = 1.0) {
  const c = col || [0.8, 0.85, 0.92, 1.0];
  const r = Math.round(Math.max(0, Math.min(1, c[0])) * 255);
  const g = Math.round(Math.max(0, Math.min(1, c[1])) * 255);
  const b = Math.round(Math.max(0, Math.min(1, c[2])) * 255);
  const a = Math.max(0, Math.min(1, (c[3] ?? 1.0) * alphaScale));
  return `rgba(${r}, ${g}, ${b}, ${a.toFixed(3)})`;
}

function drawBackground(ctx, w, h, scene) {
  const lighting = scene.lighting || {};
  if (lighting.sky_top && lighting.sky_horizon) {
    const grad = ctx.createLinearGradient(0, 0, 0, h);
    grad.addColorStop(0, rgbaCss([...lighting.sky_top, 1.0]));
    grad.addColorStop(0.75, rgbaCss([...lighting.sky_horizon, 1.0]));
    grad.addColorStop(1, rgbaCss(scene.scene.background || [0.05, 0.07, 0.12, 1.0]));
    ctx.fillStyle = grad;
  } else {
    ctx.fillStyle = rgbaCss(scene.scene.background || [0.07, 0.1, 0.16, 1.0]);
  }
  ctx.fillRect(0, 0, w, h);
}

function render2D(ctx, w, h, scene) {
  const cam = scene.camera || {};
  const orthoH = cam.ortho_height || 10.0;
  const target = cam.target || [0, 0, 0];
  const ppu = h / orthoH;
  const toScreen = (x, y) => [
    w * 0.5 + (x - target[0]) * ppu,
    h * 0.5 - (y - target[1]) * ppu,
  ];

  for (const tm of scene.tilemaps || []) {
    const ts = tm.tile_size || 1.0;
    const origin = tm.origin || [0, 0];
    const width = tm.width || 0;
    const height = tm.height || 0;
    const tiles = tm.tiles || [];
    const palette = tm.palette || {};
    ctx.strokeStyle = "rgba(180, 210, 245, 0.35)";
    for (let r = 0; r < height; r++) {
      const worldY = origin[1] + (height - 1 - r) * ts;
      for (let c = 0; c < width; c++) {
        const id = tiles[r * width + c] || 0;
        if (id === 0) continue;
        const col = palette[String(id)] || [0.33, 0.45, 0.60, 0.9];
        ctx.fillStyle = rgbaCss(col);
        const worldX = origin[0] + c * ts;
        const [sx, sy] = toScreen(worldX, worldY + ts);
        ctx.fillRect(sx, sy, ts * ppu, ts * ppu);
        ctx.strokeRect(sx, sy, ts * ppu, ts * ppu);
      }
    }
  }

  for (const ent of scene.entities || []) {
    const pos = ent.transform?.position || [0, 0, 0];
    const render = ent.render || {};
    const size = render.size || [1, 1, 1];
    const [sx, sy] = toScreen(pos[0], pos[1]);
    ctx.fillStyle = rgbaCss(render.color);
    ctx.strokeStyle = "rgba(255,255,255,0.45)";
    ctx.lineWidth = 1.5;
    if (render.primitive === "circle" || render.primitive === "sphere") {
      ctx.beginPath();
      ctx.arc(sx, sy, size[0] * 0.5 * ppu, 0, Math.PI * 2);
      ctx.fill();
      ctx.stroke();
    } else {
      const rw = size[0] * ppu;
      const rh = size[1] * ppu;
      ctx.fillRect(sx - rw * 0.5, sy - rh * 0.5, rw, rh);
      ctx.strokeRect(sx - rw * 0.5, sy - rh * 0.5, rw, rh);
    }
    ctx.fillStyle = "rgba(235, 245, 255, 0.9)";
    ctx.font = "11px ui-monospace, monospace";
    ctx.fillText(ent.name, sx - 18, sy - size[1] * 0.5 * ppu - 5);
  }
}

function render3D(ctx, w, h, scene) {
  const cam = scene.camera || {};
  const target = cam.target || [0, 0.8, 0];
  const basePos = cam.position || [0, 5, 10];
  const dx0 = basePos[0] - target[0];
  const dy0 = basePos[1] - target[1];
  const dz0 = basePos[2] - target[2];
  const radius = Math.max(3.0, Math.hypot(dx0, dy0, dz0));

  const eye = [
    target[0] + Math.sin(orbitYaw) * Math.cos(orbitPitch) * radius,
    target[1] + Math.sin(orbitPitch) * radius,
    target[2] + Math.cos(orbitYaw) * Math.cos(orbitPitch) * radius,
  ];
  const fwd = normalize([target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]]);
  const right = normalize(cross(fwd, [0, 1, 0]));
  const up = cross(right, fwd);
  const focal = (h * 0.5) / Math.tan(((cam.fov_deg || 48) * Math.PI) / 360);

  function project(p) {
    const rel = [p[0] - eye[0], p[1] - eye[1], p[2] - eye[2]];
    const z = dot(rel, fwd);
    if (z <= 0.15) return null;
    const x = dot(rel, right);
    const y = dot(rel, up);
    return [w * 0.5 + (x * focal) / z, h * 0.5 - (y * focal) / z, z];
  }

  // Draw reference ground grid
  ctx.strokeStyle = "rgba(130, 165, 215, 0.16)";
  ctx.lineWidth = 1;
  for (let i = -6; i <= 6; i++) {
    const a = project([i, 0, -6]);
    const b = project([i, 0, 6]);
    if (a && b) {
      ctx.beginPath();
      ctx.moveTo(a[0], a[1]);
      ctx.lineTo(b[0], b[1]);
      ctx.stroke();
    }
    const c = project([-6, 0, i]);
    const d = project([6, 0, i]);
    if (c && d) {
      ctx.beginPath();
      ctx.moveTo(c[0], c[1]);
      ctx.lineTo(d[0], d[1]);
      ctx.stroke();
    }
  }

  // Sort entities back-to-front by camera depth
  const sorted = [...(scene.entities || [])]
    .map((ent) => {
      const p = ent.transform?.position || [0, 0, 0];
      const proj = project(p);
      return { ent, proj };
    })
    .filter((item) => item.proj !== null)
    .sort((a, b) => b.proj[2] - a.proj[2]);

  for (const { ent, proj } of sorted) {
    const pos = ent.transform?.position || [0, 0, 0];
    const render = ent.render || {};
    const size = render.size || [1, 1, 1];
    const fill = rgbaCss(render.color, 0.82);

    if (render.primitive === "sphere" || render.primitive === "circle") {
      const rPx = Math.max(4, ((size[0] * 0.5) * focal) / proj[2]);
      ctx.fillStyle = fill;
      ctx.strokeStyle = "rgba(255,255,255,0.65)";
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      ctx.arc(proj[0], proj[1], rPx, 0, Math.PI * 2);
      ctx.fill();
      ctx.stroke();
    } else {
      const hx = size[0] * 0.5;
      const hy = size[1] * 0.5;
      const hz = size[2] * 0.5;
      const corners = [
        [-hx, -hy, -hz], [hx, -hy, -hz], [hx, hy, -hz], [-hx, hy, -hz],
        [-hx, -hy, hz], [hx, -hy, hz], [hx, hy, hz], [-hx, hy, hz],
      ].map(([cx, cy, cz]) => project([pos[0] + cx, pos[1] + cy, pos[2] + cz]));
      if (corners.every(Boolean)) {
        const faces = [
          [0, 1, 2, 3], [4, 5, 6, 7], [0, 1, 5, 4],
          [2, 3, 7, 6], [1, 2, 6, 5], [0, 3, 7, 4],
        ];
        ctx.fillStyle = fill;
        ctx.strokeStyle = "rgba(230, 240, 255, 0.48)";
        ctx.lineWidth = 1.1;
        for (const f of faces) {
          ctx.beginPath();
          ctx.moveTo(corners[f[0]][0], corners[f[0]][1]);
          for (let k = 1; k < 4; k++) {
            ctx.lineTo(corners[f[k]][0], corners[f[k]][1]);
          }
          ctx.closePath();
          ctx.fill();
          ctx.stroke();
        }
      }
    }
    ctx.fillStyle = "rgba(240, 248, 255, 0.9)";
    ctx.font = "11px ui-monospace, monospace";
    ctx.fillText(ent.name, proj[0] + 6, proj[1] - 6);
  }

  // Visualize point lights and spotlight cones
  for (const light of scene.lights || []) {
    const p = light.position || [0, 2, 0];
    const src = project(p);
    if (!src) continue;
    const col = light.color || [1, 0.9, 0.6];
    ctx.fillStyle = rgbaCss([...col, 0.95]);
    ctx.beginPath();
    ctx.arc(src[0], src[1], 5, 0, Math.PI * 2);
    ctx.fill();

    if (light.direction) {
      const sway = Math.sin(animTime * 1.4) * 0.22;
      const d = normalize([
        light.direction[0] + sway,
        light.direction[1],
        light.direction[2],
      ]);
      const reach = Math.min(light.range || 8, 7.5);
      const tip = project([p[0] + d[0] * reach, p[1] + d[1] * reach, p[2] + d[2] * reach]);
      if (tip) {
        ctx.strokeStyle = rgbaCss([...col, 0.78]);
        ctx.lineWidth = 2;
        ctx.beginPath();
        ctx.moveTo(src[0], src[1]);
        ctx.lineTo(tip[0], tip[1]);
        ctx.stroke();
      }
    }
  }
}

function dot(a, b) {
  return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}
function cross(a, b) {
  return [
    a[1] * b[2] - a[2] * b[1],
    a[2] * b[0] - a[0] * b[2],
    a[0] * b[1] - a[1] * b[0],
  ];
}
function normalize(v) {
  const len = Math.hypot(v[0], v[1], v[2]) || 1;
  return [v[0] / len, v[1] / len, v[2] / len];
}

async function boot() {
  const metaEl = document.getElementById("engine-meta");
  const statusEl = document.getElementById("status-box");
  const editorEl = document.getElementById("scene-editor");
  const presetEl = document.getElementById("preset-select");
  const canvas = document.getElementById("viewport");
  const ctx = canvas.getContext("2d");

  editorEl.value = PRESETS.arena3d;

  try {
    wasm = await loadKardynWasm();
    const version = readUtf8(wasm.kardyn_version_ptr(), wasm.kardyn_version_len());
    const rngCheck = wasm.kardyn_rng_u32(2026n, 10) >>> 0;
    metaEl.textContent = `kardyn-wasm v${version} | deterministic rng(2026,10)=${rngCheck}`;
  } catch (err) {
    statusEl.className = "status err";
    statusEl.textContent = String(err);
    metaEl.textContent = "kardyn_wasm.wasm unavailable";
    return;
  }

  function applyScene() {
    const res = parseSceneToml(editorEl.value);
    if (!res.ok) {
      statusEl.className = "status err";
      statusEl.textContent = `Schema error: ${res.error}`;
      return;
    }
    currentScene = res.scene;
    const s = currentScene.scene;
    const seed = Number(s.seed || 0) & 0xffffffff;
    const sampleRng = wasm.kardyn_rng_u32(BigInt(seed), 1) >>> 0;
    statusEl.className = "status ok";
    statusEl.textContent =
      `VALID "${s.name}" (${s.mode}) | entities=${currentScene.entities.length} ` +
      `lights=${(currentScene.lights || []).length} tilemaps=${(currentScene.tilemaps || []).length} | ` +
      `rng[0]=${sampleRng}`;
  }

  document.getElementById("btn-apply").addEventListener("click", applyScene);
  document.getElementById("btn-reset").addEventListener("click", () => {
    orbitYaw = 0.35;
    orbitPitch = 0.36;
  });
  document.getElementById("btn-audio-l").addEventListener("click", () => playStereoTone(392.0, -1.0));
  document.getElementById("btn-audio-c").addEventListener("click", () => playStereoTone(523.25, 0.0));
  document.getElementById("btn-audio-r").addEventListener("click", () => playStereoTone(659.25, 1.0));
  presetEl.addEventListener("change", () => {
    editorEl.value = PRESETS[presetEl.value] || PRESETS.arena3d;
    applyScene();
  });

  let dragging = false;
  let lastX = 0;
  let lastY = 0;
  canvas.addEventListener("pointerdown", (e) => {
    dragging = true;
    lastX = e.clientX;
    lastY = e.clientY;
    canvas.setPointerCapture(e.pointerId);
  });
  canvas.addEventListener("pointermove", (e) => {
    if (!dragging) return;
    orbitYaw -= (e.clientX - lastX) * 0.008;
    orbitPitch = Math.max(0.08, Math.min(1.35, orbitPitch + (e.clientY - lastY) * 0.008));
    lastX = e.clientX;
    lastY = e.clientY;
  });
  canvas.addEventListener("pointerup", () => {
    dragging = false;
  });

  applyScene();

  function frame(ts) {
    animTime = ts * 0.001;
    if (currentScene) {
      drawBackground(ctx, canvas.width, canvas.height, currentScene);
      if (currentScene.scene.mode === "2d") {
        render2D(ctx, canvas.width, canvas.height, currentScene);
      } else {
        render3D(ctx, canvas.width, canvas.height, currentScene);
      }
    }
    requestAnimationFrame(frame);
  }
  requestAnimationFrame(frame);
}

boot();

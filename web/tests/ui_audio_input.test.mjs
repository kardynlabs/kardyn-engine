import test from "node:test";
import assert from "node:assert/strict";
import {
  createMenuSystem,
  createAudioMixer,
  createInputSystem,
  createUiAudioInput,
} from "../ui_audio_input.mjs";

const player = () => ({
  down: new Set(),
  previousDown: new Set(),
  pressed: new Set(),
  released: new Set(),
  mouse: { x: 0.5, y: 0.5 },
  scroll: { x: 0, y: 0 },
  delta: { x: 0, y: 0 },
  look: { x: 0, y: 0 },
  clips: new Map(),
  camera: { position: [0, 0, 0], target: [0, 0, -1] },
});
const settings = () => ({
  width: 440,
  height: 480,
  pause: true,
  root: {
    kind: "panel",
    theme: "dark",
    child: {
      kind: "flex",
      gap: 8,
      weights: [4, 2, 7, 7, 7, 5, 5, 5],
      children: [
        { kind: "label", text: "Soundcheck", size: 30 },
        { kind: "label", text: "Adjust a level to preview", size: 14 },
        ...["master", "music", "sfx"].map((id, i) => ({
          kind: "slider",
          id,
          text: id,
          value: [80, 60, 70][i],
          step: 5,
        })),
        { kind: "toggle", id: "preview", text: "Preview", value: true },
        {
          kind: "choice",
          id: "tone",
          text: "Tone",
          value: "chime",
          options: [
            { value: "chime", text: "Chime" },
            { value: "bass", text: "Bass" },
          ],
        },
        {
          kind: "grid",
          columns: 3,
          gap: 8,
          children: ["apply", "reset", "cancel"].map((id) => ({ kind: "button", id, text: id })),
        },
      ],
    },
  },
});
const inputMenu = () => ({
  width: 440,
  height: 420,
  pause: true,
  root: {
    kind: "panel",
    theme: "contrast",
    child: {
      kind: "flex",
      gap: 10,
      weights: [4, 2, 23, 5],
      children: [
        { kind: "label", text: "Listener profile", size: 28 },
        { kind: "label", text: "Tab to move", size: 14 },
        {
          kind: "scroll",
          height: 352,
          child: {
            kind: "flex",
            gap: 8,
            children: [
              { kind: "input", id: "name", text: "Name", value: "", maxLength: 10 },
              {
                kind: "choice",
                id: "language",
                text: "Language",
                value: "en",
                options: [
                  { value: "en", text: "English" },
                  { value: "es", text: "Español" },
                ],
              },
              ...["contrast", "motion", "captions", "large"].map((id) => ({
                kind: "toggle",
                id,
                text: id,
                value: false,
                onText: "Yes",
                offText: "No",
              })),
            ],
          },
        },
        {
          kind: "grid",
          columns: 2,
          gap: 8,
          children: ["apply", "cancel"].map((id) => ({ kind: "button", id, text: id })),
        },
      ],
    },
  },
});
const center = (r) => [r.x + r.w / 2, r.y + r.h / 2];
const click = (menu, id) => {
  menu.focus(id);
  const item = menu.layout(1280, 720).items.find((i) => i.widget.id === id);
  menu.handlePointer("down", ...center(item.clip));
  menu.handlePointer("up", ...center(item.clip));
};

for (const [width, height] of [
  [1280, 720],
  [390, 844],
  [844, 390],
]) {
  for (const dpi of [1, 2, 3]) {
    test(`Soundcheck layout, safe areas and hit targets ${width}x${height} @${dpi}`, () => {
      const menu = createMenuSystem();
      assert.ok(menu.setMenu(settings()));
      const safe = { top: 24, right: 12, bottom: 20, left: 12 };
      const frame = menu.layout(width * dpi, height * dpi, safe, dpi),
        b = frame.bounds;
      assert.ok(b.x >= safe.left * dpi && b.y >= safe.top * dpi);
      assert.ok(b.x + b.w <= (width - safe.right) * dpi);
      assert.ok(b.y + b.h <= (height - safe.bottom) * dpi);
      const controls = frame.items.filter((i) => i.widget.id);
      assert.equal(controls.length, 8);
      for (const item of controls) {
        assert.ok(item.bounds.w > 0 && item.bounds.h > 0);
        assert.equal(menu.hitTest(...center(item.clip))?.widget.id, item.widget.id);
      }
      assert.equal(menu.hitTest(b.x - 1, b.y - 1), null);
      menu.handlePointer("down", ...center(controls.find((i) => i.widget.id === "apply").clip));
      assert.deepEqual(menu.menuAction(), { kind: "press", id: "apply" });
    });
  }
}

test("menu actions are exact unions, readable throughout tick, and state is retained", () => {
  const menu = createMenuSystem();
  assert.ok(menu.setMenu(settings()));
  assert.equal(menu.isPaused(), true);
  assert.equal(menu.focusedId(), "master");
  menu.handleKey("ArrowRight");
  assert.deepEqual(menu.menuAction(), { kind: "change", id: "master", value: 85 });
  assert.deepEqual(menu.menuAction(), { kind: "change", id: "master", value: 85 });
  menu.handleKey("ArrowLeft");
  assert.equal(menu.menuAction().value, 80);
  menu.handleKey("Tab");
  assert.equal(menu.focusedId(), "music");
  menu.handleKey("Tab", { shiftKey: true });
  assert.equal(menu.focusedId(), "master");
  menu.handleKey("ArrowUp");
  assert.equal(menu.focusedId(), "cancel");
  menu.handleKey("ArrowDown");
  assert.equal(menu.focusedId(), "master");
  menu.focus("preview");
  menu.handleKey("Space");
  assert.deepEqual(menu.menuAction(), { kind: "toggle", id: "preview", value: false });
  menu.handleKey("ArrowRight");
  assert.equal(menu.menuAction().value, true);
  menu.focus("tone");
  menu.handleKey("Enter");
  assert.deepEqual(menu.menuAction(), { kind: "select", id: "tone", value: "bass" });
  menu.handleKey("ArrowLeft");
  assert.equal(menu.menuAction().value, "chime");
  menu.focus("apply");
  menu.handleKey("NumpadEnter");
  assert.deepEqual(menu.menuAction(), { kind: "press", id: "apply" });
  for (const id of ["apply", "reset", "cancel"]) {
    click(menu, id);
    assert.deepEqual(menu.menuAction(), { kind: "press", id });
  }
  menu.step();
  assert.equal(menu.menuAction(), null);
  assert.ok(menu.setMenu(null));
  assert.equal(menu.isPaused(), false);
  assert.equal(menu.isOpen(), false);
});

test("slider dragging clamps endpoints and continues outside hit targets until release", () => {
  const menu = createMenuSystem();
  menu.setMenu(settings());
  const layout = menu.layout(390, 844),
    item = layout.items.find((i) => i.widget.id === "sfx");
  const [x, y] = center(item.bounds);
  menu.handlePointer("down", x, y);
  assert.deepEqual(menu.menuAction(), { kind: "change", id: "sfx", value: 50 });
  menu.handlePointer("move", -100, y);
  assert.equal(menu.menuAction().value, 0);
  menu.handlePointer("move", 10000, y);
  assert.equal(menu.menuAction().value, 100);
  menu.handlePointer("cancel", x, y);
  menu.step();
  menu.handlePointer("move", x, y);
  assert.equal(menu.menuAction(), null);
});

test("scroll clipping, wheel scrolling and keyboard reveal across mobile orientations", () => {
  for (const [w, h] of [
    [1280, 720],
    [390, 844],
    [844, 390],
  ]) {
    const menu = createMenuSystem();
    menu.setMenu(inputMenu());
    let frame = menu.layout(w, h),
      scroll = frame.scrolls[0];
    assert.ok(scroll.max > 0);
    const hidden = frame.items.find((i) => i.widget.id === "large");
    assert.ok(hidden.clip.h < hidden.bounds.h);
    assert.ok(menu.handleWheel(...center(scroll.clip), 10000));
    frame = menu.layout(w, h);
    assert.equal(frame.scrolls[0].offset, frame.scrolls[0].max);
    menu.focus("name");
    frame = menu.layout(w, h);
    const name = frame.items.find((i) => i.widget.id === "name");
    assert.ok(name.clip.h > 0);
    assert.equal(menu.hitTest(...center(name.clip))?.widget.id, "name");
    menu.focus("large");
    frame = menu.layout(w, h);
    const large = frame.items.find((i) => i.widget.id === "large");
    assert.ok(large.clip.h > 0);
    assert.equal(menu.hitTest(...center(large.clip))?.widget.id, "large");
  }
});

test("text commits, Unicode caret editing, maxLength, backspace and submit", () => {
  const menu = createMenuSystem();
  menu.setMenu(inputMenu());
  assert.equal(menu.isEditing(), true);
  menu.editText("Eva😀\n");
  assert.deepEqual(menu.menuAction(), { kind: "edit", id: "name", value: "Eva😀" });
  menu.handleKey("ArrowLeft");
  menu.editText("é");
  assert.equal(menu.menuAction().value, "Evaé😀");
  menu.handleKey("Backspace");
  assert.equal(menu.menuAction().value, "Eva😀");
  menu.handleKey("Delete");
  assert.equal(menu.menuAction().value, "Eva");
  menu.handleKey("Home");
  menu.editText("Hi ");
  assert.equal(menu.menuAction().value, "Hi Eva");
  menu.handleKey("End");
  menu.applyTextInput("123456789");
  menu.step();
  assert.deepEqual(menu.menuAction(), { kind: "edit", id: "name", value: "Hi Eva1234" });
  menu.handleKey("Enter");
  assert.deepEqual(menu.menuAction(), { kind: "submit", id: "name", value: "Hi Eva1234" });
  menu.handleKey("Tab");
  assert.equal(menu.isEditing(), false);
});

test("menu validation is atomic; disabled panels exclude focus and hit testing", () => {
  const menu = createMenuSystem();
  menu.setMenu(settings());
  const before = menu.getSpec();
  for (const bad of [
    {},
    { ...settings(), width: NaN },
    { ...settings(), root: { kind: "slider", id: "x", text: "", value: 500 } },
    {
      ...settings(),
      root: { kind: "flex", weights: [0], children: [{ kind: "button", id: "x", text: "" }] },
    },
    {
      ...settings(),
      root: { kind: "grid", columns: 2, children: [{ kind: "button", id: "x", text: "" }] },
    },
    { ...settings(), root: { kind: "input", id: "x", text: "", value: "\n" } },
    { ...settings(), root: { kind: "choice", id: "x", text: "", value: "x", options: [] } },
  ]) {
    assert.equal(menu.setMenu(bad), false);
    assert.deepEqual(menu.getSpec(), before);
  }
  menu.setMenu({
    width: 400,
    height: 300,
    root: {
      kind: "flex",
      row: true,
      children: [
        {
          kind: "panel",
          theme: "light",
          disabled: true,
          child: { kind: "button", id: "locked", text: "Locked" },
        },
        { kind: "button", id: "ok", text: "OK" },
      ],
    },
  });
  const frame = menu.layout(800, 600);
  assert.equal(menu.focusedId(), "ok");
  const locked = frame.items.find((i) => i.widget.id === "locked");
  assert.equal(menu.hitTest(...center(locked.clip)), null);
  assert.equal(menu.focus("locked"), false);
  menu.handleKey("ArrowRight");
  assert.equal(menu.focusedId(), "ok");
});

test("renderer isolates canvas state and clips every leaf at all viewport sizes", () => {
  for (const [width, height] of [
    [1280, 720],
    [390, 844],
    [844, 390],
  ]) {
    let depth = 0,
      clips = 0,
      texts = 0;
    const ctx = {
      save() {
        depth++;
      },
      restore() {
        depth--;
      },
      clip() {
        clips++;
      },
      fillText() {
        texts++;
      },
      beginPath() {},
      rect() {},
      fillRect() {},
      strokeRect() {},
    };
    const menu = createMenuSystem();
    menu.setMenu(inputMenu());
    menu.renderMenu(ctx, width, height, { top: 20 });
    assert.equal(depth, 0);
    assert.ok(clips >= 7);
    assert.ok(texts >= 7);
    menu.setMenu(null);
    menu.renderMenu(ctx, width, height);
    assert.equal(depth, 0);
  }
});

function audioMock() {
  const nodes = [],
    calls = [];
  const param = (value) => ({
    value,
    cancelScheduledValues(t) {
      calls.push(["cancel", t]);
    },
    setValueAtTime(v, t) {
      calls.push(["set", v, t]);
    },
    linearRampToValueAtTime(v, t) {
      calls.push(["ramp", v, t]);
    },
    setValueCurveAtTime(v, t, d) {
      calls.push(["curve", Array.from(v), t, d]);
    },
  });
  function node(kind, extra = {}) {
    const n = {
      kind,
      connections: [],
      connect(...args) {
        this.connections.push(args);
      },
      disconnect() {},
      ...extra,
    };
    nodes.push(n);
    return n;
  }
  const ctx = {
    currentTime: 2,
    destination: node("destination"),
    resume() {
      return Promise.resolve();
    },
    createGain: () => node("gain", { gain: param(1) }),
    createBiquadFilter: () => node("filter", { frequency: param(350), Q: param(1) }),
    createDelay: () => node("delay", { delayTime: param(0) }),
    createChannelMerger: () => node("merger"),
    createChannelSplitter: () => node("splitter"),
    createStereoPanner: () => node("pan", { pan: param(0) }),
    sampleRate: 48000,
    createBuffer(channels, length, sampleRate) {
      const data = Array.from({ length: channels }, () => new Float32Array(length));
      return {
        numberOfChannels: channels,
        length,
        sampleRate,
        duration: length / sampleRate,
        getChannelData: (channel) => data[channel],
      };
    },
    createBufferSource: () =>
      node("source", {
        playbackRate: param(1),
        start(...args) {
          this.started = args;
        },
        stop(t) {
          calls.push(["stop", t]);
          this.stopTime = t;
        },
      }),
    decodeAudioData: async () => ({ duration: 20 }),
  };
  const p = player();
  p.audio = ctx;
  p.clips.set("chime", { buffer: { duration: 20 }, gain: 0.3 });
  p.clips.set("bass", { buffer: { duration: 30 }, gain: 0.25 });
  return { p, ctx, nodes, calls };
}

test("six bus volumes, filters and aux state validate atomically without Web Audio", () => {
  const audio = createAudioMixer(player());
  for (const bus of ["master", "sfx", "music", "ambience", "voice", "ui"]) {
    assert.ok(audio.setAudioBusVolume(bus, 5));
    assert.equal(audio.getAudioBusVolume(bus), 2);
    assert.ok(audio.setAudioBusVolume(bus, -1));
    assert.equal(audio.getAudioBusVolume(bus), 0);
    assert.equal(audio.setAudioBusVolume(bus, NaN), false);
    assert.equal(audio.setAudioBusVolume(bus, 1, -1), false);
    for (const mode of ["lowPass", "highPass", "bandPass"]) {
      assert.ok(
        audio.setAudioBusFilter(bus, { mode, cutoffHz: 800, q: 2, mix: 0.5, fadeSeconds: 1 }),
      );
      const before = audio.getAudioBusFilter(bus);
      for (const bad of [
        { mode: "unknown" },
        { mode, cutoffHz: 19 },
        { mode, cutoffHz: 20001 },
        { mode, cutoffHz: 800, q: 11 },
        { mode, cutoffHz: 800, mix: -1 },
        { mode, cutoffHz: 800, fadeSeconds: Infinity },
      ]) {
        assert.equal(audio.setAudioBusFilter(bus, bad), false);
        assert.deepEqual(audio.getAudioBusFilter(bus), before);
      }
    }
    assert.ok(audio.setAudioBusFilter(bus, null));
    assert.equal(audio.getAudioBusFilter(bus).mode, "off");
  }
  assert.equal(audio.setAudioBusVolume("other", 1), false);
  assert.equal(audio.setAudioBusFilter("other", null), false);
  assert.deepEqual(audio.getAudioBusFilter("constructor"), { mode: "off" });
  assert.equal(audio.getAudioBusSend("constructor"), 0);
  assert.equal(
    audio.setAudioBusFilter("music", { mode: "lowPass", cutoffHz: 1000, q: null }),
    false,
  );
  assert.equal(audio.setAudioAuxEffect({ mode: "room", feedback: null }), false);
  assert.equal(audio.setAudioBusSend("master", 1), false);
  for (const bus of ["sfx", "music", "ambience", "voice", "ui"]) {
    assert.ok(audio.setAudioBusSend(bus, 0.5, 2));
    assert.equal(audio.getAudioBusSend(bus), 0.5);
    for (const level of [-1, 2, NaN]) assert.equal(audio.setAudioBusSend(bus, level), false);
    assert.equal(audio.getAudioBusSend(bus), 0.5);
  }
  for (const mode of ["delay", "room"]) {
    assert.ok(audio.setAudioAuxEffect({ mode }));
    const before = audio.getAudioAuxEffect();
    for (const bad of [
      { mode, feedback: 0.9 },
      { mode, dampingHz: 100 },
      { mode, returnGain: 2 },
      { mode, fadeSeconds: 61 },
      mode === "delay" ? { mode, delaySeconds: 0 } : { mode, roomSize: 3 },
    ]) {
      assert.equal(audio.setAudioAuxEffect(bad), false);
      assert.deepEqual(audio.getAudioAuxEffect(), before);
    }
  }
  assert.ok(audio.setAudioAuxEffect(null));
  assert.equal(audio.getAudioAuxEffect().mode, "off");
});

test("Web Audio graph wires all bus filters, sends, stereo delay and damped cross-feedback", () => {
  const { p, ctx, calls } = audioMock(),
    audio = createAudioMixer(p);
  const graph = audio.getGraph();
  assert.equal(graph.aux.input.connections[0][0], graph.aux.splitter);
  assert.equal(graph.aux.splitter.connections[1][0], graph.aux.lanes[1].delay);
  assert.deepEqual(Object.keys(graph.buses), ["master", "sfx", "music", "ambience", "voice", "ui"]);
  assert.equal(graph.buses.master.output.connections[0][0], ctx.destination);
  for (const bus of ["sfx", "music", "ambience", "voice", "ui"]) {
    const n = graph.buses[bus];
    assert.equal(p.busNodes[bus], n.input);
    assert.deepEqual(
      n.input.connections.map((c) => c[0]),
      [n.dry, n.filter],
    );
    assert.equal(n.filter.connections[0][0], n.wet);
    assert.equal(n.output.connections[0][0], graph.buses.master.input);
    assert.equal(graph.sends[bus].connections[0][0], graph.aux.input);
  }
  assert.ok(audio.setAudioBusFilter("music", { mode: "lowPass", cutoffHz: 1000, mix: 0.75 }));
  assert.equal(graph.buses.music.filter.type, "lowpass");
  assert.equal(graph.buses.music.filter.frequency.value, 1000);
  assert.equal(graph.buses.music.wet.gain.value, 0.75);
  assert.equal(graph.buses.music.dry.gain.value, 0.25);
  audio.setAudioBusSend("ui", 0.7, 0.5);
  assert.ok(calls.some((c) => c[0] === "ramp" && c[1] === 0.7));
  audio.setAudioAuxEffect({
    mode: "delay",
    delaySeconds: 0.4,
    feedback: 0.6,
    crossFeed: 0.25,
    dampingHz: 4000,
  });
  assert.equal(graph.aux.lanes[0].delay.delayTime.value, 0.4);
  assert.equal(graph.aux.lanes[0].damping.frequency.value, 4000);
  assert.ok(Math.abs(graph.aux.lanes[0].feedback.gain.value - 0.45) < 1e-12);
  assert.equal(graph.aux.lanes[0].cross.connections[0][0], graph.aux.lanes[1].delay);
  audio.setAudioAuxEffect({ mode: "room", roomSize: 2 });
  assert.equal(graph.aux.lanes[0].delay.delayTime.value, 0.062);
  audio.setAudioAuxEffect(null);
  assert.equal(graph.aux.returns.gain.value, 0);
  assert.equal(graph.aux.lanes[0].feedback.gain.value, 0);
});

test("declared clips route to selected bus and spatial full-volume radius controls attenuation and pan", async () => {
  const { p, nodes } = audioMock(),
    audio = createAudioMixer(p);
  audio.getGraph();
  await audio.playSoundOnBus("chime", "ui", 1, 1.5);
  const source = nodes.filter((n) => n.kind === "source").at(-1),
    gain = source.connections[0][0];
  assert.equal(source.playbackRate.value, 1.5);
  assert.equal(gain.gain.value, 0.3);
  assert.equal(gain.connections[0][0], p.busNodes.ui);
  await audio.playSoundAt("chime", [2, 0, 0], 1, 1, 10, 2, "ambience");
  let spatial = nodes.filter((n) => n.kind === "source").at(-1),
    spatialGain = spatial.connections[0][0];
  assert.equal(spatialGain.gain.value, 0.3);
  assert.equal(spatialGain.connections[0][0].pan.value, 1);
  assert.equal(spatialGain.connections[0][0].connections[0][0], p.busNodes.ambience);
  await audio.playSoundAt("chime", [-6, 0, 0], 1, 1, 10, 2);
  spatial = nodes.filter((n) => n.kind === "source").at(-1);
  assert.equal(spatial.connections[0][0].gain.value, 0.075);
  await audio.playSoundAt("chime", [10, 0, 0], 1, 1, 10, 2);
  assert.equal(nodes.filter((n) => n.kind === "source").at(-1).connections[0][0].gain.value, 0);
  const count = nodes.filter((n) => n.kind === "source").length;
  await audio.playSound("missing");
  await audio.playSound("chime", 1, 1, "master");
  assert.equal(nodes.filter((n) => n.kind === "source").length, count);
});

test("frequency cues cache mono sine samples with linear fades and use the normal voice graph", async () => {
  const { p, ctx, calls } = audioMock(),
    audio = createAudioMixer(p),
    clip = { name: "ping", frequency_hz: 1000, duration_secs: 0.1, gain: 0.5 };
  p.clips.set(clip.name, clip);
  const { source, gain } = await audio.playSoundOnBus("ping", "ui", 0.5, 1.25),
    pcm = source.buffer.getChannelData(0);
  assert.equal(source.buffer, clip.buffer);
  assert.equal(source.buffer.numberOfChannels, 1);
  assert.equal(source.buffer.sampleRate, 48000);
  assert.equal(pcm.length, 4800);
  assert.ok(pcm.every(Number.isFinite));
  assert.ok(pcm[0] === 0 && pcm.at(-1) === 0);
  assert.ok(Math.abs(pcm[12] - 12 / 240) < 1e-6);
  assert.equal(pcm[252], 1);
  assert.equal(pcm[276], -1);
  assert.ok(Math.abs(pcm.at(-12) + 11 / 480) < 1e-6);
  assert.deepEqual(source.started, [ctx.currentTime, 0]);
  assert.equal(source.playbackRate.value, 1.25);
  assert.equal(source.connections[0][0], gain);
  assert.equal(gain.gain.value, 0.25);
  assert.equal(gain.connections[0][0], p.busNodes.ui);

  const spatial = await audio.playSoundAt("ping", [-6, 0, 0], 0.5, 2, 10, 2, "ambience"),
    pan = spatial.gain.connections[0][0];
  assert.equal(spatial.source.buffer, source.buffer);
  assert.equal(spatial.source.playbackRate.value, 2);
  assert.equal(spatial.gain.gain.value, 0.0625);
  assert.equal(pan.pan.value, -1);
  assert.equal(pan.connections[0][0], p.busNodes.ambience);
  const music = await audio.playMusic("ping", 1, true, 0.75);
  assert.equal(music.source.buffer, source.buffer);
  assert.equal(music.source.loop, true);
  assert.equal(music.source.playbackRate.value, 0.75);
  assert.equal(music.gain.connections[0][0], p.busNodes.music);
  assert.equal(p.music, music.source);
  audio.stopMusic();
  assert.equal(p.music, null);
  assert.deepEqual(calls.filter(([op]) => op === "stop"), [["stop", undefined]]);
  assert.equal(music.stopped, true);
  assert.equal(spatial.stopped, false);
});

test("frequency cues default and bound their duration, while file bytes take precedence", async () => {
  const { p, ctx } = audioMock(),
    audio = createAudioMixer(p);
  delete ctx.sampleRate;
  for (const [duration_secs, frames] of [[undefined, 8820], [NaN, 8820], [0.001, 441], [20, 441000]]) {
    p.clips.set("cue", { frequency_hz: 440, duration_secs });
    const { source } = await audio.playSound("cue");
    assert.equal(source.buffer.sampleRate, 44100);
    assert.equal(source.buffer.length, frames);
  }
  const bytes = new ArrayBuffer(8);
  let decoded;
  ctx.decodeAudioData = async (data) => {
    decoded = data;
    return { duration: 3 };
  };
  p.clips.set("file", { bytes, frequency_hz: 440 });
  assert.equal((await audio.playSound("file")).source.buffer.duration, 3);
  assert.notEqual(decoded, bytes);
  assert.deepEqual(decoded, bytes);
});

test("invalid frequencies and unsupported synthesis skip playback without audio errors", async () => {
  const { p, ctx, nodes } = audioMock(),
    audio = createAudioMixer(p);
  p.onAudioError = (error) => assert.fail(error);
  for (const frequency_hz of [0, -1, NaN, Infinity, undefined]) {
    p.clips.set("bad", { frequency_hz });
    assert.equal(await audio.playSound("bad"), null);
  }
  delete ctx.createBuffer;
  p.clips.set("tone", { frequency_hz: 440 });
  assert.equal(await audio.playSound("tone"), null);
  assert.equal(nodes.some((n) => n.kind === "source"), false);
});

test("music transitions validate atomically and support all modes, curves and time continuity", async () => {
  const { p, ctx, nodes, calls } = audioMock(),
    audio = createAudioMixer(p);
  audio.getGraph();
  await audio.playMusic("chime", 1, true, 2);
  ctx.currentTime = 5;
  assert.ok(
    audio.transitionMusic({
      clip: "bass",
      fadeSeconds: 2,
      mode: "crossfade",
      continuity: "syncTime",
      curve: "equalPower",
    }),
  );
  await Promise.resolve();
  const source = nodes.filter((n) => n.kind === "source").at(-1);
  assert.deepEqual(source.started, [5, 6]);
  assert.equal(source.loop, true);
  assert.ok(calls.some((c) => c[0] === "curve"));
  const before = audio.getMusicTransition();
  for (const spec of [
    { clip: "" },
    { clip: "missing" },
    { clip: "bass", volume: 0 },
    { clip: "bass", pitch: 9 },
    { clip: "bass", mode: "invalid" },
    { clip: "bass", curve: "invalid" },
    { clip: "bass", continuity: "invalid" },
    { clip: "bass", fadeSeconds: 61 },
  ]) {
    assert.equal(audio.transitionMusic(spec), false);
    assert.deepEqual(audio.getMusicTransition(), before);
  }
  assert.ok(
    audio.transitionMusic({ clip: "chime", mode: "fadeOutIn", curve: "linear", fadeSeconds: 4 }),
  );
  await Promise.resolve();
  assert.deepEqual(nodes.filter((n) => n.kind === "source").at(-1).started, [7, 0]);
  assert.ok(audio.transitionMusic({ clip: "bass", mode: "replace" }));
  await Promise.resolve();
  assert.deepEqual(nodes.filter((n) => n.kind === "source").at(-1).started, [5, 0]);
  audio.stopMusic();
  assert.equal(p.music, null);
});

test("music decode generation cancellation and gesture unlock retain latest pending track", async (t) => {
  const { p, ctx, nodes } = audioMock();
  p.audio = null;
  const old = globalThis.AudioContext;
  t.after(() => {
    if (old === undefined) delete globalThis.AudioContext;
    else globalThis.AudioContext = old;
  });
  globalThis.AudioContext = function () {
    return ctx;
  };
  const audio = createAudioMixer(p);
  audio.playMusic("chime");
  audio.playMusic("bass");
  audio.unlockAudio();
  await Promise.resolve();
  assert.equal(nodes.filter((n) => n.kind === "source").length, 1);
  assert.equal(p.music.buffer.duration, 30);
  audio.playMusic("chime");
  audio.stopMusic();
  await Promise.resolve();
  assert.equal(p.music, null);
});

test("legacy minimal player.audio mock preserves exact music ramp scheduling and inner radius", async () => {
  const p = player(),
    calls = [],
    gains = [];
  p.camera.position = [0, 4, 10];
  p.clips.set("song", { buffer: {}, gain: 1 });
  p.audio = {
    currentTime: 2,
    createGain() {
      const gain = {
        setValueAtTime: (v, t) => calls.push(["set", v, t]),
        linearRampToValueAtTime: (v, t) => calls.push(["ramp", v, t]),
        cancelScheduledValues: (t) => calls.push(["cancel", t]),
      };
      gains.push(gain);
      return { gain, connect() {} };
    },
    createStereoPanner: () => ({ pan: {}, connect() {} }),
    createBufferSource: () => ({
      playbackRate: {},
      connect() {},
      start() {},
      stop: (t) => calls.push(["stop", t]),
    }),
  };
  const audio = createAudioMixer(p);
  audio.playMusic("song", 1, true, 1, 2);
  await Promise.resolve();
  p.audio.currentTime = 3;
  audio.stopMusic(0.5);
  assert.deepEqual(calls, [
    ["set", 0, 2],
    ["ramp", 1, 4],
    ["cancel", 3],
    ["set", 0.5, 3],
    ["ramp", 0, 3.5],
    ["stop", 3.5],
  ]);
  audio.playMusic("song");
  audio.stopMusic();
  await Promise.resolve();
  assert.equal(p.music, null);
  assert.deepEqual(calls.at(-1), ["stop", undefined]);
  audio.playSoundAt("song", [2, 4, 10], 1, 1, 10, 2);
  audio.playSoundAt("song", [-6, 4, 10], 1, 1, 10, 2);
  await Promise.resolve();
  assert.deepEqual(
    gains.slice(1).map((g) => g.value),
    [1, 0.25],
  );
});

test("profiles switch atomically, export sorted maps, and resync only changed action edges", () => {
  const p = player(),
    input = createInputSystem(p);
  assert.deepEqual(input.profiles(), ["default"]);
  assert.equal(input.activeProfile(), "default");
  assert.ok(input.bindAction("jump", ["Space"]));
  assert.ok(input.bindAction("fire", ["KeyF"]));
  input.step(() => []);
  p.down.add("Space");
  p.down.add("KeyF");
  assert.equal(input.wasActionPressed("jump"), true);
  input.defineProfile("pad", { jump: ["GamepadSouth"], fire: ["KeyF"] });
  input.switchProfile("pad");
  assert.equal(input.wasActionReleased("jump"), false);
  assert.equal(input.wasActionPressed("fire"), true);
  p.down.add("GamepadSouth");
  assert.equal(input.wasActionPressed("jump"), true);
  p.previousDown = new Set(p.down);
  input.step(() => []);
  input.switchProfile("default");
  assert.equal(input.wasActionPressed("jump"), false);
  assert.equal(input.isActionDown("jump"), true);
  input.rebindProfile("default", "jump", ["KeyJ"]);
  assert.equal(input.wasActionReleased("jump"), false);
  input.rebindProfile("pad", "jump", ["GamepadNorth"]);
  input.switchProfile("pad");
  assert.equal(input.isActionDown("jump"), false);
  const exported = input.exportProfiles(),
    other = createInputSystem();
  assert.ok(other.importProfiles(exported));
  assert.equal(other.exportProfiles(), exported);
  assert.deepEqual(other.profiles(), ["default", "pad"]);
  assert.ok(other.bindAction("jump", []));
  assert.equal(other.isActionDown("jump"), false);
  assert.equal(other.isActionDown("constructor"), false);
});

test("held-key rebind creates no edges while no-op bind preserves a real press", () => {
  const p = player(),
    input = createInputSystem(p);
  p.down.add("KeyJ");
  input.bindAction("jump", ["KeyJ"]);
  assert.equal(input.isActionDown("jump"), true);
  assert.equal(input.wasActionPressed("jump"), false);
  p.previousDown = new Set(p.down);
  p.down.clear();
  input.step(() => []);
  assert.equal(input.wasActionReleased("jump"), true);
  p.previousDown.clear();
  p.down.add("KeyJ");
  input.step(() => []);
  input.bindAction("jump", ["KeyJ"]);
  assert.equal(input.wasActionPressed("jump"), true);
});

test("keyboard-to-mouse action handoff retains one press and mouse APIs use normalized names", () => {
  const p = player(),
    input = createInputSystem(p);
  input.bindAction("fire", ["Space", "MouseLeft"]);
  p.down.add("Space");
  assert.equal(input.wasActionPressed("fire"), true);
  p.previousDown = new Set(p.down);
  input.step(() => []);
  p.down.delete("Space");
  p.down.add("MouseLeft");
  assert.equal(input.isActionDown("fire"), true);
  assert.equal(input.wasActionPressed("fire"), false);
  assert.equal(input.wasActionReleased("fire"), false);
  assert.equal(input.isMouseDown("left"), true);
  assert.equal(input.wasMousePressed("MouseLeft"), true);
  p.previousDown = new Set(p.down);
  input.step(() => []);
  p.down.clear();
  assert.equal(input.wasActionReleased("fire"), true);
});

test("profile limits and malformed imports preserve complete prior state", () => {
  const input = createInputSystem();
  input.bindAction("jump", ["Space"]);
  for (let i = 1; i < 16; i++) assert.ok(input.defineProfile(`p${i}`, {}));
  assert.equal(input.defineProfile("overflow", {}), false);
  const before = input.exportProfiles();
  for (const bad of [
    "null",
    "{}",
    "{",
    JSON.stringify({ version: 2, active: "default", profiles: { default: {} } }),
    JSON.stringify({ version: 1, active: "missing", profiles: { default: {} } }),
    JSON.stringify({ version: 1, active: "default", profiles: { default: { jump: [] } } }),
    JSON.stringify({ version: 1, active: "default", profiles: { default: {} }, unknown: 1 }),
  ]) {
    assert.equal(input.importProfiles(bad), false);
    assert.equal(input.exportProfiles(), before);
  }
  assert.equal(input.bindAction("", ["Space"]), false);
  assert.equal(input.bindAction("jump", Array(17).fill("Space")), false);
  assert.equal(input.bindAction("jump", ["x".repeat(65)]), false);
  assert.equal(input.switchProfile("missing"), false);
  assert.equal(input.rebindProfile("missing", "jump", ["Space"]), false);
  const full = Object.fromEntries(Array.from({ length: 256 }, (_, i) => [`a${i}`, ["Space"]]));
  assert.ok(input.defineProfile("default", full));
  assert.equal(input.bindAction("overflow", ["Space"]), false);
  assert.ok(input.bindAction("a0", []));
  assert.ok(input.bindAction("new", ["Space"]));
});

test("gamepad standard buttons, stick axes, disconnect edges, rumble caps and touch detection", () => {
  const p = player(),
    input = createInputSystem(p),
    pulses = [];
  input.bindAction("jump", ["GamepadSouth"]);
  const pad = {
    connected: true,
    axes: [0.5, -0.75, 0.25, -0.5],
    buttons: Array.from({ length: 17 }, () => ({ pressed: true, value: 1 })),
    vibrationActuator: {
      playEffect(type, spec) {
        pulses.push([type, spec]);
        return Promise.resolve();
      },
    },
  };
  input.step(() => [null, pad]);
  assert.equal(input.wasActionPressed("jump"), true);
  for (const key of [
    "GamepadSouth",
    "GamepadEast",
    "GamepadWest",
    "GamepadNorth",
    "GamepadLeftShoulder",
    "GamepadRightShoulder",
    "GamepadDPadUp",
    "GamepadDPadDown",
    "GamepadDPadLeft",
    "GamepadDPadRight",
    "GamepadStart",
    "GamepadSelect",
  ])
    assert.equal(input.isKeyDown(key), true);
  assert.equal(input.axis("horizontal"), 0.5);
  assert.equal(input.axis("vertical"), 0.75);
  assert.equal(input.axis("lookX"), 0.25);
  assert.equal(input.axis("rightStickY"), -0.5);
  input.rumble(2, 10);
  assert.deepEqual(pulses[0], [
    "dual-rumble",
    { startDelay: 0, duration: 5000, weakMagnitude: 1, strongMagnitude: 1 },
  ]);
  input.rumble(-1, 1);
  input.rumble(NaN, 1);
  assert.equal(pulses.length, 1);
  input.rumble(0, 0);
  assert.equal(pulses[1][1].duration, 0);
  input.step(() => []);
  assert.equal(input.wasActionReleased("jump"), true);
  assert.equal(input.axis("horizontal"), 0);
  input.step(() => []);
  assert.equal(input.wasActionReleased("jump"), false);
  input.setTouch(true);
  assert.equal(input.axis("touchControls"), 1);
  input.setTouch(false);
  assert.equal(input.axis("touchControls"), 0);
  assert.doesNotThrow(() =>
    input.pollGamepads(() => {
      throw new Error("unsupported");
    }),
  );
});

test("combined frame step drives Soundcheck menu with player keyboard, pointer and text state", () => {
  const p = player(),
    system = createUiAudioInput(p),
    { menu, input } = system;
  menu.setMenu(settings());
  p.down.add("ArrowRight");
  system.step({ width: 390, height: 844, getGamepads: () => [] });
  assert.deepEqual(menu.menuAction(), { kind: "change", id: "master", value: 85 });
  p.previousDown = new Set(p.down);
  p.down.clear();
  system.step({ width: 390, height: 844, getGamepads: () => [] });
  assert.equal(menu.menuAction(), null);
  menu.setMenu(inputMenu());
  system.applyTextInput("Youhana");
  system.step({ width: 390, height: 844, getGamepads: () => [] });
  assert.deepEqual(menu.menuAction(), { kind: "edit", id: "name", value: "Youhana" });
  const frame = menu.layout(390, 844),
    apply = frame.items.find((i) => i.widget.id === "apply");
  const [x, y] = center(apply.clip);
  p.mouse = { x: x / 390, y: y / 844 };
  p.down.add("MouseLeft");
  system.step({ width: 390, height: 844, getGamepads: () => [] });
  assert.deepEqual(menu.menuAction(), { kind: "press", id: "apply" });
  assert.equal(input.isMouseDown("left"), true);
});

function buildPcmWav(frames = 65536, channels = 2, sampleRate = 44100, bitsPerSample = 16) {
  const blockAlign = channels * (bitsPerSample / 8);
  const dataSize = frames * blockAlign;
  const out = new Uint8Array(44 + dataSize);
  const dv = new DataView(out.buffer);
  const put = (o, s) => {
    for (let i = 0; i < s.length; i++) out[o + i] = s.charCodeAt(i);
  };
  put(0, "RIFF");
  dv.setUint32(4, 36 + dataSize, true);
  put(8, "WAVE");
  put(12, "fmt ");
  dv.setUint32(16, 16, true);
  dv.setUint16(20, 1, true);
  dv.setUint16(22, channels, true);
  dv.setUint32(24, sampleRate, true);
  dv.setUint32(28, sampleRate * blockAlign, true);
  dv.setUint16(32, blockAlign, true);
  dv.setUint16(34, bitsPerSample, true);
  put(36, "data");
  dv.setUint32(40, dataSize, true);
  for (let i = 0; i < frames; i++) {
    const sample = Math.round(Math.sin((2 * Math.PI * 440 * i) / sampleRate) * 16000);
    for (let c = 0; c < channels; c++) {
      if (bitsPerSample === 16) dv.setInt16(44 + (i * channels + c) * 2, sample, true);
      else out[44 + i * channels + c] = 128 + (sample >> 8);
    }
  }
  return out;
}

function makeRangeServer(map) {
  const requests = [];
  const fetchImpl = async (url, init = {}) => {
    const key = String(url);
    const range = init.headers?.Range ?? init.headers?.range ?? null;
    requests.push({ url: key, range, signal: init.signal });
    const bytes = map.get(key);
    if (!bytes) return new Response(null, { status: 404 });
    const m = range && /^bytes=(\d+)-(\d+)$/.exec(range);
    if (m) {
      const start = Number(m[1]);
      const end = Math.min(bytes.byteLength - 1, Number(m[2]));
      const slice = bytes.slice(start, end + 1);
      return new Response(slice, {
        status: 206,
        headers: { "Content-Range": `bytes ${start}-${end}/${bytes.byteLength}` },
      });
    }
    return new Response(bytes.slice(), { status: 200 });
  };
  return { fetchImpl, requests };
}

test("streamed WAV clips route through full mixer buses, spatial panning, transitions, stopAllSounds and dispose", async () => {
  const { p, ctx, nodes, calls } = audioMock();
  let decodeCalls = 0;
  ctx.decodeAudioData = async () => {
    decodeCalls++;
    return { duration: 10 };
  };
  const exploreWav = buildPcmWav(131072, 2, 44100, 16); // 512 KB
  const combatWav = buildPcmWav(131072, 2, 44100, 16);
  const windWav = buildPcmWav(32768, 1, 22050, 16);
  const { fetchImpl, requests } = makeRangeServer(
    new Map([
      ["https://example.test/explore.wav", exploreWav],
      ["https://example.test/combat.wav", combatWav],
      ["https://example.test/wind.wav", windWav],
    ]),
  );
  p.clips.set("explore", {
    url: "https://example.test/explore.wav",
    stream: true,
    gain: 0.5,
    path: "explore.wav",
  });
  p.clips.set("combat", {
    url: "https://example.test/combat.wav",
    stream: true,
    gain: 0.75,
    path: "combat.wav",
  });
  p.clips.set("wind", {
    url: "https://example.test/wind.wav",
    stream: true,
    gain: 0.4,
    path: "wind.wav",
  });

  const audio = createAudioMixer(p, {
    stream: { fetch: fetchImpl, chunkFrames: 2048, lookaheadChunks: 2 },
  });
  audio.getGraph();
  assert.ok(audio.setAudioBusVolume("music", 0.8));
  assert.ok(audio.setAudioBusFilter("music", { mode: "lowPass", cutoffHz: 900, mix: 0.6 }));
  assert.ok(audio.setAudioBusSend("ambience", 0.5));

  // Play streamed music on music bus.
  const musicVoice = await audio.playMusic("explore", 1, true, 1);
  assert.ok(musicVoice);
  assert.equal(decodeCalls, 0);
  assert.equal(musicVoice.gain.connections[0][0], p.busNodes.music);
  assert.equal(p.music, musicVoice.source);
  const statsAfterMusic = audio.getStreamStats();
  assert.equal(statsAfterMusic.activeStreams, 1);
  assert.equal(statsAfterMusic.chunksScheduled, 2);
  assert.ok(statsAfterMusic.bytesFetched < exploreWav.byteLength / 10);

  // Play spatial streamed ambience on ambience bus.
  const spatialVoice = await audio.playSoundAt("wind", [2, 0, 0], 1, 1, 10, 2, "ambience");
  assert.ok(spatialVoice);
  assert.equal(spatialVoice.gain.gain.value, 0.4);
  assert.equal(spatialVoice.pan.pan.value, 1);
  assert.equal(spatialVoice.pan.connections[0][0], p.busNodes.ambience);
  assert.equal(audio.getStreamStats().activeStreams, 2);

  // Crossfade with equalPower + syncTime into streamed combat track at t = 4 (elapsed = 2s).
  ctx.currentTime = 4;
  assert.ok(
    audio.transitionMusic({
      clip: "combat",
      volume: 0.8,
      fadeSeconds: 1.5,
      mode: "crossfade",
      curve: "equalPower",
      continuity: "syncTime",
    }),
  );
  await new Promise((r) => setTimeout(r, 15));
  assert.ok(calls.some((c) => c[0] === "curve"));
  // Incoming combat track must seek to 2s -> frame 88200 -> byte 44 + 88200 * 4 = 352844.
  const combatDataReq = requests.find(
    (r) => r.url === "https://example.test/combat.wav" && r.range !== "bytes=0-4095",
  );
  assert.ok(combatDataReq);
  assert.equal(combatDataReq.range, `bytes=${44 + 88200 * 4}-${44 + 88200 * 4 + 2048 * 4 - 1}`);

  // fadeOutIn transition schedules incoming stream at currentTime + fadeSeconds / 2.
  ctx.currentTime = 6;
  const sourcesBeforeFadeOutIn = nodes.filter((n) => n.kind === "source").length;
  assert.ok(
    audio.transitionMusic({
      clip: "explore",
      mode: "fadeOutIn",
      curve: "linear",
      fadeSeconds: 2,
    }),
  );
  await new Promise((r) => setTimeout(r, 15));
  const fadeOutInSources = nodes.filter((n) => n.kind === "source").slice(sourcesBeforeFadeOutIn);
  assert.equal(fadeOutInSources.length, 2);
  assert.equal(fadeOutInSources[0].started[0], 7);
  assert.ok(Math.abs(fadeOutInSources[1].started[0] - (7 + 2048 / 44100)) < 1e-9);

  // immediate transition cuts outgoing music immediately.
  assert.ok(audio.transitionMusic({ clip: "combat", mode: "immediate" }));
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(audio.getStreamStats().activeStreams, 2); // combat + wind

  // stopMusic stops only music, leaving spatial wind playing.
  audio.stopMusic();
  assert.equal(p.music, null);
  assert.equal(audio.getStreamStats().activeStreams, 1);

  // stopAllSounds stops remaining streamed voices.
  audio.stopAllSounds();
  assert.equal(audio.getStreamStats().activeStreams, 0);

  // Invalid streamed clip reports error via onAudioError and leaves no active streams.
  const audioErrors = [];
  p.onAudioError = (err, name) => audioErrors.push([name, err]);
  p.clips.set("missing_stream", {
    url: "https://example.test/missing.wav",
    stream: true,
    gain: 1,
    path: "missing.wav",
  });
  assert.equal(await audio.playSound("missing_stream"), null);
  assert.equal(audioErrors.length, 1);
  assert.equal(audioErrors[0][0], "missing_stream");
  assert.equal(audio.getStreamStats().activeStreams, 0);
  assert.ok(audio.getStreamStats().ioErrors >= 1);

  // dispose cleans up everything.
  await audio.playMusic("explore", 1, true, 1);
  assert.equal(audio.getStreamStats().activeStreams, 1);
  audio.dispose();
  assert.equal(audio.getStreamStats().activeStreams, 0);
  assert.equal(p.music, null);
  assert.equal(decodeCalls, 0);
});

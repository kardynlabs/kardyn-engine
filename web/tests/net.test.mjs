import test from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import {
  KardynNetClient,
  SCRIPT_SESSION_PROTOCOL,
  createScriptSessionClient,
  createWorldNetworkAdapter,
  parseKardynPacket,
} from "../net.mjs";
import { setTimeout as delay } from "node:timers/promises";
import {
  SparkshiftRace,
  Pilot,
  EXITS,
  BEAT,
  CELLS,
  CRYSTALS,
  sparkshiftBotInput,
  runSparkshiftBrowserMatch,
  createSparkshiftClient,
  mountSparkshiftPage,
  SPARKSHIFT_PROTOCOL,
} from "../sparkshift.mjs";

const TOKEN = "12345678-1234-4234-8234-123456789abc";
class FakeSocket extends EventTarget {
  constructor(url) {
    super();
    this.url = url;
    this.readyState = 1;
    this.bufferedAmount = 0;
    this.sent = [];
  }
  send(text) {
    this.sent.push(JSON.parse(text));
  }
  close() {
    this.readyState = 3;
    this.dispatchEvent(new Event("close"));
  }
  message(packet, id = 81) {
    this.dispatchEvent(new MessageEvent("message", { data: JSON.stringify(["KDN1", id, packet]) }));
  }
}
function client(options = {}) {
  return new KardynNetClient({
    url: "ws://localhost:1234",
    protocolId: 81,
    WebSocket: FakeSocket,
    defaultInput: 0,
    predict: (game, player, input) => {
      game[player] += input;
    },
    valid: (game) => Array.isArray(game) && game.length === 2 && game.every(Number.isFinite),
    ...options,
  });
}
function welcome(c) {
  c.socket.message({ Welcome: { nonce: c.nonce, token: TOKEN, slot: 0 } });
}
function state(c, changes = {}) {
  c.socket.message({
    State: { token: TOKEN, tick: 10, round: 1, ack: 2, playing: true, game: [10, 20], ...changes },
  });
}

test("KDN1 join, token echo, prediction, reconciliation, stale state and bounded input history", () => {
  const c = client();
  c.step(1);
  assert.deepEqual(c.socket.sent[0], ["KDN1", 81, { Join: c.nonce }]);
  welcome(c);
  c.step(1);
  assert.equal(c.status, "waiting");
  assert.deepEqual(c.socket.sent.at(-1)[2], {
    Input: { token: TOKEN, seq: 2, round: 0, input: 0 },
  });
  state(c);
  c.step(1);
  c.step(2);
  assert.equal(c.status, "playing");
  assert.deepEqual(c.predicted(), [13, 20]);
  assert.deepEqual(c.latest, [10, 20]);
  state(c, { tick: 12, ack: 3, game: [11, 20] });
  c.step(0);
  assert.deepEqual(c.predicted(), [13, 20]);
  assert.equal(c.stats().unacked, 2);
  state(c, { tick: 11, ack: 4, game: [99, 99] });
  state(c, { tick: 13, ack: 4, token: "wrong", game: [99, 99] });
  state(c, { tick: 13, ack: 4, game: ["invalid"] });
  c.step(0);
  assert.deepEqual(c.latest, [11, 20]);
  for (let i = 0; i < 40; i++) c.step(1);
  assert.equal(c.stats().unacked, 32);
  const snapshots = c.stats().received;
  c.socket.message({ State: { token: TOKEN } }, 999);
  c.step(0);
  assert.equal(c.stats().received, snapshots);
  // A new round clears old movement rather than replaying it into a reset game.
  state(c, { tick: 15, ack: 4, round: 2, game: [0, 0] });
  c.step(0);
  assert.deepEqual(c.predicted(), [0, 0]);
  assert.equal(c.stats().round, 2);
  for (let i = 0; i < 180; i++) c.step(0);
  assert.equal(c.status, "disconnected");
  assert.equal(c.stats().unacked, 0);
});

test("JoinSized, Full, Leave and protocol validation", () => {
  assert.throws(() => client({ capacity: 1 }), /Capacity/);
  assert.throws(() => client({ protocolId: -1 }), /protocol/);
  const c = client({ capacity: 4 });
  c.step();
  assert.deepEqual(c.socket.sent[0][2], { JoinSized: { nonce: c.nonce, capacity: 4 } });
  c.socket.message({ Full: "wrong nonce" });
  c.step();
  assert.equal(c.status, "connecting");
  c.socket.message({ Full: c.nonce });
  c.step();
  assert.equal(c.status, "full");
  const a = client();
  a.step();
  welcome(a);
  a.step();
  a.leave();
  assert.deepEqual(a.socket.sent.at(-1)[2], { Leave: TOKEN });
  assert.equal(a.status, "disconnected");
  assert.equal(a.token, null);
  assert.throws(() => a.reconnect(), /No disconnected/);
});

test("new WebSocket connection resumes with preserved token and newer sequence", () => {
  const c = client();
  c.step();
  welcome(c);
  c.step();
  state(c);
  c.step(1);
  const old = c.socket;
  old.close();
  c.reconnect();
  assert.notEqual(c.socket, old);
  c.step(9);
  const resume = c.socket.sent.at(-1)[2].Resume;
  assert.deepEqual(resume, { token: TOKEN, seq: 4, round: 1 });
  // A delayed snapshot from before resume must not confirm it.
  state(c, { tick: 11, ack: 3 });
  c.step(9);
  assert.equal(c.status, "connecting");
  state(c, { tick: 12, ack: 4, game: [12, 20] });
  c.step(0);
  assert.equal(c.status, "playing");
  assert.deepEqual(c.predicted(), [12, 20]);
  old.dispatchEvent(new Event("close"));
  assert.equal(c.status, "playing");
  c.leave();
});

test("NetworkApi adapter exposes detached inputs and replaces this tick submission", () => {
  const zero = { buttons: 0, axes: [0, 0] };
  const c = client({
    defaultInput: zero,
    valid: () => true,
    predict: () => {},
    playerInputs: (game) => game?.players ?? [],
  });
  const api = createWorldNetworkAdapter(c);
  assert.equal(api.submitInput(zero), false);
  assert.deepEqual(api.snapshot(), { online: false, tick: 0, localPlayerId: null, players: [] });
  c.step();
  welcome(c);
  c.step();
  state(c, { game: { players: [{ playerId: 1, input: { buttons: 5, axes: [0.5, -1] } }] } });
  c.step();
  assert.equal(api.submitInput({ buttons: -1, axes: [0, 0] }), false);
  assert.equal(api.submitInput({ buttons: 1, axes: [2, 0] }), false);
  assert.equal(api.submitInput({ buttons: 1, axes: [0, 0], extra: true }), false);
  assert.equal(api.submitInput({ buttons: 1, axes: [0, 0] }), true);
  assert.equal(api.submitInput({ buttons: 3, axes: [0.5, 0] }), true);
  c.step();
  assert.deepEqual(c.socket.sent.at(-1)[2].Input.input, { buttons: 3, axes: [0.5, 0] });
  const view = api.snapshot();
  assert.equal(view.online, true);
  assert.equal(view.localPlayerId, 0);
  assert.deepEqual(view.players, [{ playerId: 1, input: { buttons: 5, axes: [0.5, -1] } }]);
  view.players[0].input.buttons = 99;
  assert.equal(api.snapshot().players[0].input.buttons, 5);
  c.step();
  assert.deepEqual(c.socket.sent.at(-1)[2].Input.input, zero);
  c.leave();
  assert.equal(api.snapshot().online, false);
});

test("lossless u64 JSON, binary messages, oversize rejection and bounded backpressure", () => {
  assert.equal(
    parseKardynPacket('["KDN1",1,{"remaining":9223372036854775807}]')[2].remaining,
    9223372036854775807n,
  );
  assert.deepEqual(
    parseKardynPacket('{"text":"9223372036854775807 \\\" safe","small":1,"float":1.25}'),
    { text: '9223372036854775807 " safe', small: 1, float: 1.25 },
  );
  const c = client();
  c.step();
  const data = new TextEncoder().encode(
    JSON.stringify(["KDN1", 81, { Welcome: { nonce: c.nonce, token: TOKEN, slot: 1 } }]),
  );
  c.socket.dispatchEvent(new MessageEvent("message", { data: data.buffer }));
  c.step();
  assert.equal(c.player, 1);
  c.socket.dispatchEvent(new MessageEvent("message", { data: "x".repeat(1201) }));
  assert.equal(c.incoming.length, 0);
  assert.throws(() => c._send({ Input: "x".repeat(1200) }), /1200/);
  c.socket.bufferedAmount = 65537;
  c.step();
  assert.equal(c.status, "disconnected");
});

test("KDN1 terminal replies and transport errors discard queued and late callbacks", () => {
  const full = client();
  full.step();
  full.socket.message({ Full: full.nonce });
  welcome(full);
  state(full, { ack: 0 });
  full.step();
  assert.equal(full.status, "full");
  assert.equal(full.token, null);
  assert.equal(full.latest, null);
  assert.equal(full.incoming.length, 0);
  welcome(full);
  assert.equal(full.incoming.length, 0);
  full.leave();
  assert.equal(full.status, "disconnected");

  const c = client();
  c.step();
  welcome(c);
  c.step();
  state(c);
  c.step(1);
  const old = c.socket;
  state(c, { tick: 11, ack: 3 });
  c.submittedInput = 42;
  old.dispatchEvent(new Event("error"));
  assert.equal(old.readyState, 3);
  assert.equal(c.status, "disconnected");
  assert.deepEqual(c.pending, []);
  assert.deepEqual(c.incoming, []);
  assert.equal(c.submittedInput, undefined);
  c.reconnect();
  old.message({ State: { token: TOKEN, tick: 99, round: 1, ack: 3, playing: true, game: [99, 99] } });
  old.dispatchEvent(new Event("error"));
  old.dispatchEvent(new Event("close"));
  assert.equal(c.status, "connecting");
  assert.deepEqual(c.incoming, []);
  c.leave();
  assert.equal(c.predicted(), null);
});

test("KDN1 accepts only sent acknowledgements and monotonic session counters", () => {
  const c = client();
  c.socket.readyState = 0;
  c.step();
  welcome(c);
  c.step();
  state(c, { ack: 0 });
  state(c, { ack: 1 });
  c.step();
  assert.equal(c.latest, null);
  assert.equal(c.sequence, 0);
  c.socket.readyState = 1;
  c.step();
  state(c, { ack: 4 });
  c.step(1);
  assert.deepEqual(c.latest, [10, 20]);
  const last = c.last;
  state(c, { tick: 11, ack: 3, game: [99, 99] });
  state(c, { tick: 12, ack: 5, round: 0, game: [99, 99] });
  state(c, { tick: 13, ack: 6, game: [99, 99] });
  c.step(1);
  assert.deepEqual(c.latest, [10, 20]);
  assert.equal(c.last, last);
  assert.equal(c.round, 1);
  state(c, { tick: 14, ack: 5, round: 2, game: [0, 0] });
  c.step(0);
  assert.deepEqual(c.predicted(), [0, 0]);
  c.tick = Number.MAX_SAFE_INTEGER;
  c.step();
  assert.equal(c.status, "disconnected");
  assert.equal(c.tick, Number.MAX_SAFE_INTEGER);
});

test("KDN1 reconnect remains retryable after socket construction fails", () => {
  let fail = false;
  class RetrySocket extends FakeSocket {
    constructor(url) {
      if (fail) throw new Error("Socket unavailable");
      super(url);
    }
  }
  const c = client({ WebSocket: RetrySocket });
  c.step();
  welcome(c);
  c.step();
  state(c);
  c.step();
  c.socket.close();
  fail = true;
  assert.throws(() => c.reconnect(), /Socket unavailable/);
  assert.equal(c.status, "disconnected");
  assert.equal(c.token, TOKEN);
  fail = false;
  c.reconnect();
  c.socket.readyState = 0;
  c.step();
  state(c, { tick: 11, ack: 4 });
  c.step();
  assert.equal(c.status, "connecting");
  c.socket.readyState = 1;
  c.step();
  assert.deepEqual(c.socket.sent.at(-1)[2], { Resume: { token: TOKEN, seq: 6, round: 1 } });
  state(c, { tick: 12, ack: 6 });
  c.step();
  assert.equal(c.status, "playing");
  c.leave();
});

test("KDN1 failed writes and throwing socket teardown cannot retain pending work", () => {
  const c = client();
  c.step();
  welcome(c);
  c.step();
  state(c);
  c.step(1);
  const sequence = c.sequence;
  c.socket.send = () => { throw new Error("Write failed"); };
  c.socket.close = () => { throw new Error("Close failed"); };
  assert.doesNotThrow(() => c.step(9));
  assert.equal(c.status, "disconnected");
  assert.equal(c.sequence, sequence);
  assert.deepEqual(c.pending, []);
  state(c, { tick: 11, ack: 3 });
  assert.deepEqual(c.incoming, []);
  assert.doesNotThrow(() => c.leave());
  assert.equal(c.token, null);
  assert.equal(c.predicted(), null);
});

function sparkshiftState(c, game, changes = {}) {
  c.socket.message({
    State: { token: TOKEN, tick: 10, round: 1, ack: 2, playing: true, game, ...changes },
  }, SPARKSHIFT_PROTOCOL);
}
function sparkshiftWelcome(c) {
  c.step();
  c.socket.message({ Welcome: { nonce: c.nonce, token: TOKEN, slot: 0 } }, SPARKSHIFT_PROTOCOL);
  c.step();
}
const wireRace = () => ({ ...new SparkshiftRace(), remaining: 1 << 22 });

test("Sparkshift authoritative decoding rejects malformed masks and missing race data", () => {
  const c = createSparkshiftClient("ws://localhost:1234", { WebSocket: FakeSocket });
  sparkshiftWelcome(c);
  for (const game of [
    undefined, null, false, 0, "", {},
    ...[null, false, "0", [], {}, 1.5, -1].map((remaining) => ({ ...wireRace(), remaining })),
    { ...wireRace(), pilots: [{ from: 21, to: 21, phase: 0 }] },
    { ...wireRace(), pilots: [{ from: 21 }, new Pilot(41)] },
    { ...wireRace(), pilots: [{ from: 21, to: 21 }, new Pilot(41)] },
    { ...wireRace(), pilots: [{ from: 63, to: 63, phase: 0 }, new Pilot(41)] },
    { ...wireRace(), pilots: [new Pilot(21, 22, BEAT), new Pilot(41)] },
    { ...wireRace(), scores: [0, -1] },
    { ...wireRace(), rematch: [false, 1] },
  ]) {
    sparkshiftState(c, game);
    c.step();
    assert.equal(c.latest, null);
    assert.equal(c.status, "waiting");
  }
  sparkshiftState(c, wireRace());
  c.step();
  assert.equal(c.latest.valid(), true);
  c.leave();
});

test("Sparkshift rematches clear movement pending from the previous race", () => {
  const c = createSparkshiftClient("ws://localhost:1234", { WebSocket: FakeSocket });
  sparkshiftWelcome(c);
  sparkshiftState(c, wireRace());
  c.step("Right");
  c.step("Right");
  c.step("Right");
  assert.equal(c.predicted().pilots[0].phase, 3);
  sparkshiftState(c, { ...wireRace(), number: 2 }, { tick: 11, ack: 3 });
  c.step("Idle");
  assert.equal(c.predicted().pilots[0].phase, 0);
  assert.deepEqual(c.pending, [[6, "Idle"]]);
  assert.equal(c.latest.number, 2);
  c.leave();
});

test("Sparkshift match abort closes the socket immediately and skips already aborted runs", async () => {
  const sockets = [];
  class MatchSocket extends FakeSocket {
    constructor(url) {
      super(url);
      sockets.push(this);
    }
  }
  const aborted = AbortSignal.abort();
  await assert.rejects(runSparkshiftBrowserMatch({
    url: "ws://localhost:1234", signal: aborted, WebSocket: MatchSocket,
  }), /Match aborted/);
  assert.equal(sockets.length, 0);
  const controller = new AbortController();
  const match = runSparkshiftBrowserMatch({
    url: "ws://localhost:1234", signal: controller.signal, WebSocket: MatchSocket,
  });
  assert.equal(sockets.length, 1);
  controller.abort();
  assert.equal(sockets[0].readyState, 3);
  await assert.rejects(match, /Match aborted/);
});

test("Sparkshift page respects control focus and stops all work across page teardown", (t) => {
  const sockets = [];
  class PageSocket extends FakeSocket {
    constructor(url) {
      super(url);
      sockets.push(this);
    }
  }
  const originalSocket = globalThis.WebSocket;
  globalThis.WebSocket = PageSocket;
  t.after(() => { globalThis.WebSocket = originalSocket; });
  const element = (interactive = false) => Object.assign(new EventTarget(), {
    style: {},
    closest: () => interactive ? true : null,
  });
  const form = element(), endpoint = element(true);
  const canvas = { getContext: () => new Proxy({}, { get: () => () => {} }) };
  const elements = { canvas, form, "#endpoint": endpoint, "#status": element(), "#scores": element(), "#diagnostics": element() };
  const document = Object.assign(new EventTarget(), {
    querySelector: (selector) => elements[selector],
    activeElement: null,
    hidden: false,
  });
  const timers = new Map(), frames = new Map();
  let nextId = 0;
  const window = Object.assign(new EventTarget(), {
    location: { search: "?ws=ws://localhost:1234" },
    setInterval: (callback) => { const id = ++nextId; timers.set(id, callback); return id; },
    clearInterval: (id) => timers.delete(id),
    requestAnimationFrame: (callback) => { const id = ++nextId; frames.set(id, callback); return id; },
    cancelAnimationFrame: (id) => frames.delete(id),
  });
  const dispatch = (receiver, type, properties = {}, target) => {
    const event = Object.assign(new Event(type, { cancelable: true }), properties);
    if (target) Object.defineProperty(event, "target", { value: target });
    receiver.dispatchEvent(event);
    return event;
  };
  const dispose = mountSparkshiftPage({ document, window });
  t.after(dispose);
  const step = () => [...timers.values()][0]();
  const socket = sockets[0];
  step();
  const nonce = socket.sent[0][2].Join;
  socket.message({ Welcome: { nonce, token: TOKEN, slot: 0 } }, SPARKSHIFT_PROTOCOL);
  step();
  socket.message({ State: { token: TOKEN, tick: 10, round: 1, ack: 2, playing: true, game: wireRace() } }, SPARKSHIFT_PROTOCOL);
  step();
  const lastInput = () => socket.sent.at(-1)[2].Input.input;
  assert.equal(dispatch(window, "keydown", { code: "ArrowRight" }).defaultPrevented, true);
  step();
  assert.equal(lastInput(), "Right");
  dispatch(document, "focusin", {}, endpoint);
  step();
  assert.equal(lastInput(), "Idle");
  for (const target of [endpoint, element(true), { isContentEditable: true }]) {
    document.activeElement = target;
    for (const code of ["Enter", "Space", "ArrowLeft", "KeyW"]) {
      assert.equal(dispatch(window, "keydown", { code }, target).defaultPrevented, false);
      step();
      assert.equal(lastInput(), "Idle");
    }
  }
  document.activeElement = null;
  for (const properties of [{ ctrlKey: true }, { metaKey: true }, { altKey: true }, { isComposing: true }]) {
    assert.equal(dispatch(window, "keydown", { code: "ArrowRight", ...properties }).defaultPrevented, false);
    step();
    assert.equal(lastInput(), "Idle");
  }
  dispatch(window, "keydown", { code: "KeyW" });
  step();
  assert.equal(lastInput(), "Up");
  dispatch(window, "keyup", { code: "KeyW" });
  assert.equal(dispatch(window, "keydown", { code: "NumpadEnter" }).defaultPrevented, true);
  step();
  assert.equal(lastInput(), "Rematch");
  dispatch(window, "keyup", { code: "NumpadEnter" });
  document.hidden = true;
  dispatch(document, "visibilitychange");
  step();
  assert.equal(lastInput(), "Idle");
  const staleStep = [...timers.values()][0], staleFrame = [...frames.values()][0];
  dispatch(window, "pagehide", { persisted: true });
  assert.equal(socket.readyState, 3);
  assert.equal(timers.size, 0);
  assert.equal(frames.size, 0);
  const sends = socket.sent.length;
  staleStep();
  staleFrame();
  assert.equal(socket.sent.length, sends);
  assert.equal(frames.size, 0);
  dispatch(window, "pageshow", { persisted: true });
  assert.equal(sockets.length, 2);
  assert.equal(timers.size, 1);
  assert.equal(frames.size, 1);
  dispatch(window, "pagehide", { persisted: false });
  assert.equal(sockets[1].readyState, 3);
  assert.equal(timers.size, 0);
  assert.equal(frames.size, 0);
  dispatch(window, "pageshow", { persisted: true });
  dispatch(form, "submit");
  dispose();
  assert.equal(sockets.length, 2);
});

test("Sparkshift circuit, initial mask, blocked turns, reversals, ties and rematches match Rust", async () => {
  const rust = await readFile(
    new URL("../../crates/kardyn-runtime/examples/sparkshift/circuit.rs", import.meta.url),
    "utf8",
  );
  const exits = [...rust.split("= [")[1].matchAll(/&\[([^\]]*)\]/g)].map((m) =>
    [...m[1].matchAll(/\d+/g)].map((n) => Number(n[0])),
  );
  assert.deepEqual(EXITS, exits);
  assert.equal(EXITS.length, 63);
  assert.equal([...CRYSTALS.toString(2)].filter((n) => n === "1").length, 61);
  const race = new SparkshiftRace(),
    start = race.clone();
  race.advance(["Left", "Right"]);
  assert.deepEqual(race, start);
  for (let i = 0; i < 8; i++) race.advance(["Right", "Left"]);
  for (let i = 0; i < 8; i++) race.advance(["Left", "Right"]);
  assert.deepEqual(race, start);
  assert.equal(race.valid(), true);
  const tie = new SparkshiftRace({
    ...start,
    pilots: [new Pilot(21), new Pilot(23)],
    remaining: 1n << 22n,
  });
  for (let i = 0; i < BEAT; i++) tie.advance(["Right", "Left"]);
  assert.deepEqual(tie.scores, [5, 5]);
  assert.equal(tie.remaining, 0n);
  tie.advance(["Rematch", "Idle"]);
  assert.equal(tie.number, 1);
  tie.advance(["Idle", "Rematch"]);
  assert.equal(tie.number, 2);
  assert.equal(tie.remaining, CRYSTALS);
  assert.throws(() => new SparkshiftRace({ ...start, remaining: Number(CRYSTALS) }), /Rounded/);
  // Local prediction must never award a pickup.
  for (let i = 0; i < BEAT; i++) start.predict(0, "Right");
  assert.equal(start.remaining, CRYSTALS);
  assert.deepEqual(start.scores, [0, 0]);
  const bots = new SparkshiftRace();
  for (let tick = 0; tick < 6000 && bots.remaining; tick++)
    bots.advance([0, 1].map((p) => sparkshiftBotInput(bots, p)));
  assert.equal(bots.remaining, 0n);
  assert.equal(
    bots.scores.reduce((a, b) => a + b),
    61 * 2 + CELLS.length * 8,
  );
});

function processLines(args) {
  const process = spawn("cargo", args, {
    cwd: fileURLToPath(new URL("../../", import.meta.url)),
    env: { ...globalThis.process.env, CARGO_BUILD_JOBS: "4", KARDYN_TELEMETRY: "0" },
    stdio: ["ignore", "pipe", "pipe"],
  });
  const lines = [],
    waiters = new Set();
  let stderr = "",
    ended = null;
  process.stderr.on("data", (bytes) => {
    stderr = (stderr + bytes).slice(-12000);
  });
  createInterface({ input: process.stdout }).on("line", (line) => {
    lines.push(line);
    for (const waiter of waiters) waiter();
  });
  process.on("error", (error) => {
    ended = error;
    for (const waiter of waiters) waiter();
  });
  process.on("exit", (code, signal) => {
    ended = new Error(`cargo exited ${code ?? signal}: ${stderr}`);
    for (const waiter of waiters) waiter();
  });
  return {
    process,
    line(pattern, timeout = 180000) {
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          cleanup();
          reject(new Error(`Timed out waiting for ${pattern}: ${stderr}`));
        }, timeout);
        const cleanup = () => {
          clearTimeout(timer);
          waiters.delete(check);
        };
        const check = () => {
          const found = lines.find((line) => pattern.test(line));
          if (found) {
            cleanup();
            resolve(found);
          } else if (ended) {
            cleanup();
            reject(ended);
          }
        };
        waiters.add(check);
        check();
      });
    },
  };
}

test(
  "live cross-platform 61-crystal match: native Rust UDP bot and browser WebSocket bot agree",
  { timeout: 300000 },
  async (t) => {
    const base = [
      "run",
      "--quiet",
      "--locked",
      "--package",
      "kardyn-runtime",
      "--example",
      "sparkshift",
      "--",
    ];
    const server = processLines([...base, "server", "127.0.0.1:0", "--ws", "127.0.0.1:0"]);
    t.after(() => server.process.kill());
    const udp = (await server.line(/Sparkshift server listening on /)).split(" on ")[1];
    const ws = (await server.line(/Sparkshift WebSocket listening on /)).split(" on ")[1];
    const native = processLines([...base, "bot", udp, "--once"]);
    t.after(() => native.process.kill());
    // Either peer may claim the first slot, depending on process startup.
    let browserSlot;
    const nativeReport = native.line(/^\{"match":/, 120000);
    const abort = new AbortController();
    t.after(() => abort.abort());
    const [browserRace, nativeLine] = await Promise.all([
      runSparkshiftBrowserMatch({
        url: `ws://${ws}`,
        timeoutMs: 120000,
        signal: abort.signal,
        onState(c) {
          if (c.player !== null) browserSlot = c.player;
        },
      }),
      nativeReport,
    ]);
    const report = JSON.parse(nativeLine);
    assert.deepEqual([report.player, browserSlot].sort(), [0, 1]);
    assert.equal(report.remaining, 0);
    assert.equal(browserRace.remaining, 0n);
    assert.deepEqual(report.scores, browserRace.scores);
    assert.equal(
      report.scores.reduce((a, b) => a + b),
      162,
    );
    assert.equal(report.match, browserRace.number);
    t.diagnostic(
      `Native UDP and browser WebSocket final: ${JSON.stringify({ scores: report.scores, remaining: report.remaining, match: report.match })}`,
    );
  },
);

test("script sessions predict only local input and reject malformed snapshots", () => {
  const c = createScriptSessionClient({
    url: "ws://localhost:1234",
    WebSocket: FakeSocket,
    protocolId: 81,
  });
  const idle = { buttons: 0, axes: [0, 0] };
  const input = { buttons: 3, axes: [-0.5, 1] };
  c.step();
  welcome(c);
  c.step();
  state(c, { game: { inputs: [idle, idle] } });
  c.step(input);
  assert.deepEqual(c.predicted().inputs, [input, idle]);
  assert.deepEqual(c.latest.inputs, [idle, idle]);
  for (const inputs of [null, [idle], [idle, { buttons: 1, axes: [2, 0] }]]) {
    state(c, { tick: 12, game: { inputs } });
    c.step();
    assert.equal(c.serverTick, 10);
    assert.deepEqual(c.socket.sent.at(-1)[2].Input.input, idle);
  }
  c.leave();
});

test("live script clients receive clamped controls and return to the lobby on leave", async (t) => {
  const server = processLines([
    "run", "--quiet", "--locked", "-p", "kardyn-cli", "--",
    "host", "--ws", "127.0.0.1:0", "--udp", "127.0.0.1:0", "--players", "2", "--ticks", "600",
  ]);
  t.after(() => server.process.kill());
  const ws = (await server.line(/^Kardyn host WebSocket listening on /)).split(" on ")[1];
  const clients = [0, 1].map(() => createScriptSessionClient({ url: `ws://${ws}` }));
  t.after(() => clients.forEach((client) => client.leave()));
  assert.equal(clients[0].protocolId, SCRIPT_SESSION_PROTOCOL);
  const adapters = clients.map(createWorldNetworkAdapter);
  const input = { buttons: 0xffffffff, axes: [-2, 5] };
  for (let tick = 0; tick < 180; tick++) {
    // Bypass script validation to exercise native host sanitization.
    for (const client of clients) client.step(input);
    if (clients.every((c) => c.latest?.inputs.every((i) => i.buttons === input.buttons))) break;
    await delay(16);
  }
  assert.deepEqual(adapters.map((a) => a.snapshot().localPlayerId).sort(), [0, 1]);
  for (const api of adapters) {
    assert.deepEqual(api.snapshot().players, [0, 1].map((playerId) => ({
      playerId, input: { buttons: input.buttons, axes: [-1, 1] },
    })));
  }
  clients[0].leave();
  for (let tick = 0; tick < 120 && clients[1].status === "playing"; tick++) {
    await delay(16);
    clients[1].step();
  }
  assert.equal(clients[0].status, "disconnected");
  assert.equal(clients[1].status, "waiting");
  assert.ok(adapters[1].snapshot().players.every((p) => p.input.buttons === 0));
});

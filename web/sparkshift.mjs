import { KardynNetClient } from "./net.mjs";

export const EXITS = Object.freeze(
  [
    [1, 7],
    [0, 2, 8],
    [1, 3, 9],
    [2, 4],
    [3, 5],
    [4, 6, 12],
    [5, 13],
    [0, 8, 14],
    [1, 7, 15],
    [2, 10, 16],
    [9, 11],
    [10, 12],
    [5, 11, 13],
    [6, 12],
    [7, 15, 21],
    [8, 14, 22],
    [9, 17, 23],
    [16, 18, 24],
    [17, 19],
    [18, 20, 26],
    [19, 27],
    [14, 22, 28],
    [15, 21, 23],
    [16, 22, 24],
    [17, 23, 25],
    [24, 32],
    [19, 27, 33],
    [20, 26],
    [21, 29],
    [28, 30],
    [29, 31, 37],
    [30, 32, 38],
    [25, 31],
    [26, 34, 40],
    [33, 41],
    [36, 42],
    [35, 43],
    [30, 38, 44],
    [31, 37, 45, 39],
    [40, 46, 38],
    [33, 39, 47],
    [34, 48],
    [35, 49],
    [36, 44, 50],
    [37, 43, 51],
    [38, 46, 52],
    [39, 45],
    [40, 54],
    [41, 55],
    [42, 56],
    [43, 51],
    [44, 50, 58],
    [45, 53, 59],
    [52, 54, 60],
    [47, 53, 61],
    [48, 62],
    [49, 57],
    [56, 58],
    [51, 57, 59],
    [52, 58, 60],
    [53, 59],
    [54, 62],
    [55, 61],
  ].map(Object.freeze),
);
export const STARTS = Object.freeze([21, 41]);
export const CELLS = Object.freeze([22, 51, 46, 19, 12]);
export const BEAT = 24;
export const CRYSTALS = ((1n << 63n) - 1n) & ~(1n << 21n) & ~(1n << 41n);
export const SPARKSHIFT_PROTOCOL = 0x53500001;
const controls = ["Idle", "Up", "Right", "Down", "Left", "Rematch"];
const toward = (from, to) =>
  ({ 1: "Right", "-1": "Left", 7: "Down", "-7": "Up" })[to - from] ?? "Idle";

export class Pilot {
  constructor(from, to = from, phase = 0) {
    Object.assign(this, { from, to, phase });
  }
  position() {
    const point = (n) => [((n % 7) - 3) * 1.44, 5.8 - Math.floor(n / 7) * 1.44, 0];
    const a = point(this.from),
      b = point(this.to);
    return a.map((v, i) => v + ((b[i] - v) * this.phase) / BEAT);
  }
  step(input) {
    if (input === "Idle" || input === "Rematch" || !controls.includes(input)) return;
    if (this.phase === 0) {
      const next = EXITS[this.from].find((n) => toward(this.from, n) === input);
      if (next === undefined) return;
      this.to = next;
    } else if (toward(this.to, this.from) === input) {
      [this.from, this.to] = [this.to, this.from];
      this.phase = BEAT - this.phase;
    }
    this.phase++;
    if (this.phase === BEAT) {
      this.from = this.to;
      this.phase = 0;
    }
  }
}

export class SparkshiftRace {
  constructor(state) {
    if (state !== undefined) {
      if (
        state === null ||
        typeof state !== "object" ||
        ![state.pilots, state.scores, state.rematch].every(
          (items) => Array.isArray(items) && items.length === 2,
        ) ||
        !["number", "bigint"].includes(typeof state.remaining)
      )
        throw new TypeError("Invalid race state");
      this.pilots = Array.from(state.pilots, (p) => {
        if (!p || ![p.from, p.to, p.phase].every(Number.isInteger))
          throw new TypeError("Invalid pilot state");
        return new Pilot(p.from, p.to, p.phase);
      });
      this.scores = [...state.scores];
      if (typeof state.remaining === "number" && !Number.isSafeInteger(state.remaining))
        throw new TypeError("Rounded crystal mask");
      this.remaining = BigInt(state.remaining);
      this.rematch = [...state.rematch];
      this.number = state.number;
    } else {
      this.pilots = STARTS.map((n) => new Pilot(n));
      this.scores = [0, 0];
      this.remaining = CRYSTALS;
      this.rematch = [false, false];
      this.number = 1;
    }
  }
  clone() {
    return new SparkshiftRace(this);
  }
  valid() {
    return (
      this.remaining >= 0n &&
      (this.remaining & ~CRYSTALS) === 0n &&
      Number.isInteger(this.number) &&
      this.number >= 0 &&
      this.number <= 0xffffffff &&
      this.scores.length === 2 &&
      this.scores.every((n) => Number.isInteger(n) && n >= 0 && n <= 65535) &&
      this.rematch.length === 2 &&
      this.rematch.every((v) => typeof v === "boolean") &&
      this.pilots.length === 2 &&
      this.pilots.every(
        (p) =>
          Number.isInteger(p.from) &&
          Number.isInteger(p.to) &&
          Number.isInteger(p.phase) &&
          p.phase >= 0 &&
          p.phase < BEAT &&
          EXITS[p.from] &&
          (p.phase === 0 ? p.from === p.to : EXITS[p.from].includes(p.to)),
      )
    );
  }
  predict(player, input) {
    if (this.remaining !== 0n) this.pilots[player].step(input);
  }
  advance(inputs) {
    if (this.remaining === 0n) {
      this.rematch = this.rematch.map((vote, i) => vote || inputs[i] === "Rematch");
      if (this.rematch.every(Boolean))
        Object.assign(this, new SparkshiftRace(), { number: (this.number + 1) >>> 0 });
      return;
    }
    this.pilots.forEach((p, i) => p.step(inputs[i]));
    this.pilots.forEach((p, i) => {
      const bit = 1n << BigInt(p.from);
      if (p.phase !== 0 || !(this.remaining & bit)) return;
      this.remaining &= ~bit;
      const points = CELLS.includes(p.from) ? 10 : 2;
      const other = this.pilots[1 - i];
      if (p.from === other.from && p.to === other.to && p.phase === other.phase)
        this.scores = this.scores.map((s) => s + points / 2);
      else this.scores[i] += points;
    });
  }
}

/** Nearest-pickup BFS with the same neighbor ordering as the Rust bot. */
export function sparkshiftBotInput(race, player) {
  if (race == null || player == null) return "Idle";
  if (race.remaining === 0n) return "Rematch";
  const p = race.pilots[player];
  if (p.phase !== 0) return toward(p.from, p.to);
  const seen = new Set([p.from]),
    queue = [[p.from, "Idle"]];
  for (let i = 0; i < queue.length; i++) {
    const [node, first] = queue[i];
    if (race.remaining & (1n << BigInt(node))) return first;
    for (const next of EXITS[node])
      if (!seen.has(next)) {
        seen.add(next);
        queue.push([next, first === "Idle" ? toward(node, next) : first]);
      }
  }
  return "Idle";
}

export function createSparkshiftClient(url, options = {}) {
  return new KardynNetClient({
    ...options,
    url,
    protocolId: SPARKSHIFT_PROTOCOL,
    defaultInput: "Idle",
    decodeState: (state) => new SparkshiftRace(state),
    cloneState: (state) => state.clone(),
    valid: (state) => state.valid(),
    resetPrediction: (previous, next) => previous.number !== next.number,
  });
}

/** Complete one live match using the same local prediction and bot as the page.
 * Returns the authoritative final race; the grace period lets the other peer report. */
export async function runSparkshiftBrowserMatch({
  url,
  timeoutMs = 120000,
  finishGraceMs = 500,
  signal,
  onState,
  ...options
}) {
  if (signal?.aborted) throw new Error("Match aborted");
  const client = createSparkshiftClient(url, options);
  return new Promise((resolve, reject) => {
    const start = Date.now();
    let finished = null;
    let finishAt = 0;
    let settled = false;
    const finish = (error) => {
      if (settled) return;
      settled = true;
      clearInterval(timer);
      signal?.removeEventListener("abort", abort);
      client.leave();
      if (error) reject(error);
      else resolve(finished);
    };
    const abort = () => finish(new Error("Match aborted"));
    const timer = setInterval(() => {
      try {
        if (signal?.aborted) throw new Error("Match aborted");
        if (Date.now() - start > timeoutMs) throw new Error("Sparkshift match timed out");
        client.step(finished ? "Idle" : sparkshiftBotInput(client.predicted(), client.player));
        onState?.(client);
        if (settled) return;
        if (["full", "disconnected"].includes(client.status) && !finished)
          throw new Error(`Sparkshift connection ${client.status}`);
        if (!finished && client.latest?.remaining === 0n) {
          finished = client.latest.clone();
          finishAt = Date.now();
        }
        if (finished && Date.now() - finishAt >= finishGraceMs) {
          finish();
        }
      } catch (error) {
        finish(error);
      }
    }, 1000 / 60);
    signal?.addEventListener("abort", abort, { once: true });
  });
}

export function mountSparkshiftPage({ document = globalThis.document, window = globalThis } = {}) {
  const canvas = document.querySelector("canvas");
  if (!canvas) return;
  const ctx = canvas.getContext("2d");
  if (!ctx) return;
  const endpoint = document.querySelector("#endpoint");
  endpoint.value = new URLSearchParams(window.location.search).get("ws") ?? "ws://127.0.0.1:47718";
  const status = document.querySelector("#status"),
    scores = document.querySelector("#scores");
  const diagnostics = document.querySelector("#diagnostics");
  let client = null,
    debug = false,
    resumed = false,
    running = false,
    disposed = false,
    restoreConnection = false,
    timer = null,
    frame = null;
  const keys = new Set();
  const listeners = [];
  const listen = (target, type, callback) => {
    target.addEventListener(type, callback);
    listeners.push(() => target.removeEventListener(type, callback));
  };
  const interactive = (target) =>
    target?.isContentEditable || target?.closest?.("input, textarea, select, button, [contenteditable]");
  const connect = () => {
    if (!running) return;
    keys.clear();
    try {
      if (client?.status === "disconnected" && client.token && client.url === endpoint.value)
        client.reconnect();
      else {
        client?.leave();
        client = createSparkshiftClient(endpoint.value);
      }
      resumed = false;
    } catch (error) {
      status.textContent = error.message;
    }
  };
  listen(document.querySelector("form"), "submit", (event) => {
    event.preventDefault();
    connect();
  });
  listen(window, "keydown", (event) => {
    if (
      !running ||
      event.defaultPrevented ||
      event.isComposing ||
      event.altKey ||
      event.ctrlKey ||
      event.metaKey ||
      interactive(event.target) ||
      interactive(document.activeElement)
    ) {
      keys.clear();
      return;
    }
    if (event.code === "F3") {
      event.preventDefault();
      if (!event.repeat) debug = !debug;
    }
    if (["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Enter", "NumpadEnter", "Space"].includes(event.code))
      event.preventDefault();
    if (
      ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "KeyW", "KeyS", "KeyA", "KeyD", "Enter", "NumpadEnter"].includes(event.code)
    )
      keys.add(event.code);
  });
  listen(window, "keyup", (event) => keys.delete(event.code));
  listen(window, "blur", () => keys.clear());
  listen(document, "focusin", (event) => {
    if (interactive(event.target)) keys.clear();
  });
  listen(document, "visibilitychange", () => {
    if (document.hidden) keys.clear();
  });
  const stop = () => {
    running = false;
    window.clearInterval(timer);
    window.cancelAnimationFrame(frame);
    keys.clear();
    client?.leave();
  };
  const dispose = () => {
    if (disposed) return;
    disposed = true;
    stop();
    for (const remove of listeners) remove();
  };
  listen(window, "pagehide", (event) => {
    if (event.persisted) {
      restoreConnection = client !== null;
      stop();
    } else dispose();
  });
  listen(window, "pageshow", (event) => {
    if (!event.persisted || disposed) return;
    start();
    if (restoreConnection) connect();
    restoreConnection = false;
  });
  const input = () =>
    keys.has("Enter") || keys.has("NumpadEnter")
      ? "Rematch"
      : ([
          ["ArrowUp", "KeyW", "Up"],
          ["ArrowDown", "KeyS", "Down"],
          ["ArrowLeft", "KeyA", "Left"],
          ["ArrowRight", "KeyD", "Right"],
        ].find(([a, b]) => keys.has(a) || keys.has(b))?.[2] ?? "Idle");
  const step = () => {
    if (!running || !client) return;
    try {
      if (client.status === "disconnected" && client.token && !resumed) {
        resumed = true;
        client.reconnect();
      }
      client.step(input());
      if (["playing", "waiting"].includes(client.status)) resumed = false;
    } catch (error) {
      status.textContent = error.message;
    }
  };
  function render() {
    if (!running) return;
    const race = client?.predicted() ?? new SparkshiftRace();
    const mint = "#2bffc2",
      pink = "#ff3b64";
    ctx.fillStyle = "#0e1329";
    ctx.fillRect(0, 0, 560, 700);
    const xy = (node) => [64 + (node % 7) * 72, 64 + Math.floor(node / 7) * 72];
    ctx.strokeStyle = "#253958";
    ctx.lineWidth = 12;
    ctx.lineCap = "round";
    EXITS.forEach((neighbors, n) =>
      neighbors
        .filter((to) => to > n)
        .forEach((to) => {
          ctx.beginPath();
          ctx.moveTo(...xy(n));
          ctx.lineTo(...xy(to));
          ctx.stroke();
        }),
    );
    for (let n = 0; n < 63; n++)
      if (race.remaining & (1n << BigInt(n))) {
        const [x, y] = xy(n),
          gold = CELLS.includes(n),
          r = gold ? 10 : 5;
        ctx.fillStyle = gold ? "#ffd76a" : "#b8ccff";
        ctx.beginPath();
        ctx.moveTo(x, y - r);
        ctx.lineTo(x + r, y);
        ctx.lineTo(x, y + r);
        ctx.lineTo(x - r, y);
        ctx.closePath();
        ctx.fill();
      }
    race.pilots.forEach((p, i) => {
      const a = xy(p.from),
        b = xy(p.to),
        t = p.phase / BEAT;
      ctx.save();
      ctx.translate(a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t);
      ctx.fillStyle = i === 0 ? mint : pink;
      ctx.shadowBlur = 18;
      ctx.shadowColor = ctx.fillStyle;
      if (i === 0) {
        ctx.rotate(p.from === p.to ? 0 : Math.atan2(b[1] - a[1], b[0] - a[0]));
        ctx.beginPath();
        ctx.moveTo(19, 0);
        ctx.lineTo(-13, -12);
        ctx.lineTo(-7, 0);
        ctx.lineTo(-13, 12);
        ctx.closePath();
        ctx.fill();
      } else {
        ctx.fillRect(-11, -9, 22, 18);
        for (const x of [-14, 14])
          for (const y of [-12, 12]) {
            ctx.beginPath();
            ctx.arc(x, y, 5, 0, Math.PI * 2);
            ctx.fill();
          }
      }
      ctx.restore();
    });
    const count = [...race.remaining.toString(2)].filter((c) => c === "1").length;
    scores.textContent = `JET ${String(race.scores[0]).padStart(3, "0")}     DRONE ${String(race.scores[1]).padStart(3, "0")}     ${count} crystals`;
    scores.style.color = "#dfefff";
    status.textContent = !client
      ? "Connect to a native Sparkshift host"
      : race.remaining === 0n
        ? `${race.scores[0] === race.scores[1] ? "Tie" : race.scores[0] > race.scores[1] ? "Jet wins" : "Drone wins"}! Enter to vote for a rematch.`
        : client.status === "playing"
          ? `Race ${race.number} / You are ${client.player === 0 ? "the mint jet" : "the pink drone"}`
          : {
              connecting: "Connecting...",
              waiting: "Waiting for another pilot...",
              full: "Server full. Connect to try again.",
              disconnected: "Disconnected. Connect to retry.",
            }[client.status];
    diagnostics.hidden = !debug;
    diagnostics.textContent = client
      ? JSON.stringify({ status: client.status, player: client.player, ...client.stats() }, null, 2)
      : "Offline";
    frame = window.requestAnimationFrame(render);
  }
  function start() {
    if (running || disposed) return;
    running = true;
    timer = window.setInterval(step, 1000 / 60);
    frame = window.requestAnimationFrame(render);
  }
  start();
  if (new URLSearchParams(window.location.search).has("ws")) connect();
  return dispose;
}
if (typeof document !== "undefined") mountSparkshiftPage();

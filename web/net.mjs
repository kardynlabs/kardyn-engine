/** Fixed-tick KDN1 client. Call step once per simulation tick (normally 60 Hz). */
export const SCRIPT_SESSION_PROTOCOL = 0x4b444e01;
const MAX_BYTES = 1200;
const HISTORY = 32;
const TIMEOUT = 180;
const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { fatal: true });
const uuid = (value) =>
  typeof value === "string" &&
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(value);
const counter = (value) => Number.isSafeInteger(value) && value >= 0;

/** Parse JSON without rounding u64 game fields before the game can decode them. */
export function parseKardynPacket(text) {
  // JSON.parse validates the grammar first; source tokens preserve large integers.
  JSON.parse(text);
  let at = 0;
  const whitespace = () => {
    while (/\s/.test(text[at] ?? "") && at < text.length) at++;
  };
  function value() {
    whitespace();
    const start = at;
    if (text[at] === '"') {
      at++;
      while (at < text.length) {
        if (text[at++] === "\\") at++;
        else if (text[at - 1] === '"') break;
      }
      return JSON.parse(text.slice(start, at));
    }
    if (text[at] === "[" || text[at] === "{") {
      const object = text[at++] === "{";
      const result = object ? {} : [];
      whitespace();
      while (text[at] !== (object ? "}" : "]")) {
        let key;
        if (object) {
          key = value();
          whitespace();
          at++;
        }
        const item = value();
        if (object)
          Object.defineProperty(result, key, {
            value: item,
            enumerable: true,
            writable: true,
            configurable: true,
          });
        else result.push(item);
        whitespace();
        if (text[at] !== ",") break;
        at++;
      }
      at++;
      return result;
    }
    while (at < text.length && !/[\s,\]}]/.test(text[at])) at++;
    const token = text.slice(start, at);
    const parsed = JSON.parse(token);
    return /^-?\d+$/.test(token) && !Number.isSafeInteger(parsed) ? BigInt(token) : parsed;
  }
  return value();
}

export class KardynNetClient {
  constructor({
    url,
    protocolId,
    capacity = 2,
    WebSocket: Socket = globalThis.WebSocket,
    defaultInput = null,
    predict = (game, player, input) => game.predict?.(player, input),
    decodeState = (game) => game,
    cloneState = (game) => game.clone?.() ?? structuredClone(game),
    valid = () => true,
    resetPrediction = () => false,
    playerInputs = (game) => game?.inputs ?? [],
    encodeInput = (input) => input,
  } = {}) {
    if (!Socket) throw new Error("A WebSocket constructor is required");
    if (!counter(protocolId) || protocolId > 0xffffffff)
      throw new RangeError("Invalid protocol ID");
    if (!Number.isInteger(capacity) || capacity < 2 || capacity > 8)
      throw new RangeError("Capacity must be 2..8");
    if (!/^wss?:\/\//.test(url)) throw new TypeError("Expected a ws:// or wss:// URL");
    Object.assign(this, {
      url,
      protocolId,
      capacity,
      Socket,
      defaultInput,
      predictState: predict,
      decodeState,
      cloneState,
      valid,
      resetPrediction,
      playerInputs,
      encodeInput,
    });
    const nonceBytes = globalThis.crypto.getRandomValues(new Uint8Array(16));
    nonceBytes[6] = (nonceBytes[6] & 15) | 64;
    nonceBytes[8] = (nonceBytes[8] & 63) | 128;
    const nonceHex = [...nonceBytes].map((n) => n.toString(16).padStart(2, "0")).join("");
    this.nonce = `${nonceHex.slice(0, 8)}-${nonceHex.slice(8, 12)}-${nonceHex.slice(12, 16)}-${nonceHex.slice(16, 20)}-${nonceHex.slice(20)}`;
    this.token = null;
    this.player = null;
    this.status = "connecting";
    this.tick = 0;
    this.round = 0;
    this.serverTick = 0;
    this.latest = null;
    this.pending = [];
    this.incoming = [];
    this.last = 0;
    this.sent = 0;
    this.received = 0;
    this.ackDelay = null;
    this.resumeSeq = null;
    this.sequence = 0;
    this.ack = 0;
    this.submittedInput = undefined;
    this._open();
  }
  _open() {
    const socket = new this.Socket(this.url);
    this.socket = socket;
    socket.binaryType = "arraybuffer";
    const message = (event) => {
      if (
        socket !== this.socket ||
        ["full", "disconnected"].includes(this.status) ||
        this.incoming.length >= 64
      )
        return;
      try {
        const bytes =
          typeof event.data === "string" ? encoder.encode(event.data) : new Uint8Array(event.data);
        if (bytes.length > MAX_BYTES) return;
        this.incoming.push(parseKardynPacket(decoder.decode(bytes)));
      } catch {
        /* Malformed wire messages cannot change session state. */
      }
    };
    socket.addEventListener("message", message);
    const closed = () => {
      if (socket !== this.socket) return;
      this._disconnect();
    };
    socket.addEventListener("close", closed);
    socket.addEventListener("error", closed);
    this._removeSocketListeners = () => {
      socket.removeEventListener("message", message);
      socket.removeEventListener("close", closed);
      socket.removeEventListener("error", closed);
    };
  }
  _send(packet) {
    if (["full", "disconnected"].includes(this.status) || this.socket.readyState !== 1)
      return false;
    const text = JSON.stringify(["KDN1", this.protocolId, packet]);
    if (encoder.encode(text).length > MAX_BYTES)
      throw new RangeError("Kardyn message exceeds 1200 bytes");
    // Bound memory if a transport stalls instead of consuming writes.
    if (this.socket.bufferedAmount > 65536) {
      this._disconnect();
      return false;
    }
    try {
      this.socket.send(text);
      this.sent++;
      if (packet.Input || packet.Resume) this.sequence = (packet.Input ?? packet.Resume).seq;
      return true;
    } catch {
      this._disconnect();
      return false;
    }
  }
  _disconnect() {
    if (this.status !== "full") this.status = "disconnected";
    this.pending = [];
    this.incoming = [];
    this.submittedInput = undefined;
    this._removeSocketListeners?.();
    this._removeSocketListeners = null;
    try {
      this.socket.close();
    } catch {
      /* A failed transport must still release its callbacks and session work. */
    }
  }
  _receive(envelope) {
    if (
      ["full", "disconnected"].includes(this.status) ||
      !Array.isArray(envelope) ||
      envelope.length !== 3 ||
      envelope[0] !== "KDN1" ||
      envelope[1] !== this.protocolId
    )
      return;
    const packet = envelope[2];
    if (!packet || typeof packet !== "object" || Object.keys(packet).length !== 1) return;
    this.received++;
    const welcome = packet.Welcome;
    if (
      welcome &&
      welcome.nonce === this.nonce &&
      this.token === null &&
      uuid(welcome.token) &&
      counter(welcome.slot) &&
      welcome.slot < this.capacity
    ) {
      this.token = welcome.token;
      this.player = welcome.slot;
      this.last = this.tick;
      this.status = "waiting";
    } else if (packet.Full === this.nonce && this.token === null) {
      this.status = "full";
      this._disconnect();
    } else if (packet.State) {
      const state = packet.State;
      if (
        state.token !== this.token ||
        this.token === null ||
        !counter(state.tick) ||
        !counter(state.round) ||
        !counter(state.ack) ||
        state.ack === 0 ||
        state.ack >= this.tick ||
        state.ack > this.sequence ||
        state.ack < this.ack ||
        state.round < this.round ||
        !Object.hasOwn(state, "game") ||
        typeof state.playing !== "boolean" ||
        (this.resumeSeq !== null && state.ack < this.resumeSeq) ||
        (this.latest !== null && state.tick <= this.serverTick)
      )
        return;
      let game, reset;
      try {
        game = this.decodeState(state.game);
        if (!this.valid(game)) return;
        reset =
          this.round !== state.round ||
          (this.latest !== null && this.resetPrediction(this.latest, game));
      } catch {
        return;
      }
      if (reset) this.pending = [];
      this.round = state.round;
      this.ack = state.ack;
      this.pending = this.pending.filter(([seq]) => seq > state.ack);
      this.resumeSeq = null;
      this.ackDelay = this.tick - state.ack;
      this.serverTick = state.tick;
      this.latest = game;
      this.last = this.tick;
      this.status = state.playing ? "playing" : "waiting";
    }
  }
  step(input = this.submittedInput ?? this.defaultInput) {
    this.submittedInput = undefined;
    if (this.status === "full" || this.status === "disconnected") return;
    if (!counter(this.tick + 1)) {
      this._disconnect();
      return;
    }
    this.tick++;
    for (const packet of this.incoming.splice(0)) this._receive(packet);
    if (this.tick - this.last >= TIMEOUT) {
      this._disconnect();
      return;
    }
    if (this.status === "full" || this.status === "disconnected") return;
    if (this.token !== null) {
      if (this.resumeSeq !== null) {
        this._send({ Resume: { token: this.token, seq: this.tick, round: this.round } });
        return;
      }
      const control = this.status === "playing" ? this.encodeInput(input) : this.defaultInput;
      if (
        this._send({
          Input: { token: this.token, seq: this.tick, round: this.round, input: control },
        }) &&
        this.status === "playing"
      ) {
        this.pending.push([this.tick, structuredClone(control)]);
        if (this.pending.length > HISTORY) this.pending.shift();
      }
    } else if (this.status === "connecting" && (this.tick - 1) % 12 === 0) {
      this._send(
        this.capacity === 2
          ? { Join: this.nonce }
          : { JoinSized: { nonce: this.nonce, capacity: this.capacity } },
      );
    }
  }
  predicted() {
    if (this.latest === null) return null;
    const game = this.cloneState(this.latest);
    if (this.status === "playing")
      for (const [, input] of this.pending) this.predictState(game, this.player, input);
    return game;
  }
  predict(player, input) {
    const game = this.predicted();
    if (game !== null && counter(player) && player < this.capacity)
      this.predictState(game, player, input);
    return game;
  }
  reconnect() {
    if (this.status !== "disconnected" || this.token === null)
      throw new Error("No disconnected session to reconnect");
    this.status = "connecting";
    this.resumeSeq = this.tick + 1;
    this.last = this.tick;
    this.pending = [];
    this.incoming = [];
    this.submittedInput = undefined;
    try {
      this._open();
    } catch (error) {
      this._disconnect();
      throw error;
    }
  }
  leave() {
    if (this.token !== null) this._send({ Leave: this.token });
    this.token = null;
    this.player = null;
    this.status = "disconnected";
    this._disconnect();
    this.latest = null;
    this.resumeSeq = null;
    this.ackDelay = null;
  }
  stats() {
    return {
      sent: this.sent,
      received: this.received,
      unacked: this.pending.length,
      delayedTicks: this.ackDelay,
      snapshotAge: this.latest === null ? null : this.tick - this.last,
      round: this.round,
    };
  }
}

/** Script input snapshots shared by the browser player and kardyn host. */
export function createScriptSessionClient({
  url,
  capacity = 2,
  protocolId = SCRIPT_SESSION_PROTOCOL,
  WebSocket,
}) {
  return new KardynNetClient({
    url,
    capacity,
    protocolId,
    WebSocket,
    defaultInput: { buttons: 0, axes: [0, 0] },
    valid: (game) =>
      Array.isArray(game?.inputs) &&
      game.inputs.length === capacity &&
      game.inputs.every(networkInput),
    predict(game, player, input) {
      if (game?.inputs && player < game.inputs.length)
        game.inputs[player] = structuredClone(input);
    },
  });
}

function networkInput(input) {
  return (
    input &&
    typeof input === "object" &&
    Object.keys(input).length === 2 &&
    Object.hasOwn(input, "buttons") &&
    Object.hasOwn(input, "axes") &&
    Number.isInteger(input.buttons) &&
    input.buttons >= 0 &&
    input.buttons <= 0xffffffff &&
    Array.isArray(input.axes) &&
    input.axes.length === 2 &&
    input.axes.every((axis) => Number.isFinite(axis) && Math.abs(axis) <= 1)
  );
}
/** Matches sdk/kardyn.d.ts NetworkApi. Submission replaces this tick's input;
 * the host still owns the fixed clock and must call client.step(). */
export function createWorldNetworkAdapter(client) {
  return {
    snapshot() {
      const online = client.token !== null && ["waiting", "playing"].includes(client.status);
      const inputs = online ? client.playerInputs(client.latest) : [];
      return {
        online,
        tick: client.serverTick,
        localPlayerId: online ? client.player : null,
        players: inputs.flatMap((entry, playerId) => {
          const input = entry?.input ?? entry;
          return networkInput(input)
            ? [{ playerId: entry?.playerId ?? playerId, input: structuredClone(input) }]
            : [];
        }),
      };
    },
    submitInput(input) {
      if (!["waiting", "playing"].includes(client.status) || !networkInput(input)) return false;
      client.submittedInput = structuredClone(input);
      return true;
    },
  };
}

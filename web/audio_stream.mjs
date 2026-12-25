// Bounded HTTP Range PCM WAV audio streaming for browser playback.
// Supports uncompressed 8-bit unsigned and 16-bit signed mono/stereo RIFF WAVE clips
// without downloading or decoding the full file into memory.

export const DEFAULT_HEADER_PROBE_BYTES = 4096;
export const DEFAULT_CHUNK_FRAMES = 8192;
export const DEFAULT_LOOKAHEAD_CHUNKS = 3;
export const MAX_WAV_HEADER_CHUNKS = 4096;

const EMPTY_BYTES = new Uint8Array(0);
const INV_I16_MAX = 32767;

function toUint8Array(input) {
  if (input instanceof Uint8Array) return input;
  if (ArrayBuffer.isView(input)) {
    return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
  }
  if (input instanceof ArrayBuffer) return new Uint8Array(input);
  throw new TypeError("WAV input must be an ArrayBuffer or typed array");
}

function readAscii4(bytes, offset) {
  return String.fromCharCode(
    bytes[offset],
    bytes[offset + 1],
    bytes[offset + 2],
    bytes[offset + 3],
  );
}

function isAbortError(error, signal) {
  return Boolean(signal?.aborted) || error?.name === "AbortError";
}

function makeIoError(message, alreadyCounted = false) {
  const err = new Error(message);
  if (alreadyCounted) err._streamIoCounted = true;
  return err;
}

/** Parse an HTTP Content-Range header such as "bytes 0-4095/1048576" or "bytes 0-4095/*". */
export function parseContentRange(header) {
  if (typeof header !== "string") return null;
  const match = /^bytes\s+(\d+)-(\d+)\/(\d+|\*)$/i.exec(header.trim());
  if (!match) return null;
  const start = Number(match[1]);
  const end = Number(match[2]);
  const total = match[3] === "*" ? null : Number(match[3]);
  if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end) || end < start) return null;
  if (total !== null && (!Number.isSafeInteger(total) || end >= total)) return null;
  return { start, end, total };
}

function validateFmtFields(format, channels, sampleRate, blockAlign, bitsPerSample) {
  if (format !== 1) {
    throw new Error("Invalid WAV: only uncompressed PCM (format=1) WAV files are supported");
  }
  if (channels !== 1 && channels !== 2) {
    throw new Error("Invalid WAV: only mono and stereo (1 or 2 channels) are supported");
  }
  if (!Number.isFinite(sampleRate) || sampleRate <= 0) {
    throw new Error("Invalid WAV: invalid sample rate");
  }
  if (bitsPerSample !== 8 && bitsPerSample !== 16) {
    throw new Error("Invalid WAV: only 8-bit and 16-bit PCM WAV files are supported");
  }
  const expectedBlockAlign = channels * (bitsPerSample / 8);
  if (blockAlign !== expectedBlockAlign) {
    throw new Error("Invalid WAV: blockAlign does not match channels and bitsPerSample");
  }
}

function finalizeWavHeader(fmt, riffSize, riffEnd, dataOffset, dataSize, totalBytes = null) {
  if (!fmt) {
    throw new Error("Invalid WAV: missing fmt chunk");
  }
  if (dataOffset === null || dataSize === null) {
    throw new Error("Invalid WAV: missing data chunk");
  }
  if (dataOffset + dataSize > riffEnd) {
    throw new Error("Invalid WAV: truncated data chunk payload");
  }
  if (totalBytes !== null && dataOffset + dataSize > totalBytes) {
    throw new Error("Invalid WAV: truncated data chunk payload");
  }
  if (dataSize % fmt.blockAlign !== 0) {
    throw new Error("Invalid WAV: data chunk length is not aligned to blockAlign");
  }
  const totalFrames = dataSize / fmt.blockAlign;
  return {
    format: fmt.format,
    channels: fmt.channels,
    sampleRate: fmt.sampleRate,
    byteRate: fmt.byteRate,
    blockAlign: fmt.blockAlign,
    bitsPerSample: fmt.bitsPerSample,
    riffSize,
    riffEnd,
    dataOffset,
    dataSize,
    totalFrames,
    duration: totalFrames / fmt.sampleRate,
  };
}

/**
 * Validate and parse a RIFF/WAVE PCM header from an in-memory buffer or prefix.
 * When `totalFileBytes` is null, `bytes` must cover the full RIFF payload.
 * When `totalFileBytes` is provided, `bytes` only needs to cover chunks up to `fmt ` and `data`.
 */
export function parseWavHeader(input, totalFileBytes = null) {
  const bytes = toUint8Array(input);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);

  if (bytes.byteLength >= 4 && readAscii4(bytes, 0) === "OggS") {
    throw new Error(
      "Unsupported audio stream: streaming supports uncompressed 8-bit/16-bit PCM WAV files only (not OGG)",
    );
  }

  const effectiveSize = totalFileBytes === null ? bytes.byteLength : totalFileBytes;
  if (!Number.isSafeInteger(effectiveSize) || effectiveSize < 44 || bytes.byteLength < 12) {
    throw new Error("Invalid WAV: missing RIFF/WAVE header");
  }
  if (readAscii4(bytes, 0) !== "RIFF" || readAscii4(bytes, 8) !== "WAVE") {
    throw new Error("Invalid WAV: missing RIFF/WAVE header");
  }

  const riffSize = view.getUint32(4, true);
  const riffEnd = 8 + riffSize;
  if (!Number.isSafeInteger(riffEnd) || riffEnd < 44 || riffEnd > effectiveSize) {
    throw new Error("Invalid WAV: truncated RIFF payload");
  }

  let pos = 12;
  let chunkCount = 0;
  let fmt = null;
  let dataOffset = null;
  let dataSize = null;

  while (pos + 8 <= riffEnd) {
    chunkCount++;
    if (chunkCount > MAX_WAV_HEADER_CHUNKS) {
      throw new Error("Invalid WAV: too many WAV chunks");
    }
    if (pos + 8 > bytes.byteLength) {
      throw new Error("Invalid WAV: truncated WAV chunk header");
    }
    const tag = readAscii4(bytes, pos);
    const size = view.getUint32(pos + 4, true);
    const payloadStart = pos + 8;
    const payloadEnd = payloadStart + size;
    if (!Number.isSafeInteger(payloadEnd) || payloadEnd > riffEnd) {
      throw new Error("Invalid WAV: truncated WAV chunk payload");
    }

    if (tag === "fmt ") {
      if (size < 16) {
        throw new Error("Invalid WAV: fmt chunk too short");
      }
      if (payloadStart + 16 > bytes.byteLength) {
        throw new Error("Invalid WAV: truncated fmt chunk");
      }
      const format = view.getUint16(payloadStart, true);
      const channels = view.getUint16(payloadStart + 2, true);
      const sampleRate = view.getUint32(payloadStart + 4, true);
      const byteRate = view.getUint32(payloadStart + 8, true);
      const blockAlign = view.getUint16(payloadStart + 12, true);
      const bitsPerSample = view.getUint16(payloadStart + 14, true);
      validateFmtFields(format, channels, sampleRate, blockAlign, bitsPerSample);
      fmt = { format, channels, sampleRate, byteRate, blockAlign, bitsPerSample };
    } else if (tag === "data") {
      dataOffset = payloadStart;
      dataSize = size;
      if (totalFileBytes === null && payloadEnd > bytes.byteLength) {
        throw new Error("Invalid WAV: truncated data chunk payload");
      }
    }

    const padded = size + (size % 2);
    pos = payloadStart + padded;

    if (fmt && dataOffset !== null) {
      break;
    }
  }

  return finalizeWavHeader(fmt, riffSize, riffEnd, dataOffset, dataSize, effectiveSize);
}

/**
 * Decode raw interleaved 8-bit unsigned or 16-bit signed PCM WAV frames into mono Float32Array
 * samples in [-1, 1], matching native mono mixdown before mixer panning.
 */
export function decodePcmToMonoFloat32(rawInput, header, out = null) {
  const raw = toUint8Array(rawInput);
  const { channels, bitsPerSample, blockAlign } = header;
  if (!blockAlign || raw.byteLength % blockAlign !== 0) {
    throw new Error("PCM chunk byte length is not aligned to blockAlign");
  }
  const frames = raw.byteLength / blockAlign;
  const target = out && out.length >= frames ? out : new Float32Array(frames);

  if (bitsPerSample === 16) {
    const view = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
    if (channels === 1) {
      for (let i = 0; i < frames; i++) {
        const s = view.getInt16(i * 2, true) / INV_I16_MAX;
        target[i] = s < -1 ? -1 : s > 1 ? 1 : s;
      }
    } else {
      for (let i = 0; i < frames; i++) {
        const o = i * 4;
        const s0 = view.getInt16(o, true) / INV_I16_MAX;
        const s1 = view.getInt16(o + 2, true) / INV_I16_MAX;
        const avg = (s0 + s1) * 0.5;
        target[i] = avg < -1 ? -1 : avg > 1 ? 1 : avg;
      }
    }
  } else if (bitsPerSample === 8) {
    if (channels === 1) {
      for (let i = 0; i < frames; i++) {
        target[i] = (raw[i] - 128) / 128;
      }
    } else {
      for (let i = 0; i < frames; i++) {
        const o = i * 2;
        target[i] = (raw[o] - 128 + (raw[o + 1] - 128)) / 256;
      }
    }
  } else {
    throw new Error("Unsupported PCM bitsPerSample");
  }

  return frames === target.length ? target : target.subarray(0, frames);
}

/**
 * Bounded sequential byte reader for servers that return HTTP 200 OK instead of 206.
 * Streams through response.body.getReader() without buffering the full audio payload
 * or calling decodeAudioData.
 */
class FallbackStreamSource {
  constructor(url, fetchImpl, stats, initialResponse = null) {
    this.url = url;
    this.fetchImpl = fetchImpl;
    this.stats = stats;
    this.reader = null;
    this.cursor = 0;
    this.remainder = EMPTY_BYTES;
    this.done = false;
    this.bufferedBytes = null;
    this.closed = false;
    if (initialResponse) {
      this._attachResponse(initialResponse);
    }
  }

  _attachResponse(response) {
    if (response.body && typeof response.body.getReader === "function") {
      this.reader = response.body.getReader();
      this.cursor = 0;
      this.remainder = EMPTY_BYTES;
      this.done = false;
      this.bufferedBytes = null;
    } else {
      this.reader = null;
      this.done = true;
      this._pendingArrayBufferResponse = response;
    }
  }

  async _ensureBuffered(signal) {
    if (this.bufferedBytes) return this.bufferedBytes;
    const response = this._pendingArrayBufferResponse;
    this._pendingArrayBufferResponse = null;
    if (!response) return EMPTY_BYTES;
    if (signal?.aborted) throw makeAbortError();
    const bytes = new Uint8Array(await response.arrayBuffer());
    if (this.stats) this.stats.bytesFetched += bytes.byteLength;
    this.bufferedBytes = bytes;
    return bytes;
  }

  async _openFresh(signal) {
    await this.cancelReader();
    if (signal?.aborted || this.closed) throw makeAbortError();
    if (this.stats) this.stats.rangeRequests++;
    let response;
    try {
      response = await this.fetchImpl(this.url, { signal });
    } catch (error) {
      if (isAbortError(error, signal)) throw error;
      if (this.stats) this.stats.ioErrors++;
      throw makeIoError(error?.message || `Fetch failed: ${this.url}`, true);
    }
    if (!response.ok) {
      if (this.stats) this.stats.ioErrors++;
      throw makeIoError(`HTTP ${response.status}: ${this.url}`, true);
    }
    this._attachResponse(response);
  }

  async readRange(targetStart, targetLen, signal) {
    if (this.closed || signal?.aborted) throw makeAbortError();
    if (targetLen <= 0) return { bytes: EMPTY_BYTES, truncated: false };

    if (this.bufferedBytes || this._pendingArrayBufferResponse) {
      const full = await this._ensureBuffered(signal);
      if (targetStart >= full.byteLength) {
        return { bytes: EMPTY_BYTES, truncated: true };
      }
      const end = Math.min(full.byteLength, targetStart + targetLen);
      const slice = full.subarray(targetStart, end);
      return { bytes: slice, truncated: slice.byteLength < targetLen };
    }

    if (!this.reader || targetStart < this.cursor) {
      await this._openFresh(signal);
      if (this._pendingArrayBufferResponse) {
        return this.readRange(targetStart, targetLen, signal);
      }
    }

    const out = new Uint8Array(targetLen);
    let written = 0;

    while (written < targetLen) {
      if (this.closed || signal?.aborted) throw makeAbortError();
      if (this.remainder.byteLength === 0) {
        if (this.done || !this.reader) break;
        let result;
        try {
          result = await this.reader.read();
        } catch (error) {
          if (isAbortError(error, signal) || this.closed) throw makeAbortError();
          if (this.stats) this.stats.ioErrors++;
          throw makeIoError(error?.message || `Stream read failed: ${this.url}`, true);
        }
        if (result.done || !result.value) {
          this.done = true;
          break;
        }
        const chunk = toUint8Array(result.value);
        if (this.stats) this.stats.bytesFetched += chunk.byteLength;
        this.remainder = chunk;
      }

      if (this.cursor < targetStart) {
        const skip = Math.min(this.remainder.byteLength, targetStart - this.cursor);
        this.remainder = this.remainder.subarray(skip);
        this.cursor += skip;
        continue;
      }

      const take = Math.min(this.remainder.byteLength, targetLen - written);
      out.set(this.remainder.subarray(0, take), written);
      written += take;
      this.remainder = this.remainder.subarray(take);
      this.cursor += take;
    }

    return {
      bytes: written === targetLen ? out : out.subarray(0, written),
      truncated: written < targetLen,
    };
  }

  async cancelReader() {
    this.done = true;
    this.remainder = EMPTY_BYTES;
    const reader = this.reader;
    this.reader = null;
    if (reader) {
      try {
        await reader.cancel();
      } catch {
        // Ignore cancellation errors on already-closed readers.
      }
    }
  }

  close() {
    this.closed = true;
    this.bufferedBytes = null;
    this._pendingArrayBufferResponse = null;
    void this.cancelReader();
  }
}

function makeAbortError() {
  const err = new Error("Audio stream aborted");
  err.name = "AbortError";
  return err;
}

async function fetchRangeWindow(url, start, end, fetchImpl, signal, stats) {
  if (signal?.aborted) throw makeAbortError();
  if (stats) stats.rangeRequests++;
  let response;
  try {
    response = await fetchImpl(url, {
      headers: { Range: `bytes=${start}-${end}` },
      signal,
    });
  } catch (error) {
    if (isAbortError(error, signal)) throw error;
    if (stats) stats.ioErrors++;
    throw makeIoError(error?.message || `Fetch failed: ${url}`, true);
  }
  if (!response.ok && response.status !== 206) {
    if (stats) stats.ioErrors++;
    throw makeIoError(`HTTP ${response.status}: ${url}`, true);
  }
  return response;
}

/**
 * Probe and validate a remote WAV header using bounded HTTP Range requests.
 * Falls back cleanly to incremental ReadableStream probing if the server returns 200 OK.
 */
export async function probeWavHeader(url, options = {}) {
  const {
    fetchImpl = globalThis.fetch,
    signal,
    probeBytes = DEFAULT_HEADER_PROBE_BYTES,
    stats = null,
    keepFallbackSource = false,
  } = options;

  if (typeof fetchImpl !== "function") {
    throw new Error("Fetch API is unavailable for WAV streaming");
  }

  const boundedProbe = Math.max(64, Math.floor(probeBytes));
  const firstResponse = await fetchRangeWindow(url, 0, boundedProbe - 1, fetchImpl, signal, stats);

  if (firstResponse.status === 200) {
    const contentLengthHeader = firstResponse.headers?.get?.("content-length");
    const contentLength =
      contentLengthHeader !== null && contentLengthHeader !== undefined
        ? Number(contentLengthHeader)
        : null;
    const knownTotal =
      contentLength !== null && Number.isSafeInteger(contentLength) && contentLength >= 0
        ? contentLength
        : null;

    const fallback = new FallbackStreamSource(url, fetchImpl, stats, firstResponse);
    try {
      const header = await probeViaSequentialSource(fallback, knownTotal, signal);
      header.supportsRange = false;
      header.totalBytes = knownTotal ?? fallback.bufferedBytes?.byteLength ?? null;
      if (keepFallbackSource) {
        return { header, fallbackSource: fallback };
      }
      fallback.close();
      return header;
    } catch (error) {
      fallback.close();
      throw error;
    }
  }

  // HTTP 206 Partial Content (or Range-compatible response).
  const rangeInfo = parseContentRange(firstResponse.headers?.get?.("content-range"));
  const totalSize = rangeInfo?.total ?? null;
  let winBytes = new Uint8Array(await firstResponse.arrayBuffer());
  if (stats) stats.bytesFetched += winBytes.byteLength;
  let winStart = rangeInfo?.start ?? 0;

  if (winStart !== 0) {
    throw new Error("Invalid HTTP 206 response: expected range starting at byte 0");
  }

  if (winBytes.byteLength >= 4 && readAscii4(winBytes, 0) === "OggS") {
    throw new Error(
      "Unsupported audio stream: streaming supports uncompressed 8-bit/16-bit PCM WAV files only (not OGG)",
    );
  }
  if (winBytes.byteLength < 12) {
    throw new Error("Invalid WAV: missing RIFF/WAVE header");
  }
  if (readAscii4(winBytes, 0) !== "RIFF" || readAscii4(winBytes, 8) !== "WAVE") {
    throw new Error("Invalid WAV: missing RIFF/WAVE header");
  }

  const headView = new DataView(winBytes.buffer, winBytes.byteOffset, winBytes.byteLength);
  const riffSize = headView.getUint32(4, true);
  const riffEnd = 8 + riffSize;
  if (!Number.isSafeInteger(riffEnd) || riffEnd < 44) {
    throw new Error("Invalid WAV: truncated RIFF payload");
  }
  if (totalSize !== null && (totalSize < 44 || riffEnd > totalSize)) {
    throw new Error("Invalid WAV: truncated RIFF payload");
  }

  async function ensureSlice(offset, length) {
    if (offset >= winStart && offset + length <= winStart + winBytes.byteLength) {
      const local = offset - winStart;
      return winBytes.subarray(local, local + length);
    }
    const fetchEnd = Math.min(riffEnd - 1, offset + Math.max(length, boundedProbe) - 1);
    if (fetchEnd < offset) {
      throw new Error("Invalid WAV: truncated WAV chunk payload");
    }
    const response = await fetchRangeWindow(url, offset, fetchEnd, fetchImpl, signal, stats);
    if (response.status === 200) {
      const full = new Uint8Array(await response.arrayBuffer());
      if (stats) stats.bytesFetched += full.byteLength;
      if (offset + length > full.byteLength) {
        throw new Error("Invalid WAV: truncated WAV chunk payload");
      }
      winStart = 0;
      winBytes = full;
      return winBytes.subarray(offset, offset + length);
    }
    const chunk = new Uint8Array(await response.arrayBuffer());
    if (stats) stats.bytesFetched += chunk.byteLength;
    if (chunk.byteLength < length) {
      throw new Error("Invalid WAV: truncated WAV chunk payload");
    }
    winStart = offset;
    winBytes = chunk;
    return winBytes.subarray(0, length);
  }

  let pos = 12;
  let chunkCount = 0;
  let fmt = null;
  let dataOffset = null;
  let dataSize = null;

  while (pos + 8 <= riffEnd) {
    chunkCount++;
    if (chunkCount > MAX_WAV_HEADER_CHUNKS) {
      throw new Error("Invalid WAV: too many WAV chunks");
    }
    const hdr = await ensureSlice(pos, 8);
    const hdrView = new DataView(hdr.buffer, hdr.byteOffset, hdr.byteLength);
    const tag = readAscii4(hdr, 0);
    const size = hdrView.getUint32(4, true);
    const payloadStart = pos + 8;
    const payloadEnd = payloadStart + size;
    if (!Number.isSafeInteger(payloadEnd) || payloadEnd > riffEnd) {
      throw new Error("Invalid WAV: truncated WAV chunk payload");
    }

    if (tag === "fmt ") {
      if (size < 16) {
        throw new Error("Invalid WAV: fmt chunk too short");
      }
      const fmtBytes = await ensureSlice(payloadStart, 16);
      const fv = new DataView(fmtBytes.buffer, fmtBytes.byteOffset, fmtBytes.byteLength);
      const format = fv.getUint16(0, true);
      const channels = fv.getUint16(2, true);
      const sampleRate = fv.getUint32(4, true);
      const byteRate = fv.getUint32(8, true);
      const blockAlign = fv.getUint16(12, true);
      const bitsPerSample = fv.getUint16(14, true);
      validateFmtFields(format, channels, sampleRate, blockAlign, bitsPerSample);
      fmt = { format, channels, sampleRate, byteRate, blockAlign, bitsPerSample };
    } else if (tag === "data") {
      dataOffset = payloadStart;
      dataSize = size;
    }

    const padded = size + (size % 2);
    pos = payloadStart + padded;

    if (fmt && dataOffset !== null) {
      break;
    }
  }

  const header = finalizeWavHeader(fmt, riffSize, riffEnd, dataOffset, dataSize, totalSize);
  header.supportsRange = true;
  header.totalBytes = totalSize;
  return keepFallbackSource ? { header, fallbackSource: null } : header;
}

async function probeViaSequentialSource(source, knownTotal, signal) {
  const { bytes: prefix } = await source.readRange(0, 12, signal);
  if (prefix.byteLength >= 4 && readAscii4(prefix, 0) === "OggS") {
    throw new Error(
      "Unsupported audio stream: streaming supports uncompressed 8-bit/16-bit PCM WAV files only (not OGG)",
    );
  }
  if (prefix.byteLength < 12 || readAscii4(prefix, 0) !== "RIFF" || readAscii4(prefix, 8) !== "WAVE") {
    throw new Error("Invalid WAV: missing RIFF/WAVE header");
  }
  const pv = new DataView(prefix.buffer, prefix.byteOffset, prefix.byteLength);
  const riffSize = pv.getUint32(4, true);
  const riffEnd = 8 + riffSize;
  const effectiveTotal = knownTotal ?? source.bufferedBytes?.byteLength ?? null;
  if (!Number.isSafeInteger(riffEnd) || riffEnd < 44) {
    throw new Error("Invalid WAV: truncated RIFF payload");
  }
  if (effectiveTotal !== null && (effectiveTotal < 44 || riffEnd > effectiveTotal)) {
    throw new Error("Invalid WAV: truncated RIFF payload");
  }

  let pos = 12;
  let chunkCount = 0;
  let fmt = null;
  let dataOffset = null;
  let dataSize = null;

  while (pos + 8 <= riffEnd) {
    chunkCount++;
    if (chunkCount > MAX_WAV_HEADER_CHUNKS) {
      throw new Error("Invalid WAV: too many WAV chunks");
    }
    const { bytes: hdr, truncated } = await source.readRange(pos, 8, signal);
    if (truncated || hdr.byteLength < 8) {
      throw new Error("Invalid WAV: truncated WAV chunk header");
    }
    const hv = new DataView(hdr.buffer, hdr.byteOffset, hdr.byteLength);
    const tag = readAscii4(hdr, 0);
    const size = hv.getUint32(4, true);
    const payloadStart = pos + 8;
    const payloadEnd = payloadStart + size;
    if (!Number.isSafeInteger(payloadEnd) || payloadEnd > riffEnd) {
      throw new Error("Invalid WAV: truncated WAV chunk payload");
    }

    if (tag === "fmt ") {
      if (size < 16) {
        throw new Error("Invalid WAV: fmt chunk too short");
      }
      const { bytes: fmtBytes, truncated: fmtTrunc } = await source.readRange(
        payloadStart,
        16,
        signal,
      );
      if (fmtTrunc || fmtBytes.byteLength < 16) {
        throw new Error("Invalid WAV: truncated fmt chunk");
      }
      const fv = new DataView(fmtBytes.buffer, fmtBytes.byteOffset, fmtBytes.byteLength);
      const format = fv.getUint16(0, true);
      const channels = fv.getUint16(2, true);
      const sampleRate = fv.getUint32(4, true);
      const byteRate = fv.getUint32(8, true);
      const blockAlign = fv.getUint16(12, true);
      const bitsPerSample = fv.getUint16(14, true);
      validateFmtFields(format, channels, sampleRate, blockAlign, bitsPerSample);
      fmt = { format, channels, sampleRate, byteRate, blockAlign, bitsPerSample };
    } else if (tag === "data") {
      dataOffset = payloadStart;
      dataSize = size;
    }

    const padded = size + (size % 2);
    pos = payloadStart + padded;

    if (fmt && dataOffset !== null) {
      break;
    }
  }

  return finalizeWavHeader(fmt, riffSize, riffEnd, dataOffset, dataSize, effectiveTotal);
}

/** Create a mutable diagnostics counter object shared by a mixer instance. */
export function createStreamStats() {
  return {
    activeStreams: 0,
    chunksScheduled: 0,
    bytesFetched: 0,
    rangeRequests: 0,
    ioErrors: 0,
  };
}

/**
 * Start a bounded streaming WAV voice wired into `outputNode`.
 * Returns a synchronous controller handle whose `.ready` promise resolves once header probing
 * and initial chunk lookahead scheduling complete (or rejects/resolves false on abort/failure).
 */
export function startWavStreamVoice(ctx, url, outputNode, options = {}) {
  const {
    header: initialHeader = null,
    pitch = 1,
    looping = false,
    startTime = ctx.currentTime ?? 0,
    offsetSeconds = 0,
    chunkFrames = DEFAULT_CHUNK_FRAMES,
    lookaheadChunks = DEFAULT_LOOKAHEAD_CHUNKS,
    probeBytes = DEFAULT_HEADER_PROBE_BYTES,
    fetchImpl = globalThis.fetch,
    stats = null,
    onHeader = null,
    onEnded = null,
    onError = null,
  } = options;

  const boundedChunkFrames = Math.max(64, Math.floor(chunkFrames));
  const boundedLookahead = Math.max(1, Math.min(8, Math.floor(lookaheadChunks)));
  const safePitch = Number.isFinite(pitch) && pitch > 0 ? pitch : 1;
  const abortController = new AbortController();
  const scheduledSources = new Set();

  let header = initialHeader;
  let fallbackSource = null;
  let frameCursor = 0;
  let nextTime = startTime;
  let eof = false;
  let stopped = false;
  let stopAtTime = null;
  let released = false;
  let pumpActive = false;
  let pumpQueued = false;

  if (stats) stats.activeStreams++;

  function release(notifyEnded = true) {
    if (released) return;
    released = true;
    stopped = true;
    abortController.abort();
    if (fallbackSource) {
      fallbackSource.close();
      fallbackSource = null;
    }
    if (stats && stats.activeStreams > 0) {
      stats.activeStreams--;
    }
    if (notifyEnded) {
      onEnded?.();
    }
  }

  function stopImmediate() {
    if (stopped && scheduledSources.size === 0 && released) return;
    stopped = true;
    abortController.abort();
    if (fallbackSource) {
      fallbackSource.close();
      fallbackSource = null;
    }
    for (const entry of scheduledSources) {
      entry.source.onended = null;
      try {
        entry.source.stop();
      } catch {
        // Source may have already finished.
      }
      entry.source.disconnect?.();
    }
    scheduledSources.clear();
    release(true);
  }

  function stop(seconds = 0, start = ctx.currentTime ?? 0, _curve = "linear") {
    if (stopped) return;
    if (!Number.isFinite(seconds) || seconds <= 0) {
      stopImmediate();
      return;
    }
    const endTime = start + seconds;
    stopAtTime = stopAtTime === null ? endTime : Math.min(stopAtTime, endTime);

    for (const entry of [...scheduledSources]) {
      if (entry.scheduleTime >= stopAtTime) {
        entry.source.onended = null;
        try {
          entry.source.stop();
        } catch {
          // Ignore already stopped source.
        }
        entry.source.disconnect?.();
        scheduledSources.delete(entry);
      } else {
        try {
          entry.source.stop(stopAtTime);
        } catch {
          // Ignore already stopped source.
        }
      }
    }

    if (header && nextTime >= stopAtTime) {
      abortController.abort();
      if (fallbackSource) {
        fallbackSource.close();
        fallbackSource = null;
      }
      eof = true;
    }

    if (eof && scheduledSources.size === 0) {
      release(true);
    }
  }

  async function fetchChunkBytes(byteStart, byteLen) {
    const signal = abortController.signal;
    if (fallbackSource || header.supportsRange === false) {
      if (!fallbackSource) {
        fallbackSource = new FallbackStreamSource(url, fetchImpl, stats, null);
      }
      return fallbackSource.readRange(byteStart, byteLen, signal);
    }

    const byteEnd = byteStart + byteLen - 1;
    const response = await fetchRangeWindow(url, byteStart, byteEnd, fetchImpl, signal, stats);
    if (response.status === 200) {
      header.supportsRange = false;
      fallbackSource = new FallbackStreamSource(url, fetchImpl, stats, response);
      return fallbackSource.readRange(byteStart, byteLen, signal);
    }
    const raw = new Uint8Array(await response.arrayBuffer());
    if (stats) stats.bytesFetched += raw.byteLength;
    const clamped = raw.byteLength > byteLen ? raw.subarray(0, byteLen) : raw;
    return { bytes: clamped, truncated: clamped.byteLength < byteLen };
  }

  async function pump() {
    if (pumpActive) {
      pumpQueued = true;
      return;
    }
    pumpActive = true;
    try {
      while (!stopped && !eof && scheduledSources.size < boundedLookahead) {
        if (stopAtTime !== null && nextTime >= stopAtTime) {
          eof = true;
          abortController.abort();
          if (fallbackSource) {
            fallbackSource.close();
            fallbackSource = null;
          }
          break;
        }

        let remainingFrames = header.totalFrames - frameCursor;
        if (remainingFrames <= 0) {
          if (looping && header.totalFrames > 0) {
            frameCursor = 0;
            remainingFrames = header.totalFrames;
          } else {
            eof = true;
            break;
          }
        }

        const framesToRead = Math.min(boundedChunkFrames, remainingFrames);
        const byteStart = header.dataOffset + frameCursor * header.blockAlign;
        const byteLen = framesToRead * header.blockAlign;

        const { bytes: rawBytes, truncated } = await fetchChunkBytes(byteStart, byteLen);
        if (stopped || abortController.signal.aborted) {
          return;
        }

        const actualFrames = Math.floor(rawBytes.byteLength / header.blockAlign);
        if (actualFrames <= 0) {
          if (stats) stats.ioErrors++;
          eof = true;
          onError?.(new Error(`Unexpected EOF while streaming ${url}`));
          break;
        }

        const alignedBytes =
          actualFrames * header.blockAlign === rawBytes.byteLength
            ? rawBytes
            : rawBytes.subarray(0, actualFrames * header.blockAlign);

        const mono = decodePcmToMonoFloat32(alignedBytes, header);
        const audioBuffer = ctx.createBuffer(1, actualFrames, header.sampleRate);
        audioBuffer.getChannelData(0).set(mono);

        const source = ctx.createBufferSource();
        source.buffer = audioBuffer;
        source.playbackRate.value = safePitch;
        source.loop = false;
        source.connect(outputNode);

        const now = ctx.currentTime ?? 0;
        const scheduleTime = Math.max(nextTime, now);
        const chunkDuration = actualFrames / header.sampleRate;
        const chunkEndTime = scheduleTime + chunkDuration / safePitch;

        if (stopAtTime !== null && scheduleTime >= stopAtTime) {
          source.disconnect?.();
          eof = true;
          break;
        }

        const entry = { source, scheduleTime, endTime: chunkEndTime };
        scheduledSources.add(entry);

        source.onended = () => {
          scheduledSources.delete(entry);
          source.disconnect?.();
          if (stopped) {
            if (scheduledSources.size === 0) release(true);
            return;
          }
          if (eof && scheduledSources.size === 0) {
            release(true);
          } else if (!eof) {
            void pump();
          }
        };

        source.start(scheduleTime, 0);
        if (stats) stats.chunksScheduled++;

        if (stopAtTime !== null && stopAtTime < chunkEndTime) {
          try {
            source.stop(stopAtTime);
          } catch {
            // Ignore already stopped source.
          }
          eof = true;
        }

        nextTime = chunkEndTime;
        frameCursor += actualFrames;

        if (truncated || actualFrames < framesToRead) {
          if (stats) stats.ioErrors++;
          eof = true;
          onError?.(new Error(`Truncated PCM chunk while streaming ${url}`));
          break;
        }

        if (frameCursor >= header.totalFrames) {
          if (looping && header.totalFrames > 0) {
            frameCursor = 0;
          } else {
            eof = true;
          }
        }
      }

      if (!stopped && eof && scheduledSources.size === 0) {
        release(true);
      }
    } catch (error) {
      if (stopped || isAbortError(error, abortController.signal)) {
        return;
      }
      if (stats && !error?._streamIoCounted) {
        stats.ioErrors++;
      }
      eof = true;
      onError?.(error);
      if (scheduledSources.size === 0) {
        release(true);
      }
    } finally {
      pumpActive = false;
      if (pumpQueued && !stopped && !eof) {
        pumpQueued = false;
        void pump();
      } else {
        pumpQueued = false;
      }
    }
  }

  const ready = (async () => {
    try {
      if (typeof ctx.createBuffer !== "function") {
        throw new Error("AudioContext.createBuffer is unavailable for WAV streaming");
      }
      if (!header) {
        const probed = await probeWavHeader(url, {
          fetchImpl,
          signal: abortController.signal,
          probeBytes,
          stats,
          keepFallbackSource: true,
        });
        if (stopped || abortController.signal.aborted) {
          probed.fallbackSource?.close();
          return false;
        }
        header = probed.header;
        fallbackSource = probed.fallbackSource;
        onHeader?.(header);
      }

      if (stopped || abortController.signal.aborted) {
        return false;
      }

      if (header.totalFrames === 0) {
        eof = true;
        release(true);
        return true;
      }

      const safeOffset = Number.isFinite(offsetSeconds) && offsetSeconds > 0 ? offsetSeconds : 0;
      const rawFrame = Math.floor(safeOffset * header.sampleRate);
      if (looping) {
        frameCursor = rawFrame % header.totalFrames;
      } else if (rawFrame >= header.totalFrames) {
        eof = true;
        release(true);
        return true;
      } else {
        frameCursor = rawFrame;
      }

      await pump();
      return !stopped || scheduledSources.size > 0;
    } catch (error) {
      if (stopped || isAbortError(error, abortController.signal)) {
        release(true);
        return false;
      }
      if (stats && !error?._streamIoCounted) {
        stats.ioErrors++;
      }
      onError?.(error);
      release(true);
      return false;
    }
  })();

  const handle = {
    stream: true,
    loop: looping,
    playbackRate: { value: safePitch },
    get header() {
      return header;
    },
    get activeChunks() {
      return scheduledSources.size;
    },
    get aborted() {
      return abortController.signal.aborted;
    },
    get stopped() {
      return stopped;
    },
    ready,
    stop,
    disconnect() {
      stopImmediate();
    },
    pump,
  };

  return handle;
}

import test from "node:test";
import assert from "node:assert/strict";
import {
  DEFAULT_CHUNK_FRAMES,
  DEFAULT_HEADER_PROBE_BYTES,
  DEFAULT_LOOKAHEAD_CHUNKS,
  createStreamStats,
  decodePcmToMonoFloat32,
  parseContentRange,
  parseWavHeader,
  probeWavHeader,
  startWavStreamVoice,
} from "../audio_stream.mjs";
import { Player } from "../kardyn.js";

function asciiBytes(str) {
  return Uint8Array.from(str, (c) => c.charCodeAt(0));
}

function makeChunk(tag, payload) {
  const pad = payload.byteLength % 2;
  const out = new Uint8Array(8 + payload.byteLength + pad);
  out.set(asciiBytes(tag), 0);
  new DataView(out.buffer).setUint32(4, payload.byteLength, true);
  out.set(payload, 8);
  return out;
}

function makeFmtPayload({
  format = 1,
  channels = 1,
  sampleRate = 44100,
  bitsPerSample = 16,
  blockAlign = channels * (bitsPerSample / 8),
  extraBytes = 0,
} = {}) {
  const buf = new Uint8Array(16 + extraBytes);
  const dv = new DataView(buf.buffer);
  dv.setUint16(0, format, true);
  dv.setUint16(2, channels, true);
  dv.setUint32(4, sampleRate, true);
  dv.setUint32(8, sampleRate * blockAlign, true);
  dv.setUint16(12, blockAlign, true);
  dv.setUint16(14, bitsPerSample, true);
  return buf;
}

function buildWav({
  format = 1,
  channels = 1,
  sampleRate = 44100,
  bitsPerSample = 16,
  blockAlign,
  frames = 1024,
  extraFmtBytes = 0,
  beforeFmt = [],
  betweenFmtAndData = [],
  afterData = [],
  dataBeforeFmt = false,
  fillSample = null,
  rawDataBytes = null,
  riffSizeOverride = null,
} = {}) {
  const actualBlockAlign = blockAlign ?? channels * (bitsPerSample / 8);
  const pcm =
    rawDataBytes ??
    (() => {
      const byteLen = frames * (channels * (bitsPerSample / 8));
      const arr = new Uint8Array(byteLen);
      const dv = new DataView(arr.buffer);
      for (let i = 0; i < frames; i++) {
        for (let ch = 0; ch < channels; ch++) {
          const val = fillSample ? fillSample(i, ch) : Math.sin((2 * Math.PI * 440 * i) / sampleRate);
          if (bitsPerSample === 16) {
            const clamped = Math.max(-1, Math.min(1, val));
            dv.setInt16((i * channels + ch) * 2, Math.round(clamped * 32767), true);
          } else if (bitsPerSample === 8) {
            const clamped = Math.max(-1, Math.min(1, val));
            arr[i * channels + ch] = Math.max(0, Math.min(255, Math.round(clamped * 127 + 128)));
          }
        }
      }
      return arr;
    })();

  const fmtChunk = makeChunk(
    "fmt ",
    makeFmtPayload({
      format,
      channels,
      sampleRate,
      bitsPerSample,
      blockAlign: actualBlockAlign,
      extraBytes: extraFmtBytes,
    }),
  );
  const dataChunk = makeChunk("data", pcm);
  const parts = dataBeforeFmt
    ? [...beforeFmt, dataChunk, ...betweenFmtAndData, fmtChunk, ...afterData]
    : [...beforeFmt, fmtChunk, ...betweenFmtAndData, dataChunk, ...afterData];

  const bodyLen = parts.reduce((sum, p) => sum + p.byteLength, 0);
  const full = new Uint8Array(12 + bodyLen);
  full.set(asciiBytes("RIFF"), 0);
  new DataView(full.buffer).setUint32(4, riffSizeOverride ?? 4 + bodyLen, true);
  full.set(asciiBytes("WAVE"), 8);
  let pos = 12;
  for (const part of parts) {
    full.set(part, pos);
    pos += part.byteLength;
  }
  return full;
}

function makeRangeFetch(files, options = {}) {
  const requests = [];
  const fetchImpl = async (url, init = {}) => {
    const key = String(url);
    const rangeHeader = init.headers?.Range ?? init.headers?.range ?? null;
    const reqInfo = { url: key, range: rangeHeader, signal: init.signal ?? null };
    requests.push(reqInfo);

    if (options.onRequest) {
      const override = await options.onRequest(reqInfo, requests.length - 1);
      if (override !== undefined) return override;
    }

    if (init.signal?.aborted) {
      const err = new Error("Aborted");
      err.name = "AbortError";
      throw err;
    }

    const bytes = files.get(key);
    if (!bytes) {
      return new Response(null, { status: 404 });
    }

    if (options.mode === "200-stream") {
      const chunkStep = options.streamChunkSize ?? 2048;
      let offset = 0;
      let cancelled = false;
      const stream = new ReadableStream({
        pull(controller) {
          if (cancelled || offset >= bytes.byteLength) {
            controller.close();
            return;
          }
          const end = Math.min(bytes.byteLength, offset + chunkStep);
          controller.enqueue(bytes.slice(offset, end));
          offset = end;
        },
        cancel() {
          cancelled = true;
          reqInfo.streamCancelled = true;
        },
      });
      const headers = new Headers();
      if (options.includeContentLength !== false) {
        headers.set("content-length", String(bytes.byteLength));
      }
      return new Response(stream, { status: 200, headers });
    }

    if (options.mode === "200-buffer") {
      return {
        ok: true,
        status: 200,
        headers: new Headers({ "content-length": String(bytes.byteLength) }),
        body: null,
        async arrayBuffer() {
          return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
        },
      };
    }

    if (rangeHeader) {
      const m = /^bytes=(\d+)-(\d+)$/.exec(rangeHeader);
      if (!m) return new Response(null, { status: 416 });
      const start = Number(m[1]);
      const requestedEnd = Number(m[2]);
      if (start >= bytes.byteLength) {
        return new Response(null, {
          status: 416,
          headers: { "Content-Range": `bytes */${bytes.byteLength}` },
        });
      }
      const end = Math.min(bytes.byteLength - 1, requestedEnd);
      const slice = bytes.slice(start, end + 1);
      return new Response(slice, {
        status: 206,
        headers: {
          "Content-Range": `bytes ${start}-${end}/${bytes.byteLength}`,
          "Content-Length": String(slice.byteLength),
        },
      });
    }

    return new Response(bytes.slice(), {
      status: 200,
      headers: { "Content-Length": String(bytes.byteLength) },
    });
  };
  return { fetchImpl, requests };
}

function makeMockAudioContext() {
  const sources = [];
  let decodeCalls = 0;
  const ctx = {
    currentTime: 1.0,
    sampleRate: 44100,
    createBuffer(channels, length, sampleRate) {
      const data = Array.from({ length: channels }, () => new Float32Array(length));
      return {
        numberOfChannels: channels,
        length,
        sampleRate,
        duration: length / sampleRate,
        getChannelData: (ch) => data[ch],
      };
    },
    createBufferSource() {
      const src = {
        buffer: null,
        loop: false,
        playbackRate: { value: 1 },
        connectedTo: null,
        disconnected: false,
        started: null,
        stopped: false,
        stopTime: undefined,
        onended: null,
        connect(target) {
          this.connectedTo = target;
        },
        disconnect() {
          this.disconnected = true;
        },
        start(when, offset) {
          this.started = [when, offset];
        },
        stop(when) {
          this.stopped = true;
          this.stopTime = when;
        },
      };
      sources.push(src);
      return src;
    },
    async decodeAudioData() {
      decodeCalls++;
      throw new Error("decodeAudioData must not be called for streamed WAV playback");
    },
  };
  return { ctx, sources, getDecodeCalls: () => decodeCalls };
}

test("parseContentRange parses exact and unknown totals and rejects malformed headers", () => {
  assert.deepEqual(parseContentRange("bytes 0-4095/1048576"), {
    start: 0,
    end: 4095,
    total: 1048576,
  });
  assert.deepEqual(parseContentRange("bytes 100-199/*"), {
    start: 100,
    end: 199,
    total: null,
  });
  for (const bad of [null, "", "bytes 10-5/100", "bytes 0-100/100", "items 0-10/20"]) {
    assert.equal(parseContentRange(bad), null);
  }
});

test("parseWavHeader validates 8-bit/16-bit mono/stereo WAVs and skips JUNK/LIST chunks with RIFF word padding", () => {
  for (const [channels, bitsPerSample, sampleRate] of [
    [1, 8, 22050],
    [2, 8, 44100],
    [1, 16, 48000],
    [2, 16, 44100],
  ]) {
    const wav = buildWav({
      channels,
      bitsPerSample,
      sampleRate,
      frames: 500,
      extraFmtBytes: 2,
      beforeFmt: [makeChunk("JUNK", new Uint8Array([1, 2, 3, 4, 5]))],
      betweenFmtAndData: [makeChunk("LIST", asciiBytes("INFOINAM\x04\x00\x00\x00test"))],
      afterData: [makeChunk("JUNK", new Uint8Array([9, 8, 7]))],
    });
    const header = parseWavHeader(wav);
    assert.equal(header.format, 1);
    assert.equal(header.channels, channels);
    assert.equal(header.sampleRate, sampleRate);
    assert.equal(header.bitsPerSample, bitsPerSample);
    assert.equal(header.blockAlign, channels * (bitsPerSample / 8));
    assert.equal(header.totalFrames, 500);
    assert.equal(header.dataSize, 500 * header.blockAlign);
    assert.ok(Math.abs(header.duration - 500 / sampleRate) < 1e-12);
  }

  // Empty data chunk (0 frames) is valid.
  const emptyWav = buildWav({ channels: 1, bitsPerSample: 16, frames: 0 });
  const emptyHeader = parseWavHeader(emptyWav);
  assert.equal(emptyHeader.totalFrames, 0);
  assert.equal(emptyHeader.dataSize, 0);
});

test("parseWavHeader rejects OGG, non-WAV, float/compressed, bad bit depth/channels/blockAlign, truncated and unaligned WAVs", () => {
  const ogg = new Uint8Array(64);
  ogg.set(asciiBytes("OggS"), 0);
  assert.throws(() => parseWavHeader(ogg), /OGG/i);

  assert.throws(() => parseWavHeader(asciiBytes("ID3\x04\x00\x00\x00\x00\x00\x00")), /RIFF\/WAVE/);
  assert.throws(() => parseWavHeader(new Uint8Array(20)), /RIFF\/WAVE/);

  // Float WAV (format = 3)
  assert.throws(() => parseWavHeader(buildWav({ format: 3, bitsPerSample: 32, blockAlign: 4, rawDataBytes: new Uint8Array(16) })), /format=1/);
  // Compressed A-law (format = 6)
  assert.throws(() => parseWavHeader(buildWav({ format: 6, bitsPerSample: 8 })), /format=1/);
  // 24-bit PCM
  assert.throws(() => parseWavHeader(buildWav({ bitsPerSample: 24, blockAlign: 3, rawDataBytes: new Uint8Array(12) })), /8-bit and 16-bit/);
  // Invalid channels
  assert.throws(() => parseWavHeader(buildWav({ channels: 4, blockAlign: 8, rawDataBytes: new Uint8Array(32) })), /mono and stereo/);
  // Invalid sample rate
  assert.throws(() => parseWavHeader(buildWav({ sampleRate: 0 })), /sample rate/);
  // Mismatched blockAlign
  assert.throws(() => parseWavHeader(buildWav({ channels: 2, bitsPerSample: 16, blockAlign: 2 })), /blockAlign/);
  // Unaligned dataSize (16-bit stereo requires multiples of 4)
  assert.throws(
    () => parseWavHeader(buildWav({ channels: 2, bitsPerSample: 16, rawDataBytes: new Uint8Array(10) })),
    /aligned to blockAlign/,
  );
  // Truncated RIFF payload
  const full = buildWav({ frames: 128 });
  assert.throws(() => parseWavHeader(full.subarray(0, full.byteLength - 4)), /truncated RIFF/);
  // Truncated chunk payload (RIFF size smaller than data chunk)
  assert.throws(
    () => parseWavHeader(buildWav({ frames: 128, riffSizeOverride: 50 })),
    /truncated WAV chunk/,
  );
});

test("decodePcmToMonoFloat32 matches native mono mixdown for 8-bit and 16-bit mono/stereo", () => {
  // 16-bit mono
  const raw16m = new Uint8Array(8);
  const dv16m = new DataView(raw16m.buffer);
  dv16m.setInt16(0, 0, true);
  dv16m.setInt16(2, 32767, true);
  dv16m.setInt16(4, -32767, true);
  dv16m.setInt16(6, -32768, true);
  const out16m = decodePcmToMonoFloat32(raw16m, { channels: 1, bitsPerSample: 16, blockAlign: 2 });
  assert.deepEqual(Array.from(out16m), [0, 1, -1, -1]);

  // 16-bit stereo mixdown: average L and R
  const raw16s = new Uint8Array(8);
  const dv16s = new DataView(raw16s.buffer);
  dv16s.setInt16(0, 32767, true);
  dv16s.setInt16(2, -32767, true);
  dv16s.setInt16(4, 32767, true);
  dv16s.setInt16(6, 32767, true);
  const out16s = decodePcmToMonoFloat32(raw16s, { channels: 2, bitsPerSample: 16, blockAlign: 4 });
  assert.equal(out16s[0], 0);
  assert.equal(out16s[1], 1);

  // 8-bit unsigned mono
  const out8m = decodePcmToMonoFloat32(new Uint8Array([0, 128, 255]), {
    channels: 1,
    bitsPerSample: 8,
    blockAlign: 1,
  });
  assert.equal(out8m[0], -1);
  assert.equal(out8m[1], 0);
  assert.ok(Math.abs(out8m[2] - 127 / 128) < 1e-6);

  // 8-bit unsigned stereo mixdown
  const out8s = decodePcmToMonoFloat32(new Uint8Array([255, 1, 255, 255]), {
    channels: 2,
    bitsPerSample: 8,
    blockAlign: 2,
  });
  assert.equal(out8s[0], 0);
  assert.ok(Math.abs(out8s[1] - 127 / 128) < 1e-6);

  // Unaligned buffer rejects
  assert.throws(
    () => decodePcmToMonoFloat32(new Uint8Array(3), { channels: 2, bitsPerSample: 16, blockAlign: 4 }),
    /blockAlign/,
  );
});

test("probeWavHeader skips large JUNK and data-before-fmt chunks via bounded HTTP Range without downloading payload", async () => {
  // Large 512 KB WAV with 20 KB JUNK before fmt
  const junkWav = buildWav({
    channels: 2,
    bitsPerSample: 16,
    sampleRate: 44100,
    frames: 131072, // 512 KB PCM
    beforeFmt: [makeChunk("JUNK", new Uint8Array(20000))],
  });
  // Large 512 KB WAV where data appears before fmt
  const dataFirstWav = buildWav({
    channels: 1,
    bitsPerSample: 16,
    sampleRate: 48000,
    frames: 262144, // 512 KB PCM
    dataBeforeFmt: true,
  });
  // Large 512 KB invalid float WAV
  const badFloatWav = buildWav({
    format: 3,
    channels: 2,
    bitsPerSample: 32,
    blockAlign: 8,
    rawDataBytes: new Uint8Array(512 * 1024),
  });

  const files = new Map([
    ["https://example.test/junk.wav", junkWav],
    ["https://example.test/datafirst.wav", dataFirstWav],
    ["https://example.test/float.wav", badFloatWav],
  ]);
  const { fetchImpl } = makeRangeFetch(files);

  const stats1 = createStreamStats();
  const h1 = await probeWavHeader("https://example.test/junk.wav", { fetchImpl, stats: stats1 });
  assert.equal(h1.totalFrames, 131072);
  assert.equal(h1.channels, 2);
  assert.ok(stats1.bytesFetched <= 2 * DEFAULT_HEADER_PROBE_BYTES);
  assert.ok(stats1.bytesFetched < junkWav.byteLength / 50);

  const stats2 = createStreamStats();
  const h2 = await probeWavHeader("https://example.test/datafirst.wav", { fetchImpl, stats: stats2 });
  assert.equal(h2.totalFrames, 262144);
  assert.equal(h2.sampleRate, 48000);
  assert.ok(stats2.bytesFetched <= 2 * DEFAULT_HEADER_PROBE_BYTES);
  assert.ok(stats2.bytesFetched < dataFirstWav.byteLength / 50);

  const stats3 = createStreamStats();
  await assert.rejects(
    probeWavHeader("https://example.test/float.wav", { fetchImpl, stats: stats3 }),
    /format=1/,
  );
  assert.equal(stats3.bytesFetched, DEFAULT_HEADER_PROBE_BYTES);
});

test("HTTP 206 streaming bounds bytesFetched on a large WAV and schedules gapless multi-chunk audio", async () => {
  // 1 MB stereo 16-bit WAV (262,144 frames = ~5.94 s at 44.1 kHz)
  const totalFrames = 262144;
  const wav = buildWav({
    channels: 2,
    bitsPerSample: 16,
    sampleRate: 44100,
    frames: totalFrames,
  });
  const url = "https://example.test/bgm_large.wav";
  const { fetchImpl, requests } = makeRangeFetch(new Map([[url, wav]]));
  const { ctx, sources, getDecodeCalls } = makeMockAudioContext();
  const stats = createStreamStats();
  const outputNode = { kind: "gain" };

  const voice = startWavStreamVoice(ctx, url, outputNode, {
    pitch: 1.25,
    looping: false,
    startTime: 2.0,
    chunkFrames: DEFAULT_CHUNK_FRAMES,
    lookaheadChunks: DEFAULT_LOOKAHEAD_CHUNKS,
    fetchImpl,
    stats,
  });

  assert.equal(await voice.ready, true);
  assert.equal(getDecodeCalls(), 0);
  assert.equal(stats.activeStreams, 1);
  assert.equal(stats.chunksScheduled, DEFAULT_LOOKAHEAD_CHUNKS);
  assert.equal(sources.length, DEFAULT_LOOKAHEAD_CHUNKS);

  // Total fetched bytes must be strictly bounded: header probe + 3 * (8192 * 4) = 4096 + 98304 = 102400 << 1 MB
  const expectedMaxBytes = DEFAULT_HEADER_PROBE_BYTES + DEFAULT_LOOKAHEAD_CHUNKS * DEFAULT_CHUNK_FRAMES * 4;
  assert.equal(stats.bytesFetched, expectedMaxBytes);
  assert.ok(stats.bytesFetched < wav.byteLength / 8);
  assert.equal(stats.rangeRequests, 1 + DEFAULT_LOOKAHEAD_CHUNKS);
  assert.ok(requests.every((r) => typeof r.range === "string" && r.range.startsWith("bytes=")));

  // Verify exact gapless Web Audio scheduling timestamps scaled by pitch.
  const chunkDur = DEFAULT_CHUNK_FRAMES / 44100 / 1.25;
  for (let i = 0; i < sources.length; i++) {
    assert.equal(sources[i].buffer.numberOfChannels, 1);
    assert.equal(sources[i].buffer.length, DEFAULT_CHUNK_FRAMES);
    assert.equal(sources[i].playbackRate.value, 1.25);
    assert.equal(sources[i].connectedTo, outputNode);
    assert.ok(Math.abs(sources[i].started[0] - (2.0 + i * chunkDur)) < 1e-9);
    assert.equal(sources[i].started[1], 0);
  }

  // Ending chunk 0 must fetch and schedule chunk 3 gaplessly after chunk 2.
  sources[0].onended();
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(sources.length, DEFAULT_LOOKAHEAD_CHUNKS + 1);
  assert.equal(stats.chunksScheduled, DEFAULT_LOOKAHEAD_CHUNKS + 1);
  assert.ok(Math.abs(sources[3].started[0] - (2.0 + 3 * chunkDur)) < 1e-9);

  voice.stop(0);
  assert.equal(stats.activeStreams, 0);
});

test("looping stream wraps seamlessly across dataOffset with exact samples and gapless timing", async () => {
  // 250 frames with chunkFrames = 100 -> chunks of 100, 100, 50, then wrap to frame 0 (100 frames)
  const totalFrames = 250;
  const sampleRate = 1000;
  const wav = buildWav({
    channels: 1,
    bitsPerSample: 16,
    sampleRate,
    frames: totalFrames,
    fillSample: (i) => ((i % 250) / 250) * 0.8,
  });
  const url = "https://example.test/loop.wav";
  const { fetchImpl } = makeRangeFetch(new Map([[url, wav]]));
  const { ctx, sources } = makeMockAudioContext();
  const stats = createStreamStats();

  const voice = startWavStreamVoice(ctx, url, { kind: "gain" }, {
    pitch: 1,
    looping: true,
    startTime: 5.0,
    chunkFrames: 100,
    lookaheadChunks: 3,
    fetchImpl,
    stats,
  });
  assert.equal(await voice.ready, true);
  assert.deepEqual(
    sources.map((s) => s.buffer.length),
    [100, 100, 50],
  );
  assert.ok(Math.abs(sources[0].started[0] - 5.0) < 1e-9);
  assert.ok(Math.abs(sources[1].started[0] - 5.1) < 1e-9);
  assert.ok(Math.abs(sources[2].started[0] - 5.2) < 1e-9);

  // Trigger chunk 0 end -> chunk 3 must wrap back to frame 0 at exact time 5.25!
  sources[0].onended();
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(sources.length, 4);
  assert.equal(sources[3].buffer.length, 100);
  assert.ok(Math.abs(sources[3].started[0] - 5.25) < 1e-9);
  // Sample 0 of wrapped chunk 3 matches sample 0 of chunk 0.
  assert.deepEqual(
    Array.from(sources[3].buffer.getChannelData(0).slice(0, 8)),
    Array.from(sources[0].buffer.getChannelData(0).slice(0, 8)),
  );

  voice.stop(0);
  assert.equal(stats.activeStreams, 0);
});

test("offsetSeconds seeking computes exact blockAlign-aligned byte range and handles non-looping EOF", async () => {
  const sampleRate = 1000;
  const totalFrames = 1000;
  const wav = buildWav({
    channels: 2,
    bitsPerSample: 16,
    sampleRate,
    frames: totalFrames,
    fillSample: (i) => (i / 1000) * 0.5,
  });
  const header = parseWavHeader(wav);
  const url = "https://example.test/seek.wav";
  const { fetchImpl, requests } = makeRangeFetch(new Map([[url, wav]]));
  const { ctx, sources } = makeMockAudioContext();
  const stats = createStreamStats();

  // Seek to 1.25s on a 1.0s looping file -> wraps to frame 250 -> byteOffset = dataOffset + 250 * 4
  const voice = startWavStreamVoice(ctx, url, { kind: "gain" }, {
    looping: true,
    startTime: 3.0,
    offsetSeconds: 1.25,
    chunkFrames: 100,
    lookaheadChunks: 2,
    fetchImpl,
    stats,
  });
  assert.equal(await voice.ready, true);
  const expectedStartByte = header.dataOffset + 250 * 4;
  const expectedEndByte = expectedStartByte + 100 * 4 - 1;
  assert.equal(requests[1].range, `bytes=${expectedStartByte}-${expectedEndByte}`);
  const firstSample = sources[0].buffer.getChannelData(0)[0];
  assert.ok(Math.abs(firstSample - (250 / 1000) * 0.5) < 1e-3);
  voice.stop(0);

  // Non-looping seek past EOF finishes cleanly with zero scheduled chunks.
  let endedCount = 0;
  const pastEof = startWavStreamVoice(ctx, url, { kind: "gain" }, {
    header,
    looping: false,
    offsetSeconds: 5.0,
    chunkFrames: 100,
    lookaheadChunks: 2,
    fetchImpl,
    stats,
    onEnded: () => endedCount++,
  });
  assert.equal(await pastEof.ready, true);
  assert.equal(endedCount, 1);
  assert.equal(stats.activeStreams, 0);
});

test("AbortController cancels in-flight fetches on stop without recording I/O errors", async () => {
  const wav = buildWav({ frames: 4096 });
  const url = "https://example.test/slow.wav";
  let capturedSignal = null;
  let aborted = false;

  const { fetchImpl } = makeRangeFetch(new Map([[url, wav]]), {
    onRequest(req, index) {
      if (index === 1) {
        capturedSignal = req.signal;
        return new Promise((_resolve, reject) => {
          req.signal.addEventListener("abort", () => {
            aborted = true;
            const err = new Error("Aborted");
            err.name = "AbortError";
            reject(err);
          });
        });
      }
      return undefined;
    },
  });

  const { ctx } = makeMockAudioContext();
  const stats = createStreamStats();
  const voice = startWavStreamVoice(ctx, url, { kind: "gain" }, {
    chunkFrames: 512,
    lookaheadChunks: 2,
    fetchImpl,
    stats,
  });

  // Wait until header probe completes and chunk 0 fetch is pending.
  await new Promise((r) => setTimeout(r, 15));
  assert.ok(capturedSignal);
  assert.equal(stats.activeStreams, 1);

  voice.stop(0);
  const ok = await voice.ready;
  assert.equal(ok, false);
  assert.equal(aborted, true);
  assert.equal(voice.aborted, true);
  assert.equal(stats.activeStreams, 0);
  assert.equal(stats.ioErrors, 0);
});

test("HTTP 200 OK fallback streams via ReadableStream reader without decodeAudioData or full buffering", async () => {
  const wav = buildWav({
    channels: 2,
    bitsPerSample: 16,
    sampleRate: 44100,
    frames: 65536, // 256 KB PCM
    fillSample: (i) => Math.sin((2 * Math.PI * 220 * i) / 44100) * 0.5,
  });
  const url = "https://example.test/fallback_stream.wav";
  const { fetchImpl, requests } = makeRangeFetch(new Map([[url, wav]]), {
    mode: "200-stream",
    streamChunkSize: 2048,
  });
  const { ctx, sources, getDecodeCalls } = makeMockAudioContext();
  const stats = createStreamStats();

  const voice = startWavStreamVoice(ctx, url, { kind: "gain" }, {
    looping: true,
    startTime: 1.0,
    chunkFrames: 1024,
    lookaheadChunks: 2,
    fetchImpl,
    stats,
  });

  assert.equal(await voice.ready, true);
  assert.equal(getDecodeCalls(), 0);
  assert.equal(sources.length, 2);
  assert.equal(requests.length, 1);
  // Only a small fraction of the 256 KB file should have been read from the stream.
  assert.ok(stats.bytesFetched < wav.byteLength / 10);

  voice.stop(0);
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(requests[0].streamCancelled, true);
  assert.equal(stats.activeStreams, 0);
});

test("HTTP 200 OK fallback without ReadableStream slices bounded PCM chunks without decodeAudioData", async () => {
  const wav = buildWav({ channels: 1, bitsPerSample: 8, sampleRate: 8000, frames: 400 });
  const url = "https://example.test/fallback_buf.wav";
  const { fetchImpl } = makeRangeFetch(new Map([[url, wav]]), { mode: "200-buffer" });
  const { ctx, sources, getDecodeCalls } = makeMockAudioContext();
  const stats = createStreamStats();

  const voice = startWavStreamVoice(ctx, url, { kind: "gain" }, {
    looping: false,
    chunkFrames: 128,
    lookaheadChunks: 2,
    fetchImpl,
    stats,
  });

  assert.equal(await voice.ready, true);
  assert.equal(getDecodeCalls(), 0);
  assert.equal(sources.length, 2);
  assert.equal(sources[0].buffer.length, 128);
  assert.equal(sources[1].buffer.length, 128);
  voice.stop(0);
  assert.equal(stats.activeStreams, 0);
});

test("mid-stream HTTP error and truncated chunk record ioErrors, drain buffered chunks and release cleanly", async () => {
  const wav = buildWav({ channels: 1, bitsPerSample: 16, sampleRate: 1000, frames: 1000 });
  const url = "https://example.test/flaky.wav";
  const { fetchImpl } = makeRangeFetch(new Map([[url, wav]]), {
    onRequest(_req, index) {
      // Index 0 = header probe, 1 = chunk 0 OK, 2 = chunk 1 HTTP 500
      if (index === 2) return new Response(null, { status: 500 });
      return undefined;
    },
  });
  const { ctx, sources } = makeMockAudioContext();
  const stats = createStreamStats();
  const errors = [];
  let ended = 0;

  const voice = startWavStreamVoice(ctx, url, { kind: "gain" }, {
    chunkFrames: 100,
    lookaheadChunks: 2,
    fetchImpl,
    stats,
    onError: (e) => errors.push(e),
    onEnded: () => ended++,
  });

  assert.equal(await voice.ready, true);
  assert.equal(sources.length, 1);
  assert.equal(stats.ioErrors, 1);
  assert.equal(errors.length, 1);
  assert.equal(stats.activeStreams, 1);

  // Draining chunk 0 finishes the voice cleanly.
  sources[0].onended();
  assert.equal(stats.activeStreams, 0);
  assert.equal(ended, 1);

  // Truncated 206 response mid-stream
  const truncUrl = "https://example.test/trunc.wav";
  const { fetchImpl: truncFetch } = makeRangeFetch(new Map([[truncUrl, wav]]), {
    onRequest(_req, index) {
      if (index === 1) {
        return new Response(new Uint8Array(20), {
          status: 206,
          headers: { "Content-Range": `bytes 44-63/${wav.byteLength}` },
        });
      }
      return undefined;
    },
  });
  const stats2 = createStreamStats();
  const errors2 = [];
  const voice2 = startWavStreamVoice(ctx, truncUrl, { kind: "gain" }, {
    chunkFrames: 100,
    lookaheadChunks: 2,
    fetchImpl: truncFetch,
    stats: stats2,
    onError: (e) => errors2.push(e),
  });
  assert.equal(await voice2.ready, true);
  assert.equal(stats2.ioErrors, 1);
  assert.equal(errors2.length, 1);
  voice2.stop(0);
  assert.equal(stats2.activeStreams, 0);
});

test("Player.load registers stream=true audio clips without fetching bytes and disposes streams cleanly", async (t) => {
  const eagerWav = buildWav({ frames: 128 });
  const streamWav = buildWav({ frames: 32768 });
  const fetched = [];
  const origFetch = globalThis.fetch;
  t.after(() => {
    globalThis.fetch = origFetch;
  });
  const base = new URL("https://example.test/game/");
  const files = new Map([
    [new URL("assets/sfx.wav", base).href, eagerWav],
    [new URL("assets/music.wav", base).href, streamWav],
  ]);
  const { fetchImpl } = makeRangeFetch(files, {
    onRequest(req) {
      fetched.push(req);
      return undefined;
    },
  });
  globalThis.fetch = fetchImpl;

  const scene = {
    scene: { name: "stream-load", mode: "2d", fixed_dt: 1 / 60, gravity: [0, -10, 0], seed: 1, scenes: [] },
    entities: [],
    scripts: [],
    audio: [
      { name: "sfx", path: "sfx.wav", gain: 0.8 },
      { name: "bgm", path: "music.wav", gain: 0.65, stream: true },
    ],
    lights: [],
  };
  const canvas = { width: 640, height: 360, getContext: () => ({}) };
  const player = new Player(scene, canvas, base);
  await player.load();

  // Only the eager clip was fetched during Player.load().
  assert.equal(fetched.length, 1);
  assert.equal(fetched[0].url, new URL("assets/sfx.wav", base).href);
  assert.ok(player.clips.get("sfx").bytes instanceof ArrayBuffer);

  const bgmClip = player.clips.get("bgm");
  assert.equal(bgmClip.stream, true);
  assert.equal(bgmClip.url, new URL("assets/music.wav", base).href);
  assert.equal(bgmClip.gain, 0.65);
  assert.equal(bgmClip.path, "music.wav");
  assert.equal(bgmClip.bytes, undefined);

  // Playing via world API streams over HTTP Range and Player.dispose cleans up.
  const { ctx } = makeMockAudioContext();
  ctx.createGain = () => ({ gain: { value: 1, setValueAtTime() {}, linearRampToValueAtTime() {}, cancelScheduledValues() {} }, connect() {}, disconnect() {} });
  ctx.close = () => Promise.resolve();
  player.audio = ctx;
  const voice = await player.world.playMusic("bgm", 1, true, 1);
  assert.ok(voice);
  assert.equal(player.world.getStreamStats().activeStreams, 1);
  assert.ok(player.world.getStreamStats().bytesFetched < streamWav.byteLength);

  player.dispose();
  assert.equal(player.world.getStreamStats().activeStreams, 0);
  assert.equal(player.music, null);
});

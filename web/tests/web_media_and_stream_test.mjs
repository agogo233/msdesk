// @author kongweiguang
// 浏览器纯 JS 核心模块离线单元测试（Node.js `node --test`）：
// 覆盖 Annex-B 切分、`avcC`/`hvcC` 构造、4 字节长度前缀打包与 `64 KiB` 流式大文件切片。

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";

import {
  buildAvcConfig,
  buildHevcConfig,
  packLengthPrefixedNalus,
  splitAnnexBNalus,
} from "../web/media_codec.js";
import {
  STREAM_CHUNK_BYTES,
  StreamingFileManager,
  readFileIn64KiBChunks,
} from "../web/files.js";
import { computeDiagProbeStats, resolveConnectTarget, sanitizeRelayUrlsForPage } from "../web/api.js";
import { AccountAuthController } from "../web/auth_form.js";
import {
  CursorOwnershipPolicy,
  FEAT_CURSOR_PRESENTATION,
  RemoteCursorRenderer,
  applyCursorToCanvas,
  legacyCaptureModeForBackend,
  normalizeCursorCss,
  normalizeShapeId,
} from "../web/cursor.js";
import { waitDataChannelDrain } from "../web/webrtc_bulk.js";
import {
  DC_KIND_AUDIO_DG,
  DC_KIND_CONTROL,
  DC_KIND_VIDEO,
  WebRtcP2pUpgrade,
} from "../web/webrtc_p2p.js";

test("splitAnnexBNalus 与 buildAvcConfig 解析 3/4 字节起始码并构造 avcC", () => {
  const sps = new Uint8Array([0x67, 0x64, 0x00, 0x2a, 0xac, 0xd9]);
  const pps = new Uint8Array([0x68, 0xee, 0x3c, 0x80]);
  const idr = new Uint8Array([0x65, 0x88, 0x84, 0x21, 0xaa]);

  const annexB = new Uint8Array([
    0x00, 0x00, 0x00, 0x01, ...sps,
    0x00, 0x00, 0x01, ...pps,
    0x00, 0x00, 0x00, 0x01, ...idr,
  ]);
  const nalus = splitAnnexBNalus(annexB);
  assert.equal(nalus.length, 3);
  assert.deepEqual(Array.from(nalus[0]), Array.from(sps));
  assert.deepEqual(Array.from(nalus[1]), Array.from(pps));
  assert.deepEqual(Array.from(nalus[2]), Array.from(idr));

  const avc = buildAvcConfig(nalus[0], nalus[1]);
  assert.equal(avc.codec, "avc1.64002a");
  assert.equal(avc.description[0], 1);
  assert.equal(avc.description[4], 0xff);
  assert.equal(avc.description.length, 11 + sps.length + pps.length);

  const packed = packLengthPrefixedNalus([nalus[2]]);
  const dv = new DataView(packed.buffer);
  assert.equal(dv.getUint32(0, false), idr.length);
  assert.deepEqual(Array.from(packed.subarray(4)), Array.from(idr));
});

test("buildHevcConfig 从 HEVC SPS RBSP 提取真实 profile_tier_level 与 hvcC", () => {
  const vps = new Uint8Array([0x40, 0x01, 0x0c, 0x01]);
  // 2B NALU header + 1B vps/sublayers + 12B general_profile_tier_level (Main, L5.1=153)
  const sps = new Uint8Array([
    0x42, 0x01, 0x01,
    0x01, 0x60, 0x00, 0x00, 0x00,
    0x90, 0x00, 0x00, 0x00, 0x00, 0x00,
    153, 0xa0,
  ]);
  const pps = new Uint8Array([0x44, 0x01, 0xc1, 0x72]);

  const hevc = buildHevcConfig(vps, sps, pps);
  assert.equal(hevc.codec, "hvc1.1.6.L153.90");
  assert.equal(hevc.description[0], 1);
  assert.equal(hevc.description[12], 153);
  assert.equal(hevc.description[22], 3);
});

test("readFileIn64KiBChunks 严格按 64 KiB 稳定分片且支持断点续传偏移", async () => {
  const total = STREAM_CHUNK_BYTES * 3 + 777;
  const raw = new Uint8Array(total);
  for (let i = 0; i < total; i++) raw[i] = (i * 17) & 0xff;

  // 模拟浏览器不规则分块 ReadableStream（故意 100 KiB 与 13 KiB 混杂产出）
  const fakeFile = {
    size: total,
    slice(start) {
      const sub = raw.subarray(start);
      return {
        stream() {
          let pos = 0;
          const sizes = [100_000, 13_000, 70_000, 50_000];
          let si = 0;
          return new ReadableStream({
            pull(ctrl) {
              if (pos >= sub.length) return ctrl.close();
              const step = sizes[si++ % sizes.length];
              const end = Math.min(sub.length, pos + step);
              ctrl.enqueue(sub.subarray(pos, end));
              pos = end;
            },
          });
        },
      };
    },
    stream() {
      return this.slice(0).stream();
    },
  };

  const out = new Uint8Array(total);
  let count = 0;
  for await (const { offset, data } of readFileIn64KiBChunks(fakeFile, 0)) {
    assert.ok(data.byteLength > 0 && data.byteLength <= STREAM_CHUNK_BYTES);
    out.set(data, offset);
    count += 1;
  }
  assert.equal(count, 4);
  assert.deepEqual(out, raw);

  // 验证断点续传偏移（从 64 KiB 处继续）
  let resumedBytes = 0;
  for await (const { offset, data } of readFileIn64KiBChunks(fakeFile, STREAM_CHUNK_BYTES)) {
    assert.deepEqual(data, raw.subarray(offset, offset + data.byteLength));
    resumedBytes += data.byteLength;
  }
  assert.equal(resumedBytes, total - STREAM_CHUNK_BYTES);
});

test("sanitizeRelayUrlsForPage 在 HTTPS 页面剔除非环回明文中继并优先同源 /relay", () => {
  const out = sanitizeRelayUrlsForPage(
    [
      "http://desk.example.com:18443",
      "http://192.168.1.50:18443",
      "http://127.0.0.1:18443",
      "https://backup.example.com/relay",
    ],
    {
      pageOrigin: "https://desk.example.com",
      pageProtocol: "https:",
      serverUrl: "https://desk.example.com",
      customRelayUrl: "",
    }
  );
  assert.equal(out[0], "https://desk.example.com/relay");
  assert.ok(out.includes("https://backup.example.com/relay"));
  assert.ok(out.every((u) => u.startsWith("https://")));

  // 本机 http://localhost 调试页保留本地环回中继
  const localOut = sanitizeRelayUrlsForPage(["http://127.0.0.1:18443"], {
    pageOrigin: "http://localhost:8080",
    pageProtocol: "http:",
    serverUrl: "http://localhost:8080",
    customRelayUrl: "",
  });
  assert.ok(localOut.includes("http://127.0.0.1:18443"));
});

test("computeDiagProbeStats 准确计算多包 RTT 抖动与独立上下行吞吐", () => {
  const stats = computeDiagProbeStats({
    rttSamplesMs: [20, 26, 22],
    uplinkBytes: 128 * 1024,
    uplinkElapsedUs: 40_000, // 扣除 20ms 基线 RTT -> 有效 20ms -> ~52.43 Mbps
    downlinkBytes: 128 * 1024,
    downlinkElapsedUs: 30_000, // 扣除 20ms 基线 RTT -> 有效 10ms -> ~104.86 Mbps
  });
  assert.equal(stats.rtt_min_ms, 20);
  assert.equal(stats.rtt_max_ms, 26);
  assert.equal(stats.rtt_avg_ms, 23);
  assert.equal(stats.jitter_ms, 5); // (|26-20| + |22-26|) / 2 = 5
  assert.ok(stats.downlink_mbps > stats.uplink_mbps * 1.8);
});

test("waitDataChannelDrain 严格遵守高水位背压，超时不盲放行且断连报错", async () => {
  const listeners = new Map();
  const fakeDc = {
    readyState: "open",
    bufferedAmount: 2 * 1024 * 1024,
    bufferedAmountLowThreshold: 0,
    addEventListener(name, fn) {
      listeners.set(name, fn);
    },
    removeEventListener(name) {
      listeners.delete(name);
    },
  };

  let resolved = false;
  const drainPromise = waitDataChannelDrain(fakeDc, 1024 * 1024, 256 * 1024).then(() => {
    resolved = true;
  });

  // 即使超过 260ms，只要 bufferedAmount 仍高于高水位绝不可盲放行
  await new Promise((r) => setTimeout(r, 270));
  assert.equal(resolved, false);

  fakeDc.bufferedAmount = 128 * 1024;
  listeners.get("bufferedamountlow")?.();
  await drainPromise;
  assert.equal(resolved, true);

  // 通道关闭时应立即抛错唤醒等待者
  fakeDc.bufferedAmount = 2 * 1024 * 1024;
  const closedPromise = waitDataChannelDrain(fakeDc, 1024 * 1024, 256 * 1024);
  fakeDc.readyState = "closed";
  listeners.get("close")?.();
  await assert.rejects(closedPromise, /已断开/);
});

/** 用可控时钟和通道事件经过真实 start 路径，避免依赖公网 ICE 的时序。 */
function setupIceAttempt(context, iceGatheringState = "complete") {
  context.mock.timers.enable({ apis: ["setTimeout"] });
  const gatherStarted = Promise.withResolvers();
  const pc = Object.assign(new EventTarget(), {
    iceGatheringState,
    localDescription: { sdp: "offer" },
    createOffer: async () => ({}),
    setLocalDescription: async () => {},
    createDataChannel: () => ({ readyState: "connecting", close: context.mock.fn() }),
    getStats: async () => new Map(),
    close: context.mock.fn(),
  });
  context.mock.method(pc, "addEventListener", (kind, listener) => {
    EventTarget.prototype.addEventListener.call(pc, kind, listener);
    gatherStarted.resolve();
  });
  const previous = globalThis.RTCPeerConnection;
  globalThis.RTCPeerConnection = class {
    constructor({ iceServers }) {
      assert.deepEqual(iceServers[0].urls, [
        "stun:stun.miwifi.com:3478", "stun:stun.chat.bilibili.com:3478", "stun:stun.cloudflare.com:3478",
      ]);
      return pc;
    }
  };
  context.after(() => {
    if (previous === undefined) delete globalThis.RTCPeerConnection;
    else globalThis.RTCPeerConnection = previous;
  });
  const events = [];
  const up = new WebRtcP2pUpgrade({
    wasm: { WasmDcReassembler: class { reset() {} } },
    sendSignal: (kind) => events.push(kind),
    onFallback: (reason) => events.push(reason),
    onReady: () => events.push("ready"),
    onPathStats: (mode) => events.push(mode),
  });
  return { up, pc, events, gatherStarted: gatherStarted.promise };
}

/** 本地先超时、主机随后通知时，中继应保持可用直到最后一条通道打开。 */
test("重复 soft_timeout 后仍可通过迟到的 DataChannel 升级", async (context) => {
  const { up, pc, events } = setupIceAttempt(context);
  await up.start();
  context.mock.timers.tick(2500);
  await up.handleSignal({ kind: "FallbackRelay", payload: "soft_timeout" });
  await up.handleSignal({ kind: "UpgradeReady" });
  assert.equal(up.pc, pc);
  for (const dc of [up.dcBulk, up.dcMedia, up.dcCtrl]) {
    assert.equal(up.active, false);
    dc.readyState = "open";
    dc.onopen();
  }
  assert.equal(up.active, true);
  await Promise.resolve();
  assert.deepEqual(events, ["Offer", "EndOfCandidates", "soft_timeout", "UpgradeReady", "ready", "p2p_wan"]);
});

/** 在两种等待阶段分别终止，验证排队的 open 事件和计时器无法恢复旧连接。 */
for (const gathering of ["gathering", "complete"]) {
  test(`hard_timeout 在 ICE ${gathering} 时清理计时器和通道`, async (context) => {
    const { up, pc, events, gatherStarted } = setupIceAttempt(context, gathering);
    const starting = up.start();
    await (gathering === "complete" ? starting : gatherStarted);
    const channels = [up.dcCtrl, up.dcBulk, up.dcMedia];
    await up.handleSignal({ kind: "FallbackRelay", payload: "hard_timeout" });
    await starting;
    assert.equal(up.fallbackTimer, null);
    assert.equal(pc.close.mock.callCount(), 1);
    for (const channel of channels) {
      assert.equal(channel.close.mock.callCount(), 1);
      channel.readyState = "open";
      channel.onopen();
    }
    context.mock.timers.tick(15000);
    assert.equal(up.active, false);
    assert.deepEqual(events, gathering === "complete" ? ["Offer", "EndOfCandidates", "hard_timeout"] : ["hard_timeout"]);
  });
}

test("WebRtcP2pUpgrade 忽略已开通道时的迟到 soft_timeout 且音视频重组隔离不触发 IDR 风暴", async () => {
  const signals = [];
  const idrReqs = [];
  const receivedVideos = [];
  const receivedDatagrams = [];

  const up = new WebRtcP2pUpgrade({
    wasm: {
      wasm_parse_video_header: (payload) => ({
        frame_seq: 1,
        capture_timestamp_us: 100,
        display_id: payload[0],
        codec: 0,
        flags: payload[1],
        encode_time_us: 500,
        header_len: 2,
        payload_len: payload.length - 2,
      }),
    },
    getDisplays: () => [{ id: 0 }, { id: 1 }],
    getActiveDisplayId: () => 1,
    sendSignal: (kind, payload) => signals.push({ kind, payload }),
    requestIdr: (dispId, reason) => idrReqs.push({ dispId, reason }),
    onVideo: (pkt) => receivedVideos.push(pkt),
    onDatagram: (dg) => receivedDatagrams.push(dg),
  });

  // 模拟三条通道均已打开且 P2P 活跃
  up.pc = {};
  up.dcCtrl = { readyState: "open" };
  up.dcBulk = { readyState: "open" };
  up.dcMedia = { readyState: "open" };
  up.active = true;

  // 迟到 soft_timeout 绝不可把已开启的 P2P 关成黑屏
  await up.handleSignal({ kind: "FallbackRelay", payload: "soft_timeout" });
  assert.equal(up.active, true);
  assert.equal(signals[0]?.kind, "UpgradeReady");

  // 音频重组器丢片绝不可触发视频 IDR 请求
  up.audioReasm = {
    push: () => ({ done: false, kind: DC_KIND_AUDIO_DG, dropped_delta: 2 }),
    reset() {},
  };
  up.videoReasm = {
    push: () => ({
      done: true,
      kind: DC_KIND_VIDEO,
      dropped_delta: 1,
      payload: new Uint8Array([1, 0x01, 0xaa, 0xbb]), // display 1, KEYFRAME=0x01
    }),
    reset() {},
  };
  const audioChunk = new Uint8Array(12);
  audioChunk[0] = DC_KIND_AUDIO_DG;
  up.handleMediaChunk({ data: audioChunk.buffer });
  assert.equal(idrReqs.length, 0);

  // 新关键帧到达触发旧残片淘汰（dropped_delta = 1）时直接解锁并交付，不误发 IDR
  const videoChunk = new Uint8Array(12);
  videoChunk[0] = DC_KIND_VIDEO;
  up.handleMediaChunk({ data: videoChunk.buffer });
  assert.equal(idrReqs.length, 0);
  assert.equal(receivedVideos.length, 1);

  // 硬回退信号应关闭 P2P 活跃态并彻底销毁 RTCPeerConnection 防止泄漏与复燃
  let pcClosed = false;
  up.pc.close = () => { pcClosed = true; };
  await up.handleSignal({ kind: "FallbackRelay", payload: "ice_failed" });
  assert.equal(up.active, false);
  assert.equal(up.closed, true);
  assert.equal(pcClosed, true);

});

/**
 * 构造可记录请求/实际排程区间的假 AudioContext，支持在 connect 后推进时钟以复现 start 前竞态。
 */
function createFakeWebAudioEnv({
  currentTime = 5,
  duration = 0.01,
  advanceOnConnectSec = 0,
  advanceInsideStartSec = 0,
} = {}) {
  const scheduled = [];
  const contexts = [];
  const connectAdvances = Array.isArray(advanceOnConnectSec) ? advanceOnConnectSec : [advanceOnConnectSec];
  let connectCount = 0;
  class FakeAudioContext {
    constructor() {
      this.currentTime = currentTime;
      this.state = "running";
      this.destination = { name: "destination" };
      contexts.push(this);
    }
    createGain() {
      return { gain: { value: 1 }, connect() {} };
    }
    createBuffer(channels, frames, sampleRate) {
      return { duration, numberOfChannels: channels, length: frames, sampleRate, copyToChannel() {} };
    }
    createBufferSource() {
      const ctx = this;
      const src = {
        buffer: null,
        onended: null,
        stopped: false,
        disconnected: 0,
        connect() {
          const advance =
            connectAdvances[connectCount] ?? connectAdvances[connectAdvances.length - 1] ?? 0;
          connectCount += 1;
          ctx.currentTime += advance;
        },
        start(when) {
          // 模拟 Chromium 在 start() 内部推进一个 render quantum，导致实际起播晚于请求点。
          ctx.currentTime += advanceInsideStartSec;
          const bufferDuration = src.buffer?.duration || 0;
          const actualStart = Math.max(when, ctx.currentTime);
          const naturalEnd = actualStart + bufferDuration;
          const entry = {
            src,
            start: when,
            end: when + bufferDuration,
            actualStart,
            naturalEnd,
            actualEnd: naturalEnd,
            stopAt: null,
          };
          src.entry = entry;
          scheduled.push(entry);
        },
        stop(when) {
          if (typeof when === "number") {
            src.stopAt = when;
            if (src.entry) {
              src.entry.stopAt = when;
              src.entry.actualEnd = Math.max(
                src.entry.actualStart,
                Math.min(src.entry.naturalEnd, when)
              );
            }
          } else {
            src.stopped = true;
          }
        },
        disconnect() {
          src.disconnected += 1;
        },
      };
      return src;
    }
    resume() {
      return Promise.resolve();
    }
    close() {
      return Promise.resolve();
    }
  }
  return { fakeWindow: { AudioContext: FakeAudioContext }, scheduled, contexts };
}

/** 构造可手动推进时间的假定时器，验证 429 倒计时、跨作用域恢复与销毁清理。 */
function createFakeAuthTimers() {
  let currentTime = 0;
  let nextId = 1;
  const timeouts = new Map();
  const intervals = new Map();
  const timers = {
    setTimeout(fn, delay = 0) {
      const id = nextId++;
      timeouts.set(id, { fn, at: currentTime + delay });
      return id;
    },
    clearTimeout(id) {
      timeouts.delete(id);
    },
    setInterval(fn) {
      const id = nextId++;
      intervals.set(id, fn);
      return id;
    },
    clearInterval(id) {
      intervals.delete(id);
    },
  };
  return {
    timers,
    timeouts,
    intervals,
    now: () => currentTime,
    advance(ms) {
      currentTime += ms;
      for (const [id, entry] of [...timeouts]) {
        if (entry.at <= currentTime) {
          timeouts.delete(id);
          entry.fn();
        }
      }
      for (const fn of [...intervals.values()]) fn();
    },
  };
}

/** 构造最小 DOM 形状的账号表单与控制器，测试无需真实浏览器即可覆盖异步竞态。 */
function createAuthControllerHarness({
  api,
  registerMode = true,
  policy = "unknown",
  serverUrl = "https://desk.example/",
  now = () => 0,
  timers = globalThis,
} = {}) {
  const makeElement = (value = "") => {
    const classes = new Set();
    return {
      value,
      hidden: false,
      disabled: false,
      textContent: "",
      title: "",
      className: "",
      focused: false,
      attributes: {},
      classList: {
        add: (...names) => names.forEach((name) => classes.add(name)),
        remove: (...names) => names.forEach((name) => classes.delete(name)),
        contains: (name) => classes.has(name),
      },
      setAttribute(name, attrValue) {
        this.attributes[name] = String(attrValue);
      },
      removeAttribute(name) {
        delete this.attributes[name];
      },
      focus() {
        this.focused = true;
      },
    };
  };
  const elements = {
    serverUrl: makeElement(serverUrl),
    username: makeElement("alice"),
    password: makeElement("pw"),
    inviteRow: makeElement(),
    inviteInput: makeElement(),
    inviteLabel: makeElement(),
    policyHint: makeElement(),
    error: makeElement(),
    submit: makeElement(),
    toggle: makeElement(),
    title: makeElement(),
  };
  elements.error.hidden = true;
  const state = { registerMode, registerPolicy: policy };
  const controller = new AccountAuthController({ state, elements, api, now, timers });
  controller.applyPolicy(policy);
  controller.renderMode();
  return { controller, state, elements };
}

/** 构造符合服务端 AuthResponse 的成功夹具，避免测试桩绕过必填字段校验。 */
function createAuthResponse() {
  return {
    token: "token-a",
    expires_at: "2030-01-01T00:00:00Z",
    user: { id: "user-a", username: "alice" },
  };
}

/** 构造可手动完成的 Promise，用于确定性地模拟乱序健康探测与登录/注册响应。 */
function createDeferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

test("apiFetch 保留结构化错误 status/code/retryAfterSec 且 probeServerHealth 归一化注册策略而不改写本地配置", async () => {
  const { loginAccount, registerAccount, probeServerHealth } = await import("../web/api.js");
  const storage = new Map();
  globalThis.localStorage = {
    getItem: (key) => (storage.has(key) ? storage.get(key) : null),
    setItem: (key, value) => storage.set(key, String(value)),
    removeItem: (key) => storage.delete(key),
  };

  const readHeader = (headers, name) => {
    if (!headers) return null;
    const lower = name.toLowerCase();
    for (const [key, value] of Object.entries(headers)) {
      if (key.toLowerCase() === lower) return value;
    }
    return null;
  };
  const makeResp = ({ status, body, headers = null }) => ({
    ok: status >= 200 && status < 300,
    status,
    headers: { get: (name) => readHeader(headers, name) },
    json: async () => body,
  });

  let handler = async () => {
    throw new Error("unexpected fetch");
  };
  const prevFetch = globalThis.fetch;
  globalThis.fetch = (url, init) => handler(url, init);
  try {
    handler = async () =>
      makeResp({
        status: 403,
        body: { error: { code: "invite_code_invalid", message: "邀请码无效" } },
      });
    await assert.rejects(
      () => registerAccount("https://desk.example", "alice", "pw", "bad"),
      (err) =>
        err instanceof Error &&
        err.status === 403 &&
        err.code === "invite_code_invalid" &&
        err.message === "邀请码无效" &&
        err.retryAfterSec === undefined
    );

    handler = async () =>
      makeResp({
        status: 403,
        body: { error: { code: "registration_closed", message: "当前服务器已关闭新账号注册" } },
      });
    await assert.rejects(
      () => registerAccount("https://desk.example", "alice", "pw", ""),
      (err) => err.status === 403 && err.code === "registration_closed"
    );

    handler = async () =>
      makeResp({
        status: 429,
        headers: { "Retry-After": "12" },
        body: { error: { code: "too_many_requests", message: "请求过于频繁", retry_after_secs: 99 } },
      });
    await assert.rejects(
      () => loginAccount("https://desk.example", "alice", "pw"),
      (err) =>
        err.status === 429 &&
        err.code === "too_many_requests" &&
        err.message === "请求过于频繁" &&
        err.retryAfterSec === 12
    );

    // 响应正文中的 retry_after_secs 作为无 Retry-After 头时的兼容回退。
    handler = async () =>
      makeResp({
        status: 429,
        body: { error: { code: "too_many_requests", message: "请求过于频繁", retry_after_secs: 7 } },
      });
    await assert.rejects(
      () => loginAccount("https://desk.example", "alice", "pw"),
      (err) => err.status === 429 && err.retryAfterSec === 7
    );

    const settingsSnapshot = JSON.stringify({
      serverUrl: "https://old.example",
      relayUrl: "https://old.example/relay",
      theme: "dark",
    });
    const authSnapshot = JSON.stringify({ token: "keep-token", serverUrl: "https://old.example" });
    storage.set("nndesk_web_server_cfg_v1", settingsSnapshot);
    storage.set("nndesk_web_auth_session_v1", authSnapshot);

    handler = async (url) => {
      assert.ok(url.endsWith("/api/v1/health"));
      return makeResp({
        status: 200,
        body: {
          status: "ok",
          version: "0.2.0",
          registration_mode: "invite",
          embedded_relay_enabled: true,
          relay_url: "https://desk.example/relay",
        },
      });
    };
    const health = await probeServerHealth("https://desk.example/");
    assert.equal(health.registration_mode, "invite");
    assert.equal(health.embedded_relay_enabled, true);
    assert.equal(health.relay_url, "https://desk.example/relay");
    assert.equal(health.version, "0.2.0");
    assert.equal(typeof health.rttMs, "number");
    assert.equal(storage.get("nndesk_web_server_cfg_v1"), settingsSnapshot);
    assert.equal(storage.get("nndesk_web_auth_session_v1"), authSnapshot);

    handler = async () =>
      makeResp({
        status: 200,
        body: { status: "ok", relay_enabled: false, relay_url: null },
      });
    const legacy = await probeServerHealth("https://legacy.example");
    assert.equal(legacy.registration_mode, "unknown");
    assert.equal(legacy.embedded_relay_enabled, false);
    assert.equal(legacy.relay_url, "");

    handler = async () =>
      makeResp({ status: 200, body: { status: "ok", registration_mode: "closed" } });
    const closed = await probeServerHealth("https://desk.example");
    assert.equal(closed.registration_mode, "closed");
  } finally {
    globalThis.fetch = prevFetch;
  }
});

test("AccountAuthController 防双重提交且 POST 期间迟到健康探测不能解禁或覆盖策略", async () => {
  const health = createDeferred();
  const registration = createDeferred();
  const registerCalls = [];
  const { controller, state, elements } = createAuthControllerHarness({
    policy: "invite",
    api: {
      probeServerHealth: () => health.promise,
      registerAccount: (...args) => {
        registerCalls.push(args);
        return registration.promise;
      },
      loginAccount: async () => {
        throw new Error("unexpected login");
      },
    },
  });
  elements.inviteInput.value = "invite-1";

  const probePromise = controller.probePolicy();
  const first = controller.submit({ preventDefault() {} });
  const second = controller.submit({ preventDefault() {} });
  assert.equal(registerCalls.length, 1);
  assert.equal(controller.authSubmitting, true);
  assert.equal(elements.submit.disabled, true);
  assert.equal(elements.toggle.disabled, true);
  assert.equal(elements.serverUrl.disabled, true);

  health.resolve({ registration_mode: "open" });
  await probePromise;
  assert.equal(state.registerPolicy, "invite");
  assert.equal(elements.submit.disabled, true);
  assert.equal(elements.inviteInput.value, "invite-1");

  registration.resolve(createAuthResponse());
  await Promise.all([first, second]);
  assert.equal(registerCalls.length, 1);
  assert.equal(controller.authSubmitting, false);
  assert.equal(elements.submit.disabled, false);
  assert.equal(elements.toggle.disabled, false);
  assert.equal(elements.serverUrl.disabled, false);
  controller.destroy();
});

test("AccountAuthController 邀请码拒绝使旧 open 探测失效、open 策略清草稿且迟到错误不翻转模式", async () => {
  const health = createDeferred();
  const registration = createDeferred();
  const { controller, state, elements } = createAuthControllerHarness({
    policy: "unknown",
    api: {
      probeServerHealth: () => health.promise,
      registerAccount: () => registration.promise,
      loginAccount: async () => createAuthResponse(),
    },
  });
  elements.inviteInput.value = "bad";

  const probePromise = controller.probePolicy();
  const submitPromise = controller.submit({ preventDefault() {} });
  registration.reject({ status: 403, code: "invite_code_invalid", message: "邀请码无效" });
  await submitPromise;
  assert.equal(state.registerPolicy, "invite");
  assert.equal(elements.inviteRow.hidden, false);
  assert.equal(elements.inviteInput.focused, true);
  assert.equal(elements.inviteInput.classList.contains("field-invalid"), true);
  assert.match(elements.error.textContent, /邀请码/);

  health.resolve({ registration_mode: "open" });
  await probePromise;
  assert.equal(state.registerPolicy, "invite");
  assert.equal(elements.inviteRow.hidden, false);
  assert.equal(elements.inviteInput.value, "bad");

  controller.applyPolicy("open");
  assert.equal(elements.inviteInput.value, "");
  elements.inviteInput.value = "hidden-draft";
  let sentInvite = "unset";
  controller.api.registerAccount = async (...args) => {
    sentInvite = args[3];
    return createAuthResponse();
  };
  await controller.submit({ preventDefault() {} });
  assert.equal(sentInvite, "");
  assert.equal(elements.inviteInput.value, "");
  controller.destroy();

  // 即使外部已把模式切回登录，迟到的注册拒绝也不得重新翻回 Register 或展示旧错误。
  const lateRegistration = createDeferred();
  const late = createAuthControllerHarness({
    policy: "invite",
    api: {
      probeServerHealth: async () => ({ registration_mode: "invite" }),
      registerAccount: () => lateRegistration.promise,
      loginAccount: async () => createAuthResponse(),
    },
  });
  late.elements.inviteInput.value = "bad";
  const lateSubmit = late.controller.submit({ preventDefault() {} });
  late.state.registerMode = false;
  lateRegistration.reject({ status: 403, code: "invite_code_invalid", message: "邀请码无效" });
  await lateSubmit;
  assert.equal(late.state.registerMode, false);
  assert.equal(late.elements.error.hidden, true);
  assert.equal(late.elements.inviteRow.hidden, true);
  assert.equal(late.controller.authSubmitting, false);
  late.controller.destroy();
});

test("AccountAuthController HTTP 429 倒计时逐秒刷新、到期解禁且换服保留后台作用域", async () => {
  const clock = createFakeAuthTimers();
  let retryAfterSec = 3;
  const { controller, elements } = createAuthControllerHarness({
    registerMode: false,
    policy: "unknown",
    now: clock.now,
    timers: clock.timers,
    api: {
      probeServerHealth: async () => ({ registration_mode: "unknown" }),
      registerAccount: async () => createAuthResponse(),
      loginAccount: async () => {
        throw {
          status: 429,
          code: "too_many_requests",
          message: `请求过于频繁，请在 ${retryAfterSec} 秒后重试`,
          retryAfterSec,
        };
      },
    },
  });

  await controller.submit({ preventDefault() {} });
  assert.equal(elements.submit.disabled, true);
  assert.match(elements.error.textContent, /3 秒后重试/);
  assert.equal(clock.intervals.size, 1);

  clock.advance(1000);
  assert.match(elements.error.textContent, /2 秒后重试/);
  assert.equal(elements.submit.disabled, true);
  clock.advance(1000);
  assert.match(elements.error.textContent, /1 秒后重试/);
  assert.equal(elements.submit.disabled, true);
  clock.advance(1000);
  assert.match(elements.error.textContent, /已可重试/);
  assert.equal(elements.submit.disabled, false);
  assert.equal(clock.intervals.size, 0);
  assert.equal(controller.cooldown, null);

  retryAfterSec = 5;
  await controller.submit({ preventDefault() {} });
  assert.equal(elements.submit.disabled, true);
  assert.equal(clock.intervals.size, 1);
  elements.serverUrl.value = "https://other.example/";
  controller.handleServerUrlChanged(0);
  assert.equal(controller.cooldown, null);
  assert.equal(controller.cooldowns.has("login:https://desk.example"), true);
  assert.equal(clock.intervals.size, 1);
  assert.equal(elements.error.hidden, true);
  assert.equal(elements.submit.disabled, false);
  controller.destroy();
});

test("AccountAuthController 冷却 Map 在模式切换及 URL 编辑后自动恢复当前作用域倒计时", async () => {
  const clock = createFakeAuthTimers();
  const { controller, state, elements } = createAuthControllerHarness({
    registerMode: false,
    now: clock.now,
    timers: clock.timers,
    api: {
      probeServerHealth: async () => ({ registration_mode: "unknown" }),
      registerAccount: async () => createAuthResponse(),
      loginAccount: async () => {
        throw {
          status: 429,
          code: "too_many_requests",
          message: "请求过于频繁，请在 5 秒后重试",
          retryAfterSec: 5,
        };
      },
    },
  });
  await controller.submit({ preventDefault() {} });
  const loginKey = "login:https://desk.example";
  assert.equal(controller.cooldowns.has(loginKey), true);
  assert.equal(elements.submit.disabled, true);

  controller.toggleMode();
  await Promise.resolve();
  assert.equal(state.registerMode, true);
  assert.equal(controller.cooldowns.has(loginKey), true);
  assert.equal(elements.submit.disabled, false);
  assert.equal(clock.intervals.size, 1);

  clock.advance(1000);
  controller.toggleMode();
  assert.equal(state.registerMode, false);
  assert.equal(elements.submit.disabled, true);
  assert.match(elements.error.textContent, /4 秒后重试/);
  assert.equal(clock.intervals.size, 1);

  clock.advance(1000);
  elements.serverUrl.value = "https://desk.example";
  controller.handleServerUrlChanged(0);
  assert.equal(controller.cooldowns.has(loginKey), true);
  assert.equal(elements.submit.disabled, true);
  assert.match(elements.error.textContent, /3 秒后重试/);
  assert.equal(clock.intervals.size, 1);

  elements.serverUrl.value = "https://other.example/";
  controller.handleServerUrlChanged(0);
  assert.equal(controller.cooldowns.has(loginKey), true);
  assert.equal(elements.submit.disabled, false);
  assert.equal(clock.intervals.size, 1);
  elements.serverUrl.value = "https://desk.example/";
  controller.handleServerUrlChanged(0);
  assert.equal(elements.submit.disabled, true);
  assert.match(elements.error.textContent, /3 秒后重试/);
  assert.equal(clock.intervals.size, 1);
  controller.destroy();
  assert.equal(controller.cooldowns.size, 0);
});

test("OpusAudioPlayer 突发 16 帧 10ms 排程严格单调且永不重叠", async () => {
  const { OpusAudioPlayer } = await import("../web/media.js");
  const prevWindow = globalThis.window;
  const { fakeWindow, scheduled } = createFakeWebAudioEnv({ currentTime: 5, duration: 0.01 });
  globalThis.window = fakeWindow;
  try {
    const player = new OpusAudioPlayer();
    const frame = {
      numberOfChannels: 2,
      numberOfFrames: 480,
      sampleRate: 48000,
      copyTo(plane) {
        plane.fill(0.1);
      },
    };
    for (let i = 0; i < 16; i++) player.scheduleAudioData(frame);

    // 20ms 目标提前量 + 150ms 积压上限，按 10ms/帧确定性保留 14 帧，其余 2 帧被干净丢弃。
    assert.equal(scheduled.length, 14);
    let prevEnd = -Infinity;
    for (const item of scheduled) {
      assert.ok(item.start >= 5, `start ${item.start} should not be in the past`);
      assert.ok(item.start >= prevEnd - 1e-9, `interval overlap: ${item.start} < ${prevEnd}`);
      assert.ok(item.end > item.start, "interval duration should be positive");
      prevEnd = item.end;
    }
    assert.ok(scheduled[scheduled.length - 1].end - 5 <= 0.15 + 0.01 + 1e-9);
    assert.equal(player.activeSources.size, scheduled.length);

    scheduled[0].src.onended?.();
    assert.equal(player.activeSources.size, scheduled.length - 1);
  } finally {
    globalThis.window = prevWindow;
  }
});

test("OpusAudioPlayer 剩余 4ms 时零静音缝隙续接且真正欠流后按 currentTime 恢复", async () => {
  const { OpusAudioPlayer } = await import("../web/media.js");
  const prevWindow = globalThis.window;
  const { fakeWindow, scheduled, contexts } = createFakeWebAudioEnv({ currentTime: 10, duration: 0.01 });
  globalThis.window = fakeWindow;
  try {
    const player = new OpusAudioPlayer();
    const frame = {
      numberOfChannels: 2,
      numberOfFrames: 480,
      sampleRate: 48000,
      copyTo(plane) {
        plane.fill(0.1);
      },
    };

    player.nextPlayAt = 10.004;
    player.scheduleAudioData(frame);
    assert.equal(scheduled.length, 1);
    assert.ok(Math.abs(scheduled[0].start - 10.004) < 1e-9);
    assert.ok(Math.abs(scheduled[0].start - 10 - 0.004) < 1e-9);

    // currentTime 越过 cursor 后才是真正欠流，此时才允许重新缓冲到 now + 20ms。
    contexts[0].currentTime = 10.02;
    player.scheduleAudioData(frame);
    assert.equal(scheduled.length, 2);
    assert.ok(Math.abs(scheduled[1].start - 10.04) < 1e-9);
    assert.ok(scheduled[1].start >= scheduled[0].end);
  } finally {
    globalThis.window = prevWindow;
  }
});

test("OpusAudioPlayer start 前时钟推进时按实际起点钳制且连续源零重叠", async () => {
  const { OpusAudioPlayer } = await import("../web/media.js");
  const prevWindow = globalThis.window;
  const { fakeWindow, scheduled } = createFakeWebAudioEnv({
    currentTime: 1,
    duration: 0.01,
    advanceOnConnectSec: [0.01, 0.006],
  });
  globalThis.window = fakeWindow;
  try {
    const player = new OpusAudioPlayer();
    player.nextPlayAt = 1.004;
    const frame = {
      numberOfChannels: 2,
      numberOfFrames: 480,
      sampleRate: 48000,
      copyTo(plane) {
        plane.fill(0.1);
      },
    };
    player.scheduleAudioData(frame);
    player.scheduleAudioData(frame);

    assert.equal(scheduled.length, 2);
    assert.ok(Math.abs(scheduled[0].actualStart - 1.01) < 1e-9);
    assert.ok(Math.abs(scheduled[1].actualStart - 1.02) < 1e-9);
    assert.ok(scheduled[1].actualStart >= scheduled[0].actualEnd - 1e-9);
  } finally {
    globalThis.window = prevWindow;
  }
});

test("OpusAudioPlayer start 内部时钟推进时 stop(endAt) 截断旧源防止重叠", async () => {
  const { OpusAudioPlayer } = await import("../web/media.js");
  const prevWindow = globalThis.window;
  const { fakeWindow, scheduled } = createFakeWebAudioEnv({
    currentTime: 1,
    duration: 0.01,
    advanceInsideStartSec: 0.00267,
  });
  globalThis.window = fakeWindow;
  try {
    const player = new OpusAudioPlayer();
    player.nextPlayAt = 1.001;
    const frame = {
      numberOfChannels: 2,
      numberOfFrames: 480,
      sampleRate: 48000,
      copyTo(plane) {
        plane.fill(0.1);
      },
    };
    player.scheduleAudioData(frame);
    player.scheduleAudioData(frame);

    assert.equal(scheduled.length, 2);
    const [first, second] = scheduled;
    assert.ok(Math.abs(first.stopAt - 1.011) < 1e-9);
    assert.ok(Math.abs(second.stopAt - 1.021) < 1e-9);
    // 不截断时旧源自然结束点会越过下一源起点；stop(endAt) 后实际区间必须零重叠。
    assert.ok(first.naturalEnd > second.actualStart);
    assert.ok(first.actualEnd <= second.actualStart + 1e-9);
    assert.ok(Math.abs(player.nextPlayAt - second.stopAt) < 1e-9);
  } finally {
    globalThis.window = prevWindow;
  }
});

test("OpusAudioPlayer stop 递增代次并关闭解码器，迟到 output 不再排程", async () => {
  const { OpusAudioPlayer } = await import("../web/media.js");
  const prevWindow = globalThis.window;
  const prevAudioDecoder = globalThis.AudioDecoder;
  const { fakeWindow, scheduled } = createFakeWebAudioEnv({ currentTime: 3, duration: 0.01 });
  let outputCallback = null;
  let decoderClosed = false;
  class FakeAudioDecoder {
    constructor({ output }) {
      outputCallback = output;
      this.state = "configured";
      this.decodeQueueSize = 0;
    }
    configure() {
      this.state = "configured";
    }
    close() {
      decoderClosed = true;
      this.state = "closed";
    }
  }
  globalThis.window = fakeWindow;
  globalThis.AudioDecoder = FakeAudioDecoder;
  try {
    const player = new OpusAudioPlayer();
    assert.ok(player.ensureDecoder(2));
    const frame = {
      numberOfChannels: 2,
      numberOfFrames: 480,
      sampleRate: 48000,
      copyTo(plane) {
        plane.fill(0.1);
      },
    };
    player.scheduleAudioData(frame);
    assert.equal(scheduled.length, 1);
    const epoch = player.epoch;

    player.stop();
    assert.equal(player.epoch, epoch + 1);
    assert.equal(decoderClosed, true);
    assert.equal(player.decoder, null);
    assert.equal(scheduled[0].src.stopped, true);

    let lateDataClosed = false;
    outputCallback({
      ...frame,
      close() {
        lateDataClosed = true;
      },
    });
    assert.equal(lateDataClosed, true);
    assert.equal(scheduled.length, 1);
  } finally {
    globalThis.window = prevWindow;
    globalThis.AudioDecoder = prevAudioDecoder;
  }
});

test("OpusAudioPlayer 静音与 reset 立即停止断开已排程源并清空排程防止残留播放", async () => {
  const { OpusAudioPlayer } = await import("../web/media.js");
  const prevWindow = globalThis.window;
  const { fakeWindow, scheduled } = createFakeWebAudioEnv({ currentTime: 8, duration: 0.01 });
  globalThis.window = fakeWindow;
  try {
    const frame = {
      numberOfChannels: 2,
      numberOfFrames: 480,
      sampleRate: 48000,
      copyTo(plane) {
        plane.fill(0.1);
      },
    };
    const player = new OpusAudioPlayer();
    for (let i = 0; i < 4; i++) player.scheduleAudioData(frame);
    assert.equal(scheduled.length, 4);

    player.setEnabled(false);
    assert.equal(player.enabled, false);
    assert.equal(player.nextPlayAt, 0);
    assert.equal(player.nextAudioPlayTime, 0);
    assert.equal(player.activeSources.size, 0);
    for (const { src } of scheduled) {
      assert.equal(src.stopped, true);
      assert.ok(src.disconnected >= 1);
    }

    scheduled.length = 0;
    player.setEnabled(true);
    for (let i = 0; i < 3; i++) player.scheduleAudioData(frame);
    assert.equal(scheduled.length, 3);
    let decoderClosed = false;
    player.decoder = {
      state: "configured",
      close() {
        decoderClosed = true;
      },
    };

    player.reset();
    assert.equal(decoderClosed, true);
    assert.equal(player.decoder, null);
    assert.equal(player.enabled, true);
    assert.equal(player.nextPlayAt, 0);
    assert.equal(player.nextAudioPlayTime, 0);
    assert.equal(player.activeSources.size, 0);
    for (const { src } of scheduled) {
      assert.equal(src.stopped, true);
      assert.ok(src.disconnected >= 1);
    }
  } finally {
    globalThis.window = prevWindow;
  }
});

test("apiFetch 正确提取服务端嵌套 error.message 且 logoutAccount 先解绑 controller 并轮换本地密钥", async () => {
  const { loginAccount, logoutAccount } = await import("../web/api.js");
  const storage = new Map([["nndesk_web_ed25519_sk_v1", "deadbeef"]]);
  globalThis.localStorage = {
    getItem: (k) => (storage.has(k) ? storage.get(k) : null),
    setItem: (k, v) => storage.set(k, String(v)),
    removeItem: (k) => storage.delete(k),
  };

  const calls = [];
  const prevFetch = globalThis.fetch;
  globalThis.fetch = async (url, init) => {
    calls.push({ url, method: init?.method || "GET" });
    if (url.endsWith("/api/v1/auth/login")) {
      return {
        ok: false,
        status: 401,
        json: async () => ({ error: { code: "unauthorized", message: "用户名或密码错误" } }),
      };
    }
    return { ok: true, status: 200, json: async () => ({ status: "ok" }) };
  };
  try {
    await assert.rejects(
      () => loginAccount("https://desk.example", "alice", "bad"),
      (err) => err instanceof Error && err.message === "用户名或密码错误" && err.status === 401
    );

    await logoutAccount("https://desk.example", "tok-123", "ep-browser-1", { rotateIdentity: true });
    assert.deepEqual(
      calls.slice(1),
      [
        { url: "https://desk.example/api/v1/devices/ep-browser-1", method: "DELETE" },
        { url: "https://desk.example/api/v1/auth/logout", method: "POST" },
      ]
    );
    assert.equal(storage.has("nndesk_web_ed25519_sk_v1"), false);
  } finally {
    globalThis.fetch = prevFetch;
  }
});

test("移动端软键盘哨兵差量、本地输入框识别与友好显示器命名", async () => {
  const { IME_SENTINEL, extractSoftKeyboardDiff, isEditableLocalControl } = await import("../web/input_ime.js");
  const { formatDisplayLabel } = await import("../web/api.js");

  // 软键盘输入英文/数字/符号（keyCode=229 无 compositionend）应准确提取新增文本
  assert.deepEqual(extractSoftKeyboardDiff(`${IME_SENTINEL}abc123!`), { text: "abc123!", deleted: false });
  // 软键盘按 Backspace 删掉哨兵应识别为 deleted=true
  assert.deepEqual(extractSoftKeyboardDiff(""), { text: "", deleted: true });
  // 本地输入框判定：排除 #ime-proxy 自身，放行 <input>/<textarea>/<select>
  const imeProxy = { tagName: "TEXTAREA", isContentEditable: false };
  const searchBox = { tagName: "INPUT", isContentEditable: false };
  const topbarBtn = { tagName: "BUTTON", isContentEditable: false };
  assert.equal(isEditableLocalControl(imeProxy, imeProxy), false);
  assert.equal(isEditableLocalControl(searchBox, imeProxy), true);
  assert.equal(isEditableLocalControl(topbarBtn, imeProxy), false);

  // 友好显示器名规整 \\.\DISPLAYn
  assert.equal(formatDisplayLabel({ name: "\\\\.\\DISPLAY1", model_name: "PHL 279P1" }, 0), "显示器 1 · PHL 279P1");
  assert.equal(formatDisplayLabel({ name: "\\\\.\\DISPLAY35", model_name: null }, 1), "显示器 35");
  assert.equal(formatDisplayLabel({ name: "", model_name: "" }, 2), "显示器 3");
});

test("WebRtcBulkSubstream 与 waitDataChannelDrain 响应 AbortSignal 立即中断，且仅观看模式拦截上传", async () => {
  const { WebRtcBulkSubstream } = await import("../web/webrtc_bulk.js");
  const { StreamingFileManager } = await import("../web/files.js");

  // 1. 阻塞在 recvFrameObj() 时取消 AbortSignal 必须立即抛 AbortError
  const sub = new WebRtcBulkSubstream(1, 1, async () => {}, () => {});
  const ac1 = new AbortController();
  const recvPromise = sub.recvFrameObj(ac1.signal);
  ac1.abort();
  await assert.rejects(recvPromise, (e) => e?.name === "AbortError");
  assert.equal(sub.waiters.length, 0);

  // 2. 阻塞在 waitDataChannelDrain 时取消 AbortSignal 必须立即抛 AbortError
  const fakeDc = {
    readyState: "open",
    bufferedAmount: 2 * 1024 * 1024,
    bufferedAmountLowThreshold: 0,
    addEventListener() {},
    removeEventListener() {},
  };
  const ac2 = new AbortController();
  const drainPromise = waitDataChannelDrain(fakeDc, 1024 * 1024, 256 * 1024, ac2.signal);
  ac2.abort();
  await assert.rejects(drainPromise, (e) => e?.name === "AbortError");

  // 3. 仅观看模式（canMutate=false）直接拦截文件上传
  const fm = new StreamingFileManager(() => ({ wasm: {} }), () => {}, () => false);
  await assert.rejects(
    () => fm.uploadFile({ name: "a.bin", size: 10 }, "/incoming"),
    /仅观看模式/
  );
});

test("openBulkStream 失败时文件任务转 failed 且下载磁盘句柄被可靠中止，不永久卡 handshaking", async () => {
  const { StreamingFileManager } = await import("../web/files.js");
  let abortedWritable = false;
  const prevWindow = globalThis.window;
  globalThis.window = {
    showSaveFilePicker: async () => ({
      createWritable: async () => ({
        write: async () => {},
        close: async () => {},
        abort: async () => { abortedWritable = true; },
      }),
    }),
  };
  try {
    const updates = [];
    const fm = new StreamingFileManager(
      () => ({
        wasm: {},
        openBulkStream: async () => { throw new Error("QUIC 批量通道未就绪"); },
      }),
      (tasks) => updates.push(tasks.map((t) => ({ state: t.state, detail: t.detail }))),
      () => true
    );
    await assert.rejects(() => fm.uploadFile({ name: "up.bin", size: 1024 }, "/incoming"), /批量通道未就绪/);
    await assert.rejects(() => fm.downloadFile("/remote/down.bin", "down.bin"), /批量通道未就绪/);
    assert.equal(abortedWritable, true);
    const states = fm.listTasks().map((t) => t.state);
    assert.deepEqual(states, ["failed", "failed"]);
    fm.clearFinished();
    assert.equal(fm.listTasks().length, 0);
  } finally {
    globalThis.window = prevWindow;
  }
});

test("OpusAudioPlayer.reset 清理旧解码器与排程且不主动创建 AudioContext，resolveConnectTarget 正确解析并校验", async () => {
  const { OpusAudioPlayer } = await import("../web/media.js");
  const { copyTextSafely, formatOsName, normalizeDeviceOs } = await import("../web/ui_icons.js");

  const player = new OpusAudioPlayer();
  let decoderClosed = false;
  player.decoder = { state: "configured", close() { decoderClosed = true; } };
  player.nextPlayAt = 42;
  player.enabled = false;
  player.reset();
  assert.equal(decoderClosed, true);
  assert.equal(player.decoder, null);
  assert.equal(player.ctx, null);
  assert.equal(player.nextPlayAt, 0);
  assert.equal(player.enabled, true);

  const resolved = resolveConnectTarget({
    wasm: {
      wasm_parse_share_input: () => ({
        pin: "654321",
        ticket: { address: { endpoint_id: "ep123", relay_url: "http://desk.example/relay" }, device_name: "Studio" },
      }),
    },
    rawTarget: "nnd1:abc 654321",
    credential: "",
    hostNameHint: "",
    relayUrlOverride: "",
    pageCfg: { pageOrigin: "https://desk.example", pageProtocol: "https:", serverUrl: "https://desk.example", customRelayUrl: "" },
  });
  assert.equal(resolved.endpointId, "ep123");
  assert.equal(resolved.effectiveCred, "654321");
  assert.equal(resolved.effectiveAuthMethod, "pin");
  assert.equal(resolved.hostName, "Studio");
  assert.equal(resolved.safeRelayUrls[0], "https://desk.example/relay");

  assert.equal(normalizeDeviceOs("Darwin"), "macos");
  assert.equal(formatOsName("windows"), "Windows");
  assert.equal(await copyTextSafely("abc"), false);
});

test("resolveConnectTarget 区分分享 PIN、粘贴自动拆填与用户输入的 6 位密码", () => {
  const pageCfg = {
    pageOrigin: "https://desk.example",
    pageProtocol: "https:",
    serverUrl: "https://desk.example",
    customRelayUrl: "",
  };
  const wasm = {
    wasm_parse_share_input: (raw) => raw.includes("nnd1:")
      ? {
          pin: "654321",
          ticket: { address: { endpoint_id: "ep123" }, device_name: "Studio" },
        }
      : { pin: null, ticket: null, bare_endpoint_id: raw },
  };

  // 粘贴处理器把 PIN 拆填到独立输入框后，通过显式 authMethod 保留同一来源。
  const pasted = resolveConnectTarget({
    wasm, rawTarget: "ep123", credential: "654321", authMethod: "pin",
    hostNameHint: "", relayUrlOverride: "", pageCfg,
  });
  assert.equal(pasted.effectiveAuthMethod, "pin");

  // 完整分享文本仍在目标框时，相同 PIN 也属于分享凭据；不同值则是用户的新输入。
  const shared = resolveConnectTarget({
    wasm, rawTarget: "nnd1:abc 654321", credential: "654321",
    hostNameHint: "", relayUrlOverride: "", pageCfg,
  });
  assert.equal(shared.effectiveAuthMethod, "pin");
  const overridden = resolveConnectTarget({
    wasm, rawTarget: "nnd1:abc 654321", credential: "999999",
    hostNameHint: "", relayUrlOverride: "", pageCfg,
  });
  assert.equal(overridden.effectiveCred, "999999");
  assert.equal(overridden.effectiveAuthMethod, "");

  // 裸 EndpointId + 用户输入的 6 位数字保持自动推断；显式参数始终优先。
  const manual = resolveConnectTarget({
    wasm, rawTarget: "ep123", credential: "654321",
    hostNameHint: "", relayUrlOverride: "", pageCfg,
  });
  assert.equal(manual.effectiveAuthMethod, "");
  const explicit = resolveConnectTarget({
    wasm, rawTarget: "ep123", credential: "654321", authMethod: "unattended",
    hostNameHint: "", relayUrlOverride: "", pageCfg,
  });
  assert.equal(explicit.effectiveAuthMethod, "unattended");
});

test("Web 布局与桌面端同步契约及 Service Worker 预缓存完整性检查", async () => {
  const fs = await import("node:fs");
  const path = await import("node:path");
  const webDir = path.resolve(import.meta.dirname, "../web");
  const html = fs.readFileSync(path.join(webDir, "index.html"), "utf8");
  const sw = fs.readFileSync(path.join(webDir, "sw.js"), "utf8");

  // 1. 已移除冗余「全部设备」入口，设置位于顶栏，本机节点输入框使用 placeholder 而非假 value
  assert.equal(html.includes("全部设备"), false);
  assert.ok(html.includes('id="btn-nav-settings"'));
  assert.ok(html.includes('id="local-ep-display" class="field mono" readonly value="" placeholder="首次连接或登录时生成"'));
  assert.ok(html.includes('placeholder="验证码 / PIN / 无人值守密码"'));
  assert.ok(html.includes("6 位数字会自动兼容临时 PIN 与无人值守密码"));
  // 2. 控制中心为三分段（画质 / 视图 / 工具）+ 固定底栏，HUD 为双列网格
  assert.ok(html.includes('data-cc-tab="quality"'));
  assert.ok(html.includes('data-cc-tab="view"'));
  assert.ok(html.includes('data-cc-tab="tools"'));
  assert.ok(html.includes('class="hud-grid"'));
  // 3. web 目录下全部前端 JS 模块均已登记在 sw.js PRECACHE_URLS，防止发版缓存漏网
  const jsFiles = fs.readdirSync(webDir).filter((f) => f.endsWith(".js") && f !== "sw.js");
  for (const file of jsFiles) {
    assert.ok(sw.includes(`"./${file}"`), `sw.js PRECACHE_URLS 缺少 ./${file}`);
  }
});

test("SessionPopoutManager 手动收回弹窗/PiP 必回发 docked 且 destroy 静默清理", async () => {
  const { SessionPopoutManager } = await import("../web/popout.js");
  const prevWin = globalThis.window;
  const listeners = new Map();
  globalThis.window = {
    location: { origin: "https://desk.example" },
    addEventListener: (k, fn) => listeners.set(k, fn),
    removeEventListener: (k) => listeners.delete(k),
  };
  try {
    const events = [];
    let idrCount = 0;
    const mgr = new SessionPopoutManager({
      mainCanvas: { getContext: () => ({ drawImage() {} }) },
      getHostName: () => "Studio",
      getActiveDisplayId: () => 0,
      getRemoteOs: () => "windows",
      getTransport: () => ({ requestIdrThrottled: () => { idrCount += 1; } }),
      onStateChange: (m) => events.push(m),
    });
    let closedPop = false;
    mgr.popupWin = { closed: false, close() { closedPop = true; } };
    mgr.closePopup(true);
    assert.equal(closedPop, true);
    assert.deepEqual(events, ["docked"]);
    assert.equal(idrCount, 1);

    let closedPip = false;
    mgr.pipWin = { closed: false, close() { closedPip = true; } };
    mgr.closePip(true);
    assert.equal(closedPip, true);
    assert.deepEqual(events, ["docked", "docked"]);

    // destroy 不应再误发 docked 事件
    mgr.popupWin = { closed: false, close() {} };
    mgr.destroy();
    assert.deepEqual(events, ["docked", "docked"]);
  } finally {
    globalThis.window = prevWin;
  }
});

/** 构造不依赖浏览器的形状渲染器，策略测试同时校验热点是否进入最终 CSS。 */
function cursorPolicyHarness() {
  const renderer = {
    resetCount: 0,
    toCssCursor(shape) {
      return `url("data:image/png;base64,shape-${shape.shape_id}") ${shape.hotspot_x} ${shape.hotspot_y}, auto`;
    },
    reset(canvas = null) {
      this.resetCount += 1;
      if (canvas) canvas.style.cursor = "";
    },
  };
  return { policy: new CursorOwnershipPolicy(renderer), renderer };
}

/** 配置现代独立形状主机，并确认第 1 个 epoch 的 LocalOverlay 呈现。 */
function configureSeparatedPolicy(policy, displayId = 1) {
  policy.setPeerCapabilities({
    feature_bits: FEAT_CURSOR_PRESENTATION,
    capture_backend: "DXGI",
  }, { displayId });
  return policy.handleCursorMessage({
    CursorPresentationChanged: {
      display_id: displayId,
      binding_generation: 1,
      epoch: 1,
      capture_mode: "Separate",
      embedded: false,
      effective_mode: "LocalOverlay",
      effective_from_frame_seq: 0,
    },
  }, displayId);
}

/** 构造现代状态增量；shape=null 覆盖位置/可见性-only 的缓存复用路径。 */
function modernCursorState(displayId, sequence, visible, shape = null) {
  return {
    display_id: displayId,
    binding_generation: 1,
    epoch: 1,
    sequence,
    visible,
    x_norm: 1234,
    y_norm: 5678,
    shape_id: 77,
    shape,
  };
}

const testCursorBitmap = () => ({
  width: 2,
  height: 1,
  hotspot_x: 1,
  hotspot_y: 0,
  rgba_pixels: [255, 0, 0, 255, 0, 255, 0, 255],
});

test("CursorOwnershipPolicy 对现代及 SCK/PipeWire 旧主机的内嵌视频统一使用 none", () => {
  for (const label of ["SCK", "PipeWire"]) {
    const { policy } = cursorPolicyHarness();
    assert.equal(legacyCaptureModeForBackend(label), "Embedded");
    const canvas = { style: { cursor: "auto" } };
    const css = policy.setPeerCapabilities({
      feature_bits: 0,
      capture_backend: label,
    }, { displayId: 1 });
    assert.equal(applyCursorToCanvas(canvas, css), "none");
    assert.equal(canvas.style.cursor, "none");
    // 旧主机即使补发形状也不得再叠加本地自定义光标。
    assert.equal(policy.handleCursorMessage({
      CursorShape: { shape_id: 5, visible: true, ...testCursorBitmap() },
    }, 1), "none");
  }

  const { policy } = cursorPolicyHarness();
  policy.setPeerCapabilities({
    feature_bits: FEAT_CURSOR_PRESENTATION,
    capture_backend: "SCK",
  }, { displayId: 4 });
  assert.equal(policy.handleCursorMessage({
    CursorPresentationChanged: {
      display_id: 4,
      binding_generation: 2,
      epoch: 3,
      capture_mode: "Embedded",
      embedded: true,
      effective_mode: "EmbeddedVideo",
      effective_from_frame_seq: 100,
    },
  }, 4), "auto");
  assert.equal(policy.onFramePresented(99), "auto");
  assert.equal(policy.onFramePresented(100), "none");
});

test("CursorOwnershipPolicy 独立形状使用自定义 CSS、位置增量复用缓存且 visible=false 为 none", () => {
  const { policy } = cursorPolicyHarness();
  assert.equal(configureSeparatedPolicy(policy), "auto");
  const custom = 'url("data:image/png;base64,shape-77") 1 0, auto';
  const customCanvas = { style: { cursor: "auto" } };
  const customCss = policy.handleCursorMessage({
    CursorState: modernCursorState(1, 1, true, testCursorBitmap()),
  }, 1);
  assert.equal(applyCursorToCanvas(customCanvas, customCss), custom);
  assert.equal(customCanvas.style.cursor, custom);
  assert.equal(policy.handleCursorMessage({
    CursorState: modernCursorState(1, 2, true),
  }, 1), custom);
  const hiddenCss = policy.handleCursorMessage({
    CursorState: modernCursorState(1, 3, false),
  }, 1);
  const canvas = { style: { cursor: custom } };
  assert.equal(applyCursorToCanvas(canvas, hiddenCss), "none");
  assert.equal(canvas.style.cursor, "none");
  assert.equal(policy.handleCursorMessage({
    CursorState: modernCursorState(1, 4, true),
  }, 1), custom);
  // 同 epoch 的重复/乱序 sequence 不得把已恢复的光标重新隐藏。
  assert.equal(policy.handleCursorMessage({
    CursorState: modernCursorState(1, 4, false),
  }, 1), custom);
  assert.equal(policy.handleCursorMessage({
    CursorState: modernCursorState(1, 5, true, { ...testCursorBitmap(), rgba_pixels: [] }),
  }, 1), "auto");
  assert.equal(policy.shapes.has("77"), false);
});

test("CursorOwnershipPolicy 旧 DXGI 分离形状与显式隐藏遵循同一所有权策略", () => {
  assert.equal(legacyCaptureModeForBackend("DXGI"), "Separate");
  assert.equal(legacyCaptureModeForBackend("X11"), "Separate");
  assert.equal(legacyCaptureModeForBackend("GDI"), "Excluded");
  assert.equal(legacyCaptureModeForBackend("unknown"), null);
  const { policy } = cursorPolicyHarness();
  policy.setPeerCapabilities({ feature_bits: 0, capture_backend: "DXGI" }, { displayId: 1 });
  assert.equal(policy.handleCursorMessage({
    CursorShape: { shape_id: 9, visible: true, ...testCursorBitmap() },
  }, 1), 'url("data:image/png;base64,shape-9") 1 0, auto');
  assert.equal(policy.handleCursorMessage({
    CursorShape: {
      shape_id: 9, visible: false, width: 0, height: 0,
      hotspot_x: 0, hotspot_y: 0, rgba_pixels: [],
    },
  }, 1), "none");
});

test("CursorOwnershipPolicy 重连和切屏清空形状缓存且拒绝旧显示器状态", () => {
  const { policy, renderer } = cursorPolicyHarness();
  configureSeparatedPolicy(policy);
  const custom = policy.handleCursorMessage({
    CursorState: modernCursorState(1, 1, true, testCursorBitmap()),
  }, 1);
  assert.ok(custom.startsWith("url("));
  const canvas = { style: { cursor: custom } };
  policy.onFramePresented(40);
  assert.equal(policy.lastPresentedFrameSeq, 40n);

  policy.reset(canvas);
  assert.equal(policy.lastPresentedFrameSeq, 0n);
  assert.equal(policy.effectiveCss(), "auto");
  assert.equal(policy.shapes.size, 0);
  assert.equal(canvas.style.cursor, "");
  assert.ok(renderer.resetCount > 0);

  // 新连接即使收到旧 shape_id 的 position-only 增量，也不得复活重连前位图。
  configureSeparatedPolicy(policy);
  assert.equal(policy.handleCursorMessage({
    CursorState: modernCursorState(1, 1, true),
  }, 1), "auto");
  assert.equal(policy.handleCursorMessage({
    CursorState: modernCursorState(1, 2, true, testCursorBitmap()),
  }, 1), custom);

  policy.onFramePresented(50);
  assert.equal(policy.resetForDisplay(2, canvas), "auto");
  assert.equal(policy.lastPresentedFrameSeq, 0n);
  assert.equal(policy.shapes.size, 0);
  assert.equal(policy.handleCursorMessage({
    CursorState: modernCursorState(1, 3, false),
  }, 2), "auto");
  policy.handleCursorMessage({
    CursorPresentationChanged: {
      display_id: 2,
      binding_generation: 1,
      epoch: 1,
      capture_mode: "Separate",
      embedded: false,
      effective_mode: "LocalOverlay",
      effective_from_frame_seq: 0,
    },
  }, 2);
  assert.equal(policy.handleCursorMessage({
    CursorState: modernCursorState(2, 1, true),
  }, 2), "auto");
});

test("CursorOwnershipPolicy 暂存 bootstrap 前的能力与首帧并在之后按序重放", () => {
  const { policy } = cursorPolicyHarness();
  assert.equal(policy.handleCursorMessage({
    PeerCapabilitiesExt: {
      feature_bits: FEAT_CURSOR_PRESENTATION,
      capture_backend: "SCK",
      cursor_presentation_supported: true,
      legacy_capture_mode: null,
    },
  }, 4), null);
  assert.equal(policy.handleCursorMessage({
    CursorPresentationChanged: {
      display_id: 4,
      binding_generation: 2,
      epoch: 3,
      capture_mode: "Embedded",
      embedded: true,
      effective_mode: "EmbeddedVideo",
      effective_from_frame_seq: 0,
    },
  }, 4), null);
  assert.equal(policy.pendingMessages.length, 2);
  // bootstrap 尚未收到宿主扩展时也不得覆盖随后排队的更新。
  assert.equal(policy.setPeerCapabilities(null, { displayId: 4 }), "none");
  assert.equal(policy.pendingMessages.length, 0);
});

test("CursorOwnershipPolicy 未来 epoch 状态在呈现确认前不污染当前光标", () => {
  const { policy } = cursorPolicyHarness();
  configureSeparatedPolicy(policy);
  const custom = policy.handleCursorMessage({
    CursorState: modernCursorState(1, 1, true, testCursorBitmap()),
  }, 1);
  const futureHide = modernCursorState(1, 1, false);
  futureHide.epoch = 2;
  assert.equal(policy.handleCursorMessage({ CursorState: futureHide }, 1), custom);
  assert.equal(policy.effectiveCss(), custom);
  assert.equal(policy.pendingStates.length, 1);

  assert.equal(policy.handleCursorMessage({
    CursorPresentationChanged: {
      display_id: 1,
      binding_generation: 1,
      epoch: 2,
      capture_mode: "Separate",
      embedded: false,
      effective_mode: "LocalOverlay",
      effective_from_frame_seq: 0,
    },
  }, 1), "none");
  assert.equal(policy.pendingStates.length, 0);
});

const MAX_U64_STRING = 0xffffffffffffffffn.toString();
const FNV_SHAPE_ID = 0xcbf29ce484222325n.toString();

/** 配置具有全 64 位 epoch/generation 的独立形状流。 */
function configureLargeSeparatedPolicy(policy, displayId = 1) {
  policy.setPeerCapabilities({
    feature_bits: FEAT_CURSOR_PRESENTATION,
    capture_backend: "DXGI",
  }, { displayId });
  return policy.handleCursorMessage({
    CursorPresentationChanged: {
      display_id: displayId,
      binding_generation: MAX_U64_STRING,
      epoch: MAX_U64_STRING,
      capture_mode: "Separate",
      embedded: false,
      effective_mode: "LocalOverlay",
      effective_from_frame_seq: "0",
    },
  }, displayId);
}

/** 构造使用十进制字符串的大序号状态，sequence 可精确跨过 MAX_SAFE_INTEGER。 */
function largeCursorState(shapeId, sequence, visible = true, shape = null) {
  const state = modernCursorState(1, sequence, visible, shape);
  state.binding_generation = MAX_U64_STRING;
  state.epoch = MAX_U64_STRING;
  state.shape_id = shapeId;
  return state;
}

test("Iroh 与 WebRTC 控制路径保留 u64::MAX/FNV shape_id 及大序号缓存身份", async () => {
  const { NnDeskHybridTransport } = await import("../web/transport.js");
  for (const shapeId of [MAX_U64_STRING, FNV_SHAPE_ID]) {
    assert.equal(normalizeShapeId(shapeId), shapeId);
    for (const path of ["iroh", "webrtc"]) {
      const { policy } = cursorPolicyHarness();
      configureLargeSeparatedPolicy(policy);
      const message = {
        CursorState: largeCursorState(shapeId, "9007199254740992", true, testCursorBitmap()),
      };
      let decoded = null;
      if (path === "iroh") {
        const transport = new NnDeskHybridTransport({
          onControlEvent: (msg) => { decoded = msg; },
        });
        transport.handleIncomingControl(message, null, "iroh");
      } else {
        const up = new WebRtcP2pUpgrade({
          wasm: { wasm_decode_control_frame: () => message },
          onControl: (msg) => { decoded = msg; },
        });
        up.ctrlReasm = {
          push: () => ({
            done: true,
            kind: DC_KIND_CONTROL,
            payload: new Uint8Array([1]),
          }),
        };
        up.handleCtrlChunk({ data: new ArrayBuffer(1) });
      }
      assert.equal(decoded?.CursorState?.shape_id, shapeId, path);
      const expected = `url("data:image/png;base64,shape-${shapeId}") 1 0, auto`;
      assert.equal(policy.handleCursorMessage(decoded, 1), expected, path);

      // 序号 9007199254740992/3 在 Number 中会碰撞，BigInt 必须仍接受新状态并拒绝旧状态。
      assert.equal(policy.handleCursorMessage({
        CursorState: largeCursorState(shapeId, "9007199254740993", true),
      }, 1), expected, path);
      assert.equal(policy.handleCursorMessage({
        CursorState: largeCursorState(shapeId, "9007199254740992", false),
      }, 1), expected, path);
    }
  }
});

test("CursorOwnershipPolicy 的 shape 缓存将零和空 ID 视为无形状", () => {
  assert.equal(normalizeShapeId("0"), null);
  assert.equal(normalizeShapeId(""), null);
  assert.equal(normalizeShapeId(0), null);
  assert.equal(normalizeShapeId(0n), null);
  for (const shapeId of ["0", "", 0, 0n]) {
    const { policy } = cursorPolicyHarness();
    configureSeparatedPolicy(policy);
    const state = modernCursorState(1, 1, true, testCursorBitmap());
    state.shape_id = shapeId;
    assert.equal(policy.handleCursorMessage({ CursorState: state }, 1), "auto");
    assert.equal(policy.shapes.size, 0);
  }
});

test("CursorOwnershipPolicy 在 effective_from_frame_seq 边界才切换且最高 eligible epoch 优先", () => {
  const { policy } = cursorPolicyHarness();
  policy.setPeerCapabilities({
    feature_bits: FEAT_CURSOR_PRESENTATION,
    capture_backend: "SCK",
  }, { displayId: 1 });
  const presentation = (epoch, captureMode, effectiveMode, frameSeq) => ({
    CursorPresentationChanged: {
      display_id: 1,
      binding_generation: 1,
      epoch,
      capture_mode: captureMode,
      embedded: captureMode === "Embedded",
      effective_mode: effectiveMode,
      effective_from_frame_seq: frameSeq,
    },
  });
  assert.equal(policy.handleCursorMessage(
    presentation(1, "Embedded", "EmbeddedVideo", 0), 1
  ), "none");
  assert.equal(policy.handleCursorMessage(
    presentation(2, "Excluded", "NativeLocal", 10), 1
  ), "none");
  assert.equal(policy.pendingPresentations.length, 1);
  for (let frame = 1; frame <= 9; frame++) {
    assert.equal(policy.onFramePresented(frame), "none");
  }
  assert.equal(policy.onFramePresented(10), "auto");
  assert.equal(policy.pendingPresentations.length, 0);

  // 两个迁移同时到达第 20 帧时，epoch 4 而不是较低的 epoch 3 获胜。
  assert.equal(policy.handleCursorMessage(
    presentation(4, "Embedded", "EmbeddedVideo", 20), 1
  ), "auto");
  assert.equal(policy.handleCursorMessage(
    presentation(3, "Excluded", "NativeLocal", 20), 1
  ), "auto");
  assert.equal(policy.onFramePresented(19), "auto");
  assert.equal(policy.onFramePresented(20), "none");
  assert.equal(policy.pendingPresentations.length, 0);
});

test("CursorOwnershipPolicy 的大帧序号边界不经 Number 中转", () => {
  const { policy } = cursorPolicyHarness();
  policy.setPeerCapabilities({
    feature_bits: FEAT_CURSOR_PRESENTATION,
    capture_backend: "SCK",
  }, { displayId: 1 });
  assert.equal(policy.handleCursorMessage({
    CursorPresentationChanged: {
      display_id: 1,
      binding_generation: 1,
      epoch: 1,
      capture_mode: "Embedded",
      embedded: true,
      effective_mode: "EmbeddedVideo",
      effective_from_frame_seq: MAX_U64_STRING,
    },
  }, 1), "auto");
  assert.equal(policy.onFramePresented("9007199254740993"), "auto");
  assert.equal(policy.onFramePresented(MAX_U64_STRING), "none");
  assert.equal(policy.lastPresentedFrameSeq, BigInt(MAX_U64_STRING));
});

test("CursorOwnershipPolicy 的 Excluded + NativeLocal 不受无关 visible=false 影响", () => {
  const { policy } = cursorPolicyHarness();
  policy.setPeerCapabilities({
    feature_bits: FEAT_CURSOR_PRESENTATION,
    capture_backend: "GDI",
  }, { displayId: 1 });
  assert.equal(policy.handleCursorMessage({
    CursorPresentationChanged: {
      display_id: 1,
      binding_generation: 1,
      epoch: 1,
      capture_mode: "Excluded",
      embedded: false,
      effective_mode: "NativeLocal",
      effective_from_frame_seq: 0,
    },
  }, 1), "auto");
  assert.equal(policy.handleCursorMessage({
    CursorState: modernCursorState(1, 1, false, testCursorBitmap()),
  }, 1), "auto");

  // GameRelativeLocked 的 Hidden 仍然明确隐藏指针。
  assert.equal(policy.handleCursorMessage({
    CursorPresentationChanged: {
      display_id: 1,
      binding_generation: 1,
      epoch: 2,
      capture_mode: "Excluded",
      embedded: false,
      effective_mode: "Hidden",
      effective_from_frame_seq: 0,
    },
  }, 1), "none");

  const { policy: legacy } = cursorPolicyHarness();
  legacy.setPeerCapabilities({ feature_bits: 0, capture_backend: "GDI" }, { displayId: 1 });
  assert.equal(legacy.handleCursorMessage({
    CursorShape: {
      shape_id: 7, visible: false, width: 0, height: 0,
      hotspot_x: 0, hotspot_y: 0, rgba_pixels: [],
    },
  }, 1), "auto");
});

test("DisplayVideoDecoder 将线缆 frameSeq 原样交给解码输出回调", async () => {
  const { DisplayVideoDecoder } = await import("../web/media.js");
  const previousVideoDecoder = globalThis.VideoDecoder;
  const previousEncodedVideoChunk = globalThis.EncodedVideoChunk;
  let output;
  globalThis.EncodedVideoChunk = class {
    constructor(init) { Object.assign(this, init); }
  };
  globalThis.VideoDecoder = class {
    constructor({ output: callback }) {
      output = callback;
      this.state = "unconfigured";
      this.decodeQueueSize = 0;
    }
    configure() { this.state = "configured"; }
    decode(chunk) { this.chunk = chunk; }
    close() { this.state = "closed"; }
  };
  try {
    let receivedSeq;
    const decoder = new DisplayVideoDecoder(1, {
      onFrame: (_displayId, _frame, _stats, frameSeq) => { receivedSeq = frameSeq; },
    });
    const sps = new Uint8Array([0x67, 0x64, 0x00, 0x2a, 0xac, 0xd9]);
    const pps = new Uint8Array([0x68, 0xee, 0x3c, 0x80]);
    const idr = new Uint8Array([0x65, 0x88, 0x84, 0x21, 0xaa]);
    const payload = new Uint8Array([
      0x00, 0x00, 0x00, 0x01, ...sps,
      0x00, 0x00, 0x00, 0x01, ...pps,
      0x00, 0x00, 0x00, 0x01, ...idr,
    ]);
    decoder.decodePacket({
      frameSeq: MAX_U64_STRING,
      codec: 1,
      flags: 1,
      timestampUs: 100,
      payload,
    });
    assert.equal(decoder.decoder.state, "configured");
    output({
      timestamp: 100,
      displayWidth: 16,
      codedWidth: 16,
      displayHeight: 16,
      codedHeight: 16,
      close() {},
    });
    assert.equal(receivedSeq, MAX_U64_STRING);
    assert.equal(decoder.pendingFrameSeqs.size, 0);
    decoder.close();
  } finally {
    if (previousVideoDecoder === undefined) delete globalThis.VideoDecoder;
    else globalThis.VideoDecoder = previousVideoDecoder;
    if (previousEncodedVideoChunk === undefined) delete globalThis.EncodedVideoChunk;
    else globalThis.EncodedVideoChunk = previousEncodedVideoChunk;
  }
});

test("RemoteCursorRenderer 将 RGBA 位图和热点转为 CSS URL 并在 reset 时清空缓存", () => {
  const previousDocument = globalThis.document;
  const previousImageData = globalThis.ImageData;
  const context = { putImageData() {}, clearRect() {}, drawImage() {} };
  globalThis.ImageData = class {
    constructor(data, width, height) {
      this.data = data;
      this.width = width;
      this.height = height;
    }
  };
  globalThis.document = {
    createElement: () => ({
      width: 0,
      height: 0,
      getContext: () => context,
      toDataURL: () => "data:image/png;base64,QQ==",
    }),
  };
  try {
    const renderer = new RemoteCursorRenderer();
    const shape = { shape_id: 5, visible: true, ...testCursorBitmap() };
    const css = 'url("data:image/png;base64,QQ==") 1 0, auto';
    assert.equal(renderer.toCssCursor(shape), css);
    assert.equal(renderer.toCssCursor(shape), css);
    assert.equal(renderer.cache.size, 1);
    assert.equal(renderer.toCssCursor({ visible: false }), "none");
    assert.equal(renderer.toCssCursor({ visible: true, width: 0, height: 0, rgba_pixels: [] }), "auto");
    const canvas = { style: { cursor: css } };
    renderer.reset(canvas);
    assert.equal(renderer.cache.size, 0);
    assert.equal(renderer.srcCanvas, null);
    assert.equal(canvas.style.cursor, "");
    assert.equal(normalizeCursorCss("default"), "auto");
    assert.equal(normalizeCursorCss("pointer"), "auto");
  } finally {
    if (previousDocument === undefined) delete globalThis.document;
    else globalThis.document = previousDocument;
    if (previousImageData === undefined) delete globalThis.ImageData;
    else globalThis.ImageData = previousImageData;
  }
});

test("SessionPopoutManager 将 none/自定义光标一致传播到独立弹窗和 PiP", async () => {
  const { SessionPopoutManager } = await import("../web/popout.js");
  const prevWin = globalThis.window;
  globalThis.window = {
    location: { origin: "https://desk.example" },
    addEventListener() {},
    removeEventListener() {},
  };
  try {
    const mainCanvas = { style: { cursor: "none" }, getContext: () => ({ drawImage() {} }) };
    const mgr = new SessionPopoutManager({
      mainCanvas,
      getHostName: () => "Studio",
      getActiveDisplayId: () => 0,
      getRemoteOs: () => "macos",
      getTransport: () => null,
    });
    assert.equal(mgr.lastCursorCss, "none");
    const messages = [];
    mgr.popupWin = {
      closed: false,
      postMessage: (msg, origin) => messages.push({ msg, origin }),
    };
    mgr.pipCanvas = { style: { cursor: "auto" } };
    mgr.syncCursorToPopup("none");
    assert.equal(mgr.pipCanvas.style.cursor, "none");
    assert.equal(messages[0].msg.cursor, "none");
    assert.equal(messages[0].origin, "https://desk.example");

    const custom = 'url("data:image/png;base64,QQ==") 1 0, auto';
    mgr.syncCursorToPopup(custom);
    assert.equal(mgr.pipCanvas.style.cursor, custom);
    assert.equal(messages[1].msg.cursor, custom);
    mgr.popupWin = null;
    mgr.pipCanvas = null;
    mgr.destroy();
    assert.equal(mgr.lastCursorCss, "auto");
  } finally {
    globalThis.window = prevWin;
  }
});

/** 可控 rAF：只有显式 run() 才执行绘制回调，恢复时不留下全局副作用。 */
function installPresentationRaf() {
  const previousRaf = globalThis.requestAnimationFrame;
  const previousCancel = globalThis.cancelAnimationFrame;
  let nextId = 0;
  const callbacks = new Map();
  const request = (callback) => {
    const id = ++nextId;
    callbacks.set(id, callback);
    return id;
  };
  const cancel = (id) => callbacks.delete(id);
  globalThis.requestAnimationFrame = request;
  globalThis.cancelAnimationFrame = cancel;
  return {
    request,
    cancel,
    run() {
      const pending = Array.from(callbacks.values());
      callbacks.clear();
      for (const callback of pending) callback();
    },
    restore() {
      if (previousRaf === undefined) delete globalThis.requestAnimationFrame;
      else globalThis.requestAnimationFrame = previousRaf;
      if (previousCancel === undefined) delete globalThis.cancelAnimationFrame;
      else globalThis.cancelAnimationFrame = previousCancel;
    },
  };
}

/** 构造带尺寸和.close()记录的最小 VideoFrame 替身。 */
function presentationFrame() {
  return {
    displayWidth: 16,
    codedWidth: 16,
    displayHeight: 16,
    codedHeight: 16,
    closed: false,
    close() { this.closed = true; },
  };
}

/** 配置 embedded(epoch 1) → excluded(epoch 2，指定帧边界) 的真实政策状态。 */
function configurePresentationBoundary(policy, boundary = 10) {
  policy.setPeerCapabilities({
    feature_bits: FEAT_CURSOR_PRESENTATION,
    capture_backend: "SCK",
  }, { displayId: 1 });
  const message = (epoch, captureMode, effectiveMode, frameSeq) => ({
    CursorPresentationChanged: {
      display_id: 1,
      binding_generation: 1,
      epoch,
      capture_mode: captureMode,
      embedded: captureMode === "Embedded",
      effective_mode: effectiveMode,
      effective_from_frame_seq: frameSeq,
    },
  });
  policy.handleCursorMessage(message(1, "Embedded", "EmbeddedVideo", 0), 1);
  policy.handleCursorMessage(message(2, "Excluded", "NativeLocal", boundary), 1);
}

test("主画布仅在 rAF drawImage 成功后确认，替换和失败帧不推进所有权", async () => {
  const { SessionPopoutManager } = await import("../web/popout.js");
  const raf = installPresentationRaf();
  const previousWindow = globalThis.window;
  globalThis.window = {
    location: { origin: "https://desk.example" },
    addEventListener() {},
    removeEventListener() {},
  };
  let mgr;
  try {
    const { policy } = cursorPolicyHarness();
    configurePresentationBoundary(policy, 10);
    const acknowledgements = [];
    const draws = [];
    const mainCtx = { drawImage: (frame) => draws.push(frame) };
    const mainCanvas = {
      width: 0,
      height: 0,
      style: { cursor: "none" },
      getContext: () => mainCtx,
    };
    mgr = new SessionPopoutManager({
      mainCanvas,
      getHostName: () => "Studio",
      getActiveDisplayId: () => 1,
      getRemoteOs: () => "macos",
      getTransport: () => null,
      onFramePresented: (displayId, frameSeq) => {
        acknowledgements.push({ displayId, frameSeq });
        applyCursorToCanvas(mainCanvas, policy.onFramePresented(frameSeq));
      },
    });

    const first = presentationFrame();
    const second = presentationFrame();
    mgr.presentVideoFrame(1, first, "10");
    assert.equal(policy.effectiveCss(), "none");
    assert.equal(acknowledgements.length, 0);
    mgr.presentVideoFrame(1, second, "11");
    assert.equal(first.closed, true);
    assert.equal(acknowledgements.length, 0);
    assert.equal(policy.effectiveCss(), "none");

    raf.run();
    assert.deepEqual(draws, [second]);
    assert.equal(acknowledgements.length, 1);
    assert.equal(acknowledgements[0].frameSeq, "11");
    assert.equal(policy.effectiveCss(), "auto");
    assert.equal(mainCanvas.style.cursor, "auto");
    assert.equal(second.closed, true);

    // 第 12 帧的呈现迁移已排队，但 drawImage 失败时不得确认。
    policy.handleCursorMessage({
      CursorPresentationChanged: {
        display_id: 1,
        binding_generation: 1,
        epoch: 3,
        capture_mode: "Embedded",
        embedded: true,
        effective_mode: "EmbeddedVideo",
        effective_from_frame_seq: 12,
      },
    }, 1);
    const failed = presentationFrame();
    mainCtx.drawImage = () => { throw new Error("draw failed"); };
    mgr.presentVideoFrame(1, failed, "12");
    assert.throws(() => raf.run(), /draw failed/);
    assert.equal(failed.closed, true);
    assert.equal(acknowledgements.length, 1);
    assert.equal(policy.effectiveCss(), "auto");
  } finally {
    mgr?.destroy();
    raf.restore();
    if (previousWindow === undefined) delete globalThis.window;
    else globalThis.window = previousWindow;
  }
});

test("PiP 只在实际绘制后确认，次级主画布快照不重复推进所有权", async () => {
  const { SessionPopoutManager } = await import("../web/popout.js");
  const raf = installPresentationRaf();
  const previousWindow = globalThis.window;
  globalThis.window = {
    location: { origin: "https://desk.example" },
    addEventListener() {},
    removeEventListener() {},
  };
  let mgr;
  try {
    const { policy } = cursorPolicyHarness();
    configurePresentationBoundary(policy, 10);
    const acknowledgements = [];
    const mainDraws = [];
    const mainCtx = { drawImage: (frame) => mainDraws.push(frame) };
    const mainCanvas = { width: 0, height: 0, style: {}, getContext: () => mainCtx };
    const pipCanvas = { width: 0, height: 0, style: { cursor: "none" } };
    const pipCtx = { drawImage: () => { throw new Error("pip draw failed"); } };
    mgr = new SessionPopoutManager({
      mainCanvas,
      getHostName: () => "Studio",
      getActiveDisplayId: () => 1,
      getRemoteOs: () => "macos",
      getTransport: () => null,
      onFramePresented: (displayId, frameSeq) => {
        acknowledgements.push({ displayId, frameSeq });
        applyCursorToCanvas(pipCanvas, policy.onFramePresented(frameSeq));
      },
    });
    mgr.pipWin = { closed: false };
    mgr.pipCanvas = pipCanvas;
    mgr.pipCtx = pipCtx;

    const failed = presentationFrame();
    mgr.presentVideoFrame(1, failed, "10");
    assert.equal(acknowledgements.length, 0);
    assert.equal(policy.effectiveCss(), "none");
    raf.run();
    assert.equal(mainDraws.length, 1);
    assert.equal(acknowledgements.length, 0);
    assert.equal(policy.effectiveCss(), "none");

    const drawn = presentationFrame();
    pipCtx.drawImage = () => {};
    mgr.presentVideoFrame(1, drawn, "11");
    assert.equal(acknowledgements.length, 1);
    assert.equal(acknowledgements[0].frameSeq, "11");
    assert.equal(policy.effectiveCss(), "auto");
    assert.equal(pipCanvas.style.cursor, "auto");
    raf.run();
    assert.equal(mainDraws.length, 2);
    assert.equal(acknowledgements.length, 1);
    assert.equal(drawn.closed, true);
  } finally {
    mgr?.destroy();
    raf.restore();
    if (previousWindow === undefined) delete globalThis.window;
    else globalThis.window = previousWindow;
  }
});

test("系统弹窗的确认来自弹窗绘制回执，主画布次级快照不抢先确认", async () => {
  const { SessionPopoutManager } = await import("../web/popout.js");
  const raf = installPresentationRaf();
  const previousWindow = globalThis.window;
  globalThis.window = {
    location: { origin: "https://desk.example" },
    addEventListener() {},
    removeEventListener() {},
  };
  let mgr;
  try {
    const { policy } = cursorPolicyHarness();
    configurePresentationBoundary(policy, 10);
    const acknowledgements = [];
    const messages = [];
    const mainDraws = [];
    const mainCtx = { drawImage: (frame) => mainDraws.push(frame) };
    const mainCanvas = { width: 0, height: 0, style: {}, getContext: () => mainCtx };
    mgr = new SessionPopoutManager({
      mainCanvas,
      getHostName: () => "Studio",
      getActiveDisplayId: () => 1,
      getRemoteOs: () => "macos",
      getTransport: () => null,
      onFramePresented: (displayId, frameSeq) => {
        acknowledgements.push({ displayId, frameSeq });
        mgr.syncCursorToPopup(policy.onFramePresented(frameSeq));
      },
    });
    let submitted = null;
    mgr.popupWin = {
      closed: false,
      __nndeskSubmitFrame: (displayId, frame, frameSeq) => {
        submitted = { displayId, frame, frameSeq };
        return true;
      },
      postMessage: (msg, origin) => messages.push({ msg, origin }),
      close() { this.closed = true; },
    };
    const original = presentationFrame();
    const cloned = presentationFrame();
    original.clone = () => cloned;
    mgr.presentVideoFrame(1, original, "10");
    assert.equal(submitted.frame, cloned);
    assert.equal(submitted.frameSeq, "10");
    assert.equal(acknowledgements.length, 0);
    raf.run();
    assert.equal(mainDraws.length, 1);
    assert.equal(acknowledgements.length, 0);
    assert.equal(policy.effectiveCss(), "none");

    // 模拟弹窗自身 drawImage 成功后的回执；此前主画布快照不能确认。
    cloned.close();
    mgr.handlePopupMessage({
      origin: "https://desk.example",
      data: { type: "nndesk_frame_presented", displayId: 1, frameSeq: "10" },
    });
    assert.equal(acknowledgements.length, 1);
    assert.equal(acknowledgements[0].frameSeq, "10");
    assert.equal(policy.effectiveCss(), "auto");
    assert.equal(messages.at(-1).msg.type, "nndesk_cursor");
    assert.equal(messages.at(-1).msg.cursor, "auto");
  } finally {
    mgr?.destroy();
    raf.restore();
    if (previousWindow === undefined) delete globalThis.window;
    else globalThis.window = previousWindow;
  }
});

test("popup.js 替换未绘帧不确认，且只有真实 drawImage 成功才回传 frameSeq", async () => {
  const raf = installPresentationRaf();
  const names = ["window", "document", "localStorage", "setInterval", "clearInterval"];
  const previous = new Map(names.map((name) => [name, globalThis[name]]));
  const previousNavigator = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  const drawCalls = [];
  const ctx = { drawImage: (frame) => drawCalls.push(frame) };
  const elements = new Map();
  const element = (id) => ({
    id,
    width: 0,
    height: 0,
    style: {},
    dataset: {},
    hidden: false,
    textContent: "",
    value: "",
    addEventListener() {},
    removeEventListener() {},
    focus() {},
    blur() {},
    setSelectionRange() {},
    getContext: () => ctx,
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 16, height: 16 }),
  });
  for (const id of ["pop-canvas", "pop-ime", "pop-drop", "pop-link", "pop-host", "btn-pop-refresh", "btn-pop-dock"]) {
    elements.set(id, element(id));
  }
  const openerMessages = [];
  const fakeWindow = {
    location: { search: "?display=1", origin: "https://desk.example" },
    opener: {
      closed: false,
      postMessage: (msg, origin) => openerMessages.push({ msg, origin }),
    },
    addEventListener() {},
    removeEventListener() {},
    requestAnimationFrame: raf.request,
    cancelAnimationFrame: raf.cancel,
  };
  const fakeDocument = {
    documentElement: { dataset: {} },
    visibilityState: "visible",
    hidden: false,
    activeElement: null,
    getElementById: (id) => elements.get(id),
    addEventListener() {},
  };
  try {
    globalThis.window = fakeWindow;
    globalThis.document = fakeDocument;
    Object.defineProperty(globalThis, "navigator", {
      value: { userAgent: "Wave3 Test" },
      configurable: true,
      writable: true,
    });
    globalThis.localStorage = { getItem: () => null, setItem() {}, removeItem() {} };
    globalThis.setInterval = () => 1;
    globalThis.clearInterval = () => {};
    await import("../web/popup.js?wave3-presentation-test");
    const notifications = () => openerMessages.filter(({ msg }) => msg.type === "nndesk_frame_presented");
    const first = presentationFrame();
    const second = presentationFrame();
    assert.equal(fakeWindow.__nndeskSubmitFrame(1, first, "10"), true);
    assert.equal(notifications().length, 0);
    assert.equal(fakeWindow.__nndeskSubmitFrame(1, second, "11"), true);
    assert.equal(first.closed, true);
    assert.equal(notifications().length, 0);

    raf.run();
    assert.deepEqual(drawCalls, [second]);
    assert.equal(second.closed, true);
    assert.equal(notifications().length, 1);
    assert.equal(notifications()[0].msg.displayId, 1);
    assert.equal(notifications()[0].msg.frameSeq, "11");

    const failed = presentationFrame();
    ctx.drawImage = () => { throw new Error("popup draw failed"); };
    fakeWindow.__nndeskSubmitFrame(1, failed, "12");
    assert.throws(() => raf.run(), /popup draw failed/);
    assert.equal(failed.closed, true);
    assert.equal(notifications().length, 1);
  } finally {
    raf.restore();
    for (const [name, value] of previous) {
      if (value === undefined) delete globalThis[name];
      else globalThis[name] = value;
    }
    if (previousNavigator) Object.defineProperty(globalThis, "navigator", previousNavigator);
    else delete globalThis.navigator;
  }
});

/** 生成确定性字节样本，避免随机性并让续传前缀与分块字节比对可精确复现。 */
function makeUploadBytes(length) {
  const bytes = new Uint8Array(length);
  for (let i = 0; i < length; i++) bytes[i] = (i * 29 + 7) & 0xff;
  return bytes;
}

/** 拼接多个 Uint8Array 片段，用于核验发送分块与喂给哈希器的完整字节序。 */
function concatUint8Arrays(parts) {
  const total = parts.reduce((sum, part) => sum + part.byteLength, 0);
  const out = new Uint8Array(total);
  let pos = 0;
  for (const part of parts) {
    out.set(part, pos);
    pos += part.byteLength;
  }
  return out;
}

/** 构造挂接真实 Blob 的模拟上传文件，使测试覆盖浏览器 `slice().stream()` 读取链路。 */
function makeUploadBlob(bytes, name = "demo.bin") {
  const blob = new Blob([bytes]);
  Object.defineProperty(blob, "name", { value: name, configurable: true });
  return blob;
}

/** 构造可中止的 AbortError，模拟 `webrtc_bulk.js` 在取消信号触发时打断发送。 */
function makeAbortError() {
  const err = new Error("Aborted");
  err.name = "AbortError";
  return err;
}

/**
 * 构造隔离的 `StreamingFileManager.uploadFile()` 离线测试夹具。
 * 说明：`MockBlake3Hasher` 以 SHA-256 hex 占位并记录全部输入分块字节，只验证 JS 层喂入顺序与释放；
 * 真实 BLAKE3 摘要已由 Rust 侧 `streaming_64kib_file_transfer_and_bulk_mux` 覆盖。
 */
function createUploadHarness({ onAccept, onAck, onChunk, canMutate = () => true } = {}) {
  const state = {
    snapshots: [],
    sentOffers: [],
    sentChunks: [],
    sentCompletes: [],
    sentCancels: [],
    hashers: [],
    streamFinishCalls: 0,
    capturedTransferId: null,
  };
  let recvStep = 0;

  class MockBlake3Hasher {
    constructor() {
      this.chunks = [];
      this.hash = createHash("sha256");
      this.freed = false;
      state.hashers.push(this);
    }
    update(chunk) {
      const copy = Uint8Array.from(chunk);
      this.chunks.push(copy);
      this.hash.update(copy);
    }
    finalize_hex() {
      return this.hash.copy().digest("hex");
    }
    free() {
      this.freed = true;
    }
  }

  const wasm = {
    WasmBlake3Hasher: MockBlake3Hasher,
    wasm_encode_file_offer(transferId, fileName, remotePath, totalBytes, chunkSize, blake3Hex) {
      state.capturedTransferId = transferId;
      return { kind: "offer", transferId, fileName, remotePath, totalBytes, chunkSize, blake3Hex };
    },
    wasm_encode_file_chunk(transferId, offset, data) {
      return { kind: "chunk", transferId, offset, data: Uint8Array.from(data) };
    },
    wasm_encode_file_complete(transferId, blake3Hex) {
      return { kind: "complete", transferId, blake3Hex };
    },
    wasm_encode_file_ctrl(action, transferId, offsetOrZero, textArg) {
      return { kind: "ctrl", action, transferId, offsetOrZero, textArg };
    },
  };

  let manager = null;
  const stream = {
    async sendFrameBytes(frame, signal) {
      if (signal?.aborted) throw makeAbortError();
      if (frame.kind === "offer") {
        state.sentOffers.push(frame);
        return;
      }
      if (frame.kind === "chunk") {
        state.sentChunks.push(frame);
        if (onChunk) {
          await onChunk({ frame, signal, index: state.sentChunks.length - 1, manager, state });
          if (signal?.aborted) throw makeAbortError();
        }
        return;
      }
      if (frame.kind === "complete") {
        state.sentCompletes.push(frame);
        return;
      }
      if (frame.kind === "ctrl" && frame.action === "cancel") {
        state.sentCancels.push(frame);
      }
    },
    async recvFrameObj(signal) {
      if (signal?.aborted) throw makeAbortError();
      const step = recvStep++;
      if (step === 0) {
        return onAccept
          ? onAccept(state.capturedTransferId, signal)
          : {
              plane: "file_transfer",
              type: "accept",
              transfer_id: state.capturedTransferId,
              resume_offset: 0,
            };
      }
      if (step === 1) {
        const totalBytes = state.sentOffers[0]?.totalBytes ?? 0;
        const finalHex = state.sentCompletes[0]?.blake3Hex ?? "";
        return onAck
          ? onAck(state.capturedTransferId, totalBytes, finalHex, signal)
          : {
              plane: "file_transfer",
              type: "ack",
              transfer_id: state.capturedTransferId,
              next_offset: totalBytes,
            };
      }
      throw new Error(`unexpected recv step: ${step}`);
    },
    async finish() {
      state.streamFinishCalls += 1;
    },
  };

  const transport = {
    wasm,
    async openBulkStream() {
      return stream;
    },
  };

  manager = new StreamingFileManager(
    () => transport,
    (tasks) => {
      for (const task of tasks) {
        state.snapshots.push({
          id: task.id,
          state: task.state,
          remotePath: task.remotePath,
          transferredBytes: task.transferredBytes,
          detail: task.detail,
        });
      }
    },
    canMutate
  );

  return { manager, state };
}

test("uploadFile 普通 accept 保留原路径并校验完成后释放资源", async () => {
  const payload = makeUploadBytes(STREAM_CHUNK_BYTES + 321);
  const { manager, state } = createUploadHarness();

  const task = await manager.uploadFile(makeUploadBlob(payload, "plain.bin"), "/incoming");
  const expectedHex = state.hashers[0].finalize_hex();

  assert.equal(task.state, "completed");
  assert.equal(task.remotePath, "/incoming");
  assert.equal(task.transferredBytes, payload.byteLength);
  assert.ok(task.detail.includes(expectedHex.slice(0, 10)));
  assert.deepEqual(concatUint8Arrays(state.sentChunks.map((c) => c.data)), payload);
  assert.equal(state.sentCompletes.length, 1);
  assert.equal(state.sentCompletes[0].transferId, state.capturedTransferId);
  assert.equal(state.sentCompletes[0].blake3Hex, expectedHex);
  assert.equal(state.hashers[0].freed, true);
  assert.equal(state.streamFinishCalls, 1);
});

test("uploadFile 在 accept 携带 resolved_path 时于首次 in_progress 通知前更新 remotePath", async () => {
  const payload = makeUploadBytes(STREAM_CHUNK_BYTES + 12);
  const resolvedPath = "C:\\Users\\demo\\Desktop\\drop.bin";
  const { manager, state } = createUploadHarness({
    onAccept: (transferId) => ({
      plane: "file_transfer",
      type: "accept",
      transfer_id: transferId,
      resume_offset: 0,
      resolved_path: resolvedPath,
    }),
  });

  const task = await manager.uploadFile(makeUploadBlob(payload, "drop.bin"), "/@drop/0/100/200");
  const firstInProgress = state.snapshots.find((snap) => snap.state === "in_progress");

  assert.ok(firstInProgress);
  assert.equal(firstInProgress.remotePath, resolvedPath);
  assert.equal(task.remotePath, resolvedPath);
  assert.equal(task.state, "completed");
  assert.equal(state.hashers[0].freed, true);
  assert.equal(state.streamFinishCalls, 1);
});

test("uploadFile 在 accept 省略 resolved_path 时保留原路径并继续合法断点续传", async () => {
  const payload = makeUploadBytes(STREAM_CHUNK_BYTES * 2 + 19);
  const resumeOffset = STREAM_CHUNK_BYTES;
  const { manager, state } = createUploadHarness({
    onAccept: (transferId) => ({
      plane: "file_transfer",
      type: "accept",
      transfer_id: transferId,
      resume_offset: resumeOffset,
    }),
  });

  const task = await manager.uploadFile(makeUploadBlob(payload, "fallback.bin"), "/@drop/0/1/2");
  const firstInProgress = state.snapshots.find((snap) => snap.state === "in_progress");

  assert.equal(firstInProgress?.remotePath, "/@drop/0/1/2");
  assert.equal(task.remotePath, "/@drop/0/1/2");
  assert.equal(state.sentChunks[0]?.offset, resumeOffset);
  assert.deepEqual(
    concatUint8Arrays(state.sentChunks.map((c) => c.data)),
    payload.subarray(resumeOffset)
  );
  assert.deepEqual(concatUint8Arrays(state.hashers[0].chunks), payload);
  assert.equal(task.state, "completed");
});

test("uploadFile 携带 resolved_path 与非零 resume_offset 时哈希覆盖本地前缀与后续分块", async () => {
  const payload = makeUploadBytes(STREAM_CHUNK_BYTES * 2 + 513);
  const resumeOffset = STREAM_CHUNK_BYTES + 123;
  const resolvedPath = "/Users/测试/桌面/resumed.bin";
  const { manager, state } = createUploadHarness({
    onAccept: (transferId) => ({
      plane: "file_transfer",
      type: "accept",
      transfer_id: transferId,
      resume_offset: resumeOffset,
      resolved_path: resolvedPath,
    }),
  });

  const task = await manager.uploadFile(makeUploadBlob(payload, "resumed.bin"), "/incoming");
  const firstInProgress = state.snapshots.find((snap) => snap.state === "in_progress");

  assert.equal(firstInProgress?.remotePath, resolvedPath);
  assert.equal(task.remotePath, resolvedPath);
  assert.equal(task.transferredBytes, payload.byteLength);
  assert.equal(state.sentChunks[0]?.offset, resumeOffset);
  assert.deepEqual(
    concatUint8Arrays(state.sentChunks.map((c) => c.data)),
    payload.subarray(resumeOffset)
  );
  assert.deepEqual(concatUint8Arrays(state.hashers[0].chunks), payload);
  assert.equal(state.sentCompletes[0]?.blake3Hex, state.hashers[0].finalize_hex());
  assert.equal(task.state, "completed");
});

test("uploadFile 将超出文件大小的 resume_offset 钳制至 file.size 且零分块完成", async () => {
  const payload = makeUploadBytes(STREAM_CHUNK_BYTES + 77);
  const { manager, state } = createUploadHarness({
    onAccept: (transferId) => ({
      plane: "file_transfer",
      type: "accept",
      transfer_id: transferId,
      resume_offset: payload.byteLength + 4096,
    }),
  });

  const task = await manager.uploadFile(makeUploadBlob(payload, "clamped.bin"), "/incoming");

  assert.equal(state.sentChunks.length, 0);
  assert.equal(task.transferredBytes, payload.byteLength);
  assert.deepEqual(concatUint8Arrays(state.hashers[0].chunks), payload);
  assert.equal(state.sentCompletes.length, 1);
  assert.equal(task.state, "completed");
});

test("uploadFile 握手先验 plane 再验 transfer_id，不匹配或缺失时零分块失败", async () => {
  const payload = makeUploadBytes(128);
  const cases = [
    {
      name: "plane 错误优先于 transfer_id 校验",
      makeAccept: () => ({ plane: "file_browser", type: "accept", transfer_id: "wrong" }),
      pattern: /未响应文件传输握手/,
    },
    {
      name: "transfer_id 不匹配",
      makeAccept: () => ({
        plane: "file_transfer",
        type: "accept",
        transfer_id: "00000000-0000-4000-8000-000000000000",
        resume_offset: 0,
      }),
      pattern: /transfer_id/,
    },
    {
      name: "transfer_id 缺失",
      makeAccept: () => ({ plane: "file_transfer", type: "accept", resume_offset: 0 }),
      pattern: /transfer_id/,
    },
    {
      name: "transfer_id 为 null",
      makeAccept: () => ({
        plane: "file_transfer",
        type: "accept",
        transfer_id: null,
        resume_offset: 0,
      }),
      pattern: /transfer_id/,
    },
  ];

  for (const tc of cases) {
    const { manager, state } = createUploadHarness({ onAccept: tc.makeAccept });
    await assert.rejects(
      () => manager.uploadFile(makeUploadBlob(payload, "bad-handshake.bin"), "/incoming"),
      tc.pattern,
      tc.name
    );
    assert.equal(state.sentChunks.length, 0, tc.name);
    assert.equal(state.sentCompletes.length, 0, tc.name);
    assert.equal(state.snapshots.at(-1)?.state, "failed", tc.name);
    assert.equal(state.hashers[0].freed, true, tc.name);
    assert.equal(state.streamFinishCalls, 1, tc.name);
  }
});

test("uploadFile 收到匹配 transfer_id 的 reject 时失败并保留原因", async () => {
  const payload = makeUploadBytes(128);
  const { manager, state } = createUploadHarness({
    onAccept: (transferId) => ({
      plane: "file_transfer",
      type: "reject",
      transfer_id: transferId,
      reason: "磁盘空间不足",
    }),
  });

  await assert.rejects(
    () => manager.uploadFile(makeUploadBlob(payload, "rejected.bin"), "/incoming"),
    /磁盘空间不足/
  );
  assert.equal(state.sentChunks.length, 0);
  assert.equal(state.snapshots.at(-1)?.state, "failed");
  assert.equal(state.snapshots.at(-1)?.detail, "磁盘空间不足");
  assert.equal(state.hashers[0].freed, true);
  assert.equal(state.streamFinishCalls, 1);
});

test("uploadFile 对非法最终 ack（plane / transfer_id / next_offset）均禁止标记 completed", async () => {
  const payload = makeUploadBytes(256);
  const cases = [
    {
      name: "plane 错误",
      makeAck: (transferId, total) => ({
        plane: "file_browser",
        type: "ack",
        transfer_id: transferId,
        next_offset: total,
      }),
      pattern: /确认/,
    },
    {
      name: "transfer_id 不匹配",
      makeAck: (_transferId, total) => ({
        plane: "file_transfer",
        type: "ack",
        transfer_id: "00000000-0000-4000-8000-000000000000",
        next_offset: total,
      }),
      pattern: /transfer_id/,
    },
    {
      name: "不匹配任务的 reject 优先报 transfer_id 不匹配而非诱饵 reason",
      makeAck: () => ({
        plane: "file_transfer",
        type: "reject",
        transfer_id: "00000000-0000-4000-8000-000000000000",
        reason: "其他任务的诱饵错误",
      }),
      pattern: /transfer_id 不匹配/,
    },
    {
      name: "next_offset 小于 totalBytes",
      makeAck: (transferId, total) => ({
        plane: "file_transfer",
        type: "ack",
        transfer_id: transferId,
        next_offset: total - 1,
      }),
      pattern: /偏移/,
    },
    {
      name: "next_offset 大于 totalBytes",
      makeAck: (transferId, total) => ({
        plane: "file_transfer",
        type: "ack",
        transfer_id: transferId,
        next_offset: total + 1,
      }),
      pattern: /偏移/,
    },
    {
      name: "next_offset 缺失",
      makeAck: (transferId) => ({
        plane: "file_transfer",
        type: "ack",
        transfer_id: transferId,
      }),
      pattern: /偏移/,
    },
    {
      name: "next_offset 为字符串",
      makeAck: (transferId, total) => ({
        plane: "file_transfer",
        type: "ack",
        transfer_id: transferId,
        next_offset: String(total),
      }),
      pattern: /偏移/,
    },
  ];

  for (const tc of cases) {
    const { manager, state } = createUploadHarness({ onAck: tc.makeAck });
    await assert.rejects(
      () => manager.uploadFile(makeUploadBlob(payload, "bad-ack.bin"), "/incoming"),
      tc.pattern,
      tc.name
    );
    assert.equal(
      state.snapshots.some((snap) => snap.state === "completed"),
      false,
      tc.name
    );
    assert.equal(state.snapshots.at(-1)?.state, "failed", tc.name);
    assert.equal(state.hashers[0].freed, true, tc.name);
    assert.equal(state.streamFinishCalls, 1, tc.name);
  }
});

test("uploadFile 支持零字节文件正常完成", async () => {
  const { manager, state } = createUploadHarness();
  const task = await manager.uploadFile(makeUploadBlob(new Uint8Array(0), "empty.bin"), "/incoming");

  assert.equal(task.state, "completed");
  assert.equal(task.totalBytes, 0);
  assert.equal(task.transferredBytes, 0);
  assert.equal(state.sentChunks.length, 0);
  assert.equal(state.sentCompletes.length, 1);
  assert.equal(state.sentCompletes[0].blake3Hex, state.hashers[0].finalize_hex());
  assert.equal(state.hashers[0].freed, true);
  assert.equal(state.streamFinishCalls, 1);
});

test("uploadFile 在上传途中取消后进入 cancelled、发送 cancel 并释放哈希器与流", async () => {
  const payload = makeUploadBytes(STREAM_CHUNK_BYTES * 3 + 11);
  const { manager, state } = createUploadHarness({
    onChunk: ({ index, manager: mgr, state: st }) => {
      if (index === 0) {
        mgr.cancelTask(st.capturedTransferId);
      }
    },
  });

  const task = await manager.uploadFile(makeUploadBlob(payload, "cancel.bin"), "/incoming");

  assert.equal(task.state, "cancelled");
  assert.equal(state.sentChunks.length, 1);
  assert.equal(state.sentCompletes.length, 0);
  assert.equal(state.sentCancels.length, 1);
  assert.equal(state.sentCancels[0].transferId, state.capturedTransferId);
  assert.equal(state.hashers[0].freed, true);
  assert.equal(state.streamFinishCalls, 1);
});

test("uploadFile 归一化非法 resume_offset 并忽略空白或非字符串 resolved_path", async () => {
  const payload = makeUploadBytes(256);
  for (const [label, resumeOffset, resolvedPath, expectedPath] of [
    ["NaN 与空串", Number.NaN, "", "/incoming"],
    ["非数字字符串与纯空白", "abc", "   \t\n", "/incoming"],
    ["负数与 null", -100, null, "/incoming"],
    ["Infinity 与非字符串", Number.POSITIVE_INFINITY, 12345, "/incoming"],
    ["小数偏移向下取整且保留含尖括号合法路径", 10.9, "/tmp/<demo>/报告.bin", "/tmp/<demo>/报告.bin"],
  ]) {
    const { manager, state } = createUploadHarness({
      onAccept: (transferId) => ({
        plane: "file_transfer",
        type: "accept",
        transfer_id: transferId,
        resume_offset: resumeOffset,
        resolved_path: resolvedPath,
      }),
    });
    const task = await manager.uploadFile(makeUploadBlob(payload, "edge.bin"), "/incoming");
    const expectedStart =
      Number.isFinite(Number(resumeOffset)) && Number(resumeOffset) > 0
        ? Math.floor(Number(resumeOffset))
        : 0;
    assert.equal(task.state, "completed", label);
    assert.equal(task.remotePath, expectedPath, label);
    assert.equal(task.transferredBytes, payload.byteLength, label);
    assert.equal(Number.isFinite(task.speedBps), true, label);
    assert.equal(state.sentChunks[0]?.offset, expectedStart, label);
    assert.deepEqual(
      concatUint8Arrays(state.sentChunks.map((c) => c.data)),
      payload.subarray(expectedStart),
      label
    );
    assert.deepEqual(concatUint8Arrays(state.hashers[0].chunks), payload, label);
  }
});

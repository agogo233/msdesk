// @author kongweiguang
// 浏览器纯 JS 核心模块离线单元测试（Node.js `node --test`）：
// 覆盖 Annex-B 切分、`avcC`/`hvcC` 构造、4 字节长度前缀打包与 `64 KiB` 流式大文件切片。

import assert from "node:assert/strict";
import test from "node:test";

import {
  buildAvcConfig,
  buildHevcConfig,
  packLengthPrefixedNalus,
  splitAnnexBNalus,
} from "../web/media_codec.js";
import { STREAM_CHUNK_BYTES, readFileIn64KiBChunks } from "../web/files.js";
import { computeDiagProbeStats, sanitizeRelayUrlsForPage } from "../web/api.js";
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
      "http://desk.example.com:3340",
      "http://192.168.1.50:3340",
      "http://127.0.0.1:3340",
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
  const localOut = sanitizeRelayUrlsForPage(["http://127.0.0.1:3340"], {
    pageOrigin: "http://localhost:8080",
    pageProtocol: "http:",
    serverUrl: "http://localhost:8080",
    customRelayUrl: "",
  });
  assert.ok(localOut.includes("http://127.0.0.1:3340"));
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
  const { resolveConnectTarget } = await import("../web/api.js");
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
  assert.equal(resolved.hostName, "Studio");
  assert.equal(resolved.safeRelayUrls[0], "https://desk.example/relay");

  assert.equal(normalizeDeviceOs("Darwin"), "macos");
  assert.equal(formatOsName("windows"), "Windows");
  assert.equal(await copyTextSafely("abc"), false);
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

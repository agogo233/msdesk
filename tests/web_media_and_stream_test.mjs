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
import { RemoteCursorRenderer } from "../web/cursor.js";
import { waitDataChannelDrain } from "../web/webrtc_bulk.js";
import { DC_KIND_AUDIO_DG, DC_KIND_VIDEO, WebRtcP2pUpgrade } from "../web/webrtc_p2p.js";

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

  // 验证 CursorShape 不可见/空尺寸分支
  const cursor = new RemoteCursorRenderer();
  assert.equal(cursor.toCssCursor({ visible: false }), "none");
  assert.equal(cursor.toCssCursor({ visible: true, width: 0, height: 0, rgba_pixels: [] }), "default");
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

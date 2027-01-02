// @author kongweiguang
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { sessionCodecOptions } from "../web/media.js";
import { syncControlCenterVisuals, updateSignalAndHud } from "../web/ui_session_panels.js";

test("仅握手前探测成功的普通会话可选 HEVC，迟到的探测只影响下一次", () => {
  const h264 = { hevcCapable: false, preferredCodec: "H264" };
  const initial = sessionCodecOptions(false, false);
  assert.deepEqual(sessionCodecOptions(true, false), { hevcCapable: true, preferredCodec: "Hevc" });
  assert.deepEqual(sessionCodecOptions(true, true), h264);
  assert.deepEqual(sessionCodecOptions(false, true), h264);
  assert.deepEqual(initial, h264);
});

test("首帧之前保持占位，已出画后静止才显示真实的零速率", (t) => {
  const elements = new Map();
  const previous = globalThis.document;
  globalThis.document = {
    getElementById(id) {
      if (!elements.has(id)) elements.set(id, {});
      return elements.get(id);
    },
  };
  t.after(() => {
    if (previous === undefined) delete globalThis.document;
    else globalThis.document = previous;
  });
  const state = {
    telemetry: { linkMode: "relay" },
    activeDisplayId: 1,
    decoders: new Map(),
    qualityProfile: { maxBitrateKbps: 14_000 },
  };
  const text = (id) => elements.get(id).textContent;
  updateSignalAndHud(state);
  assert.equal(text("hud-fps"), "--");
  assert.equal(text("cc-stream-info"), "等待画面");
  assert.match(text("net-detail-lines"), /接收 -- \/ 解码 -- \/ 绘制 --/);
  assert.match(text("net-detail-lines"), /视频 -- · 上限 14 Mbps/);

  state.decoders.set(1, {
    snapshotStats: () => ({
      width: 640, height: 360, receivedFps: 0, fps: 0, presentedFps: 0,
      codecName: "H.264", bitrateMbps: 0, decodeMs: 1,
    }),
  });
  updateSignalAndHud(state);
  assert.equal(text("hud-fps"), "0 fps");
  assert.equal(text("cc-stream-info"), "640×360 · H.264 · 0 fps");
  assert.match(text("net-detail-lines"), /接收 0 \/ 解码 0 \/ 绘制 0/);
  assert.match(text("net-detail-lines"), /视频 0\.0 Mbps/);
  state.activeDisplayId = 2;
  updateSignalAndHud(state);
  assert.equal(text("cc-stream-info"), "等待画面");
});

test("控制中心单独标明模式，临时调帧率不会关闭清晰文字", (t) => {
  const previous = globalThis.document;
  const elements = {
    "cc-mode-label": { classList: { toggle() {} } },
    "cc-fps-label": {},
  };
  globalThis.document = {
    getElementById: id => elements[id],
    querySelectorAll: () => [],
  };
  t.after(() => {
    if (previous === undefined) delete globalThis.document;
    else globalThis.document = previous;
  });
  const state = {
    qualityProfile: { maxBitrateKbps: 14_000, targetFps: 60 },
    remoteOs: "macos", textMode: true, settings: {}, grantedFullControl: true,
  };
  syncControlCenterVisuals(state);
  assert.equal(elements["cc-mode-label"].textContent, "清晰文字");
  assert.equal(elements["cc-fps-label"].textContent, "60 fps");
  state.textMode = false;
  state.remoteOs = "windows";
  syncControlCenterVisuals(state);
  assert.equal(elements["cc-mode-label"].textContent, "普通模式");
});

test("没有新包时，帧率和码率按时间归零，收到、解码和成功绘制分别统计", async (t) => {
  const { DisplayVideoDecoder } = await import("../web/media.js");
  let now = 0;
  t.mock.method(performance, "now", () => now);
  const previous = { VideoDecoder: globalThis.VideoDecoder, EncodedVideoChunk: globalThis.EncodedVideoChunk };
  t.after(() => {
    for (const [name, value] of Object.entries(previous)) {
      if (value === undefined) delete globalThis[name];
      else globalThis[name] = value;
    }
  });
  const queue = [];
  globalThis.EncodedVideoChunk = class { constructor(init) { Object.assign(this, init); } };
  globalThis.VideoDecoder = class {
    constructor({ output }) { this.output = output; this.state = "unconfigured"; this.decodeQueueSize = 0; }
    configure() { this.state = "configured"; }
    decode({timestamp}) { queue.push(() => this.output({timestamp, displayWidth: 32, displayHeight: 18})); }
    close() { this.state = "closed"; }
  };
  const decoder = new DisplayVideoDecoder(7, {onFrame: () => {}});
  const payload = Uint8Array.of(0, 0, 1, 0x67, 0x64, 0, 0x2a, 0xac, 0xd9,
    0, 0, 1, 0x68, 0xee, 0x3c, 0x80, 0, 0, 1, 0x65, 0x88, 0x84, 0x21, 0xaa);
  for (let seq = 1; seq <= 4; seq++) {
    now = 250 * seq;
    decoder.decodePacket({frameSeq: seq, codec: 1, flags: 9, timestampUs: now * 1000, payload});
    if (seq < 4) queue.shift()();
    if (seq <= 2) decoder.markPresented();
  }
  const live = decoder.snapshotStats();
  assert.equal(live.fps, 3);
  assert.ok(live.bitrateMbps > 0);
  now = 2100;
  const stopped = decoder.snapshotStats();
  assert.equal(stopped.fps, 0, "无包时不能继续显示旧解码帧率");
  assert.equal(stopped.bitrateMbps, 0);
  assert.equal(stopped.lastPacketAgeMs, 1100);
  assert.equal(stopped.lastPresentedAgeMs, 1600);
  assert.deepEqual([live.receivedFps, live.presentedFps], [4, 2]);
  assert.deepEqual([stopped.receivedFps, stopped.presentedFps], [0, 0]);
  assert.equal(stopped.width, 32);
  queue.shift()();
  decoder.markPresented();
  const resumed = decoder.snapshotStats();
  assert.deepEqual([resumed.receivedFps, resumed.fps, resumed.presentedFps], [0, 1, 1]);
  decoder.close();
});

test("两个 GoP 交错到达时，旧 HEVC 尾帧与重复帧不能送入新 H.264 解码器", async (t) => {
  const { DisplayVideoDecoder } = await import("../web/media.js");
  const previous = globalThis.EncodedVideoChunk;
  t.after(() => {
    if (previous === undefined) delete globalThis.EncodedVideoChunk;
    else globalThis.EncodedVideoChunk = previous;
  });
  const submitted = [];
  globalThis.EncodedVideoChunk = class { constructor(init) { Object.assign(this, init); } };
  const decoder = new DisplayVideoDecoder(0, { onFrame: () => {} });
  decoder.ensureDecoder = () => ({
    state: "configured", decodeQueueSize: 0, configure() {},
    decode(chunk) { submitted.push(chunk.timestamp); },
  });
  const payload = Uint8Array.of(0, 0, 1, 0x67, 0x64, 0, 0x2a, 0xac, 0xd9,
    0, 0, 1, 0x68, 0xee, 0x3c, 0x80, 0, 0, 1, 0x65, 0x88, 0x84, 0x21, 0xaa);
  decoder.decodePacket({frameSeq:"9007199254740992", codec:1, flags:1, timestampUs:100, payload});
  decoder.decodePacket({frameSeq:"9007199254740991", codec:2, flags:0, timestampUs:99, payload:Uint8Array.of(0,0,1,2,1,2,3)});
  decoder.decodePacket({frameSeq:9007199254740992n, codec:1, flags:1, timestampUs:101, payload});
  decoder.decodePacket({frameSeq:"9007199254740993", codec:1, flags:0, timestampUs:102, payload:Uint8Array.of(0,0,1,0x41,1,2,3)});
  assert.deepEqual(submitted, [100, 102]);
  assert.equal(decoder.snapshotStats().receivedFps, 2, "迟到或重复帧不应增加接收帧率");
  assert.equal(decoder.snapshotStats().codecName, "H.264");
});

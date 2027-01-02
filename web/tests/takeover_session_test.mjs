// @author kongweiguang
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { NnDeskHybridTransport } from "../web/transport.js";
import {
  createTakeoverConfirmController,
  formatTakenOverMessage,
  isTakeoverAllowedConflict,
} from "../web/takeover_modal.js";

/** 创建可控的最小 DOM 元素桩，验证弹窗交互与严格 textContent 渲染（无 innerHTML）。 */
function fakeElement() {
  const listeners = new Map();
  let focused = false;
  let innerHtmlWrites = 0;
  const el = {
    hidden: true,
    textContent: "",
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(fn);
    },
    dispatch(type, event = {}) {
      for (const fn of listeners.get(type) || []) {
        fn({ target: el, preventDefault() {}, ...event });
      }
    },
    focus() {
      focused = true;
    },
    get focused() {
      return focused;
    },
    get innerHtmlWrites() {
      return innerHtmlWrites;
    },
  };
  Object.defineProperty(el, "innerHTML", {
    get: () => "",
    set: () => {
      innerHtmlWrites += 1;
      throw new Error("严禁使用 innerHTML 渲染接管弹窗内容");
    },
  });
  return el;
}

test("transport 透传 force_takeover 并在收到 SessionTakenOver 时先关闭传输且绝不触发 onDisconnected", async (t) => {
  const calls = [];
  const order = [];
  let sentConfig = null;
  let irohCallbacks = null;
  const wasm = {
    get_or_create_browser_identity: () => ({ endpoint_id: "local-web" }),
    NnDeskIrohSession: {
      async connect(cfgJson, control, video, datagram, status, signal) {
        sentConfig = JSON.parse(cfgJson);
        irohCallbacks = { control, video, datagram, status, signal };
        return {
          bootstrap_json: () => "{}",
          close: () => order.push("iroh.close"),
        };
      },
    },
  };
  const transport = new NnDeskHybridTransport({
    onTakenOver: (info) => {
      order.push("onTakenOver");
      calls.push(info);
    },
    onDisconnected: (reason) => {
      order.push(`onDisconnected:${reason}`);
    },
  }, wasm);
  t.after(() => transport.close());

  await transport.connect({
    endpointId: "remote-host",
    forceRelay: true,
    forceTakeover: true,
  });
  assert.equal(sentConfig.force_takeover, true);

  irohCallbacks.control({
    SessionTakenOver: { by_client_name: "Office Laptop", reason: "same_account_takeover" },
  });
  // 模拟底层 QUIC 紧随其后触发的断连通知，不得覆盖被接管状态。
  irohCallbacks.status("disconnected", "closed by peer");

  assert.deepEqual(order, ["iroh.close", "onTakenOver"]);
  assert.deepEqual(calls, [{ byClientName: "Office Laptop", reason: "same_account_takeover" }]);
  assert.equal(transport.closed, true);
});

test("旧调用方未提供 onTakenOver 时仍会关闭连接并通过 onDisconnected 给出清晰提示", async (t) => {
  const disconnected = [];
  let onControl = null;
  const wasm = {
    get_or_create_browser_identity: () => ({ endpoint_id: "local-web" }),
    NnDeskIrohSession: {
      async connect(_cfg, control) {
        onControl = control;
        return { bootstrap_json: () => "{}", close() {} };
      },
    },
  };
  const transport = new NnDeskHybridTransport({
    onDisconnected: (reason) => disconnected.push(reason),
  }, wasm);
  t.after(() => transport.close());

  await transport.connect({ endpointId: "remote-host", forceRelay: true });
  onControl({ SessionTakenOver: { by_client_name: "iPad Pro", reason: "takeover" } });
  assert.deepEqual(disconnected, ["当前远控已被您的另一台设备「iPad Pro」接管"]);
});

test("takeover_modal 严格判定接管许可、防 XSS、支持取消/Esc 与单次确认重连", (t) => {
  assert.equal(isTakeoverAllowedConflict({ code: "takeover_conflict", takeoverAllowed: true }), true);
  assert.equal(isTakeoverAllowedConflict({ code: "takeover_conflict", takeoverAllowed: false }), false);
  assert.equal(isTakeoverAllowedConflict(new Error("takeover_conflict")), false);
  assert.equal(formatTakenOverMessage(""), "当前远控已被您的另一台设备接管");
  assert.equal(
    formatTakenOverMessage("MacBook"),
    "当前远控已被您的另一台设备「MacBook」接管"
  );

  const docListeners = new Map();
  const prevDoc = globalThis.document;
  globalThis.document = {
    addEventListener(type, fn) {
      if (!docListeners.has(type)) docListeners.set(type, []);
      docListeners.get(type).push(fn);
    },
  };
  t.after(() => {
    if (prevDoc === undefined) delete globalThis.document;
    else globalThis.document = prevDoc;
  });

  const backdrop = fakeElement();
  const form = fakeElement();
  const holderEl = fakeElement();
  const reasonEl = fakeElement();
  const confirmBtn = fakeElement();
  const cancelBtn = fakeElement();
  const closeBtn = fakeElement();
  const confirmed = [];

  const modal = createTakeoverConfirmController({
    backdrop, form, holderEl, reasonEl, confirmBtn, cancelBtn, closeBtn,
    onConfirm: (opts) => confirmed.push(opts),
  });

  const xssName = "<img src=x onerror=alert(1)>";
  modal.open({ holderName: xssName, reason: "桌面会话占用中", retryOpts: { rawTarget: "t1", forceTakeover: true } });
  assert.equal(backdrop.hidden, false);
  assert.equal(holderEl.textContent, xssName);
  assert.equal(holderEl.innerHtmlWrites, 0);
  assert.equal(reasonEl.textContent, "桌面会话占用中");
  assert.equal(reasonEl.hidden, false);
  assert.equal(confirmBtn.focused, true);

  // Esc 取消不触发重试。
  for (const fn of docListeners.get("keydown") || []) {
    fn({ key: "Escape", preventDefault() {} });
  }
  assert.equal(backdrop.hidden, true);
  assert.equal(confirmed.length, 0);

  // 确认仅触发一次并清理状态。
  modal.open({ holderName: "Workstation", reason: "", retryOpts: { rawTarget: "t2", forceTakeover: true } });
  assert.equal(reasonEl.hidden, true);
  form.dispatch("submit");
  form.dispatch("submit");
  assert.deepEqual(confirmed, [{ rawTarget: "t2", forceTakeover: true }]);
  assert.equal(backdrop.hidden, true);
  assert.equal(holderEl.textContent, "");

  // 取消按钮与遮罩点击均关闭且不重试。
  modal.open({ holderName: "Desk", reason: "", retryOpts: { rawTarget: "t3", forceTakeover: true } });
  cancelBtn.dispatch("click");
  assert.equal(backdrop.hidden, true);
  modal.open({ holderName: "Desk", reason: "", retryOpts: { rawTarget: "t4", forceTakeover: true } });
  backdrop.dispatch("click", { target: backdrop });
  assert.equal(backdrop.hidden, true);
  assert.equal(confirmed.length, 1);

  // 核对 HTML 弹窗骨架存在且与 modal-device-delete 同结构风格。
  const html = fs.readFileSync(path.join(process.cwd(), "web", "index.html"), "utf8");
  assert.ok(html.includes('id="modal-takeover-confirm"'));
  assert.ok(html.includes('id="takeover-holder-name"'));
  assert.ok(html.includes('id="btn-takeover-confirm"'));
  assert.ok(html.includes('placeholder="验证码 / 密码"'));
});

test("updateSignalAndHud 在 taken_over 与 disconnected 终止态切换为中性已接管/已断开并清空实时指标", async () => {
  const els = new Map();
  const getEl = (id) => {
    if (!els.has(id)) els.set(id, fakeElement());
    return els.get(id);
  };
  const prevDoc = globalThis.document;
  globalThis.document = { getElementById: getEl };
  try {
    const { updateSignalAndHud } = await import("../web/ui_session_panels.js");
    const decoders = new Map([[0, { snapshotStats: () => ({ width: 2560, height: 1440, presentedFps: 60, receivedFps: 60, fps: 60, bitrateMbps: 12.3, decodeMs: 2.1, codecName: "H.264" }) }]]);
    const state = {
      sessionStartAt: performance.now() - 5000,
      activeDisplayId: 0,
      decoders,
      qualityProfile: { maxBitrateKbps: 14000 },
      telemetry: { linkMode: "taken_over", p2pActive: false, rttMs: 0, hostEncodeMs: 0 },
    };
    updateSignalAndHud(state);
    assert.equal(getEl("sess-timer").textContent, "已接管");
    assert.equal(getEl("hud-time").textContent, "已接管");
    assert.equal(getEl("hud-path").textContent, "已接管");
    assert.equal(getEl("sig-bars").className, "sig-bars connecting");
    assert.equal(getEl("hud-dot").className, "dot");
    assert.equal(getEl("hud-fps").textContent, "--");
    assert.equal(getEl("hud-bitrate").textContent, "--");
    assert.equal(getEl("hud-rtt").textContent, "--");
    assert.equal(getEl("hud-res").textContent, "--×--");
    assert.match(getEl("net-detail-lines").textContent, /接管/);

    state.telemetry = { linkMode: "disconnected", p2pActive: false, rttMs: 0, hostEncodeMs: 0 };
    updateSignalAndHud(state);
    assert.equal(getEl("sess-timer").textContent, "已断开");
    assert.equal(getEl("hud-path").textContent, "已断开");
    assert.equal(getEl("sig-bars").className, "sig-bars connecting");
    assert.equal(getEl("hud-dot").className, "dot");
    assert.match(getEl("net-detail-lines").textContent, /断开/);
  } finally {
    if (prevDoc === undefined) delete globalThis.document;
    else globalThis.document = prevDoc;
  }
});

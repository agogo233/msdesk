// @author kongweiguang
import { test } from "node:test";
import { strict as assert } from "node:assert";
import { RemoteInputController } from "../web/input.js";
import { SessionPopoutManager } from "../web/popout.js";

/** 走真实画布事件，只在 WASM 编码边界记录协议滚轮微步。 */
function mountInput(t, os = "macos") {
  const previous = globalThis.window;
  globalThis.window = new EventTarget();
  const canvas = new EventTarget();
  const events = [];
  const transport = {
    wasm: {
      wasm_encode_mouse_wheel: (dx, dy, precise) => ({ dx: dx || 0, dy: dy || 0, precise }),
      wasm_encode_release_modifiers: () => null,
    },
    sendControlBytes: (packet) => { if (packet) events.push(packet); },
  };
  const input = new RemoteInputController({
    canvas, getTransport: () => transport, getRemoteOs: () => os,
    getActiveDisplayId: () => 0, isViewOnly: () => false,
  });
  const cleanup = [];
  t.after(() => {
    for (const dispose of cleanup) dispose();
    input.destroy();
    if (previous === undefined) delete globalThis.window;
    else globalThis.window = previous;
  });
  function scroll(deltaY, extra = {}) {
    const e = Object.assign(new Event("wheel", { cancelable: true }), {
      deltaMode: 0, deltaX: 0, deltaY, ...extra,
    });
    canvas.dispatchEvent(e);
    assert.ok(e.defaultPrevented);
  }
  return { input, events, scroll, transport, cleanup };
}

test("控制 Mac 时，同一段滚动拆成微小事件不丢量，上下对称", (t) => {
  const { events, input, scroll } = mountInput(t);
  function swipe(step) {
    input.releaseAllModifiers();
    events.length = 0;
    for (let i = 0; i < 80 / Math.abs(step); i++) scroll(step);
    assert.ok(events.every(e => e.precise && !e.dx && e.dy * step < 0));
    return events.reduce((sum, e) => sum + e.dy, 0);
  }
  const whole = swipe(80);
  assert.ok(whole < 0);
  for (const step of [0.1, 0.25, 0.5, 1, 2, 4, 8, 80]) {
    assert.equal(swipe(step), whole, String(step));
    assert.equal(swipe(-step), -whole, String(-step));
  }
});

test("控制 Windows 保留原像素、行、方向和单次上限", (t) => {
  const { scroll, events } = mountInput(t, "windows");
  scroll(1, { deltaX: -1 });
  scroll(-3, { deltaMode: 1 });
  scroll(1_000, { deltaX: -2_000 });
  assert.deepEqual(events, [
    { dx: 2, dy: -1, precise: true },
    { dx: 0, dy: 120, precise: true },
    { dx: 1200, dy: -1200, precise: true },
  ]);
});

test("Mac 四档倍率与半像素边界不随浏览器事件拆分变化", (t) => {
  const { input, scroll, events } = mountInput(t);
  for (const percent of [25, 50, 75, 100]) {
    input.getMacWheelPercent = () => percent;
    for (const step of [40, 1, 0.2, 0.1]) {
      input.releaseAllModifiers();
      events.length = 0;
      for (let i = 0; i < 40 / step; i++) scroll(step, { deltaX: -step });
      const expected = Math.round(6 * percent / 100) * 10;
      assert.equal(events.reduce((n, e) => n + e.dx, 0), expected);
      assert.equal(events.reduce((n, e) => n + e.dy, 0), -expected);
    }
  }
});

test("Mac 反向只清当前轴，停顿、切屏、换单位、换倍率和失焦均不带入旧余量", (t) => {
  const { input, events, scroll } = mountInput(t);
  let now = 0;
  t.mock.method(performance, "now", () => now);
  scroll(4, { deltaX: 4 });
  scroll(-1, { deltaX: 1 });
  assert.deepEqual(events, [{ dx: -10, dy: 0, precise: true }]);
  scroll(-4);
  assert.equal(events.at(-1).dy, 10);
  input.releaseAllModifiers();
  events.length = 0;
  scroll(4);
  now += 301;
  scroll(4);
  input.getActiveDisplayId = () => 1;
  scroll(4);
  scroll(4, { shiftKey: true });
  scroll(0.15, { deltaMode: 1, shiftKey: true });
  input.getMacWheelPercent = () => 100;
  scroll(0.1, { deltaMode: 1, shiftKey: true });
  window.dispatchEvent(new Event("blur"));
  scroll(0.1, { deltaMode: 1, shiftKey: true });
  assert.deepEqual(events, []);
  scroll(0.1, { deltaMode: 1, shiftKey: true });
  assert.deepEqual(events, [{ dx: 0, dy: -10, precise: true }]);
});

test("Mac 极值封顶且无延迟补发，断开和异常输入不发送", (t) => {
  const { input, events, scroll, transport } = mountInput(t);
  input.getMacWheelPercent = () => 100;
  scroll(1e8, { deltaX: -1e8 });
  scroll(0.1);
  scroll(NaN);
  scroll(Infinity);
  transport.closed = true;
  scroll(80);
  assert.deepEqual(events, [{ dx: 1200, dy: -1200, precise: true }]);
});

test("主画布、画中画和独立窗口使用同一倍率，不串手势余量，观看时不发送", (t) => {
  const { input, events, scroll, transport, cleanup } = mountInput(t);
  window.location = { origin: "https://desk.example" };
  const settings = { percent: 50, viewOnly: false };
  const opts = {
    getRemoteOs: () => "macos", getTransport: () => transport,
    getMacWheelPercent: () => settings.percent, isViewOnly: () => settings.viewOnly,
  };
  Object.assign(input, opts);
  const manager = new SessionPopoutManager({ mainCanvas: { getContext: () => ({}) }, ...opts });
  manager.popupWin = { closed: false, postMessage() {}, close() { this.closed = true; } };
  cleanup.push(() => manager.destroy());
  const pip = new EventTarget();
  const canvas = new EventTarget();
  manager.bindPipInput(pip, canvas);
  const popup = (dy) => manager.handlePopupMessage({
    origin: window.location.origin, source: manager.popupWin,
    data: { type: "popup_wheel", dx: 0, dy: -dy * 1.5, mode: 0 },
  });
  const inPip = (deltaY) => canvas.dispatchEvent(Object.assign(new Event("wheel"), {
    deltaMode: 0, deltaX: 0, deltaY,
  }));
  for (const send of [scroll, inPip, popup]) send(5);
  assert.deepEqual(events, []);
  for (const send of [scroll, inPip, popup]) send(75);
  assert.deepEqual(events.map(e => e.dy), [-60, -60, -60]);
  popup(5);
  settings.viewOnly = true;
  for (const send of [scroll, inPip, popup]) send(80);
  assert.equal(events.length, 3);
  settings.viewOnly = false;
  popup(5);
  assert.equal(events.length, 3, "仅观看期间必须清空弹窗上的上一次手势余量");
});

test("新浏览器默认 75%，Mac 显示速度档，其他平台隐藏", async (t) => {
  const { loadServerSettings } = await import("../web/api.js");
  const { syncControlCenterVisuals } = await import("../web/ui_session_panels.js");
  const settings = loadServerSettings();
  assert.equal(settings.macWheelPercent, 75);
  const previous = globalThis.document;
  const pane = {};
  globalThis.document = {
    getElementById: id => id === "cc-mac-wheel" ? pane : null,
    querySelectorAll: () => [],
  };
  t.after(() => {
    if (previous === undefined) delete globalThis.document;
    else globalThis.document = previous;
  });
  for (const remoteOs of ["macos", "windows", "linux"]) {
    syncControlCenterVisuals({ settings, remoteOs, qualityProfile: {} });
    assert.equal(pane.hidden, remoteOs !== "macos");
  }
});

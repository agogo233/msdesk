// @author kongweiguang
import { test } from "node:test";
import { strict as assert } from "node:assert";
import { readFileSync } from "node:fs";
import { pointerToUnitCoord } from "../web/input_ime.js";
import { installPixelView, nativeCanvasSize, centeredScroll } from "../web/pixel_view.js";

test("按屏幕物理像素显示，浏览器缩放与 Retina 不重复放大", () => {
  for (const ratio of [0.8, 1, 1.25, 1.5, 2, 3]) {
    const size = nativeCanvasSize(2560, 1440, ratio);
    assert.equal(size.width * ratio, 2560);
    assert.equal(size.height * ratio, 1440);
  }
  assert.deepEqual(nativeCanvasSize(1920, 1080, 0), {width:1920, height:1080});
  assert.equal(nativeCanvasSize(0, 0, 2), null);
});

test("窗口缩小或画面超出时，显示区域居中，画布边缘可达且点击坐标仍然准确", () => {
  assert.equal(centeredScroll(800, 1204), 0);
  const left = centeredScroll(2560, 1204);
  const top = centeredScroll(1440, 768);
  const canvas = {width:2560, height:1440, getBoundingClientRect: () =>
    ({left:-left, top:48-top, width:2560, height:1440})};
  assert.deepEqual(pointerToUnitCoord({clientX:602, clientY:432}, canvas), {x:.5, y:.5});
  canvas.getBoundingClientRect = () => ({left:-1356, top:-624, width:2560, height:1440});
  assert.deepEqual(pointerToUnitCoord({clientX:1204, clientY:816}, canvas), {x:1, y:1});
});

test("本地视图默认关闭，控制菜单、画布、离线外壳同时包含该功能", () => {
  const source = (name) => readFileSync(new URL("../web/" + name, import.meta.url), "utf8");
  assert.match(source("index.html"), /id="menu-native-pixels" aria-pressed="false"/);
  assert.match(source("index.html"), /id="pixel-viewport"[^>]*>\s*<canvas id="remote-canvas"/);
  assert.match(source("sw.js"), /"\.\/pixel_view\.js"/);
});

/** 仅提供布局所需的浏览器接口，模拟首图、尺寸重置和指针结束顺序。 */
function mountPixelView(t) {
  let refresh;
  const originals = new Map();
  for (const name of ["window", "MutationObserver", "ResizeObserver"]) {
    originals.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
  }
  t.after(() => {
    for (const [key, descriptor] of originals) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else delete globalThis[key];
    }
  });
  globalThis.window = { devicePixelRatio: 1, matchMedia: () => new EventTarget() };
  globalThis.MutationObserver = globalThis.ResizeObserver = class {
    constructor(callback) { refresh = callback; }
    observe() {}
    disconnect() {}
  };
  const el = () => Object.assign(new EventTarget(), {
    classList: { toggle() {} }, setAttribute() {}, setPointerCapture() {},
    style: { removeProperty(name) { delete this[name]; } },
  });
  const get = new Map(["pixel-viewport", "remote-canvas", "menu-native-pixels", "menu-native-tag",
    "pixel-pan", "pixel-tools", "pixel-fit"].map(id => [id, el()]));
  const viewport = get.get("pixel-viewport");
  Object.assign(viewport, { clientWidth: 100, clientHeight: 100, scrollWidth: 400, scrollHeight: 300 });
  const canvas = get.get("remote-canvas");
  Object.assign(canvas, { width: 0, height: 0 });
  return { get: id => get.get(id), pan: get.get("pixel-pan"), viewport, canvas, resize: () => refresh() };
}

test("未到首图或画布归零时隐藏拖动把手，恢复后按实际尺寸重新计算", (t) => {
  const { get, pan, canvas, resize } = mountPixelView(t);
  const view = installPixelView(get, () => {}, () => true);
  get("menu-native-pixels").onclick();
  assert.equal(pan.hidden, true);
  Object.assign(canvas, { width: 400, height: 300 });
  resize();
  assert.equal(pan.hidden, false);
  canvas.width = 0;
  resize();
  assert.equal(pan.hidden, true);
  canvas.width = 400;
  resize();
  assert.equal(pan.hidden, false);
  view.reset();
});

test("仅结束当前拖动指针，取消和松手不依赖浏览器补发失去捕获事件", (t) => {
  const { get, pan, viewport, canvas } = mountPixelView(t);
  Object.assign(canvas, { width: 400, height: 300 });
  const view = installPixelView(get, () => {}, () => true);
  get("menu-native-pixels").onclick();
  for (const end of ["onpointerup", "onpointercancel", "onlostpointercapture"]) {
    const e = { pointerId: 1, button: 0, clientX: 20, clientY: 10, preventDefault() {} };
    pan.onpointerdown(e);
    const start = viewport.scrollLeft;
    pan[end]?.({ pointerId: 2 });
    pan.onpointermove({ ...e, clientX: 21 });
    assert.equal(viewport.scrollLeft, start + 4);
    pan[end]?.(e);
    pan.onpointermove({ ...e, clientX: 22 });
    assert.equal(viewport.scrollLeft, start + 4);
  }
  view.reset();
});

test("缺少控件或观察器时禁用本地缩放，正常画布仍可使用", (t) => {
  const { get } = mountPixelView(t);
  for (const missing of ["pixel-viewport", "remote-canvas", "menu-native-pixels", "menu-native-tag",
    "pixel-pan", "pixel-tools", "pixel-fit"]) {
    const find = id => id === missing ? null : get(id);
    assert.equal(installPixelView(find, () => {}, () => true), null);
  }
  for (const name of ["ResizeObserver", "MutationObserver"]) {
    const prev = globalThis[name];
    delete globalThis[name];
    assert.equal(installPixelView(get, () => {}, () => true), null);
    assert.equal(get("menu-native-pixels").hidden, true);
    globalThis[name] = prev;
  }
});

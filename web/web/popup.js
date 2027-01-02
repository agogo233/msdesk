// @author kongweiguang
// 独立系统窗口前景渲染与输入控制器（外链脚本严格兼容 CSP `script-src 'self' 'wasm-unsafe-eval'`）：
// - 在前台可见的 `requestAnimationFrame` 中绘制并 `close()` 主标签克隆的 GPU `VideoFrame`；
// - 动态同步主窗切屏后的 `activeDisplayId`、多键鼠标 `pressedButtons` 对称释放、软键盘哨兵差量与剪贴板。

import { loadServerSettings } from "./api.js";
import { applyCursorToCanvas } from "./cursor.js";
import { buildModifierBits, pointerToUnitCoord } from "./input.js";
import { bindImeSentinelInput } from "./input_ime.js";
import { detectBrowserOs } from "./transport.js";
import { readWheelDelta } from "./wheel.js";

const params = new URLSearchParams(window.location.search);
let activeDisplayId = Number(params.get("display") || "0");
const hostName = params.get("host") || "nnDesk 远控";
const localOs = detectBrowserOs();
const origin = window.location.origin;

const savedTheme = loadServerSettings().theme;
if (["light", "dark", "system"].includes(savedTheme)) {
  document.documentElement.dataset.theme = savedTheme;
}

const canvas = document.getElementById("pop-canvas");
const ctx = canvas.getContext("2d", { alpha: false });
const ime = document.getElementById("pop-ime");
const dropOverlay = document.getElementById("pop-drop");
const linkEl = document.getElementById("pop-link");
document.getElementById("pop-host").textContent = hostName;
document.title = `${hostName} · nnDesk`;

let pendingFrame = null;
let rafId = 0;
let mouseSeq = 1;
const pressedButtons = new Map();
let lastCoord = { x: 0.5, y: 0.5 };
let composing = false;
let lastPhysicalKeyAt = 0;
let pasteInFlight = false;
let pendingPasteQueue = [];

/**
 * 安全关闭 GPU VideoFrame 或 ImageBitmap，避免显存泄漏。
 */
function safeClose(src) {
  if (src && typeof src.close === "function") {
    try {
      src.close();
    } catch {}
  }
}

/**
 * 向同源主页面回传输入与控制消息。
 */
function sendMaster(msg) {
  if (window.opener && !window.opener.closed) {
    window.opener.postMessage(msg, origin);
  }
}

/** 0 是有效帧序号；decimal string / BigInt 原样通过 postMessage，禁止 Number 中转。 */
function hasFrameSeq(frameSeq) {
  return frameSeq !== undefined && frameSeq !== null && frameSeq !== "";
}

/** 只有真实绘制成功后的调用才允许发送呈现确认。 */
function notifyFramePresented(displayId, frameSeq) {
  if (!hasFrameSeq(frameSeq)) return;
  sendMaster({ type: "nndesk_frame_presented", displayId, frameSeq });
}

/**
 * 将焦点稳定回收到隐藏 IME 输入框，确保开窗、切回窗口或点顶栏按钮后键盘立即生效。
 */
function focusImeInput() {
  ime.focus({ preventScroll: true });
}

/**
 * 立即把帧源绘制到独立窗口画布。
 */
function paintNow(src) {
  const fw = src.displayWidth || src.codedWidth || src.width || 0;
  const fh = src.displayHeight || src.codedHeight || src.height || 0;
  if (fw <= 0 || fh <= 0) return false;
  if (canvas.width !== fw || canvas.height !== fh) {
    canvas.width = fw;
    canvas.height = fh;
  }
  ctx.drawImage(src, 0, 0);
  return true;
}

/**
 * 粘贴快捷键触发前先在独立前台窗读取系统剪贴板文本（带 150ms 超时兜底）回传主页面同步远端。
 */
async function syncClipboardBeforePaste(timeoutMs = 150) {
  if (!navigator.clipboard?.readText) return;
  try {
    const text = await Promise.race([
      navigator.clipboard.readText(),
      new Promise((resolve) => setTimeout(() => resolve(""), timeoutMs)),
    ]);
    if (text) sendMaster({ type: "popup_clipboard_text", text });
  } catch {}
}

// 主页面通过同源直接调用提交 cloned VideoFrame，frameSeq 与帧一起排队，替换旧帧不确认。
window.__nndeskSubmitFrame = (disp, ownedFrame, frameSeq) => {
  if (typeof disp === "number" && Number.isFinite(disp)) activeDisplayId = disp;
  if (!ownedFrame) return false;
  if (document.visibilityState === "hidden") {
    safeClose(ownedFrame);
    return false;
  }
  if (pendingFrame) safeClose(pendingFrame.frame);
  pendingFrame = { frame: ownedFrame, frameSeq, displayId: activeDisplayId };
  if (!rafId) {
    rafId = window.requestAnimationFrame(() => {
      rafId = 0;
      const current = pendingFrame;
      pendingFrame = null;
      if (!current) return;
      try {
        if (paintNow(current.frame)) {
          notifyFramePresented(current.displayId, current.frameSeq);
        }
      } finally {
        safeClose(current.frame);
      }
    });
  }
  return true;
};

window.__nndeskDrawNow = (disp, src, frameSeq) => {
  if (typeof disp === "number" && Number.isFinite(disp)) activeDisplayId = disp;
  const painted = paintNow(src);
  if (painted) notifyFramePresented(activeDisplayId, frameSeq);
  return painted;
};

window.addEventListener("message", (ev) => {
  if (ev.origin !== origin || !window.opener || ev.source !== window.opener || !ev.data) return;
  if (ev.data.type === "nndesk_telemetry") {
    const t = ev.data.telemetry || {};
    const tag = t.linkMode === "p2p_lan" ? "LAN P2P" : t.linkMode === "p2p_wan" ? "WAN P2P" : "RELAY";
    linkEl.textContent = t.rttMs ? `${tag} · ${t.rttMs}ms` : tag;
  } else if (ev.data.type === "nndesk_theme" && ["light", "dark", "system"].includes(ev.data.theme)) {
    document.documentElement.dataset.theme = ev.data.theme;
  } else if (ev.data.type === "nndesk_cursor" && typeof ev.data.cursor === "string") {
    applyCursorToCanvas(canvas, ev.data.cursor);
  }
});

canvas.addEventListener("contextmenu", (e) => e.preventDefault());
canvas.addEventListener("pointerdown", (e) => {
  e.preventDefault();
  canvas.setPointerCapture?.(e.pointerId);
  focusImeInput();
  const pt = pointerToUnitCoord(e, canvas);
  lastCoord = pt;
  const btn = e.button >= 0 && e.button <= 4 ? e.button : 0;
  pressedButtons.set(btn, activeDisplayId);
  sendMaster({ type: "popup_mouse_btn", displayId: activeDisplayId, button: btn, pressed: true, x: pt.x, y: pt.y });
});
canvas.addEventListener("pointermove", (e) => {
  const pt = pointerToUnitCoord(e, canvas);
  lastCoord = pt;
  sendMaster({ type: "popup_mouse_move", displayId: activeDisplayId, seq: mouseSeq++, x: pt.x, y: pt.y });
});
const endDrag = (e, isCancel) => {
  const pt = pointerToUnitCoord(e, canvas);
  lastCoord = pt;
  if (isCancel) {
    for (const [btn, disp] of Array.from(pressedButtons.entries())) {
      pressedButtons.delete(btn);
      sendMaster({ type: "popup_mouse_btn", displayId: disp, button: btn, pressed: false, x: pt.x, y: pt.y });
    }
    return;
  }
  const btn = e.button >= 0 && e.button <= 4 ? e.button : 0;
  if (!pressedButtons.has(btn)) return;
  const disp = pressedButtons.get(btn);
  pressedButtons.delete(btn);
  sendMaster({ type: "popup_mouse_btn", displayId: disp, button: btn, pressed: false, x: pt.x, y: pt.y });
};
canvas.addEventListener("pointerup", (e) => endDrag(e, false));
canvas.addEventListener("pointercancel", (e) => endDrag(e, true));
canvas.addEventListener(
  "wheel",
  (e) => {
    e.preventDefault();
    sendMaster({ type: "popup_wheel", ...readWheelDelta(e) });
  },
  { passive: false }
);

canvas.addEventListener("dragover", (e) => {
  e.preventDefault();
  dropOverlay.hidden = false;
});
canvas.addEventListener("dragleave", () => {
  dropOverlay.hidden = true;
});
canvas.addEventListener("drop", (e) => {
  e.preventDefault();
  dropOverlay.hidden = true;
  const pt = pointerToUnitCoord(e, canvas);
  const files = Array.from(e.dataTransfer?.files || []);
  if (files.length) {
    sendMaster({
      type: "popup_files_drop",
      files,
      dropTarget: { displayId: activeDisplayId, xNorm: Math.round(pt.x * 65535), yNorm: Math.round(pt.y * 65535) },
    });
  }
});

// window 级捕获物理键盘：避免刚开窗、Alt+Tab 切回或点完顶栏按钮后键盘无响应
function handleWindowKey(e, pressed) {
  if (composing || e.isComposing || e.keyCode === 229 || !e.code) return;
  e.preventDefault();
  if (pressed) lastPhysicalKeyAt = performance.now();
  const payload = {
    type: "popup_key",
    code: e.code,
    pressed,
    mods: buildModifierBits(e),
    localOs,
  };
  if (pasteInFlight) {
    pendingPasteQueue.push(payload);
    return;
  }
  if (pressed && (e.ctrlKey || e.metaKey) && e.code === "KeyV") {
    pasteInFlight = true;
    pendingPasteQueue = [];
    syncClipboardBeforePaste(150).finally(() => {
      pasteInFlight = false;
      sendMaster(payload);
      for (const queued of pendingPasteQueue) sendMaster(queued);
      pendingPasteQueue = [];
    });
    return;
  }
  sendMaster(payload);
}

window.addEventListener("keydown", (e) => handleWindowKey(e, true));
window.addEventListener("keyup", (e) => handleWindowKey(e, false));
window.addEventListener("focus", () => focusImeInput());

bindImeSentinelInput({
  ime,
  isDisabled: () => false,
  wasPhysicalKeyConsumed: () => performance.now() - lastPhysicalKeyAt < 35,
  onComposingChange: (v) => { composing = v; },
  onText: (text) => sendMaster({ type: "popup_ime_text", text }),
  onBackspace: () => {
    sendMaster({ type: "popup_key", code: "Backspace", pressed: true, mods: 0, localOs });
    sendMaster({ type: "popup_key", code: "Backspace", pressed: false, mods: 0, localOs });
  },
});

/**
 * 失焦或关窗前逐一补发所有按住的鼠标键抬起与修饰键全释放，杜绝远端卡拖拽或卡键。
 */
function releaseDragAndModifiers() {
  for (const [btn, disp] of Array.from(pressedButtons.entries())) {
    pressedButtons.delete(btn);
    sendMaster({
      type: "popup_mouse_btn",
      displayId: disp,
      button: btn,
      pressed: false,
      x: lastCoord.x,
      y: lastCoord.y,
    });
  }
  sendMaster({ type: "popup_release_mods" });
}

window.addEventListener("blur", () => releaseDragAndModifiers());
document.addEventListener("visibilitychange", () => {
  if (document.hidden) releaseDragAndModifiers();
});
const openerWatchTimer = setInterval(() => {
  if (!window.opener || window.opener.closed) {
    clearInterval(openerWatchTimer);
    if (linkEl) linkEl.textContent = "主会话已断开";
  }
}, 1000);
window.addEventListener("beforeunload", () => {
  clearInterval(openerWatchTimer);
  if (rafId) cancelAnimationFrame(rafId);
  safeClose(pendingFrame?.frame ?? pendingFrame);
  pendingFrame = null;
  releaseDragAndModifiers();
});

const refreshBtn = document.getElementById("btn-pop-refresh");
refreshBtn.onclick = () => {
  sendMaster({ type: "popup_need_idr", displayId: activeDisplayId });
  refreshBtn.blur();
  focusImeInput();
};
document.getElementById("btn-pop-dock").onclick = () => sendMaster({ type: "popup_dock_back" });

focusImeInput();
sendMaster({ type: "popup_ready", displayId: activeDisplayId });

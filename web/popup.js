// @author kongweiguang
// 独立系统窗口前景渲染与输入控制器（外链脚本严格兼容 CSP `script-src 'self' 'wasm-unsafe-eval'`）：
// - 在前台可见的 `requestAnimationFrame` 中绘制并 `close()` 主标签克隆的 GPU `VideoFrame`；
// - 同步用户持久化浅/深主题、远端 `CursorShape` 光标、window 级键盘焦点与粘贴前剪贴板同步。

import { loadServerSettings } from "./api.js";
import { buildModifierBits, pointerToUnitCoord } from "./input.js";
import { detectBrowserOs } from "./transport.js";

const params = new URLSearchParams(window.location.search);
const displayId = Number(params.get("display") || "0");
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
let dragBtn = null;
let composing = false;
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
  if (fw <= 0 || fh <= 0) return;
  if (canvas.width !== fw || canvas.height !== fh) {
    canvas.width = fw;
    canvas.height = fh;
  }
  ctx.drawImage(src, 0, 0);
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

// 主页面通过同源直接调用提交 cloned VideoFrame，在弹窗前台 rAF 绘制并关闭
window.__nndeskSubmitFrame = (_disp, ownedFrame) => {
  if (!ownedFrame) return;
  if (document.visibilityState === "hidden") {
    safeClose(ownedFrame);
    return;
  }
  if (pendingFrame) safeClose(pendingFrame);
  pendingFrame = ownedFrame;
  if (!rafId) {
    rafId = window.requestAnimationFrame(() => {
      rafId = 0;
      const f = pendingFrame;
      pendingFrame = null;
      if (!f) return;
      try {
        paintNow(f);
      } finally {
        safeClose(f);
      }
    });
  }
};

window.__nndeskDrawNow = (_disp, src) => paintNow(src);

window.addEventListener("message", (ev) => {
  if (ev.origin !== origin || !ev.data) return;
  if (ev.data.type === "nndesk_telemetry") {
    const t = ev.data.telemetry || {};
    const tag = t.linkMode === "p2p_lan" ? "LAN P2P" : t.linkMode === "p2p_wan" ? "WAN P2P" : "RELAY";
    linkEl.textContent = t.rttMs ? `${tag} · ${t.rttMs}ms` : tag;
  } else if (ev.data.type === "nndesk_theme" && ["light", "dark", "system"].includes(ev.data.theme)) {
    document.documentElement.dataset.theme = ev.data.theme;
  } else if (ev.data.type === "nndesk_cursor" && typeof ev.data.cursor === "string") {
    canvas.style.cursor = ev.data.cursor;
  }
});

canvas.addEventListener("contextmenu", (e) => e.preventDefault());
canvas.addEventListener("pointerdown", (e) => {
  e.preventDefault();
  canvas.setPointerCapture?.(e.pointerId);
  focusImeInput();
  const pt = pointerToUnitCoord(e, canvas);
  dragBtn = e.button >= 0 && e.button <= 4 ? e.button : 0;
  sendMaster({ type: "popup_mouse_btn", displayId, button: dragBtn, pressed: true, x: pt.x, y: pt.y });
});
canvas.addEventListener("pointermove", (e) => {
  const pt = pointerToUnitCoord(e, canvas);
  sendMaster({ type: "popup_mouse_move", displayId, seq: mouseSeq++, x: pt.x, y: pt.y });
});
const endDrag = (e) => {
  if (dragBtn === null) return;
  const btn = dragBtn;
  dragBtn = null;
  const pt = pointerToUnitCoord(e, canvas);
  sendMaster({ type: "popup_mouse_btn", displayId, button: btn, pressed: false, x: pt.x, y: pt.y });
};
canvas.addEventListener("pointerup", endDrag);
canvas.addEventListener("pointercancel", endDrag);
canvas.addEventListener(
  "wheel",
  (e) => {
    e.preventDefault();
    const s = e.deltaMode === 1 ? 40 : 1.5;
    sendMaster({ type: "popup_wheel", dx: Math.round(-e.deltaX * s), dy: Math.round(-e.deltaY * s) });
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
      dropTarget: { displayId, xNorm: Math.round(pt.x * 65535), yNorm: Math.round(pt.y * 65535) },
    });
  }
});

// window 级捕获键盘：避免刚开窗、Alt+Tab 切回或点完顶栏按钮后键盘无响应
function handleWindowKey(e, pressed) {
  if (composing || e.isComposing || e.keyCode === 229) return;
  e.preventDefault();
  const payload = {
    type: "popup_key",
    code: e.code,
    pressed,
    mods: buildModifierBits(e),
    localOs,
  };
  if (pressed && (e.ctrlKey || e.metaKey) && e.code === "KeyV") {
    pasteInFlight = true;
    pendingPasteQueue = [];
    syncClipboardBeforePaste(150).finally(() => {
      pasteInFlight = false;
      sendMaster(payload);
      // 按原事件顺序补发粘贴同步期间到达的所有按键事件（含先抬起的 Ctrl/Meta 与 KeyV up），防止快按退化为裸字母 'v'
      for (const queued of pendingPasteQueue) sendMaster(queued);
      pendingPasteQueue = [];
    });
    return;
  }
  if (pasteInFlight) {
    pendingPasteQueue.push(payload);
    return;
  }
  sendMaster(payload);
}

window.addEventListener("keydown", (e) => handleWindowKey(e, true));
window.addEventListener("keyup", (e) => handleWindowKey(e, false));
window.addEventListener("focus", () => focusImeInput());

ime.addEventListener("compositionstart", () => {
  composing = true;
});
ime.addEventListener("compositionend", (e) => {
  composing = false;
  const text = e.data || ime.value;
  ime.value = "";
  if (text) sendMaster({ type: "popup_ime_text", text });
});
ime.addEventListener("input", () => {
  if (!composing) ime.value = "";
});

/**
 * 失焦或关窗前无条件补发按住的鼠标键抬起与修饰键全释放，杜绝远端卡拖拽或卡键。
 */
function releaseDragAndModifiers() {
  if (dragBtn !== null) {
    const btn = dragBtn;
    dragBtn = null;
    sendMaster({ type: "popup_mouse_btn", displayId, button: btn, pressed: false, x: 0.5, y: 0.5 });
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
  safeClose(pendingFrame);
  pendingFrame = null;
  releaseDragAndModifiers();
});

const refreshBtn = document.getElementById("btn-pop-refresh");
refreshBtn.onclick = () => {
  sendMaster({ type: "popup_need_idr", displayId });
  refreshBtn.blur();
  focusImeInput();
};
document.getElementById("btn-pop-dock").onclick = () => sendMaster({ type: "popup_dock_back" });

focusImeInput();
sendMaster({ type: "popup_ready", displayId });

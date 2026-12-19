// @author kongweiguang
// 独立系统窗口（`popup.html`）与 Document Picture-in-Picture 跨窗零掉帧渲染控制器。
//
// 核心原理：Chromium 在主标签页被遮挡或切后台时会冻结主标签的 `requestAnimationFrame`，
// 导致跨窗 `drawImage` 卡顿甚至停摆。本模块在主页面解码产出 GPU `VideoFrame` 后，通过同源
// `frame.clone()` 把轻量引用交给前台弹窗自身的 `window.__nndeskSubmitFrame`，由弹窗在自己
// 前台可见的 `requestAnimationFrame` 中绘制并立即 `close()`；关闭弹窗时主画布立刻接管并
// 保留最后一帧零黑屏收回。

import { applyCursorToCanvas, normalizeCursorCss } from "./cursor.js";
import { buildModifierBits, pointerToUnitCoord } from "./input.js";
import { detectBrowserOs } from "./transport.js";

/** frameSeq 0 也是有效线缆序号；只有缺失值才不允许确认。 */
function hasFrameSeq(frameSeq) {
  return frameSeq !== undefined && frameSeq !== null && frameSeq !== "";
}

/** 统一释放 VideoFrame，替换、失败和销毁路径都不得触发呈现确认。 */
function closeFrame(frame) {
  if (frame && typeof frame.close === "function") {
    try {
      frame.close();
    } catch {}
  }
}

/** 同时兼容旧调用方直接保存裸 frame 的 pendingMainFrame 形式。 */
function unwrapPendingFrame(pending) {
  return pending?.frame ?? pending;
}

/**
 * 跨窗弹出窗与 Document PiP 管理器。
 */
export class SessionPopoutManager {
  constructor({
    mainCanvas,
    getHostName,
    getActiveDisplayId,
    getRemoteOs,
    getTransport,
    isViewOnly,
    shouldSwapCtrlCmd,
    onStateChange,
    onPopupFilesDrop,
    onPopupClipboardText,
    onFramePresented,
  }) {
    this.mainCanvas = mainCanvas;
    this.mainCtx = mainCanvas.getContext("2d", { alpha: false });
    this.getHostName = getHostName;
    this.getActiveDisplayId = getActiveDisplayId || (() => 0);
    this.getRemoteOs = getRemoteOs;
    this.getTransport = getTransport;
    this.isViewOnly = isViewOnly || (() => false);
    this.shouldSwapCtrlCmd = shouldSwapCtrlCmd || (() => true);
    this.onStateChange = onStateChange;
    this.onPopupFilesDrop = onPopupFilesDrop;
    this.onPopupClipboardText = onPopupClipboardText;
    this.onFramePresented = onFramePresented || null;
    this.lastCursorCss = normalizeCursorCss(mainCanvas.style?.cursor);

    this.popupWin = null;
    this.pipWin = null;
    this.pipCanvas = null;
    this.pipCtx = null;
    this.pendingMainFrame = null;
    this.mainRaf = 0;

    // 暴露给同源子窗查找主控页
    window.__nndeskMaster = true;
    this.onMessageBound = (ev) => this.handlePopupMessage(ev);
    window.addEventListener("message", this.onMessageBound);
  }

  /**
   * 判断当前是否处于独立系统弹窗或 Document PiP 模式。
   */
  isDetached() {
    return Boolean((this.popupWin && !this.popupWin.closed) || (this.pipWin && !this.pipWin.closed));
  }

  /**
   * 接收解码产出的 GPU `VideoFrame` 并路由到活跃目标（独立弹窗 / Document PiP / 主画布），
   * 确保无论走哪条分支最终都严格调用 `frame.close()` 绝不泄漏显存。
   */
  presentVideoFrame(displayId, frame, frameSeq) {
    if (!frame) return;

    // 1. 独立系统弹出窗：克隆帧由弹窗自身 rAF 绘制，绘制成功后才回传确认。
    if (this.popupWin && !this.popupWin.closed && typeof this.popupWin.__nndeskSubmitFrame === "function") {
      let cloned = null;
      try {
        cloned = typeof frame.clone === "function" ? frame.clone() : null;
        if (cloned) {
          this.popupWin.__nndeskSubmitFrame(displayId, cloned, frameSeq);
          cloned = null;
        } else if (typeof this.popupWin.__nndeskDrawNow === "function") {
          this.popupWin.__nndeskDrawNow(displayId, frame, frameSeq);
        }
      } catch {
        closeFrame(cloned);
      }
      // 主画布只保留收回弹窗用的次级快照，绝不能抢先确认活跃弹窗的帧边界。
      this.queueMainFrame(frame, frameSeq, displayId, false);
      return;
    }

    // 2. Document PiP：只有当前 PiP ctx.drawImage 成功后才确认，主画布快照同样不确认。
    if (this.pipWin && !this.pipWin.closed && this.pipCanvas && this.pipCtx) {
      try {
        const fw = frame.displayWidth || frame.codedWidth || 0;
        const fh = frame.displayHeight || frame.codedHeight || 0;
        if (fw > 0 && fh > 0) {
          if (this.pipCanvas.width !== fw || this.pipCanvas.height !== fh) {
            this.pipCanvas.width = fw;
            this.pipCanvas.height = fh;
          }
          this.pipCtx.drawImage(frame, 0, 0);
          this.acknowledgeFrame(displayId, frameSeq, "pip");
        }
      } catch {}
      this.queueMainFrame(frame, frameSeq, displayId, false);
      return;
    }

    // 3. 主画布模式：由下面的 rAF 在真正 drawImage 成功后确认。
    this.queueMainFrame(frame, frameSeq, displayId, true);
  }

  /**
   * 将帧及无损 frameSeq 排队到主画布 rAF；替换未绘帧只关闭旧帧，不产生确认。
   * `acknowledge=false` 专用于弹窗/PiP 的次级主画布快照。
   */
  queueMainFrame(frame, frameSeq = null, displayId = null, acknowledge = true) {
    if (this.pendingMainFrame) closeFrame(unwrapPendingFrame(this.pendingMainFrame));
    this.pendingMainFrame = {
      frame,
      frameSeq,
      displayId: displayId ?? this.getActiveDisplayId(),
      acknowledge,
    };
    if (!this.mainRaf) {
      this.mainRaf = requestAnimationFrame(() => {
        this.mainRaf = 0;
        const pending = this.pendingMainFrame;
        this.pendingMainFrame = null;
        const f = unwrapPendingFrame(pending);
        if (!f) return;
        try {
          const fw = f.displayWidth || f.codedWidth || 0;
          const fh = f.displayHeight || f.codedHeight || 0;
          if (fw > 0 && fh > 0) {
            if (this.mainCanvas.width !== fw || this.mainCanvas.height !== fh) {
              this.mainCanvas.width = fw;
              this.mainCanvas.height = fh;
            }
            this.mainCtx.drawImage(f, 0, 0);
            if (pending.acknowledge !== false) {
              this.acknowledgeFrame(
                pending.displayId ?? this.getActiveDisplayId(),
                pending.frameSeq,
                "main"
              );
            }
          }
        } finally {
          closeFrame(f);
        }
      });
    }
  }

  /**
   * 只有活跃显示器、活跃呈现面且已经成功绘制的帧才允许推进光标所有权。
   * frameSeq 原样转发，decimal string / BigInt 不经过 Number。
   */
  acknowledgeFrame(displayId, frameSeq, surface) {
    if (!hasFrameSeq(frameSeq) || displayId !== this.getActiveDisplayId()) return;
    if (surface === "main" && this.isDetached()) return;
    if (surface === "popup" && (
      !this.popupWin || this.popupWin.closed || (this.pipWin && !this.pipWin.closed)
    )) return;
    if (surface === "pip" && (
      !this.pipWin || this.pipWin.closed || !this.pipCanvas ||
      (this.popupWin && !this.popupWin.closed)
    )) return;
    this.onFramePresented?.(displayId, frameSeq);
  }

  /**
   * 打开 1:1 独立系统窗口（`popup.html`）；已打开时直接前置聚焦。
   */
  openSystemPopup() {
    if (this.popupWin && !this.popupWin.closed) {
      this.popupWin.focus();
      return true;
    }
    this.closePip(false);
    const disp = this.getActiveDisplayId();
    const w = Math.min(screen.availWidth - 40, Math.max(960, this.mainCanvas.width || 1280));
    const h = Math.min(screen.availHeight - 60, Math.max(600, (this.mainCanvas.height || 720) + 36));
    const url = `./popup.html?display=${encodeURIComponent(disp)}&os=${encodeURIComponent(this.getRemoteOs())}&host=${encodeURIComponent(this.getHostName())}`;
    const win = window.open(url, `nndesk_popout_${disp}`, `popup=yes,width=${w},height=${h},resizable=yes`);
    if (!win) return false;

    this.popupWin = win;
    if (this.popupPollTimer) clearInterval(this.popupPollTimer);
    this.popupPollTimer = setInterval(() => {
      if (!this.popupWin || this.popupWin.closed) {
        clearInterval(this.popupPollTimer);
        this.popupPollTimer = null;
        this.popupWin = null;
        this.onStateChange?.("docked");
        this.getTransport()?.requestIdrThrottled(this.getActiveDisplayId(), 3);
      }
    }, 350);
    this.onStateChange?.("popup");
    return true;
  }

  /**
   * 进入 Document Picture-in-Picture 置顶悬浮窗（Chromium 116+）；不支持时返回 `false`。
   */
  async openDocumentPip() {
    if (!window.documentPictureInPicture?.requestWindow) return false;
    if (this.pipWin && !this.pipWin.closed) {
      this.pipWin.focus();
      return true;
    }
    this.closePopup(false);

    const pip = await window.documentPictureInPicture.requestWindow({
      width: 640,
      height: 400,
    });
    const doc = pip.document;
    doc.title = `${this.getHostName()} · nnDesk 画中画`;
    doc.documentElement.dataset.theme = document.documentElement.dataset.theme || "system";

    // 复用主站唯一样式令牌源 `styles.css`，零内联硬编码色值
    const link = doc.createElement("link");
    link.rel = "stylesheet";
    link.href = new URL("./styles.css", window.location.href).href;
    doc.head.appendChild(link);

    const shell = doc.createElement("div");
    shell.className = "session-view";

    const bar = doc.createElement("header");
    bar.className = "session-topbar";
    const title = doc.createElement("span");
    title.className = "session-host-name";
    title.textContent = `${this.getHostName()} · 置顶画中画`;
    const spacer = doc.createElement("div");
    spacer.className = "topbar-spacer";
    const dockBtn = doc.createElement("button");
    dockBtn.type = "button";
    dockBtn.className = "btn btn-sm";
    dockBtn.textContent = "收回主舞台";
    dockBtn.onclick = () => pip.close();
    bar.append(title, spacer, dockBtn);

    const stage = doc.createElement("main");
    stage.className = "stage-wrap";
    const canvas = doc.createElement("canvas");
    canvas.className = "remote-canvas";
    if (this.mainCanvas.width > 0 && this.mainCanvas.height > 0) {
      canvas.width = this.mainCanvas.width;
      canvas.height = this.mainCanvas.height;
      canvas.getContext("2d", { alpha: false }).drawImage(this.mainCanvas, 0, 0);
    }
    stage.appendChild(canvas);
    shell.append(bar, stage);
    doc.body.appendChild(shell);

    this.pipWin = pip;
    this.pipCanvas = canvas;
    this.pipCtx = canvas.getContext("2d", { alpha: false });
    applyCursorToCanvas(canvas, this.lastCursorCss);
    this.bindPipInput(pip, canvas);
    pip.addEventListener("pagehide", () => {
      this.pipWin = null;
      this.pipCanvas = null;
      this.pipCtx = null;
      this.onStateChange?.("docked");
    });
    this.onStateChange?.("pip");
    return true;
  }

  /**
   * 为 Document Picture-in-Picture 画布挂载鼠标、滚轮与键盘交互（严格受 `isViewOnly` 门控并追踪多键释放）。
   */
  bindPipInput(pip, canvas) {
    const localOs = detectBrowserOs();
    const pressedButtons = new Set();
    let mouseSeq = 1;
    let lastCoord = { x: 0.5, y: 0.5 };

    const releasePipInputs = () => {
      const transport = this.getTransport();
      const disp = this.getActiveDisplayId();
      for (const btn of Array.from(pressedButtons)) {
        pressedButtons.delete(btn);
        if (transport?.wasm && !transport.closed) {
          transport.sendControlBytes(
            transport.wasm.wasm_encode_mouse_button(btn, false, disp, lastCoord.x, lastCoord.y)
          );
        }
      }
      if (transport?.wasm && !transport.closed) {
        transport.sendControlBytes(transport.wasm.wasm_encode_release_modifiers());
      }
    };

    canvas.tabIndex = 0;
    canvas.addEventListener("contextmenu", (e) => e.preventDefault());
    canvas.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      canvas.focus({ preventScroll: true });
      canvas.setPointerCapture?.(e.pointerId);
      if (this.isViewOnly()) return;
      const transport = this.getTransport();
      if (!transport?.wasm) return;
      const pt = pointerToUnitCoord(e, canvas);
      lastCoord = pt;
      const btn = e.button >= 0 && e.button <= 4 ? e.button : 0;
      pressedButtons.add(btn);
      transport.sendControlBytes(
        transport.wasm.wasm_encode_mouse_button(btn, true, this.getActiveDisplayId(), pt.x, pt.y)
      );
    });
    canvas.addEventListener("pointermove", (e) => {
      if (this.isViewOnly()) return;
      const transport = this.getTransport();
      if (!transport?.wasm) return;
      const pt = pointerToUnitCoord(e, canvas);
      lastCoord = pt;
      transport.sendDatagramBytes(
        transport.wasm.wasm_encode_mouse_move_dg(mouseSeq++, this.getActiveDisplayId(), pt.x, pt.y)
      );
    });
    const endPipBtn = (e, isCancel) => {
      const pt = pointerToUnitCoord(e, canvas);
      lastCoord = pt;
      if (isCancel) {
        releasePipInputs();
        return;
      }
      const btn = e.button >= 0 && e.button <= 4 ? e.button : 0;
      if (!pressedButtons.delete(btn)) return;
      const transport = this.getTransport();
      if (transport?.wasm && !transport.closed) {
        transport.sendControlBytes(
          transport.wasm.wasm_encode_mouse_button(btn, false, this.getActiveDisplayId(), pt.x, pt.y)
        );
      }
    };
    canvas.addEventListener("pointerup", (e) => endPipBtn(e, false));
    canvas.addEventListener("pointercancel", (e) => endPipBtn(e, true));
    canvas.addEventListener(
      "wheel",
      (e) => {
        e.preventDefault();
        if (this.isViewOnly()) return;
        const transport = this.getTransport();
        if (!transport?.wasm) return;
        const s = e.deltaMode === 1 ? 40 : 1.5;
        const dx = Math.max(-1200, Math.min(1200, Math.round(-e.deltaX * s)));
        const dy = Math.max(-1200, Math.min(1200, Math.round(-e.deltaY * s)));
        if (dx !== 0 || dy !== 0) transport.sendControlBytes(transport.wasm.wasm_encode_mouse_wheel(dx, dy, true));
      },
      { passive: false }
    );
    const onPipKey = (e, pressed) => {
      if (e.isComposing || e.keyCode === 229 || !e.code || this.isViewOnly()) return;
      const transport = this.getTransport();
      if (!transport?.wasm) return;
      const frame = transport.wasm.wasm_encode_key_frame(
        e.code,
        pressed,
        buildModifierBits(e),
        localOs,
        this.getRemoteOs(),
        Boolean(this.shouldSwapCtrlCmd())
      );
      if (frame) {
        e.preventDefault();
        transport.sendControlBytes(frame);
      }
    };
    pip.addEventListener("keydown", (e) => onPipKey(e, true));
    pip.addEventListener("keyup", (e) => onPipKey(e, false));
    pip.addEventListener("blur", releasePipInputs);
    pip.addEventListener("pagehide", releasePipInputs);
  }

  /**
   * 同步更新弹窗顶栏的链路状态（P2P/Relay 与 RTT）。
   */
  syncTelemetryToPopup(telemetry) {
    if (this.popupWin && !this.popupWin.closed) {
      this.popupWin.postMessage({ type: "nndesk_telemetry", telemetry }, window.location.origin);
    }
  }

  /**
   * 将主页面主题切换实时同步到已打开的独立弹窗与 Document PiP。
   */
  syncThemeToPopup(theme) {
    if (this.popupWin && !this.popupWin.closed) {
      this.popupWin.postMessage({ type: "nndesk_theme", theme }, window.location.origin);
    }
    if (this.pipWin && !this.pipWin.closed) {
      this.pipWin.document.documentElement.dataset.theme = theme;
    }
  }

  /**
   * 将远端硬件光标样式实时同步到独立弹窗与 Document PiP 画布。
   */
  syncCursorToPopup(cursorCss) {
    this.lastCursorCss = normalizeCursorCss(cursorCss);
    if (this.popupWin && !this.popupWin.closed) {
      this.popupWin.postMessage({ type: "nndesk_cursor", cursor: this.lastCursorCss }, window.location.origin);
    }
    if (this.pipCanvas) applyCursorToCanvas(this.pipCanvas, this.lastCursorCss);
  }

  /**
   * 处理 `popup.html` 发回主页面的输入、快捷键、剪贴板、收回指令与文件拖拽上传（严格受 `isViewOnly` 门控）。
   */
  handlePopupMessage(ev) {
    if (ev.origin !== window.location.origin) return;
    const msg = ev.data;
    if (!msg || typeof msg !== "object") return;
    if (msg.type === "nndesk_frame_presented") {
      this.acknowledgeFrame(msg.displayId, msg.frameSeq, "popup");
      return;
    }
    const transport = this.getTransport();
    if (!transport?.wasm) return;
    const wasm = transport.wasm;

    if (msg.type === "popup_ready") {
      if (this.popupWin && !this.popupWin.closed && this.mainCanvas.width > 0) {
        this.popupWin.__nndeskDrawNow?.(this.getActiveDisplayId(), this.mainCanvas);
      }
      this.syncThemeToPopup(document.documentElement.dataset.theme || "system");
      this.syncCursorToPopup(this.lastCursorCss);
      transport.requestIdrThrottled(this.getActiveDisplayId(), 3);
      return;
    }
    if (msg.type === "popup_release_mods") {
      transport.sendControlBytes(wasm.wasm_encode_release_modifiers());
      return;
    }
    if (msg.type === "popup_need_idr") {
      transport.requestIdrThrottled(msg.displayId ?? this.getActiveDisplayId(), 3);
      return;
    }
    if (msg.type === "popup_dock_back") {
      this.closePopup();
      return;
    }
    // 以下所有输入与文件写操作一律受「仅观看模式」强门禁拦截
    if (this.isViewOnly()) return;

    if (msg.type === "popup_mouse_move") {
      transport.sendDatagramBytes(
        wasm.wasm_encode_mouse_move_dg(msg.seq || 1, msg.displayId, msg.x, msg.y)
      );
    } else if (msg.type === "popup_mouse_btn") {
      transport.sendControlBytes(
        wasm.wasm_encode_mouse_button(msg.button, msg.pressed, msg.displayId, msg.x, msg.y)
      );
    } else if (msg.type === "popup_wheel") {
      transport.sendControlBytes(wasm.wasm_encode_mouse_wheel(msg.dx, msg.dy, true));
    } else if (msg.type === "popup_clipboard_text" && typeof msg.text === "string") {
      this.onPopupClipboardText?.(msg.text);
    } else if (msg.type === "popup_key") {
      const f = wasm.wasm_encode_key_frame(
        msg.code,
        msg.pressed,
        msg.mods || 0,
        msg.localOs || "windows",
        this.getRemoteOs(),
        Boolean(this.shouldSwapCtrlCmd())
      );
      if (f) transport.sendControlBytes(f);
    } else if (msg.type === "popup_ime_text" && msg.text) {
      transport.sendControlBytes(wasm.wasm_encode_unicode_text(msg.text));
    } else if (msg.type === "popup_files_drop" && msg.files?.length) {
      this.onPopupFilesDrop?.(msg.files, msg.dropTarget);
    }
  }

  /**
   * 关闭独立系统弹窗；默认回发 `"docked"` 状态并请求关键帧，避免手动「收回主舞台」时横幅永久滞留。
   */
  closePopup(notifyDocked = true) {
    const wasOpen = Boolean(this.popupWin || this.popupPollTimer);
    if (this.popupPollTimer) { clearInterval(this.popupPollTimer); this.popupPollTimer = null; }
    if (this.popupWin && !this.popupWin.closed) { try { this.popupWin.close(); } catch {} }
    this.popupWin = null;
    if (notifyDocked && wasOpen) {
      this.onStateChange?.("docked");
      this.getTransport()?.requestIdrThrottled(this.getActiveDisplayId(), 3);
    }
  }

  /**
   * 关闭 Document PiP 窗口；默认同步通知主舞台切回 `"docked"` 状态，消除收回后提示条滞留。
   */
  closePip(notifyDocked = true) {
    const wasOpen = Boolean(this.pipWin);
    if (this.pipWin && !this.pipWin.closed) { try { this.pipWin.close(); } catch {} }
    this.pipWin = null;
    this.pipCanvas = null;
    this.pipCtx = null;
    if (notifyDocked && wasOpen) {
      this.onStateChange?.("docked");
      this.getTransport()?.requestIdrThrottled(this.getActiveDisplayId(), 3);
    }
  }

  /**
   * 会话结束时回收所有弹窗、PiP 与未绘制的 GPU `VideoFrame`。
   */
  destroy() {
    window.removeEventListener("message", this.onMessageBound);
    this.lastCursorCss = "auto";
    this.closePopup(false);
    this.closePip(false);
    if (this.mainRaf) {
      cancelAnimationFrame(this.mainRaf);
      this.mainRaf = 0;
    }
    if (this.pendingMainFrame) {
      closeFrame(unwrapPendingFrame(this.pendingMainFrame));
      this.pendingMainFrame = null;
    }
  }
}

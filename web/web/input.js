// @author kongweiguang
// 远程输入、window 级物理键盘捕获、移动端软键盘（keyCode=229）哨兵差量、剪贴板同步与单/双指触控滚屏引擎。
//
// 铁律（对齐 code/nndesk/design.md §5）：
// - 高频鼠标移动走 Plane 1 Datagram（11B 定长），按键/鼠标按下抬起/滚轮/IME 文本走 Plane 0 可靠流；
// - 用 `pressedButtons = new Set()` 对称追踪全部鼠标键，失焦/切标签/快捷键/观看模式/断连逐一补发抬起绝不卡拖拽；
// - 触控锁定首个 `activeTouchId`，双指落屏先释放单指拖拽再平滑切换双指滚轮，杜绝坐标瞬移暴冲。

import {
  MOD_CTRL,
  MOD_META,
  bindImeSentinelInput,
  buildModifierBits,
  getContainedCanvasRect,
  isEditableLocalControl,
  pointerToUnitCoord,
} from "./input_ime.js";

export { buildModifierBits, getContainedCanvasRect, pointerToUnitCoord };

/**
 * 远程会话输入与剪贴板控制器（物理键监听提升至 `window`，兼容隐藏 IME 代理与触控手势）。
 */
export class RemoteInputController {
  constructor(opts) {
    Object.assign(this, opts);
    this.mouseSeq = 1;
    this.isComposing = false;
    this.lastPhysicalKeyAt = 0;
    this.latchedMods = 0;
    this.touchMode = "pointer"; // "pointer" | "scroll"
    this.pressedButtons = new Set();
    this.lastCoord = { x: 0.5, y: 0.5 };
    this.lastClipHash = "";
    this.pasteSyncInFlight = false;
    this.pendingPasteQueue = [];
    // 触控主指针锁定与双指滚轮状态
    this.activeTouchPointers = new Map();
    this.activeTouchId = null;
    this.twoFingerScrolling = false;
    this.twoFingerMidX = 0;
    this.twoFingerMidY = 0;
    this.touchLastY = 0;
    this.touchLastX = 0;
    this.touchVelY = 0;
    this.touchVelX = 0;
    this.touchLastMoveAt = 0;
    this.momentumRaf = 0;
    this.brakedMomentum = false;
    this.touchMoved = false;
    this.ac = new AbortController();
    this.bindEvents();
  }

  /**
   * 切换移动端触控模式（`"pointer"` 指针点击 / `"scroll"` 单指惯性滚屏）。
   */
  setTouchMode(mode) {
    this.touchMode = mode === "scroll" ? "scroll" : "pointer";
    this.stopMomentum();
  }

  /**
   * 切换或读取移动端快捷栏修饰键锁定状态。
   */
  toggleLatchedMod(bit) {
    this.latchedMods ^= bit;
    return (this.latchedMods & bit) !== 0;
  }

  /**
   * 释放当前全部处于按下态的远端鼠标按键，防止失焦/双指介入/切观看模式后卡左键或卡拖拽。
   */
  releaseAllPressedButtons(coord = this.lastCoord) {
    if (!this.pressedButtons.size) return;
    const transport = this.getTransport();
    const disp = this.getActiveDisplayId();
    const pt = coord || { x: 0.5, y: 0.5 };
    for (const btn of Array.from(this.pressedButtons)) {
      this.pressedButtons.delete(btn);
      if (transport?.wasm && !transport.closed) {
        transport.sendControlBytes(transport.wasm.wasm_encode_mouse_button(btn, false, disp, pt.x, pt.y));
      }
    }
  }

  /**
   * 主动释放全部按住的鼠标按键并发送 `ReleaseAllModifiers`，彻底杜绝远端卡键/卡拖拽。
   */
  releaseAllModifiers() {
    this.stopMomentum();
    this.activeTouchPointers.clear();
    this.activeTouchId = null;
    this.twoFingerScrolling = false;
    const transport = this.getTransport();
    if (!transport?.wasm || transport.closed) {
      this.pressedButtons.clear();
      return;
    }
    this.releaseAllPressedButtons();
    transport.sendControlBytes(transport.wasm.wasm_encode_release_modifiers());
  }

  /**
   * 向远端发送单次快捷键组合（`paste` 前先等待本地剪贴板同步，避免远端粘出旧内容）。
   */
  async sendQuickShortcut(name) {
    if (this.isViewOnly()) return;
    const transport = this.getTransport();
    if (!transport?.wasm) return;
    if (name === "paste") await this.pushLocalClipboardTextWithTimeout(150);
    if (this.isViewOnly() || transport.closed) return;
    const wasm = transport.wasm;
    const remoteOs = this.getRemoteOs();
    const localOs = this.getLocalOs();
    const primaryModCode = remoteOs === "macos" ? "MetaLeft" : "ControlLeft";
    const primaryModBit = remoteOs === "macos" ? MOD_META : MOD_CTRL;

    if (name === "ctrl_alt_del") {
      transport.sendControlMsg({ PowerAction: "SendCtrlAltDel" });
      return;
    }
    const tapKey = (code, mods = 0) => {
      const down = wasm.wasm_encode_key_frame(code, true, mods, localOs, remoteOs, false);
      const up = wasm.wasm_encode_key_frame(code, false, 0, localOs, remoteOs, false);
      if (down) transport.sendControlBytes(down);
      if (up) transport.sendControlBytes(up);
    };
    if (name === "esc") return tapKey("Escape");
    if (name === "tab") return tapKey("Tab");
    if (name === "backspace") return tapKey("Backspace");
    if (name === "win_d" || name === "copy" || name === "paste" || name === "cut" || name === "undo") {
      const keyMap = { copy: "KeyC", paste: "KeyV", cut: "KeyX", undo: "KeyZ", win_d: "KeyD" };
      const modCode = name === "win_d" ? "MetaLeft" : primaryModCode;
      const modBit = name === "win_d" ? MOD_META : primaryModBit;
      const mDown = wasm.wasm_encode_key_frame(modCode, true, modBit, localOs, remoteOs, false);
      const kDown = wasm.wasm_encode_key_frame(keyMap[name], true, modBit, localOs, remoteOs, false);
      const kUp = wasm.wasm_encode_key_frame(keyMap[name], false, modBit, localOs, remoteOs, false);
      const mUp = wasm.wasm_encode_key_frame(modCode, false, 0, localOs, remoteOs, false);
      for (const f of [mDown, kDown, kUp, mUp]) if (f) transport.sendControlBytes(f);
    }
  }

  /**
   * 将显式文本同步至远端剪贴板（供主舞台和独立弹窗复用，跳过重复内容防回环）。
   */
  pushExplicitClipboardText(text) {
    if (this.isViewOnly() || !text || text === this.lastClipHash) return;
    this.lastClipHash = text;
    this.getTransport()?.sendControlMsg({ ClipboardUpdate: { Text: text } });
  }

  /**
   * 同步浏览器文本剪贴板到远端（自动跳过与上次远端同步相同的文本，防止回环）。
   */
  async pushLocalClipboardText() {
    if (this.isViewOnly() || !navigator.clipboard?.readText) return;
    try {
      const text = await navigator.clipboard.readText();
      this.pushExplicitClipboardText(text);
    } catch {}
  }

  /**
   * 带超时兜底的粘贴前剪贴板同步，避免权限弹窗或慢读取阻塞键盘事件。
   */
  async pushLocalClipboardTextWithTimeout(timeoutMs = 150) {
    await Promise.race([
      this.pushLocalClipboardText(),
      new Promise((resolve) => setTimeout(resolve, timeoutMs)),
    ]);
  }

  /**
   * 应用远端发来的 `ClipboardUpdate`（文本或 PNG），记录指纹抑制回环。
   */
  async applyRemoteClipboard(payload) {
    if (!payload) return;
    try {
      if (typeof payload.Text === "string") {
        this.lastClipHash = payload.Text;
        if (navigator.clipboard?.writeText) await navigator.clipboard.writeText(payload.Text);
      } else if (payload.ImagePng && navigator.clipboard?.write && typeof ClipboardItem !== "undefined") {
        const blob = new Blob([new Uint8Array(payload.ImagePng)], { type: "image/png" });
        await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
      }
    } catch {}
  }

  /**
   * 聚焦隐藏 IME 输入框（桌面端进会话/点顶栏按钮后自动回收焦点；移动端按键盘按钮唤起软键盘）。
   */
  focusIme() {
    this.imeInput?.focus({ preventScroll: true });
  }

  /**
   * 停止当前单指惯性滚屏动画循环。
   */
  stopMomentum() {
    if (this.momentumRaf) {
      cancelAnimationFrame(this.momentumRaf);
      this.momentumRaf = 0;
    }
    this.touchVelX = 0;
    this.touchVelY = 0;
  }

  /**
   * 启动帧率无关指数衰减惯性滚轮（`decay = 0.95^(dt * 60)`），输出高精度 `1/120` 滚轮微步。
   */
  startMomentum() {
    if (Math.hypot(this.touchVelX, this.touchVelY) < 0.08) return;
    let lastTs = performance.now();
    const tick = (now) => {
      const dt = Math.min(0.05, Math.max(0.004, (now - lastTs) / 1000));
      lastTs = now;
      const decay = Math.pow(0.95, dt * 60);
      this.touchVelX *= decay;
      this.touchVelY *= decay;
      const transport = this.getTransport();
      if (!transport?.wasm || this.isViewOnly() || Math.hypot(this.touchVelX, this.touchVelY) < 0.04) {
        this.momentumRaf = 0;
        return;
      }
      const dx = Math.round(this.touchVelX * dt * 1000 * 1.4);
      const dy = Math.round(this.touchVelY * dt * 1000 * 1.4);
      if (dx !== 0 || dy !== 0) {
        transport.sendControlBytes(
          transport.wasm.wasm_encode_mouse_wheel(
            Math.max(-1200, Math.min(1200, dx)),
            Math.max(-1200, Math.min(1200, dy)),
            true
          )
        );
      }
      this.momentumRaf = requestAnimationFrame(tick);
    };
    this.momentumRaf = requestAnimationFrame(tick);
  }

  /**
   * 计算当前所有活跃触点的中点屏幕坐标，用于双指平滑滚轮。
   */
  computeTouchMidpoint() {
    let sx = 0;
    let sy = 0;
    for (const p of this.activeTouchPointers.values()) {
      sx += p.x;
      sy += p.y;
    }
    const n = Math.max(1, this.activeTouchPointers.size);
    return { x: sx / n, y: sy / n };
  }

  /**
   * 绑定画布鼠键/触控/拖拽、`window` 级物理键盘与隐藏 IME 哨兵输入事件。
   */
  bindEvents() {
    const sig = { signal: this.ac.signal };
    const canvas = this.canvas;
    const ime = this.imeInput;

    canvas.addEventListener("contextmenu", (e) => e.preventDefault(), sig);

    canvas.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      canvas.setPointerCapture?.(e.pointerId);
      if (e.pointerType !== "touch") ime?.focus({ preventScroll: true });
      if (this.isViewOnly()) return;
      const transport = this.getTransport();
      if (!transport?.wasm) return;

      if (e.pointerType === "touch") {
        this.activeTouchPointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
        if (this.activeTouchPointers.size >= 2) {
          // 第二指介入：立即安全释放单指拖拽并平滑切入双指滚轮，彻底消除坐标跳变
          this.stopMomentum();
          this.releaseAllPressedButtons();
          this.twoFingerScrolling = true;
          const mid = this.computeTouchMidpoint();
          this.twoFingerMidX = mid.x;
          this.twoFingerMidY = mid.y;
          const pt = pointerToUnitCoord({ clientX: mid.x, clientY: mid.y }, canvas);
          this.lastCoord = pt;
          transport.sendDatagramBytes(
            transport.wasm.wasm_encode_mouse_move_dg(this.mouseSeq++, this.getActiveDisplayId(), pt.x, pt.y)
          );
          return;
        }
        this.activeTouchId = e.pointerId;
        this.twoFingerScrolling = false;
        if (this.touchMode === "scroll") {
          this.brakedMomentum = this.momentumRaf !== 0;
          this.stopMomentum();
          this.touchLastX = e.clientX;
          this.touchLastY = e.clientY;
          this.touchLastMoveAt = performance.now();
          this.touchMoved = false;
          const pt = pointerToUnitCoord(e, canvas);
          this.lastCoord = pt;
          transport.sendDatagramBytes(
            transport.wasm.wasm_encode_mouse_move_dg(this.mouseSeq++, this.getActiveDisplayId(), pt.x, pt.y)
          );
          return;
        }
      }

      const pt = pointerToUnitCoord(e, canvas);
      this.lastCoord = pt;
      const btn = e.button >= 0 && e.button <= 4 ? e.button : 0;
      this.pressedButtons.add(btn);
      transport.sendControlBytes(
        transport.wasm.wasm_encode_mouse_button(btn, true, this.getActiveDisplayId(), pt.x, pt.y)
      );
    }, sig);

    canvas.addEventListener("pointermove", (e) => {
      if (this.isViewOnly()) return;
      const transport = this.getTransport();
      if (!transport?.wasm) return;

      if (e.pointerType === "touch") {
        if (!this.activeTouchPointers.has(e.pointerId)) return;
        this.activeTouchPointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
        if (this.twoFingerScrolling) {
          const mid = this.computeTouchMidpoint();
          const dx = mid.x - this.twoFingerMidX;
          const dy = mid.y - this.twoFingerMidY;
          this.twoFingerMidX = mid.x;
          this.twoFingerMidY = mid.y;
          if (Math.abs(dx) > 0.5 || Math.abs(dy) > 0.5) {
            transport.sendControlBytes(
              transport.wasm.wasm_encode_mouse_wheel(
                Math.max(-1200, Math.min(1200, Math.round(dx * 3))),
                Math.max(-1200, Math.min(1200, Math.round(dy * 3))),
                true
              )
            );
          }
          return;
        }
        if (e.pointerId !== this.activeTouchId) return;
        if (this.touchMode === "scroll" && e.buttons > 0) {
          const now = performance.now();
          const dt = Math.max(4, now - this.touchLastMoveAt);
          const dx = e.clientX - this.touchLastX;
          const dy = e.clientY - this.touchLastY;
          if (Math.hypot(dx, dy) > 2) this.touchMoved = true;
          this.touchLastX = e.clientX;
          this.touchLastY = e.clientY;
          this.touchLastMoveAt = now;
          this.touchVelX = dx / dt;
          this.touchVelY = dy / dt;
          transport.sendControlBytes(
            transport.wasm.wasm_encode_mouse_wheel(Math.round(dx * 3), Math.round(dy * 3), true)
          );
          return;
        }
      }

      const pt = pointerToUnitCoord(e, canvas);
      this.lastCoord = pt;
      transport.sendDatagramBytes(
        transport.wasm.wasm_encode_mouse_move_dg(this.mouseSeq++, this.getActiveDisplayId(), pt.x, pt.y)
      );
    }, sig);

    const endPointer = (e, isCancel) => {
      const transport = this.getTransport();
      const pt = pointerToUnitCoord(e, canvas);
      this.lastCoord = pt;
      if (e.pointerType === "touch") {
        this.activeTouchPointers.delete(e.pointerId);
        if (this.twoFingerScrolling) {
          if (this.activeTouchPointers.size === 0) {
            this.twoFingerScrolling = false;
            this.activeTouchId = null;
          }
          return;
        }
        if (e.pointerId !== this.activeTouchId) return;
        this.activeTouchId = null;
        if (this.touchMode === "scroll") {
          if (!isCancel && !this.isViewOnly() && transport?.wasm) {
            if (this.touchMoved) {
              if (performance.now() - this.touchLastMoveAt <= 68) this.startMomentum();
            } else if (!this.brakedMomentum) {
              const disp = this.getActiveDisplayId();
              transport.sendControlBytes(transport.wasm.wasm_encode_mouse_button(0, true, disp, pt.x, pt.y));
              transport.sendControlBytes(transport.wasm.wasm_encode_mouse_button(0, false, disp, pt.x, pt.y));
            }
          }
          this.brakedMomentum = false;
          return;
        }
      }

      if (isCancel) {
        this.releaseAllPressedButtons(pt);
        return;
      }
      const btn = e.button >= 0 && e.button <= 4 ? e.button : 0;
      if (!this.pressedButtons.delete(btn)) return;
      if (transport?.wasm && !transport.closed) {
        transport.sendControlBytes(
          transport.wasm.wasm_encode_mouse_button(btn, false, this.getActiveDisplayId(), pt.x, pt.y)
        );
      }
    };
    canvas.addEventListener("pointerup", (e) => endPointer(e, false), sig);
    canvas.addEventListener("pointercancel", (e) => endPointer(e, true), sig);

    canvas.addEventListener("wheel", (e) => {
      e.preventDefault();
      if (this.isViewOnly()) return;
      const transport = this.getTransport();
      if (!transport?.wasm) return;
      const scale = e.deltaMode === 1 ? 40 : 1.5;
      const dx = Math.max(-1200, Math.min(1200, Math.round(-e.deltaX * scale)));
      const dy = Math.max(-1200, Math.min(1200, Math.round(-e.deltaY * scale)));
      if (dx !== 0 || dy !== 0) transport.sendControlBytes(transport.wasm.wasm_encode_mouse_wheel(dx, dy, true));
    }, { passive: false, signal: this.ac.signal });

    canvas.addEventListener("dragover", (e) => {
      if (this.isViewOnly()) return;
      e.preventDefault();
      this.onFileDrop?.("over", null, null);
    }, sig);
    canvas.addEventListener("dragleave", () => this.onFileDrop?.("leave", null, null), sig);
    canvas.addEventListener("drop", (e) => {
      e.preventDefault();
      this.onFileDrop?.("leave", null, null);
      if (this.isViewOnly()) return;
      const pt = pointerToUnitCoord(e, canvas);
      const files = Array.from(e.dataTransfer?.files || []);
      this.onFileDrop?.("drop", files, {
        displayId: this.getActiveDisplayId(),
        xNorm: Math.round(pt.x * 65535),
        yNorm: Math.round(pt.y * 65535),
      });
    }, sig);

    // 物理键盘捕获提升至 window：仅当会话激活且焦点不在本地其他输入框时生效，彻底消除点顶栏后全键盘失灵
    const onKey = (e, pressed) => {
      if (this.isSessionActive && !this.isSessionActive()) return;
      if (isEditableLocalControl(document.activeElement, ime)) return;
      if (this.isComposing || e.isComposing || e.keyCode === 229 || !e.code) return;
      if (pressed && e.ctrlKey && e.altKey) {
        if (["KeyF", "KeyH", "KeyM", "ArrowLeft", "ArrowRight"].includes(e.code)) {
          e.preventDefault();
          this.releaseAllModifiers();
          this.onLocalShortcut?.(e.code);
          return;
        }
      }
      if (this.isViewOnly()) return;
      const transport = this.getTransport();
      if (!transport?.wasm) return;
      const mods = buildModifierBits(e, this.latchedMods);
      const frame = transport.wasm.wasm_encode_key_frame(
        e.code,
        pressed,
        mods,
        this.getLocalOs(),
        this.getRemoteOs(),
        this.shouldSwapCtrlCmd()
      );
      if (!frame) return;
      e.preventDefault();
      if (pressed) this.lastPhysicalKeyAt = performance.now();
      if (this.pasteSyncInFlight) {
        this.pendingPasteQueue.push(frame);
        return;
      }
      if (pressed && (e.ctrlKey || e.metaKey) && e.code === "KeyV") {
        this.pasteSyncInFlight = true;
        this.pendingPasteQueue = [];
        this.pushLocalClipboardTextWithTimeout(150).finally(() => {
          this.pasteSyncInFlight = false;
          if (!this.isViewOnly() && !transport.closed) {
            transport.sendControlBytes(frame);
            for (const queued of this.pendingPasteQueue) transport.sendControlBytes(queued);
          }
          this.pendingPasteQueue = [];
        });
        return;
      }
      transport.sendControlBytes(frame);
    };
    window.addEventListener("keydown", (e) => onKey(e, true), sig);
    window.addEventListener("keyup", (e) => onKey(e, false), sig);

    // 隐藏 IME 代理：同时支持中文组词整句提交与 Android/iOS 软键盘 `keyCode===229` 英文/数字/符号/退格
    bindImeSentinelInput({
      ime,
      isDisabled: () => this.isViewOnly(),
      wasPhysicalKeyConsumed: () => performance.now() - this.lastPhysicalKeyAt < 35,
      onComposingChange: (v) => { this.isComposing = v; },
      onText: (text) => {
        const transport = this.getTransport();
        if (transport?.wasm && !transport.closed) {
          transport.sendControlBytes(transport.wasm.wasm_encode_unicode_text(text));
        }
      },
      onBackspace: () => { this.sendQuickShortcut("backspace"); },
      signal: this.ac.signal,
    });

    window.addEventListener("blur", () => this.releaseAllModifiers(), sig);
  }

  /**
   * 解绑全部 DOM 监听并停止惯性滚动。
   */
  destroy() {
    this.stopMomentum();
    this.ac.abort();
  }
}

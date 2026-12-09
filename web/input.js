// @author kongweiguang
// 远程输入、中文 IME `compositionend` 整句提交、剪贴板同步与移动端单指惯性滚屏引擎。
//
// 铁律（对齐 code/nndesk/design.md §5）：
// - 高频鼠标移动走 Plane 1 Datagram（11B 定长），按键/鼠标按下抬起/滚轮/IME 文本走 Plane 0 可靠流；
// - 失焦、切标签页、关闭会话或切换观看模式时无条件发送 `ReleaseAllModifiers` 杜绝卡键；
// - 手机端单指惯性滚屏采用帧率无关指数衰减 `0.95^(dt * 60)` 与首毫秒急停防误触。

const MOD_SHIFT = 1 << 0;
const MOD_CTRL = 1 << 1;
const MOD_ALT = 1 << 2;
const MOD_META = 1 << 3;

/**
 * 计算 canvas `object-fit: contain` 内部真实视频画面矩形，防止黑边区域坐标漂移。
 */
export function getContainedCanvasRect(canvas) {
  const rect = canvas.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) {
    return { left: rect.left, top: rect.top, width: 0, height: 0 };
  }
  const cw = canvas.width;
  const ch = canvas.height;
  if (!cw || !ch) {
    return { left: rect.left, top: rect.top, width: rect.width, height: rect.height };
  }
  const scale = Math.min(rect.width / cw, rect.height / ch);
  const drawW = cw * scale;
  const drawH = ch * scale;
  return {
    left: rect.left + (rect.width - drawW) / 2,
    top: rect.top + (rect.height - drawH) / 2,
    width: drawW,
    height: drawH,
  };
}

/**
 * 将指针事件坐标转换为 `[0.0, 1.0]` 归一化坐标，安全夹紧至画布内。
 */
export function pointerToUnitCoord(ev, canvas) {
  const box = getContainedCanvasRect(canvas);
  if (box.width <= 0 || box.height <= 0) return { x: 0.5, y: 0.5 };
  return {
    x: Math.max(0, Math.min(1, (ev.clientX - box.left) / box.width)),
    y: Math.max(0, Math.min(1, (ev.clientY - box.top) / box.height)),
  };
}

/**
 * 从 DOM 事件构造协议 `ModifierFlags` 位图（叠加移动端快捷栏锁定修饰键）。
 */
export function buildModifierBits(ev, latchedMods = 0) {
  let m = latchedMods;
  if (ev.shiftKey) m |= MOD_SHIFT;
  if (ev.ctrlKey) m |= MOD_CTRL;
  if (ev.altKey) m |= MOD_ALT;
  if (ev.metaKey) m |= MOD_META;
  return m;
}

/**
 * 远程会话输入与剪贴板控制器（挂载在主舞台 canvas 与隐藏 IME `<textarea>` 上）。
 */
export class RemoteInputController {
  constructor(opts) {
    Object.assign(this, opts);
    this.mouseSeq = 1;
    this.isComposing = false;
    this.latchedMods = 0;
    this.touchMode = "pointer"; // "pointer" | "scroll"
    this.activeDragButton = null;
    this.lastClipHash = "";
    this.pasteSyncInFlight = false;
    this.pendingPasteKeyUp = null;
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
   * 主动向远端发送 `ReleaseAllModifiers`，并在存在按住的鼠标键时补发抬起，防止卡键/卡拖拽。
   */
  releaseAllModifiers() {
    this.stopMomentum();
    const transport = this.getTransport();
    if (!transport?.wasm || transport.closed) return;
    if (this.activeDragButton !== null) {
      const btn = this.activeDragButton;
      this.activeDragButton = null;
      transport.sendControlBytes(
        transport.wasm.wasm_encode_mouse_button(btn, false, this.getActiveDisplayId(), 0.5, 0.5)
      );
    }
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
        if (navigator.clipboard?.writeText) {
          await navigator.clipboard.writeText(payload.Text);
        }
      } else if (payload.ImagePng && navigator.clipboard?.write && typeof ClipboardItem !== "undefined") {
        const blob = new Blob([new Uint8Array(payload.ImagePng)], { type: "image/png" });
        await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
      }
    } catch {}
  }

  /**
   * 唤起移动端软键盘聚焦隐藏 IME 输入框。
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
   * 绑定画布鼠标、滚轮、触控、拖拽文件、键盘及隐藏中文 IME 事件。
   */
  bindEvents() {
    const sig = { signal: this.ac.signal };
    const canvas = this.canvas;
    const ime = this.imeInput;

    canvas.addEventListener("contextmenu", (e) => e.preventDefault(), sig);

    // 指针按下/移动/抬起（自动兼容桌面鼠标与手机触控单指滚屏）
    canvas.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      canvas.setPointerCapture?.(e.pointerId);
      if (e.pointerType !== "touch") ime?.focus({ preventScroll: true });
      if (this.isViewOnly()) return;

      if (e.pointerType === "touch" && this.touchMode === "scroll") {
        this.brakedMomentum = this.momentumRaf !== 0;
        this.stopMomentum();
        this.touchLastX = e.clientX;
        this.touchLastY = e.clientY;
        this.touchLastMoveAt = performance.now();
        this.touchMoved = false;
        // 起滑前先将远端光标锚定至触点位置，确保滚轮作用在手指所指窗口而非旧光标位置
        const t = this.getTransport();
        if (t?.wasm) {
          const pt = pointerToUnitCoord(e, canvas);
          t.sendDatagramBytes(
            t.wasm.wasm_encode_mouse_move_dg(this.mouseSeq++, this.getActiveDisplayId(), pt.x, pt.y)
          );
        }
        return;
      }

      const transport = this.getTransport();
      if (!transport?.wasm) return;
      const pt = pointerToUnitCoord(e, canvas);
      const btn = e.button === 2 ? 2 : e.button === 1 ? 1 : 0;
      this.activeDragButton = btn;
      transport.sendControlBytes(
        transport.wasm.wasm_encode_mouse_button(btn, true, this.getActiveDisplayId(), pt.x, pt.y)
      );
    }, sig);

    canvas.addEventListener("pointermove", (e) => {
      if (this.isViewOnly()) return;
      const transport = this.getTransport();
      if (!transport?.wasm) return;

      if (e.pointerType === "touch" && this.touchMode === "scroll" && e.buttons > 0) {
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
          transport.wasm.wasm_encode_mouse_wheel(
            Math.round(dx * 3),
            Math.round(dy * 3),
            true
          )
        );
        return;
      }

      const pt = pointerToUnitCoord(e, canvas);
      transport.sendDatagramBytes(
        transport.wasm.wasm_encode_mouse_move_dg(this.mouseSeq++, this.getActiveDisplayId(), pt.x, pt.y)
      );
    }, sig);

    const endPointer = (e) => {
      if (this.isViewOnly()) return;
      const transport = this.getTransport();
      if (!transport?.wasm) return;

      if (e.pointerType === "touch" && this.touchMode === "scroll") {
        if (this.touchMoved) {
          if (performance.now() - this.touchLastMoveAt <= 68) this.startMomentum();
        } else if (!this.brakedMomentum) {
          // 静止状态轻点即左键点击，急停刹住惯性时吞掉点击绝不误触链接
          const pt = pointerToUnitCoord(e, canvas);
          const disp = this.getActiveDisplayId();
          transport.sendControlBytes(transport.wasm.wasm_encode_mouse_button(0, true, disp, pt.x, pt.y));
          transport.sendControlBytes(transport.wasm.wasm_encode_mouse_button(0, false, disp, pt.x, pt.y));
        }
        this.brakedMomentum = false;
        return;
      }

      if (this.activeDragButton === null) return;
      const btn = this.activeDragButton;
      this.activeDragButton = null;
      const pt = pointerToUnitCoord(e, canvas);
      transport.sendControlBytes(
        transport.wasm.wasm_encode_mouse_button(btn, false, this.getActiveDisplayId(), pt.x, pt.y)
      );
    };
    canvas.addEventListener("pointerup", endPointer, sig);
    canvas.addEventListener("pointercancel", endPointer, sig);

    // 鼠标/触控板高精度滚轮
    canvas.addEventListener("wheel", (e) => {
      e.preventDefault();
      if (this.isViewOnly()) return;
      const transport = this.getTransport();
      if (!transport?.wasm) return;
      const scale = e.deltaMode === 1 ? 40 : 1.5;
      const dx = Math.max(-1200, Math.min(1200, Math.round(-e.deltaX * scale)));
      const dy = Math.max(-1200, Math.min(1200, Math.round(-e.deltaY * scale)));
      if (dx !== 0 || dy !== 0) {
        transport.sendControlBytes(transport.wasm.wasm_encode_mouse_wheel(dx, dy, true));
      }
    }, { passive: false, signal: this.ac.signal });

    // 本地大文件直接拖放进浏览器画布 → 计算归一化落点触发 64 KiB 流式上传
    canvas.addEventListener("dragover", (e) => {
      e.preventDefault();
      this.onFileDrop?.("over", null, null);
    }, sig);
    canvas.addEventListener("dragleave", () => this.onFileDrop?.("leave", null, null), sig);
    canvas.addEventListener("drop", (e) => {
      e.preventDefault();
      const pt = pointerToUnitCoord(e, canvas);
      const files = Array.from(e.dataTransfer?.files || []);
      this.onFileDrop?.("drop", files, {
        displayId: this.getActiveDisplayId(),
        xNorm: Math.round(pt.x * 65535),
        yNorm: Math.round(pt.y * 65535),
      });
    }, sig);

    // 键盘事件与本地保留快捷键拦截（Ctrl+Alt+F/H/M/←/→）
    const onKey = (e, pressed) => {
      if (this.isComposing || e.isComposing || e.keyCode === 229) return;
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
      // 粘贴前必须先等本地文本剪贴板发出再下发 KeyV，且保序缓冲期间抬起的 KeyV up
      if (pressed && (e.ctrlKey || e.metaKey) && e.code === "KeyV") {
        this.pasteSyncInFlight = true;
        this.pendingPasteKeyUp = null;
        this.pushLocalClipboardTextWithTimeout(150).finally(() => {
          this.pasteSyncInFlight = false;
          if (!this.isViewOnly() && !transport.closed) {
            transport.sendControlBytes(frame);
            if (this.pendingPasteKeyUp) transport.sendControlBytes(this.pendingPasteKeyUp);
          }
          this.pendingPasteKeyUp = null;
        });
        return;
      }
      if (!pressed && e.code === "KeyV" && this.pasteSyncInFlight) {
        this.pendingPasteKeyUp = frame;
        return;
      }
      transport.sendControlBytes(frame);
    };
    const keyTarget = ime || canvas;
    keyTarget.addEventListener("keydown", (e) => onKey(e, true), sig);
    keyTarget.addEventListener("keyup", (e) => onKey(e, false), sig);

    // 中文输入法 `compositionend` 整句提交（通过 `ReliableInputEvent::UnicodeText` 零丢字直达远端）
    if (ime) {
      ime.addEventListener("compositionstart", () => {
        this.isComposing = true;
      }, sig);
      ime.addEventListener("compositionend", (e) => {
        this.isComposing = false;
        const text = e.data || ime.value;
        ime.value = "";
        if (!text || this.isViewOnly()) return;
        const transport = this.getTransport();
        if (transport?.wasm) {
          transport.sendControlBytes(transport.wasm.wasm_encode_unicode_text(text));
        }
      }, sig);
      ime.addEventListener("input", () => {
        if (!this.isComposing) ime.value = "";
      }, sig);
    }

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

// @author kongweiguang
// 远端光标所有权策略与形状渲染器：现代呈现/状态事件和旧版 Shape/后端推断共用同一套单光标决策，
// 支持按 `shape_id` 有界缓存、超过浏览器 128px 上限时等比缩放热点，并同步至弹出窗与画中画。

const MAX_CSS_CURSOR_DIM = 128;
const MAX_CURSOR_CACHE_ENTRIES = 32;
export const FEAT_CURSOR_PRESENTATION = 1 << 14;

/** 仅用于 u16、尺寸等天然安全的协议字段。 */
function protocolNumber(value, fallback = 0) {
  const number = Number(value);
  return Number.isFinite(number) ? number : fallback;
}

/** u64 比较统一使用 BigInt，避免 MAX_SAFE_INTEGER 附近的序号发生碰撞。 */
function protocolBigInt(value, fallback = 0n) {
  if (value === undefined || value === null || value === "") return fallback;
  try {
    return BigInt(value);
  } catch {
    return fallback;
  }
}

/** BigInt 不能直接作为 Array.sort 的数字返回值，显式返回 -1/0/1。 */
function compareProtocol(a, b) {
  return a === b ? 0 : a < b ? -1 : 1;
}

/** 返回规范十进制 shape_id；"0"、""、0 及无效值均表示没有可缓存形状。 */
export function normalizeShapeId(value) {
  if (value === undefined || value === null) return null;
  if (typeof value === "string" && value.trim() === "") return null;
  try {
    const id = BigInt(value);
    return id > 0n ? id.toString() : null;
  } catch {
    return null;
  }
}

/** 安全读取 u64 特性位，避免 Number/BigInt 混用抛错。 */
function supportsCursorPresentation(featureBits) {
  return (protocolBigInt(featureBits) & BigInt(FEAT_CURSOR_PRESENTATION)) !== 0n;
}

/**
 * 与领域层 `CursorBackendCapabilities::legacy_capture_mode_for_backend` 保持一致。
 * 未知标签返回 `null`，不得擅自获得内嵌或独立形状能力。
 */
export function legacyCaptureModeForBackend(label) {
  switch (String(label ?? "").trim()) {
    case "SCK":
    case "PipeWire":
      return "Embedded";
    case "DXGI":
    case "X11":
      return "Separate";
    case "GDI":
    case "Stub":
      return "Excluded";
    default:
      return null;
  }
}

/** 只允许策略产生的 `none`、`auto` 或自定义 `url(...)`，旧 `default` 统一归一为 `auto`。 */
export function normalizeCursorCss(css) {
  if (css === "none" || css === "auto") return css;
  if (typeof css === "string" && css.trim().startsWith("url(")) return css.trim();
  return "auto";
}

/** 只修改远端视频 canvas 的行内光标，并返回实际生效值供跨窗同步。 */
export function applyCursorToCanvas(canvas, css) {
  const effective = normalizeCursorCss(css);
  if (canvas?.style) canvas.style.cursor = effective;
  return effective;
}

/** 从规范化事件或原生 serde Scope 中读取显示器及绑定代次。 */
function cursorScopeIdentity(update) {
  const display = update?.stream?.Display;
  const directDisplay = update?.display_id;
  const displayId = directDisplay !== undefined && directDisplay !== null
    ? protocolNumber(directDisplay, -1)
    : display?.display_id !== undefined
      ? protocolNumber(display.display_id, -1)
      : null;
  const directGeneration = update?.binding_generation;
  const generation = protocolBigInt(
    directGeneration !== undefined && directGeneration !== null
      ? directGeneration
      : display?.binding_generation
  );
  return { displayId, generation };
}

/** 校验并规范化现代 CursorBitmap 或旧版 CursorShape，拒绝畸形像素长度。 */
function normalizedShape(update) {
  const bitmap = update?.shape ?? update?.active_shape ??
    (update?.width !== undefined ? update : null);
  if (!bitmap || typeof bitmap !== "object") return null;
  const width = protocolNumber(bitmap.width, -1);
  const height = protocolNumber(bitmap.height, -1);
  const pixels = bitmap.rgba_pixels ?? bitmap.rgbaPixels;
  if (width <= 0 || height <= 0 || !pixels || pixels.length !== width * height * 4) return null;
  const shapeId = normalizeShapeId(update?.shape_id ?? bitmap.shape_id);
  if (shapeId === null) return null;
  return {
    shape_id: shapeId,
    visible: update?.visible !== false,
    width,
    height,
    hotspot_x: Math.max(0, protocolNumber(bitmap.hotspot_x)),
    hotspot_y: Math.max(0, protocolNumber(bitmap.hotspot_y)),
    rgba_pixels: pixels,
  };
}

/**
 * 将 `CursorShapeUpdate` 转为可用于 `canvas.style.cursor` 的 CSS 字符串。
 *
 * 设计原因：浏览器 CSS `cursor: url(...) x y, auto` 超过 128×128 会被静默忽略，
 * 因此对高 DPI 大光标自动等比缩放像素与热点，并复用离屏画布减少 GC 抖动。
 */
export class RemoteCursorRenderer {
  constructor() {
    this.cache = new Map();
    this.srcCanvas = null;
    this.srcCtx = null;
    this.scaledCanvas = null;
    this.scaledCtx = null;
    this.lastCss = "auto";
  }

  /**
   * 依据远端 `CursorShapeUpdate` 计算 CSS `cursor` 值（内置 `shape_id` 缓存）。
   */
  toCssCursor(shape) {
    if (!shape || typeof shape !== "object") return "auto";
    if (shape.visible === false) {
      this.lastCss = "none";
      return this.lastCss;
    }
    const w = Number(shape.width) || 0;
    const h = Number(shape.height) || 0;
    const pixels = shape.rgba_pixels;
    if (w <= 0 || h <= 0 || !pixels || pixels.length !== w * h * 4) {
      this.lastCss = "auto";
      return this.lastCss;
    }

    const shapeId = normalizeShapeId(shape.shape_id);
    const cacheKey = shapeId === null
      ? null
      : `${shapeId}:${w}x${h}:${shape.hotspot_x},${shape.hotspot_y}`;
    const hit = cacheKey === null ? null : this.cache.get(cacheKey);
    if (hit) {
      this.cache.delete(cacheKey);
      this.cache.set(cacheKey, hit);
      this.lastCss = hit;
      return hit;
    }

    if (typeof document === "undefined") {
      this.lastCss = "auto";
      return this.lastCss;
    }
    if (!this.srcCanvas) {
      this.srcCanvas = document.createElement("canvas");
      this.srcCtx = this.srcCanvas.getContext("2d");
    }
    if (!this.srcCtx) {
      this.lastCss = "auto";
      return this.lastCss;
    }

    this.srcCanvas.width = w;
    this.srcCanvas.height = h;
    const rgba = pixels instanceof Uint8ClampedArray ? pixels : new Uint8ClampedArray(pixels);
    this.srcCtx.putImageData(new ImageData(rgba, w, h), 0, 0);

    let outCanvas = this.srcCanvas;
    let hx = Math.max(0, Math.min(w - 1, Number(shape.hotspot_x) || 0));
    let hy = Math.max(0, Math.min(h - 1, Number(shape.hotspot_y) || 0));

    if (w > MAX_CSS_CURSOR_DIM || h > MAX_CSS_CURSOR_DIM) {
      const scale = Math.min(MAX_CSS_CURSOR_DIM / w, MAX_CSS_CURSOR_DIM / h);
      const sw = Math.max(1, Math.round(w * scale));
      const sh = Math.max(1, Math.round(h * scale));
      if (!this.scaledCanvas) {
        this.scaledCanvas = document.createElement("canvas");
        this.scaledCtx = this.scaledCanvas.getContext("2d");
      }
      if (this.scaledCtx) {
        this.scaledCanvas.width = sw;
        this.scaledCanvas.height = sh;
        this.scaledCtx.clearRect(0, 0, sw, sh);
        this.scaledCtx.drawImage(this.srcCanvas, 0, 0, sw, sh);
        outCanvas = this.scaledCanvas;
        hx = Math.max(0, Math.min(sw - 1, Math.round(hx * scale)));
        hy = Math.max(0, Math.min(sh - 1, Math.round(hy * scale)));
      }
    }

    const dataUrl = outCanvas.toDataURL("image/png");
    const css = `url("${dataUrl}") ${hx} ${hy}, auto`;
    if (cacheKey !== null) {
      this.cache.set(cacheKey, css);
      if (this.cache.size > MAX_CURSOR_CACHE_ENTRIES) {
        const oldest = this.cache.keys().next().value;
        if (oldest !== undefined) this.cache.delete(oldest);
      }
    }
    this.lastCss = css;
    return css;
  }

  /**
   * 清理缓存与画布引用，会话结束时还原默认指针。
   */
  reset(canvas) {
    this.cache.clear();
    this.srcCanvas = null;
    this.srcCtx = null;
    this.scaledCanvas = null;
    this.scaledCtx = null;
    this.lastCss = "auto";
    if (canvas) canvas.style.cursor = "";
  }
}

/**
 * 单连接、单活跃显示器的光标所有权状态机。
 *
 * 设计原因：内嵌视频、原生指针和自定义形状必须互斥；现代事件按 Scope/epoch/sequence
 * 隔离，旧版事件只在未协商现代能力时生效，切屏与重连则清空所有可能产生幽灵光标的状态。
 */
export class CursorOwnershipPolicy {
  constructor(renderer = new RemoteCursorRenderer()) {
    this.renderer = renderer;
    this.activeDisplayId = 0;
    this.peerKey = null;
    this.presentationSupported = false;
    this.legacyCaptureMode = null;
    this.configured = false;
    this.pendingMessages = [];
    this.lastPresentedFrameSeq = 0n;
    this.clearStream();
  }

  /** 清空当前流状态，保留连接级能力；形状缓存不允许跨显示器或绑定代次复用。 */
  clearStream() {
    this.captureMode = this.presentationSupported ? null : this.legacyCaptureMode;
    this.effectiveMode = null;
    this.visible = null;
    this.activeShapeId = null;
    this.shapes = new Map();
    this.scopeKey = null;
    this.bindingGeneration = 0n;
    this.epoch = null;
    this.stateEpoch = null;
    this.sequence = null;
    this.pendingStates = [];
    this.pendingPresentations = [];
    // 帧边界由 reset/resetForDisplay/新 binding 显式重置，首次 Scope 可保留已呈现帧。
  }

  /** 重连时清空能力、流状态、位图与 CSS 缓存，并恢复主画布浏览器默认指针。 */
  reset(canvas = null) {
    this.activeDisplayId = 0;
    this.peerKey = null;
    this.presentationSupported = false;
    this.legacyCaptureMode = null;
    this.configured = false;
    this.pendingMessages = [];
    this.lastPresentedFrameSeq = 0n;
    this.clearStream();
    this.renderer.reset(canvas);
  }

  /**
   * 应用握手或运行期 PeerCapabilitiesExt；现代能力明确存在时禁用旧后端猜测。
   */
  setPeerCapabilities(ext, options = {}, canvas = null) {
    const displayId = protocolNumber(options.displayId, this.activeDisplayId);
    const supported = options.presentationSupported
      ?? ext?.cursor_presentation_supported
      ?? supportsCursorPresentation(ext?.feature_bits);
    const label = ext?.capture_backend_label ?? ext?.capture_backend ?? "";
    const legacyMode = options.legacyCaptureMode !== undefined
      ? options.legacyCaptureMode
      : ext?.legacy_capture_mode !== undefined
        ? ext.legacy_capture_mode
        : supported ? null : legacyCaptureModeForBackend(label);
    const peerKey = JSON.stringify([supported, label, legacyMode]);
    if (this.configured && peerKey === this.peerKey && displayId === this.activeDisplayId) {
      return this.effectiveCss();
    }

    this.activeDisplayId = displayId;
    this.peerKey = peerKey;
    this.presentationSupported = Boolean(supported);
    this.legacyCaptureMode = this.presentationSupported ? null : legacyMode;
    // 首次 bootstrap 保留连接期间已呈现的帧；运行期能力变化重新建立帧边界。
    if (this.configured) this.lastPresentedFrameSeq = 0n;
    this.clearStream();
    this.renderer.reset(canvas);
    const flushPending = !this.configured;
    this.configured = true;
    if (flushPending && this.pendingMessages.length > 0) {
      const pending = this.pendingMessages;
      this.pendingMessages = [];
      for (const msg of pending) this.handleCursorMessage(msg, displayId, canvas);
    }
    return this.effectiveCss();
  }

  /** 切屏时保留连接能力但清空旧显示器的呈现、可见性、epoch 和全部形状缓存。 */
  resetForDisplay(displayId, canvas = null) {
    this.activeDisplayId = protocolNumber(displayId, this.activeDisplayId);
    this.lastPresentedFrameSeq = 0n;
    this.clearStream();
    this.renderer.reset(canvas);
    return this.effectiveCss();
  }

  /** 校验显示器 Scope 和绑定代次；低代次或跨显示器事件不得修改当前状态。 */
  prepareScope(update) {
    const { displayId, generation } = cursorScopeIdentity(update);
    if (displayId === null || displayId !== this.activeDisplayId) return false;
    if (this.scopeKey !== null && generation < this.bindingGeneration) return false;
    const scopeKey = `Display:${displayId}:${generation.toString()}`;
    if (this.scopeKey !== null && generation === this.bindingGeneration && scopeKey !== this.scopeKey) {
      return false;
    }
    if (scopeKey !== this.scopeKey) {
      const hadScope = this.scopeKey !== null;
      this.clearStream();
      // 首个 Scope 承接连接期间的帧；重绑则必须从帧 0 重新建立边界。
      if (hadScope) this.lastPresentedFrameSeq = 0n;
      this.scopeKey = scopeKey;
      this.bindingGeneration = generation;
      this.renderer.reset();
    }
    return true;
  }

  /**
   * 排队现代呈现迁移，并立即提交所有已经到达帧边界的最高 epoch。
   * 未到 `effective_from_frame_seq` 的迁移绝不能提前改变当前光标所有权。
   */
  onPresentation(update) {
    if (!this.prepareScope(update)) return this.effectiveCss();
    const epoch = protocolBigInt(update.epoch);
    if (this.epoch !== null && epoch <= this.epoch) return this.effectiveCss();
    const transition = {
      update,
      epoch,
      effectiveFromFrameSeq: protocolBigInt(update.effective_from_frame_seq),
    };
    const existing = this.pendingPresentations.findIndex((pending) => pending.epoch === epoch);
    if (existing >= 0) this.pendingPresentations[existing] = transition;
    else this.pendingPresentations.push(transition);
    this.pendingPresentations.sort((a, b) =>
      compareProtocol(a.epoch, b.epoch) ||
      compareProtocol(a.effectiveFromFrameSeq, b.effectiveFromFrameSeq)
    );
    if (this.pendingPresentations.length > 64) {
      this.pendingPresentations.splice(0, this.pendingPresentations.length - 64);
    }
    return this.drainPresentations();
  }

  /** 提交当前帧已满足的最高 epoch，丢弃被它取代的旧迁移，未来迁移继续排队。 */
  drainPresentations() {
    const eligible = this.pendingPresentations.filter((pending) =>
      pending.effectiveFromFrameSeq <= this.lastPresentedFrameSeq
    );
    if (eligible.length === 0) return this.effectiveCss();
    let next = eligible[0];
    for (const candidate of eligible.slice(1)) {
      if (candidate.epoch > next.epoch) next = candidate;
    }
    this.commitPresentation(next);
    this.pendingPresentations = this.pendingPresentations.filter((pending) =>
      pending.epoch > next.epoch
    );
    return this.effectiveCss();
  }

  /** 将已到帧边界的迁移写入确认状态，并重放同一 epoch 的状态增量。 */
  commitPresentation(transition) {
    const { update, epoch } = transition;
    if (this.epoch === null || epoch > this.epoch) {
      this.visible = null;
      this.activeShapeId = null;
      this.stateEpoch = null;
      this.sequence = null;
    }
    this.epoch = epoch;
    this.captureMode = update.capture_mode
      ?? (update.embedded === true ? "Embedded" : this.captureMode);
    this.effectiveMode = update.effective_mode ?? (
      this.captureMode === "Embedded" ? "EmbeddedVideo"
        : this.captureMode === "Separate" ? "LocalOverlay"
          : this.captureMode === "Excluded" ? "NativeLocal" : null
    );
    this.flushPendingStates();
  }

  /** WebCodecs 每呈现一帧调用；帧序号使用线缆 u64 的字符串/BigInt，绝不经 Number 中转。 */
  onFramePresented(frameSeq) {
    if (frameSeq === undefined || frameSeq === null || frameSeq === "") {
      return this.effectiveCss();
    }
    const presented = protocolBigInt(frameSeq);
    if (presented > this.lastPresentedFrameSeq) this.lastPresentedFrameSeq = presented;
    return this.drainPresentations();
  }

  /** 应用现代可见性/位置/形状增量；未确认或未来 epoch 先缓存。 */
  onState(update) {
    if (!this.prepareScope(update)) return this.effectiveCss();
    const epoch = protocolBigInt(update.epoch);
    if (this.epoch === null || epoch > this.epoch) {
      this.cachePendingState(update);
      return this.effectiveCss();
    }
    if (epoch < this.epoch) return this.effectiveCss();
    return this.applyState(update);
  }

  /** 缓存未来 epoch 增量并去重、排序，有界丢弃最旧项防止畸形主机内存放大。 */
  cachePendingState(update) {
    const epoch = protocolBigInt(update.epoch);
    const sequence = protocolBigInt(update.sequence);
    const existing = this.pendingStates.findIndex((pending) =>
      protocolBigInt(pending.epoch) === epoch && protocolBigInt(pending.sequence) === sequence
    );
    if (existing >= 0) this.pendingStates[existing] = update;
    else this.pendingStates.push(update);
    this.pendingStates.sort((a, b) =>
      compareProtocol(protocolBigInt(a.epoch), protocolBigInt(b.epoch)) ||
      compareProtocol(protocolBigInt(a.sequence), protocolBigInt(b.sequence))
    );
    if (this.pendingStates.length > 64) {
      this.pendingStates.splice(0, this.pendingStates.length - 64);
    }
  }

  /** 呈现迁移确认后，按 sequence 重放同 epoch 的缓存增量，更高 epoch 继续等待。 */
  flushPendingStates() {
    if (this.epoch === null) return;
    const ready = this.pendingStates.filter((pending) =>
      protocolBigInt(pending.epoch) === this.epoch
    );
    this.pendingStates = this.pendingStates.filter((pending) =>
      protocolBigInt(pending.epoch) > this.epoch
    );
    for (const update of ready) this.applyState(update);
  }

  /** 提交已确认 epoch 的状态，拒绝旧 epoch 和同 epoch 的乱序或重复 sequence。 */
  applyState(update) {
    const epoch = protocolBigInt(update.epoch);
    const sequence = protocolBigInt(update.sequence);
    if (this.epoch === null || epoch !== this.epoch) return this.effectiveCss();
    if (this.stateEpoch !== null && (
      epoch < this.stateEpoch || (epoch === this.stateEpoch && sequence <= this.sequence)
    )) return this.effectiveCss();
    this.stateEpoch = epoch;
    this.sequence = sequence;
    this.visible = typeof update.visible === "boolean" ? update.visible : null;
    this.activeShapeId = normalizeShapeId(update.shape_id);
    const shape = normalizedShape(update);
    if (shape) {
      this.cacheShape(shape);
    } else if (
      (update.shape !== undefined && update.shape !== null) ||
      (update.active_shape !== undefined && update.active_shape !== null)
    ) {
      // 畸形新位图不能回退成同 ID 的旧位图；position-only（shape=null）仍复用缓存。
      if (this.activeShapeId !== null) this.shapes.delete(this.activeShapeId);
      this.activeShapeId = null;
    }
    return this.effectiveCss();
  }

  /** 旧版 Shape 只服务旧主机；现代主机忽略它，防止两套 Ownership 同时叠加。 */
  onLegacyShape(shape) {
    if (this.presentationSupported) return this.effectiveCss();
    this.captureMode = this.legacyCaptureMode ?? this.captureMode;
    this.effectiveMode ??= this.captureMode === "Embedded" ? "EmbeddedVideo"
      : this.captureMode === "Separate" ? "LocalOverlay"
        : this.captureMode === "Excluded" ? "NativeLocal" : null;
    this.visible = typeof shape?.visible === "boolean" ? shape.visible : null;
    this.activeShapeId = normalizeShapeId(shape?.shape_id);
    const normalized = normalizedShape(shape);
    if (normalized) this.cacheShape(normalized);
    else if (this.activeShapeId !== null) this.shapes.delete(this.activeShapeId);
    return this.effectiveCss();
  }

  /** 分发光标相关控制消息；非光标消息返回 `null`，由 UI 继续原有分派。 */
  handleCursorMessage(msg, displayId = this.activeDisplayId, canvas = null) {
    if (!msg || typeof msg !== "object") return null;
    const cursorMessage = msg.PeerCapabilitiesExt || msg.CursorPresentationChanged ||
      msg.CursorState || msg.CursorShape;
    if (!cursorMessage) return null;
    // QUIC pump 可在 connect() 返回前投递首帧；暂存到 bootstrap 确定显示器和能力后再重放。
    if (!this.configured) {
      this.pendingMessages.push(msg);
      if (this.pendingMessages.length > 32) this.pendingMessages.shift();
      return null;
    }
    if (msg.PeerCapabilitiesExt) {
      return this.setPeerCapabilities(msg.PeerCapabilitiesExt, { displayId }, canvas);
    }
    if (msg.CursorPresentationChanged) return this.onPresentation(msg.CursorPresentationChanged);
    if (msg.CursorState) return this.onState(msg.CursorState);
    return this.onLegacyShape(msg.CursorShape);
  }

  /** 按 shape_id 保存位图，位置-only 增量可复用；超限时优先淘汰非当前形状。 */
  cacheShape(shape) {
    const key = normalizeShapeId(shape.shape_id);
    if (key === null) return;
    if (!this.shapes.has(key) && this.shapes.size >= MAX_CURSOR_CACHE_ENTRIES) {
      const oldest = Array.from(this.shapes.keys()).find((candidate) => candidate !== this.activeShapeId)
        ?? this.shapes.keys().next().value;
      if (oldest !== undefined) this.shapes.delete(oldest);
    }
    this.shapes.set(key, shape);
  }

  /**
   * 计算当前唯一有效 CSS：内嵌/明确隐藏为 `none`，独立形状为自定义 URL，其余为 `auto`。
   * 该值只应设置到远端视频 canvas，不能设置到页面根节点或本地工具栏。
   */
  effectiveCss() {
    // Excluded + NativeLocal 的本地指针是唯一指针；无关的远端不可见观察不得隐藏它。
    const remoteHidden = this.visible === false &&
      (this.captureMode === "Separate" || this.effectiveMode === "Hidden");
    if (
      this.captureMode === "Embedded" ||
      this.effectiveMode === "EmbeddedVideo" ||
      this.effectiveMode === "Hidden" ||
      remoteHidden
    ) return "none";
    if (this.effectiveMode === "NativeLocal" || this.captureMode === "Excluded") return "auto";

    const shape = this.activeShapeId === null ? null : this.shapes.get(this.activeShapeId);
    const separateOverlay = this.captureMode === "Separate" ||
      this.effectiveMode === "LocalOverlay" || this.effectiveMode === "RemoteOverlay";
    if (shape && separateOverlay && this.visible !== false) {
      return normalizeCursorCss(this.renderer.toCssCursor({ ...shape, visible: true }));
    }
    return "auto";
  }
}

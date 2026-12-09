// @author kongweiguang
// 远端硬件光标形状渲染器：将 `ControlMessage::CursorShape` 的 RGBA32 像素转为 CSS 自定义光标，
// 支持按 `shape_id` 32 槽 LRU 缓存、超过浏览器 128px 上限时等比缩放热点，并同步至弹出窗与画中画。

const MAX_CSS_CURSOR_DIM = 128;
const MAX_CURSOR_CACHE_ENTRIES = 32;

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
    if (!shape.visible) {
      this.lastCss = "none";
      return this.lastCss;
    }
    const w = Number(shape.width) || 0;
    const h = Number(shape.height) || 0;
    const pixels = shape.rgba_pixels;
    if (w <= 0 || h <= 0 || !pixels || pixels.length !== w * h * 4) {
      this.lastCss = "default";
      return this.lastCss;
    }

    const cacheKey = `${shape.shape_id}:${w}x${h}:${shape.hotspot_x},${shape.hotspot_y}`;
    const hit = this.cache.get(cacheKey);
    if (hit) {
      this.cache.delete(cacheKey);
      this.cache.set(cacheKey, hit);
      this.lastCss = hit;
      return hit;
    }

    if (typeof document === "undefined") return "default";
    if (!this.srcCanvas) {
      this.srcCanvas = document.createElement("canvas");
      this.srcCtx = this.srcCanvas.getContext("2d");
    }
    if (!this.srcCtx) return "default";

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
    this.cache.set(cacheKey, css);
    if (this.cache.size > MAX_CURSOR_CACHE_ENTRIES) {
      const oldest = this.cache.keys().next().value;
      if (oldest !== undefined) this.cache.delete(oldest);
    }
    this.lastCss = css;
    return css;
  }

  /**
   * 清理缓存与画布引用，会话结束时还原默认指针。
   */
  reset(canvas) {
    this.cache.clear();
    this.lastCss = "auto";
    if (canvas) canvas.style.cursor = "";
  }
}

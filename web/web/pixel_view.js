// @author kongweiguang
// 仅改变本地画布的呈现尺寸，不请求新分辨率，不改变远端桌面或输入权限。

/** 一个解码像素对应一个本地物理像素。未收到视频尺寸时继续自适应。 */
export function nativeCanvasSize(width, height, dpr) {
  if (!(width > 0 && height > 0)) return null;
  const ratio = Number.isFinite(dpr) && dpr > 0 ? dpr : 1;
  return {width: width / ratio, height: height / ratio};
}

/** 以整数滚动位置居中，较小的画布通过 CSS 自动边距居中。 */
export function centeredScroll(image, viewport) {
  return Math.max(0, Math.round((image - viewport) / 2));
}

/** 在原主画布外围平移，保留鼠标命中、触屏和拖放的同一坐标系。 */
export function installPixelView(get, closePopovers, canControl) {
  const viewport = get("pixel-viewport");
  const canvas = get("remote-canvas");
  const menu = get("menu-native-pixels");
  const tag = get("menu-native-tag");
  const pan = get("pixel-pan");
  const tools = get("pixel-tools");
  const fit = get("pixel-fit");
  // 页面与资源更新不同步、或内嵌浏览器缺少观察器时，保留默认自适应视图。
  if (!viewport || !canvas || !menu || !tag || !pan || !tools || !fit
      || typeof MutationObserver !== "function" || typeof ResizeObserver !== "function") {
    if (menu) menu.hidden = true;
    if (tools) tools.hidden = true;
    return null;
  }
  let enabled = false, drag = null, size = null, density = null;

  /** 第一次切换、编码尺寸变化或显示器密度变化时重新居中。 */
  function center() {
    viewport.scrollLeft = centeredScroll(viewport.scrollWidth, viewport.clientWidth);
    viewport.scrollTop = centeredScroll(viewport.scrollHeight, viewport.clientHeight);
  }

  /** 仅监听尺寸变化，绘制每帧时无需反复读取布局。 */
  function layout() {
    if (!enabled) return;
    const next = nativeCanvasSize(canvas.width, canvas.height, window.devicePixelRatio);
    if (!next) {
      pan.hidden = true;
      drag = size = null;
      canvas.style.removeProperty("width");
      canvas.style.removeProperty("height");
      return;
    }
    const changed = next.width !== size?.width || next.height !== size?.height;
    if (changed) {
      size = next;
      canvas.style.width = size.width + "px";
      canvas.style.height = size.height + "px";
      center();
    }
    pan.hidden = viewport.scrollWidth <= viewport.clientWidth && viewport.scrollHeight <= viewport.clientHeight;
  }

  /** 跨外接屏移动窗口时 DPR 可能变化，且未必发生窗口缩放。 */
  function watchDensity() {
    density?.removeEventListener?.("change", watchDensity);
    if (!enabled) return;
    density = window.matchMedia?.("(resolution: " + window.devicePixelRatio + "dppx)");
    density?.addEventListener?.("change", watchDensity);
    layout();
  }
  const frames = new MutationObserver(layout);
  const bounds = new ResizeObserver(layout);

  /** 退出或更换主机时恢复自适应，避免把前一个画面的平移状态带入新会话。 */
  function setEnabled(value) {
    if (enabled === value) return;
    enabled = value;
    viewport.classList.toggle("native-pixels", enabled);
    menu.setAttribute("aria-pressed", String(enabled));
    tag.textContent = enabled ? "开" : "关";
    tag.classList.toggle("on", enabled);
    tools.hidden = !enabled;
    if (enabled) {
      frames.observe(canvas, {attributes:true, attributeFilter:["width", "height"]});
      bounds.observe(viewport);
      watchDensity();
    } else {
      frames.disconnect();
      bounds.disconnect();
      density?.removeEventListener?.("change", watchDensity);
      density = size = drag = null;
      canvas.style.removeProperty("width");
      canvas.style.removeProperty("height");
      viewport.scrollLeft = viewport.scrollTop = 0;
    }
  }
  menu.onclick = () => { closePopovers(); setEnabled(!enabled); };
  fit.onclick = () => setEnabled(false);

  // 拖动手柄与主画布是兄弟元素，此处的手势不会落到被控机。
  pan.onpointerdown = (e) => {
    if (!enabled || pan.hidden || e.button !== 0 || drag) return;
    e.preventDefault();
    pan.setPointerCapture(e.pointerId);
    drag = {id:e.pointerId, x:e.clientX, y:e.clientY, left:viewport.scrollLeft, top:viewport.scrollTop};
  };
  pan.onpointermove = (e) => {
    if (drag?.id !== e.pointerId) return;
    viewport.scrollLeft = drag.left + (e.clientX - drag.x) * viewport.scrollWidth / Math.max(1, viewport.clientWidth);
    viewport.scrollTop = drag.top + (e.clientY - drag.y) * viewport.scrollHeight / Math.max(1, viewport.clientHeight);
  };
  // 部分浏览器在窗口切换或触控取消时不会再补发 lostpointercapture。
  const endDrag = (e) => {
    if (drag?.id === e.pointerId) drag = null;
  };
  pan.onpointerup = pan.onpointercancel = pan.onlostpointercapture = endDrag;
  pan.ondblclick = center;
  // 仅看模式没有远程滚轮操作，允许触控板在本地滚动。操控模式下保留原来的远程滚动。
  viewport.addEventListener("wheel", e => {
    if (enabled && !canControl()) e.stopPropagation();
  }, {capture:true, passive:true});
  return {reset: () => setEnabled(false)};
}

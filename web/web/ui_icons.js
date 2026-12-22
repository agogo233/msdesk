// @author kongweiguang
// nnDesk Web 共享 SVG 几何图标、原创 OS 设备徽标与诚实剪贴板写入工具：
// 严格对齐桌面端 Apple HIG 视觉语言（Windows 蓝四宫格 / macOS 极简显示器 / Linux 暖橙终端），
// 所有图标通过安全 SVG 字符串或 DOM 节点构建，不引入外部图标字体依赖。

const SVG_NS = "http://www.w3.org/2000/svg";

/**
 * 规范化操作系统标识为 `windows` / `macos` / `linux`。
 */
export function normalizeDeviceOs(os) {
  const s = String(os || "").trim().toLowerCase();
  if (s.includes("mac") || s.includes("darwin") || s.includes("ios")) return "macos";
  if (s.startsWith("win") || s.includes("windows")) return "windows";
  return "linux";
}

/**
 * 将操作系统标识格式化为易读展示名。
 */
export function formatOsName(os) {
  const kind = normalizeDeviceOs(os);
  if (kind === "windows") return "Windows";
  if (kind === "macos") return "macOS";
  return "Linux";
}

/**
 * 创建原创几何 OS 设备图标元素（`size = "sm"` 供侧栏 20px、`size = "lg"` 供指挥卡 44px）。
 * 离线状态统一降饱和灰，1:1 对齐桌面端 `console-light.png` / `console-dark.png`。
 */
export function createOsBadgeElement(os, online = true, size = "sm") {
  const kind = normalizeDeviceOs(os);
  const badge = document.createElement("span");
  badge.className = `os-badge os-${kind} os-${size}${online ? "" : " offline"}`;
  badge.setAttribute("aria-hidden", "true");

  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("fill", "none");

  if (kind === "windows") {
    for (const [x, y] of [
      [4.5, 4.5],
      [13, 4.5],
      [4.5, 13],
      [13, 13],
    ]) {
      const r = document.createElementNS(SVG_NS, "rect");
      r.setAttribute("x", String(x));
      r.setAttribute("y", String(y));
      r.setAttribute("width", "6.5");
      r.setAttribute("height", "6.5");
      r.setAttribute("rx", "1.4");
      r.setAttribute("fill", "currentColor");
      svg.appendChild(r);
    }
  } else if (kind === "macos") {
    const screen = document.createElementNS(SVG_NS, "rect");
    screen.setAttribute("x", "3.5");
    screen.setAttribute("y", "4.5");
    screen.setAttribute("width", "17");
    screen.setAttribute("height", "11.5");
    screen.setAttribute("rx", "2");
    screen.setAttribute("stroke", "currentColor");
    screen.setAttribute("stroke-width", "1.9");
    const stand = document.createElementNS(SVG_NS, "path");
    stand.setAttribute("d", "M9.5 19.5h5M12 16v3.5");
    stand.setAttribute("stroke", "currentColor");
    stand.setAttribute("stroke-width", "1.9");
    stand.setAttribute("stroke-linecap", "round");
    svg.append(screen, stand);
  } else {
    const prompt = document.createElementNS(SVG_NS, "path");
    prompt.setAttribute("d", "M5.5 8l4.5 4-4.5 4M12.5 16h6");
    prompt.setAttribute("stroke", "currentColor");
    prompt.setAttribute("stroke-width", "2.1");
    prompt.setAttribute("stroke-linecap", "round");
    prompt.setAttribute("stroke-linejoin", "round");
    svg.appendChild(prompt);
  }

  badge.appendChild(svg);
  return badge;
}

/**
 * 诚实写入剪贴板：优先 Clipboard API，非 HTTPS 局域网环境安全回退 `execCommand("copy")`，
 * 仅在浏览器真实确认成功时返回 `true`，绝不吞错伪造成功态。
 */
export async function copyTextSafely(text) {
  const value = String(text ?? "");
  if (!value) return false;
  if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(value);
      return true;
    } catch {}
  }
  if (typeof document === "undefined" || !document.body) return false;
  const ta = document.createElement("textarea");
  ta.value = value;
  ta.setAttribute("readonly", "");
  ta.style.cssText = "position:fixed;left:-9999px;top:0;opacity:0;";
  document.body.appendChild(ta);
  ta.select();
  let ok = false;
  try {
    ok = document.execCommand("copy");
  } catch {
    ok = false;
  } finally {
    document.body.removeChild(ta);
  }
  return ok;
}

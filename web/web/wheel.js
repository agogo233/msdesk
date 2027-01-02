// @author kongweiguang
// 浏览器滚轮增量换算。普通滚轮一格为 120 个协议微步，窗口之间不共享手势余量。

const MAX_STEPS = 1200;
// 对齐被控端 MacHighResWheelAccumulator 的 120 微步 / 12 像素与手势超时。
const STEPS_PER_MAC_PIXEL = 10;
const RESET_MS = 300;
// 仅吸收小数增量反复相加时的舍入误差，例如 0.1 像素 × 400 落在半像素边界。
const PIXEL_EPSILON = 1e-6;

/** 只接受控制中心可选择的倍率，避免非法配置导致滚轮失效。 */
export function macWheelPercent(value) {
  return [25, 50, 75, 100].includes(value) ? value : 75;
}

/** 独立窗口也保留小数，由主控页根据被控系统统一量化。先读模式，避免浏览器切换单位。 */
export function readWheelDelta(event) {
  const mode = event.deltaMode;
  const scale = mode === 1 ? 40 : 1.5;
  return { mode, dx: -event.deltaX * scale, dy: -event.deltaY * scale, shift: Boolean(event.shiftKey) };
}

function clamp(value) {
  return Math.max(-MAX_STEPS, Math.min(MAX_STEPS, value));
}

/** 在累计位移上对称取整，最多保留半个像素的误差，换向不带入上次的余量。 */
function takePixels(axis, delta) {
  if (!delta) return 0;
  const sign = Math.sign(delta);
  if (sign !== axis.sign) {
    axis.sign = sign;
    axis.remainder = 0;
  }
  const total = axis.remainder + Math.abs(delta);
  const steps = Math.round(total / STEPS_PER_MAC_PIXEL + PIXEL_EPSILON) * STEPS_PER_MAC_PIXEL;
  axis.remainder = total - steps;
  return sign * steps;
}

/** 每个输入面各自持有一个累加器。小幅输入不排队，不启动定时器。 */
export class WheelInput {
  constructor(controller) {
    this.controller = controller;
  }

  /** 切屏、失焦或权限变化时丢弃尚不足一个像素的输入。 */
  reset() {
    this.lastAt = undefined;
  }

  /** Windows / Linux 保留已有的逐事件换算，Mac 在同一手势内独立累积两轴。 */
  send({ mode, dx, dy, shift }, now = performance.now()) {
    const controller = this.controller;
    const transport = controller.getTransport();
    if (controller.isViewOnly() || !transport?.wasm || transport.closed) {
      this.reset();
      return;
    }
    if (!Number.isFinite(dx) || !Number.isFinite(dy) || (!dx && !dy)) return;

    if (controller.getRemoteOs() === "macos") {
      const speed = macWheelPercent(controller.getMacWheelPercent?.());
      const display = controller.getActiveDisplayId();
      if (this.lastAt === undefined || now - this.lastAt > RESET_MS ||
          this.mode !== mode || this.speed !== speed || this.shift !== shift || this.display !== display) {
        this.x = {};
        this.y = {};
      }
      this.lastAt = now;
      this.mode = mode;
      this.speed = speed;
      this.shift = shift;
      this.display = display;
      dx = takePixels(this.x, clamp(dx) * speed / 100);
      dy = takePixels(this.y, clamp(dy) * speed / 100);
    } else {
      dx = clamp(Math.round(dx));
      dy = clamp(Math.round(dy));
    }
    if (dx || dy) transport.sendControlBytes(transport.wasm.wasm_encode_mouse_wheel(dx, dy, true));
  }
}

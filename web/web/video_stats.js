// @author kongweiguang
// 固定 20 个 50 ms 时间桶。统计不保存帧内容，不依赖下一帧或额外定时器来清空读数。
const BIN_MS = 50;
const BIN_COUNT = 1000 / BIN_MS;

/** 每个显示器独立计数，快照使用同一最近一秒窗口，累计计数用于跨窗口对照。 */
export class VideoStats {
  constructor() {
    this.bins = Array.from({length: BIN_COUNT}, () => ({tick: -Infinity}));
    this.received = 0;
    this.decoded = 0;
    this.presented = 0;
    this.keyframes = 0;
    this.bytes = 0;
    this.lastPacketAt = null;
    this.lastPresentedAt = null;
  }

  /** 只有发生事件时才重用对应槽位，长时间静置后无需逐桶补零。 */
  current(now) {
    const tick = Math.floor(now / BIN_MS);
    const bin = this.bins[tick % BIN_COUNT];
    if (bin.tick !== tick) {
      bin.tick = tick;
      bin.packets = bin.decoded = bin.drawn = bin.bytes = 0;
    }
    return bin;
  }

  /** 仅计入完整视频包，统计的字节数不含音频、控制和网络封装。 */
  receive(now, size, isKey) {
    const bin = this.current(now);
    bin.packets++;
    bin.bytes += size;
    this.received++;
    this.bytes += size;
    if (isKey) this.keyframes++;
    this.lastPacketAt = now;
  }

  /** 解码完成和浏览器实际画出可能不同步。 */
  decode(now) {
    this.current(now).decoded++;
    this.decoded++;
  }

  /** 只接受主画布或正在显示的独立窗口给出的绘制确认。 */
  present(now) {
    this.current(now).drawn++;
    this.presented++;
    this.lastPresentedAt = now;
  }

  /** 不修改时间桶，停画期间由原有面板刷新逻辑读到归零后的速率。 */
  snapshot(now) {
    const tick = Math.floor(now / BIN_MS);
    let fps = 0, receivedFps = 0, presentedFps = 0, bytes = 0;
    for (const bin of this.bins) {
      if (tick - bin.tick >= BIN_COUNT || bin.tick > tick) continue;
      receivedFps += bin.packets;
      fps += bin.decoded;
      presentedFps += bin.drawn;
      bytes += bin.bytes;
    }
    return {
      fps, receivedFps, presentedFps, bitrateMbps: (bytes * 8) / 1_000_000,
      lastPacketAgeMs: this.lastPacketAt == null ? null : Math.round(now - this.lastPacketAt),
      lastPresentedAgeMs: this.lastPresentedAt == null ? null : Math.round(now - this.lastPresentedAt),
    };
  }
}

// @author kongweiguang
// WebRTC `nndesk-bulk` 可靠多路复用子流与 SCTP 真背压排空模块：
// 严格监听 `bufferedamountlow` 保持发送水位，杜绝大文件上传时盲目塞满浏览器的 SCTP 发送队列。

export const BULK_HIGH_WATER_BYTES = 1024 * 1024;
export const BULK_LOW_WATER_BYTES = 256 * 1024;

/**
 * 严格等待可靠 `RTCDataChannel` 发送缓冲真正降到高水位以下，绝不在超时后盲目放行导致 SCTP 爆队丢块。
 *
 * 约束：仅当 `bufferedAmount <= highWater` 或通道关闭/异常时返回；250ms 兜底定时器只负责重检循环条件
 * 以兼容个别浏览器漏派发 `bufferedamountlow` 的边界情况，不会打破水位保护。
 */
export async function waitDataChannelDrain(
  dc,
  highWater = BULK_HIGH_WATER_BYTES,
  lowWater = BULK_LOW_WATER_BYTES
) {
  if (!dc || dc.readyState !== "open") {
    throw new Error("WebRTC bulk 通道已断开");
  }
  if (dc.bufferedAmount <= highWater) return;
  dc.bufferedAmountLowThreshold = Math.min(lowWater, highWater);
  while (dc.readyState === "open" && dc.bufferedAmount > highWater) {
    await new Promise((resolve) => {
      let settled = false;
      const done = () => {
        if (settled) return;
        settled = true;
        clearTimeout(pollTimer);
        dc.removeEventListener?.("bufferedamountlow", done);
        dc.removeEventListener?.("close", done);
        dc.removeEventListener?.("error", done);
        resolve();
      };
      dc.addEventListener?.("bufferedamountlow", done, { once: true });
      dc.addEventListener?.("close", done, { once: true });
      dc.addEventListener?.("error", done, { once: true });
      const pollTimer = setTimeout(done, 250);
    });
  }
  if (dc.readyState !== "open") {
    throw new Error("WebRTC bulk 通道已断开");
  }
}

/**
 * WebRTC `nndesk-bulk` 多路复用子流适配器，向 `files.js` 提供与 `NnDeskBulkStream` 一致的异步接口。
 */
export class WebRtcBulkSubstream {
  constructor(streamId, channelKind, sendFn, onClose) {
    this.streamId = streamId;
    this.channelKind = channelKind;
    this.sendFn = sendFn;
    this.onClose = onClose;
    this.queue = [];
    this.waiters = [];
    this.closed = false;
  }

  /**
   * 压入从远端 `nndesk-bulk` 收到的已解包单条 `BulkFrame` 对象。
   */
  pushFrame(frameObj) {
    if (this.closed) return;
    if (this.waiters.length > 0) this.waiters.shift()(frameObj);
    else this.queue.push(frameObj);
  }

  /**
   * 写入已编码的 `BulkFrame`（经 `[1B kind][4B BE stream_id]` 封包并按 15 KiB 分片背压发送）。
   */
  async sendFrameBytes(framedBytes) {
    if (this.closed) throw new Error("WebRTC 批量子流已关闭");
    await this.sendFn(this.channelKind, this.streamId, framedBytes);
  }

  /**
   * 异步读取下一条已解码的 `BulkFrame` JS 对象；子流关闭返回 `null`。
   */
  recvFrameObj() {
    if (this.queue.length > 0) return Promise.resolve(this.queue.shift());
    if (this.closed) return Promise.resolve(null);
    return new Promise((resolve) => this.waiters.push(resolve));
  }

  /**
   * 结束子流并唤醒所有等待中的读取者。
   */
  async finish() {
    if (this.closed) return;
    this.closed = true;
    while (this.waiters.length > 0) this.waiters.shift()(null);
    this.onClose?.(this.streamId);
  }
}

// @author kongweiguang
// WebRTC `nndesk-bulk` 可靠多路复用子流与 SCTP 真背压排空模块：
// - 严格监听 `bufferedamountlow` 保持发送水位，杜绝大文件上传时盲目塞满浏览器的 SCTP 发送队列；
// - 全链路支持 `AbortSignal`，用户点取消或关闭会话时立即中断挂起读写并释放本地文件句柄。

export const BULK_HIGH_WATER_BYTES = 1024 * 1024;
export const BULK_LOW_WATER_BYTES = 256 * 1024;

/**
 * 构造标准 `AbortError`，供上层精准区分用户取消与链路异常。
 */
export function createAbortError(message = "操作已取消") {
  const err = new Error(message);
  err.name = "AbortError";
  return err;
}

/**
 * 将任意 Promise 与 `AbortSignal` 竞速：信号触发瞬间立即 reject `AbortError`，绝不挂死等待。
 */
export function raceWithAbort(promise, signal) {
  if (!signal) return promise;
  if (signal.aborted) return Promise.reject(createAbortError());
  return new Promise((resolve, reject) => {
    const onAbort = () => reject(createAbortError());
    signal.addEventListener("abort", onAbort, { once: true });
    promise.then(
      (val) => {
        signal.removeEventListener("abort", onAbort);
        resolve(val);
      },
      (err) => {
        signal.removeEventListener("abort", onAbort);
        reject(err);
      }
    );
  });
}

/**
 * 严格等待可靠 `RTCDataChannel` 发送缓冲真正降到高水位以下，绝不在超时后盲目放行导致 SCTP 爆队丢块；
 * 传入 `signal` 后可在取消传输时瞬间中止等待。
 */
export async function waitDataChannelDrain(
  dc,
  highWater = BULK_HIGH_WATER_BYTES,
  lowWater = BULK_LOW_WATER_BYTES,
  signal = null
) {
  if (signal?.aborted) throw createAbortError();
  if (!dc || dc.readyState !== "open") {
    throw new Error("WebRTC bulk 通道已断开");
  }
  if (dc.bufferedAmount <= highWater) return;
  dc.bufferedAmountLowThreshold = Math.min(lowWater, highWater);
  while (dc.readyState === "open" && dc.bufferedAmount > highWater) {
    if (signal?.aborted) throw createAbortError();
    await new Promise((resolve, reject) => {
      let settled = false;
      const cleanup = () => {
        clearTimeout(pollTimer);
        dc.removeEventListener?.("bufferedamountlow", onWake);
        dc.removeEventListener?.("close", onWake);
        dc.removeEventListener?.("error", onWake);
        signal?.removeEventListener?.("abort", onAbort);
      };
      const onWake = () => {
        if (settled) return;
        settled = true;
        cleanup();
        resolve();
      };
      const onAbort = () => {
        if (settled) return;
        settled = true;
        cleanup();
        reject(createAbortError());
      };
      dc.addEventListener?.("bufferedamountlow", onWake, { once: true });
      dc.addEventListener?.("close", onWake, { once: true });
      dc.addEventListener?.("error", onWake, { once: true });
      signal?.addEventListener?.("abort", onAbort, { once: true });
      const pollTimer = setTimeout(onWake, 250);
    });
  }
  if (signal?.aborted) throw createAbortError();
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
    if (this.waiters.length > 0) this.waiters.shift().resolve(frameObj);
    else this.queue.push(frameObj);
  }

  /**
   * 写入已编码的 `BulkFrame`（经 `[1B kind][4B BE stream_id]` 封包并按 15 KiB 分片背压发送）。
   */
  async sendFrameBytes(framedBytes, signal = null) {
    if (signal?.aborted) throw createAbortError();
    if (this.closed) throw new Error("WebRTC 批量子流已关闭");
    await this.sendFn(this.channelKind, this.streamId, framedBytes, signal);
  }

  /**
   * 异步读取下一条已解码的 `BulkFrame` JS 对象；子流关闭返回 `null`，`signal` 中止立即抛 `AbortError`。
   */
  recvFrameObj(signal = null) {
    if (signal?.aborted) return Promise.reject(createAbortError());
    if (this.queue.length > 0) return Promise.resolve(this.queue.shift());
    if (this.closed) return Promise.resolve(null);
    return new Promise((resolve, reject) => {
      const entry = {
        resolve: (val) => {
          signal?.removeEventListener?.("abort", onAbort);
          resolve(val);
        },
      };
      const onAbort = () => {
        const idx = this.waiters.indexOf(entry);
        if (idx >= 0) this.waiters.splice(idx, 1);
        reject(createAbortError());
      };
      this.waiters.push(entry);
      signal?.addEventListener?.("abort", onAbort, { once: true });
    });
  }

  /**
   * 结束子流并唤醒所有等待中的读取者。
   */
  async finish() {
    if (this.closed) return;
    this.closed = true;
    while (this.waiters.length > 0) this.waiters.shift().resolve(null);
    this.onClose?.(this.streamId);
  }
}

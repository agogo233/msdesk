// @author kongweiguang
// `64 KiB` 真流式大文件传输与远端文件浏览引擎（内存恒定 < 4 MiB，绝不整文件 arrayBuffer OOM！）：
// - 上传（含拖拽进画布落点 `/@drop/{display_id}/{x_norm}/{y_norm}`）：`file.stream().getReader()` 按
//   65536 字节精确切片，边发 Plane 3 `FileTransferFrame::Chunk` 边更新 WASM `WasmBlake3Hasher`；
// - 下载：优先使用 File System Access API `showSaveFilePicker().createWritable()` 直写本地磁盘，
//   不支持时降级分块 Blob 写出，并在 `Complete` 校验增量 BLAKE3 后才回复 `Ack`。

import { raceWithAbort } from "./webrtc_bulk.js";

const BULK_KIND_FILE_TRANSFER = 1;
const BULK_KIND_FILE_BROWSER = 4;
export const STREAM_CHUNK_BYTES = 64 * 1024;

/**
 * 生成 RFC 4122 UUIDv4；兼容局域网非 HTTPS 安全上下文（无 `crypto.randomUUID` 时回退 `getRandomValues`）。
 */
function safeRandomUuid() {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

/**
 * 将 `File.stream().getReader()` 产出的不定长字节块重新切分为严格 `<= 64 KiB` 的稳定分片生成器，
 * 保证每条 Plane 3 `Chunk` 载荷恒定且同时驻留内存不超过数个 64 KiB 块。
 */
export async function* readFileIn64KiBChunks(file, startOffset = 0, signal = null) {
  const sliced = startOffset > 0 ? file.slice(startOffset) : file;
  const reader = sliced.stream().getReader();
  let carry = new Uint8Array(0);
  let offset = startOffset;

  try {
    while (true) {
      if (signal?.aborted) return;
      const { done, value } = await raceWithAbort(reader.read(), signal);
      if (done) break;
      if (!value || value.byteLength === 0) continue;

      let buf;
      if (carry.byteLength > 0) {
        buf = new Uint8Array(carry.byteLength + value.byteLength);
        buf.set(carry, 0);
        buf.set(value, carry.byteLength);
        carry = new Uint8Array(0);
      } else {
        buf = value;
      }

      let pos = 0;
      while (pos + STREAM_CHUNK_BYTES <= buf.byteLength) {
        if (signal?.aborted) return;
        const piece = buf.subarray(pos, pos + STREAM_CHUNK_BYTES);
        yield { offset, data: piece };
        offset += piece.byteLength;
        pos += STREAM_CHUNK_BYTES;
      }
      if (pos < buf.byteLength) {
        carry = buf.slice(pos);
      }
    }

    if (carry.byteLength > 0 && !signal?.aborted) {
      yield { offset, data: carry };
    }
  } finally {
    if (signal?.aborted) {
      try {
        await reader.cancel();
      } catch {}
    }
    try {
      reader.releaseLock();
    } catch {}
  }
}

/**
 * 格式化文件大小用于任务列表与远端文件浏览器展示。
 */
export function formatBytes(bytes) {
  const n = Number(bytes) || 0;
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`;
  if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MiB`;
  return `${(n / (1024 * 1024 * 1024)).toFixed(2)} GiB`;
}

/**
 * 格式化吞吐速率（MB/s）。
 */
export function formatSpeed(bytesPerSec) {
  const n = Number(bytesPerSec) || 0;
  if (n < 1024) return `${Math.round(n)} B/s`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB/s`;
  return `${(n / (1024 * 1024)).toFixed(1)} MB/s`;
}

/**
 * 真流式文件传输管理器：协调上传/下载任务状态、取消信号与远端目录浏览。
 */
export class StreamingFileManager {
  constructor(getTransport, onUpdate, canMutate = () => true) {
    this.getTransport = getTransport;
    this.onUpdate = onUpdate;
    this.canMutate = canMutate;
    this.tasks = new Map();
  }

  /**
   * 返回当前全部传输任务（最新优先）。
   */
  listTasks() {
    return Array.from(this.tasks.values()).reverse();
  }

  /**
   * 清理已终态（完成/失败/取消）的任务卡片。
   */
  clearFinished() {
    for (const [id, task] of this.tasks.entries()) {
      if (["completed", "failed", "cancelled"].includes(task.state)) {
        this.tasks.delete(id);
      }
    }
    this.emit();
  }

  /**
   * 取消指定进行中的传输任务并立即中断阻塞读写 Promise。
   */
  cancelTask(transferId) {
    const task = this.tasks.get(transferId);
    if (task?.abortController) {
      task.abortController.abort();
    }
  }

  /**
   * 关闭会话前中止全部在途文件传输，立即释放本地写盘流与未决 Promise。
   */
  abortAll() {
    for (const task of this.tasks.values()) {
      if (["handshaking", "in_progress", "verifying"].includes(task.state)) {
        task.abortController?.abort();
      }
    }
  }

  emit() {
    this.onUpdate?.(this.listTasks());
  }

  /**
   * 真流式 `64 KiB` 上传单个本地文件至远端指定目录或画布拖拽落点。
   *
   * 约束：`Offer` 携带空哈希占位（被控端识别 `[0u8; 32]` 为流式上传），在逐块发送的同时用
   * WASM `WasmBlake3Hasher` 增量计算完整文件摘要；握手 `accept` 与最终 `ack` 必须严格绑定
   * 本次 `transferId` 且 `next_offset === totalBytes` 才允许推进到完成态。
   */
  async uploadFile(file, remotePath) {
    if (!this.canMutate()) throw new Error("当前为仅观看模式，禁止向远端上传文件");
    const transport = this.getTransport();
    if (!transport || !transport.wasm) throw new Error("会话尚未连接");
    const wasm = transport.wasm;

    const transferId = safeRandomUuid();
    const abortController = new AbortController();
    const signal = abortController.signal;
    const task = {
      id: transferId,
      direction: "upload",
      fileName: file.name || "file.bin",
      remotePath: remotePath || "/incoming",
      totalBytes: file.size || 0,
      transferredBytes: 0,
      speedBps: 0,
      state: "handshaking",
      detail: "正在协商传输...",
      abortController,
    };
    this.tasks.set(transferId, task);
    this.emit();

    let stream = null;
    let hasher = null;
    const t0 = performance.now();
    let lastEmitAt = t0;

    try {
      stream = await transport.openBulkStream(BULK_KIND_FILE_TRANSFER);
      hasher = new wasm.WasmBlake3Hasher();
      const offerBytes = wasm.wasm_encode_file_offer(
        transferId,
        task.fileName,
        task.remotePath,
        task.totalBytes,
        STREAM_CHUNK_BYTES,
        ""
      );
      await stream.sendFrameBytes(offerBytes, signal);

      const accept = await stream.recvFrameObj(signal);
      if (!accept || accept.plane !== "file_transfer") {
        throw new Error("对端未响应文件传输握手");
      }
      if (accept.transfer_id !== transferId) {
        throw new Error(
          `文件传输握手 transfer_id 不匹配（期望 ${transferId}，实际 ${accept.transfer_id ?? "缺失"}）`
        );
      }
      if (accept.type === "reject") {
        throw new Error(accept.reason || "被控端拒绝接收文件");
      }
      if (accept.type !== "accept") {
        throw new Error(`非预期响应：${accept.type}`);
      }
      // 须在首次 in_progress 通知前同步真实落盘路径，确保 UI 卡片与续传前缀提示展示一致
      const resolvedPath =
        typeof accept.resolved_path === "string" ? accept.resolved_path.trim() : "";
      if (resolvedPath.length > 0) {
        task.remotePath = resolvedPath;
      }

      // 防御非法或损坏的 resume_offset（NaN、负数、非有限值、小数），避免污染 slice 与进度百分比
      const rawResumeOffset = Number(accept.resume_offset);
      const resumeOffset =
        Number.isFinite(rawResumeOffset) && rawResumeOffset > 0
          ? Math.min(Math.floor(rawResumeOffset), task.totalBytes)
          : 0;
      // 断点续传场景：先流式扫过前缀喂给增量哈希器，绝不一次性读入内存
      if (resumeOffset > 0) {
        task.state = "in_progress";
        task.detail = `断点续传校验前缀（${formatBytes(resumeOffset)}）...`;
        this.emit();
        for await (const piece of readFileIn64KiBChunks(file.slice(0, resumeOffset), 0, signal)) {
          hasher.update(piece.data);
        }
        task.transferredBytes = resumeOffset;
      }

      task.state = "in_progress";
      task.detail = "64 KiB 流式上传中...";
      this.emit();

      for await (const { offset, data } of readFileIn64KiBChunks(file, resumeOffset, signal)) {
        hasher.update(data);
        const chunkBytes = wasm.wasm_encode_file_chunk(transferId, offset, data);
        await stream.sendFrameBytes(chunkBytes, signal);
        task.transferredBytes = offset + data.byteLength;

        const now = performance.now();
        if (now - lastEmitAt >= 120 || task.transferredBytes === task.totalBytes) {
          const sec = Math.max(0.05, (now - t0) / 1000);
          task.speedBps = (task.transferredBytes - resumeOffset) / sec;
          lastEmitAt = now;
          this.emit();
        }
      }

      if (signal.aborted) {
        const cancelBytes = wasm.wasm_encode_file_ctrl("cancel", transferId, 0, "用户取消上传");
        await stream.sendFrameBytes(cancelBytes).catch(() => {});
        task.state = "cancelled";
        task.detail = "已取消";
        this.emit();
        return task;
      }

      task.state = "verifying";
      task.detail = "正在等待对端 BLAKE3 完整性校验...";
      this.emit();

      const finalHex = hasher.finalize_hex();
      await stream.sendFrameBytes(wasm.wasm_encode_file_complete(transferId, finalHex), signal);

      const ack = await stream.recvFrameObj(signal);
      if (
        ack?.plane === "file_transfer" &&
        ack.type === "ack" &&
        ack.transfer_id === transferId &&
        ack.next_offset === task.totalBytes
      ) {
        task.state = "completed";
        task.detail = `校验通过 · ${finalHex.slice(0, 10)}`;
        this.emit();
        return task;
      }
      if (!ack || ack.plane !== "file_transfer") {
        throw new Error("对端未返回有效的文件传输确认");
      }
      if (ack.transfer_id !== transferId) {
        throw new Error(
          `文件传输确认 transfer_id 不匹配（期望 ${transferId}，实际 ${ack.transfer_id ?? "缺失"}）`
        );
      }
      if (ack.type !== "ack") {
        throw new Error(ack.reason || "对端 BLAKE3 校验未确认");
      }
      throw new Error(
        `文件传输确认偏移不一致（期望 ${task.totalBytes}，实际 ${ack.next_offset ?? "缺失"}）`
      );
    } catch (err) {
      if (err?.name === "AbortError" || signal.aborted) {
        if (stream) {
          const cancelBytes = wasm.wasm_encode_file_ctrl("cancel", transferId, 0, "用户取消上传");
          await stream.sendFrameBytes(cancelBytes).catch(() => {});
        }
        task.state = "cancelled";
        task.detail = "已取消";
        this.emit();
        return task;
      }
      if (task.state !== "cancelled") {
        task.state = "failed";
        task.detail = err?.message || String(err);
        this.emit();
      }
      throw err;
    } finally {
      hasher?.free?.();
      await stream?.finish().catch(() => {});
    }
  }

  /**
   * 真流式下载远端文件：优先通过 `showSaveFilePicker().createWritable()` 边收边写盘，
   * 不支持 File System Access API 的浏览器回退到分块 Blob 触发下载；全程增量验证 BLAKE3。
   */
  async downloadFile(remotePath, suggestedName) {
    const transport = this.getTransport();
    if (!transport || !transport.wasm) throw new Error("会话尚未连接");
    const wasm = transport.wasm;

    let writable = null;
    const fileName = suggestedName || remotePath.split(/[\\/]/).pop() || "download.bin";
    if (typeof window.showSaveFilePicker === "function") {
      try {
        const handle = await window.showSaveFilePicker({ suggestedName: fileName });
        writable = await handle.createWritable();
      } catch (err) {
        if (err?.name === "AbortError") return null;
      }
    }

    const transferId = safeRandomUuid();
    const abortController = new AbortController();
    const signal = abortController.signal;
    const task = {
      id: transferId,
      direction: "download",
      fileName,
      remotePath,
      totalBytes: 0,
      transferredBytes: 0,
      speedBps: 0,
      state: "handshaking",
      detail: writable ? "已就绪直写磁盘..." : "正在请求远端文件...",
      abortController,
    };
    this.tasks.set(transferId, task);
    this.emit();

    let stream = null;
    let hasher = null;
    const fallbackBlobs = writable ? null : [];
    const t0 = performance.now();
    let lastEmitAt = t0;

    try {
      stream = await transport.openBulkStream(BULK_KIND_FILE_TRANSFER);
      hasher = new wasm.WasmBlake3Hasher();
      await stream.sendFrameBytes(
        wasm.wasm_encode_file_ctrl("download_request", transferId, 0, remotePath),
        signal
      );

      const offer = await stream.recvFrameObj(signal);
      if (!offer || offer.plane !== "file_transfer") throw new Error("远端未响应下载请求");
      if (offer.type === "reject") throw new Error(offer.reason || "远端拒绝下载");
      if (offer.type !== "offer") throw new Error(`非预期下载握手帧：${offer.type}`);

      task.totalBytes = Number(offer.total_bytes || 0);
      task.fileName = offer.file_name || fileName;
      task.state = "in_progress";
      task.detail = writable ? "64 KiB 直写磁盘中..." : "64 KiB 流式接收中...";
      this.emit();

      await stream.sendFrameBytes(wasm.wasm_encode_file_ctrl("accept", transferId, 0, ""), signal);

      let expectedOffset = 0;
      while (true) {
        const frame = await stream.recvFrameObj(signal);
        if (!frame) throw new Error("下载流在完成前中断");
        if (frame.type === "chunk") {
          if (Number(frame.offset) !== expectedOffset) {
            throw new Error(`收到乱序分块：期望 ${expectedOffset}，实际 ${frame.offset}`);
          }
          const bytes = frame.data;
          hasher.update(bytes);
          if (writable) {
            await writable.write(bytes);
          } else {
            fallbackBlobs.push(new Blob([bytes]));
          }
          expectedOffset += bytes.byteLength;
          task.transferredBytes = expectedOffset;

          const now = performance.now();
          if (now - lastEmitAt >= 120 || expectedOffset === task.totalBytes) {
            task.speedBps = expectedOffset / Math.max(0.05, (now - t0) / 1000);
            lastEmitAt = now;
            this.emit();
          }
        } else if (frame.type === "complete") {
          const actualHex = hasher.finalize_hex();
          if (frame.blake3_hex && actualHex !== frame.blake3_hex) {
            await stream
              .sendFrameBytes(wasm.wasm_encode_file_ctrl("reject", transferId, 0, "BLAKE3 校验失败"))
              .catch(() => {});
            throw new Error("下载文件 BLAKE3 校验不匹配");
          }
          if (writable) {
            await writable.close();
            writable = null;
          } else {
            const blob = new Blob(fallbackBlobs, { type: "application/octet-stream" });
            const url = URL.createObjectURL(blob);
            const a = document.createElement("a");
            a.href = url;
            a.download = task.fileName;
            a.click();
            setTimeout(() => URL.revokeObjectURL(url), 10_000);
          }
          await stream.sendFrameBytes(
            wasm.wasm_encode_file_ctrl("ack", transferId, expectedOffset, "")
          );
          task.state = "completed";
          task.detail = `已保存 · ${actualHex.slice(0, 10)}`;
          this.emit();
          return task;
        } else if (frame.type === "reject" || frame.type === "cancel") {
          throw new Error(frame.reason || "远端中止下载");
        }
      }
    } catch (err) {
      if (writable) {
        await writable.abort?.().catch(() => {});
        writable = null;
      }
      if (err?.name === "AbortError" || signal.aborted) {
        if (stream) {
          await stream
            .sendFrameBytes(wasm.wasm_encode_file_ctrl("cancel", transferId, 0, "用户取消下载"))
            .catch(() => {});
        }
        task.state = "cancelled";
        task.detail = "已取消";
        this.emit();
        return task;
      }
      if (task.state !== "cancelled") {
        task.state = "failed";
        task.detail = err?.message || String(err);
        this.emit();
      }
      throw err;
    } finally {
      hasher?.free?.();
      await stream?.finish().catch(() => {});
    }
  }

  /**
   * 查询远端盘符根目录或指定目录列表（Plane 3 `FileBrowserFrame`）。
   */
  async browseRemote(path = "") {
    const transport = this.getTransport();
    if (!transport || !transport.wasm) throw new Error("会话尚未连接");
    const wasm = transport.wasm;
    const stream = await transport.openBulkStream(BULK_KIND_FILE_BROWSER);
    try {
      const action = path ? "list_dir" : "list_roots";
      await stream.sendFrameBytes(wasm.wasm_encode_file_browser(action, path, ""));
      const resp = await stream.recvFrameObj();
      const listing = resp?.FileBrowser?.DirListing;
      if (!listing) throw new Error("远端目录浏览无有效返回");
      if (listing.error) throw new Error(listing.error);
      return listing;
    } finally {
      await stream.finish().catch(() => {});
    }
  }
}

// @author kongweiguang
// WebCodecs 硬件视频解码（三级自愈）；Annex-B 解析见 `media_codec.js`，Opus 音频播放见 `media_audio.js`。

import { VideoStats } from "./video_stats.js";
import {
  buildAvcConfig,
  buildHevcConfig,
  bytesEqual,
  packLengthPrefixedNalus,
  splitAnnexBNalus,
} from "./media_codec.js";
export { OpusAudioPlayer } from "./media_audio.js";

export { buildAvcConfig, buildHevcConfig, packLengthPrefixedNalus, splitAnnexBNalus };

const WIRE_CODEC_H264 = 1;
const WIRE_CODEC_HEVC = 2;
const FRAME_FLAG_KEYFRAME = 0x01;

/**
 * 探测浏览器是否支持硬件加速 HEVC WebCodecs 解码。
 */
export async function probeHevcSupport() {
  if (typeof VideoDecoder === "undefined") return false;
  for (const codec of ["hvc1.1.6.L120.90", "hev1.1.6.L120.90"]) {
    try {
      const res = await VideoDecoder.isConfigSupported({
        codec,
        hardwareAcceleration: "prefer-hardware",
        optimizeForLatency: true,
      });
      if (res && res.supported) return true;
    } catch {}
  }
  return false;
}

/** 在发起握手时冻结本次会话的能力，迟到的浏览器探测结果只用于下次建连。 */
export function sessionCodecOptions(browserSupportsHevc, textMode) {
  const hevcCapable = browserSupportsHevc && !textMode;
  return { hevcCapable, preferredCodec: hevcCapable ? "Hevc" : "H264" };
}

/**
 * 单显示器 WebCodecs 低延迟视频解码管线（含三级自愈与真实 `decodeMs` 采样）。
 */
export class DisplayVideoDecoder {
  constructor(displayId, { onFrame, onNeedIdr, onHevcUnsupported }) {
    this.displayId = displayId;
    this.onFrame = onFrame;
    this.onNeedIdr = onNeedIdr;
    this.onHevcUnsupported = onHevcUnsupported;

    this.decoder = null;
    this.configuredCodec = 0;
    this.lastVps = null;
    this.lastSps = null;
    this.lastPps = null;
    this.waitingForKey = true;
    this.hevcFailCount = 0;
    this.avcAcceleration = "prefer-hardware";
    this.awaitingFirstOutput = false;
    // 仅在帧真正提交给 dec.decode() 成功后推进水位，防止 WebRTC 乱序 P 帧先到反杀关键帧。
    this.lastAcceptedSeq = null;
    // 健康同配置流遇到低序号完整 IDR 时暂存单槽候选，仅连续下一帧确认对端流重启后才无缝重锚。
    this.rewindCandidateSeq = null;
    this.rewindCandidatePacket = null;
    this.closed = false;

    this.lastIdrReqAt = null;
    this.stalledChunks = 0;
    this.stalledSinceAt = 0;
    // 按时间戳关联实际解码帧的编码和提交时刻。线缆帧号原样交还，避免 u64 经 Number 丢精度。
    this.pendingFrames = new Map();

    this.stats = new VideoStats();
    this.decodeMs = 0;
    this.width = 0;
    this.height = 0;
    this.codecName = "H.264";
  }

  /**
   * 懒创建或复用活跃的 `VideoDecoder` 实例。
   */
  ensureDecoder() {
    if (this.closed || typeof VideoDecoder === "undefined") return null;
    if (this.decoder && this.decoder.state !== "closed") return this.decoder;
    const decoder = new VideoDecoder({
      output: (frame) => {
        if (this.closed || this.decoder !== decoder) {
          frame.close();
          return;
        }
        this.awaitingFirstOutput = false;
        const now = performance.now();
        const pending = this.pendingFrames.get(frame.timestamp);
        if (pending) {
          this.pendingFrames.delete(frame.timestamp);
          this.codecName = pending.codec === WIRE_CODEC_HEVC ? "HEVC" : "H.264";
          const d = Math.max(0, now - pending.submittedAt);
          this.decodeMs = this.decodeMs === 0 ? d : this.decodeMs * 0.7 + d * 0.3;
        }
        this.width = frame.displayWidth || frame.codedWidth || this.width;
        this.height = frame.displayHeight || frame.codedHeight || this.height;
        this.stats.decode(now);
        this.stalledChunks = 0;
        this.stalledSinceAt = 0;
        this.onFrame?.(this.displayId, frame, this.snapshotStats(), pending?.frameSeq ?? undefined);
      },
      error: (err) => {
        if (this.closed || this.decoder !== decoder) return;
        console.warn(`[nnDesk WebCodecs] display ${this.displayId} 解码报错：`, err);
        if (this.configuredCodec === WIRE_CODEC_HEVC) {
          this.hevcFailCount += 1;
          if (this.hevcFailCount >= 2) this.onHevcUnsupported?.(this.displayId);
        } else if (this.configuredCodec === WIRE_CODEC_H264 && this.awaitingFirstOutput) {
          // 部分浏览器支持 AVC，但异步拒绝硬解配置。只在首帧前放宽偏好，坏帧仍按原策略恢复。
          this.avcAcceleration = "no-preference";
        }
        this.resetAndRequestIdr();
      },
    });
    this.decoder = decoder;
    return decoder;
  }

  /**
   * 节流请求 IDR 关键帧，防止丢包突发期高频重复索要。
   */
  requestIdrThrottled(minIntervalMs = 500) {
    const now = performance.now();
    if (this.lastIdrReqAt !== null && now - this.lastIdrReqAt < minIntervalMs) return;
    this.lastIdrReqAt = now;
    this.onNeedIdr?.(this.displayId);
  }

  /**
   * 重建假死或报错的解码器并立即索要新 IDR（第 3 级自愈）。
   */
  resetAndRequestIdr() {
    if (this.decoder && this.decoder.state !== "closed") {
      try {
        this.decoder.close();
      } catch {}
    }
    this.decoder = null;
    this.configuredCodec = 0;
    this.waitingForKey = true;
    this.rewindCandidateSeq = null;
    this.rewindCandidatePacket = null;
    this.stalledChunks = 0;
    this.stalledSinceAt = 0;
    this.pendingFrames.clear();
    this.lastIdrReqAt = performance.now();
    this.onNeedIdr?.(this.displayId);
  }

  /**
   * 页面从后台切回前台时调用：若解码队列存在积压或长时间未出帧则主动重置恢复流畅。
   */
  onVisibilityRestored() {
    if (this.closed) return;
    if (this.decoder && (this.decoder.decodeQueueSize > 2 || this.stalledChunks > 4)) {
      this.resetAndRequestIdr();
    } else {
      this.requestIdrThrottled(300);
    }
  }

  /**
   * 喂入单帧 Annex-B 载荷（来自 QUIC Plane 2 或 WebRTC `nndesk-media`）。
   */
  decodePacket(packet, replayingCandidate = false) {
    if (!packet) return;
    const { frameSeq, codec, flags, timestampUs, payload } = packet;
    if (this.closed || !payload || payload.length === 0) return;

    const now = performance.now();
    // 保留没有序号的旧调用，已有的 u64 序号始终用 BigInt 比较，避免越过 2^53 后发生碰撞。
    let seq = null;
    if (frameSeq != null && frameSeq !== "") {
      try { seq = BigInt(frameSeq); } catch { return; }
    }

    const nalus = splitAnnexBNalus(payload);
    if (nalus.length === 0) return;

    const isHevc = codec === WIRE_CODEC_HEVC;

    let vps = null;
    let sps = null;
    let pps = null;
    let hasIdr = (flags & FRAME_FLAG_KEYFRAME) !== 0;
    let hasIdrNal = false;
    const slices = [];

    for (const nalu of nalus) {
      if (isHevc) {
        const nt = (nalu[0] >> 1) & 0x3f;
        if (nt === 32) vps = nalu;
        else if (nt === 33) sps = nalu;
        else if (nt === 34) pps = nalu;
        else if (nt <= 9 || (nt >= 16 && nt <= 21)) {
          if (nt >= 16 && nt <= 21) {
            hasIdr = true;
            hasIdrNal = true;
          }
          slices.push(nalu);
        }
      } else {
        const nt = nalu[0] & 0x1f;
        if (nt === 7) sps = nalu;
        else if (nt === 8) pps = nalu;
        else if (nt === 1 || nt === 5) {
          if (nt === 5) {
            hasIdr = true;
            hasIdrNal = true;
          }
          slices.push(nalu);
        }
      }
    }

    let needConfig = false;
    if (isHevc && vps && sps && pps) {
      needConfig =
        this.configuredCodec !== WIRE_CODEC_HEVC ||
        !bytesEqual(vps, this.lastVps) ||
        !bytesEqual(sps, this.lastSps) ||
        !bytesEqual(pps, this.lastPps);
    } else if (!isHevc && sps && pps) {
      needConfig =
        this.configuredCodec !== WIRE_CODEC_H264 ||
        !bytesEqual(sps, this.lastSps) ||
        !bytesEqual(pps, this.lastPps);
    }

    const packetHasParams = isHevc ? Boolean(vps && sps && pps) : Boolean(sps && pps);
    const sameCodecConfigured =
      this.decoder?.state === "configured" && this.configuredCodec === codec;
    const isCompleteKey =
      hasIdrNal && slices.length > 0 && (packetHasParams || (sameCodecConfigured && !needConfig));

    // 基于“已接纳水位”校验序号，绝不让未解的乱序 P 帧污染水位或挡住对端重启后的真 IDR。
    if (!replayingCandidate && seq !== null && this.lastAcceptedSeq !== null) {
      if (!isCompleteKey) {
        if (this.rewindCandidateSeq !== null && seq === this.rewindCandidateSeq + 1n) {
          const candidate = this.rewindCandidatePacket;
          this.rewindCandidateSeq = null;
          this.rewindCandidatePacket = null;
          if (candidate) {
            this.decodePacket(candidate, true);
            if (this.waitingForKey || this.lastAcceptedSeq === null || seq !== this.lastAcceptedSeq + 1n) {
              return;
            }
          } else {
            this.waitingForKey = true;
            this.requestIdrThrottled();
            return;
          }
        } else if (seq <= this.lastAcceptedSeq) {
          return;
        } else if (seq > this.lastAcceptedSeq + 1n) {
          this.waitingForKey = true;
          this.rewindCandidateSeq = null;
          this.rewindCandidatePacket = null;
          this.requestIdrThrottled();
          return;
        } else {
          this.rewindCandidateSeq = null;
          this.rewindCandidatePacket = null;
        }
      } else if (seq === this.lastAcceptedSeq) {
        return;
      } else if (seq < this.lastAcceptedSeq) {
        if (
          this.waitingForKey ||
          needConfig ||
          (this.rewindCandidateSeq !== null && seq === this.rewindCandidateSeq + 1n)
        ) {
          this.rewindCandidateSeq = null;
          this.rewindCandidatePacket = null;
        } else {
          this.rewindCandidateSeq = seq;
          this.rewindCandidatePacket = packet;
          return;
        }
      } else {
        this.rewindCandidateSeq = null;
        this.rewindCandidatePacket = null;
      }
    }

    const dec = this.ensureDecoder();
    if (!dec) return;

    if (needConfig) {
      if (isHevc) {
        this.lastVps = new Uint8Array(vps);
        this.lastSps = new Uint8Array(sps);
        this.lastPps = new Uint8Array(pps);
      } else {
        this.lastVps = null;
        this.lastSps = new Uint8Array(sps);
        this.lastPps = new Uint8Array(pps);
      }
      try {
        const cfg = isHevc
          ? buildHevcConfig(this.lastVps, this.lastSps, this.lastPps)
          : buildAvcConfig(this.lastSps, this.lastPps);
        dec.configure({
          codec: cfg.codec,
          description: cfg.description,
          hardwareAcceleration: isHevc ? "prefer-hardware" : this.avcAcceleration,
          optimizeForLatency: true,
        });
        this.configuredCodec = codec;
        this.awaitingFirstOutput = true;
        this.waitingForKey = true;
      } catch (err) {
        console.warn("[nnDesk WebCodecs] configure 失败：", err);
        if (isHevc) {
          this.hevcFailCount += 1;
          this.onHevcUnsupported?.(this.displayId);
        } else if (err?.name === "NotSupportedError") {
          this.avcAcceleration = "no-preference";
        }
        this.resetAndRequestIdr();
        return;
      }
    }

    if (dec.state !== "configured" || this.configuredCodec !== codec || slices.length === 0) {
      if (dec.state !== "configured" || this.configuredCodec !== codec) this.requestIdrThrottled(650);
      return;
    }

    if (this.waitingForKey && !hasIdr) {
      this.requestIdrThrottled(600);
      return;
    }

    if (!hasIdr && dec.decodeQueueSize > 6) {
      this.waitingForKey = true;
      this.requestIdrThrottled(500);
      return;
    }

    if (this.stalledChunks >= 12 && this.stalledSinceAt > 0 && now - this.stalledSinceAt > 1500) {
      console.warn(`[nnDesk WebCodecs] display ${this.displayId} 解码假死看门狗触发重置`);
      this.resetAndRequestIdr();
      return;
    }

    const ts = Math.max(0, Math.round(timestampUs || now * 1000));
    if (this.pendingFrames.size > 32) this.pendingFrames.clear();
    this.pendingFrames.set(ts, { submittedAt: now, frameSeq, codec });

    try {
      dec.decode(
        new EncodedVideoChunk({
          type: hasIdr ? "key" : "delta",
          timestamp: ts,
          data: packLengthPrefixedNalus(slices),
        })
      );
      // 仅在真正提交解码后推进水位和接收统计，不把迟到或被丢弃的帧算作当前流。
      if (seq !== null) this.lastAcceptedSeq = seq;
      this.stats.receive(now, payload.length, hasIdr);
      if (this.stalledChunks === 0) this.stalledSinceAt = now;
      this.stalledChunks += 1;
      if (hasIdr) this.waitingForKey = false;
    } catch (err) {
      console.warn("[nnDesk WebCodecs] decode 异常：", err);
      this.resetAndRequestIdr();
    }
  }

  /** 只在活跃呈现面成功绘制后调用，解码输出不能代替绘制成功。 */
  markPresented() {
    if (!this.closed) this.stats.present(performance.now());
  }

  /**
   * 导出当前屏幕解码遥测快照。
   */
  snapshotStats() {
    return {
      width: this.width,
      height: this.height,
      codecName: this.codecName,
      ...this.stats.snapshot(performance.now()),
      decodeMs: this.decodeMs,
    };
  }

  /**
   * 销毁底层 `VideoDecoder` 释放 GPU 资源。
   */
  close() {
    this.closed = true;
    try {
      if (this.decoder && this.decoder.state !== "closed") this.decoder.close();
    } catch {}
    this.decoder = null;
    this.rewindCandidateSeq = null;
    this.rewindCandidatePacket = null;
    this.pendingFrames.clear();
  }
}

// @author kongweiguang
// 48kHz 真 Opus WebCodecs `AudioDecoder` + WebAudio 低延迟播放引擎（从 `media.js` 独立拆分）。
// 设计原因：保持单文件 <= 500 行，分离音视频解码管线；通过 `epoch` 代次守卫与显式源节点追踪
// 确保静音/重置/断连后无任何迟到的异步解码回调继续补播旧音频。

// WebAudio 排程安全带：目标缓冲仅在真正欠流时使用，最大提前量防止积压导致高延迟。
const AUDIO_SCHEDULE_TARGET_LEAD_SEC = 0.02;
const AUDIO_SCHEDULE_MAX_LEAD_SEC = 0.15;

/**
 * 48kHz 真 Opus WebCodecs `AudioDecoder` + WebAudio 低延迟播放引擎（支持本地静音与音量）。
 */
export class OpusAudioPlayer {
  constructor() {
    this.ctx = null;
    this.gainNode = null;
    this.decoder = null;
    this.enabled = true;
    this.volume = 1.0;
    this.channels = 2;
    this.nextPlayAt = 0;
    // 解码器代次：stop/reset 时递增，迟到的异步 output 回调因此无法重新排入旧音频。
    this.epoch = 0;
    // 追踪已排程但尚未播完的源节点，确保静音/重置时可立即止损，杜绝残留队列继续出声。
    this.activeSources = new Set();
  }

  /**
   * 以语义化名称暴露单调排程指针，兼容内部 `nextPlayAt` 字段与外部诊断读取。
   */
  get nextAudioPlayTime() {
    return this.nextPlayAt;
  }

  set nextAudioPlayTime(value) {
    this.nextPlayAt = Number(value) || 0;
  }

  /**
   * 立即停止并断开所有已排程源节点，清空活跃集合且把排程指针归零，
   * 防止静音/断连后未来时间点仍被旧缓冲“补播”。
   */
  stopScheduledSources() {
    for (const src of this.activeSources) {
      try {
        src.onended = null;
      } catch {}
      try {
        src.stop();
      } catch {}
      try {
        src.disconnect();
      } catch {}
    }
    this.activeSources.clear();
    this.nextPlayAt = 0;
  }

  /**
   * 关闭底层 Opus 解码器并清空实例引用，避免静音后迟到的解码回调把旧音频排入队列。
   */
  closeDecoder() {
    try {
      if (this.decoder && this.decoder.state !== "closed") this.decoder.close();
    } catch {}
    this.decoder = null;
  }

  /**
   * 暴露显式停止入口：递增解码代次、关闭解码器并停掉已排程音频，不关闭上下文。
   * 代次守卫是关键——仅清空 Set 无法阻止已经排队的异步 decoder output 在 stop 后补播。
   */
  stop() {
    this.epoch += 1;
    this.stopScheduledSources();
    this.closeDecoder();
  }

  /**
   * 切换本地音频开关，并在用户手势后恢复挂起的 `AudioContext`。
   * 静音时必须立即停掉已排程的源节点并清空解码队列，不能只把指针归零。
   */
  setEnabled(enabled) {
    this.enabled = Boolean(enabled);
    if (this.enabled) {
      this.ensureContext();
      if (this.ctx?.state === "suspended") this.ctx.resume().catch(() => {});
    } else {
      this.stop();
    }
  }

  /**
   * 调整本地播放音量（0.0 ~ 1.0）。
   */
  setVolume(val) {
    this.volume = Math.max(0, Math.min(1, Number(val) || 0));
    if (this.gainNode) this.gainNode.gain.value = this.volume;
  }

  /**
   * 懒创建 48kHz 交互式 `AudioContext` 与音量节点。
   */
  ensureContext() {
    if (!this.ctx) {
      const AudioCtx = window.AudioContext || window.webkitAudioContext;
      if (!AudioCtx) return null;
      this.ctx = new AudioCtx({ sampleRate: 48000, latencyHint: "interactive" });
      this.gainNode = this.ctx.createGain();
      this.gainNode.gain.value = this.volume;
      this.gainNode.connect(this.ctx.destination);
    }
    return this.ctx;
  }

  /**
   * 按声道数配置 WebCodecs `opus` 48kHz 解码器。
   */
  ensureDecoder(channels) {
    if (typeof AudioDecoder === "undefined") return null;
    const ch = Math.max(1, Math.min(2, channels || 2));
    if (this.decoder && this.decoder.state === "configured" && this.channels === ch) {
      return this.decoder;
    }
    // 替换解码器同样递增代次，避免旧实例的迟到 output/error 污染新实例状态。
    const epoch = ++this.epoch;
    this.closeDecoder();
    this.channels = ch;
    const decoder = new AudioDecoder({
      output: (audioData) => {
        try {
          if (this.enabled && epoch === this.epoch) this.scheduleAudioData(audioData);
        } finally {
          audioData.close();
        }
      },
      error: (err) => {
        if (epoch !== this.epoch) return;
        console.warn("[nnDesk Audio] Opus 解码异常：", err);
        this.decoder = null;
      },
    });
    this.decoder = decoder;
    try {
      decoder.configure({ codec: "opus", sampleRate: 48000, numberOfChannels: ch });
    } catch (err) {
      console.warn("[nnDesk Audio] Opus configure 失败：", err);
      if (epoch === this.epoch) this.decoder = null;
      try {
        decoder.close();
      } catch {}
    }
    return this.decoder;
  }

  /**
   * 喂入来自 Plane 1 Datagram 的单个 Opus 音频包。
   */
  enqueueOpus({ channels, timestamp_us, payload }) {
    if (!this.enabled || !payload || payload.length === 0) return;
    const dec = this.ensureDecoder(channels || 2);
    if (!dec || dec.state !== "configured" || dec.decodeQueueSize > 8) return;
    try {
      dec.decode(
        new EncodedAudioChunk({
          type: "key",
          timestamp: Math.max(0, Math.round(timestamp_us || performance.now() * 1000)),
          data: payload,
        })
      );
    } catch {}
  }

  /**
   * 将解码后的 `AudioData` 拷贝到 `AudioBuffer` 并按 150ms 抖动上限精确排程播放。
   * 排程指针严格单调递增：只要 cursor 尚未到点（>= now）就原样续接，避免在剩余 4ms 时
   * 错误跳到 +20ms 制造可闻静音；只有真正欠流（cursor===0 或 < now）才重新缓冲。
   * 积压超过上限时直接丢弃当前帧，避免密集解码突发造成重叠爆音或延迟累积。
   */
  scheduleAudioData(audioData) {
    const ctx = this.ensureContext();
    if (!ctx) return;
    if (ctx.state === "suspended") ctx.resume().catch(() => {});

    const ch = audioData.numberOfChannels;
    const frames = audioData.numberOfFrames;
    const sampleRate = audioData.sampleRate || 48000;
    const buffer = ctx.createBuffer(ch, frames, sampleRate);
    for (let c = 0; c < ch; c++) {
      const plane = new Float32Array(frames);
      audioData.copyTo(plane, { planeIndex: c, format: "f32-planar" });
      buffer.copyToChannel(plane, c);
    }

    const now = ctx.currentTime;
    if (this.nextPlayAt === 0 || this.nextPlayAt < now) {
      this.nextPlayAt = now + AUDIO_SCHEDULE_TARGET_LEAD_SEC;
    }
    if (this.nextPlayAt - now > AUDIO_SCHEDULE_MAX_LEAD_SEC) {
      return;
    }

    if (!this.gainNode && typeof ctx.createGain === "function") {
      this.gainNode = ctx.createGain();
      this.gainNode.gain.value = this.volume;
      this.gainNode.connect(ctx.destination);
    }
    const src = ctx.createBufferSource();
    src.buffer = buffer;
    src.connect(this.gainNode || ctx.destination);
    this.activeSources.add(src);
    src.onended = () => {
      this.activeSources.delete(src);
      try {
        src.disconnect();
      } catch {}
    };

    // start() 前再次读取时钟：若创建/连接节点期间 currentTime 已推进，实际起点必须向前钳制。
    const startNow = ctx.currentTime;
    const startAt = Math.max(this.nextPlayAt, startNow);
    const endAt = startAt + buffer.duration;
    try {
      src.start(startAt);
      // 即使 start() 内部跨过 render quantum 而晚起播，stop(endAt) 也会把旧源硬截断在下一源起点前。
      src.stop(endAt);
    } catch {
      this.activeSources.delete(src);
      try {
        src.onended = null;
        src.disconnect();
      } catch {}
      return;
    }
    this.nextPlayAt = endAt;
  }

  /**
   * 会话关闭时静默重置 Opus 解码器与播放排程指针，不主动唤醒空闲 `AudioContext`。
   * 必须同步停掉已排程源节点，保证重置后没有任何旧会话音频残留播放。
   */
  reset() {
    this.enabled = true;
    this.stop();
  }

  /**
   * 关闭解码器与音频上下文。
   */
  close() {
    this.enabled = false;
    this.stop();
    try {
      this.ctx?.close().catch(() => {});
    } catch {}
    this.ctx = null;
    this.gainNode = null;
  }
}

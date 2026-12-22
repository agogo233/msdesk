// @author kongweiguang
// Scheme B WebRTC P2P DataChannel 升级与热回退子引擎：
// - 内置小米/B站/CF 公共 STUN + 可选自定义 ICE；
// - 创建 `nndesk-ctrl`（ordered）、`nndesk-bulk`（ordered，奇数 stream_id 多路复用）与
//   低延迟部分可靠 `nndesk-media`（ordered: false, maxRetransmits: 0，彻底消除 SCTP 队头阻塞）；
// - 缺片立刻按 display_id 锁死 P 帧并触发 RequestIdr；2.5s 软回退不拆桥，ICE 断开无缝热回退。

import {
  BULK_HIGH_WATER_BYTES,
  BULK_LOW_WATER_BYTES,
  WebRtcBulkSubstream,
  waitDataChannelDrain,
} from "./webrtc_bulk.js";

export { BULK_HIGH_WATER_BYTES, BULK_LOW_WATER_BYTES, WebRtcBulkSubstream, waitDataChannelDrain };

export const PUBLIC_STUN_URLS = [
  "stun:stun.miwifi.com:3478",
  "stun:stun.chat.bilibili.com:3478",
  "stun:stun.cloudflare.com:3478",
];

export const DC_KIND_CONTROL = 0x00;
export const DC_KIND_VIDEO = 0x01;
export const DC_KIND_AUDIO_DG = 0x02;
export const DC_KIND_BULK = 0x03;

const FRAME_FLAG_KEYFRAME = 0x01;

/**
 * 判断候选 IP 是否属于内网私网地址，用于区分 `p2p_lan` 与 `p2p_wan`。
 */
function isPrivateIp(ip) {
  if (!ip) return false;
  if (ip === "127.0.0.1" || ip === "::1" || ip.endsWith(".local")) return true;
  if (ip.startsWith("192.168.") || ip.startsWith("10.")) return true;
  const m = ip.match(/^172\.(\d+)\./);
  return Boolean(m && Number(m[1]) >= 16 && Number(m[1]) <= 31);
}

/**
 * 封装单会话的 `RTCPeerConnection` 与三条 DataChannel 生命周期。
 */
export class WebRtcP2pUpgrade {
  constructor({
    wasm,
    getDisplays,
    getActiveDisplayId,
    sendSignal,
    requestIdr,
    onControl,
    onVideo,
    onDatagram,
    onReady,
    onFallback,
    onPathStats,
  }) {
    this.wasm = wasm;
    this.getDisplays = getDisplays;
    this.getActiveDisplayId = getActiveDisplayId;
    this.sendSignal = sendSignal;
    this.requestIdr = requestIdr;
    this.onControl = onControl;
    this.onVideo = onVideo;
    this.onDatagram = onDatagram;
    this.onReady = onReady;
    this.onFallback = onFallback;
    this.onPathStats = onPathStats;

    this.pc = null;
    this.dcCtrl = null;
    this.dcBulk = null;
    this.dcMedia = null;
    this.ctrlReasm = null;
    this.bulkReasm = null;
    this.videoReasm = null;
    this.audioReasm = null;
    this.active = false;
    this.closed = false;

    this.msgIdSeq = 1;
    this.nextBulkStreamId = 1; // 浏览器恒用奇数，避免与被控端偶数冲突
    this.bulkSubstreams = new Map();
    this.pFrameLockedDisplays = new Set();
    this.pendingRemoteCandidates = [];
    this.remoteDescApplied = false;
    this.fallbackTimer = null;
  }

  /**
   * 判断三条核心 DataChannel 是否全部处于 `open` 就绪态。
   */
  areAllChannelsOpen() {
    return (
      this.dcCtrl?.readyState === "open" &&
      this.dcBulk?.readyState === "open" &&
      this.dcMedia?.readyState === "open"
    );
  }

  /**
   * 仅短暂等待首批 ICE 候选；2.5s 后仍保留连接，让迟到的通道可以升级。
   */
  async start(customIce) {
    if (this.closed || typeof RTCPeerConnection === "undefined") {
      this.triggerFallback(true, "unsupported");
      return;
    }

    const iceServers = [{ urls: PUBLIC_STUN_URLS }];
    if (customIce?.url && customIce.url.trim()) {
      const entry = { urls: customIce.url.trim() };
      if (customIce.username) entry.username = customIce.username.trim();
      if (customIce.credential) entry.credential = customIce.credential.trim();
      iceServers.push(entry);
    }

    this.ctrlReasm = new this.wasm.WasmDcReassembler();
    this.bulkReasm = new this.wasm.WasmDcReassembler();
    this.videoReasm = new this.wasm.WasmDcReassembler();
    this.audioReasm = new this.wasm.WasmDcReassembler();

    const pc = new RTCPeerConnection({ iceServers, bundlePolicy: "max-bundle" });
    this.pc = pc;
    this.offerSent = false;
    this.fallbackTerminal = false;
    this.remoteDescApplied = false;
    this.pendingRemoteCandidates = [];

    const dcCtrl = pc.createDataChannel("nndesk-ctrl", { ordered: true });
    dcCtrl.binaryType = "arraybuffer";
    const dcBulk = pc.createDataChannel("nndesk-bulk", { ordered: true });
    dcBulk.binaryType = "arraybuffer";
    dcBulk.bufferedAmountLowThreshold = BULK_LOW_WATER_BYTES;
    const dcMedia = pc.createDataChannel("nndesk-media", { ordered: false, maxRetransmits: 0 });
    dcMedia.binaryType = "arraybuffer";

    this.dcCtrl = dcCtrl;
    this.dcBulk = dcBulk;
    this.dcMedia = dcMedia;

    const checkReady = () => {
      if (
        !this.closed &&
        !this.fallbackTerminal &&
        !this.active &&
        dcCtrl.readyState === "open" &&
        dcBulk.readyState === "open" &&
        dcMedia.readyState === "open"
      ) {
        this.active = true;
        if (this.fallbackTimer) {
          clearTimeout(this.fallbackTimer);
          this.fallbackTimer = null;
        }
        this.sendSignal("UpgradeReady", "dc_ready");
        this.inspectPath();
        this.onReady?.();
      }
    };
    dcCtrl.onopen = checkReady;
    dcBulk.onopen = checkReady;
    dcMedia.onopen = checkReady;

    dcCtrl.onmessage = (ev) => this.handleCtrlChunk(ev);
    dcBulk.onmessage = (ev) => this.handleBulkChunk(ev);
    dcMedia.onmessage = (ev) => this.handleMediaChunk(ev);

    const onDrop = () => {
      if (!this.closed && this.active) {
        this.active = false;
        this.triggerFallback(true, "dc_closed");
      }
    };
    dcCtrl.onclose = onDrop;
    dcBulk.onclose = onDrop;
    dcMedia.onclose = onDrop;

    pc.onicecandidate = (ev) => {
      // Offer 发出前 150ms 收集到的候选已内联在 pc.localDescription.sdp 中，延后再 trickle 防被控端桥尚未建立而丢失
      if (this.closed || !this.offerSent) return;
      if (!ev.candidate || !ev.candidate.candidate) {
        this.sendSignal("EndOfCandidates", "");
        return;
      }
      this.sendSignal(
        "IceCandidate",
        ev.candidate.candidate,
        ev.candidate.sdpMid || "0",
        ev.candidate.sdpMLineIndex ?? 0
      );
    };

    pc.oniceconnectionstatechange = () => {
      if (this.closed) return;
      const st = pc.iceConnectionState;
      if (st === "connected" || st === "completed") this.inspectPath();
      else if (st === "failed") {
        this.active = false;
        this.triggerFallback(true, "ice_failed");
      } else if ((st === "disconnected" || st === "closed") && this.active) {
        this.active = false;
        this.triggerFallback(true, "ice_disconnected");
      }
    };

    const offer = await pc.createOffer();
    if (this.closed) return;
    await pc.setLocalDescription(offer);
    if (this.closed) return;
    await new Promise((resolve) => {
      if (pc.iceGatheringState === "complete") return resolve();
      const onGatheringChange = () => {
        if (pc.iceGatheringState === "complete") this.finishIceWait();
      };
      this.finishIceWait = () => {
        clearTimeout(timer);
        pc.removeEventListener("icegatheringstatechange", onGatheringChange);
        this.finishIceWait = null;
        resolve();
      };
      const timer = setTimeout(this.finishIceWait, 150);
      pc.addEventListener("icegatheringstatechange", onGatheringChange);
    });
    if (this.closed) return;
    this.offerSent = true;
    this.sendSignal("Offer", pc.localDescription.sdp);
    if (pc.iceGatheringState === "complete") {
      this.sendSignal("EndOfCandidates", "");
    }

    this.fallbackTimer = setTimeout(() => {
      if (!this.closed && !this.active) this.triggerFallback(false, "soft_timeout");
    }, 2500);
  }

  /**
   * 处理远端通过 Plane 0 发回的 `WebRtcSignal`。
   */
  async handleSignal(sig) {
    if (this.closed || !this.pc) return;
    if (sig.kind === "Answer" && sig.payload) {
      try {
        await this.pc.setRemoteDescription({ type: "answer", sdp: sig.payload });
        this.remoteDescApplied = true;
        for (const c of this.pendingRemoteCandidates) {
          await this.pc.addIceCandidate(c).catch(() => {});
        }
        this.pendingRemoteCandidates = [];
      } catch {
        this.triggerFallback(true, "sdp_error");
      }
    } else if (sig.kind === "IceCandidate" && sig.payload) {
      const init = {
        candidate: sig.payload,
        sdpMid: sig.mid || "0",
        sdpMLineIndex: sig.mline_index ?? 0,
      };
      if (this.remoteDescApplied) await this.pc.addIceCandidate(init).catch(() => {});
      else this.pendingRemoteCandidates.push(init);
    } else if (sig.kind === "UpgradeReady") {
      this.inspectPath();
    } else if (sig.kind === "FallbackRelay") {
      const reason = String(sig.payload || "host_fallback");
      const isSoftNotice = reason === "soft_timeout" || reason === "soft_delay";
      if (isSoftNotice && (this.active || this.areAllChannelsOpen())) {
        // 避免 ~2.5s 竞态脑裂：通道已就绪时忽略迟到的软回退提示并重确认 UpgradeReady
        this.sendSignal("UpgradeReady", "dc_already_open");
        return;
      }
      this.triggerFallback(!isSoftNotice, reason, false);
    }
  }

  /**
   * 尝试经 `nndesk-ctrl` 发送 15 KiB 分片控制帧；通道未就绪返回 `false`。
   */
  trySendControl(framedBytes) {
    if (!this.active || !this.dcCtrl || this.dcCtrl.readyState !== "open") return false;
    try {
      const chunks = this.wasm.wasm_split_dc_chunks(DC_KIND_CONTROL, this.msgIdSeq++, framedBytes);
      for (const c of chunks) this.dcCtrl.send(c);
      return true;
    } catch {
      return false;
    }
  }

  /**
   * 尝试经 `nndesk-media` 发送 Plane 1 Datagram（鼠标移动 / RTT 探测）。
   */
  trySendDatagram(packetBytes) {
    if (!this.active || !this.dcMedia || this.dcMedia.readyState !== "open") return false;
    try {
      const chunks = this.wasm.wasm_split_dc_chunks(DC_KIND_AUDIO_DG, this.msgIdSeq++, packetBytes);
      for (const c of chunks) this.dcMedia.send(c);
      return true;
    } catch {
      return false;
    }
  }

  /**
   * 在 `nndesk-bulk` 通道上分配奇数 `stream_id` 打开带背压保护的多路复用子流。
   */
  openBulkSubstream(channelKind) {
    if (!this.active || !this.dcBulk || this.dcBulk.readyState !== "open") return null;
    const streamId = this.nextBulkStreamId;
    this.nextBulkStreamId += 2;
    const sendFn = async (kind, sid, framedBulk, signal = null) => {
      if (this.closed || !this.dcBulk || this.dcBulk.readyState !== "open") {
        throw new Error("WebRTC bulk 通道已断开");
      }
      const muxed = this.wasm.wasm_wrap_webrtc_bulk(kind, sid, framedBulk);
      const chunks = this.wasm.wasm_split_dc_chunks(DC_KIND_BULK, this.msgIdSeq++, muxed);
      for (const c of chunks) {
        if (this.closed) throw new Error("WebRTC bulk 通道已关闭");
        await waitDataChannelDrain(this.dcBulk, BULK_HIGH_WATER_BYTES, BULK_LOW_WATER_BYTES, signal);
        this.dcBulk.send(c);
      }
    };
    const sub = new WebRtcBulkSubstream(streamId, channelKind, sendFn, (sid) => {
      this.bulkSubstreams.delete(sid);
    });
    this.bulkSubstreams.set(streamId, sub);
    return sub;
  }

  handleCtrlChunk(ev) {
    if (this.closed || !(ev.data instanceof ArrayBuffer) || !this.ctrlReasm) return;
    try {
      const res = this.ctrlReasm.push(new Uint8Array(ev.data));
      if (res.done && res.kind === DC_KIND_CONTROL) {
        const msgObj = this.wasm.wasm_decode_control_frame(res.payload);
        if (msgObj !== undefined) this.onControl?.(msgObj, res.payload);
      }
    } catch {}
  }

  handleBulkChunk(ev) {
    if (this.closed || !(ev.data instanceof ArrayBuffer) || !this.bulkReasm) return;
    try {
      const res = this.bulkReasm.push(new Uint8Array(ev.data));
      if (res.done && res.kind === DC_KIND_BULK) {
        const unwrapped = this.wasm.wasm_unwrap_webrtc_bulk(res.payload);
        this.bulkSubstreams.get(unwrapped.stream_id)?.pushFrame(unwrapped.frame);
      }
    } catch {}
  }

  /**
   * 按 9B 分片头首字节将视频与音频/Datagram 拆入独立重组器，避免音频丢片或新关键帧淘汰旧残片触发全屏 IDR 风暴。
   */
  handleMediaChunk(ev) {
    if (this.closed || !(ev.data instanceof ArrayBuffer)) return;
    const raw = new Uint8Array(ev.data);
    if (raw.byteLength < 9) return;
    const chunkKind = raw[0];
    try {
      if (chunkKind === DC_KIND_AUDIO_DG) {
        if (!this.audioReasm) return;
        const res = this.audioReasm.push(raw);
        if (res.done && res.kind === DC_KIND_AUDIO_DG) this.onDatagram?.(res.payload);
        return;
      }
      if (chunkKind !== DC_KIND_VIDEO || !this.videoReasm) return;
      const res = this.videoReasm.push(raw);
      if (!res.done) {
        if (res.dropped_delta > 0) {
          const targetId = this.getActiveDisplayId?.() ?? this.getDisplays()?.[0]?.id ?? 0;
          this.pFrameLockedDisplays.add(targetId);
          this.requestIdr(targetId, 1);
        }
        return;
      }
      const h = this.wasm.wasm_parse_video_header(res.payload);
      const isKey = (h.flags & FRAME_FLAG_KEYFRAME) !== 0;
      if (isKey) {
        // 新关键帧到达会正常淘汰旧残缺 P 帧，直接解锁该屏绝不误发 IDR
        this.pFrameLockedDisplays.delete(h.display_id);
      } else if (res.dropped_delta > 0 || this.pFrameLockedDisplays.has(h.display_id)) {
        this.pFrameLockedDisplays.add(h.display_id);
        this.requestIdr(h.display_id, 1);
        return;
      }
      const body = res.payload.subarray(h.header_len, h.header_len + h.payload_len);
      this.onVideo?.({
        frameSeq: h.frame_seq,
        timestampUs: h.capture_timestamp_us,
        displayId: h.display_id,
        codec: h.codec,
        flags: h.flags,
        encodeTimeUs: h.encode_time_us,
        payload: body,
      });
    } catch {}
  }

  /** 本地与远端的软超时只通知一次；后续硬超时仍须释放连接。 */
  triggerFallback(hardTeardown, reason, notifyHost = true) {
    if (this.closed || (!hardTeardown && this.softFallbackReported)) return;
    if (this.fallbackTimer) {
      clearTimeout(this.fallbackTimer);
      this.fallbackTimer = null;
    }
    this.active = false;
    this.videoReasm?.reset();
    this.audioReasm?.reset();
    this.pFrameLockedDisplays.clear();
    if (hardTeardown) {
      this.fallbackTerminal = true;
      if (notifyHost) this.sendSignal("FallbackRelay", reason || "fallback");
      this.onFallback?.(reason);
      // 硬回退必须立即释放 RTCPeerConnection 与 DataChannel，杜绝泄漏 UDP 套接字及迟到 onopen 脑裂复燃
      this.close();
      return;
    }
    this.softFallbackReported = true;
    this.onFallback?.(reason);
  }

  /** 通道就绪后才报告 P2P 路径，防止迟到的统计结果覆盖中继状态。 */
  async inspectPath() {
    if (!this.active || !this.pc || this.closed) return;
    try {
      const stats = await this.pc.getStats();
      if (!this.active || this.closed) return;
      let selected = null;
      const cands = new Map();
      stats.forEach((r) => {
        if (r.type === "remote-candidate" || r.type === "local-candidate") cands.set(r.id, r);
        if (r.type === "candidate-pair" && (r.nominated || r.state === "succeeded")) {
          if (!selected || r.nominated) selected = r;
        }
      });
      let linkMode = "p2p_wan";
      let rttMs = 0;
      if (selected) {
        const remote = cands.get(selected.remoteCandidateId);
        const ip = remote?.address || remote?.ip || "";
        linkMode = remote?.candidateType === "host" && isPrivateIp(ip) ? "p2p_lan" : "p2p_wan";
        if (typeof selected.currentRoundTripTime === "number") {
          rttMs = Math.max(1, Math.round(selected.currentRoundTripTime * 1000));
        }
      }
      this.onPathStats?.(linkMode, rttMs);
    } catch {}
  }

  /**
   * 先解除 ICE 等待，避免拆除连接后仍有计时器或未结束的协商。
   */
  close() {
    if (this.closed) return;
    this.closed = true;
    this.finishIceWait?.();
    if (this.fallbackTimer) clearTimeout(this.fallbackTimer);
    this.fallbackTimer = null;
    for (const sub of this.bulkSubstreams.values()) sub.finish();
    this.bulkSubstreams.clear();
    for (const dc of [this.dcCtrl, this.dcBulk, this.dcMedia]) {
      try { dc?.close(); } catch {}
    }
    try { this.pc?.close(); } catch {}
    this.ctrlReasm?.free?.();
    this.bulkReasm?.free?.();
    this.videoReasm?.free?.();
    this.audioReasm?.free?.();
    this.pc = this.dcCtrl = this.dcBulk = this.dcMedia = null;
    this.ctrlReasm = this.bulkReasm = this.videoReasm = this.audioReasm = null;
    this.active = false;
  }
}

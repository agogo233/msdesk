// @author kongweiguang
// Scheme B WebRTC P2P DataChannel 升级与热回退子引擎：
// - 内置小米/腾讯/B站/CF 公共 STUN + 可选自定义 ICE；
// - 创建 `nndesk-ctrl`（ordered）、`nndesk-bulk`（ordered，奇数 stream_id 多路复用）与
//   低延迟部分可靠 `nndesk-media`（ordered: false, maxRetransmits: 0，彻底消除 SCTP 队头阻塞）；
// - 缺片立刻按 display_id 锁死 P 帧并触发 RequestIdr；2.5s 软回退不拆桥，ICE 断开无缝热回退。

export const PUBLIC_STUN_URLS = [
  "stun:stun.miwifi.com:3478",
  "stun:stun.qq.com:3478",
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
   * 写入已编码的 `BulkFrame`（经 `[1B kind][4B BE stream_id]` 封包并 15 KiB 分片发送）。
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

/**
 * 封装单会话的 `RTCPeerConnection` 与三条 DataChannel 生命周期。
 */
export class WebRtcP2pUpgrade {
  constructor({
    wasm,
    getDisplays,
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
    this.mediaReasm = null;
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
   * 启动 WebRTC Offer 协商与 2.5s 软回退计时器。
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
    this.mediaReasm = new this.wasm.WasmDcReassembler();

    const pc = new RTCPeerConnection({ iceServers, bundlePolicy: "max-bundle" });
    this.pc = pc;
    this.remoteDescApplied = false;
    this.pendingRemoteCandidates = [];

    const dcCtrl = pc.createDataChannel("nndesk-ctrl", { ordered: true });
    dcCtrl.binaryType = "arraybuffer";
    const dcBulk = pc.createDataChannel("nndesk-bulk", { ordered: true });
    dcBulk.binaryType = "arraybuffer";
    const dcMedia = pc.createDataChannel("nndesk-media", { ordered: false, maxRetransmits: 0 });
    dcMedia.binaryType = "arraybuffer";

    this.dcCtrl = dcCtrl;
    this.dcBulk = dcBulk;
    this.dcMedia = dcMedia;

    const checkReady = () => {
      if (
        !this.closed &&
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
      if (this.closed) return;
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
    await pc.setLocalDescription(offer);
    await new Promise((resolve) => {
      if (pc.iceGatheringState === "complete") return resolve();
      const t = setTimeout(resolve, 150);
      pc.addEventListener(
        "icegatheringstatechange",
        () => {
          if (pc.iceGatheringState === "complete") {
            clearTimeout(t);
            resolve();
          }
        },
        { once: true }
      );
    });
    if (this.closed) return;
    this.sendSignal("Offer", pc.localDescription.sdp);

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
      this.triggerFallback(false, sig.payload || "host_fallback");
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
    const sendFn = async (kind, sid, framedBulk) => {
      if (!this.dcBulk || this.dcBulk.readyState !== "open") {
        throw new Error("WebRTC bulk 通道已断开");
      }
      if (this.dcBulk.bufferedAmount > 1024 * 1024) {
        this.dcBulk.bufferedAmountLowThreshold = 256 * 1024;
        await new Promise((resolve) => {
          const onLow = () => {
            this.dcBulk?.removeEventListener("bufferedamountlow", onLow);
            resolve();
          };
          this.dcBulk.addEventListener("bufferedamountlow", onLow, { once: true });
          setTimeout(onLow, 200);
        });
      }
      const muxed = this.wasm.wasm_wrap_webrtc_bulk(kind, sid, framedBulk);
      const chunks = this.wasm.wasm_split_dc_chunks(DC_KIND_BULK, this.msgIdSeq++, muxed);
      for (const c of chunks) this.dcBulk.send(c);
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

  handleMediaChunk(ev) {
    if (this.closed || !(ev.data instanceof ArrayBuffer) || !this.mediaReasm) return;
    try {
      const res = this.mediaReasm.push(new Uint8Array(ev.data));
      if (res.dropped_delta > 0) {
        for (const d of this.getDisplays()) {
          this.pFrameLockedDisplays.add(d.id);
          this.requestIdr(d.id, 1);
        }
      }
      if (!res.done) return;
      if (res.kind === DC_KIND_VIDEO) {
        const h = this.wasm.wasm_parse_video_header(res.payload);
        const isKey = (h.flags & FRAME_FLAG_KEYFRAME) !== 0;
        if (isKey) this.pFrameLockedDisplays.delete(h.display_id);
        else if (this.pFrameLockedDisplays.has(h.display_id)) {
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
      } else if (res.kind === DC_KIND_AUDIO_DG) {
        this.onDatagram?.(res.payload);
      }
    } catch {}
  }

  triggerFallback(hardTeardown, reason) {
    if (this.closed) return;
    if (this.fallbackTimer) {
      clearTimeout(this.fallbackTimer);
      this.fallbackTimer = null;
    }
    this.active = false;
    this.mediaReasm?.reset();
    this.pFrameLockedDisplays.clear();
    if (hardTeardown) {
      this.sendSignal("FallbackRelay", reason || "fallback");
      for (const sub of this.bulkSubstreams.values()) sub.finish();
      this.bulkSubstreams.clear();
    }
    this.onFallback?.(reason);
  }

  async inspectPath() {
    if (!this.pc || this.closed) return;
    try {
      const stats = await this.pc.getStats();
      let selected = null;
      const cands = new Map();
      stats.forEach((r) => {
        if (r.type === "remote-candidate" || r.type === "local-candidate") cands.set(r.id, r);
        if (r.type === "candidate-pair" && (r.nominated || r.state === "succeeded")) {
          if (!selected || r.nominated) selected = r;
        }
      });
      let linkMode = this.active ? "p2p_wan" : "relay";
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
   * 销毁连接、所有 DataChannel 与 WASM 分片重组器实例。
   */
  close() {
    if (this.closed) return;
    this.closed = true;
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
    this.mediaReasm?.free?.();
    this.pc = this.dcCtrl = this.dcBulk = this.dcMedia = null;
    this.ctrlReasm = this.bulkReasm = this.mediaReasm = null;
    this.active = false;
  }
}

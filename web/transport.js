// @author kongweiguang
// Scheme B 混合传输协调器：按需懒加载 WASM → `iroh-relay` 四平面建连鉴权 → 后台并发
// 委托 `WebRtcP2pUpgrade`（`webrtc_p2p.js`）完成零中继 P2P 升级与断线无缝热回退。

import { raceWithAbort } from "./webrtc_bulk.js";
import { WebRtcP2pUpgrade } from "./webrtc_p2p.js";

// 由 build.ps1 / build.sh 按产物内容哈希注入，确保 JS 胶水与 .wasm 原子成对加载，零版本失配
const WASM_BUILD_ID = "__NNDESK_BUILD_ID__";
let wasmModulePromise = null;

/**
 * 按需懒加载 WASM 模块（带构建哈希查询串与 SW 原子绑定），避免发版升级后胶水与二进制错配。
 */
export async function ensureWasmLoaded() {
  if (!wasmModulePromise) {
    wasmModulePromise = (async () => {
      const suffix = WASM_BUILD_ID && !WASM_BUILD_ID.startsWith("__") ? `?v=${WASM_BUILD_ID}` : "";
      const mod = await import(`./pkg/nndesk_web.js${suffix}`);
      await mod.default({
        module_or_path: new URL(`./pkg/nndesk_web_bg.wasm${suffix}`, import.meta.url),
      });
      return mod;
    })().catch((err) => {
      // 首次拉取遇瞬时网络波动时立即清空缓存，允许后续点击自愈重试而非永久卡死
      wasmModulePromise = null;
      throw err;
    });
  }
  return wasmModulePromise;
}

/**
 * 统一解析当前浏览器所在的平台标识（与后端 `DeviceOs` 枚举对齐，供注册、展示与按键映射复用）。
 */
export function detectPlatformOs() {
  const ua = (typeof navigator !== "undefined" && navigator.userAgent) || "";
  if (/iPhone|iPad/i.test(ua)) return "ios";
  if (/Android/i.test(ua)) return "android";
  if (/Macintosh|Mac OS X/i.test(ua)) return "macos";
  if (/Windows/i.test(ua)) return "windows";
  return "linux";
}

/**
 * 探测当前浏览器的可读设备名称（用于 `HandshakeHello.client_name` 与账号主控节点注册）。
 */
export function detectBrowserClientName() {
  const ua = (typeof navigator !== "undefined" && navigator.userAgent) || "";
  let browser = "Browser";
  if (ua.includes("Edg/")) browser = "Edge";
  else if (ua.includes("Chrome/")) browser = "Chrome";
  else if (ua.includes("Firefox/")) browser = "Firefox";
  else if (ua.includes("Safari/")) browser = "Safari";

  const osLabels = { ios: "iOS", android: "Android", macos: "macOS", windows: "Win", linux: "Linux" };
  const os = osLabels[detectPlatformOs()] || "";
  return os ? `nnDesk Web (${browser}·${os})` : `nnDesk Web (${browser})`;
}

/**
 * 探测当前浏览器快捷键映射 OS 标识（iOS 复用 macOS Cmd 映射，Android 复用 Linux Ctrl 映射）。
 */
export function detectBrowserOs() {
  const platform = detectPlatformOs();
  if (platform === "ios" || platform === "macos") return "macos";
  if (platform === "windows") return "windows";
  return "linux";
}

/** 将网页画质选项编码为协议已有的档位。14 Mbps 保持默认档，其他码率随自定义配置下发。 */
export function buildProfileUpdate({ maxBitrateKbps, targetFps, useHevc, audioEnabled }) {
  return {
    UpdateProfile: {
      quality_preset: maxBitrateKbps === 14_000 ? "Balanced" : "Custom",
      target_fps: targetFps,
      min_bitrate_kbps: Math.min(2000, maxBitrateKbps),
      max_bitrate_kbps: maxBitrateKbps,
      bitrate_mode: maxBitrateKbps === 14_000 ? "Auto" : "Custom",
      preferred_codec: useHevc ? "Hevc" : "H264",
      chroma: "Yuv420",
      color_depth: "Bit8",
      cursor_mode: "DesktopLocal",
      audio_enabled: audioEnabled,
      clipboard_sync: true,
    },
  };
}

/**
 * nnDesk 浏览器混合传输客户端：对外暴露统一的控制/数据报/批量流收发接口。
 */
export class NnDeskHybridTransport {
  constructor(callbacks, wasm = null) {
    this.callbacks = callbacks || {};
    this.wasm = wasm;
    this.iroh = null;
    this.webrtc = null;

    this.p2pActive = false;
    this.linkMode = "connecting"; // "connecting" | "p2p_lan" | "p2p_wan" | "relay"
    this.rttMs = 0;
    this.lastHostEncodeUs = 0;
    this.bootstrap = null;
    this.closed = false;
    this.sessionAbort = null;

    this.pingSeq = 1;
    this.pingTimer = null;
    this.lastIdrReqAt = new Map();
  }

  /**
   * 建立到远端主机的完整会话：懒加载 WASM → `iroh-relay` 握手协商 → 并发竞速 WebRTC P2P。
   */
  async connect(opts) {
    if (this.sessionAbort) throw new Error("会话正在连接或已连接");
    this.closed = false;
    this.linkMode = "connecting";
    const session = new AbortController();
    this.sessionAbort = session;
    try {
      return await this.connectWithSignal(opts, session.signal);
    } catch (err) {
      if (this.sessionAbort === session) this.close();
      throw err;
    }
  }

  /** 关闭时中止本轮 WASM 拨号，防止旧握手在立即重连后继续占用同一个中继身份。 */
  async connectWithSignal(opts, signal) {
    const onStep = (step, detail) => this.callbacks.onStep?.(step, detail);

    onStep("loading_wasm", "正在加载零依赖 WASM 加密与协议内核...");
    this.wasm ??= await ensureWasmLoaded();
    if (signal.aborted) throw new Error("连接已取消");
    const identity = this.wasm.get_or_create_browser_identity();

    const relayUrls = (opts.relayUrls || []).map((u) => String(u || "").trim()).filter(Boolean);
    const connectCfg = {
      endpoint_id: opts.endpointId,
      relay_urls: relayUrls,
      secret_key_hex: identity.secret_key_hex,
      client_name: opts.clientName || detectBrowserClientName(),
      client_os: detectBrowserOs(),
      auth_method: opts.authMethod || "",
      credential: opts.credential || "",
      view_only: Boolean(opts.viewOnly),
      text_mode: opts.textMode === true,
      supports_hevc: Boolean(opts.supportsHevc),
      audio_enabled: opts.audioEnabled !== false,
      target_fps: opts.targetFps || 60,
      max_bitrate_kbps: opts.maxBitrateKbps || 20_000,
      force_takeover: Boolean(opts.forceTakeover),
    };

    onStep("iroh", "正在通过加密中继建连并执行挑战响应鉴权...");
    // closed 在重连时会恢复，只有本次会话自己的 signal 能隔离上一轮迟到的消息。
    const onControl = (msgObj, rawBytes) => {
      if (!signal.aborted) this.handleIncomingControl(msgObj, rawBytes, "iroh");
    };
    const onVideo = (seq, tsUs, displayId, codec, flags, encodeTimeUs, payload) => {
      if (signal.aborted) return;
      this.lastHostEncodeUs = encodeTimeUs || this.lastHostEncodeUs;
      this.callbacks.onVideoFrame?.({
        frameSeq: seq,
        timestampUs: tsUs,
        displayId,
        codec,
        flags,
        encodeTimeUs,
        payload,
      });
    };
    const onDatagram = (rawBytes) => {
      if (!signal.aborted) this.handleIncomingDatagram(rawBytes);
    };
    const onStatus = (state, detail) => {
      if (signal.aborted) return;
      if (state === "disconnected") {
        this.close(false);
        this.callbacks.onDisconnected?.(detail);
      } else {
        this.callbacks.onStatus?.(state, detail);
      }
    };

    const iroh = await this.wasm.NnDeskIrohSession.connect(
      JSON.stringify(connectCfg),
      onControl,
      onVideo,
      onDatagram,
      onStatus,
      signal
    );
    if (signal.aborted) {
      try { iroh.close(); } catch {}
      throw new Error("连接已取消");
    }
    this.iroh = iroh;

    this.bootstrap = JSON.parse(this.iroh.bootstrap_json() || "{}");
    this.linkMode = "relay";
    this.emitTelemetry();

    if (!opts.forceRelay) {
      onStep("webrtc", "控制通道就绪，后台竞速 WebRTC P2P 零中继直连...");
      this.webrtc = new WebRtcP2pUpgrade({
        wasm: this.wasm,
        getDisplays: () => this.bootstrap?.displays || [{ id: 0 }],
        getActiveDisplayId: () => this.callbacks.getActiveDisplayId?.() ?? this.bootstrap?.displays?.[0]?.id ?? 0,
        sendSignal: (k, p, mid, ml) => {
          if (!signal.aborted) this.sendWebRtcSignal(k, p, mid, ml);
        },
        requestIdr: (dispId, code) => {
          if (!signal.aborted) this.requestIdrThrottled(dispId, code);
        },
        onControl: (msg, raw) => {
          if (!signal.aborted) this.handleIncomingControl(msg, raw, "webrtc");
        },
        onVideo: (pkt) => {
          if (signal.aborted) return;
          this.lastHostEncodeUs = pkt.encodeTimeUs || this.lastHostEncodeUs;
          this.callbacks.onVideoFrame?.(pkt);
        },
        onDatagram,
        onReady: () => {
          if (signal.aborted) return;
          this.p2pActive = true;
          this.emitTelemetry();
          this.callbacks.onTransportUpgraded?.();
        },
        onFallback: (reason) => {
          if (signal.aborted) return;
          this.p2pActive = false;
          this.linkMode = "relay";
          this.emitTelemetry();
          this.callbacks.onRelayFallback?.(reason);
        },
        onPathStats: (mode, rtt) => {
          if (signal.aborted) return;
          this.linkMode = mode;
          if (rtt > 0) this.rttMs = rtt;
          this.emitTelemetry();
        },
      });
      this.webrtc.start(opts.customIce).catch((err) => {
        if (signal.aborted) return;
        console.warn("[nnDesk WebRTC] 升级失败，保持 iroh-relay：", err);
        this.webrtc?.triggerFallback(true, "init_error");
      });
    }

    this.pingTimer = setInterval(() => {
      if (signal.aborted || !this.wasm) return;
      const nowUs = Math.round(performance.now() * 1000);
      this.sendDatagramBytes(this.wasm.wasm_encode_telemetry_ping_dg(this.pingSeq++, nowUs));
    }, 2000);

    return { bootstrap: this.bootstrap, localEndpointId: identity.endpoint_id };
  }

  /**
   * 节流向被控端发送 `RequestIdr`（200ms 合并窗口防信令风暴）。
   */
  requestIdrThrottled(displayId, reasonCode = 1) {
    if (this.closed || !this.wasm) return;
    const now = performance.now();
    const prev = this.lastIdrReqAt.get(displayId);
    if (prev !== undefined && now - prev < 200) return;
    this.lastIdrReqAt.set(displayId, now);
    this.sendControlBytes(this.wasm.wasm_encode_request_idr(displayId, reasonCode));
  }

  /**
   * 始终经 `iroh` Plane 0 发送 `WebRtcSignal`（保障信令通道独立于 DataChannel 存活）。
   */
  sendWebRtcSignal(kind, payload, mid = null, mlineIndex = null) {
    if (!this.iroh || !this.wasm || this.closed) return;
    try {
      this.iroh.send_control_bytes(
        this.wasm.wasm_encode_webrtc_signal(kind, payload || "", mid, mlineIndex)
      );
    } catch {}
  }

  /**
   * 统一分发入站 Plane 0 控制消息：拦截 `WebRtcSignal` 与 `Ping`（沿原路立即回传 `Pong` 供被控端测算 P2P RTT）。
   */
  handleIncomingControl(msgObj, _rawBytes, source) {
    if (this.closed || !msgObj || typeof msgObj !== "object") return;
    if (msgObj.WebRtcSignal) {
      this.webrtc?.handleSignal(msgObj.WebRtcSignal);
      return;
    }
    if (msgObj.SessionTakenOver) {
      const info = msgObj.SessionTakenOver;
      const byClientName = String(info.by_client_name || "").trim();
      const reason = String(info.reason || "").trim();
      // 先关闭传输以中止底层 QUIC 断连回调覆盖原因，再通知 UI 停音视频与输入并严禁自动重连。
      this.close(false);
      if (typeof this.callbacks.onTakenOver === "function") {
        this.callbacks.onTakenOver({ byClientName, reason });
      } else {
        this.callbacks.onDisconnected?.(
          byClientName ? `当前远控已被您的另一台设备「${byClientName}」接管` : "当前远控已被其他设备接管"
        );
      }
      return;
    }
    if (msgObj.Ping && this.wasm) {
      const rxUs = Math.round(performance.now() * 1000);
      try {
        const pongBytes = this.wasm.wasm_encode_pong(
          msgObj.Ping.seq ?? 0,
          msgObj.Ping.client_ts_us ?? 0,
          rxUs
        );
        if (source === "webrtc" && this.webrtc?.trySendControl(pongBytes)) return;
        this.iroh?.send_control_bytes(pongBytes);
      } catch {}
      return;
    }
    if (msgObj.Pong) {
      const nowUs = Math.round(performance.now() * 1000);
      const rtt = Math.max(1, Math.round((nowUs - (msgObj.Pong.client_ts_us || 0)) / 1000));
      if (rtt < 10_000) {
        this.rttMs = rtt;
        this.emitTelemetry();
      }
      return;
    }
    this.callbacks.onControlEvent?.(msgObj, source);
  }

  /**
   * 解析入站 Plane 1 二进制 Datagram（48kHz Opus 音频 / TelemetryPong）。
   */
  handleIncomingDatagram(rawBytes) {
    if (this.closed || !this.wasm) return;
    try {
      const pkt = this.wasm.wasm_parse_datagram(rawBytes);
      if (pkt.kind === "opus_audio") {
        this.callbacks.onOpusAudio?.(pkt);
      } else if (pkt.kind === "telemetry_pong") {
        const nowUs = Math.round(performance.now() * 1000);
        const rtt = Math.max(1, Math.round((nowUs - pkt.client_ts_us) / 1000));
        if (rtt < 10_000) this.rttMs = rtt;
        if (pkt.host_encode_us > 0) this.lastHostEncodeUs = pkt.host_encode_us;
        this.emitTelemetry();
      }
    } catch {}
  }

  /**
   * 发送已编码的 Plane 0 控制帧：P2P 就绪优先走 `nndesk-ctrl`，否则走 `iroh` Plane 0。
   */
  sendControlBytes(framedBytes) {
    if (this.closed || !framedBytes) return;
    if (this.webrtc?.trySendControl(framedBytes)) return;
    if (this.iroh) {
      try { this.iroh.send_control_bytes(framedBytes); } catch {}
    }
  }

  /**
   * 发送结构化 `ControlMessage` 对象（经 WASM `postcard` 编码）。
   */
  sendControlMsg(msgObj) {
    if (!this.wasm || this.closed) return;
    this.sendControlBytes(this.wasm.wasm_encode_control_msg(msgObj));
  }

  /**
   * 发送 Plane 1 二进制 Datagram（高频鼠标移动 / RTT 探测）。
   */
  sendDatagramBytes(packetBytes) {
    if (this.closed || !packetBytes) return;
    if (this.webrtc?.trySendDatagram(packetBytes)) return;
    if (this.iroh) {
      try { this.iroh.send_datagram_bytes(packetBytes); } catch {}
    }
  }

  /**
   * 打开一条 Plane 3 流式批量双向子流（优先 `nndesk-bulk` P2P，否则回退 `iroh` QUIC Plane 3）。
   */
  async openBulkStream(channelKind) {
    if (this.closed || !this.wasm) throw new Error("会话未连接");
    const webrtcSub = this.webrtc?.openBulkSubstream(channelKind);
    if (webrtcSub) return webrtcSub;

    const rawStream = await this.iroh.open_bulk_stream(channelKind);
    const wasm = this.wasm;
    return {
      async sendFrameBytes(framedBytes, signal = null) {
        await raceWithAbort(rawStream.send_frame(framedBytes), signal);
      },
      async recvFrameObj(signal = null) {
        const bytes = await raceWithAbort(rawStream.recv_frame(), signal);
        return bytes ? wasm.wasm_decode_bulk_frame(bytes) : null;
      },
      async finish() {
        await rawStream.finish();
      },
    };
  }

  /**
   * 广播当前真实传输路径、P2P 状态与 RTT/编码耗时到 UI。
   */
  emitTelemetry() {
    this.callbacks.onTelemetry?.({
      linkMode: this.linkMode,
      p2pActive: this.p2pActive,
      rttMs: this.rttMs,
      hostEncodeMs: this.lastHostEncodeUs / 1000,
    });
  }

  /**
   * 彻底关闭 WebRTC 引擎、心跳定时器与 Iroh QUIC 会话。
   */
  close(notify = false) {
    if (this.closed) return;
    this.closed = true;
    this.sessionAbort?.abort();
    this.sessionAbort = null;
    if (this.pingTimer) clearInterval(this.pingTimer);
    this.pingTimer = null;
    this.webrtc?.close();
    this.webrtc = null;
    try { this.iroh?.close(); } catch {}
    this.iroh = null;
    this.p2pActive = false;
    // 同一实例可以立即重连，首帧恢复和链路指标不能沿用旧主机的状态。
    this.lastIdrReqAt.clear();
    this.rttMs = 0;
    this.lastHostEncodeUs = 0;
    this.bootstrap = null;
    if (notify) this.callbacks.onDisconnected?.("closed");
  }
}

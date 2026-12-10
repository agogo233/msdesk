// @author kongweiguang
// nnDesk Web 主入口控制器：编排会话生命周期、Scheme B 混合传输、WebCodecs 硬解与会话顶栏事件。
// 主控制台逻辑见 `ui_console.js`，会话顶栏/HUD/诊断/文件抽屉渲染见 `ui_session_panels.js`。

import {
  formatDisplayLabel,
  loadAuthSession,
  loadServerSettings,
  sanitizeRelayUrlsForPage,
  saveServerSettings,
} from "./api.js";
import { RemoteCursorRenderer } from "./cursor.js";
import { StreamingFileManager } from "./files.js";
import { RemoteInputController } from "./input.js";
import { DisplayVideoDecoder, OpusAudioPlayer, probeHevcSupport } from "./media.js";
import { SessionPopoutManager } from "./popout.js";
import { NnDeskHybridTransport, detectBrowserOs, ensureWasmLoaded } from "./transport.js";
import {
  renderDevices,
  renderRecentChips,
  saveRecentTarget,
  syncAccountAndDevices,
  wireConsoleEvents,
} from "./ui_console.js";
import { abortLinkDiagnosis, handleDiagProbeResponse } from "./diag_probe.js";
import {
  loadRemoteDir,
  renderAppsV2List,
  renderDisplayTabs,
  renderTransferList,
  resetSessionPanelsUi,
  syncMutationControls,
  updateSignalAndHud,
  wireSessionEvents,
} from "./ui_session_panels.js";

const $ = (id) => document.getElementById(id);

const state = {
  settings: loadServerSettings(),
  auth: loadAuthSession(),
  registerMode: false,
  devices: [],
  selectedEndpointId: "",
  hevcSupported: false,
  transport: null,
  decoders: new Map(),
  audio: new OpusAudioPlayer(),
  cursor: new RemoteCursorRenderer(),
  input: null,
  popout: null,
  files: null,
  sessionStartAt: 0,
  timerInterval: null,
  heartbeatTimer: null,
  activeDisplayId: 0,
  displays: [],
  remoteOs: "windows",
  remoteHostName: "",
  grantedFullControl: true,
  viewOnly: false,
  qualityProfile: { maxBitrateKbps: 20_000, targetFps: 60 },
  hudVisible: true,
  mobileFitActive: false,
  appsV2: [],
  telemetry: { linkMode: "connecting", p2pActive: false, rttMs: 0, hostEncodeMs: 0 },
  lastDiagBundle: null,
  pendingDiagProbe: null,
  fsPath: "",
  fsParent: null,
};

let toastTimer = null;

/**
 * 在底部展示非阻塞轻量提示 Toast。
 */
function showToast(msg, ms = 2600) {
  const el = $("toast");
  el.textContent = msg;
  el.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { el.hidden = true; }, ms);
}

/**
 * 应用并持久化浅色 / 深色 / 跟随系统主题。
 */
function applyTheme(theme) {
  const valid = ["light", "dark", "system"].includes(theme) ? theme : "system";
  document.documentElement.dataset.theme = valid;
  $("set-theme").value = valid;
  state.settings = saveServerSettings({ theme: valid });
  state.popout?.syncThemeToPopup(valid);
}

function canMutateRemote() {
  return Boolean(state.grantedFullControl && !state.viewOnly);
}

function restoreDesktopSessionFocus() {
  const isTouch = window.matchMedia("(pointer: coarse)").matches || window.innerWidth < 760;
  if (!isTouch && !$("session-view").hidden && $("file-drawer").hidden) state.input?.focusIme();
}

function closePopovers() {
  $("popover-network").hidden = true;
  $("popover-control").hidden = true;
  restoreDesktopSessionFocus();
}

function openFileDrawer() {
  closePopovers();
  $("drawer-mask").hidden = false;
  $("file-drawer").hidden = false;
  syncMutationControls(state);
  loadRemoteDir(state, showToast, state.fsPath);
}

function closeFileDrawer() {
  $("drawer-mask").hidden = true;
  $("file-drawer").hidden = true;
  restoreDesktopSessionFocus();
}

function toggleFullscreen() {
  if (!document.fullscreenElement) $("session-view").requestFullscreen?.().catch(() => {});
  else document.exitFullscreen?.().catch(() => {});
}

/**
 * 下发流画质配置（以 `state.qualityProfile` 为单一真源，静音/切换 H.264 保留当前码率帧率）。
 */
function sendQualityProfile(maxBitrateKbps = null, targetFps = null, codec = null) {
  if (typeof maxBitrateKbps === "number" && maxBitrateKbps > 0) state.qualityProfile.maxBitrateKbps = maxBitrateKbps;
  if (typeof targetFps === "number" && targetFps > 0) state.qualityProfile.targetFps = targetFps;
  const { maxBitrateKbps: kbps, targetFps: fps } = state.qualityProfile;
  const preferred = codec || (state.hevcSupported ? "Hevc" : "H264");
  state.transport?.sendControlMsg({
    UpdateProfile: {
      quality_preset: "Balanced",
      target_fps: fps,
      min_bitrate_kbps: Math.min(2000, kbps),
      max_bitrate_kbps: kbps,
      preferred_codec: preferred,
      chroma: "Yuv420",
      color_depth: "Bit8",
      cursor_mode: "DesktopLocal",
      audio_enabled: state.audio.enabled,
      clipboard_sync: true,
    },
  });
}

/**
 * 启动拖拽或选取的大文件 64 KiB 真流式上传（受 `canMutateRemote` 门禁保护）。
 */
async function handleDroppedFiles(files, dropTarget) {
  if (!files?.length || !state.files) return;
  if (!canMutateRemote()) {
    showToast("当前为仅观看模式，禁止向远端上传文件");
    return;
  }
  openFileDrawer();
  const basePath = dropTarget
    ? `/@drop/${dropTarget.displayId}/${dropTarget.xNorm}/${dropTarget.yNorm}`
    : state.fsPath || "/incoming";
  for (const file of files) {
    state.files.uploadFile(file, basePath).catch((err) => showToast(`上传失败：${err.message}`));
  }
}

/**
 * 将收到的一帧视频送入对应显示器的 WebCodecs 硬解管线，并交由弹出窗/主画布渲染。
 */
function handleVideoPacket(pkt) {
  let dec = state.decoders.get(pkt.displayId);
  if (!dec) {
    dec = new DisplayVideoDecoder(pkt.displayId, {
      onFrame: (dispId, frame) => {
        if (dispId === state.activeDisplayId) state.popout?.presentVideoFrame(dispId, frame);
        else frame.close();
      },
      onNeedIdr: (dispId) => state.transport?.requestIdrThrottled(dispId, 4),
      onHevcUnsupported: () => {
        if (state.hevcSupported) {
          state.hevcSupported = false;
          showToast("当前浏览器 HEVC 解码异常，已自动回退 H.264");
          sendQualityProfile(null, null, "H264");
        }
      },
    });
    state.decoders.set(pkt.displayId, dec);
  }
  dec.decodePacket(pkt);
}

/**
 * 处理被控端发来的 Plane 0 控制事件（拓扑变化、剪贴板、诊断响应、应用目录 V2、视口适配）。
 */
function handleControlEvent(msg) {
  if (msg.DisplayTopology) {
    state.displays = msg.DisplayTopology;
    renderDisplayTabs(state, restoreDesktopSessionFocus);
  } else if (msg.CursorShape) {
    const css = state.cursor.toCssCursor(msg.CursorShape);
    $("remote-canvas").style.cursor = css;
    state.popout?.syncCursorToPopup(css);
  } else if (msg.ClipboardUpdate) {
    state.input?.applyRemoteClipboard(msg.ClipboardUpdate);
  } else if (msg.DiagProbeResponse) {
    handleDiagProbeResponse(state, msg.DiagProbeResponse, showToast);
  } else if (msg.AppsCatalogV2) {
    state.appsV2 = msg.AppsCatalogV2.apps || [];
    renderAppsV2List(state, closePopovers, showToast);
  } else if (msg.InstalledAppsList) {
    state.appsV2 = (msg.InstalledAppsList.apps || []).map((a) => ({
      ...a,
      english_name: null,
      is_running: false,
      window_titles: [],
    }));
    renderAppsV2List(state, closePopovers, showToast);
  } else if (msg.MobileViewportFitAck) {
    state.mobileFitActive = Boolean(msg.MobileViewportFitAck.active);
    $("menu-fit-tag").textContent = state.mobileFitActive ? "开" : "关";
    if (msg.MobileViewportFitAck.detail) showToast(msg.MobileViewportFitAck.detail);
  } else if (msg.RemoteFilesOffered?.files?.length) {
    showToast(`远端复制了 ${msg.RemoteFilesOffered.files[0].file_name}，可在文件抽屉直接流式下载`, 3500);
  }
}

/**
 * 发起远程会话连接（支持 `nnd1:` + 6 位 PIN、无人值守密码与同账号免密 `TrustedPeerKey` 直连）。
 */
async function startSession({
  rawTarget,
  credential = "",
  authMethod = "",
  relayUrlOverride = "",
  hostNameHint = "",
  viewOnly = false,
  forceRelay = false,
  openFilesAfter = false,
}) {
  closeSession(false);
  $("session-view").hidden = false;
  $("connecting-card").hidden = false;
  $("connecting-title").textContent = hostNameHint ? `正在连接 ${hostNameHint}` : "正在连接远端主机";
  $("connecting-detail").textContent = "按需加载 WASM 加密内核...";
  $("stage-banner").hidden = true;
  $("perf-hud").hidden = !state.hudVisible;

  state.grantedFullControl = true;
  state.viewOnly = viewOnly;
  syncMutationControls(state);

  try {
    const wasm = await ensureWasmLoaded();
    const identity = wasm.get_or_create_browser_identity();
    $("local-ep-display").value = identity.endpoint_id;

    let endpointId = String(rawTarget || "").trim();
    let effectiveCred = String(credential || "").trim();
    let hostName = hostNameHint;
    const relayUrls = [];

    const parsed = wasm.wasm_parse_share_input(endpointId);
    if (parsed?.pin && !effectiveCred) effectiveCred = parsed.pin;
    if (endpointId.includes("nnd1:")) {
      if (!parsed?.ticket) throw new Error("无法解析 nnd1: 分享票据，请检查是否复制完整");
      endpointId = parsed.ticket.address.endpoint_id;
      if (parsed.ticket.address.relay_url) relayUrls.push(parsed.ticket.address.relay_url);
      if (!hostName && parsed.ticket.device_name) hostName = parsed.ticket.device_name;
    } else if (parsed?.bare_endpoint_id) {
      endpointId = parsed.bare_endpoint_id;
    }

    if (relayUrlOverride) relayUrls.push(relayUrlOverride);
    const safeRelayUrls = sanitizeRelayUrlsForPage(relayUrls, {
      pageOrigin: window.location.origin,
      pageProtocol: window.location.protocol,
      serverUrl: state.settings.serverUrl,
      customRelayUrl: state.settings.relayUrl,
    });
    if (!endpointId) throw new Error("请输入对端 EndpointId 或 nnd1: 分享票据");

    const transport = new NnDeskHybridTransport({
      getActiveDisplayId: () => state.activeDisplayId,
      onStep: (_s, detail) => { $("connecting-detail").textContent = detail; },
      onStatus: (_s, detail) => { if (!$("connecting-card").hidden) $("connecting-detail").textContent = detail; },
      onVideoFrame: (pkt) => handleVideoPacket(pkt),
      onOpusAudio: (pkt) => state.audio.enqueueOpus(pkt),
      onControlEvent: (msg) => handleControlEvent(msg),
      onTelemetry: (t) => {
        state.telemetry = t;
        updateSignalAndHud(state);
        state.popout?.syncTelemetryToPopup(t);
      },
      onTransportUpgraded: () => {
        showToast("已无感升级至 WebRTC P2P 零中继直连");
        updateSignalAndHud(state);
      },
      onRelayFallback: (reason) => {
        if (reason && reason !== "soft_timeout") showToast("P2P 通道中断，已无缝热回退至加密中继");
        updateSignalAndHud(state);
      },
      onDisconnected: (reason) => {
        $("stage-banner-text").textContent = `连接已断开：${reason || "远端结束会话"}`;
        $("btn-banner-action").textContent = "返回控制台";
        $("btn-banner-action").onclick = () => closeSession(true);
        $("stage-banner").hidden = false;
        state.input?.releaseAllModifiers();
      },
    });
    state.transport = transport;

    const { bootstrap } = await transport.connect({
      endpointId,
      relayUrls: safeRelayUrls,
      authMethod,
      credential: effectiveCred,
      viewOnly,
      forceRelay,
      supportsHevc: state.hevcSupported,
      audioEnabled: true,
      customIce: state.settings.customIceUrl
        ? {
            url: state.settings.customIceUrl,
            username: state.settings.customIceUser,
            credential: state.settings.customIceCredential,
          }
        : null,
    });
    if (state.transport !== transport || transport.closed) {
      transport.close(false);
      return;
    }

    state.remoteHostName = bootstrap.remote_host_name || hostName || endpointId.slice(0, 12);
    state.remoteOs = String(bootstrap.remote_os || "windows").toLowerCase();
    state.grantedFullControl = bootstrap.granted_mode !== "ViewOnly";
    if (!state.grantedFullControl) state.viewOnly = true;
    state.displays = Array.isArray(bootstrap.displays) ? bootstrap.displays : [];
    state.activeDisplayId = bootstrap.negotiated?.display_id ?? state.displays[0]?.id ?? 0;
    if (bootstrap.negotiated?.target_fps) state.qualityProfile.targetFps = bootstrap.negotiated.target_fps;
    $("sess-host-name").textContent = state.remoteHostName;
    $("connecting-card").hidden = true;
    saveRecentTarget(rawTarget, state.remoteHostName);

    syncMutationControls(state);
    renderDisplayTabs(state, restoreDesktopSessionFocus);
    mountSessionControllers();
    state.sessionStartAt = performance.now();
    state.timerInterval = setInterval(() => updateSignalAndHud(state), 500);
    updateSignalAndHud(state);

    const isTouch = window.matchMedia("(pointer: coarse)").matches || window.innerWidth < 760;
    $("mobile-bar").hidden = !isTouch;
    if (!isTouch) state.input?.focusIme();
    if (openFilesAfter) openFileDrawer();
  } catch (err) {
    if (err?.message === "连接已取消") return;
    $("connecting-card").hidden = true;
    closeSession(false);
    showToast(`连接失败：${err?.message || err}`, 4200);
  }
}

/**
 * 挂载独立弹出窗/PiP、64 KiB 流式文件传输与输入/IME 控制器。
 */
function mountSessionControllers() {
  state.popout = new SessionPopoutManager({
    mainCanvas: $("remote-canvas"),
    getHostName: () => state.remoteHostName,
    getActiveDisplayId: () => state.activeDisplayId,
    getRemoteOs: () => state.remoteOs,
    getTransport: () => state.transport,
    isViewOnly: () => !canMutateRemote(),
    shouldSwapCtrlCmd: () => state.settings.swapCtrlCmd !== false,
    onStateChange: (mode) => {
      if (mode === "popup" || mode === "pip") {
        $("stage-banner-text").textContent =
          mode === "popup" ? "画面已在独立系统窗口运行（前台 rAF 零掉帧）" : "画面已在置顶画中画窗口运行";
        $("btn-banner-action").textContent = "收回主舞台";
        $("btn-banner-action").onclick = () => {
          state.popout?.closePopup();
          state.popout?.closePip();
        };
        $("stage-banner").hidden = false;
      } else {
        $("stage-banner").hidden = true;
      }
    },
    onPopupFilesDrop: (files, dropTarget) => handleDroppedFiles(files, dropTarget),
    onPopupClipboardText: (text) => state.input?.pushExplicitClipboardText(text),
  });

  state.files = new StreamingFileManager(
    () => state.transport,
    (tasks) => renderTransferList(state, tasks),
    () => canMutateRemote()
  );

  state.input = new RemoteInputController({
    canvas: $("remote-canvas"),
    imeInput: $("ime-proxy"),
    getTransport: () => state.transport,
    getActiveDisplayId: () => state.activeDisplayId,
    getRemoteOs: () => state.remoteOs,
    getLocalOs: () => detectBrowserOs(),
    isSessionActive: () => !$("session-view").hidden && Boolean(state.transport),
    isViewOnly: () => !canMutateRemote(),
    shouldSwapCtrlCmd: () => state.settings.swapCtrlCmd !== false,
    onLocalShortcut: (code) => {
      if (code === "KeyF") toggleFullscreen();
      else if (code === "KeyH") {
        state.hudVisible = !state.hudVisible;
        $("perf-hud").hidden = !state.hudVisible;
      } else if (code === "KeyM") {
        const show = $("popover-control").hidden;
        closePopovers();
        $("popover-control").hidden = !show;
      } else if ((code === "ArrowLeft" || code === "ArrowRight") && state.displays.length > 1) {
        const idx = state.displays.findIndex((d) => d.id === state.activeDisplayId);
        const step = code === "ArrowLeft" ? -1 : 1;
        const nextIdx = (Math.max(0, idx) + step + state.displays.length) % state.displays.length;
        const next = state.displays[nextIdx];
        if (next && next.id !== state.activeDisplayId) {
          state.activeDisplayId = next.id;
          state.transport?.sendControlMsg({ SwitchDisplay: { display_id: next.id } });
          renderDisplayTabs(state, restoreDesktopSessionFocus);
          showToast(`已切换至 ${formatDisplayLabel(next, nextIdx)}`, 1800);
        }
      }
    },
    onFileDrop: (phase, files, dropTarget) => {
      if (phase === "over") $("stage-drop-overlay").hidden = false;
      else if (phase === "leave") $("stage-drop-overlay").hidden = true;
      else if (phase === "drop") {
        $("stage-drop-overlay").hidden = true;
        handleDroppedFiles(files, dropTarget);
      }
    },
  });
}

/**
 * 彻底关闭当前会话并回收所有解码器、弹出窗、输入监听器与 QUIC/WebRTC 资源。
 */
function closeSession(hideView = true) {
  abortLinkDiagnosis(state);
  if (state.timerInterval) clearInterval(state.timerInterval);
  state.timerInterval = null;
  state.files?.abortAll();
  state.input?.releaseAllModifiers();
  state.input?.destroy();
  state.input = null;
  const canvas = $("remote-canvas");
  state.cursor.reset(canvas);
  state.popout?.destroy();
  state.popout = null;
  for (const dec of state.decoders.values()) dec.close();
  state.decoders.clear();
  state.transport?.close(false);
  state.transport = null;
  state.files = null;
  if (canvas) { canvas.width = 0; canvas.height = 0; }
  resetSessionPanelsUi(state);
  closePopovers();
  closeFileDrawer();
  if (hideView) $("session-view").hidden = true;
}

/**
 * 启动入口：注册 Service Worker、探测 WebCodecs/FSA 能力并初始化主控制台。
 */
async function bootstrapApp() {
  applyTheme(state.settings.theme);
  $("set-swap-mod").checked = state.settings.swapCtrlCmd !== false;
  wireConsoleEvents({ state, applyTheme, showToast, startSession });
  wireSessionEvents({
    state, showToast, closeSession, closePopovers, openFileDrawer,
    closeFileDrawer, sendQualityProfile, handleDroppedFiles, toggleFullscreen, restoreDesktopSessionFocus,
  });
  renderRecentChips();

  window.addEventListener("beforeunload", () => closeSession(false));

  if ("serviceWorker" in navigator) {
    navigator.serviceWorker.register("./sw.js", { updateViaCache: "none" }).catch(() => {});
  }

  state.hevcSupported = await probeHevcSupport();
  $("cap-webcodecs").textContent =
    typeof VideoDecoder !== "undefined"
      ? `WebCodecs 硬解：已就绪（${state.hevcSupported ? "HEVC + H.264" : "H.264"}）`
      : "WebCodecs：需在 HTTPS 或 localhost 安全上下文运行";
  $("cap-fsa").textContent =
    typeof window.showSaveFilePicker === "function"
      ? "大文件直写：支持 File System Access API（恒定 < 4 MiB 内存）"
      : "大文件直写：64 KiB 分块流式回退模式";

  if (state.auth?.token) syncAccountAndDevices(state, showToast, true);
  else renderDevices(state);
}

bootstrapApp();

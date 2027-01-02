// @author kongweiguang
// nnDesk Web 主入口控制器：编排会话生命周期、Scheme B 混合传输、WebCodecs 硬解与本地浮层输入门控。
// 主控制台逻辑见 `ui_console.js`，会话顶栏/控制中心/HUD/诊断/文件抽屉见 `ui_session_panels.js`。

import {
  formatDisplayLabel,
  loadAuthSession,
  loadServerSettings,
  resolveConnectTarget,
  saveServerSettings,
} from "./api.js";
import { CursorOwnershipPolicy, applyCursorToCanvas } from "./cursor.js";
import { abortLinkDiagnosis, handleDiagProbeResponse } from "./diag_probe.js";
import { StreamingFileManager } from "./files.js";
import { RemoteInputController } from "./input.js";
import { DisplayVideoDecoder, OpusAudioPlayer, probeHevcSupport, sessionCodecOptions } from "./media.js";
import { SessionPopoutManager } from "./popout.js";
import { NnDeskHybridTransport, buildProfileUpdate, detectBrowserOs, ensureWasmLoaded } from "./transport.js";
import {
  createTakeoverConfirmController,
  formatTakenOverMessage,
  isTakeoverAllowedConflict,
} from "./takeover_modal.js";
import { raceWithAbort } from "./webrtc_bulk.js";
import { renderDevices, renderRecentChips, saveRecentTarget, syncAccountAndDevices, wireConsoleEvents } from "./ui_console.js";
import {
  loadRemoteDir,
  renderAppsV2List,
  renderDisplayTabs,
  renderTransferList,
  resetSessionPanelsUi,
  syncControlCenterVisuals,
  syncMutationControls,
  updateSignalAndHud,
  wireSessionEvents,
} from "./ui_session_panels.js";

const $ = (id) => document.getElementById(id);

const state = {
  settings: loadServerSettings(),
  auth: loadAuthSession(),
  activeConsoleView: "assist",
  lastMainView: "assist",
  devicesCollapsed: false,
  moreCollapsed: true,
  registerMode: false,
  sessionGeneration: 0,
  syncInFlight: null,
  devices: [],
  moreDevices: [],
  selectedItem: null,
  localEndpointId: "",
  textMode: false,
  browserSupportsHevc: false,
  hevcCapable: false,
  preferredCodec: "H264",
  hevcFallbackNotified: false,
  connectAbort: null,
  transport: null,
  decoders: new Map(),
  audio: new OpusAudioPlayer(),
  cursor: new CursorOwnershipPolicy(),
  input: null,
  popout: null,
  files: null,
  sessionStartAt: 0,
  timerInterval: null,
  accountSyncTimer: null,
  activeDisplayId: 0,
  displays: [],
  remoteOs: "windows",
  remoteHostName: "",
  grantedFullControl: true,
  viewOnly: false,
  qualityProfile: { maxBitrateKbps: 14_000, targetFps: 60 },
  ccTab: "quality",
  hudVisible: true,
  mobileFitActive: false,
  appsV2: [],
  appsV2Loaded: false,
  telemetry: { linkMode: "connecting", p2pActive: false, rttMs: 0, hostEncodeMs: 0 },
  lastDiagBundle: null,
  pendingDiagProbe: null,
  fsPath: "",
  fsParent: null,
};

let toastTimer = null;
let takeoverModal = null;

/** 在底部展示非阻塞轻量提示 Toast。 */
function showToast(msg, ms = 2600) {
  const el = $("toast");
  el.textContent = msg;
  el.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { el.hidden = true; }, ms);
}

/** 应用并持久化浅色 / 深色 / 跟随系统主题。 */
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

/** 仅把远端光标策略应用到视频 canvas，并同步给独立弹窗 / PiP，不修改本地 UI 光标。 */
function applyCursorCss(css) {
  const effective = applyCursorToCanvas($("remote-canvas"), css);
  state.popout?.syncCursorToPopup(effective);
}

/** 断连与重连时清空策略及形状缓存，避免旧会话的隐藏/自定义光标泄漏到新会话。 */
function resetCursorOwnership(canvas = $("remote-canvas")) {
  state.cursor.reset(canvas);
  state.popout?.syncCursorToPopup("auto");
}

/** 判断当前是否处于纯远控画布捕获态（任何本地弹层/抽屉/连接卡打开时阻断物理键盘防泄漏）。 */
function isInputCaptured() {
  return (
    !$("session-view").hidden &&
    Boolean(state.transport) &&
    $("popover-network").hidden &&
    $("popover-control").hidden &&
    $("file-drawer").hidden &&
    $("connecting-card").hidden &&
    !takeoverModal?.isOpen()
  );
}

function restoreDesktopSessionFocus() {
  const isTouch = window.matchMedia("(pointer: coarse)").matches || window.innerWidth < 760;
  if (!isTouch && isInputCaptured()) state.input?.focusIme();
}

function syncPopoverChrome() {
  const netOpen = !$("popover-network").hidden;
  const ctrlOpen = !$("popover-control").hidden;
  $("btn-signal-pill")?.classList.toggle("active", netOpen);
  $("btn-ctrl-center")?.classList.toggle("active", ctrlOpen);
  $("stage-wrap")?.classList.toggle("popover-open", netOpen || ctrlOpen);
}

/** 互斥打开顶栏浮层（`"network"` / `"control"`）；打开瞬间立即释放修饰键防止远端卡键。 */
function openPopover(kind) {
  const targetId = kind === "network" ? "popover-network" : "popover-control";
  const willOpen = $(targetId).hidden;
  $("popover-network").hidden = true;
  $("popover-control").hidden = true;
  if (willOpen) {
    state.input?.releaseAllModifiers();
    $(targetId).hidden = false;
    syncControlCenterVisuals(state);
    if (kind === "control" && state.ccTab === "tools" && canMutateRemote() && !state.appsV2Loaded) {
      state.appsV2Loaded = true;
      state.transport?.sendControlMsg("ListAppsCatalogV2");
    }
  } else {
    restoreDesktopSessionFocus();
  }
  syncPopoverChrome();
}

function closePopovers() {
  $("popover-network").hidden = true;
  $("popover-control").hidden = true;
  syncPopoverChrome();
  restoreDesktopSessionFocus();
}

function openFileDrawer() {
  closePopovers();
  state.input?.releaseAllModifiers();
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

/** 切换活跃远端显示器（切屏前释放已按修饰键与鼠键，避免跨屏卡键/卡拖拽）。 */
function selectDisplay(displayId, idxHint = -1) {
  if (displayId === state.activeDisplayId) {
    restoreDesktopSessionFocus();
    return;
  }
  state.input?.releaseAllModifiers();
  state.activeDisplayId = displayId;
  applyCursorCss(state.cursor.resetForDisplay(displayId, $("remote-canvas")));
  state.transport?.sendControlMsg({ SwitchDisplay: { display_id: displayId } });
  renderDisplayTabs(state, selectDisplay);
  restoreDesktopSessionFocus();
  const idx = idxHint >= 0 ? idxHint : state.displays.findIndex((d) => d.id === displayId);
  if (idx >= 0 && state.displays[idx]) showToast(`已切换至 ${formatDisplayLabel(state.displays[idx], idx)}`, 1800);
}

function cycleDisplay(step) {
  if (state.displays.length <= 1) return;
  const idx = state.displays.findIndex((d) => d.id === state.activeDisplayId);
  const nextIdx = (Math.max(0, idx) + step + state.displays.length) % state.displays.length;
  if (state.displays[nextIdx]) selectDisplay(state.displays[nextIdx].id, nextIdx);
}

/** 下发流画质配置（`hevcCapable` 与 `preferredCodec` 分离，HEVC/H.264 可自由往返切换）。 */
function sendQualityProfile(maxBitrateKbps = null, targetFps = null, codec = null) {
  if (typeof maxBitrateKbps === "number" && maxBitrateKbps > 0) state.qualityProfile.maxBitrateKbps = maxBitrateKbps;
  if (typeof targetFps === "number" && targetFps > 0) state.qualityProfile.targetFps = targetFps;
  if (codec === "Hevc" && !state.textMode && state.hevcCapable) state.preferredCodec = "Hevc";
  else if (codec === "H264") state.preferredCodec = "H264";
  state.transport?.sendControlMsg(buildProfileUpdate({
    ...state.qualityProfile,
    useHevc: state.hevcCapable && state.preferredCodec === "Hevc",
    audioEnabled: state.audio.enabled,
  }));
}

/** 启动拖拽或选取的大文件 64 KiB 真流式上传（受 `canMutateRemote` 门禁保护）。 */
async function handleDroppedFiles(files, dropTarget) {
  if (!files?.length || !state.files) return;
  if (!canMutateRemote()) return showToast("当前为仅观看模式，禁止向远端上传文件");
  openFileDrawer();
  const basePath = dropTarget
    ? `/@drop/${dropTarget.displayId}/${dropTarget.xNorm}/${dropTarget.yNorm}`
    : state.fsPath || "/incoming";
  for (const file of files) {
    state.files.uploadFile(file, basePath).catch((err) => showToast(`上传失败：${err.message}`));
  }
}

/** 将视频帧送入对应显示器 WebCodecs 硬解管线并交付弹出窗/主画布渲染。 */
function handleVideoPacket(pkt) {
  let dec = state.decoders.get(pkt.displayId);
  if (!dec) {
    dec = new DisplayVideoDecoder(pkt.displayId, {
      onFrame: (dispId, frame, _stats, frameSeq) => {
        if (dispId !== state.activeDisplayId) {
          frame.close();
          return;
        }
        // 没有呈现目标时不能推进光标帧边界，同时避免早期解码帧泄漏。
        if (!state.popout) {
          frame.close();
          return;
        }
        // 只交付解码帧；所有权确认由实际 drawImage 成功的呈现面回调触发。
        state.popout.presentVideoFrame(dispId, frame, frameSeq);
      },
      onNeedIdr: (dispId) => state.transport?.requestIdrThrottled(dispId, 4),
      onHevcUnsupported: () => {
        if (state.preferredCodec === "Hevc" && !state.hevcFallbackNotified) {
          state.hevcFallbackNotified = true;
          state.preferredCodec = "H264";
          showToast("当前画面 HEVC 解码异常，已自动回退 H.264");
          sendQualityProfile(null, null, "H264");
          syncControlCenterVisuals(state);
        }
      },
    });
    state.decoders.set(pkt.displayId, dec);
  }
  dec.decodePacket(pkt);
}

/** 处理被控端发来的 Plane 0 控制事件（拓扑变化、剪贴板、诊断响应、应用目录 V2、视口适配）。 */
function handleControlEvent(msg) {
  const cursorCss = state.cursor.handleCursorMessage(msg, state.activeDisplayId, $("remote-canvas"));
  if (cursorCss !== null) {
    applyCursorCss(cursorCss);
    return;
  }
  if (msg.DisplayTopology) {
    state.displays = msg.DisplayTopology;
    renderDisplayTabs(state, selectDisplay);
  } else if (msg.ClipboardUpdate) {
    state.input?.applyRemoteClipboard(msg.ClipboardUpdate);
  } else if (msg.DiagProbeResponse) {
    handleDiagProbeResponse(state, msg.DiagProbeResponse, showToast);
  } else if (msg.AppsCatalogV2) {
    state.appsV2 = msg.AppsCatalogV2.apps || [];
    renderAppsV2List(state, closePopovers, showToast);
  } else if (msg.MobileViewportFitAck) {
    state.mobileFitActive = Boolean(msg.MobileViewportFitAck.active);
    syncControlCenterVisuals(state);
    if (msg.MobileViewportFitAck.detail) showToast(msg.MobileViewportFitAck.detail);
  } else if (msg.RemoteFilesOffered?.files?.length) {
    showToast(`远端复制了 ${msg.RemoteFilesOffered.files[0].file_name}，可在文件抽屉直接流式下载`, 3500);
  }
}

/** 发起远程会话连接，保留分享 PIN 的显式来源；失败时彻底退回控制台，避免黑屏画布卡死。 */
async function startSession(sessionOpts) {
  const {
    rawTarget, credential = "", authMethod = "", relayUrlOverride = "",
    hostNameHint = "", viewOnly = false, forceRelay = false, openFilesAfter = false,
    textMode = false, forceTakeover = false,
  } = sessionOpts;
  takeoverModal?.close();
  closeSession(false);
  // 关闭会话时即使 WASM 仍在加载、传输对象尚未创建，也要作废本次拨号。
  const attempt = new AbortController();
  state.connectAbort = attempt;
  $("session-view").hidden = false;
  $("connecting-card").hidden = false;
  $("connecting-title").textContent = hostNameHint ? `正在连接 ${hostNameHint}` : "正在连接远端主机";
  $("connecting-detail").textContent = "按需加载 WASM 加密内核...";
  $("stage-banner").hidden = true;
  $("perf-hud").hidden = !state.hudVisible;

  state.grantedFullControl = true;
  state.viewOnly = viewOnly;
  state.textMode = textMode;
  if (textMode) state.qualityProfile.targetFps = 30;
  syncMutationControls(state);
  updateSignalAndHud(state);

  try {
    const wasm = await raceWithAbort(ensureWasmLoaded(), attempt.signal);
    if (attempt.signal.aborted) return;
    const identity = wasm.get_or_create_browser_identity();
    state.localEndpointId = identity.endpoint_id;
    $("local-ep-display").value = identity.endpoint_id;

    const { endpointId, effectiveCred, effectiveAuthMethod, hostName, safeRelayUrls } = resolveConnectTarget({
      wasm, rawTarget, credential, authMethod, hostNameHint, relayUrlOverride,
      pageCfg: {
        pageOrigin: window.location.origin, pageProtocol: window.location.protocol,
        serverUrl: state.settings.serverUrl, customRelayUrl: state.settings.relayUrl,
      },
    });

    Object.assign(state, sessionCodecOptions(state.browserSupportsHevc, textMode));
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
      onTransportUpgraded: () => { showToast("已无感升级至 WebRTC P2P 零中继直连"); updateSignalAndHud(state); },
      onRelayFallback: (reason) => {
        if (reason && reason !== "soft_timeout") showToast("P2P 通道中断，已无缝热回退至加密中继");
        updateSignalAndHud(state);
      },
      onTakenOver: ({ byClientName }) => {
        // 被接管后立即停音视频、释放输入并销毁解码器，同时切换顶栏与 HUD 为中性终止态，严禁自动重连。
        if (state.timerInterval) clearInterval(state.timerInterval);
        state.timerInterval = null;
        state.files?.abortAll();
        state.input?.releaseAllModifiers();
        state.input?.destroy();
        state.input = null;
        state.audio.stop();
        for (const dec of state.decoders.values()) dec.close();
        state.decoders.clear();
        state.telemetry = { linkMode: "taken_over", p2pActive: false, rttMs: 0, hostEncodeMs: 0 };
        updateSignalAndHud(state);
        resetCursorOwnership();
        closePopovers();
        closeFileDrawer();
        $("stage-banner-text").textContent = formatTakenOverMessage(byClientName);
        $("btn-banner-action").textContent = "返回控制台";
        $("btn-banner-action").onclick = () => closeSession(true);
        $("stage-banner").hidden = false;
      },
      onDisconnected: (reason) => {
        // 远端断连不等待用户点击返回：立即停计时器、作废解码代次并停掉已排程音频，HUD 切为已断开。
        if (state.timerInterval) clearInterval(state.timerInterval);
        state.timerInterval = null;
        state.audio.stop();
        state.telemetry = { linkMode: "disconnected", p2pActive: false, rttMs: 0, hostEncodeMs: 0 };
        updateSignalAndHud(state);
        resetCursorOwnership();
        $("stage-banner-text").textContent = `连接已断开：${reason || "远端结束会话"}`;
        $("btn-banner-action").textContent = "返回控制台";
        $("btn-banner-action").onclick = () => closeSession(true);
        $("stage-banner").hidden = false;
        state.input?.releaseAllModifiers();
      },
    }, wasm);
    state.transport = transport;

    const connecting = transport.connect({
      endpointId, relayUrls: safeRelayUrls, authMethod: effectiveAuthMethod, credential: effectiveCred,
      viewOnly, forceRelay, textMode, forceTakeover, supportsHevc: state.hevcCapable, audioEnabled: true,
      maxBitrateKbps: state.qualityProfile.maxBitrateKbps, targetFps: state.qualityProfile.targetFps,
      customIce: state.settings.customIceUrl
        ? { url: state.settings.customIceUrl, username: state.settings.customIceUser, credential: state.settings.customIceCredential }
        : null,
    });
    const { bootstrap } = await raceWithAbort(connecting, attempt.signal);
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
    state.cursor.setPeerCapabilities(bootstrap.peer_ext, {
      displayId: state.activeDisplayId,
      presentationSupported: bootstrap.cursor_presentation_supported,
    }, $("remote-canvas"));
    if (bootstrap.negotiated?.target_fps) state.qualityProfile.targetFps = bootstrap.negotiated.target_fps;
    $("sess-host-name").textContent = state.remoteHostName;
    $("connecting-card").hidden = true;
    saveRecentTarget(rawTarget, state.remoteHostName);

    syncMutationControls(state);
    renderDisplayTabs(state, selectDisplay);
    mountSessionControllers();
    applyCursorCss(state.cursor.effectiveCss());
    state.sessionStartAt = performance.now();
    state.timerInterval = setInterval(() => updateSignalAndHud(state), 500);
    updateSignalAndHud(state);

    const isTouch = window.matchMedia("(pointer: coarse)").matches || window.innerWidth < 760;
    $("mobile-bar").hidden = !isTouch;
    if (!isTouch) state.input?.focusIme();
    if (openFilesAfter) openFileDrawer();
  } catch (err) {
    if (attempt.signal.aborted || err?.message === "连接已取消") return;
    $("connecting-card").hidden = true;
    closeSession(true);
    if (isTakeoverAllowedConflict(err)) {
      takeoverModal?.open({
        holderName: err.holderName,
        reason: err.reason,
        retryOpts: { ...sessionOpts, forceTakeover: true },
      });
      return;
    }
    showToast(`连接失败：${err?.message || err}`, 4200);
  } finally {
    if (state.connectAbort === attempt) state.connectAbort = null;
  }
}

/** 挂载独立弹出窗/PiP、64 KiB 流式文件传输与输入/IME 控制器。 */
function mountSessionControllers() {
  state.popout = new SessionPopoutManager({
    mainCanvas: $("remote-canvas"),
    getHostName: () => state.remoteHostName,
    getActiveDisplayId: () => state.activeDisplayId,
    getRemoteOs: () => state.remoteOs,
    getMacWheelPercent: () => state.settings.macWheelPercent,
    getTransport: () => state.transport,
    isViewOnly: () => !canMutateRemote(),
    shouldSwapCtrlCmd: () => state.settings.swapCtrlCmd !== false,
    onStateChange: (mode) => {
      if (mode === "popup" || mode === "pip") {
        $("stage-banner-text").textContent = mode === "popup" ? "画面已在独立系统窗口运行（前台 rAF 零掉帧）" : "画面已在置顶画中画窗口运行";
        $("btn-banner-action").textContent = "收回主舞台";
        $("btn-banner-action").onclick = () => { state.popout?.closePopup(true); state.popout?.closePip(true); };
        $("stage-banner").hidden = false;
      } else {
        $("stage-banner").hidden = true;
        restoreDesktopSessionFocus();
      }
    },
    onPopupFilesDrop: (files, dropTarget) => handleDroppedFiles(files, dropTarget),
    onPopupClipboardText: (text) => state.input?.pushExplicitClipboardText(text),
    onFramePresented: (dispId, frameSeq) => {
      if (dispId !== state.activeDisplayId) return;
      state.decoders.get(dispId)?.markPresented();
      applyCursorCss(state.cursor.onFramePresented(frameSeq));
    },
  });

  state.files = new StreamingFileManager(() => state.transport, (tasks) => renderTransferList(state, tasks), () => canMutateRemote());
  state.input = new RemoteInputController({
    canvas: $("remote-canvas"), imeInput: $("ime-proxy"),
    getTransport: () => state.transport, getActiveDisplayId: () => state.activeDisplayId,
    getRemoteOs: () => state.remoteOs, getLocalOs: () => detectBrowserOs(),
    getMacWheelPercent: () => state.settings.macWheelPercent,
    isSessionActive: () => isInputCaptured(), isViewOnly: () => !canMutateRemote(),
    shouldSwapCtrlCmd: () => state.settings.swapCtrlCmd !== false,
    onLocalShortcut: (code) => {
      if (code === "KeyF") toggleFullscreen();
      else if (code === "KeyH") { state.hudVisible = !state.hudVisible; $("perf-hud").hidden = !state.hudVisible; syncControlCenterVisuals(state); }
      else if (code === "KeyM") openPopover("control");
      else if (code === "ArrowLeft" || code === "ArrowRight") cycleDisplay(code === "ArrowLeft" ? -1 : 1);
    },
    onFileDrop: (phase, files, dropTarget) => {
      if (phase === "over") $("stage-drop-overlay").hidden = false;
      else if (phase === "leave") $("stage-drop-overlay").hidden = true;
      else if (phase === "drop") { $("stage-drop-overlay").hidden = true; handleDroppedFiles(files, dropTarget); }
    },
  });
}

/** 彻底关闭当前会话并回收所有解码器、弹出窗、输入监听器与 QUIC/WebRTC 资源。 */
function closeSession(hideView = true) {
  state.connectAbort?.abort();
  state.connectAbort = null;
  abortLinkDiagnosis(state);
  if (state.timerInterval) clearInterval(state.timerInterval);
  state.timerInterval = null;
  state.files?.abortAll();
  state.input?.releaseAllModifiers();
  state.input?.destroy();
  state.input = null;
  const canvas = $("remote-canvas");
  resetCursorOwnership(canvas);
  state.popout?.destroy();
  state.popout = null;
  for (const dec of state.decoders.values()) dec.close();
  state.decoders.clear();
  state.transport?.close(false);
  state.transport = null;
  state.files = null;
  if (canvas) { canvas.width = 0; canvas.height = 0; }
  $("stage-banner").hidden = true;
  resetSessionPanelsUi(state);
  closePopovers();
  closeFileDrawer();
  if (hideView) $("session-view").hidden = true;
}

/** 启动入口：注册 Service Worker、探测 WebCodecs/FSA 能力并初始化主控制台。 */
async function bootstrapApp() {
  applyTheme(state.settings.theme);
  $("set-swap-mod").checked = state.settings.swapCtrlCmd !== false;
  takeoverModal = createTakeoverConfirmController({
    backdrop: $("modal-takeover-confirm"),
    form: $("form-takeover-confirm"),
    holderEl: $("takeover-holder-name"),
    reasonEl: $("takeover-reason"),
    confirmBtn: $("btn-takeover-confirm"),
    cancelBtn: $("btn-takeover-cancel"),
    closeBtn: $("modal-takeover-confirm")?.querySelector?.('[data-modal-close="takeover"]'),
    onConfirm: (retryOpts) => startSession(retryOpts),
  });
  wireConsoleEvents({ state, applyTheme, showToast, startSession });
  wireSessionEvents({
    state, showToast, closeSession, openPopover, closePopovers, openFileDrawer, closeFileDrawer,
    sendQualityProfile, handleDroppedFiles, toggleFullscreen, cycleDisplay, restoreDesktopSessionFocus,
  });
  renderRecentChips();

  window.addEventListener("beforeunload", () => closeSession(false));
  if ("serviceWorker" in navigator) navigator.serviceWorker.register("./sw.js", { updateViaCache: "none" }).catch(() => {});

  state.browserSupportsHevc = await probeHevcSupport();
  const hasWebCodecs = typeof VideoDecoder !== "undefined";
  $("cap-webcodecs-dot").className = `dot${hasWebCodecs ? " online" : " warning"}`;
  $("cap-webcodecs").textContent = hasWebCodecs
    ? `WebCodecs 已就绪（${state.browserSupportsHevc ? "HEVC + H.264" : "H.264"}）`
    : "WebCodecs：需在 HTTPS 或 localhost 安全上下文运行";
  const hasFsa = typeof window.showSaveFilePicker === "function";
  $("cap-fsa-dot").className = `dot${hasFsa ? " online" : ""}`;
  $("cap-fsa").textContent = hasFsa ? "大文件直写：支持 File System Access API（恒定 < 4 MiB 内存）" : "大文件直写：64 KiB 分块流式回退模式";

  if (state.auth?.token) syncAccountAndDevices(state, showToast, true);
  else renderDevices(state);
}

bootstrapApp();

// @author kongweiguang
// 远程会话面板渲染器：顶栏显示器页签、双列磨砂性能 HUD（诚实连接中态占位）、
// 356px Apple HIG 三分段控制中心（画质/视图/工具）、8 分支白话链路诊断与 64 KiB 文件抽屉。

import { formatDisplayLabel, saveServerSettings } from "./api.js";
import { macWheelPercent } from "./wheel.js";
import { startLinkDiagnosis } from "./diag_probe.js";
import { installPixelView } from "./pixel_view.js";
import { copyTextSafely } from "./ui_icons.js";
import { loadRemoteDir, renderAppsV2List, renderTransferList } from "./ui_session_drawer.js";

export { loadRemoteDir, renderAppsV2List, renderTransferList };

const $ = (id) => document.getElementById(id);
const CC_TABS = ["quality", "view", "tools"];

/**
 * 为复制按钮提供 1.5 秒内联 `"已复制"` 瞬时态反馈，仅在真实剪贴板写入成功后触发。
 */
function flashCopyButton(btn, doneText = "已复制") {
  if (!btn) return;
  const orig = btn.dataset.origLabel || btn.textContent;
  btn.dataset.origLabel = orig;
  btn.textContent = doneText;
  clearTimeout(btn._copyTimer);
  btn._copyTimer = setTimeout(() => {
    btn.textContent = orig;
  }, 1500);
}

/**
 * 将毫秒会话时长格式化为等宽 `HH:MM:SS`。
 */
export function formatDuration(ms) {
  const sec = Math.max(0, Math.floor(ms / 1000));
  const h = String(Math.floor(sec / 3600)).padStart(2, "0");
  const m = String(Math.floor((sec % 3600) / 60)).padStart(2, "0");
  const s = String(sec % 60).padStart(2, "0");
  return `${h}:${m}:${s}`;
}

/**
 * 切换三分段控制中心当前分页（`quality` / `view` / `tools`），切至 `tools` 时自动按需拉取远端应用目录。
 */
export function switchControlCenterTab(state, tab) {
  const next = CC_TABS.includes(tab) ? tab : "quality";
  state.ccTab = next;
  document.querySelectorAll("#popover-control .seg-tab").forEach((btn) => {
    const active = btn.dataset.ccTab === next;
    btn.classList.toggle("active", active);
    btn.setAttribute("aria-selected", String(active));
  });
  for (const name of CC_TABS) {
    const pane = $(`cc-pane-${name}`);
    if (pane) pane.hidden = name !== next;
  }
  if (next === "tools" && state.grantedFullControl && !state.viewOnly && !state.appsV2Loaded) {
    state.appsV2Loaded = true;
    state.transport?.sendControlMsg("ListAppsCatalogV2");
  }
}

/**
 * 同步控制中心「画质 / 视图」分段选中态、全屏按钮文案与顶栏音频/观看徽标（单一状态真源）。
 */
export function syncControlCenterVisuals(state) {
  if ($("cc-mac-wheel")) $("cc-mac-wheel").hidden = state.remoteOs !== "macos";
  const wheelPercent = macWheelPercent(state.settings?.macWheelPercent);
  document.querySelectorAll("[data-cc-wheel]").forEach((btn) => {
    const selected = Number(btn.dataset.ccWheel) === wheelPercent;
    btn.classList.toggle("active", selected);
    btn.setAttribute("aria-pressed", String(selected));
    btn.disabled = !state.grantedFullControl || state.viewOnly;
  });

  const { maxBitrateKbps, targetFps } = state.qualityProfile;
  const mode = $("cc-mode-label");
  if (mode) {
    mode.textContent = state.textMode ? "清晰文字" : "普通模式";
    mode.classList.toggle("on", Boolean(state.textMode));
  }
  const bitrateName = maxBitrateKbps >= 25000 ? "原画" : maxBitrateKbps >= 12000 ? "超清" : "高清";
  if ($("cc-bitrate-label")) $("cc-bitrate-label").textContent = `${bitrateName} · ${Math.round(maxBitrateKbps / 1000)} Mbps`;
  if ($("cc-fps-label")) $("cc-fps-label").textContent = `${targetFps} fps`;

  document.querySelectorAll("[data-cc-bitrate]").forEach((btn) => {
    btn.classList.toggle("active", Number(btn.dataset.ccBitrate) === maxBitrateKbps);
  });
  document.querySelectorAll("[data-cc-fps]").forEach((btn) => {
    btn.classList.toggle("active", Number(btn.dataset.ccFps) === targetFps);
  });

  const activeCodec = state.preferredCodec === "H264" || !state.hevcCapable || state.textMode ? "H264" : "Hevc";
  document.querySelectorAll("[data-cc-codec]").forEach((btn) => {
    const isHevc = btn.dataset.ccCodec === "Hevc";
    btn.disabled = isHevc && (!state.hevcCapable || state.textMode);
    btn.classList.toggle("active", btn.dataset.ccCodec === activeCodec);
  });
  if ($("cc-codec-note")) {
    $("cc-codec-note").textContent = state.textMode ? "最高 1440p · 仅 H.264" : state.hevcCapable ? "支持 HEVC / H.264" : "当前浏览器使用 H.264";
  }


  const audioOn = Boolean(state.audio?.enabled);
  if ($("icon-audio-on")) $("icon-audio-on").hidden = !audioOn;
  if ($("icon-audio-off")) $("icon-audio-off").hidden = audioOn;

  const hudTag = $("menu-hud-tag");
  if (hudTag) {
    hudTag.textContent = state.hudVisible ? "开" : "关";
    hudTag.classList.toggle("on", Boolean(state.hudVisible));
  }
  const fitTag = $("menu-fit-tag");
  if (fitTag) {
    fitTag.textContent = state.mobileFitActive ? "开" : "关";
    fitTag.classList.toggle("on", Boolean(state.mobileFitActive));
  }
  if ($("menu-next-display")) $("menu-next-display").disabled = state.displays.length <= 1;
  if ($("menu-fullscreen")) $("menu-fullscreen").textContent = document.fullscreenElement ? "退出全屏" : "全屏";
  if ($("sess-viewonly-pill")) $("sess-viewonly-pill").hidden = Boolean(state.grantedFullControl && !state.viewOnly);
}

/**
 * 依据 `canMutate = grantedFullControl && !viewOnly` 统一同步控制中心与文件抽屉全部写操作控件禁用态。
 */
export function syncMutationControls(state) {
  const canMutate = Boolean(state.grantedFullControl && !state.viewOnly);
  const viewOnlyBtn = $("menu-view-only");
  const viewOnlyTag = $("menu-view-only-tag");
  if (viewOnlyTag) {
    viewOnlyTag.textContent = !state.grantedFullControl ? "主机锁定" : state.viewOnly ? "开" : "关";
    viewOnlyTag.classList.toggle("on", !state.grantedFullControl || Boolean(state.viewOnly));
  }
  if (viewOnlyBtn) viewOnlyBtn.disabled = !state.grantedFullControl;

  for (const id of ["menu-mobile-fit", "menu-sync-clip", "menu-cad"]) {
    const el = $(id);
    if (el) el.disabled = !canMutate;
  }
  const searchEl = $("apps-v2-search");
  if (searchEl) searchEl.disabled = !canMutate;
  const uploadInput = $("file-upload-input");
  if (uploadInput) {
    uploadInput.disabled = !canMutate;
    uploadInput.parentElement?.classList.toggle("btn-disabled", !canMutate);
  }
  syncControlCenterVisuals(state);
}

/**
 * 关闭会话时全量清空瞬态字段（含遥测、目录路径、应用目录与编解码偏好），杜绝跨主机串状态。
 */
export function resetSessionPanelsUi(state) {
  state.pixelView?.reset();
  Object.assign(state, {
    displays: [],
    activeDisplayId: 0,
    mobileFitActive: false,
    grantedFullControl: true,
    viewOnly: false,
    appsV2: [],
    appsV2Loaded: false,
    lastDiagBundle: null,
    lastDiagMetrics: null,
    sessionStartAt: 0,
    remoteHostName: "",
    remoteOs: "windows",
    fsPath: "",
    fsParent: null,
    ccTab: "quality",
    textMode: false,
    hevcCapable: false,
    preferredCodec: "H264",
    hevcFallbackNotified: false,
    qualityProfile: { maxBitrateKbps: 14_000, targetFps: 60 },
    telemetry: { linkMode: "connecting", p2pActive: false, rttMs: 0, hostEncodeMs: 0 },
  });
  state.audio?.reset();
  if ($("sess-display-tabs")) $("sess-display-tabs").replaceChildren();
  if ($("diag-result-box")) $("diag-result-box").hidden = true;
  if ($("apps-v2-search")) $("apps-v2-search").value = "";
  if ($("apps-v2-list")) $("apps-v2-list").replaceChildren();
  if ($("fs-current-path")) $("fs-current-path").textContent = "远端文件浏览器";
  if ($("fs-entry-list")) $("fs-entry-list").replaceChildren();
  if ($("transfer-list")) $("transfer-list").replaceChildren();
  switchControlCenterTab(state, "quality");
  syncMutationControls(state);
  updateSignalAndHud(state);
}

/**
 * 渲染顶栏多显示器页签，切换屏幕前先释放已按修饰键/鼠键并归还键盘捕获。
 */
export function renderDisplayTabs(state, onSelectDisplay) {
  const box = $("sess-display-tabs");
  if (!box) return;
  box.replaceChildren();
  const list = state.displays.length ? state.displays : [{ id: 0, name: "显示器 1", model_name: null }];
  list.forEach((d, idx) => {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = `display-tab${d.id === state.activeDisplayId ? " active" : ""}`;
    btn.textContent = formatDisplayLabel(d, idx);
    btn.onclick = () => {
      btn.blur();
      onSelectDisplay?.(d.id, idx);
    };
    box.appendChild(btn);
  });
  syncControlCenterVisuals(state);
}

/**
 * 刷新顶栏信号格、计时器、网络详情浮层与右下角双列磨砂性能 HUD；
 * 连接中或首帧未达前严格使用 `"--"` 诚实占位，绝不显示虚假 `0 fps / 0.0 ms`。
 */
export function updateSignalAndHud(state) {
  const t = state.telemetry;
  const isConnecting = t.linkMode === "connecting";
  const isTakenOver = t.linkMode === "taken_over";
  const isDisconnected = t.linkMode === "disconnected";
  const isTerminal = isTakenOver || isDisconnected;
  const isInactive = isConnecting || isTerminal;
  const pathText = isTakenOver
    ? "已接管"
    : isDisconnected
      ? "已断开"
      : t.linkMode === "p2p_lan"
        ? "P2P 局域网"
        : t.linkMode === "p2p_wan"
          ? "WebRTC P2P"
          : t.linkMode === "relay"
            ? "加密中继"
            : "连接中";
  const elapsed = state.sessionStartAt ? formatDuration(performance.now() - state.sessionStartAt) : "00:00:00";
  // 终止态（被接管/已断开）不再继续显示活跃绿灯与递增计时，直接展示中性状态文案。
  $("sess-timer").textContent = isTerminal ? pathText : elapsed;
  $("hud-time").textContent = isTerminal ? pathText : elapsed;
  $("sig-bars").className = `sig-bars${isInactive ? " connecting" : t.p2pActive ? "" : " relay"}`;
  $("hud-dot").className = `dot${isInactive ? "" : t.p2pActive ? " online" : " warning"}`;

  const dec = state.decoders.get(state.activeDisplayId);
  const stats = dec
    ? dec.snapshotStats()
    : { fps: 0, bitrateMbps: 0, decodeMs: 0, width: 0, height: 0, codecName: "--" };
  const hasFrame = stats.width > 0 && !isInactive;
  const frameRates = hasFrame
    ? `接收 ${stats.receivedFps} / 解码 ${stats.fps} / 绘制 ${stats.presentedFps} 帧/秒`
    : "接收 -- / 解码 -- / 绘制 -- 帧/秒";
  const bitrate = hasFrame ? `${stats.bitrateMbps.toFixed(1)} Mbps` : "--";
  const frmMs = (t.hostEncodeMs || 0) + (stats.decodeMs || 0);

  $("hud-path").textContent = pathText;
  $("hud-fps").textContent = hasFrame ? `${stats.presentedFps} fps` : "--";
  $("hud-fps").title = hasFrame ? frameRates : "";
  $("hud-bitrate").textContent = bitrate;
  $("hud-rtt").textContent = !isInactive && t.rttMs > 0 ? `${t.rttMs} ms` : "--";
  $("hud-frm").textContent = hasFrame && frmMs > 0 ? `${frmMs.toFixed(1)} ms` : "--";
  $("hud-frm").className = !hasFrame ? "" : frmMs > 35 ? "hud-danger" : frmMs > 18 ? "hud-warn" : "";
  $("hud-codec").textContent = hasFrame ? `${stats.codecName} · WebCodecs` : "--";
  $("hud-res").textContent = hasFrame ? `${stats.width}×${stats.height}` : "--×--";
  const stream = $("cc-stream-info");
  if (stream) {
    stream.textContent = hasFrame
      ? `${stats.width}×${stats.height} · ${stats.codecName} · ${stats.presentedFps} fps`
      : "等待画面";
  }

  $("net-detail-lines").textContent = isTakenOver
    ? "状态：当前会话已被您的另一台设备接管，已停止音视频与输入。"
    : isDisconnected
      ? "状态：连接已断开，已停止音视频与输入。"
      : isConnecting
        ? "状态：正在建立端到端加密通道...\n延迟：--   编码：--   帧率：--"
        : `路径：${pathText}   延迟：${t.rttMs > 0 ? `${t.rttMs} ms` : "--"}\n` +
          `编码 ${hasFrame ? stats.codecName : "--"} · ${frameRates}\n` +
          `视频 ${bitrate} · 上限 ${state.qualityProfile.maxBitrateKbps / 1000} Mbps\n` +
          `上次收帧 ${stats.lastPacketAgeMs == null ? "--" : stats.lastPacketAgeMs + " ms 前"} · 上次绘制 ${stats.lastPresentedAgeMs == null ? "--" : stats.lastPresentedAgeMs + " ms 前"}\n` +
          `帧耗时：${hasFrame ? `${frmMs.toFixed(1)} ms (编码 ${(t.hostEncodeMs || 0).toFixed(1)} + 解码 ${stats.decodeMs.toFixed(1)})` : "--"}`;
}

/**
 * 绑定远程会话顶栏、三分段控制中心（含 1~3 / ← / → 键切换）、链路诊断与文件抽屉事件。
 */
export function wireSessionEvents({
  state,
  showToast,
  closeSession,
  openPopover,
  closePopovers,
  openFileDrawer,
  closeFileDrawer,
  sendQualityProfile,
  handleDroppedFiles,
  toggleFullscreen,
  cycleDisplay,
  restoreDesktopSessionFocus,
}) {
  const canMutate = () => Boolean(state.grantedFullControl && !state.viewOnly);
  state.pixelView = installPixelView($, closePopovers, canMutate);
  const guardMutate = (msg) => {
    if (canMutate()) return true;
    showToast(msg);
    return false;
  };
  const blurAndRestore = (el) => {
    el?.blur?.();
    restoreDesktopSessionFocus?.();
  };
  const toggleHud = () => {
    state.hudVisible = !state.hudVisible;
    $("perf-hud").hidden = !state.hudVisible;
    syncControlCenterVisuals(state);
  };
  const copyDiagField = async (btn, text, okMsg) => {
    if (!text) return;
    if (await copyTextSafely(text)) {
      flashCopyButton(btn);
      showToast(okMsg);
    } else {
      showToast("剪贴板写入受限，请检查浏览器权限");
    }
  };

  $("btn-cancel-connect").onclick = () => closeSession(true);
  $("btn-sess-audio").onclick = (e) => {
    state.audio.setEnabled(!state.audio.enabled);
    syncControlCenterVisuals(state);
    sendQualityProfile();
    blurAndRestore(e.currentTarget);
  };
  $("btn-sess-files").onclick = (e) => {
    e.currentTarget.blur();
    openFileDrawer();
  };
  $("btn-drawer-close").onclick = () => closeFileDrawer();
  $("drawer-mask").onclick = () => closeFileDrawer();
  $("btn-sess-popout").onclick = (e) => {
    if (!state.popout?.openSystemPopup()) showToast("请允许浏览器弹出独立窗口");
    blurAndRestore(e.currentTarget);
  };
  $("btn-sess-pip").onclick = async (e) => {
    if (!(await state.popout?.openDocumentPip())) showToast("当前浏览器不支持 Document Picture-in-Picture");
    blurAndRestore(e.currentTarget);
  };
  $("btn-signal-pill").onclick = (e) => {
    openPopover("network");
    e.currentTarget.blur();
  };
  $("btn-ctrl-center").onclick = (e) => {
    openPopover("control");
    e.currentTarget.blur();
  };

  $("btn-toggle-hud").onclick = toggleHud;
  $("menu-hud-toggle").onclick = toggleHud;
  $("btn-run-diag").onclick = () => startLinkDiagnosis(state, showToast);
  $("btn-copy-clash").onclick = () => copyDiagField($("btn-copy-clash"), state.lastDiagBundle?.clash_rules, "已复制 Clash 规则");
  $("btn-copy-surge").onclick = () => copyDiagField($("btn-copy-surge"), state.lastDiagBundle?.surge_rules, "已复制 Surge 规则");
  $("btn-copy-ai-prompt").onclick = () => copyDiagField($("btn-copy-ai-prompt"), state.lastDiagBundle?.ai_prompt_chat, "已复制 AI 排障提示词");

  document.querySelectorAll("#popover-control .seg-tab").forEach((btn) => {
    btn.onclick = () => switchControlCenterTab(state, btn.dataset.ccTab);
  });
  document.querySelectorAll("[data-cc-wheel]").forEach((btn) => {
    btn.onclick = () => {
      if (state.remoteOs !== "macos" || !canMutate()) return;
      const percent = macWheelPercent(Number(btn.dataset.ccWheel));
      state.settings = { ...state.settings, macWheelPercent: percent };
      saveServerSettings({ macWheelPercent: percent });
      syncControlCenterVisuals(state);
    };
  });
  document.querySelectorAll("[data-cc-bitrate]").forEach((btn) => {
    btn.onclick = () => {
      const kbps = Number(btn.dataset.ccBitrate);
      sendQualityProfile(kbps, null, null);
      syncControlCenterVisuals(state);
      showToast(`已切换码率上限 ${Math.round(kbps / 1000)} Mbps`);
    };
  });
  document.querySelectorAll("[data-cc-fps]").forEach((btn) => {
    btn.onclick = () => {
      const fps = Number(btn.dataset.ccFps);
      sendQualityProfile(null, fps, null);
      syncControlCenterVisuals(state);
      showToast(`已切换目标帧率 ${fps} fps`);
    };
  });
  document.querySelectorAll("[data-cc-codec]").forEach((btn) => {
    btn.onclick = () => {
      const codec = btn.dataset.ccCodec;
      if (codec === "Hevc" && (!state.hevcCapable || state.textMode)) return;
      state.preferredCodec = codec;
      state.hevcFallbackNotified = false;
      sendQualityProfile(null, null, codec);
      syncControlCenterVisuals(state);
      showToast(`已请求切换至 ${codec === "Hevc" ? "HEVC" : "H.264"} 编码`);
    };
  });

  $("menu-refresh-idr").onclick = () => {
    state.transport?.requestIdrThrottled(state.activeDisplayId, 3);
    closePopovers();
    showToast("已请求刷新关键帧");
  };
  $("menu-view-only").onclick = () => {
    if (!state.grantedFullControl) {
      showToast("主机已锁定为仅观看权限，无法切换为操控模式");
      return;
    }
    state.viewOnly = !state.viewOnly;
    syncMutationControls(state);
    renderAppsV2List(state, closePopovers, showToast);
    if (state.viewOnly) state.input?.releaseAllModifiers();
  };
  $("menu-mobile-fit").onclick = () => {
    if (!guardMutate("当前为仅观看模式，禁止调整远端窗口") || !state.transport?.wasm) return;
    const next = !state.mobileFitActive;
    state.transport.sendControlBytes(
      state.transport.wasm.wasm_encode_mobile_viewport_fit({
        enabled: next,
        canvas_width_pt: Math.max(1, Math.round(window.innerWidth)),
        canvas_height_pt: Math.max(1, Math.round(window.innerHeight - 36)),
        device_pixel_ratio_x100: Math.round((window.devicePixelRatio || 1) * 100),
        is_tablet: window.innerWidth >= 768,
        font_zoom_delta: 0,
        force_restore_all: !next,
      })
    );
  };
  $("menu-popout").onclick = () => {
    closePopovers();
    if (!state.popout?.openSystemPopup()) showToast("请允许浏览器弹出独立窗口");
  };
  $("menu-pip").onclick = async () => {
    closePopovers();
    if (!(await state.popout?.openDocumentPip())) showToast("当前浏览器不支持 Document Picture-in-Picture");
  };
  $("menu-open-files").onclick = () => openFileDrawer();
  $("apps-v2-search").oninput = () => renderAppsV2List(state, closePopovers, showToast);
  $("menu-sync-clip").onclick = () => {
    if (!guardMutate("当前为仅观看模式，禁止写入远端剪贴板")) return;
    state.input?.pushLocalClipboardText();
    closePopovers();
    showToast("已同步本机剪贴板");
  };
  $("menu-cad").onclick = () => {
    if (!guardMutate("当前为仅观看模式，禁止发送系统组合键")) return;
    state.input?.sendQuickShortcut("ctrl_alt_del");
    closePopovers();
  };
  $("menu-next-display").onclick = () => {
    cycleDisplay(1);
    closePopovers();
  };
  $("menu-fullscreen").onclick = () => {
    toggleFullscreen();
    closePopovers();
  };
  $("menu-disconnect").onclick = () => closeSession(true);

  $("file-upload-input").onchange = (e) => {
    const files = Array.from(e.target.files || []);
    e.target.value = "";
    if (files.length) handleDroppedFiles(files, null);
  };
  $("btn-clear-transfers").onclick = () => state.files?.clearFinished();
  $("btn-fs-refresh").onclick = () => loadRemoteDir(state, showToast, state.fsPath);
  $("btn-fs-up").onclick = () => loadRemoteDir(state, showToast, state.fsParent || "");

  $("mbtn-touch-mode").onclick = () => {
    const next = state.input?.touchMode === "scroll" ? "pointer" : "scroll";
    state.input?.setTouchMode(next);
    $("mbtn-touch-mode").textContent = next === "scroll" ? "滚屏" : "指针";
    $("mbtn-touch-mode").classList.toggle("active", next === "scroll");
  };
  $("mbtn-ime").onclick = () => state.input?.focusIme();
  document.querySelectorAll("#mobile-bar [data-mod]").forEach((btn) => {
    btn.onclick = () => btn.classList.toggle("active", Boolean(state.input?.toggleLatchedMod(Number(btn.dataset.mod))));
  });
  document.querySelectorAll("#mobile-bar [data-shortcut]").forEach((btn) => {
    btn.onclick = () => state.input?.sendQuickShortcut(btn.dataset.shortcut);
  });

  // 捕获阶段优先处理本地浮层热键（Esc 关闭、控制中心 1~3 / ← / → 分段切换），严防泄漏到远端主机
  document.addEventListener(
    "keydown",
    (e) => {
      const drawerOpen = !$("file-drawer").hidden;
      const netOpen = !$("popover-network").hidden;
      const ctrlOpen = !$("popover-control").hidden;
      if (e.key === "Escape" && (drawerOpen || netOpen || ctrlOpen)) {
        e.preventDefault();
        e.stopPropagation();
        if (drawerOpen) closeFileDrawer();
        if (netOpen || ctrlOpen) closePopovers();
        return;
      }
      if (ctrlOpen && e.ctrlKey && e.altKey && e.code === "KeyM") {
        e.preventDefault();
        e.stopPropagation();
        closePopovers();
        return;
      }
      if (ctrlOpen && document.activeElement !== $("apps-v2-search")) {
        const idx = CC_TABS.indexOf(state.ccTab || "quality");
        if (e.key === "1" || e.key === "2" || e.key === "3") {
          e.preventDefault();
          switchControlCenterTab(state, CC_TABS[Number(e.key) - 1]);
        } else if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
          e.preventDefault();
          const step = e.key === "ArrowLeft" ? -1 : 1;
          switchControlCenterTab(state, CC_TABS[(idx + step + CC_TABS.length) % CC_TABS.length]);
        }
      }
    },
    true
  );

  document.addEventListener("pointerdown", (e) => {
    const t = e.target;
    if (
      (!$("popover-network").hidden && !$("popover-network").contains(t) && !$("btn-signal-pill").contains(t)) ||
      (!$("popover-control").hidden && !$("popover-control").contains(t) && !$("btn-ctrl-center").contains(t))
    ) {
      closePopovers();
    }
  });
  document.addEventListener("fullscreenchange", () => syncControlCenterVisuals(state));
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") state.input?.releaseAllModifiers();
    else if (document.visibilityState === "visible") {
      for (const dec of state.decoders.values()) dec.onVisibilityRestored();
    }
  });
}

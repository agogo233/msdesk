// @author kongweiguang
// 远程会话面板渲染器：顶栏显示器页签、穿透式等宽性能 HUD、8 分支白话链路诊断、
// 拼音搜索应用目录 V2 与右侧 400px 64 KiB 流式文件传输/目录抽屉。

import { startLinkDiagnosis } from "./diag_probe.js";
import { formatBytes, formatSpeed } from "./files.js";

const $ = (id) => document.getElementById(id);

/**
 * 为复制按钮提供 1.5 秒内联 `"已复制"` 瞬时态反馈，避免弹层内无感知。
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
 * 渲染顶栏多显示器页签并支持一键切换远端屏幕。
 */
export function renderDisplayTabs(state) {
  const box = $("sess-display-tabs");
  box.innerHTML = "";
  const list = state.displays.length ? state.displays : [{ id: 0, name: "显示屏 1", model_name: null }];
  for (const d of list) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = `display-tab${d.id === state.activeDisplayId ? " active" : ""}`;
    btn.textContent = d.model_name ? `${d.name} (${d.model_name})` : d.name;
    btn.onclick = () => {
      state.activeDisplayId = d.id;
      state.transport?.sendControlMsg({ SwitchDisplay: { display_id: d.id } });
      renderDisplayTabs(state);
    };
    box.appendChild(btn);
  }
}

/**
 * 刷新顶栏信号格、运行计时器、网络详情浮层与右下角穿透式等宽性能 HUD。
 */
export function updateSignalAndHud(state) {
  const elapsed = state.sessionStartAt ? formatDuration(performance.now() - state.sessionStartAt) : "00:00:00";
  $("sess-timer").textContent = elapsed;
  $("hud-time").textContent = elapsed;

  const t = state.telemetry;
  const pathText =
    t.linkMode === "p2p_lan"
      ? "LAN P2P"
      : t.linkMode === "p2p_wan"
        ? "WebRTC P2P"
        : t.linkMode === "relay"
          ? "RELAY (ENC)"
          : "CONNECTING";
  $("sig-bars").className = `sig-bars${t.p2pActive ? "" : " relay"}`;

  const dec = state.decoders.get(state.activeDisplayId);
  const stats = dec
    ? dec.snapshotStats()
    : { fps: 0, bitrateMbps: 0, decodeMs: 0, width: 0, height: 0, codecName: "--" };
  const frmMs = (t.hostEncodeMs || 0) + (stats.decodeMs || 0);

  $("hud-path").textContent = pathText;
  $("hud-fps").textContent = `${stats.fps} fps`;
  $("hud-bitrate").textContent = `${stats.bitrateMbps.toFixed(1)} Mbps`;
  $("hud-rtt").textContent = t.rttMs ? `${t.rttMs} ms` : "-- ms";
  $("hud-frm").textContent = `${frmMs.toFixed(1)} ms frm.`;
  $("hud-frm").className = frmMs > 35 ? "hud-danger" : frmMs > 18 ? "hud-warn" : "";
  $("hud-res").textContent = stats.width ? `${stats.width}×${stats.height}` : "--×--";

  $("net-detail-lines").textContent =
    `路径：${pathText}   RTT：${t.rttMs || "--"} ms\n` +
    `编码：${stats.codecName}   帧率：${stats.fps} fps   码率：${stats.bitrateMbps.toFixed(1)} Mbps\n` +
    `单帧耗时：${frmMs.toFixed(1)} ms (编码 ${(t.hostEncodeMs || 0).toFixed(1)} + 解码 ${stats.decodeMs.toFixed(1)})`;
}

/**
 * 使用 WASM 纯 Rust 拼音引擎过滤并渲染远端应用目录 V2（含空搜索结果安静提示与一键清空）。
 */
export function renderAppsV2List(state, closePopovers, showToast) {
  const box = $("apps-v2-list");
  const query = $("apps-v2-search").value || "";
  const wasm = state.transport?.wasm;
  box.innerHTML = "";
  const matched = state.appsV2.filter((app) =>
    wasm ? wasm.wasm_matches_app_query(query, app.name, app.english_name || null, app.window_titles || []) : true
  );
  if (!matched.length) {
    const empty = document.createElement("div");
    empty.className = "hint";
    empty.style.cssText = "display:flex;align-items:center;justify-content:space-between;gap:8px;padding:4px 2px;";
    const txt = document.createElement("span");
    txt.textContent = query.trim() ? "未找到匹配的应用" : "暂无可启动应用或正在同步列表";
    empty.appendChild(txt);
    if (query.trim()) {
      const clearBtn = document.createElement("button");
      clearBtn.type = "button";
      clearBtn.className = "btn btn-sm btn-ghost";
      clearBtn.textContent = "清空搜索";
      clearBtn.onclick = () => {
        $("apps-v2-search").value = "";
        renderAppsV2List(state, closePopovers, showToast);
        $("apps-v2-search").focus();
      };
      empty.appendChild(clearBtn);
    }
    box.appendChild(empty);
    return;
  }
  for (const app of matched.slice(0, 30)) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "menu-row";
    const nameSpan = document.createElement("span");
    nameSpan.textContent = app.name;
    const tagSpan = document.createElement("span");
    tagSpan.className = "mono";
    tagSpan.style.cssText = "font-size:11px;color:var(--muted)";
    tagSpan.textContent = app.is_running ? "运行中" : "启动";
    btn.append(nameSpan, tagSpan);
    btn.onclick = () => {
      state.transport?.sendControlMsg({
        LaunchRemoteApp: { name: app.name, executable_path: app.executable_path, args: [] },
      });
      closePopovers();
      showToast(`已请求启动 ${app.name}`);
    };
    box.appendChild(btn);
  }
}

/**
 * 渲染右侧 400px 抽屉的 64 KiB 流式上传/下载任务列表（安全使用 DOM API 防文件名 XSS）。
 */
export function renderTransferList(state, tasks) {
  const box = $("transfer-list");
  box.innerHTML = "";
  if (!tasks.length) {
    const empty = document.createElement("p");
    empty.className = "hint";
    empty.textContent = "将本地大文件直接拖入远程画布，或点击右上角「上传文件」。";
    box.appendChild(empty);
    return;
  }
  for (const t of tasks) {
    const pct = t.totalBytes > 0 ? Math.min(100, Math.round((t.transferredBytes / t.totalBytes) * 100)) : 0;
    const item = document.createElement("div");
    item.className = "transfer-item";

    const head = document.createElement("div");
    head.style.cssText = "display:flex;justify-content:space-between;gap:6px;";
    const strong = document.createElement("strong");
    strong.textContent = `${t.direction === "upload" ? "↑" : "↓"} ${t.fileName}`;
    const pctEl = document.createElement("span");
    pctEl.className = "mono";
    pctEl.textContent = `${pct}%`;
    head.append(strong, pctEl);

    const track = document.createElement("div");
    track.className = "progress-track";
    const fill = document.createElement("div");
    fill.className = "progress-fill";
    fill.style.width = `${pct}%`;
    track.appendChild(fill);

    const meta = document.createElement("div");
    meta.style.cssText = "display:flex;justify-content:space-between;color:var(--muted);";
    const detailSpan = document.createElement("span");
    detailSpan.textContent = t.detail;
    const speedSpan = document.createElement("span");
    speedSpan.className = "mono";
    speedSpan.textContent = `${formatBytes(t.transferredBytes)} / ${formatBytes(t.totalBytes)} · ${formatSpeed(t.speedBps)}`;
    meta.append(detailSpan, speedSpan);

    item.append(head, track, meta);
    if (t.state === "in_progress" || t.state === "handshaking") {
      const cancelBtn = document.createElement("button");
      cancelBtn.type = "button";
      cancelBtn.className = "btn btn-sm btn-ghost";
      cancelBtn.textContent = "取消";
      cancelBtn.onclick = () => state.files?.cancelTask(t.id);
      item.appendChild(cancelBtn);
    }
    box.appendChild(item);
  }
}

/**
 * 加载并渲染远端文件浏览器目录（安全使用 `textContent` 防特殊文件名注入）。
 */
export async function loadRemoteDir(state, showToast, path = "") {
  if (!state.files) return;
  try {
    const listing = await state.files.browseRemote(path);
    state.fsPath = listing.path || "";
    state.fsParent = listing.parent || null;
    $("fs-current-path").textContent = state.fsPath || "此电脑";
    const box = $("fs-entry-list");
    box.innerHTML = "";
    for (const entry of listing.entries || []) {
      const row = document.createElement("div");
      row.className = "fs-row";
      const isDir = entry.kind !== "File";
      const left = document.createElement("span");
      left.textContent = `${isDir ? "📁" : "📄"} ${entry.name}`;
      const right = document.createElement("span");
      right.className = "mono";
      right.style.color = "var(--muted)";
      right.textContent = isDir ? "打开" : formatBytes(entry.size_bytes);
      row.append(left, right);
      row.onclick = () => {
        if (isDir) loadRemoteDir(state, showToast, entry.path);
        else state.files.downloadFile(entry.path, entry.name).catch((e) => showToast(`下载失败：${e.message}`));
      };
      box.appendChild(row);
    }
  } catch (err) {
    const box = $("fs-entry-list");
    box.innerHTML = "";
    const p = document.createElement("p");
    p.className = "hint";
    p.textContent = `目录加载失败：${err.message}`;
    box.appendChild(p);
  }
}

/**
 * 绑定远程会话顶栏、网络诊断浮层、控制中心菜单、文件抽屉与移动端触控快捷栏交互事件。
 */
export function wireSessionEvents({
  state,
  showToast,
  closeSession,
  closePopovers,
  openFileDrawer,
  closeFileDrawer,
  sendQualityProfile,
  handleDroppedFiles,
  toggleFullscreen,
}) {
  $("btn-cancel-connect").onclick = () => closeSession(true);
  $("btn-sess-audio").onclick = () => {
    const next = !state.audio.enabled;
    state.audio.setEnabled(next);
    $("btn-sess-audio").textContent = next ? "🔊" : "🔇";
  };
  $("btn-sess-files").onclick = () => openFileDrawer();
  $("btn-drawer-close").onclick = () => closeFileDrawer();
  $("drawer-mask").onclick = () => closeFileDrawer();
  $("btn-sess-popout").onclick = () => {
    if (!state.popout?.openSystemPopup()) showToast("请允许浏览器弹出独立窗口");
  };
  $("btn-sess-pip").onclick = async () => {
    if (!(await state.popout?.openDocumentPip())) showToast("当前浏览器不支持 Document Picture-in-Picture");
  };
  $("btn-signal-pill").onclick = () => {
    const s = $("popover-network").hidden;
    closePopovers();
    $("popover-network").hidden = !s;
  };
  $("btn-ctrl-center").onclick = () => {
    const s = $("popover-control").hidden;
    closePopovers();
    $("popover-control").hidden = !s;
  };
  $("btn-toggle-hud").onclick = () => {
    state.hudVisible = !state.hudVisible;
    $("perf-hud").hidden = !state.hudVisible;
  };
  $("btn-run-diag").onclick = () => startLinkDiagnosis(state, showToast);
  $("btn-copy-clash").onclick = () =>
    state.lastDiagBundle &&
    navigator.clipboard?.writeText(state.lastDiagBundle.clash_rules).then(() => {
      flashCopyButton($("btn-copy-clash"));
      showToast("已复制 Clash 规则");
    });
  $("btn-copy-surge").onclick = () =>
    state.lastDiagBundle &&
    navigator.clipboard?.writeText(state.lastDiagBundle.surge_rules).then(() => {
      flashCopyButton($("btn-copy-surge"));
      showToast("已复制 Surge 规则");
    });
  $("btn-copy-ai-prompt").onclick = () =>
    state.lastDiagBundle &&
    navigator.clipboard?.writeText(state.lastDiagBundle.ai_prompt_chat).then(() => {
      flashCopyButton($("btn-copy-ai-prompt"));
      showToast("已复制 AI 排障提示词");
    });

  document.querySelectorAll("#popover-control [data-quality]").forEach((btn) => {
    btn.onclick = () => {
      const [kbps, fps] = btn.dataset.quality.split(":").map(Number);
      sendQualityProfile(kbps, fps);
      closePopovers();
      showToast(`已切换画质 ${Math.round(kbps / 1000)}M · ${fps}fps`);
    };
  });
  $("menu-force-h264").onclick = () => {
    state.hevcSupported = false;
    sendQualityProfile(14_000, 60, "H264");
    closePopovers();
  };
  $("menu-refresh-idr").onclick = () => {
    state.transport?.requestIdrThrottled(state.activeDisplayId, 3);
    closePopovers();
  };
  $("menu-view-only").onclick = () => {
    state.viewOnly = !state.viewOnly;
    $("menu-view-only-tag").textContent = state.viewOnly ? "开" : "关";
    if (state.viewOnly) state.input?.releaseAllModifiers();
  };
  $("menu-mobile-fit").onclick = () => {
    if (!state.transport?.wasm) return;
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
  $("menu-apps-v2").onclick = () => {
    const panel = $("apps-v2-panel");
    panel.hidden = !panel.hidden;
    if (!panel.hidden) {
      state.transport?.sendControlMsg("ListAppsCatalogV2");
      $("apps-v2-search").focus();
    }
  };
  $("apps-v2-search").oninput = () => renderAppsV2List(state, closePopovers, showToast);
  $("menu-sync-clip").onclick = () => {
    state.input?.pushLocalClipboardText();
    closePopovers();
    showToast("已同步本机剪贴板");
  };
  $("menu-cad").onclick = () => {
    state.input?.sendQuickShortcut("ctrl_alt_del");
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
    btn.onclick = () =>
      btn.classList.toggle("active", Boolean(state.input?.toggleLatchedMod(Number(btn.dataset.mod))));
  });
  document.querySelectorAll("#mobile-bar [data-shortcut]").forEach((btn) => {
    btn.onclick = () => state.input?.sendQuickShortcut(btn.dataset.shortcut);
  });

  // 全局 Escape（捕获阶段优先收起本地弹层/抽屉，避免把 Esc 误发给远端）与外点收起悬浮菜单
  document.addEventListener(
    "keydown",
    (e) => {
      if (e.key !== "Escape") return;
      const drawerOpen = !$("file-drawer").hidden;
      const netOpen = !$("popover-network").hidden;
      const ctrlOpen = !$("popover-control").hidden;
      if (drawerOpen || netOpen || ctrlOpen) {
        e.preventDefault();
        e.stopPropagation();
        if (drawerOpen) closeFileDrawer();
        if (netOpen || ctrlOpen) closePopovers();
      }
    },
    true
  );
  document.addEventListener("pointerdown", (e) => {
    const t = e.target;
    if (!$("popover-network").hidden && !$("popover-network").contains(t) && !$("btn-signal-pill").contains(t)) {
      $("popover-network").hidden = true;
    }
    if (!$("popover-control").hidden && !$("popover-control").contains(t) && !$("btn-ctrl-center").contains(t)) {
      $("popover-control").hidden = true;
    }
  });

  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") state.input?.releaseAllModifiers();
    else if (document.visibilityState === "visible") {
      for (const dec of state.decoders.values()) dec.onVisibilityRestored();
    }
  });
}

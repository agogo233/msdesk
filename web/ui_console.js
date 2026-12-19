// @author kongweiguang
// 主控制台视图与事件模块：纯净侧栏（快速连接 + 可折叠我的设备）、顶栏账号/设置切换、
// Apple HIG 设备指挥卡 + 2×2 快捷工具网格、最近连接胶囊与诚实剪贴板复制闭环。

import {
  fetchAccountDevices,
  heartbeatBrowserController,
  loadAuthSession,
  logoutAccount,
  probeServerHealth,
  registerBrowserController,
  resolveDefaultRelayUrl,
  saveServerSettings,
} from "./api.js";
import { AccountAuthController } from "./auth_form.js";
import { detectBrowserClientName, ensureWasmLoaded } from "./transport.js";
import { copyTextSafely, createOsBadgeElement, formatOsName } from "./ui_icons.js";

const RECENT_KEY = "nndesk_web_recent_v1";
const $ = (id) => document.getElementById(id);

/**
 * 异步操作期间禁用触发按钮防连点，保留子 DOM（如 SVG 图标）仅切临时忙碌态。
 */
async function withButtonBusy(btn, busyText, fn) {
  if (!btn || btn.disabled) return;
  const labelEl = btn.querySelector(".tool-card-title") || btn;
  const orig = labelEl.textContent;
  btn.disabled = true;
  if (busyText) labelEl.textContent = busyText;
  try {
    return await fn();
  } finally {
    btn.disabled = false;
    labelEl.textContent = orig;
  }
}

/**
 * 切换主控制台视图（`assist` / `devices` / `account` / `settings`），
 * 记录非浮层主视图以支持顶栏「账号 / 设置」再点一次返回原视图（1:1 对齐桌面端）。
 */
export function switchConsoleView(state, view) {
  if (view === "assist" || view === "devices") {
    state.lastMainView = view;
  }
  state.activeConsoleView = view;
  for (const name of ["assist", "devices", "account", "settings"]) {
    const sec = $(`view-${name}`);
    if (sec) sec.hidden = name !== view;
  }
  document.querySelectorAll(".sidebar .nav-item[data-nav]").forEach((btn) => {
    const isAssist = btn.dataset.nav === "assist";
    const isSelectedDev = btn.dataset.ep && btn.dataset.ep === state.selectedEndpointId;
    btn.classList.toggle("active", (view === "assist" && isAssist) || (view === "devices" && Boolean(isSelectedDev)));
  });
  $("btn-nav-account")?.classList.toggle("active", view === "account");
  $("btn-nav-settings")?.classList.toggle("active", view === "settings");
}

/**
 * 读取本地持久化的最近连接目标列表（最多 6 条）。
 */
export function loadRecents() {
  try {
    const raw = JSON.parse(localStorage.getItem(RECENT_KEY) || "[]");
    return Array.isArray(raw) ? raw : [];
  } catch {
    return [];
  }
}

/**
 * 写入并刷新最近连接目标列表。
 */
function persistRecents(list) {
  try {
    localStorage.setItem(RECENT_KEY, JSON.stringify(list.slice(0, 6)));
  } catch {}
  renderRecentChips();
}

/**
 * 保存一条最近连接目标（按目标去重置顶）并刷新胶囊区。
 */
export function saveRecentTarget(target, label) {
  const clean = String(target || "").trim();
  if (!clean) return;
  const list = loadRecents().filter((r) => r.target !== clean);
  list.unshift({ target: clean, label: label || clean.slice(0, 16) });
  persistRecents(list);
}

/**
 * 渲染快速连接页的「最近连接」快捷回填胶囊（支持单条移除与一键清空）。
 */
export function renderRecentChips() {
  const box = $("recent-chips");
  if (!box) return;
  box.innerHTML = "";
  const list = loadRecents();
  box.hidden = list.length === 0;
  if (!list.length) return;

  for (const item of list) {
    const chip = document.createElement("span");
    chip.className = "chip mono";
    const pickBtn = document.createElement("button");
    pickBtn.type = "button";
    pickBtn.className = "chip-pick";
    pickBtn.textContent = item.label;
    pickBtn.title = item.target;
    pickBtn.onclick = () => {
      $("assist-target").value = item.target;
      // 最近目标不携带凭据来源，清除旧分享 PIN 标记，避免污染本次用户输入。
      delete $("assist-cred").dataset.authMethod;
      $("assist-cred").focus();
    };
    const delBtn = document.createElement("button");
    delBtn.type = "button";
    delBtn.className = "chip-del";
    delBtn.title = "移除记录";
    delBtn.textContent = "×";
    delBtn.onclick = () => persistRecents(loadRecents().filter((r) => r.target !== item.target));
    chip.append(pickBtn, delBtn);
    box.appendChild(chip);
  }

  if (list.length >= 2) {
    const clearBtn = document.createElement("button");
    clearBtn.type = "button";
    clearBtn.className = "btn btn-sm btn-ghost";
    clearBtn.textContent = "清空";
    clearBtn.onclick = () => persistRecents([]);
    box.appendChild(clearBtn);
  }
}

/**
 * 渲染左侧导航「我的设备」列表（含在线计数、原创几何 OS 图标）与右侧 Apple HIG 设备指挥卡。
 */
export function renderDevices(state) {
  const listEl = $("sidebar-device-list");
  const countEl = $("devices-count");
  const onlineCount = state.devices.filter((d) => d.online).length;
  if (countEl) countEl.textContent = `${onlineCount}/${state.devices.length}`;

  if (listEl) {
    listEl.innerHTML = "";
    listEl.hidden = Boolean(state.devicesCollapsed);
    if (!state.auth?.token) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "sidebar-hint-btn";
      btn.textContent = "登录账号以同步设备…";
      btn.onclick = () => switchConsoleView(state, "account");
      listEl.appendChild(btn);
    } else if (!state.devices.length) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "sidebar-hint-btn";
      btn.textContent = "暂无受控电脑（点击查看）";
      btn.onclick = () => switchConsoleView(state, "devices");
      listEl.appendChild(btn);
    } else {
      for (const dev of state.devices) {
        const isSelected = state.activeConsoleView === "devices" && state.selectedEndpointId === dev.endpoint_id;
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = `nav-item${isSelected ? " active" : ""}${dev.online ? "" : " offline"}`;
        btn.dataset.nav = "devices";
        btn.dataset.ep = dev.endpoint_id;
        const dot = document.createElement("span");
        dot.className = `dot${dev.online ? " online" : ""}`;
        const osIcon = createOsBadgeElement(dev.os, Boolean(dev.online), "sm");
        const name = document.createElement("span");
        name.className = "nav-item-name";
        name.textContent = dev.name || dev.endpoint_id.slice(0, 12);
        btn.append(dot, osIcon, name);
        btn.onclick = () => {
          state.selectedEndpointId = dev.endpoint_id;
          switchConsoleView(state, "devices");
          renderDevices(state);
        };
        listEl.appendChild(btn);
      }
    }
  }

  const selected =
    state.devices.find((d) => d.endpoint_id === state.selectedEndpointId) || state.devices[0] || null;
  const emptyCard = $("dev-empty-card");
  const workbench = $("dev-workbench");
  if (!state.auth?.token || !selected) {
    if (emptyCard) emptyCard.hidden = false;
    if (workbench) workbench.hidden = true;
    const isLoggedIn = Boolean(state.auth?.token);
    if ($("dev-empty-title")) {
      $("dev-empty-title").textContent = isLoggedIn
        ? "当前账号下暂无已注册的受控电脑"
        : "登录账号以同步你的受控电脑";
    }
    if ($("dev-empty-desc")) {
      $("dev-empty-desc").textContent = isLoggedIn
        ? "在需要被控的电脑上安装 nnDesk 桌面端并登录同一账号后，将自动出现在左侧「我的设备」列表。"
        : "登录后将自动把当前浏览器注册为同账号主控节点，一键免密直连在线设备。";
    }
    if ($("btn-dev-empty-action")) {
      $("btn-dev-empty-action").textContent = isLoggedIn ? "立即同步设备" : "前往登录";
    }
    return;
  }

  state.selectedEndpointId = selected.endpoint_id;
  if (emptyCard) emptyCard.hidden = true;
  if (workbench) workbench.hidden = false;

  const osSlot = $("dev-os-slot");
  if (osSlot) {
    osSlot.innerHTML = "";
    osSlot.appendChild(createOsBadgeElement(selected.os, Boolean(selected.online), "lg"));
  }
  $("dev-title").textContent = selected.name || selected.endpoint_id.slice(0, 12);
  $("dev-status-badge").className = `status-badge${selected.online ? " online" : ""}`;
  $("dev-status-badge").innerHTML = `<span class="dot${selected.online ? " online" : ""}"></span>${selected.online ? "在线" : "离线"}`;
  const shortEp = `${selected.endpoint_id.slice(0, 14)}…`;
  $("dev-summary").textContent = `${formatOsName(selected.os)} · 同账号 Ed25519 免密信任 · ${shortEp}`;
  $("btn-dev-connect").disabled = !selected.online;
  $("btn-dev-viewonly").disabled = !selected.online;
  $("btn-dev-files").disabled = !selected.online;
  $("btn-dev-force-relay").disabled = !selected.online;
}

/**
 * 同步登录账号状态、将浏览器持久化 Ed25519 节点注册为同账号 `controller` 并拉取受控设备列表。
 */
export async function syncAccountAndDevices(state, showToast, quiet = false) {
  const pillLabel = $("account-label");
  const dot = $("account-dot");
  if (!state.auth?.token) {
    pillLabel.textContent = "登录账号";
    dot.className = "dot";
    $("account-logged-out").hidden = false;
    $("account-logged-in").hidden = true;
    state.devices = [];
    state.selectedEndpointId = "";
    renderDevices(state);
    return;
  }

  pillLabel.textContent = state.auth.user?.username || "已登录";
  dot.className = "dot online";
  $("account-logged-out").hidden = true;
  $("account-logged-in").hidden = false;
  $("acc-user-title").textContent = `账号：${state.auth.user?.username || ""}`;
  $("acc-user-meta").textContent = `服务器：${state.auth.serverUrl}`;

  try {
    const serverUrl = state.auth.serverUrl || state.settings.serverUrl;
    const relayUrl = resolveDefaultRelayUrl(serverUrl, state.settings.relayUrl);
    const wasm = await ensureWasmLoaded();
    const id = wasm.get_or_create_browser_identity();
    state.localEndpointId = id.endpoint_id;
    $("local-ep-display").value = id.endpoint_id;
    await registerBrowserController(
      serverUrl,
      state.auth.token,
      id.endpoint_id,
      detectBrowserClientName(),
      relayUrl
    );
    const resp = await fetchAccountDevices(serverUrl, state.auth.token);
    state.devices = Array.isArray(resp.devices) ? resp.devices : [];
    renderDevices(state);
    if (state.heartbeatTimer) clearInterval(state.heartbeatTimer);
    state.heartbeatTimer = setInterval(() => {
      if (!state.auth?.token) return;
      heartbeatBrowserController(serverUrl, state.auth.token, id.endpoint_id, relayUrl).catch(() => {});
    }, 45_000);
    if (!quiet) showToast(`已同步 ${state.devices.length} 台设备`);
  } catch (err) {
    if (err.status === 401) {
      if (state.heartbeatTimer) {
        clearInterval(state.heartbeatTimer);
        state.heartbeatTimer = null;
      }
      await logoutAccount(state.auth.serverUrl, null, "", { rotateIdentity: false });
      state.auth = null;
      await syncAccountAndDevices(state, showToast, true);
      showToast("登录已过期，请重新登录");
    } else if (!quiet) {
      showToast(`同步失败：${err.message}`);
    }
  }
}

/**
 * 绑定主控制台事件与协助口令智能拆分；自动拆填的分享 PIN 保留显式来源，手工编辑后立即失效。
 */
export function wireConsoleEvents({ state, applyTheme, showToast, startSession }) {
  const toggleTopView = (target) => {
    const next = state.activeConsoleView === target ? state.lastMainView || "assist" : target;
    switchConsoleView(state, next);
    renderDevices(state);
  };

  document.querySelector('.sidebar .nav-item[data-nav="assist"]').onclick = () => {
    switchConsoleView(state, "assist");
    renderDevices(state);
  };
  $("btn-devices-toggle").onclick = () => {
    state.devicesCollapsed = !state.devicesCollapsed;
    $("btn-devices-toggle").setAttribute("aria-expanded", String(!state.devicesCollapsed));
    $("devices-chevron")?.classList.toggle("collapsed", state.devicesCollapsed);
    $("sidebar-device-list").hidden = state.devicesCollapsed;
  };
  $("btn-nav-account").onclick = () => toggleTopView("account");
  $("btn-nav-settings").onclick = () => toggleTopView("settings");

  $("btn-dev-empty-action").onclick = () => {
    if (!state.auth?.token) {
      switchConsoleView(state, "account");
      return;
    }
    withButtonBusy($("btn-dev-empty-action"), "同步中...", () => syncAccountAndDevices(state, showToast, false));
  };

  $("btn-theme-cycle").onclick = () => {
    const order = ["system", "light", "dark"];
    applyTheme(order[(order.indexOf(state.settings.theme) + 1) % order.length]);
  };
  $("set-theme").onchange = (e) => applyTheme(e.target.value);
  $("set-swap-mod").onchange = (e) => {
    state.settings = saveServerSettings({ swapCtrlCmd: e.target.checked });
  };

  for (const [id, key] of [
    ["set-server-url", "serverUrl"],
    ["set-relay-url", "relayUrl"],
    ["set-ice-url", "customIceUrl"],
    ["set-ice-user", "customIceUser"],
    ["set-ice-cred", "customIceCredential"],
  ]) {
    $(id).value = state.settings[key] || "";
    $(id).onchange = (e) => {
      state.settings = saveServerSettings({ [key]: e.target.value.trim() });
    };
  }
  $("acc-server-url").value = state.settings.serverUrl || "";

  $("btn-test-server").onclick = () =>
    withButtonBusy($("btn-test-server"), "探测中...", async () => {
      try {
        const res = await probeServerHealth($("set-server-url").value);
        const relayOn = res.embedded_relay_enabled ?? res.relay_enabled;
        $("set-server-probe").textContent = `连通正常（${res.rttMs} ms）· 内置中继：${relayOn ? "已启用" : "未启用"}`;
      } catch (err) {
        $("set-server-probe").textContent = `探测失败：${err.message}`;
      }
    });

  // 手工编辑任一输入框都清除自动拆填来源，确保用户输入的 6 位密码仍可自动回退。
  const clearAssistAuthMethod = () => { delete $("assist-cred").dataset.authMethod; };
  $("assist-target").addEventListener("input", clearAssistAuthMethod);
  $("assist-cred").addEventListener("input", clearAssistAuthMethod);
  $("assist-target").addEventListener("paste", () => {
    setTimeout(async () => {
      try {
        const wasm = await ensureWasmLoaded();
        const parsed = wasm.wasm_parse_share_input($("assist-target").value);
        if (parsed.target) $("assist-target").value = parsed.target;
        if (parsed.pin && (!$("assist-cred").value || $("assist-cred").value === parsed.pin)) {
          $("assist-cred").value = parsed.pin;
          $("assist-cred").dataset.authMethod = "pin";
        }
      } catch {}
    }, 0);
  });
  $("assist-form").onsubmit = (e) => {
    e.preventDefault();
    withButtonBusy($("btn-assist-connect"), "连接中...", () =>
      startSession({
        rawTarget: $("assist-target").value,
        credential: $("assist-cred").value,
        authMethod: $("assist-cred").dataset.authMethod || "",
      })
    );
  };
  $("btn-copy-local-ep").onclick = async () => {
    try {
      const wasm = await ensureWasmLoaded();
      const id = wasm.get_or_create_browser_identity();
      state.localEndpointId = id.endpoint_id;
      $("local-ep-display").value = id.endpoint_id;
      const ok = await copyTextSafely(id.endpoint_id);
      showToast(ok ? "已复制浏览器 EndpointId" : "剪贴板写入受限，请手动复制输入框内容");
    } catch (err) {
      showToast(`生成节点 ID 失败：${err?.message || err}`, 3200);
    }
  };

  const authController = new AccountAuthController({
    state,
    elements: {
      form: $("account-logged-out"),
      serverUrl: $("acc-server-url"),
      username: $("acc-username"),
      password: $("acc-password"),
      inviteRow: $("acc-invite-row"),
      inviteInput: $("acc-invite"),
      inviteLabel: $("acc-invite-label"),
      policyHint: $("acc-policy-hint"),
      error: $("acc-error"),
      submit: $("btn-acc-submit"),
      toggle: $("btn-acc-toggle-mode"),
      title: $("acc-form-title"),
    },
    onServerChosen: (server) => {
      state.settings = saveServerSettings({ serverUrl: server });
      $("set-server-url").value = server;
    },
    onAuthenticated: async () => {
      state.auth = loadAuthSession();
      await syncAccountAndDevices(state, showToast, false);
      switchConsoleView(state, state.devices.length ? "devices" : "assist");
      renderDevices(state);
    },
  });
  authController.applyPolicy(state.registerPolicy);
  authController.renderMode();
  if (state.registerMode) authController.schedulePolicyProbe(0);

  $("acc-server-url").addEventListener("input", () => authController.handleServerUrlChanged(250));
  $("acc-server-url").addEventListener("change", () => authController.handleServerUrlChanged(0));
  $("acc-invite")?.addEventListener("input", () => authController.clearInviteInvalid());
  $("btn-acc-toggle-mode").onclick = () => authController.toggleMode();
  $("account-logged-out").onsubmit = (e) => authController.submit(e);
  $("btn-acc-sync-now").onclick = () =>
    withButtonBusy($("btn-acc-sync-now"), "同步中...", () => syncAccountAndDevices(state, showToast, false));
  $("btn-sync-devices").onclick = () =>
    withButtonBusy($("btn-sync-devices"), "刷新中...", () => syncAccountAndDevices(state, showToast, false));

  $("btn-acc-logout").onclick = async () => {
    if (state.heartbeatTimer) {
      clearInterval(state.heartbeatTimer);
      state.heartbeatTimer = null;
    }
    let endpointId = state.localEndpointId || "";
    if (!endpointId) {
      try {
        const wasm = await ensureWasmLoaded();
        endpointId = wasm.get_or_create_browser_identity()?.endpoint_id || "";
      } catch {}
    }
    await logoutAccount(state.auth?.serverUrl, state.auth?.token, endpointId, { rotateIdentity: true });
    state.auth = null;
    state.devices = [];
    state.selectedEndpointId = "";
    state.localEndpointId = "";
    if ($("local-ep-display")) $("local-ep-display").value = "";
    await syncAccountAndDevices(state, showToast, true);
    showToast("已退出登录并解绑当前浏览器信任凭据");
  };

  const connectSelected = (extra = {}) => {
    const dev = state.devices.find((d) => d.endpoint_id === state.selectedEndpointId);
    if (!dev || !dev.online) return;
    startSession({
      rawTarget: dev.endpoint_id,
      authMethod: "trusted",
      relayUrlOverride: dev.relay_url || "",
      hostNameHint: dev.name,
      ...extra,
    });
  };
  $("btn-dev-connect").onclick = () => connectSelected();
  $("btn-dev-viewonly").onclick = () => connectSelected({ viewOnly: true });
  $("btn-dev-files").onclick = () => connectSelected({ openFilesAfter: true });
  $("btn-dev-force-relay").onclick = () => connectSelected({ forceRelay: true });
  $("btn-dev-copy-ep").onclick = async () => {
    const dev = state.devices.find((d) => d.endpoint_id === state.selectedEndpointId);
    if (!dev) return;
    const ok = await copyTextSafely(dev.endpoint_id);
    showToast(ok ? "已复制设备 EndpointId" : "剪贴板写入受限，请检查浏览器权限");
  };
}

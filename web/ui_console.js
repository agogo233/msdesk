// @author kongweiguang
// 主控制台视图与事件模块：侧栏设备列表、Hero 预览卡、最近连接胶囊、账号登录/同步与设置项绑定。

import {
  fetchAccountDevices,
  heartbeatBrowserController,
  loadAuthSession,
  loginAccount,
  logoutAccount,
  probeServerHealth,
  registerAccount,
  registerBrowserController,
  resolveDefaultRelayUrl,
  saveServerSettings,
} from "./api.js";
import { detectBrowserClientName, ensureWasmLoaded } from "./transport.js";

const RECENT_KEY = "nndesk_web_recent_v1";
const $ = (id) => document.getElementById(id);

/**
 * 异步操作期间禁用触发按钮并切换加载文案，杜绝连点重复提交。
 */
async function withButtonBusy(btn, busyText, fn) {
  if (!btn || btn.disabled) return;
  const orig = btn.textContent;
  btn.disabled = true;
  btn.textContent = busyText;
  try {
    return await fn();
  } finally {
    btn.disabled = false;
    btn.textContent = orig;
  }
}

/**
 * 切换主控制台视图（`assist` / `devices` / `account` / `settings`）。
 */
export function switchConsoleView(view) {
  for (const name of ["assist", "devices", "account", "settings"]) {
    $(`view-${name}`).hidden = name !== view;
  }
  document.querySelectorAll(".sidebar .nav-item[data-nav]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.nav === view && !btn.dataset.ep);
  });
}

/**
 * 读取本地持久化的最近连接目标列表（最多 6 条）。
 */
export function loadRecents() {
  try {
    return JSON.parse(localStorage.getItem(RECENT_KEY) || "[]");
  } catch {
    return [];
  }
}

/**
 * 保存一条最近连接目标（按目标去重置顶）并刷新胶囊区。
 */
export function saveRecentTarget(target, label) {
  const clean = String(target || "").trim();
  if (!clean) return;
  const list = loadRecents().filter((r) => r.target !== clean);
  list.unshift({ target: clean, label: label || clean.slice(0, 16) });
  try {
    localStorage.setItem(RECENT_KEY, JSON.stringify(list.slice(0, 6)));
  } catch {}
  renderRecentChips();
}

/**
 * 渲染远程协助页的「最近连接」快捷回填胶囊。
 */
export function renderRecentChips() {
  const box = $("recent-chips");
  box.innerHTML = "";
  for (const item of loadRecents()) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "chip mono";
    btn.textContent = item.label;
    btn.title = item.target;
    btn.onclick = () => {
      $("assist-target").value = item.target;
      $("assist-cred").focus();
    };
    box.appendChild(btn);
  }
}

/**
 * 渲染左侧导航「我的设备」列表与右侧设备详情 Hero 预览卡。
 */
export function renderDevices(state) {
  const listEl = $("sidebar-device-list");
  listEl.innerHTML = "";
  for (const dev of state.devices) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = `nav-item${state.selectedEndpointId === dev.endpoint_id ? " active" : ""}`;
    btn.dataset.nav = "devices";
    btn.dataset.ep = dev.endpoint_id;
    const dot = document.createElement("span");
    dot.className = `dot${dev.online ? " online" : ""}`;
    const name = document.createElement("span");
    name.className = "nav-item-name";
    name.textContent = dev.name || dev.endpoint_id.slice(0, 12);
    btn.append(dot, name);
    btn.onclick = () => {
      state.selectedEndpointId = dev.endpoint_id;
      switchConsoleView("devices");
      renderDevices(state);
    };
    listEl.appendChild(btn);
  }

  const selected =
    state.devices.find((d) => d.endpoint_id === state.selectedEndpointId) || state.devices[0];
  if (!state.auth || !selected) {
    $("dev-empty-card").hidden = false;
    $("dev-hero-shell").hidden = true;
    $("dev-title").textContent = "我的设备";
    $("dev-status-badge").innerHTML = `<span class="dot"></span>${state.auth ? "暂无主机" : "未登录"}`;
    return;
  }

  state.selectedEndpointId = selected.endpoint_id;
  $("dev-empty-card").hidden = true;
  $("dev-hero-shell").hidden = false;
  $("dev-title").textContent = selected.name;
  $("dev-status-badge").className = `status-badge${selected.online ? " online" : ""}`;
  $("dev-status-badge").innerHTML = `<span class="dot${selected.online ? " online" : ""}"></span>${selected.online ? "在线" : "离线"}`;
  $("dev-hero-os").textContent = `${String(selected.os || "unknown").toUpperCase()} · ${selected.endpoint_id.slice(0, 16)}…`;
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
      syncAccountAndDevices(state, showToast, true);
      showToast("登录已过期，请重新登录");
    } else if (!quiet) {
      showToast(`同步失败：${err.message}`);
    }
  }
}

/**
 * 绑定主控制台导航、账号登录注册、协助口令智能拆分、设备 Hero 动作与设置表单事件。
 */
export function wireConsoleEvents({ state, applyTheme, showToast, startSession }) {
  document.querySelectorAll(".sidebar .nav-item[data-nav]").forEach((btn) => {
    btn.onclick = () => switchConsoleView(btn.dataset.nav);
  });
  $("btn-nav-account").onclick = () => switchConsoleView("account");
  $("btn-goto-account").onclick = () => switchConsoleView("account");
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

  $("assist-target").addEventListener("paste", () => {
    setTimeout(async () => {
      try {
        const wasm = await ensureWasmLoaded();
        const parsed = wasm.wasm_parse_share_input($("assist-target").value);
        if (parsed.target) $("assist-target").value = parsed.target;
        if (parsed.pin && !$("assist-cred").value) $("assist-cred").value = parsed.pin;
      } catch {}
    }, 0);
  });
  $("btn-assist-connect").onclick = () =>
    withButtonBusy($("btn-assist-connect"), "连接中...", () =>
      startSession({ rawTarget: $("assist-target").value, credential: $("assist-cred").value })
    );
  $("btn-copy-local-ep").onclick = async () => {
    const wasm = await ensureWasmLoaded();
    const id = wasm.get_or_create_browser_identity();
    $("local-ep-display").value = id.endpoint_id;
    await navigator.clipboard?.writeText(id.endpoint_id).catch(() => {});
    showToast("已复制浏览器 EndpointId");
  };

  $("btn-acc-toggle-mode").onclick = () => {
    state.registerMode = !state.registerMode;
    $("acc-invite-row").hidden = !state.registerMode;
    $("btn-acc-submit").textContent = state.registerMode ? "注册并登录" : "登录";
    $("btn-acc-toggle-mode").textContent = state.registerMode ? "已有账号？去登录" : "切换为注册新账号";
  };
  $("btn-acc-submit").onclick = () =>
    withButtonBusy($("btn-acc-submit"), state.registerMode ? "注册中..." : "登录中...", async () => {
      const server = $("acc-server-url").value.trim() || window.location.origin;
      state.settings = saveServerSettings({ serverUrl: server });
      $("set-server-url").value = server;
      try {
        if (state.registerMode) {
          await registerAccount(server, $("acc-username").value, $("acc-password").value, $("acc-invite").value);
        } else {
          await loginAccount(server, $("acc-username").value, $("acc-password").value);
        }
        state.auth = loadAuthSession();
        await syncAccountAndDevices(state, showToast, false);
        switchConsoleView("devices");
      } catch (err) {
        showToast(err.message, 3500);
      }
    });
  $("btn-acc-sync-now").onclick = () =>
    withButtonBusy($("btn-acc-sync-now"), "同步中...", () => syncAccountAndDevices(state, showToast, false));
  $("btn-sync-devices").onclick = () =>
    withButtonBusy($("btn-sync-devices"), "同步中...", () => syncAccountAndDevices(state, showToast, false));
  $("btn-acc-logout").onclick = async () => {
    if (state.heartbeatTimer) {
      clearInterval(state.heartbeatTimer);
      state.heartbeatTimer = null;
    }
    let endpointId = $("local-ep-display")?.value?.trim() || "";
    if (!endpointId) {
      try {
        const wasm = await ensureWasmLoaded();
        endpointId = wasm.get_or_create_browser_identity()?.endpoint_id || "";
      } catch {}
    }
    await logoutAccount(state.auth?.serverUrl, state.auth?.token, endpointId, {
      rotateIdentity: true,
    });
    state.auth = null;
    state.devices = [];
    if ($("local-ep-display")) $("local-ep-display").value = "";
    syncAccountAndDevices(state, showToast, true);
    showToast("已退出登录并解绑当前浏览器信任凭据");
  };

  const connectSelected = (extra = {}) => {
    const dev = state.devices.find((d) => d.endpoint_id === state.selectedEndpointId);
    if (!dev) return;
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
  $("btn-dev-copy-ep").onclick = () => {
    const dev = state.devices.find((d) => d.endpoint_id === state.selectedEndpointId);
    if (dev) navigator.clipboard?.writeText(dev.endpoint_id).then(() => showToast("已复制设备 EndpointId"));
  };
}

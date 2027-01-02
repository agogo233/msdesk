// @author kongweiguang
// 主控制台事件模块：快速连接、账号认证、主题与网络偏好操作。
// 设备同步、分型选择与只读主控端列表由 `ui_devices.js` 集中维护。

import {
  AUTH_SESSION_KEY,
  loadAuthSession,
  logoutAccount,
  normalizeServerBase,
  probeServerHealth,
  saveServerSettings,
} from "./api.js";
import { AccountAuthController } from "./auth_form.js";
import { ensureWasmLoaded } from "./transport.js";
import { copyTextSafely } from "./ui_icons.js";
import {
  localBrowserDisplayName,
  renderDevices,
  selectedMoreDevice,
  switchConsoleView,
} from "./ui_devices.js";
import {
  resetDeviceManagementState,
  wireDeviceManagementEvents,
} from "./ui_device_manage.js";
import {
  registerAccountSessionResetHandler,
  resetAccountSessionUi,
  restoreLoggedOutSession,
} from "./ui_device_session.js";
import {
  advanceAuthGeneration,
  isCurrentAuthGeneration,
  syncAccountAndDevices,
} from "./ui_device_sync.js";

export {
  clearAccountDeviceSnapshot,
  localBrowserDisplayName,
  renderDevices,
  switchConsoleView,
} from "./ui_devices.js";
export {
  advanceAuthGeneration,
  isCurrentAuthGeneration,
  stopAccountSyncTimer,
  syncAccountAndDevices,
} from "./ui_device_sync.js";
export {
  configureHostWol,
  deleteHostDevice,
  renameHostDevice,
  renameLocalBrowserDevice,
  toggleFavoriteHostDevice,
} from "./ui_device_mutations.js";
export {
  renderAccountSession,
  resetAccountSessionUi,
  restoreLoggedOutSession,
} from "./ui_device_session.js";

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
  box.replaceChildren();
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

/** 按真实的设备解绑与账号吊销结果生成中文反馈，绝不把 skipped/failed 包装成解绑成功。 */
export function formatLogoutResultMessage(result) {
  const unbindStatus = result?.unbindStatus || "skipped";
  const logoutStatus = result?.logoutStatus || "skipped";
  if (result?.localCleared === false) {
    const unbindText =
      unbindStatus === "unbound"
        ? "服务器设备解绑已完成"
        : unbindStatus === "failed"
          ? "服务器设备解绑未完成"
          : "未执行服务器设备解绑";
    const logoutText =
      logoutStatus === "revoked"
        ? "账号吊销已完成"
        : logoutStatus === "failed"
          ? "账号吊销未确认"
          : "未执行账号吊销";
    return `本地登录状态可能未完全清除，请检查浏览器存储权限；${unbindText}，${logoutText}`;
  }
  if (unbindStatus === "unbound") {
    return logoutStatus === "revoked"
      ? "已退出登录并解绑当前浏览器"
      : "已退出登录并解绑当前浏览器，但服务器账号吊销未确认";
  }
  if (unbindStatus === "failed") {
    return logoutStatus === "revoked"
      ? "本机已退出，但服务器设备解绑未完成（可稍后在其他端手动移除）"
      : "本机已退出，但服务器设备解绑未完成，账号吊销未确认";
  }
  if (logoutStatus === "revoked") {
    return "已退出登录（当前浏览器身份尚未就绪，未执行设备解绑）";
  }
  if (logoutStatus === "skipped") return "已退出登录（未执行服务器设备解绑与账号吊销）";
  return "本机已退出（未执行设备解绑），服务器账号吊销未确认";
}

/** 登出时只读取旧浏览器身份，不回写已清空的 state，避免异步解析重新污染登录界面。 */
async function resolveCurrentBrowserEndpoint() {
  const wasm = await ensureWasmLoaded();
  const identity = wasm.get_or_create_browser_identity();
  return String(identity?.endpoint_id || "").trim();
}

/**
 * 显式登出的统一入口：先清空 auth、递增代次中止请求并同步恢复登录 UI，再等待身份解析或网络。
 * 将代次校验传入登出编排；新登录接管时跳过旧 DELETE，完成时也不展示误导新账号的 Toast。
 */
export async function logoutCurrentAccount(
  state,
  showToast,
  { resolveEndpointId = resolveCurrentBrowserEndpoint } = {}
) {
  const expiredAuth = state.auth;
  const endpointId = String(state.localEndpointId || "").trim();
  state.auth = null;
  const generation = advanceAuthGeneration(state);
  restoreLoggedOutSession(state);

  const result = await logoutAccount(
    expiredAuth?.serverUrl || state.settings?.serverUrl || "",
    expiredAuth?.token || "",
    endpointId,
    {
      rotateIdentity: true,
      resolveEndpointId,
      isStillCurrent: () => isCurrentAuthGeneration(state, generation) && !state.auth?.token,
    }
  );
  if (!isCurrentAuthGeneration(state, generation) || state.auth?.token) return result;
  if (typeof showToast === "function") showToast(formatLogoutResultMessage(result));
  return result;
}

/**
 * 将页面收敛到指定外部会话；相同 Token/服务器重复通知直接返回，保证延迟或重复 storage 事件幂等。
 * 新账号立即重新同步，存储清空则复用统一登出恢复路径，且此函数不反向改写 localStorage。
 */
export async function convergeAuthSession(state, stored, showToast) {
  const previousAuth = state.auth;
  const nextAuth = stored?.token ? stored : null;
  const sameSession =
    Boolean(previousAuth?.token) === Boolean(nextAuth?.token) &&
    (!nextAuth ||
      (previousAuth?.token === nextAuth.token &&
        normalizeServerBase(previousAuth?.serverUrl) === normalizeServerBase(nextAuth.serverUrl)));
  if (sameSession) return false;

  state.auth = nextAuth;
  const generation = advanceAuthGeneration(state);
  if (nextAuth) {
    resetAccountSessionUi(state, { clearLocalIdentity: true, resetAuthForm: true });
  } else {
    restoreLoggedOutSession(state);
  }

  if (!nextAuth) {
    if (typeof showToast === "function") {
      showToast("登录状态已在其他标签页清除，请重新登录");
    }
    return true;
  }

  if (typeof showToast === "function") showToast("其他标签页已切换账号，正在同步设备…");
  await syncAccountAndDevices(state, showToast, true, { expectedGeneration: generation });
  if (isCurrentAuthGeneration(state, generation) && state.auth?.token === nextAuth.token) {
    switchConsoleView(state, state.devices.length ? "devices" : "assist");
    renderDevices(state);
  }
  return true;
}

/** storage 事件只负责读取最新存储，具体收敛与认证响应检测到的外部会话共用同一入口。 */
export async function handleAuthStorageChange(state, event, showToast) {
  if (event?.key !== AUTH_SESSION_KEY && event?.key !== null) return false;
  return convergeAuthSession(state, loadAuthSession(), showToast);
}

/** 注册跨标签页认证存储监听，返回解绑函数；事件处理 Promise 统一捕获，避免后台 unhandled rejection。 */
export function wireAuthStorageEvents(state, showToast) {
  if (typeof window === "undefined" || typeof window.addEventListener !== "function") {
    return () => {};
  }
  const listener = (event) => {
    if (event.key !== AUTH_SESSION_KEY && event.key !== null) return Promise.resolve(false);
    return handleAuthStorageChange(state, event, showToast).catch((err) => {
      if (typeof showToast === "function") {
        showToast(`跨标签页会话同步失败：${err?.message || err}`);
      }
      return false;
    });
  };
  window.addEventListener("storage", listener);
  return () => window.removeEventListener?.("storage", listener);
}

/** 快速连接与设备页共享本浏览器的画质选择，不记录设备、账号或本次强制中继选项。 */
export function wireTextModePreference(state) {
  const boxes = [$("assist-text-clarity"), $("dev-text-clarity")].filter(Boolean);
  for (const box of boxes) {
    box.checked = state.settings.textMode === true;
    box.onchange = () => {
      state.settings = { ...state.settings, textMode: box.checked };
      saveServerSettings({ textMode: box.checked });
      for (const other of boxes) other.checked = box.checked;
    };
  }
}

/** 连接、仅观看、文件和强制中继共用当前设备及画质选择，点击时再读取，避免切换设备后沿用旧值。 */
export function wireDeviceSessionButtons(state, selectedHost, startSession) {
  const connectSelected = (extra = {}) => {
    const dev = selectedHost();
    if (!dev || !dev.online || !state.auth?.token) return;
    startSession({
      rawTarget: dev.endpoint_id,
      authMethod: "trusted",
      relayUrlOverride: dev.relay_url || "",
      hostNameHint: dev.name,
      textMode: $("dev-text-clarity")?.checked === true,
      ...extra,
    });
  };
  $("btn-dev-connect").onclick = () => connectSelected();
  $("btn-dev-viewonly").onclick = () => connectSelected({ viewOnly: true });
  $("btn-dev-files").onclick = () => connectSelected({ openFilesAfter: true });
  $("btn-dev-force-relay").onclick = () => connectSelected({ forceRelay: true });
}

/**
 * 绑定主控制台事件与协助口令智能拆分；自动拆填的分享 PIN 保留显式来源，手工编辑后立即失效。
 */
export function wireConsoleEvents({ state, applyTheme, showToast, startSession }) {
  const toggleTopView = (target) => {
    const next = state.activeConsoleView === target ? state.lastMainView || "assist" : target;
    switchConsoleView(state, next);
    renderDevices(state);
    if (next === "settings") {
      const localNameInput = $("set-local-browser-name");
      if (localNameInput && document.activeElement !== localNameInput) {
        localNameInput.value = localBrowserDisplayName();
      }
    }
  };

  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible" && state.auth?.token) {
      void syncAccountAndDevices(state, showToast, true, { heartbeat: true });
    }
  });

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
  $("btn-more-toggle").onclick = () => {
    state.moreCollapsed = !state.moreCollapsed;
    $("btn-more-toggle").setAttribute("aria-expanded", String(!state.moreCollapsed));
    $("more-chevron")?.classList.toggle("collapsed", state.moreCollapsed);
    $("sidebar-more-list").hidden = state.moreCollapsed;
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
  wireTextModePreference(state);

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
        const relayOn = res.embedded_relay_enabled;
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
        // 建连以本页当前勾选为准，另一标签页可以有不同选择。
        textMode: $("assist-text-clarity")?.checked === true,
        forceRelay: $("assist-force-relay")?.checked === true,
      })
    );
  };
  $("btn-copy-local-ep").onclick = async () => {
    try {
      const wasm = await ensureWasmLoaded();
      const id = wasm.get_or_create_browser_identity();
      state.localEndpointId = id.endpoint_id;
      $("local-ep-display").value = id.endpoint_id;
      renderDevices(state);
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
    onExternalSessionChange: (currentSession) =>
      convergeAuthSession(state, currentSession, showToast),
    onAuthenticated: async () => {
      state.auth = loadAuthSession();
      const generation = advanceAuthGeneration(state);
      // 密码已由 AuthController 在成功处清空；此处统一清理旧账号设备与管理弹层后再同步。
      resetAccountSessionUi(state, { clearLocalIdentity: false, resetAuthForm: false });
      await syncAccountAndDevices(state, showToast, false, { expectedGeneration: generation });
      if (!isCurrentAuthGeneration(state, generation) || !state.auth?.token) return;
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

  $("btn-acc-logout").onclick = () => {
    void logoutCurrentAccount(state, showToast, {
      resolveEndpointId: resolveCurrentBrowserEndpoint,
    }).catch((err) => {
      showToast(
        `退出登录处理异常：${err?.message || err}；本地登录状态可能未完全清除，请检查浏览器存储权限`
      );
    });
  };

  const selectedHost = () => {
    if (state.selectedItem?.kind !== "host") return null;
    return state.devices.find((device) => String(device.endpoint_id ?? "") === state.selectedItem.endpointId) || null;
  };
  wireDeviceSessionButtons(state, selectedHost, startSession);
  $("btn-dev-copy-ep").onclick = async () => {
    const dev = selectedHost();
    if (!dev) return;
    const ok = await copyTextSafely(dev.endpoint_id);
    showToast(ok ? "已复制设备 EndpointId" : "剪贴板写入受限，请检查浏览器权限");
  };
  $("btn-dev-info-copy-ep").onclick = async () => {
    if (state.selectedItem?.kind !== "info") return;
    const device = selectedMoreDevice(state);
    if (!device?.endpoint_id) return;
    const ok = await copyTextSafely(device.endpoint_id);
    showToast(ok ? "已复制主控端 EndpointId" : "剪贴板写入受限，请检查浏览器权限");
  };

  wireDeviceManagementEvents({ state, showToast, selectedHost });
  registerAccountSessionResetHandler(state, (_state, { resetAuthForm }) => {
    if (resetAuthForm) authController.resetForSession();
  });
  registerAccountSessionResetHandler(state, () => resetDeviceManagementState());
  // 初始化复用同一渲染/重置契约，但不强行切换用户当前所在的主视图。
  resetAccountSessionUi(state);

  wireAuthStorageEvents(state, showToast);
}

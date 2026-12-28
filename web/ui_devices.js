// @author kongweiguang
// 账号设备投影、分型选择与只读主控端列表/详情渲染。

import { LOCAL_BROWSER_KEY, formatLocalTimestamp, projectAccountDevices } from "./device_projection.js";
import { detectBrowserClientName, detectBrowserOs } from "./transport.js";
import { createOsBadgeElement, formatOsName } from "./ui_icons.js";

const LOCAL_BROWSER_NAME_STORAGE_KEY = "nndesk_web_local_browser_name_v1";
const LOCAL_BROWSER_PLACEHOLDER_NAMES = new Set([
  "",
  "当前浏览器",
  "本机",
  "本机浏览器",
  "未知设备",
  "未命名设备",
  "windows 设备",
  "macos 设备",
  "linux 设备",
  "nndesk",
  "nndesk web",
  "nndesk-host",
  "browser",
]);

const $ = (id) => (typeof document !== "undefined" ? document.getElementById(id) : null);

/** 读取已持久化的本机浏览器名称；无本地存储或未设置时返回空串。 */
export function readPersistedLocalBrowserName() {
  try {
    if (typeof localStorage === "undefined") return "";
    return String(localStorage.getItem(LOCAL_BROWSER_NAME_STORAGE_KEY) || "").trim();
  } catch {
    return "";
  }
}

/** 持久化本机浏览器名称到本地存储，不触发任何网络写回。 */
export function persistLocalBrowserName(name) {
  const clean = String(name ?? "").trim();
  if (!clean) return "";
  try {
    if (typeof localStorage !== "undefined") {
      localStorage.setItem(LOCAL_BROWSER_NAME_STORAGE_KEY, clean);
    }
  } catch {}
  return clean;
}

/** 判断服务端返回的本机名称是否可作为权威名称覆盖本地缓存。 */
export function isAuthoritativeLocalBrowserName(raw) {
  const clean = String(raw ?? "").trim();
  if (!clean) return false;
  if (LOCAL_BROWSER_PLACEHOLDER_NAMES.has(clean.toLowerCase())) return false;
  if (/^[0-9a-f]{32,}$/i.test(clean)) return false;
  return true;
}

/** 本机浏览器展示名：优先复用本地持久化名称，默认回退浏览器探测名。 */
export function localBrowserDisplayName() {
  return readPersistedLocalBrowserName() || detectBrowserClientName();
}

/**
 * 统一设置带类型的设备选择，信息节点不会落入主机操作分支。
 */
export function setSelectedItem(state, item) {
  state.selectedItem = item;
}

/** 计算设备在「更多」列表中的稳定选择键：本机始终使用逻辑键，远端使用 EndpointId。 */
export function deviceSelectionKey(device) {
  if (!device || typeof device !== "object") return "";
  if (device.is_local || device.local_key === LOCAL_BROWSER_KEY) return LOCAL_BROWSER_KEY;
  return String(device.endpoint_id ?? "").trim().toLowerCase();
}

/** 读取当前「更多」选项的稳定键，兼容旧版仅保存 endpointId 的选择对象。 */
export function infoSelectionKey(item) {
  if (!item || item.kind !== "info") return "";
  const key = String(item.key ?? "").trim();
  if (key) return key.toLowerCase();
  return String(item.endpointId ?? "").trim().toLowerCase();
}

/** 判断选择对象是否指向指定「更多」设备，兼容本机 EndpointId 初始化前后与旧选择形态。 */
export function infoMatchesDevice(item, device) {
  if (!item || item.kind !== "info" || !device) return false;
  const deviceKey = deviceSelectionKey(device).toLowerCase();
  const itemKey = String(item.key ?? "").trim().toLowerCase();
  const itemEndpoint = String(item.endpointId ?? "").trim().toLowerCase();
  const deviceEndpoint = String(device.endpoint_id ?? "").trim().toLowerCase();
  if (deviceKey === LOCAL_BROWSER_KEY.toLowerCase()) {
    if (itemKey === LOCAL_BROWSER_KEY.toLowerCase()) return true;
    if (itemKey && itemKey === deviceEndpoint) return true;
    return !itemKey && itemEndpoint === deviceEndpoint;
  }
  if (itemKey && itemKey === deviceKey) return true;
  return Boolean(itemEndpoint) && itemEndpoint === deviceKey;
}

/** 仅在设备视图且当前选择命中该「更多」条目时才高亮，避免切到其他视图残留选中态。 */
export function isMoreDeviceSelected(state, device) {
  if (state?.activeConsoleView !== "devices") return false;
  if (state?.selectedItem?.kind !== "info") return false;
  return infoMatchesDevice(state.selectedItem, device);
}

/** 在「更多」列表中按当前选择查找唯一信息行。 */
export function selectedMoreDevice(state) {
  if (state?.selectedItem?.kind !== "info") return null;
  const list = Array.isArray(state.moreDevices) ? state.moreDevices : [];
  return list.find((device) => infoMatchesDevice(state.selectedItem, device)) || null;
}

/**
 * 构造本机浏览器只读行；保持退出登录和零主机状态下「更多」仍可访问。
 */
export function localBrowserDevice(state) {
  const ua = (typeof navigator !== "undefined" && navigator.userAgent) || "";
  const localOs = /iPhone|iPad/i.test(ua)
    ? "ios"
    : /Android/i.test(ua)
      ? "android"
      : detectBrowserOs();
  return projectAccountDevices([], {
    localEndpointId: state?.localEndpointId || "",
    localName: localBrowserDisplayName(),
    localOs,
  }).moreDevices[0];
}

/**
 * 合并本机浏览器行：保留服务端富化的名称/最近在线/中继/在线态，仅用最新本地身份刷新 EndpointId。
 */
function mergeLocalBrowserEntry(baseLocal, existingLocal) {
  const merged = { ...baseLocal, is_local: true, local_key: LOCAL_BROWSER_KEY };
  if (!existingLocal || typeof existingLocal !== "object") return merged;
  merged.endpoint_id = baseLocal.endpoint_id || existingLocal.endpoint_id || "";
  if (existingLocal.name) merged.name = existingLocal.name;
  if (existingLocal.online !== undefined) merged.online = Boolean(existingLocal.online);
  if (existingLocal.last_seen_at !== undefined) merged.last_seen_at = existingLocal.last_seen_at;
  if (existingLocal.relay_url !== undefined) merged.relay_url = existingLocal.relay_url;
  if (existingLocal.favorite !== undefined) merged.favorite = existingLocal.favorite;
  if (existingLocal.kind_label) merged.kind_label = existingLocal.kind_label;
  if (existingLocal.local_key) merged.local_key = existingLocal.local_key;
  return merged;
}

/**
 * 退出或切换账号时立即撤下旧账号快照，并清除可能指向远控主机的选择。
 */
export function clearAccountDeviceSnapshot(state) {
  state.devices = [];
  state.moreDevices = [localBrowserDevice(state)];
  setSelectedItem(state, null);
  renderDevices(state);
}

/**
 * 切换主控制台视图（`assist` / `devices` / `account` / `settings`），并按主机类型标记侧栏选择。
 * 「更多」条目仅在当前确实位于设备视图且选择命中时才保留高亮。
 */
export function switchConsoleView(state, view) {
  if (view === "assist" || view === "devices") state.lastMainView = view;
  state.activeConsoleView = view;
  if (typeof document === "undefined") return;
  for (const name of ["assist", "devices", "account", "settings"]) {
    const section = $(`view-${name}`);
    if (section) section.hidden = name !== view;
  }
  document.querySelectorAll?.('.sidebar .nav-item[data-nav]').forEach((button) => {
    const isAssist = button.dataset.nav === "assist";
    const isSelectedHost =
      button.dataset.ep &&
      state.selectedItem?.kind === "host" &&
      button.dataset.ep === state.selectedItem.endpointId;
    button.classList.toggle("active", (view === "assist" && isAssist) || (view === "devices" && Boolean(isSelectedHost)));
  });
  const moreListEl = $("sidebar-more-list");
  const moreButtons =
    moreListEl?.querySelectorAll?.(".more-device-item") ||
    (typeof document.querySelectorAll === "function"
      ? document.querySelectorAll("#sidebar-more-list .more-device-item")
      : []);
  moreButtons.forEach((button) => {
    const key = String(button.dataset.selectionKey || "").toLowerCase();
    const selectedItem = state.selectedItem;
    let isSelected = false;
    if (view === "devices" && selectedItem?.kind === "info") {
      const selectedKey = infoSelectionKey(selectedItem);
      isSelected = Boolean(key) && selectedKey === key;
      if (!isSelected && key === LOCAL_BROWSER_KEY.toLowerCase()) {
        isSelected =
          selectedKey === LOCAL_BROWSER_KEY.toLowerCase() ||
          (Boolean(selectedItem.endpointId) &&
            selectedItem.endpointId === String(state.localEndpointId || ""));
      }
    }
    button.classList.toggle("selected", isSelected);
    if (isSelected) button.setAttribute("aria-current", "true");
    else button.removeAttribute?.("aria-current");
  });
  $("btn-nav-account")?.classList.toggle("active", view === "account");
  $("btn-nav-settings")?.classList.toggle("active", view === "settings");
}

/**
 * 以稳定文字展示主控端平台，覆盖 Android/iOS 与桌面系统的服务端枚举。
 */
function controllerPlatformName(os) {
  const value = String(os ?? "").trim().toLowerCase();
  if (value === "android") return "Android";
  if (value === "ios") return "iOS";
  if (value === "windows") return "Windows";
  if (value === "macos" || value === "darwin") return "macOS";
  if (value === "linux") return "Linux";
  return value || "未知";
}

/**
 * 渲染只读主控端详情；信息节点不复用包含远控操作的设备工作台。
 */
function renderInfoPane(device) {
  const osSlot = $("dev-info-os-slot");
  if (osSlot) {
    osSlot.innerHTML = "";
    const platformBadge = document.createElement("span");
    platformBadge.className = "device-info-platform-badge";
    platformBadge.textContent = controllerPlatformName(device.os);
    osSlot.appendChild(platformBadge);
  }
  if ($("dev-info-title")) $("dev-info-title").textContent = device.name || device.endpoint_id || "主控端";
  if ($("dev-info-role-badge")) $("dev-info-role-badge").textContent = device.is_local ? "本机" : "主控端";
  const statusBadge = $("dev-info-status-badge");
  if (statusBadge) {
    statusBadge.className = `status-badge${device.online ? " online" : ""}`;
    statusBadge.innerHTML = `<span class="dot${device.online ? " online" : ""}"></span>${device.online ? "在线" : "离线"}`;
  }
  if ($("dev-info-platform")) $("dev-info-platform").textContent = controllerPlatformName(device.os);
  if ($("dev-info-kind")) $("dev-info-kind").textContent = device.kind_label || "主控端";
  if ($("dev-info-online")) $("dev-info-online").textContent = device.online ? "在线" : "离线";
  if ($("dev-info-endpoint")) $("dev-info-endpoint").textContent = device.endpoint_id || "暂不可用";

  const lastSeenRow = $("dev-info-last-seen-row");
  if (lastSeenRow) lastSeenRow.hidden = !device.last_seen_at;
  if ($("dev-info-last-seen")) {
    $("dev-info-last-seen").textContent = device.last_seen_at ? formatLocalTimestamp(device.last_seen_at) : "";
  }
  const relayInfo = device.relay_url || device.relay_info || "";
  const relayRow = $("dev-info-relay-row");
  if (relayRow) relayRow.hidden = !relayInfo;
  if ($("dev-info-relay")) {
    $("dev-info-relay").textContent = typeof relayInfo === "string" ? relayInfo : JSON.stringify(relayInfo);
  }
  if ($("btn-dev-info-copy-ep")) $("btn-dev-info-copy-ep").disabled = !device.endpoint_id;
}

/**
 * 渲染主机列表、始终可展开的「更多」只读节点列表，以及按选择类型隔离的详情面板。
 * 侧栏提示保留主控类型，避免相同平台的浏览器与其他设备混淆。
 */
export function renderDevices(state) {
  const devices = Array.isArray(state.devices) ? state.devices : [];
  const previousMore = Array.isArray(state.moreDevices) ? state.moreDevices : [];
  const existingLocal = previousMore.find(
    (item) => item && (item.is_local || item.local_key === LOCAL_BROWSER_KEY)
  );
  const remoteMore = previousMore.filter(
    (item) => item && !(item.is_local || item.local_key === LOCAL_BROWSER_KEY)
  );
  const mergedLocal = mergeLocalBrowserEntry(localBrowserDevice(state), existingLocal);
  state.moreDevices = [mergedLocal, ...remoteMore];

  let selectedInfo = null;
  let selectedHost = null;
  if (state.selectedItem?.kind === "info") {
    selectedInfo = state.moreDevices.find((device) => infoMatchesDevice(state.selectedItem, device)) || null;
    if (!selectedInfo) setSelectedItem(state, null);
  } else if (state.selectedItem?.kind === "host") {
    selectedHost = devices.find((device) => String(device.endpoint_id ?? "") === state.selectedItem.endpointId) || null;
    if (!selectedHost) setSelectedItem(state, null);
  }

  if (typeof document === "undefined" || typeof document.getElementById !== "function") return;

  const listEl = $("sidebar-device-list");
  const countEl = $("devices-count");
  const onlineCount = devices.filter((device) => device.online).length;
  if (countEl) countEl.textContent = `${onlineCount}/${devices.length}`;

  if (listEl) {
    listEl.innerHTML = "";
    listEl.hidden = Boolean(state.devicesCollapsed);
    if (!state.auth?.token) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "sidebar-hint-btn";
      button.textContent = "登录账号以同步设备…";
      button.onclick = () => switchConsoleView(state, "account");
      listEl.appendChild(button);
    } else if (!devices.length) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "sidebar-hint-btn";
      button.textContent = "暂无受控电脑（点击查看）";
      button.onclick = () => switchConsoleView(state, "devices");
      listEl.appendChild(button);
    } else {
      for (const device of devices) {
        const endpointId = String(device.endpoint_id ?? "");
        const isSelected =
          state.activeConsoleView === "devices" &&
          state.selectedItem?.kind === "host" &&
          state.selectedItem.endpointId === endpointId;
        const button = document.createElement("button");
        button.type = "button";
        button.className = `nav-item${isSelected ? " active" : ""}${device.online ? "" : " offline"}`;
        button.dataset.nav = "devices";
        button.dataset.ep = endpointId;
        const dot = document.createElement("span");
        dot.className = `dot${device.online ? " online" : ""}`;
        const osIcon = createOsBadgeElement(device.os, Boolean(device.online), "sm");
        const name = document.createElement("span");
        name.className = "nav-item-name";
        name.textContent = device.name || endpointId.slice(0, 12);
        button.append(dot, osIcon, name);
        if (device.favorite) {
          const star = document.createElement("span");
          star.className = "nav-item-star";
          star.textContent = "★";
          star.title = "已收藏";
          star.setAttribute("aria-label", "已收藏");
          button.appendChild(star);
        }
        button.onclick = () => {
          setSelectedItem(state, { kind: "host", endpointId });
          switchConsoleView(state, "devices");
          renderDevices(state);
        };
        listEl.appendChild(button);
      }
    }
  }

  const moreList = $("sidebar-more-list");
  const moreCount = $("more-devices-count");
  const moreToggle = $("btn-more-toggle");
  if (moreCount) moreCount.textContent = String(state.moreDevices.length);
  if (moreToggle) moreToggle.setAttribute("aria-expanded", String(!state.moreCollapsed));
  $("more-chevron")?.classList.toggle("collapsed", Boolean(state.moreCollapsed));
  if (moreList) {
    moreList.innerHTML = "";
    moreList.hidden = Boolean(state.moreCollapsed);
    for (const device of state.moreDevices) {
      const endpointId = String(device.endpoint_id ?? "");
      const isSelected = isMoreDeviceSelected(state, device);
      const selectionKey = deviceSelectionKey(device);
      const button = document.createElement("button");
      button.type = "button";
      button.className = `more-device-item${isSelected ? " selected" : ""}${device.online ? "" : " offline"}`;
      button.title = [device.name || endpointId, device.kind_label].filter(Boolean).join(" · ");
      button.dataset.selectionKey = selectionKey;
      if (isSelected) button.setAttribute("aria-current", "true");
      const dot = document.createElement("span");
      dot.className = `dot${device.online ? " online" : ""}`;
      const platform = document.createElement("span");
      platform.className = "more-device-platform";
      platform.textContent = controllerPlatformName(device.os);
      const name = document.createElement("span");
      name.className = "more-device-name";
      name.textContent = device.name || endpointId.slice(0, 12) || "当前浏览器";
      button.append(dot, platform, name);
      if (device.is_local) {
        const localPill = document.createElement("span");
        localPill.className = "more-local-pill";
        localPill.textContent = "本机";
        button.appendChild(localPill);
      }
      button.onclick = () => {
        setSelectedItem(state, { kind: "info", key: selectionKey, endpointId });
        switchConsoleView(state, "devices");
        renderDevices(state);
      };
      moreList.appendChild(button);
    }
  }

  const emptyCard = $("dev-empty-card");
  const workbench = $("dev-workbench");
  const infoPane = $("dev-info-pane");

  if (selectedInfo) {
    if (emptyCard) emptyCard.hidden = true;
    if (workbench) workbench.hidden = true;
    if (infoPane) infoPane.hidden = false;
    renderInfoPane(selectedInfo);
    return;
  }
  if (infoPane) infoPane.hidden = true;

  if (!selectedHost) {
    if (emptyCard) emptyCard.hidden = false;
    if (workbench) workbench.hidden = true;
    const isLoggedIn = Boolean(state.auth?.token);
    if ($("dev-empty-title")) {
      $("dev-empty-title").textContent = devices.length
        ? "请选择一台受控电脑"
        : isLoggedIn
          ? "当前账号下暂无已注册的受控电脑"
          : "登录账号以同步你的受控电脑";
    }
    if ($("dev-empty-desc")) {
      $("dev-empty-desc").textContent = devices.length
        ? "从左侧「我的设备」选择主机后，可查看状态并使用远程控制工具。"
        : isLoggedIn
          ? "在需要被控的电脑上安装 nnDesk 桌面端并登录同一账号后，将自动出现在左侧「我的设备」列表。"
          : "登录后将自动把当前浏览器注册为同账号主控节点，一键免密直连在线设备。";
    }
    if ($("btn-dev-empty-action")) {
      $("btn-dev-empty-action").textContent = isLoggedIn ? "立即同步设备" : "前往登录";
    }
    return;
  }

  if (emptyCard) emptyCard.hidden = true;
  if (workbench) workbench.hidden = false;
  const osSlot = $("dev-os-slot");
  if (osSlot) {
    osSlot.innerHTML = "";
    osSlot.appendChild(createOsBadgeElement(selectedHost.os, Boolean(selectedHost.online), "lg"));
  }
  if ($("dev-title")) $("dev-title").textContent = selectedHost.name || selectedHost.endpoint_id.slice(0, 12);
  if ($("dev-status-badge")) {
    $("dev-status-badge").className = `status-badge${selectedHost.online ? " online" : ""}`;
    $("dev-status-badge").innerHTML = `<span class="dot${selectedHost.online ? " online" : ""}"></span>${selectedHost.online ? "在线" : "离线"}`;
  }
  const shortEndpointId = `${selectedHost.endpoint_id.slice(0, 14)}…`;
  if ($("dev-summary")) {
    $("dev-summary").textContent = `${formatOsName(selectedHost.os)} · 同账号 Ed25519 免密信任 · ${shortEndpointId}`;
  }
  const canConnect = Boolean(selectedHost.online && state.auth?.token);
  if ($("btn-dev-connect")) $("btn-dev-connect").disabled = !canConnect;
  if ($("btn-dev-viewonly")) $("btn-dev-viewonly").disabled = !canConnect;
  if ($("btn-dev-files")) $("btn-dev-files").disabled = !canConnect;
  if ($("btn-dev-force-relay")) $("btn-dev-force-relay").disabled = !canConnect;

  const favoriteBtn = $("btn-dev-favorite");
  if (favoriteBtn) {
    const isFavorite = Boolean(selectedHost.favorite);
    const hostName = selectedHost.name || selectedHost.endpoint_id || "该主机";
    favoriteBtn.classList.toggle("active", isFavorite);
    favoriteBtn.setAttribute("aria-pressed", String(isFavorite));
    favoriteBtn.setAttribute("aria-label", isFavorite ? `取消收藏 ${hostName}` : `收藏 ${hostName}`);
    favoriteBtn.title = isFavorite ? "取消收藏" : "收藏主机";
    const label = $("btn-dev-favorite-label");
    if (label) label.textContent = isFavorite ? "已收藏" : "收藏";
  }
  const canManage = Boolean(state.auth?.token);
  for (const id of ["btn-dev-rename", "btn-dev-wol", "btn-dev-delete"]) {
    const button = $(id);
    if (button) button.disabled = !canManage;
  }
}

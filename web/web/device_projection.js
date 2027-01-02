// @author kongweiguang
// 账号设备快照的纯投影：区分可远控主机与只读 controller 展示行。

/** 本机浏览器在「更多」列表中的稳定逻辑键，用于 WASM EndpointId 初始化前后保持选择。 */
export const LOCAL_BROWSER_KEY = "__local_browser__";

/** 服务端返回的本机浏览器占位名集合（单点真值，供投影与设置页共用）。 */
export const LOCAL_BROWSER_PLACEHOLDER_NAMES = new Set([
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

/** 判断服务端返回的本机名称是否可作为权威名称覆盖本地缓存或占位名。 */
export function isAuthoritativeLocalBrowserName(raw) {
  const clean = String(raw ?? "").trim();
  if (!clean) return false;
  if (LOCAL_BROWSER_PLACEHOLDER_NAMES.has(clean.toLowerCase())) return false;
  if (/^[0-9a-f]{32,}$/i.test(clean)) return false;
  return true;
}

/** 将服务端 ISO/RFC3339 时间格式化为本地 `YYYY-MM-DD HH:mm`，无法解析时保留原文。 */
export function formatLocalTimestamp(raw) {
  if (raw === null || raw === undefined) return "";
  const text = String(raw).trim();
  if (!text) return "";
  const date = new Date(text);
  if (Number.isNaN(date.getTime())) return String(raw);
  const pad = (value) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/** 将客户端类型与操作系统平台解耦，优先按 client_kind 区分浏览器与原生移动端。 */
function describeControllerKind(clientKind, os) {
  const kind = String(clientKind ?? "").trim().toLowerCase();
  const platform = String(os ?? "").trim().toLowerCase();
  const mobileOs = platform === "android" || platform === "ios";
  if (kind === "web" || platform === "web") return mobileOs ? "手机浏览器" : "浏览器主控端";
  if (kind === "mobile" || mobileOs) return "手机主控端";
  if (kind === "desktop") return "桌面主控端";
  return "主控端";
}

/**
 * 仅允许移动端与浏览器主控端进入「更多」列表；桌面委派伴生主控与旧版未标记桌面/未知记录
 * 仅用于同账号免密信任，不在侧栏重复暴露。
 */
function isDisplayableRemoteController(clientKind, os) {
  const kind = String(clientKind ?? "").trim().toLowerCase();
  const platform = String(os ?? "").trim().toLowerCase();
  if (kind === "web" || platform === "web") return true;
  if (kind === "mobile" || platform === "android" || platform === "ios") return true;
  return false;
}

/**
 * 将账号快照拆为可远控主机与只读主控端；「更多」仅保留本机以及移动端/网页端纯主控节点。
 * 服务端列表若包含本机浏览器记录，保留其权威名称、最近在线时间、中继地址与在线状态。
 */
export function projectAccountDevices(rawDevices, { localEndpointId = "", localName = "", localOs = "" } = {}) {
  if (!Array.isArray(rawDevices)) throw new Error("服务器返回的设备列表格式无效");

  const endpointKey = (value) => String(value ?? "").trim().toLowerCase();
  const isMobileOs = (os) => os === "android" || os === "ios";
  const hosts = [];
  const controllers = [];
  for (const device of rawDevices) {
    if (!device || typeof device !== "object") continue;
    const os = String(device.os ?? "").trim().toLowerCase();
    const role = String(device.role ?? "").trim().toLowerCase();
    if (role === "controller" || isMobileOs(os)) controllers.push(device);
    else hosts.push(device);
  }

  const hostEndpointSet = new Set(hosts.map((device) => endpointKey(device.endpoint_id)).filter(Boolean));
  const localKey = endpointKey(localEndpointId);
  // 本机不一定出现在云端主机列表中，仍需折叠与它配对的主控端。
  if (localKey) hostEndpointSet.add(localKey);
  const localOsKey = String(localOs ?? "").trim().toLowerCase();
  const localDevice = {
    endpoint_id: localEndpointId,
    name: localName || "当前浏览器",
    os: localOs,
    client_kind: "web",
    role: "controller",
    is_local: true,
    local_key: LOCAL_BROWSER_KEY,
    online: true,
    last_seen_at: null,
    kind_label: `本机 · ${isMobileOs(localOsKey) ? "手机浏览器" : "浏览器主控端"}`,
  };
  const seen = new Set(localKey ? [localKey] : []);
  const remoteControllers = [];

  for (const controller of controllers) {
    const endpointId = String(controller.endpoint_id ?? "").trim();
    const key = endpointKey(endpointId);
    const matchesLocal = Boolean(localKey) && key === localKey;
    if (matchesLocal) {
      const serverName = String(controller.name ?? "").trim();
      if (isAuthoritativeLocalBrowserName(serverName)) localDevice.name = serverName;
      if (controller.last_seen_at !== undefined) localDevice.last_seen_at = controller.last_seen_at;
      if (controller.relay_url !== undefined) localDevice.relay_url = controller.relay_url;
      if (controller.online !== undefined) localDevice.online = Boolean(controller.online);
      continue;
    }
    const os = String(controller.os ?? "").trim().toLowerCase();
    const clientKind = String(controller.client_kind ?? "").trim().toLowerCase();
    const hostEndpointId = endpointKey(controller.host_endpoint_id);
    if (
      !isDisplayableRemoteController(clientKind, os) ||
      (hostEndpointId && hostEndpointSet.has(hostEndpointId)) ||
      (key && seen.has(key))
    ) {
      continue;
    }
    if (key) seen.add(key);

    const kindLabel = describeControllerKind(clientKind, os);
    remoteControllers.push({ ...controller, kind_label: kindLabel });
  }

  // 排序保持稳定、可预测；网页类别优先于手机平台，分类顺序与桌面端一致。
  const controllerRank = (device) => {
    const clientKind = String(device.client_kind ?? "").trim().toLowerCase();
    const os = String(device.os ?? "").trim().toLowerCase();
    if (clientKind === "web" || os === "web") return 1;
    if (clientKind === "mobile" || isMobileOs(os)) return 0;
    return 2;
  };
  remoteControllers.sort((a, b) => {
    const onlineOrder = Number(Boolean(b.online)) - Number(Boolean(a.online));
    if (onlineOrder) return onlineOrder;
    const kindOrder = controllerRank(a) - controllerRank(b);
    if (kindOrder) return kindOrder;
    const nameOrder = String(a.name ?? "").toLowerCase().localeCompare(String(b.name ?? "").toLowerCase());
    return nameOrder || endpointKey(a.endpoint_id).localeCompare(endpointKey(b.endpoint_id));
  });

  return { devices: hosts, moreDevices: [localDevice, ...remoteControllers] };
}

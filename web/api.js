// @author kongweiguang
// nnDesk Server `/api/v1/*` 账号与设备目录客户端：支持同源自动发现、账号登录注册、
// 浏览器主控节点注册（以 `role = "controller"` 写入同账号免 PIN 信任白名单）与在线心跳。

const SERVER_CFG_KEY = "nndesk_web_server_cfg_v1";
const AUTH_SESSION_KEY = "nndesk_web_auth_session_v1";

/**
 * 读取已保存的自建服务器与自定义 ICE/中继配置；未显式填写时自动采用当前同源地址。
 */
export function loadServerSettings() {
  const sameOrigin = typeof window !== "undefined" ? window.location.origin : "";
  const defaults = {
    serverUrl: sameOrigin,
    relayUrl: "",
    customIceUrl: "",
    customIceUser: "",
    customIceCredential: "",
    theme: "system",
    swapCtrlCmd: true,
  };
  try {
    const raw = localStorage.getItem(SERVER_CFG_KEY);
    if (!raw) return defaults;
    return { ...defaults, ...JSON.parse(raw) };
  } catch {
    return defaults;
  }
}

/**
 * 持久化服务器/网络/主题偏好到 `localStorage`。
 */
export function saveServerSettings(patch) {
  const next = { ...loadServerSettings(), ...patch };
  try {
    localStorage.setItem(SERVER_CFG_KEY, JSON.stringify(next));
  } catch {}
  return next;
}

/**
 * 读取已登录的账号 Bearer Token 会话。
 */
export function loadAuthSession() {
  try {
    const raw = localStorage.getItem(AUTH_SESSION_KEY);
    return raw ? JSON.parse(raw) : null;
  } catch {
    return null;
  }
}

/**
 * 保存或清除账号 Bearer Token 会话。
 */
export function saveAuthSession(session) {
  try {
    if (session) localStorage.setItem(AUTH_SESSION_KEY, JSON.stringify(session));
    else localStorage.removeItem(AUTH_SESSION_KEY);
  } catch {}
}

/**
 * 规范化后端基准 URL（去除末尾斜杠）；为空时回退当前页面 `location.origin`。
 */
export function normalizeServerBase(rawUrl) {
  const trimmed = String(rawUrl || "").trim().replace(/\/+$/, "");
  if (trimmed) return trimmed;
  return typeof window !== "undefined" ? window.location.origin : "";
}

/**
 * 推导当前站点同源或指定服务器对应的 `iroh-relay` 地址（`https://<origin>/relay`）。
 */
export function resolveDefaultRelayUrl(serverUrl, customRelayUrl) {
  const custom = String(customRelayUrl || "").trim();
  if (custom) return custom;
  const base = normalizeServerBase(serverUrl);
  return base ? `${base}/relay` : "";
}

/**
 * 统一 HTTP JSON 请求封装，解析服务端结构化中文错误信息。
 */
async function apiFetch(baseUrl, path, { method = "GET", token = "", body = null } = {}) {
  const base = normalizeServerBase(baseUrl);
  const headers = { Accept: "application/json" };
  if (body !== null) headers["Content-Type"] = "application/json";
  if (token) headers.Authorization = `Bearer ${token}`;

  const resp = await fetch(`${base}${path}`, {
    method,
    headers,
    body: body !== null ? JSON.stringify(body) : undefined,
  });
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok) {
    const msg = data?.message || data?.error || `请求失败（HTTP ${resp.status}）`;
    const err = new Error(msg);
    err.status = resp.status;
    throw err;
  }
  return data;
}

/**
 * 探测服务器健康状态（`/api/v1/health`），返回延迟毫秒与中继/版本信息。
 */
export async function probeServerHealth(baseUrl) {
  const t0 = performance.now();
  const data = await apiFetch(baseUrl, "/api/v1/health");
  return { ...data, rttMs: Math.max(1, Math.round(performance.now() - t0)) };
}

/**
 * 账号登录（`POST /api/v1/auth/login`）。
 */
export async function loginAccount(baseUrl, username, password) {
  const res = await apiFetch(baseUrl, "/api/v1/auth/login", {
    method: "POST",
    body: { username: username.trim(), password },
  });
  saveAuthSession({
    token: res.token,
    expiresAt: res.expires_at,
    user: res.user,
    serverUrl: normalizeServerBase(baseUrl),
  });
  return res;
}

/**
 * 账号注册（`POST /api/v1/auth/register`）。
 */
export async function registerAccount(baseUrl, username, password, inviteCode = "") {
  const body = { username: username.trim(), password };
  if (inviteCode.trim()) body.invite_code = inviteCode.trim();
  const res = await apiFetch(baseUrl, "/api/v1/auth/register", { method: "POST", body });
  saveAuthSession({
    token: res.token,
    expiresAt: res.expires_at,
    user: res.user,
    serverUrl: normalizeServerBase(baseUrl),
  });
  return res;
}

/**
 * 退出登录（`POST /api/v1/auth/logout`）并清除本地会话。
 */
export async function logoutAccount(baseUrl, token) {
  try {
    if (token) await apiFetch(baseUrl, "/api/v1/auth/logout", { method: "POST", token });
  } finally {
    saveAuthSession(null);
  }
}

/**
 * 拉取当前登录账号下的受控主机列表（`GET /api/v1/devices`）。
 */
export async function fetchAccountDevices(baseUrl, token) {
  return apiFetch(baseUrl, "/api/v1/devices", { token });
}

/**
 * 将当前浏览器持久化 Ed25519 节点注册为同账号 `controller`（使同账号受控主机自动信任免密直连）。
 *
 * 设计原因：`nndesk-server` 的 `DeviceOs` 接受 `windows`/`macos`/`linux`/`android`/`ios` 且
 * 允许任意 OS 显式声明 `role = "controller"`，注册后所有同账号桌面端在下次同步设备时都会把
 * 该浏览器的 `endpoint_id` 写入 `controller_endpoint_ids` 信任白名单。
 */
export async function registerBrowserController(baseUrl, token, endpointId, deviceName, relayUrl) {
  const ua = navigator.userAgent || "";
  let os = "linux";
  if (/iPhone|iPad/i.test(ua)) os = "ios";
  else if (/Android/i.test(ua)) os = "android";
  else if (/Mac OS X|Macintosh/i.test(ua)) os = "macos";
  else if (/Windows/i.test(ua)) os = "windows";

  return apiFetch(baseUrl, "/api/v1/devices/register", {
    method: "POST",
    token,
    body: {
      endpoint_id: endpointId,
      name: deviceName,
      os,
      role: "controller",
      relay_url: relayUrl || null,
      direct_addrs: [],
    },
  });
}

/**
 * 续期浏览器主控节点在线心跳（`POST /api/v1/devices/heartbeat`）。
 */
export async function heartbeatBrowserController(baseUrl, token, endpointId, relayUrl) {
  return apiFetch(baseUrl, "/api/v1/devices/heartbeat", {
    method: "POST",
    token,
    body: {
      endpoint_id: endpointId,
      relay_url: relayUrl || null,
    },
  });
}

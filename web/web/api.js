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
 * 判断主机名是否属于环回地址（`localhost` / `127.0.0.1` / `::1`）。
 */
export function isLoopbackHostname(hostname) {
  const clean = String(hostname || "")
    .trim()
    .replace(/^\[|\]$/g, "")
    .toLowerCase();
  return clean === "localhost" || clean === "127.0.0.1" || clean === "::1";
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
 * 清洗并按优先级排序浏览器可用的 `iroh-relay` URL 列表（彻底避免 HTTPS Mixed Content 阻断连接）。
 *
 * 设计原因：
 * 1. 非 `localhost` 场景必须以 `https://` 打开 `/web/` 才能使用 WebCodecs，而桌面端票据或设备列表
 *    可能携带明文 `http://<host>:18443` 内置中继；若排在首位或传入 WASM，浏览器会因 Mixed Content
 *    直接抛 `SecurityError` 阻断 WebSocket 建连；
 * 2. 若某 `http://` 中继与当前页面或 `serverUrl` 同主机，自动映射为同源 `https://<origin>/relay` 优先使用，
 *    其余跨主机非环回 `http://` 地址在 HTTPS 页面下剔除；
 * 3. 若远端服务器在非本机页面上返回了 `127.0.0.1` / `localhost` 环回中继地址，自动忽略并回退同源 `/relay`。
 */
export function sanitizeRelayUrlsForPage(
  rawRelayUrls,
  {
    pageOrigin = typeof window !== "undefined" ? window.location.origin : "",
    pageProtocol = typeof window !== "undefined" ? window.location.protocol : "http:",
    serverUrl = "",
    customRelayUrl = "",
  } = {}
) {
  const isHttpsPage = String(pageProtocol || "").toLowerCase() === "https:";
  const parsedPage = (() => {
    try {
      return pageOrigin ? new URL(pageOrigin) : null;
    } catch {
      return null;
    }
  })();
  const parsedServer = (() => {
    try {
      const base = normalizeServerBase(serverUrl);
      return base ? new URL(base) : null;
    } catch {
      return null;
    }
  })();
  const pageIsLoopback = parsedPage ? isLoopbackHostname(parsedPage.hostname) : false;
  const sameOriginRelay = parsedPage ? `${parsedPage.origin}/relay` : "";
  const defaultRelay = resolveDefaultRelayUrl(serverUrl, customRelayUrl);

  const preferred = [];
  const fallback = [];
  const seen = new Set();

  const pushUnique = (bucket, urlStr) => {
    const clean = String(urlStr || "").trim();
    if (!clean || seen.has(clean)) return;
    seen.add(clean);
    bucket.push(clean);
  };

  const candidates = [];
  if (isHttpsPage && defaultRelay) candidates.push(defaultRelay);
  if (isHttpsPage && sameOriginRelay) candidates.push(sameOriginRelay);
  for (const raw of rawRelayUrls || []) candidates.push(raw);
  if (!isHttpsPage && defaultRelay) candidates.push(defaultRelay);
  if (!isHttpsPage && sameOriginRelay) candidates.push(sameOriginRelay);

  for (const raw of candidates) {
    const clean = String(raw || "").trim();
    if (!clean) continue;
    let parsed;
    try {
      parsed = new URL(clean);
    } catch {
      continue;
    }
    const hostLoopback = isLoopbackHostname(parsed.hostname);
    // 远端页面绝不拨号不可达的 127.0.0.1 中继（对应 server-guard P2-2 客户端兜底）
    if (hostLoopback && parsedPage && !pageIsLoopback) {
      if (defaultRelay) pushUnique(preferred, defaultRelay);
      if (sameOriginRelay) pushUnique(preferred, sameOriginRelay);
      continue;
    }
    if (isHttpsPage && parsed.protocol === "http:") {
      const sameAsPage = parsedPage && parsed.hostname === parsedPage.hostname;
      const sameAsServer = parsedServer && parsed.hostname === parsedServer.hostname;
      if (sameAsPage && sameOriginRelay) {
        pushUnique(preferred, sameOriginRelay);
      } else if (sameAsServer && parsedServer?.protocol === "https:") {
        pushUnique(preferred, `${parsedServer.origin}/relay`);
      } else if (hostLoopback) {
        pushUnique(fallback, clean);
      }
      // 其他跨主机明文 http:// 在 HTTPS 页面必遭 Mixed Content 拒绝，直接剔除
      continue;
    }
    if (parsed.protocol === "https:") pushUnique(preferred, clean);
    else if (parsed.protocol === "http:") pushUnique(fallback, clean);
  }

  return [...preferred, ...fallback];
}

/**
 * 根据多包 RTT 采样与独立上/下行突发测速计算真实延迟均值、最小/最大、RFC 3550 均值抖动与吞吐 Mbps。
 *
 * 设计原因：单包双向混合回显会把下行字节除以整趟往返时间导致带宽腰斩且无法区分上下行瓶颈，
 * 拆分为 3 次轻量 RTT 探针 + 独立上行突发 + 独立下行突发，并扣除基线往返 RTT，得到准确速率。
 */
export function computeDiagProbeStats({
  rttSamplesMs = [],
  uplinkBytes = 0,
  uplinkElapsedUs = 0,
  downlinkBytes = 0,
  downlinkElapsedUs = 0,
}) {
  const valid = rttSamplesMs.filter((n) => Number.isFinite(n) && n > 0);
  const rttMin = valid.length ? Math.round(Math.min(...valid)) : 1;
  const rttMax = valid.length ? Math.round(Math.max(...valid)) : rttMin;
  const rttAvg = valid.length
    ? Math.round(valid.reduce((acc, v) => acc + v, 0) / valid.length)
    : rttMin;

  let jitter = 0;
  if (valid.length >= 2) {
    let diffSum = 0;
    for (let i = 1; i < valid.length; i++) diffSum += Math.abs(valid[i] - valid[i - 1]);
    jitter = Math.round(diffSum / (valid.length - 1));
  }

  const baseRttUs = Math.max(0, rttMin * 1000);
  const upActiveUs = Math.max(500, uplinkElapsedUs - baseRttUs);
  const downActiveUs = Math.max(500, downlinkElapsedUs - baseRttUs);
  const uplinkMbps = uplinkBytes > 0 ? Number(((uplinkBytes * 8) / upActiveUs).toFixed(2)) : 0;
  const downlinkMbps = downlinkBytes > 0 ? Number(((downlinkBytes * 8) / downActiveUs).toFixed(2)) : 0;

  return {
    rtt_avg_ms: Math.max(1, rttAvg),
    rtt_min_ms: Math.max(1, rttMin),
    rtt_max_ms: Math.max(1, rttMax),
    jitter_ms: Math.max(0, jitter),
    uplink_mbps: uplinkMbps,
    downlink_mbps: downlinkMbps,
  };
}

/**
 * 将服务端健康检查的 `registration_mode` 规整为 UI 可判定的开放/邀请/关闭/未知四态。
 * 旧版服务端缺少该字段或返回异常值时回退 `unknown`，确保兼容旧服务端而不误禁注册。
 */
export function normalizeRegistrationMode(raw) {
  const mode = String(raw ?? "").trim().toLowerCase();
  if (mode === "open" || mode === "invite" || mode === "closed") return mode;
  return "unknown";
}

/**
 * 统一 HTTP JSON 请求封装，解析服务端结构化中文错误信息。
 * 保留 `status`、`code`、`retryAfterSec` 等字段供调用方做策略分支与内联提示，
 * 同时兼容旧服务端嵌套 `error.message` 与纯字符串 `error` 两种响应结构。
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
    const errorObj = typeof data?.error === "object" && data.error ? data.error : null;
    const msg =
      errorObj?.message ||
      data?.message ||
      (typeof data?.error === "string" ? data.error : "") ||
      `请求失败（HTTP ${resp.status}）`;
    const rawCode = errorObj?.code || data?.code || "";
    const retryHeader =
      typeof resp.headers?.get === "function"
        ? resp.headers.get("Retry-After") ?? resp.headers.get("retry-after")
        : null;
    const retryFromHeader = Number.parseInt(String(retryHeader ?? ""), 10);
    const retryFromBody = Number(
      errorObj?.retry_after_secs ?? data?.retry_after_secs ?? data?.retryAfterSec ?? NaN
    );
    const retryAfterSec =
      Number.isFinite(retryFromHeader) && retryFromHeader >= 0
        ? retryFromHeader
        : Number.isFinite(retryFromBody) && retryFromBody >= 0
          ? retryFromBody
          : undefined;
    const err = new Error(msg);
    err.status = resp.status;
    err.code = typeof rawCode === "string" ? rawCode : "";
    err.retryAfterSec = retryAfterSec;
    throw err;
  }
  return data;
}

/**
 * 探测服务器健康状态（`/api/v1/health`），返回延迟毫秒与中继/版本信息。
 * 仅做纯读取与字段归一化，绝不改写本地中继偏好或当前登录 Token，
 * 避免切换服务器探测时污染现有会话配置。
 */
export async function probeServerHealth(baseUrl) {
  const t0 = performance.now();
  const data = await apiFetch(baseUrl, "/api/v1/health");
  const embeddedRelay = data?.embedded_relay_enabled ?? data?.relay_enabled;
  const relayUrl = typeof data?.relay_url === "string" ? data.relay_url.trim() : "";
  return {
    ...data,
    registration_mode: normalizeRegistrationMode(data?.registration_mode),
    embedded_relay_enabled: Boolean(embeddedRelay),
    relay_url: relayUrl,
    rttMs: Math.max(1, Math.round(performance.now() - t0)),
  };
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
 * 退出登录：先从服务端解绑当前浏览器 `controller` 信任白名单节点，再吊销 Bearer Token，
 * 并在显式登出时清除本地 Ed25519 私钥种子以防止公用浏览器残留免密远控权限。
 */
export async function logoutAccount(baseUrl, token, endpointId = "", { rotateIdentity = true } = {}) {
  try {
    if (token && endpointId) {
      await apiFetch(baseUrl, `/api/v1/devices/${encodeURIComponent(endpointId)}`, {
        method: "DELETE",
        token,
      }).catch(() => {});
    }
    if (token) await apiFetch(baseUrl, "/api/v1/auth/logout", { method: "POST", token });
  } finally {
    saveAuthSession(null);
    if (rotateIdentity) {
      try {
        localStorage.removeItem("nndesk_web_ed25519_sk_v1");
      } catch {}
    }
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

/**
 * 将 Windows 原始设备名（如 `\\.\DISPLAY1`）与显示器型号规整为易读中文标签（如 `显示器 1 · PHL 279P1`）。
 */
export function formatDisplayLabel(display, index = 0) {
  const rawName = String(display?.name || "").trim();
  const model = String(display?.model_name || "").trim();
  let friendly = rawName;
  const winMatch = rawName.match(/^(?:\\\\\.\\)?DISPLAY(\d+)$/i);
  if (winMatch) friendly = `显示器 ${winMatch[1]}`;
  else if (!friendly) friendly = `显示器 ${index + 1}`;
  return model ? `${friendly} · ${model}` : friendly;
}

/**
 * 统一解析协助目标并清洗中继列表，同时保留凭据来源以区分分享 PIN 与用户自动推断密码。
 * 分享文本中的 PIN 显式钉为 `pin`；用户另行输入的不同凭据保持自动协商，避免误触发回退。
 */
export function resolveConnectTarget({ wasm, rawTarget, credential, authMethod = "", hostNameHint, relayUrlOverride, pageCfg }) {
  let endpointId = String(rawTarget || "").trim();
  let effectiveCred = String(credential || "").trim();
  let effectiveAuthMethod = String(authMethod || "").trim();
  let hostName = hostNameHint || "";
  const relayUrls = [];
  const parsed = wasm.wasm_parse_share_input(endpointId);
  if (parsed?.pin && (!effectiveCred || effectiveCred === parsed.pin)) {
    if (!effectiveCred) effectiveCred = parsed.pin;
    if (!effectiveAuthMethod) effectiveAuthMethod = "pin";
  }
  if (endpointId.includes("nnd1:")) {
    if (!parsed?.ticket) throw new Error("无法解析 nnd1: 分享票据，请检查是否复制完整");
    endpointId = parsed.ticket.address.endpoint_id;
    if (parsed.ticket.address.relay_url) relayUrls.push(parsed.ticket.address.relay_url);
    if (!hostName && parsed.ticket.device_name) hostName = parsed.ticket.device_name;
  } else if (parsed?.bare_endpoint_id) {
    endpointId = parsed.bare_endpoint_id;
  }
  if (relayUrlOverride) relayUrls.push(relayUrlOverride);
  const safeRelayUrls = sanitizeRelayUrlsForPage(relayUrls, pageCfg);
  if (!endpointId) throw new Error("请输入对端 EndpointId 或 nnd1: 分享票据");
  return { endpointId, effectiveCred, effectiveAuthMethod, hostName, safeRelayUrls };
}

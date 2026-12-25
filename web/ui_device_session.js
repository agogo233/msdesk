// @author kongweiguang
// 账号会话代次、变更版本与请求取消控制：保证旧账号或过期列表响应无法覆盖当前状态。

import {
  clearAuthSessionIfMatching,
  clearAuthSessionIfMatchingLocked,
} from "./api.js";
import { clearAccountDeviceSnapshot, switchConsoleView } from "./ui_devices.js";

const $ = (id) => (typeof document !== "undefined" ? document.getElementById(id) : null);

/** 读取当前账号会话代次，同时兼容既有的 authGeneration 状态字段。 */
export function currentSessionGeneration(state) {
  const session = Number(state?.sessionGeneration);
  if (Number.isFinite(session) && state?.sessionGeneration !== undefined && state?.sessionGeneration !== null) {
    return session;
  }
  return Number(state?.authGeneration) || 0;
}

/** 清理账号设备同步周期计时器，避免登出或切换账号后继续发送旧账号请求。 */
export function stopAccountSyncTimer(state) {
  if (state.accountSyncTimer !== null && state.accountSyncTimer !== undefined) {
    clearInterval(state.accountSyncTimer);
  }
  state.accountSyncTimer = null;
}

/** 中止当前会话的所有在途请求，使旧账号网络等待尽快释放。 */
export function abortSessionRequests(state) {
  const controller = state.sessionAbortController;
  state.sessionAbortController = null;
  state.sessionAbortGeneration = null;
  if (!controller || controller.signal?.aborted) return;
  try {
    controller.abort(createAbortError("会话已切换"));
  } catch {
    try {
      controller.abort();
    } catch {}
  }
}

/**
 * 递增账号会话代次并中止旧会话请求；同时同步 authGeneration 与 sessionGeneration，
 * 让界面与测试读取任一字段都得到同一代次。
 */
export function advanceAuthGeneration(state) {
  const next = Math.max(Number(state.authGeneration) || 0, currentSessionGeneration(state)) + 1;
  state.authGeneration = next;
  state.sessionGeneration = next;
  stopAccountSyncTimer(state);
  abortSessionRequests(state);
  return next;
}

/**
 * 判断异步响应所属会话是否仍为当前账号代次。
 */
export function isCurrentAuthGeneration(state, expectedGeneration) {
  return expectedGeneration === currentSessionGeneration(state);
}

/** 获取当前会话共享的 AbortController；代次变化时自动中止旧控制器并创建新控制器。 */
export function ensureSessionAbortController(state) {
  const generation = currentSessionGeneration(state);
  const existing = state.sessionAbortController;
  if (existing && state.sessionAbortGeneration !== generation && !existing.signal?.aborted) {
    try {
      existing.abort(createAbortError("会话已切换"));
    } catch {}
  }
  if (
    existing &&
    state.sessionAbortGeneration === generation &&
    !existing.signal?.aborted &&
    typeof existing.abort === "function"
  ) {
    return existing;
  }
  const controller = new AbortController();
  state.sessionAbortController = controller;
  state.sessionAbortGeneration = generation;
  return controller;
}

/** 构造可识别的取消错误，与超时及 HTTP 错误区分。 */
export function createAbortError(message = "请求已取消") {
  const err = new Error(message);
  err.name = "AbortError";
  err.code = "aborted";
  err.aborted = true;
  return err;
}

/** 判断错误是否来自主动取消信号。 */
export function isAbortError(err) {
  return Boolean(err && (err.name === "AbortError" || err.code === "aborted" || err.aborted === true));
}

/** 判断是否为会话过期/未授权错误。 */
export function isUnauthorizedError(err) {
  return Boolean(err && (Number(err.status) === 401 || err.code === "unauthorized"));
}

/** 判断心跳目标是否已被服务端删除或不属于当前账号。 */
export function isNotFoundError(err) {
  return Boolean(err && (Number(err.status) === 404 || err.code === "not_found"));
}

/** 读取设备列表变更版本；每次本地/服务端变更提交后递增以淘汰在途旧 GET 快照。 */
export function getMutationVersion(state) {
  return Number(state?.mutationVersion) || 0;
}

/** 递增设备列表变更版本，供在途 GET 响应提交前比对。 */
export function bumpMutationVersion(state) {
  state.mutationVersion = getMutationVersion(state) + 1;
  return state.mutationVersion;
}

// 按 state 与账号会话代次隔离的端点变更队列，避免同一设备的并发 PATCH/DELETE 乱序回写。
const endpointMutationQueues = new WeakMap();

/**
 * 将同一端点（或同一本机逻辑身份）的设备变更按提交顺序串行执行。
 * 前序失败不阻断后续独立操作；队列链路吞掉拒绝仅用于推进，调用方仍收到原始 Promise 结果。
 */
export function enqueueEndpointMutation(state, endpointKey, task) {
  const generation = currentSessionGeneration(state);
  const key = `${generation}:${String(endpointKey ?? "").trim().toLowerCase()}`;
  let queues = endpointMutationQueues.get(state);
  if (!queues) {
    queues = new Map();
    endpointMutationQueues.set(state, queues);
  }
  const previous = queues.get(key) || Promise.resolve();
  const result = previous.then(
    () => task(),
    () => task()
  );
  const chain = result.then(
    () => {},
    () => {}
  );
  queues.set(key, chain);
  chain.then(() => {
    if (queues.get(key) === chain) queues.delete(key);
  });
  return result;
}

/** 核验异步请求结果仍归属于同一会话代次与同一 Bearer Token。 */
export function isSessionRequestCurrent(state, generation, auth) {
  return (
    isCurrentAuthGeneration(state, generation) &&
    Boolean(auth?.token) &&
    state.auth?.token === auth.token
  );
}

/** 统一渲染顶栏账号状态与登录/已登录卡片，供初始化、认证成功、登出和跨标签页同步复用。 */
export function renderAccountSession(state) {
  const auth = state?.auth;
  const loggedIn = Boolean(auth?.token);
  const label = $("account-label");
  if (label) label.textContent = loggedIn ? auth.user?.username || "已登录" : "登录账号";
  const dot = $("account-dot");
  if (dot) dot.className = loggedIn ? "dot online" : "dot";
  const loggedOut = $("account-logged-out");
  if (loggedOut) loggedOut.hidden = loggedIn;
  const loggedInCard = $("account-logged-in");
  if (loggedInCard) loggedInCard.hidden = !loggedIn;
  const userTitle = $("acc-user-title");
  if (userTitle) userTitle.textContent = loggedIn ? `账号：${auth.user?.username || ""}` : "";
  const userMeta = $("acc-user-meta");
  if (userMeta) userMeta.textContent = loggedIn ? `服务器：${auth.serverUrl || ""}` : "";
}

/** 注册当前 state 的会话 UI 清理钩子，避免会话模块反向耦合具体表单与弹层闭包。 */
export function registerAccountSessionResetHandler(state, handler) {
  if (!state.accountSessionResetHandlers) state.accountSessionResetHandlers = new Set();
  state.accountSessionResetHandlers.add(handler);
  return () => state.accountSessionResetHandlers?.delete(handler);
}

/**
 * 清空账号快照并执行同一会话 UI 重置；调用方负责先切换 auth、递增代次和中止旧请求。
 * clearLocalIdentity 仅在登出/过期/跨标签页切换时清除，认证成功续用当前浏览器身份。
 */
export function resetAccountSessionUi(
  state,
  { clearLocalIdentity = false, resetAuthForm = true } = {}
) {
  if (clearLocalIdentity) {
    state.localEndpointId = "";
    const display = $("local-ep-display");
    if (display) display.value = "";
  }
  renderAccountSession(state);
  clearAccountDeviceSnapshot(state);
  const options = { resetAuthForm };
  for (const handler of [...(state.accountSessionResetHandlers || [])]) {
    handler(state, options);
  }
}

/** 登出、401 过期和跨标签页退出共同恢复登录视图，同步清理表单、设备列表与全部管理弹层。 */
export function restoreLoggedOutSession(state) {
  resetAccountSessionUi(state, { clearLocalIdentity: true, resetAuthForm: true });
  switchConsoleView(state, "account");
}

/**
 * 让确认过期的当前会话立即退出：代次与令牌双重核验隔离迟到 401，
 * 持久化清理仅命中旧会话，避免旧页 401 删除其他标签页的新账号。
 */
export function expireCurrentAuth(state, expectedGeneration, expiredAuth, showToast) {
  if (!isCurrentAuthGeneration(state, expectedGeneration)) return false;
  if (state.auth?.token !== expiredAuth?.token) return false;

  state.auth = null;
  const serverUrl = expiredAuth?.serverUrl || state.settings?.serverUrl || "";
  // 能力探测本身也可能抛 SecurityError；任何清理异常都不得阻断同步 UI 恢复。
  let locksAvailable = false;
  try {
    locksAvailable =
      typeof navigator !== "undefined" &&
      typeof navigator.locks?.request === "function";
  } catch {
    locksAvailable = true;
  }
  try {
    if (locksAvailable) {
      void clearAuthSessionIfMatchingLocked(serverUrl, expiredAuth?.token).catch(() => {});
    } else {
      clearAuthSessionIfMatching(serverUrl, expiredAuth?.token);
    }
  } catch {}
  advanceAuthGeneration(state);
  restoreLoggedOutSession(state);
  if (typeof showToast === "function") showToast("登录已过期，请重新登录");
  return true;
}

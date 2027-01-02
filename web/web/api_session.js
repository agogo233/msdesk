// @author kongweiguang
// 账号会话持久化与跨标签页所有权判定：单次快照、Web Locks 互斥及异常安全降级。

export const AUTH_SESSION_KEY = "nndesk_web_auth_session_v1";
export const AUTH_SESSION_LOCK_NAME = "nndesk_web_auth_session_v1_lock";
export const BROWSER_IDENTITY_STORAGE_KEY = "nndesk_web_ed25519_sk_v1";

/** 清除本地持久化的浏览器 Ed25519 私钥，优先走 WASM 单点清理入口，未加载时按共享键名兜底。 */
export function clearBrowserIdentityKey(wasm = null) {
  if (typeof wasm?.wasm_clear_browser_identity === "function") {
    try {
      wasm.wasm_clear_browser_identity();
      return;
    } catch {}
  }
  try {
    localStorage.removeItem(BROWSER_IDENTITY_STORAGE_KEY);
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

/** 安全读取认证存储原文；存储不可用时返回 null，供提交前后精确比较。 */
export function readRawAuthSession() {
  try {
    return localStorage.getItem(AUTH_SESSION_KEY);
  } catch {
    return null;
  }
}

/** 纯解析认证存储原文；空值或畸形 JSON 统一按未登录处理，不产生任何存储副作用。 */
export function parseRawAuthSession(raw) {
  if (!raw) return null;
  try {
    return JSON.parse(raw);
  } catch {
    return null;
  }
}

/** 同一操作只读取一次存储，确保原文比较与会话判定使用完全相同的快照。 */
function readAuthSessionSnapshot() {
  const raw = readRawAuthSession();
  return { raw, session: parseRawAuthSession(raw) };
}

/** 读取已登录的账号 Bearer Token 会话；损坏或不可用的存储按未登录处理。 */
export function loadAuthSession() {
  return parseRawAuthSession(readRawAuthSession());
}

/** 保存或清除账号 Bearer Token 会话；需要条件清理时必须改用下方匹配函数。 */
export function saveAuthSession(session) {
  try {
    if (session) localStorage.setItem(AUTH_SESSION_KEY, JSON.stringify(session));
    else localStorage.removeItem(AUTH_SESSION_KEY);
  } catch {}
}

/** 判断持久化会话是否仍属于调用方捕获的旧账号，URL 归一化后 Token 必须严格一致。 */
export function authSessionMatches(session, expectedServerUrl, expectedToken) {
  return Boolean(
    session &&
      typeof session === "object" &&
      typeof session.token === "string" &&
      session.token === String(expectedToken || "") &&
      normalizeServerBase(session.serverUrl) === normalizeServerBase(expectedServerUrl)
  );
}

/**
 * 安全探测 Web Locks：无接口返回 null，getter/.request 访问异常返回 { error }，正常返回绑定后的 request。
 * 将能力缺失与受限浏览器的属性访问异常分开，避免 SecurityError 被误当成浏览器不支持锁。
 */
function getWebLocks() {
  try {
    if (typeof navigator === "undefined") return null;
    const locks = navigator.locks;
    if (!locks || typeof locks.request !== "function") return null;
    return { request: locks.request.bind(locks) };
  } catch (error) {
    return { error };
  }
}

/**
 * 在跨标签页同名锁内执行短时同步存储操作；无接口时直接执行 fn。
 * 锁获取异常可降级、抛出或交给 onLockError(error) 转换；entered 后的错误原样抛出，绝不重跑 fn。
 */
export async function withAuthSessionLock(fn, { onLockError = "fallback" } = {}) {
  let entered = false;
  const handleLockError = (error) => {
    if (entered) throw error;
    if (typeof onLockError === "function") return onLockError(error);
    if (onLockError === "throw") throw error;
    return fn();
  };

  const capability = getWebLocks();
  if (capability?.error) return handleLockError(capability.error);
  if (!capability) return fn();

  try {
    const request = capability.request(AUTH_SESSION_LOCK_NAME, async () => {
      entered = true;
      return fn();
    });
    return await request;
  } catch (error) {
    return handleLockError(error);
  }
}

/**
 * 认证提交的共享同步核心：shouldCommit 在锁内再次检查，所有分支均只读取一次存储快照。
 * conflict 表示其他有效会话已接管，stale 表示当前提交已失效，storage_error 必须交由表单明确提示。
 */
export function commitAuthSessionCore(expectedRawSession, nextSession, shouldCommit) {
  if (typeof shouldCommit === "function" && !shouldCommit()) {
    const { session } = readAuthSessionSnapshot();
    return { saved: false, reason: "stale", currentSession: session };
  }

  const { raw: currentRaw, session: currentSession } = readAuthSessionSnapshot();
  if (currentRaw !== expectedRawSession && Boolean(currentSession?.token)) {
    return { saved: false, reason: "conflict", currentSession };
  }
  try {
    localStorage.setItem(AUTH_SESSION_KEY, JSON.stringify(nextSession));
    return { saved: true, reason: "saved", currentSession: nextSession };
  } catch (err) {
    return { saved: false, reason: "storage_error", currentSession, error: err };
  }
}

/**
 * 在认证存储锁内提交登录/注册结果。
 * 真正无接口时降级单次快照 CAS；能力探测或锁获取异常则返回 storage_error，绝不无锁覆写他页会话。
 */
export async function commitAuthSessionIfUnchanged(
  expectedRawSession,
  nextSession,
  { shouldCommit } = {}
) {
  return withAuthSessionLock(
    () => commitAuthSessionCore(expectedRawSession, nextSession, shouldCommit),
    {
      onLockError: (error) => ({
        saved: false,
        reason: "storage_error",
        currentSession: parseRawAuthSession(readRawAuthSession()),
        error,
      }),
    }
  );
}

/** 无锁环境的同步兼容入口；返回(saved, reason, currentSession)及可能的存储错误。 */
export function saveAuthSessionIfUnchanged(expectedRawSession, nextSession) {
  return commitAuthSessionCore(expectedRawSession, nextSession);
}

/**
 * 清理旧会话的同步核心；返回 matched/cleared/error 以区分“无旧会话”和“匹配但删除失败”。
 * 除空 Token 前置拒绝外只读一次，删除异常就地转换，不中断调用方的后续网络流程。
 */
function clearAuthSessionCore(expectedServerUrl, expectedToken) {
  if (!expectedToken) return { cleared: false, matched: false, error: null };
  const { session: current } = readAuthSessionSnapshot();
  if (!authSessionMatches(current, expectedServerUrl, expectedToken)) {
    return { cleared: false, matched: false, error: null };
  }
  try {
    localStorage.removeItem(AUTH_SESSION_KEY);
    return { cleared: true, matched: true, error: null };
  } catch (error) {
    return { cleared: false, matched: true, error };
  }
}

/** 同步条件清理旧会话，保持既有 boolean 返回签名。 */
export function clearAuthSessionIfMatching(expectedServerUrl, expectedToken) {
  return clearAuthSessionCore(expectedServerUrl, expectedToken).cleared;
}

/**
 * 尽力执行锁内条件清理并返回明确结构。
 * 能力探测或锁获取异常时降级执行一次 clearAuthSessionCore；锁内错误不重试，异常转换为结果而非未处理拒绝。
 */
export async function tryClearAuthSessionIfMatchingLocked(expectedServerUrl, expectedToken) {
  try {
    return await withAuthSessionLock(() =>
      clearAuthSessionCore(expectedServerUrl, expectedToken)
    );
  } catch (error) {
    return { cleared: false, matched: false, error };
  }
}

/** 保持既有 boolean 签名的锁内清理入口，供旧调用方和后台最佳努力清理使用。 */
export async function clearAuthSessionIfMatchingLocked(expectedServerUrl, expectedToken) {
  const result = await tryClearAuthSessionIfMatchingLocked(expectedServerUrl, expectedToken);
  return result.cleared;
}

/** 判断存储中是否已出现其他账号会话；单次快照用于身份轮换和旧 DELETE 前置检查。 */
export function hasConflictingAuthSession(expectedServerUrl, expectedToken) {
  const { session: current } = readAuthSessionSnapshot();
  return Boolean(current?.token) && !authSessionMatches(current, expectedServerUrl, expectedToken);
}

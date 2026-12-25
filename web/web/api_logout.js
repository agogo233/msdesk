// @author kongweiguang
// 登出编排：先解析旧浏览器身份，再分别执行设备解绑与账号吊销并返回真实结果。

import {
  apiFetch,
  createUnconfirmedResponseError,
  deleteDevice,
} from "./api_http.js";
import {
  authSessionMatches,
  hasConflictingAuthSession,
  tryClearAuthSessionIfMatchingLocked,
  loadAuthSession,
} from "./api_session.js";

/**
 * 退出登录并分别报告设备解绑与账号吊销结果。
 *
 * 设计约束：旧 EndpointId 必须在浏览器身份轮换前解析，解析后重新核验存储冲突与调用方代次；
 * 上下文失效时跳过密钥轮换和 DELETE，但旧 Token 的 POST 吊销仍独立执行并严格校验响应。
 */
export async function logoutAccount(
  baseUrl,
  token,
  endpointId = "",
  { rotateIdentity = true, resolveEndpointId = null, isStillCurrent = null } = {}
) {
  const savedSession = loadAuthSession();
  const savedSessionMatches = authSessionMatches(savedSession, baseUrl, token);
  const hasConflictAtStart = hasConflictingAuthSession(baseUrl, token);
  let resolvedEndpointId = String(endpointId ?? "").trim();
  if (!resolvedEndpointId && savedSessionMatches) {
    resolvedEndpointId = String(
      savedSession.localEndpointId || savedSession.endpointId || ""
    ).trim();
  }

  let localClearResult;
  try {
    localClearResult = await tryClearAuthSessionIfMatchingLocked(baseUrl, token);
  } catch (error) {
    localClearResult = { cleared: false, matched: false, error };
  }
  const localCleared =
    !localClearResult.error &&
    (!localClearResult.matched || localClearResult.cleared);
  const localClearError =
    localClearResult.error ||
    (localCleared ? null : new Error("浏览器未能清除本地登录状态"));
  // 本地清理失败只记录结果，绝不中断后续身份解析、DELETE 或 POST。
  // 存储已属于新账号时不得用当前 WASM 身份猜测旧解绑目标，避免把新浏览器误报为已解绑。
  if (!resolvedEndpointId && !hasConflictAtStart && typeof resolveEndpointId === "function") {
    try {
      const resolved = await resolveEndpointId();
      resolvedEndpointId = String(resolved?.endpoint_id || resolved || "").trim();
    } catch {
      resolvedEndpointId = "";
    }
  }

  // 解析完成后（已知 EndpointId 则立即）统一重新核验：新会话或新代次接管时，旧登出不得轮换密钥或删除节点。
  const canUseBrowserIdentity =
    !hasConflictingAuthSession(baseUrl, token) &&
    (typeof isStillCurrent !== "function" || Boolean(isStillCurrent()));
  if (!canUseBrowserIdentity) resolvedEndpointId = "";
  if (rotateIdentity && canUseBrowserIdentity) {
    try {
      localStorage.removeItem("nndesk_web_ed25519_sk_v1");
    } catch {}
  }

  const result = {
    endpointId: resolvedEndpointId,
    unbindStatus: "skipped",
    unbound: null,
    unbindError: null,
    logoutStatus: token ? "failed" : "skipped",
    logoutError: null,
    localCleared,
    localClearError,
  };
  if (token && resolvedEndpointId && canUseBrowserIdentity) {
    try {
      await deleteDevice(baseUrl, token, resolvedEndpointId, { allowNotFound: true });
      result.unbindStatus = "unbound";
      result.unbound = true;
    } catch (err) {
      result.unbindStatus = "failed";
      result.unbound = false;
      result.unbindError = err;
    }
  }
  if (token) {
    try {
      const { data, status } = await apiFetch(baseUrl, "/api/v1/auth/logout", {
        method: "POST",
        token,
        strictJson: true,
        allowNoContent: true,
        withResponse: true,
      });
      if (status !== 204 && data?.status !== "ok") {
        throw createUnconfirmedResponseError("LOGOUT 响应不符合账号吊销确认契约", status);
      }
      result.logoutStatus = "revoked";
    } catch (err) {
      result.logoutStatus = "failed";
      result.logoutError = err;
    }
  }
  return result;
}

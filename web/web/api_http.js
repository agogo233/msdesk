// @author kongweiguang
// 统一 HTTP JSON 传输与设备写入契约：普通接口保持兼容，PATCH/DELETE 严格拒绝无效或错目标响应。

import { normalizeServerBase } from "./api_session.js";

const DEFAULT_API_TIMEOUT_MS = 15_000;

/** 构造可识别的取消错误，确保会话切换/主动取消与超时、HTTP 错误可区分。 */
export function createApiAbortError(reason, message = "请求已取消") {
  const detail =
    typeof reason === "string" && reason
      ? reason
      : reason instanceof Error && reason.name === "AbortError" && reason.message
        ? reason.message
        : message;
  const err = new Error(detail);
  err.name = "AbortError";
  err.code = "aborted";
  err.aborted = true;
  if (reason !== undefined) err.cause = reason;
  return err;
}

/** 组合调用方取消信号与默认超时控制器，并保留调用方取消与超时的语义差异。 */
function createApiAbortContext(signal, timeoutMs) {
  const controller = new AbortController();
  let timedOut = false;
  let timer = null;
  const onAbort = () => {
    try {
      controller.abort(signal?.reason);
    } catch {
      try {
        controller.abort();
      } catch {}
    }
  };
  if (signal) {
    if (signal.aborted) onAbort();
    else signal.addEventListener?.("abort", onAbort, { once: true });
  }
  if (!controller.signal.aborted && Number.isFinite(timeoutMs) && timeoutMs > 0) {
    timer = setTimeout(() => {
      timedOut = true;
      try {
        controller.abort(new Error(`请求超时（${timeoutMs} ms）`));
      } catch {
        try {
          controller.abort();
        } catch {}
      }
    }, timeoutMs);
    timer?.unref?.();
  }
  return {
    signal: controller.signal,
    didTimeout: () => timedOut,
    cleanup: () => {
      if (timer !== null) clearTimeout(timer);
      signal?.removeEventListener?.("abort", onAbort);
    },
  };
}

/** 构造操作“结果未确认”错误，调用层据此保留快照、重新同步或如实标记失败。 */
export function createUnconfirmedResponseError(detail, status = 0) {
  const err = new Error(`操作结果未确认：${detail}`);
  err.code = "invalid_response";
  err.status = status;
  err.unconfirmed = true;
  return err;
}

/**
 * 统一 HTTP JSON 请求封装，解析服务端结构化中文错误信息。
 * 默认分支保持旧接口兼容；strictJson 供强契约写入/吊销接口使用，withResponse 用于校验状态契约。
 */
export async function apiFetch(
  baseUrl,
  path,
  {
    method = "GET",
    token = "",
    body = null,
    signal = null,
    timeoutMs = DEFAULT_API_TIMEOUT_MS,
    strictJson = false,
    allowNoContent = false,
    withResponse = false,
  } = {}
) {
  const base = normalizeServerBase(baseUrl);
  const headers = { Accept: "application/json" };
  if (body !== null) headers["Content-Type"] = "application/json";
  if (token) headers.Authorization = `Bearer ${token}`;

  const abortContext = createApiAbortContext(signal, timeoutMs);
  try {
    if (signal?.aborted) throw createApiAbortError(signal.reason);
    const resp = await fetch(`${base}${path}`, {
      method,
      headers,
      body: body !== null ? JSON.stringify(body) : undefined,
      signal: abortContext.signal,
    });
    let data = {};
    let jsonError = null;
    if (allowNoContent && resp.status === 204) {
      data = null;
    } else {
      try {
        data = await resp.json();
      } catch (err) {
        if (abortContext.signal.aborted) throw err;
        // 设备写入显式开启 strictJson，绝不把 HTML/空响应当成 {} 成功。
        jsonError = err;
      }
    }
    if (abortContext.signal.aborted) {
      if (abortContext.didTimeout()) throw abortContext.signal.reason;
      throw createApiAbortError(signal?.reason);
    }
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
    if (jsonError && strictJson) {
      throw createUnconfirmedResponseError("服务器返回的不是有效 JSON", resp.status);
    }
    return withResponse ? { data, status: resp.status } : data;
  } catch (err) {
    if (abortContext.didTimeout()) {
      const timeoutErr = new Error(`请求超时（${timeoutMs} ms）`);
      timeoutErr.name = "TimeoutError";
      timeoutErr.code = "timeout";
      timeoutErr.status = 0;
      timeoutErr.timeout = true;
      throw timeoutErr;
    }
    if (signal?.aborted) throw createApiAbortError(signal.reason || err?.message);
    if (err?.name === "AbortError") {
      err.aborted = true;
      if (!err.code) err.code = "aborted";
    }
    throw err;
  } finally {
    abortContext.cleanup();
  }
}

/** 仅接受带合法 endpoint_id 的服务端设备记录；旧版纯状态响应统一回退 null。 */
export function normalizeDeviceRecord(data) {
  if (!data || typeof data !== "object" || Array.isArray(data)) return null;
  const endpointId = typeof data.endpoint_id === "string" ? data.endpoint_id.trim() : "";
  return endpointId ? data : null;
}

/** 按当前服务端 DeviceView 完整字段校验，避免把缺字段 JSON 误认为可提交的权威设备记录。 */
function isDeviceViewRecord(data) {
  if (!data || typeof data !== "object" || Array.isArray(data)) return false;
  for (const field of ["endpoint_id", "name", "os", "role", "last_seen_at"]) {
    if (typeof data[field] !== "string" || !data[field].trim()) return false;
  }
  if (typeof data.favorite !== "boolean" || typeof data.online !== "boolean") return false;
  if (!Array.isArray(data.direct_addrs) || data.direct_addrs.some((item) => typeof item !== "string")) {
    return false;
  }
  for (const field of ["wol_mac", "wol_broadcast", "host_endpoint_id", "client_kind", "relay_url"]) {
    if (!Object.prototype.hasOwnProperty.call(data, field)) return false;
    if (data[field] !== null && typeof data[field] !== "string") return false;
  }
  if (!Object.prototype.hasOwnProperty.call(data, "wol_port")) return false;
  return (
    data.wol_port === null ||
    (Number.isInteger(data.wol_port) && data.wol_port >= 1 && data.wol_port <= 65535)
  );
}

/**
 * 局部修改账号下指定设备；undefined 省略、null 显式清除，响应必须是请求目标的完整 DeviceView，
 * EndpointId 按服务端小写归一化规则比较。
 */
export async function patchDevice(baseUrl, token, endpointId, patch, { signal } = {}) {
  const id = String(endpointId ?? "").trim();
  if (!id) throw new Error("缺少设备 EndpointId");
  const body = {};
  if (patch && typeof patch === "object") {
    for (const [key, value] of Object.entries(patch)) {
      if (value !== undefined) body[key] = value;
    }
  }
  const { data, status } = await apiFetch(baseUrl, `/api/v1/devices/${encodeURIComponent(id)}`, {
    method: "PATCH",
    token,
    body,
    signal,
    strictJson: true,
    withResponse: true,
  });
  const record = normalizeDeviceRecord(data);
  if (
    !record ||
    record.endpoint_id.trim().toLowerCase() !== id.toLowerCase() ||
    !isDeviceViewRecord(record)
  ) {
    throw createUnconfirmedResponseError("PATCH 响应不是请求目标的合法 DeviceView", status);
  }
  return record;
}

/**
 * 删除当前账号下的指定设备；仅接受 204 或 { status: "ok" }。
 * allowNotFound 只供浏览器解绑使用，普通删除的 404 仍向上抛出。
 */
export async function deleteDevice(
  baseUrl,
  token,
  endpointId,
  { signal, allowNotFound = false } = {}
) {
  const id = String(endpointId ?? "").trim();
  if (!id) throw new Error("缺少设备 EndpointId");
  try {
    const { data, status } = await apiFetch(baseUrl, `/api/v1/devices/${encodeURIComponent(id)}`, {
      method: "DELETE",
      token,
      signal,
      strictJson: true,
      allowNoContent: true,
      withResponse: true,
    });
    if (status === 204) return { status: "ok", noContent: true };
    if (data && typeof data === "object" && !Array.isArray(data) && data.status === "ok") {
      return data;
    }
    throw createUnconfirmedResponseError("DELETE 响应不符合服务端确认契约", status);
  } catch (err) {
    if (allowNotFound && Number(err?.status) === 404) {
      return { status: "ok", notFound: true };
    }
    throw err;
  }
}

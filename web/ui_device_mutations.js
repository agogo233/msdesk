// @author kongweiguang
// 账号设备服务端优先变更：PATCH/DELETE 成功后才提交本地状态，失败保持界面快照不变。

import { deleteDevice, patchDevice } from "./api.js";
import { LOCAL_BROWSER_KEY } from "./device_projection.js";
import { ensureWasmLoaded } from "./transport.js";
import {
  isAuthoritativeLocalBrowserName,
  persistLocalBrowserName,
  renderDevices,
  setSelectedItem,
} from "./ui_devices.js";
import { syncAccountAndDevices } from "./ui_device_sync.js";
import {
  bumpMutationVersion,
  createAbortError,
  currentSessionGeneration,
  enqueueEndpointMutation,
  ensureSessionAbortController,
  expireCurrentAuth,
  isCurrentAuthGeneration,
  isUnauthorizedError,
  isSessionRequestCurrent,
} from "./ui_device_session.js";

const $ = (id) => (typeof document !== "undefined" ? document.getElementById(id) : null);

/** 读取当前已登录账号上下文；未登录时直接拒绝服务端写入。 */
function requireAuthContext(state) {
  const auth = state?.auth;
  if (!auth?.token) throw new Error("请先登录账号");
  const serverUrl = auth.serverUrl || state.settings?.serverUrl || "";
  return { auth, serverUrl, generation: currentSessionGeneration(state) };
}

/** 归一化设备名称并复用服务端 1–64 字符长度约束。 */
function normalizeHostName(rawName) {
  const name = String(rawName ?? "").trim();
  const length = Array.from(name).length;
  if (!length) throw new Error("设备名称不能为空");
  if (length > 64) throw new Error("设备名称长度必须在 1 到 64 个字符之间");
  return name;
}

/** 大小写不敏感地定位账号快照中的主机设备。 */
function findHostDevice(state, endpointId) {
  const key = String(endpointId ?? "").trim().toLowerCase();
  if (!key) return null;
  const devices = Array.isArray(state.devices) ? state.devices : [];
  return devices.find((device) => String(device?.endpoint_id ?? "").trim().toLowerCase() === key) || null;
}

/**
 * 在服务端成功响应后合并权威记录与回退补丁字段，仅更新目标主机，避免整表重构。
 */
function buildUpdatedHost(device, fallbackPatch, record) {
  const next = { ...device, ...fallbackPatch };
  if (record && typeof record === "object" && !Array.isArray(record)) {
    for (const key of [
      "endpoint_id",
      "name",
      "os",
      "role",
      "favorite",
      "wol_mac",
      "wol_broadcast",
      "wol_port",
      "relay_url",
      "last_seen_at",
      "online",
      "direct_addrs",
      "client_kind",
      "host_endpoint_id",
    ]) {
      if (Object.prototype.hasOwnProperty.call(record, key)) next[key] = record[key];
    }
  }
  return next;
}

/** 把已确认的主机变更写回 state.devices 并递增 mutationVersion，随后重绘。 */
function commitHostUpdate(state, endpointId, updater) {
  const key = String(endpointId ?? "").trim().toLowerCase();
  state.devices = (Array.isArray(state.devices) ? state.devices : []).map((device) => {
    if (String(device?.endpoint_id ?? "").trim().toLowerCase() !== key) return device;
    return updater(device);
  });
  bumpMutationVersion(state);
  renderDevices(state);
}

/**
 * 统一处理写入失败：401 走会话过期清理；契约无法确认时保留快照、提示并强制重新同步核实。
 * 重同步使用 quiet 模式，避免“同步成功”Toast 覆盖真正需要用户关注的未确认警告。
 */
async function handleMutationFailure(state, authContext, err, options) {
  const { auth, generation } = authContext;
  if (!isCurrentAuthGeneration(state, generation)) return;
  if (isUnauthorizedError(err)) {
    expireCurrentAuth(state, generation, auth, options.showToast);
    return;
  }
  if (!err?.unconfirmed || !isSessionRequestCurrent(state, generation, auth)) return;
  if (typeof options.showToast === "function") {
    options.showToast("操作结果未确认，正在重新同步核实");
  }
  await syncAccountAndDevices(state, options.showToast, true, {
    expectedGeneration: generation,
    forceRefresh: true,
  });
}

/**
 * 统一执行服务端优先变更：请求成功且会话未切换才提交；失败统一交给出错策略后原样抛出。
 */
async function runServerFirstMutation(state, authContext, requestFn, commitFn, options = {}) {
  const { auth, generation } = authContext;
  if (!isSessionRequestCurrent(state, generation, auth)) {
    throw createAbortError("会话已切换，操作已取消");
  }
  const controller = ensureSessionAbortController(state);
  try {
    const record = await requestFn(controller.signal);
    if (!isSessionRequestCurrent(state, generation, auth)) {
      throw createAbortError("会话已切换，操作已取消");
    }
    commitFn(record);
    return record;
  } catch (err) {
    await handleMutationFailure(state, authContext, err, options);
    throw err;
  }
}

/** 重命名指定受控主机：PATCH 成功返回权威名称后才更新界面。 */
export async function renameHostDevice(state, endpointId, newName, options = {}) {
  const name = normalizeHostName(newName);
  const id = String(endpointId ?? "").trim();
  if (!id) throw new Error("缺少设备 EndpointId");
  const authContext = requireAuthContext(state);
  return enqueueEndpointMutation(state, id, async () => {
    if (!findHostDevice(state, id)) throw new Error("未找到对应主机设备");
    return runServerFirstMutation(
      state,
      authContext,
      (signal) => patchDevice(authContext.serverUrl, authContext.auth.token, id, { name }, { signal }),
      (record) => {
        commitHostUpdate(state, id, (device) =>
          buildUpdatedHost(device, { name }, record)
        );
      },
      options
    );
  });
}

/** 切换指定主机收藏状态：先向服务端提交目标布尔值，失败不改变本地收藏态。 */
export async function toggleFavoriteHostDevice(state, endpointId, options = {}) {
  const id = String(endpointId ?? "").trim();
  if (!id) throw new Error("缺少设备 EndpointId");
  const authContext = requireAuthContext(state);
  return enqueueEndpointMutation(state, id, async () => {
    const device = findHostDevice(state, id);
    if (!device) throw new Error("未找到对应主机设备");
    const nextFavorite = !Boolean(device.favorite);
    return runServerFirstMutation(
      state,
      authContext,
      (signal) =>
        patchDevice(
          authContext.serverUrl,
          authContext.auth.token,
          id,
          { favorite: nextFavorite },
          { signal }
        ),
      (record) => {
        commitHostUpdate(state, id, (current) =>
          buildUpdatedHost(current, { favorite: nextFavorite }, record)
        );
      },
      options
    );
  });
}

/** 归一化 WoL 配置为三态 PATCH 字段：null 清除整组，undefined 省略，其余原样/数值校验。 */
function buildWolPatch(config) {
  if (config === null || config === undefined) {
    return { wol_mac: null, wol_broadcast: null, wol_port: null };
  }
  if (typeof config !== "object" || Array.isArray(config)) {
    throw new Error("WoL 配置格式无效");
  }
  const has = (key) => Object.prototype.hasOwnProperty.call(config, key);
  const patch = {};
  const mac = has("wol_mac")
    ? config.wol_mac
    : has("mac")
      ? config.mac
      : has("mac_address")
        ? config.mac_address
        : has("macAddress")
          ? config.macAddress
          : undefined;
  if (mac !== undefined) patch.wol_mac = mac === null ? null : String(mac).trim();
  const broadcast = has("wol_broadcast")
    ? config.wol_broadcast
    : has("broadcast")
      ? config.broadcast
      : has("broadcast_addr")
        ? config.broadcast_addr
        : has("broadcastAddr")
          ? config.broadcastAddr
          : undefined;
  if (broadcast !== undefined) {
    patch.wol_broadcast = broadcast === null ? null : String(broadcast).trim();
  }
  const port = has("wol_port")
    ? config.wol_port
    : has("port")
      ? config.port
      : undefined;
  if (port !== undefined) {
    if (port === null) {
      patch.wol_port = null;
    } else {
      const numericPort = Number(port);
      if (!Number.isInteger(numericPort) || numericPort < 1 || numericPort > 65535) {
        throw new Error("WoL 端口必须在 1 到 65535 之间");
      }
      patch.wol_port = numericPort;
    }
  }
  return patch;
}

/** 配置或清除指定受控主机的 WoL 参数；服务端成功后才应用权威配置。 */
export async function configureHostWol(state, endpointId, wolConfigOrNull, options = {}) {
  const id = String(endpointId ?? "").trim();
  if (!id) throw new Error("缺少设备 EndpointId");
  const patch = buildWolPatch(wolConfigOrNull);
  const authContext = requireAuthContext(state);
  return enqueueEndpointMutation(state, id, async () => {
    if (!findHostDevice(state, id)) throw new Error("未找到对应主机设备");
    return runServerFirstMutation(
      state,
      authContext,
      (signal) => patchDevice(authContext.serverUrl, authContext.auth.token, id, patch, { signal }),
      (record) => {
        commitHostUpdate(state, id, (device) => buildUpdatedHost(device, patch, record));
      },
      options
    );
  });
}

/** 删除当前账号下的指定主机；仅在 204 或 { status: "ok" } 确认后移除并清空指向它的选择。 */
export async function deleteHostDevice(state, endpointId, options = {}) {
  const id = String(endpointId ?? "").trim();
  if (!id) throw new Error("缺少设备 EndpointId");
  const authContext = requireAuthContext(state);
  return enqueueEndpointMutation(state, id, async () => {
    if (!findHostDevice(state, id)) throw new Error("未找到对应主机设备");
    return runServerFirstMutation(
      state,
      authContext,
      (signal) => deleteDevice(authContext.serverUrl, authContext.auth.token, id, { signal }),
      () => {
        const key = id.toLowerCase();
        state.devices = (Array.isArray(state.devices) ? state.devices : []).filter(
          (device) => String(device?.endpoint_id ?? "").trim().toLowerCase() !== key
        );
        if (
          state.selectedItem?.kind === "host" &&
          String(state.selectedItem.endpointId ?? "").trim().toLowerCase() === key
        ) {
          setSelectedItem(state, null);
        }
        bumpMutationVersion(state);
        renderDevices(state);
      },
      options
    );
  });
}

/** 更新本地快照中本机浏览器行的显示名称，保持服务端富化字段不变。 */
function applyLocalBrowserNameToState(state, name) {
  if (!name) return;
  if (Array.isArray(state.moreDevices)) {
    state.moreDevices = state.moreDevices.map((device) => {
      if (!device || typeof device !== "object") return device;
      const isLocal = Boolean(device.is_local) || device.local_key === LOCAL_BROWSER_KEY;
      const sameEndpoint =
        Boolean(state.localEndpointId) &&
        String(device.endpoint_id ?? "").trim().toLowerCase() ===
          String(state.localEndpointId).trim().toLowerCase();
      return isLocal || sameEndpoint ? { ...device, name } : device;
    });
  }
  if (Array.isArray(state.devices) && state.localEndpointId) {
    const localKey = String(state.localEndpointId).trim().toLowerCase();
    state.devices = state.devices.map((device) => {
      if (String(device?.endpoint_id ?? "").trim().toLowerCase() !== localKey) return device;
      return { ...device, name };
    });
  }
}

/**
 * 重命名本机浏览器：已登录时先确保本机 EndpointId 已初始化，再 PATCH 服务端并拉回权威名称，
 * 最后保存本地缓存；未登录仅保存本地，任何失败都不覆盖本地状态或伪装成功。
 */
export async function renameLocalBrowserDevice(state, newName, options = {}) {
  const name = normalizeHostName(newName);
  const token = state?.auth?.token || "";
  const authContext = token ? requireAuthContext(state) : null;
  return enqueueEndpointMutation(state, `local:${LOCAL_BROWSER_KEY}`, async () => {
    let canonicalName = name;

    if (authContext) {
      const { auth, generation } = authContext;
      if (!isSessionRequestCurrent(state, generation, auth)) {
        throw createAbortError("会话已切换，操作已取消");
      }
      let endpointId = String(state?.localEndpointId ?? "").trim();
      if (!endpointId) {
        let wasm = null;
        try {
          wasm = await ensureWasmLoaded();
        } catch {
          wasm = null;
        }
        if (!isSessionRequestCurrent(state, generation, auth)) {
          throw createAbortError("会话已切换，操作已取消");
        }
        if (wasm) {
          try {
            const identity = wasm.get_or_create_browser_identity();
            endpointId = String(identity?.endpoint_id || "").trim();
          } catch {
            endpointId = "";
          }
        }
        if (!isSessionRequestCurrent(state, generation, auth)) {
          throw createAbortError("会话已切换，操作已取消");
        }
        if (!endpointId) throw new Error("本机节点身份尚未初始化，请稍后重试");
        state.localEndpointId = endpointId;
        const display = $("local-ep-display");
        if (display) display.value = endpointId;
      }
      const controller = ensureSessionAbortController(state);
      try {
        if (!isSessionRequestCurrent(state, generation, auth)) {
          throw createAbortError("会话已切换，操作已取消");
        }
        const record = await patchDevice(
          authContext.serverUrl,
          auth.token,
          endpointId,
          { name },
          { signal: controller.signal }
        );
        if (!isSessionRequestCurrent(state, generation, auth)) {
          throw createAbortError("会话已切换，操作已取消");
        }
        const authoritativeName =
          record && typeof record === "object" && typeof record.name === "string"
            ? record.name.trim()
            : "";
        if (isAuthoritativeLocalBrowserName(authoritativeName)) canonicalName = authoritativeName;
      } catch (err) {
        await handleMutationFailure(state, { auth, generation }, err, options);
        throw err;
      }
    }

    persistLocalBrowserName(canonicalName);
    state.localBrowserName = canonicalName;
    applyLocalBrowserNameToState(state, canonicalName);
    bumpMutationVersion(state);
    renderDevices(state);
    return canonicalName;
  });
}

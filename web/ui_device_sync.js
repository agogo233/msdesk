// @author kongweiguang
// 账号设备同步、心跳调度与旧会话响应隔离。

import {
  fetchAccountDevices,
  heartbeatDevice,
  projectAccountDevices,
  registerDevice,
  resolveDefaultRelayUrl,
} from "./api.js";
import { LOCAL_BROWSER_KEY } from "./device_projection.js";
import { ensureWasmLoaded } from "./transport.js";
import {
  clearAccountDeviceSnapshot,
  infoMatchesDevice,
  isAuthoritativeLocalBrowserName,
  localBrowserDevice,
  localBrowserDisplayName,
  persistLocalBrowserName,
  renderDevices,
  setSelectedItem,
} from "./ui_devices.js";
import {
  abortSessionRequests,
  currentSessionGeneration,
  ensureSessionAbortController,
  expireCurrentAuth,
  getMutationVersion,
  isAbortError,
  isCurrentAuthGeneration,
  isNotFoundError,
  isSessionRequestCurrent,
  isUnauthorizedError,
  renderAccountSession,
  stopAccountSyncTimer,
} from "./ui_device_session.js";

export {
  advanceAuthGeneration,
  isCurrentAuthGeneration,
  stopAccountSyncTimer,
} from "./ui_device_session.js";
export { localBrowserDisplayName } from "./ui_devices.js";

const $ = (id) => (typeof document !== "undefined" ? document.getElementById(id) : null);

/** 每 30 秒刷新完整设备快照并续期浏览器主控心跳；请求入口共用 syncInFlight 串行化。 */
function ensureAccountSyncTimer(state, showToast) {
  if (state.accountSyncTimer !== null && state.accountSyncTimer !== undefined) return;
  const timer = setInterval(() => {
    if (!state.auth?.token) return;
    void syncAccountAndDevices(state, showToast, true, { heartbeat: true });
  }, 30_000);
  timer?.unref?.();
  state.accountSyncTimer = timer;
}

/**
 * 从 register/heartbeat/list 响应中提取权威本机名称并写入本地缓存；
 * 仅更新本地显示缓存与内存条目，绝不反向发起 PATCH，避免写回循环。
 */
function applyAuthoritativeLocalName(state, record) {
  if (!record || typeof record !== "object") return false;
  const rawName = typeof record.name === "string" ? record.name.trim() : "";
  if (!isAuthoritativeLocalBrowserName(rawName)) return false;
  const saved = persistLocalBrowserName(rawName);
  state.localBrowserName = saved;
  if (Array.isArray(state.moreDevices)) {
    state.moreDevices = state.moreDevices.map((device) => {
      if (!device || typeof device !== "object") return device;
      const isLocal = Boolean(device.is_local) || device.local_key === LOCAL_BROWSER_KEY;
      return isLocal ? { ...device, name: saved } : device;
    });
  }
  return true;
}

/** 在完整设备快照中查找匹配本机 EndpointId 的权威记录。 */
function findLocalRecordInList(devices, endpointId) {
  const key = String(endpointId ?? "").trim().toLowerCase();
  if (!key || !Array.isArray(devices)) return null;
  return (
    devices.find(
      (device) =>
        device &&
        typeof device === "object" &&
        String(device.endpoint_id ?? "").trim().toLowerCase() === key
    ) || null
  );
}

/**
 * 通过捕获的账号代次执行一次完整设备同步；每个网络等待点后都先验证会话仍有效。
 * 心跳 404 时自动重新注册一次主控节点；列表提交前同时核对会话代次与 mutationVersion。
 */
async function runAccountDeviceSync(state, showToast, quiet, expectedGeneration, auth, heartbeat) {
  const serverUrl = auth.serverUrl || state.settings?.serverUrl || "";
  const relayUrl = resolveDefaultRelayUrl(serverUrl, state.settings?.relayUrl || "");
  const syncWarnings = [];
  const controller = ensureSessionAbortController(state);
  const signal = controller.signal;
  const stillCurrent = () =>
    isSessionRequestCurrent(state, expectedGeneration, auth) && !signal.aborted;

  try {
    let endpointId = String(state.localEndpointId || "").trim();
    const updateLocalEndpointDisplay = () => {
      const display = $("local-ep-display");
      if (display) display.value = endpointId;
    };
    const resolveLocalEndpointId = async () => {
      if (endpointId) return endpointId;
      const wasm = await ensureWasmLoaded();
      if (!stillCurrent()) return "";
      const identity = wasm.get_or_create_browser_identity();
      endpointId = String(identity?.endpoint_id || "").trim();
      if (!endpointId) return "";
      state.localEndpointId = endpointId;
      updateLocalEndpointDisplay();
      return endpointId;
    };

    if (heartbeat) {
      endpointId = await resolveLocalEndpointId();
      if (!stillCurrent() || !endpointId) return;
      try {
        const reqMutationVersion = getMutationVersion(state);
        const record = await heartbeatDevice(serverUrl, auth.token, endpointId, relayUrl, { signal });
        if (!stillCurrent()) return;
        if (getMutationVersion(state) === reqMutationVersion) {
          applyAuthoritativeLocalName(state, record);
        }
      } catch (err) {
        if (isAbortError(err)) return;
        if (isUnauthorizedError(err)) throw err;
        if (isNotFoundError(err)) {
          const reqMutationVersion = getMutationVersion(state);
          try {
            const record = await registerDevice(
              serverUrl,
              auth.token,
              endpointId,
              localBrowserDisplayName(),
              relayUrl,
              { signal }
            );
            if (!stillCurrent()) return;
            if (getMutationVersion(state) === reqMutationVersion) {
              applyAuthoritativeLocalName(state, record);
            }
          } catch (regErr) {
            if (isAbortError(regErr)) return;
            if (isUnauthorizedError(regErr)) throw regErr;
            syncWarnings.push(`主控端自动重新注册失败：${regErr?.message || regErr}`);
          }
        } else {
          syncWarnings.push(`主控心跳未续期：${err?.message || err}`);
        }
      }
      if (!stillCurrent()) return;
    } else {
      endpointId = await resolveLocalEndpointId();
      if (!stillCurrent()) return;
      try {
        const reqMutationVersion = getMutationVersion(state);
        const record = await registerDevice(
          serverUrl,
          auth.token,
          endpointId,
          localBrowserDisplayName(),
          relayUrl,
          { signal }
        );
        if (!stillCurrent()) return;
        if (getMutationVersion(state) === reqMutationVersion) {
          applyAuthoritativeLocalName(state, record);
        }
      } catch (err) {
        if (isAbortError(err)) return;
        if (isUnauthorizedError(err)) throw err;
        syncWarnings.push(`浏览器主控注册失败：${err?.message || err}`);
      }
      if (!stillCurrent()) return;
    }

    const requestMutationVersion = getMutationVersion(state);
    const response = await fetchAccountDevices(serverUrl, auth.token, { signal });
    if (!stillCurrent()) return;
    if (getMutationVersion(state) !== requestMutationVersion) {
      // 在途 GET 发起后已有 PATCH/DELETE 提交，丢弃旧快照避免回滚新状态。
      return;
    }

    const matchingLocal = findLocalRecordInList(response.devices, endpointId);
    if (matchingLocal) applyAuthoritativeLocalName(state, matchingLocal);

    const previousMore = Array.isArray(state.moreDevices) ? state.moreDevices.slice() : [];
    const snapshot = projectAccountDevices(response.devices, {
      localEndpointId: endpointId,
      localName: localBrowserDisplayName(),
      localOs: localBrowserDevice(state).os,
    });
    state.devices = snapshot.devices;
    state.moreDevices = snapshot.moreDevices;

    if (state.selectedItem?.kind === "host") {
      const selectedEndpointId = String(state.selectedItem.endpointId ?? "").toLowerCase();
      if (
        !state.devices.some(
          (device) => String(device.endpoint_id ?? "").toLowerCase() === selectedEndpointId
        )
      ) {
        setSelectedItem(state, null);
      }
    } else if (state.selectedItem?.kind === "info") {
      let remains = state.moreDevices.some((device) => infoMatchesDevice(state.selectedItem, device));
      if (!remains) {
        const previousMatch = previousMore.find((device) => infoMatchesDevice(state.selectedItem, device));
        if (previousMatch?.is_local) {
          const local = state.moreDevices.find((device) => device?.is_local);
          setSelectedItem(state, {
            kind: "info",
            key: LOCAL_BROWSER_KEY,
            endpointId: local?.endpoint_id || endpointId,
          });
          remains = true;
        }
      }
      if (!remains) setSelectedItem(state, null);
    } else if (state.devices.length) {
      setSelectedItem(state, {
        kind: "host",
        endpointId: String(state.devices[0].endpoint_id ?? ""),
      });
    }

    renderDevices(state);
    if (!quiet) {
      const warning = syncWarnings.length ? `；${syncWarnings.join("；")}` : "";
      if (typeof showToast === "function") showToast(`已同步 ${state.devices.length} 台设备${warning}`);
    }
  } catch (err) {
    if (isAbortError(err)) return;
    if (!isCurrentAuthGeneration(state, expectedGeneration)) return;
    if (isUnauthorizedError(err)) {
      expireCurrentAuth(state, expectedGeneration, auth, showToast);
    } else if (!quiet && typeof showToast === "function") {
      showToast(`同步失败：${err?.message || err}`);
    }
  }
}

/**
 * 同步账号设备快照并按账号代次串行化；同代次定时/前台/手动入口共享 in-flight 请求，
 * 旧账号请求被中止后不阻塞新账号立即发起自己的同步。
 */
export function syncAccountAndDevices(
  state,
  showToast,
  quiet = false,
  { heartbeat = false, expectedGeneration, forceRefresh = false } = {}
) {
  const generation = expectedGeneration ?? currentSessionGeneration(state);
  if (!isCurrentAuthGeneration(state, generation)) return Promise.resolve();
  if (!state.auth?.token) {
    stopAccountSyncTimer(state);
    abortSessionRequests(state);
    renderAccountSession(state);
    clearAccountDeviceSnapshot(state);
    return Promise.resolve();
  }

  const auth = state.auth;
  renderAccountSession(state);

  const inFlight = state.syncInFlight;
  if (inFlight && inFlight.generation === generation) {
    if (heartbeat || forceRefresh) inFlight.refreshAfter = true;
    return inFlight.promise;
  }

  ensureAccountSyncTimer(state, showToast);
  const flight = { generation, promise: null, refreshAfter: false };
  state.syncInFlight = flight;
  flight.promise = runAccountDeviceSync(state, showToast, quiet, generation, auth, heartbeat).finally(() => {
    if (state.syncInFlight === flight) state.syncInFlight = null;
    if (flight.refreshAfter && isCurrentAuthGeneration(state, generation) && state.auth?.token) {
      void syncAccountAndDevices(state, showToast, true, {
        heartbeat: true,
        expectedGeneration: generation,
      });
    }
  });
  return flight.promise;
}

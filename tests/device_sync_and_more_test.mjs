// @author kongweiguang
// 账号设备快照投影与并发代次回归测试：锁定严格解析、主控分类和本机优先展示约定。

import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import test from "node:test";

import {
  advanceAuthGeneration,
  configureHostWol,
  deleteHostDevice,
  isCurrentAuthGeneration,
  renameHostDevice,
  renameLocalBrowserDevice,
  resetAccountSessionUi,
  restoreLoggedOutSession,
  stopAccountSyncTimer,
  syncAccountAndDevices,
  toggleFavoriteHostDevice,
  wireTextModePreference,
  wireDeviceSessionButtons,
} from "../web/ui_console.js";
import {
  LOCAL_BROWSER_KEY,
  deleteDevice,
  fetchAccountDevices,
  formatLocalTimestamp,
  heartbeatDevice,
  logoutAccount,
  loadServerSettings,
  patchDevice,
  projectAccountDevices,
  registerDevice,
} from "../web/api.js";
import {
  isMoreDeviceSelected,
  localBrowserDisplayName,
  persistLocalBrowserName,
  readPersistedLocalBrowserName,
  renderDevices,
  switchConsoleView,
} from "../web/ui_devices.js";

// 测试环境没有编译产物：用同步模块钩子把 WASM 胶水替换为可切换行为的桩，
// 继续走真实的 ensureWasmLoaded 懒加载路径以覆盖登录态身份初始化分支。
const wasmStubSource = `
export default async function init() {}
export function get_or_create_browser_identity() {
  const behavior = globalThis.__nndeskWasmIdentityBehavior;
  if (!behavior) throw new Error("test wasm behavior not configured");
  if (behavior.throwError) throw new Error(behavior.throwError);
  return behavior.identity;
}
`;
const wasmStubUrl = `data:text/javascript;base64,${Buffer.from(wasmStubSource).toString("base64")}`;
registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier.startsWith("./pkg/nndesk_web.js")) {
      return { url: wasmStubUrl, shortCircuit: true };
    }
    return nextResolve(specifier, context);
  },
});

/** 临时配置 WASM 身份桩行为并在用例结束后恢复全局状态。 */
async function withWasmIdentityBehavior(behavior, run) {
  const previous = globalThis.__nndeskWasmIdentityBehavior;
  globalThis.__nndeskWasmIdentityBehavior = behavior;
  try {
    await run();
  } finally {
    if (previous === undefined) delete globalThis.__nndeskWasmIdentityBehavior;
    else globalThis.__nndeskWasmIdentityBehavior = previous;
  }
}

/** 构造最小 JSON Response 替身，让请求契约测试不依赖真实服务器。 */
function jsonResponse(body, status = 200) {
  return {
    ok: status >= 200 && status < 300,
    status,
    headers: { get: () => null },
    json: async () => body,
  };
}

/** 临时替换 fetch 并在测试结束时恢复，避免跨用例污染全局网络接口。 */
async function withFetch(handler, run) {
  const previous = globalThis.fetch;
  globalThis.fetch = handler;
  try {
    await run();
  } finally {
    globalThis.fetch = previous;
  }
}

test("fetchAccountDevices 对缺失或错误 devices 结构直接报错", async () => {
  for (const body of [{}, { devices: null }, { devices: {} }, { devices: "" }]) {
    await withFetch(async () => jsonResponse(body), async () => {
      await assert.rejects(
        () => fetchAccountDevices("https://desk.example", "token-a"),
        (error) => error instanceof Error && error.message === "服务器返回的设备列表格式无效"
      );
    });
  }
});

test("fetchAccountDevices 接受空快照并请求包含 controller 的完整列表", async () => {
  let requestedUrl = "";
  const payload = { devices: [], controller_endpoint_ids: ["controller-a"] };
  await withFetch(async (url) => {
    requestedUrl = url;
    return jsonResponse(payload);
  }, async () => {
    const result = await fetchAccountDevices("https://desk.example/", "token-a");
    assert.deepEqual(result, payload);
    assert.match(requestedUrl, /\/api\/v1\/devices\?include_controllers=true$/);
  });
});

test("projectAccountDevices 严格拒绝非数组快照", () => {
  assert.throws(
    () => projectAccountDevices({ devices: [] }),
    (error) => error instanceof Error && error.message === "服务器返回的设备列表格式无效"
  );
});

test("projectAccountDevices 在没有远端主机时仍把本机浏览器放在第一行", () => {
  const result = projectAccountDevices([], {
    localEndpointId: "LOCAL-EP",
    localName: "nnDesk Web (Chrome·Win)",
    localOs: "windows",
  });
  assert.deepEqual(result.devices, []);
  assert.equal(result.moreDevices.length, 1);
  assert.deepEqual(result.moreDevices[0], {
    endpoint_id: "LOCAL-EP",
    name: "nnDesk Web (Chrome·Win)",
    os: "windows",
    client_kind: "web",
    role: "controller",
    is_local: true,
    local_key: LOCAL_BROWSER_KEY,
    online: true,
    last_seen_at: null,
    kind_label: "本机 · 浏览器主控端",
  });
});

test("projectAccountDevices 屏蔽所有桌面与未知主控，仅保留本机、手机和浏览器主控", () => {
  const result = projectAccountDevices(
    [
      { endpoint_id: "Host-A", name: "工作站", os: "windows", role: "host", online: true },
      {
        endpoint_id: "desktop-controller",
        name: "桌面控制器",
        os: "windows",
        role: "controller",
        client_kind: "desktop",
        host_endpoint_id: "hOsT-a",
      },
      {
        endpoint_id: "legacy-desktop-controller",
        name: "DESKTOP-L9FG31V",
        os: "windows",
        role: "controller",
        online: false,
      },
      {
        endpoint_id: "mobile-controller",
        name: "随身手机",
        os: "android",
        role: "controller",
        client_kind: "mobile",
        online: true,
      },
      {
        endpoint_id: "browser-controller",
        name: "浏览器主控",
        os: "windows",
        role: "controller",
        client_kind: "web",
        online: true,
        controller_endpoint_ids: ["trusted-host"],
      },
      {
        endpoint_id: "unknown-controller",
        name: "未知控制端",
        os: "unknown",
        role: "controller",
        online: false,
      },
    ],
    { localEndpointId: "local-browser", localOs: "macos" }
  );

  assert.deepEqual(result.devices.map((device) => device.endpoint_id), ["Host-A"]);
  assert.deepEqual(
    result.moreDevices.map((device) => device.endpoint_id),
    ["local-browser", "mobile-controller", "browser-controller"]
  );
  assert.equal(result.moreDevices[1].kind_label, "手机主控端");
  assert.equal(result.moreDevices[2].kind_label, "浏览器主控端");
  assert.deepEqual(result.moreDevices[2].controller_endpoint_ids, ["trusted-host"]);
});

test("projectAccountDevices 按 client_kind 优先区分 Windows 浏览器主控端", () => {
  const { moreDevices } = projectAccountDevices(
    [{ endpoint_id: "web-win", name: "Web on Windows", os: "windows", role: "controller", client_kind: "web" }],
    { localEndpointId: "local" }
  );
  assert.equal(moreDevices[1].kind_label, "浏览器主控端");
});

test("projectAccountDevices 折叠绑定云主机或本机的网页与手机主控", () => {
  const { devices, moreDevices } = projectAccountDevices(
    [
      { endpoint_id: " Cloud-HOST ", role: "host", os: "windows" },
      { endpoint_id: "cloud-web", role: "controller", client_kind: " WeB ", os: "windows", host_endpoint_id: " cLoUd-hOsT " },
      { endpoint_id: "cloud-mobile", role: "controller", client_kind: "mobile", os: "android", host_endpoint_id: "cloud-host" },
      { endpoint_id: "local-web", role: "controller", client_kind: "web", os: "windows", host_endpoint_id: " local-ep " },
      { endpoint_id: "local-mobile", role: "controller", client_kind: "mobile", os: "ios", host_endpoint_id: "LOCAL-EP" },
      { endpoint_id: "unpaired-web", role: "controller", client_kind: "web", os: "windows", host_endpoint_id: " " },
      { endpoint_id: "unpaired-mobile", role: "controller", client_kind: "mobile", os: "android" },
      { endpoint_id: "other-host-web", role: "controller", client_kind: "web", os: "windows", host_endpoint_id: "other-host" },
    ],
    { localEndpointId: " LoCaL-Ep " }
  );
  assert.deepEqual(devices.map((device) => device.endpoint_id), [" Cloud-HOST "]);
  assert.deepEqual(
    moreDevices.map((device) => device.endpoint_id).sort(),
    [" LoCaL-Ep ", "other-host-web", "unpaired-mobile", "unpaired-web"].sort()
  );

  const withoutLocalId = projectAccountDevices(
    [{ endpoint_id: "unpaired", role: "controller", client_kind: "web", host_endpoint_id: " " }],
    { localEndpointId: " " }
  );
  assert.deepEqual(withoutLocalId.moreDevices.map((device) => device.endpoint_id), [" ", "unpaired"]);
});

test("projectAccountDevices 对旧版 os=web 与显式网页主控使用相同排序级别", () => {
  for (const [legacyName, explicitName, expected] of [
    ["Alpha", "Zulu", ["legacy", "explicit"]],
    ["Zulu", "Alpha", ["explicit", "legacy"]],
  ]) {
    const { moreDevices } = projectAccountDevices([
      { endpoint_id: "legacy", name: legacyName, role: "controller", os: " WeB ", online: true },
      { endpoint_id: "explicit", name: explicitName, role: "controller", client_kind: " WeB ", os: " WiNdOwS ", online: true },
    ]);
    assert.deepEqual(moreDevices.slice(1).map((device) => device.endpoint_id), expected);
    assert.deepEqual(moreDevices.slice(1).map((device) => device.kind_label), ["浏览器主控端", "浏览器主控端"]);
  }
});

test("projectAccountDevices 按桌面端优先级处理冲突的主控类型与平台", () => {
  const { moreDevices } = projectAccountDevices([
    { endpoint_id: "web-windows", name: "Beta", role: "controller", client_kind: " WeB ", os: " WiNdOwS ", online: true },
    { endpoint_id: "desktop-android", name: "Zulu", role: "controller", client_kind: " DeSkToP ", os: " AnDrOiD ", online: true },
    { endpoint_id: "mobile-web", name: "Alpha", role: "controller", client_kind: " MoBiLe ", os: " WeB ", online: true },
    { endpoint_id: "web-android", name: "Gamma", role: "controller", client_kind: " WeB ", os: " AnDrOiD ", online: true },
    { endpoint_id: "offline-mobile", name: "Offline", role: "controller", client_kind: "mobile", os: "ios", online: false },
  ]);
  assert.deepEqual(
    moreDevices.slice(1).map((device) => [device.endpoint_id, device.kind_label]),
    [
      ["desktop-android", "手机主控端"],
      ["mobile-web", "浏览器主控端"],
      ["web-windows", "浏览器主控端"],
      ["web-android", "手机浏览器"],
      ["offline-mobile", "手机主控端"],
    ]
  );
});

test("projectAccountDevices 忽略大小写重复的本机 controller", () => {
  const { moreDevices } = projectAccountDevices(
    [
      { endpoint_id: "LOCAL-EP", role: "controller", client_kind: "web", name: "重复本机" },
      { endpoint_id: "local-ep", role: "controller", client_kind: "web", name: "重复本机二" },
      { endpoint_id: "other", role: "controller", client_kind: "mobile", os: "ios", name: "其他控制器" },
      { endpoint_id: "OTHER", role: "controller", client_kind: "mobile", os: "ios", name: "重复其他控制器" },
    ],
    { localEndpointId: "local-ep", localOs: "windows" }
  );
  assert.deepEqual(moreDevices.map((device) => device.endpoint_id), ["local-ep", "other"]);
  assert.equal(moreDevices[1].name, "其他控制器");
});

test("registerDevice 在请求体中声明 client_kind 为 web", async () => {
  let requestBody;
  const previousNavigator = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    value: { userAgent: "Mozilla/5.0 (Windows NT 10.0) Chrome/123.0" },
  });
  try {
    await withFetch(async (_url, init) => {
      requestBody = JSON.parse(init.body);
      return jsonResponse({ status: "ok" });
    }, async () => {
      await registerDevice("https://desk.example", "token-a", "browser-ep", "Chrome", "https://desk.example/relay");
    });
  } finally {
    if (previousNavigator) Object.defineProperty(globalThis, "navigator", previousNavigator);
    else delete globalThis.navigator;
  }
  assert.equal(requestBody.role, "controller");
  assert.equal(requestBody.client_kind, "web");
});

test("迟到的旧账号登出响应不会清除随后登录的新会话", async () => {
  const storage = new Map();
  const previousStorage = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      getItem: (key) => storage.get(key) ?? null,
      setItem: (key, value) => storage.set(key, String(value)),
      removeItem: (key) => storage.delete(key),
    },
  });
  let finishDeviceUnlink;
  let markDeviceUnlinkStarted;
  const deviceUnlinkStarted = new Promise((resolve) => { markDeviceUnlinkStarted = resolve; });
  await withFetch((url) => {
    if (url.endsWith("/api/v1/devices/old-browser")) {
      markDeviceUnlinkStarted();
      return new Promise((resolve) => { finishDeviceUnlink = resolve; });
    }
    return Promise.resolve(jsonResponse({ status: "ok" }));
  }, async () => {
    try {
      const logout = logoutAccount("https://desk.example", "token-a", "old-browser");
      // 等存储锁清理完成且 DELETE 已发起，再模拟新登录，保持原有在途竞态语义。
      await deviceUnlinkStarted;
      storage.set("nndesk_web_auth_session_v1", JSON.stringify({ token: "token-b" }));
      storage.set("nndesk_web_ed25519_sk_v1", "new-browser-key");
      finishDeviceUnlink(jsonResponse({ status: "ok" }));
      await logout;
      assert.equal(JSON.parse(storage.get("nndesk_web_auth_session_v1")).token, "token-b");
      assert.equal(storage.get("nndesk_web_ed25519_sk_v1"), "new-browser-key");
    } finally {
      if (previousStorage) Object.defineProperty(globalThis, "localStorage", previousStorage);
      else delete globalThis.localStorage;
    }
  });
});

test("账号会话代次递增后拒绝旧响应", () => {
  const state = { sessionGeneration: 8 };
  assert.equal(isCurrentAuthGeneration(state, 8), true);
  assert.equal(advanceAuthGeneration(state), 9);
  assert.equal(isCurrentAuthGeneration(state, 8), false);
  assert.equal(isCurrentAuthGeneration(state, 9), true);
});

/** 安装最小内存 localStorage 替身并在用例结束后恢复全局状态。 */
async function withLocalStorage(run) {
  const storage = new Map();
  const previous = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      getItem: (key) => storage.get(key) ?? null,
      setItem: (key, value) => storage.set(key, String(value)),
      removeItem: (key) => storage.delete(key),
      clear: () => storage.clear(),
    },
  });
  try {
    await run(storage);
  } finally {
    if (previous) Object.defineProperty(globalThis, "localStorage", previous);
    else delete globalThis.localStorage;
  }
}

function makeSyncState(overrides = {}) {
  return {
    settings: { serverUrl: "https://desk.example", relayUrl: "" },
    auth: { token: "token-a", serverUrl: "https://desk.example", user: { username: "alice" } },
    sessionGeneration: 0,
    mutationVersion: 0,
    devices: [],
    moreDevices: [],
    selectedItem: null,
    localEndpointId: "local-ep",
    activeConsoleView: "devices",
    lastMainView: "assist",
    devicesCollapsed: false,
    moreCollapsed: true,
    accountSyncTimer: null,
    syncInFlight: null,
    ...overrides,
  };
}

function makeHost(overrides = {}) {
  return {
    endpoint_id: "host-1",
    name: "工作室主机",
    os: "windows",
    role: "host",
    favorite: false,
    wol_mac: null,
    wol_broadcast: null,
    wol_port: null,
    host_endpoint_id: null,
    client_kind: null,
    online: true,
    relay_url: "https://desk.example/relay",
    direct_addrs: [],
    last_seen_at: "2025-03-04T05:06:07Z",
    ...overrides,
  };
}

test("patchDevice 严格保留 WoL 三态编码且 deleteDevice 对任意非 2xx 报错", async () => {
  let request = null;
  await withFetch(async (url, init) => {
    request = { url, init };
    return jsonResponse(makeHost({ endpoint_id: "e/1", name: "ok" }));
  }, async () => {
    const result = await patchDevice(
      "https://desk.example/",
      "token-a",
      "e/1",
      {
        name: "新名称",
        favorite: undefined,
        wol_mac: null,
        wol_broadcast: "255.255.255.255",
        wol_port: 9,
      },
      { signal: new AbortController().signal }
    );
    assert.equal(result.name, "ok");
  });
  assert.match(request.url, /\/api\/v1\/devices\/e%2F1$/);
  assert.equal(request.init.method, "PATCH");
  assert.ok(request.init.signal instanceof AbortSignal);
  assert.deepEqual(JSON.parse(request.init.body), {
    name: "新名称",
    wol_mac: null,
    wol_broadcast: "255.255.255.255",
    wol_port: 9,
  });
  assert.equal(Object.prototype.hasOwnProperty.call(JSON.parse(request.init.body), "favorite"), false);

  let deleteRequest = null;
  await withFetch(async (url, init) => {
    deleteRequest = { url, init };
    return jsonResponse({ status: "ok" });
  }, async () => {
    await deleteDevice("https://desk.example", "token-a", "e/1");
  });
  assert.equal(deleteRequest.init.method, "DELETE");
  assert.match(deleteRequest.url, /\/api\/v1\/devices\/e%2F1$/);

  for (const status of [404, 400, 500]) {
    await withFetch(async () =>
      jsonResponse({ error: { code: status === 404 ? "not_found" : "bad_request", message: "失败" } }, status), async () => {
      await assert.rejects(
        () => deleteDevice("https://desk.example", "token-a", "e/1"),
        (error) => error.status === status
      );
    });
  }
});

test("patchDevice 外部取消保持可区分的 AbortError", async () => {
  const controller = new AbortController();
  await withFetch((_url, init) =>
    new Promise((_resolve, reject) => {
      init.signal.addEventListener("abort", () => {
        const err = new Error("aborted");
        err.name = "AbortError";
        reject(err);
      });
    }), async () => {
    const pending = patchDevice("https://desk.example", "token-a", "e/1", { name: "x" }, {
      signal: controller.signal,
    });
    await new Promise((resolve) => setTimeout(resolve, 0));
    controller.abort();
    await assert.rejects(pending, (error) => error.name === "AbortError" && error.aborted === true);
  });
});

test("registerDevice 与 heartbeatDevice 返回解析记录且对旧版空响应回退 null", async () => {
  await withFetch(async () => jsonResponse({}), async () => {
    assert.equal(
      await registerDevice("https://desk.example", "token-a", "local-ep", "Chrome", ""),
      null
    );
    assert.equal(await heartbeatDevice("https://desk.example", "token-a", "local-ep", ""), null);
  });
  await withFetch(async () => jsonResponse({ endpoint_id: "local-ep", name: "服务端名称" }), async () => {
    const registered = await registerDevice(
      "https://desk.example",
      "token-a",
      "local-ep",
      "Chrome",
      ""
    );
    assert.equal(registered.name, "服务端名称");
    const heartbeat = await heartbeatDevice("https://desk.example", "token-a", "local-ep", "");
    assert.equal(heartbeat.name, "服务端名称");
  });
});

test("主机变更函数严格服务端优先且失败不改本地状态", async () => {
  const state = makeSyncState({ devices: [makeHost()] });
  const originalVersion = state.mutationVersion;
  const failures = [
    () => renameHostDevice(state, "host-1", "新名字"),
    () => toggleFavoriteHostDevice(state, "host-1"),
    () =>
      configureHostWol(state, "host-1", {
        wol_mac: "AA:BB:CC:DD:EE:FF",
        wol_broadcast: "255.255.255.255",
        wol_port: 9,
      }),
    () => deleteHostDevice(state, "host-1"),
  ];
  for (const invoke of failures) {
    await withFetch(async () =>
      jsonResponse({ error: { code: "server_error", message: "服务端失败" } }, 500), async () => {
      await assert.rejects(invoke, /服务端失败/);
    });
    assert.equal(state.devices.length, 1);
    assert.equal(state.devices[0].name, "工作室主机");
    assert.equal(state.devices[0].favorite, false);
    assert.equal(state.devices[0].wol_mac, null);
    assert.equal(state.mutationVersion, originalVersion);
  }
  await withFetch(async () =>
    jsonResponse({ error: { code: "not_found", message: "设备已不存在" } }, 404), async () => {
    await assert.rejects(() => deleteHostDevice(state, "host-1"), (error) => error.status === 404);
  });
  assert.equal(state.devices.length, 1);
  assert.equal(state.mutationVersion, originalVersion);
});

test("主机变更函数在服务端成功后才提交权威结果", async () => {
  const state = makeSyncState({ devices: [makeHost()] });
  const requests = [];
  await withFetch(async (url, init) => {
    const body = init.body ? JSON.parse(init.body) : null;
    requests.push({ url, method: init.method, body });
    const current = state.devices[0] || makeHost();
    if (init.method === "PATCH") {
      if (body.name) return jsonResponse({ ...current, name: "服务端名称" });
      if (body.favorite !== undefined) return jsonResponse({ ...current, favorite: body.favorite });
      if (Object.prototype.hasOwnProperty.call(body, "wol_mac")) {
        return jsonResponse({ ...current, ...body });
      }
    }
    if (init.method === "DELETE") return jsonResponse({ status: "ok" });
    throw new Error(`unexpected ${init.method} ${url}`);
  }, async () => {
    await renameHostDevice(state, "host-1", "新名字");
    assert.equal(state.devices[0].name, "服务端名称");
    await toggleFavoriteHostDevice(state, "host-1");
    assert.equal(state.devices[0].favorite, true);
    await configureHostWol(state, "host-1", {
      wol_mac: "AA:BB:CC:DD:EE:FF",
      wol_broadcast: "255.255.255.255",
      wol_port: 9,
    });
    assert.equal(state.devices[0].wol_mac, "AA:BB:CC:DD:EE:FF");
    await configureHostWol(state, "host-1", null);
    assert.deepEqual(requests.at(-1).body, {
      wol_mac: null,
      wol_broadcast: null,
      wol_port: null,
    });
    assert.equal(state.devices[0].wol_mac, null);
    await deleteHostDevice(state, "host-1");
    assert.equal(state.devices.length, 0);
  });
  assert.ok(state.mutationVersion >= 5);
});

test("并发收藏与重命名按提交顺序串行执行且不回滚新名称", async () => {
  const state = makeSyncState({
    devices: [makeHost({ name: "old", favorite: false })],
  });
  const requests = [];
  let resolveFavorite;
  let markFavoriteStarted;
  const favoriteStarted = new Promise((resolve) => {
    markFavoriteStarted = resolve;
  });
  await withFetch((url, init) => {
    if (url.endsWith("/api/v1/devices/host-1") && init.method === "PATCH") {
      const body = JSON.parse(init.body);
      if (body.favorite !== undefined) {
        requests.push({ kind: "favorite", body });
        markFavoriteStarted();
        return new Promise((resolve) => {
          resolveFavorite = resolve;
        });
      }
      if (body.name !== undefined) {
        requests.push({ kind: "rename", body, currentFavorite: state.devices[0].favorite });
        return Promise.resolve(
          jsonResponse({ ...state.devices[0], endpoint_id: "host-1", name: "new", favorite: true })
        );
      }
    }
    throw new Error(`unexpected ${init.method} ${url}`);
  }, async () => {
    const favoritePromise = toggleFavoriteHostDevice(state, "host-1");
    const renamePromise = renameHostDevice(state, "host-1", "new");
    await favoriteStarted;
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.equal(requests.length, 1);
    assert.deepEqual(requests[0].body, { favorite: true });
    resolveFavorite(jsonResponse(makeHost({ name: "old", favorite: true })));
    await Promise.all([favoritePromise, renamePromise]);
  });
  assert.deepEqual(requests.map((request) => request.kind), ["favorite", "rename"]);
  assert.deepEqual(requests[1].body, { name: "new" });
  assert.equal(requests[1].currentFavorite, true);
  assert.equal(state.devices[0].name, "new");
  assert.equal(state.devices[0].favorite, true);
});

test("变更请求 401 清理会话与设备快照", async () => {
  const state = makeSyncState({
    devices: [makeHost()],
    selectedItem: { kind: "host", endpointId: "host-1" },
  });
  await withLocalStorage(async () => {
    await withFetch(async () =>
      jsonResponse({ error: { code: "unauthorized", message: "登录已过期" } }, 401), async () => {
      await assert.rejects(
        () => renameHostDevice(state, "host-1", "新名称"),
        (error) => error.status === 401
      );
    });
  });
  assert.equal(state.auth, null);
  assert.deepEqual(state.devices, []);
  assert.deepEqual(state.moreDevices.map((device) => device.is_local), [true]);
  assert.equal(state.selectedItem, null);
});

test("在途 GET 快照不覆盖已提交的 PATCH 且 mutationVersion 递增", async () => {
  const state = makeSyncState({ devices: [makeHost()] });
  let resolveGet;
  let markGetStarted;
  const getStarted = new Promise((resolve) => {
    markGetStarted = resolve;
  });
  try {
    await withLocalStorage(async () => {
      await withFetch((url, init) => {
        if (url.endsWith("/api/v1/devices/register")) {
          return Promise.resolve(
            jsonResponse({ endpoint_id: "local-ep", name: "浏览器", role: "controller", client_kind: "web" })
          );
        }
        if (url.includes("/api/v1/devices?include_controllers=true")) {
          markGetStarted();
          return new Promise((resolve) => {
            resolveGet = resolve;
          });
        }
        if (url.endsWith("/api/v1/devices/host-1") && init.method === "PATCH") {
          const body = JSON.parse(init.body);
          return Promise.resolve(jsonResponse({ ...state.devices[0], name: body.name }));
        }
        throw new Error(`unexpected ${init.method} ${url}`);
      }, async () => {
        const syncPromise = syncAccountAndDevices(state, () => {}, true);
        await getStarted;
        await renameHostDevice(state, "host-1", "已改名");
        assert.equal(state.devices[0].name, "已改名");
        const versionAfterPatch = state.mutationVersion;
        resolveGet(
          jsonResponse({ devices: [makeHost({ name: "旧快照" })], controller_endpoint_ids: [] })
        );
        await syncPromise;
        assert.equal(state.devices[0].name, "已改名");
        assert.equal(state.mutationVersion, versionAfterPatch);
      });
    });
  } finally {
    stopAccountSyncTimer(state);
  }
});

test("旧账号慢请求被中止后不阻塞新账号且旧响应被忽略", async () => {
  const state = makeSyncState();
  let resolveOldGet;
  let markOldGetStarted;
  const oldGetStarted = new Promise((resolve) => {
    markOldGetStarted = resolve;
  });
  try {
    await withLocalStorage(async () => {
      await withFetch((url, init) => {
        const auth = init.headers?.Authorization || "";
        if (url.endsWith("/api/v1/devices/register")) {
          return Promise.resolve(
            jsonResponse({ endpoint_id: "local-ep", name: "浏览器", role: "controller", client_kind: "web" })
          );
        }
        if (url.includes("/api/v1/devices?include_controllers=true")) {
          if (auth === "Bearer token-a") {
            markOldGetStarted();
            return new Promise((resolve) => {
              resolveOldGet = resolve;
            });
          }
          return Promise.resolve(
            jsonResponse({
              devices: [makeHost({ endpoint_id: "host-b", name: "B 主机" })],
              controller_endpoint_ids: [],
            })
          );
        }
        throw new Error(`unexpected ${init.method} ${url}`);
      }, async () => {
        const oldSync = syncAccountAndDevices(state, () => {}, true);
        await oldGetStarted;
        state.auth = {
          token: "token-b",
          serverUrl: "https://desk.example",
          user: { username: "bob" },
        };
        advanceAuthGeneration(state);
        state.devices = [];
        state.selectedItem = null;
        const newSync = syncAccountAndDevices(state, () => {}, true);
        await Promise.race([
          newSync,
          new Promise((_resolve, reject) =>
            setTimeout(() => reject(new Error("新账号同步被旧请求阻塞")), 500)
          ),
        ]);
        assert.equal(state.devices.length, 1);
        assert.equal(state.devices[0].name, "B 主机");
        resolveOldGet(
          jsonResponse({
            devices: [makeHost({ endpoint_id: "host-a", name: "A 旧主机" })],
            controller_endpoint_ids: [],
          })
        );
        await oldSync;
        assert.equal(state.devices.length, 1);
        assert.equal(state.devices[0].endpoint_id, "host-b");
        assert.equal(state.devices[0].name, "B 主机");
      });
    });
  } finally {
    stopAccountSyncTimer(state);
  }
});

test("心跳 404 自动重新注册一次主控端并刷新设备列表", async () => {
  await withLocalStorage(async () => {
    const state = makeSyncState({ localEndpointId: "local-ep" });
    let heartbeatCalls = 0;
    let registerCalls = 0;
    let listCalls = 0;
    try {
      await withFetch(async (url, init) => {
        if (url.endsWith("/api/v1/devices/heartbeat")) {
          heartbeatCalls += 1;
          assert.equal(JSON.parse(init.body).endpoint_id, "local-ep");
          return jsonResponse({ error: { code: "not_found", message: "主控端不存在" } }, 404);
        }
        if (url.endsWith("/api/v1/devices/register")) {
          registerCalls += 1;
          const body = JSON.parse(init.body);
          assert.equal(body.endpoint_id, "local-ep");
          assert.equal(body.client_kind, "web");
          return jsonResponse({
            endpoint_id: "local-ep",
            name: "注册权威名",
            os: "windows",
            role: "controller",
            client_kind: "web",
            online: true,
            last_seen_at: "2025-03-04T05:06:07Z",
            relay_url: "https://desk.example/relay",
          });
        }
        if (url.includes("/api/v1/devices?include_controllers=true")) {
          listCalls += 1;
          return jsonResponse({
            devices: [
              makeHost(),
              {
                endpoint_id: "local-ep",
                name: "列表权威名",
                os: "windows",
                role: "controller",
                client_kind: "web",
                online: false,
                last_seen_at: "2025-03-04T06:07:08Z",
                relay_url: "https://desk.example/relay2",
              },
            ],
            controller_endpoint_ids: ["local-ep"],
          });
        }
        throw new Error(`unexpected ${init.method} ${url}`);
      }, async () => {
        await syncAccountAndDevices(state, () => {}, true, { heartbeat: true });
      });
      assert.equal(heartbeatCalls, 1);
      assert.equal(registerCalls, 1);
      assert.equal(listCalls, 1);
      assert.equal(state.devices.length, 1);
      assert.equal(state.moreDevices[0].name, "列表权威名");
      assert.equal(state.moreDevices[0].last_seen_at, "2025-03-04T06:07:08Z");
      assert.equal(state.moreDevices[0].relay_url, "https://desk.example/relay2");
      assert.equal(state.moreDevices[0].online, false);
      assert.equal(localBrowserDisplayName(), "列表权威名");
    } finally {
      stopAccountSyncTimer(state);
    }
  });
});

test("服务端本机名称回写本地缓存且占位名不覆盖、不产生反向 PATCH", async () => {
  await withLocalStorage(async () => {
    const state = makeSyncState({ localEndpointId: "local-ep" });
    let patchCalls = 0;
    try {
      await withFetch(async (url, init) => {
        if (init.method === "PATCH") {
          patchCalls += 1;
          throw new Error("不应触发反向 PATCH");
        }
        if (url.endsWith("/api/v1/devices/register")) {
          return jsonResponse({
            endpoint_id: "local-ep",
            name: "我的浏览器",
            role: "controller",
            client_kind: "web",
          });
        }
        if (url.includes("/api/v1/devices?include_controllers=true")) {
          return jsonResponse({
            devices: [
              {
                endpoint_id: "local-ep",
                name: "当前浏览器",
                role: "controller",
                client_kind: "web",
              },
            ],
            controller_endpoint_ids: ["local-ep"],
          });
        }
        throw new Error(`unexpected ${init.method} ${url}`);
      }, async () => {
        await syncAccountAndDevices(state, () => {}, true);
      });
      assert.equal(patchCalls, 0);
      assert.equal(localBrowserDisplayName(), "我的浏览器");

      await withFetch(async (url, init) => {
        if (init.method === "PATCH") {
          patchCalls += 1;
          throw new Error("不应触发反向 PATCH");
        }
        if (url.endsWith("/api/v1/devices/register")) {
          return jsonResponse({
            endpoint_id: "local-ep",
            name: "当前浏览器",
            role: "controller",
            client_kind: "web",
          });
        }
        if (url.includes("/api/v1/devices?include_controllers=true")) {
          return jsonResponse({ devices: [], controller_endpoint_ids: [] });
        }
        throw new Error(`unexpected ${init.method} ${url}`);
      }, async () => {
        await syncAccountAndDevices(state, () => {}, true);
      });
      assert.equal(patchCalls, 0);
      assert.equal(localBrowserDisplayName(), "我的浏览器");
    } finally {
      stopAccountSyncTimer(state);
    }
  });
});

test("renameLocalBrowserDevice 登录时先 PATCH 并保存权威名称，未登录仅本地保存，失败不回写", async () => {
  await withLocalStorage(async () => {
    const state = makeSyncState({ localEndpointId: "local-ep" });
    let patchUrl = "";
    let patchBody = null;
    await withFetch(async (url, init) => {
      if (init.method === "PATCH") {
        patchUrl = url;
        patchBody = JSON.parse(init.body);
        return jsonResponse(
          makeHost({ endpoint_id: "local-ep", name: "服务端定名", role: "controller", client_kind: "web" })
        );
      }
      throw new Error("unexpected request");
    }, async () => {
      const saved = await renameLocalBrowserDevice(state, " 我的浏览器 ");
      assert.equal(saved, "服务端定名");
    });
    assert.match(patchUrl, /\/api\/v1\/devices\/local-ep$/);
    assert.deepEqual(patchBody, { name: "我的浏览器" });
    assert.equal(localBrowserDisplayName(), "服务端定名");
    assert.equal(state.mutationVersion, 1);

    const signedOut = makeSyncState({ auth: null, localEndpointId: "" });
    let fetchCalled = false;
    await withFetch(async () => {
      fetchCalled = true;
      throw new Error("未登录不应请求服务器");
    }, async () => {
      const saved = await renameLocalBrowserDevice(signedOut, "离线本机名");
      assert.equal(saved, "离线本机名");
    });
    assert.equal(fetchCalled, false);
    assert.equal(localBrowserDisplayName(), "离线本机名");
    assert.equal(signedOut.mutationVersion, 1);

    const failed = makeSyncState({
      localEndpointId: "local-ep",
      mutationVersion: 4,
      moreDevices: [
        {
          endpoint_id: "local-ep",
          name: "旧本机",
          is_local: true,
          local_key: LOCAL_BROWSER_KEY,
          client_kind: "web",
          role: "controller",
          online: true,
        },
      ],
    });
    await withFetch(async () =>
      jsonResponse({ error: { code: "invalid_input", message: "名称不合法" } }, 400), async () => {
      await assert.rejects(() => renameLocalBrowserDevice(failed, "坏名字"), /名称不合法/);
    });
    assert.equal(failed.moreDevices[0].name, "旧本机");
    assert.equal(failed.mutationVersion, 4);
    assert.equal(localBrowserDisplayName(), "离线本机名");
  });
});

test("迟到心跳响应不覆盖已提交的本机浏览器新名称", async () => {
  await withLocalStorage(async () => {
    const state = makeSyncState({ localEndpointId: "local-ep" });
    let resolveHeartbeat;
    let markHeartbeatStarted;
    const heartbeatStarted = new Promise((resolve) => {
      markHeartbeatStarted = resolve;
    });
    let listCalls = 0;
    try {
      await withFetch((url, init) => {
        if (url.endsWith("/api/v1/devices/heartbeat") && init.method === "POST") {
          markHeartbeatStarted();
          return new Promise((resolve) => {
            resolveHeartbeat = resolve;
          });
        }
        if (url.endsWith("/api/v1/devices/local-ep") && init.method === "PATCH") {
          return Promise.resolve(
            jsonResponse(
              makeHost({ endpoint_id: "local-ep", name: "Browser2", role: "controller", client_kind: "web" })
            )
          );
        }
        if (url.includes("/api/v1/devices?include_controllers=true")) {
          listCalls += 1;
          return Promise.resolve(
            jsonResponse({ error: { code: "server_error", message: "列表同步失败" } }, 500)
          );
        }
        throw new Error(`unexpected ${init.method} ${url}`);
      }, async () => {
        const syncPromise = syncAccountAndDevices(state, () => {}, true, { heartbeat: true });
        await heartbeatStarted;
        const saved = await renameLocalBrowserDevice(state, "Browser2");
        assert.equal(saved, "Browser2");
        assert.equal(localBrowserDisplayName(), "Browser2");
        resolveHeartbeat(
          jsonResponse({ endpoint_id: "local-ep", name: "Browser1", role: "controller", client_kind: "web" })
        );
        await syncPromise;
      });
      assert.equal(listCalls, 1);
      assert.equal(localBrowserDisplayName(), "Browser2");
      assert.equal(state.moreDevices[0].name, "Browser2");
    } finally {
      stopAccountSyncTimer(state);
    }
  });
});

test("已登录且本机 EndpointId 未初始化时先解析 WASM 身份再 PATCH 并保存权威名称", async () => {
  await withLocalStorage(async () => {
    const dom = installFakeDom(["local-ep-display"]);
    try {
      const state = makeSyncState({ localEndpointId: "" });
      const requests = [];
      await withWasmIdentityBehavior({ identity: { endpoint_id: "resolved-local-id" } }, async () => {
        await withFetch(async (url, init) => {
          requests.push({ url, method: init.method, body: JSON.parse(init.body) });
          return jsonResponse(
            makeHost({
              endpoint_id: "resolved-local-id",
              name: "服务端定名",
              role: "controller",
              client_kind: "web",
            })
          );
        }, async () => {
          const saved = await renameLocalBrowserDevice(state, " 新本机名 ");
          assert.equal(saved, "服务端定名");
        });
      });
      assert.equal(requests.length, 1);
      assert.equal(requests[0].method, "PATCH");
      assert.match(requests[0].url, /\/api\/v1\/devices\/resolved-local-id$/);
      assert.deepEqual(requests[0].body, { name: "新本机名" });
      assert.equal(state.localEndpointId, "resolved-local-id");
      assert.equal(dom.elements.get("local-ep-display").value, "resolved-local-id");
      assert.equal(localBrowserDisplayName(), "服务端定名");
      assert.equal(state.mutationVersion, 1);
    } finally {
      dom.restore();
    }
  });
});

test("已登录且 WASM 失败或返回空 EndpointId 时拒绝重命名且不伪装成功", async () => {
  for (const behavior of [
    { throwError: "wasm 身份初始化失败" },
    { identity: { endpoint_id: "" } },
  ]) {
    await withLocalStorage(async () => {
      const state = makeSyncState({
        localEndpointId: "",
        mutationVersion: 3,
        moreDevices: [
          {
            endpoint_id: "",
            name: "旧本机名",
            is_local: true,
            local_key: LOCAL_BROWSER_KEY,
            client_kind: "web",
            role: "controller",
            online: true,
          },
        ],
      });
      persistLocalBrowserName("旧本机名");
      let fetchCalled = false;
      await withWasmIdentityBehavior(behavior, async () => {
        await withFetch(async () => {
          fetchCalled = true;
          throw new Error("不应发起请求");
        }, async () => {
          await assert.rejects(
            () => renameLocalBrowserDevice(state, "新本机名"),
            (error) =>
              error instanceof Error && error.message === "本机节点身份尚未初始化，请稍后重试"
          );
        });
      });
      assert.equal(fetchCalled, false);
      assert.equal(state.localEndpointId, "");
      assert.equal(state.mutationVersion, 3);
      assert.equal(localBrowserDisplayName(), "旧本机名");
      assert.equal(state.moreDevices[0].name, "旧本机名");
      assert.equal(readPersistedLocalBrowserName(), "旧本机名");
    });
  }
});

test("移动浏览器与原生手机主控端分型正确且时间格式化为本地可读文本", () => {
  const { moreDevices } = projectAccountDevices(
    [
      { endpoint_id: "android-web", name: "安卓浏览器", os: "android", role: "controller", client_kind: "web", online: true },
      { endpoint_id: "ios-web", name: "iOS 浏览器", os: "ios", role: "controller", client_kind: "web", online: true },
      { endpoint_id: "ios-app", name: "iOS App", os: "ios", role: "controller", client_kind: "mobile", online: true },
      { endpoint_id: "ios-legacy", name: "旧版手机", os: "ios", role: "controller", online: true },
    ],
    { localEndpointId: "local-browser", localOs: "android" }
  );
  const byId = Object.fromEntries(moreDevices.map((device) => [device.endpoint_id, device]));
  assert.equal(byId["android-web"].kind_label, "手机浏览器");
  assert.equal(byId["ios-web"].kind_label, "手机浏览器");
  assert.equal(byId["ios-app"].kind_label, "手机主控端");
  assert.equal(byId["ios-legacy"].kind_label, "手机主控端");
  assert.equal(byId["local-browser"].kind_label, "本机 · 手机浏览器");

  assert.equal(formatLocalTimestamp(""), "");
  assert.equal(formatLocalTimestamp(null), "");
  assert.equal(formatLocalTimestamp("not-a-date"), "not-a-date");
  const iso = "2025-03-04T05:06:07Z";
  const date = new Date(iso);
  const pad = (value) => String(value).padStart(2, "0");
  assert.equal(
    formatLocalTimestamp(iso),
    `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`
  );
});

test("projectAccountDevices 保留匹配本机的权威名称、最近在线、中继与在线态", () => {
  const { moreDevices } = projectAccountDevices(
    [
      {
        endpoint_id: "local-ep",
        name: "我的主机",
        os: "windows",
        role: "controller",
        client_kind: "web",
        online: false,
        last_seen_at: "2025-03-04T05:06:07Z",
        relay_url: "https://desk.example/relay",
      },
      {
        endpoint_id: "remote-web",
        name: "另一浏览器",
        os: "android",
        role: "controller",
        client_kind: "web",
        online: true,
      },
    ],
    { localEndpointId: "LOCAL-EP", localName: "默认本机", localOs: "windows" }
  );
  assert.equal(moreDevices.length, 2);
  assert.equal(moreDevices[0].is_local, true);
  assert.equal(moreDevices[0].local_key, LOCAL_BROWSER_KEY);
  assert.equal(moreDevices[0].name, "我的主机");
  assert.equal(moreDevices[0].last_seen_at, "2025-03-04T05:06:07Z");
  assert.equal(moreDevices[0].relay_url, "https://desk.example/relay");
  assert.equal(moreDevices[0].online, false);
});

/** 构造最小可点击 DOM 替身，用于验证列表选择高亮与跨视图清除。 */
function createFakeElement(tagName = "div") {
  const classes = new Set();
  let text = "";
  let html = "";
  const element = {
    tagName: String(tagName).toUpperCase(),
    children: [],
    dataset: {},
    attributes: {},
    style: {},
    hidden: false,
    disabled: false,
    title: "",
    value: "",
    type: "",
    onclick: null,
    get className() {
      return [...classes].join(" ");
    },
    set className(value) {
      classes.clear();
      for (const token of String(value || "").split(/\s+/)) {
        if (token) classes.add(token);
      }
    },
    get textContent() {
      return text;
    },
    set textContent(value) {
      text = String(value ?? "");
    },
    get innerHTML() {
      return html;
    },
    set innerHTML(value) {
      html = String(value ?? "");
      if (!html) element.children = [];
    },
    replaceChildren(...nodes) {
      html = "";
      element.children = nodes.map((node) =>
        typeof node === "string" ? { tagName: "#text", textContent: node } : node
      );
    },
    classList: {
      add: (token) => classes.add(token),
      remove: (token) => classes.delete(token),
      contains: (token) => classes.has(token),
      toggle: (token, force) => {
        const next = force === undefined ? !classes.has(token) : Boolean(force);
        if (next) classes.add(token);
        else classes.delete(token);
        return next;
      },
    },
    append(...nodes) {
      element.children.push(...nodes);
    },
    appendChild(node) {
      element.children.push(node);
      return node;
    },
    setAttribute(key, value) {
      element.attributes[key] = String(value);
    },
    removeAttribute(key) {
      delete element.attributes[key];
    },
    getAttribute(key) {
      return element.attributes[key] ?? null;
    },
    addEventListener() {},
    removeEventListener() {},
    focus() {},
    select() {},
    querySelectorAll(selector) {
      const out = [];
      const cls = selector.startsWith(".") ? selector.slice(1) : null;
      const visit = (node) => {
        for (const child of node.children || []) {
          if (cls && child.classList?.contains(cls)) out.push(child);
          visit(child);
        }
      };
      visit(element);
      return out;
    },
  };
  return element;
}

function installFakeDom(ids) {
  const elements = new Map();
  for (const id of ids) elements.set(id, createFakeElement());
  const previousDocument = Object.getOwnPropertyDescriptor(globalThis, "document");
  const previousNavigator = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  Object.defineProperty(globalThis, "document", {
    configurable: true,
    value: {
      getElementById: (id) => elements.get(id) || null,
      createElement: (tag) => createFakeElement(tag),
      createElementNS: (_ns, tag) => createFakeElement(tag),
      querySelectorAll: () => [],
      addEventListener() {},
      removeEventListener() {},
    },
  });
  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    value: { userAgent: "Mozilla/5.0 (Windows NT 10.0) Chrome/123.0" },
  });
  return {
    elements,
    restore() {
      if (previousDocument) Object.defineProperty(globalThis, "document", previousDocument);
      else delete globalThis.document;
      if (previousNavigator) Object.defineProperty(globalThis, "navigator", previousNavigator);
      else delete globalThis.navigator;
    },
  };
}

test("更多设备的侧栏提示包含主控类型并兼容缺失类型", () => {
  const dom = installFakeDom(["sidebar-more-list"]);
  try {
    const { moreDevices } = projectAccountDevices(
      [
        { endpoint_id: "web-win", name: "Windows 浏览器", role: "controller", client_kind: "web", os: "windows" },
        { endpoint_id: "web-phone", name: "手机浏览器", role: "controller", client_kind: "web", os: "android" },
      ],
      { localEndpointId: "local", localName: "本机测试", localOs: "windows" }
    );
    moreDevices.push({ endpoint_id: "legacy", os: "windows" });
    const state = makeSyncState({ localEndpointId: "local", moreDevices });
    renderDevices(state);
    const buttons = dom.elements.get("sidebar-more-list").children;
    const byKey = Object.fromEntries(buttons.map((button) => [button.dataset.selectionKey, button.title]));
    assert.equal(byKey[LOCAL_BROWSER_KEY], "本机测试 · 本机 · 浏览器主控端");
    assert.equal(byKey["web-win"], "Windows 浏览器 · 浏览器主控端");
    assert.equal(byKey["web-phone"], "手机浏览器 · 手机浏览器");
    assert.equal(byKey.legacy, "legacy");
  } finally {
    dom.restore();
  }
});

test("本机浏览器选择跨 EndpointId 初始化保持且切换视图清除更多高亮", async () => {
  await withLocalStorage(async () => {
    const dom = installFakeDom([
      "sidebar-more-list",
      "sidebar-device-list",
      "devices-count",
      "more-devices-count",
      "dev-empty-card",
      "dev-workbench",
      "dev-info-pane",
    ]);
    try {
      const state = makeSyncState({
        auth: { token: "token-a", serverUrl: "https://desk.example" },
        localEndpointId: "",
        activeConsoleView: "devices",
        devices: [],
        moreDevices: [],
        selectedItem: null,
      });
      renderDevices(state);
      const moreList = dom.elements.get("sidebar-more-list");
      assert.equal(moreList.children.length, 1);
      const localButton = moreList.children[0];
      assert.equal(localButton.dataset.selectionKey, LOCAL_BROWSER_KEY);
      localButton.onclick();
      assert.equal(state.selectedItem.kind, "info");
      assert.equal(state.selectedItem.key, LOCAL_BROWSER_KEY);
      assert.equal(moreList.children[0].classList.contains("selected"), true);

      state.localEndpointId = "real-endpoint-id";
      renderDevices(state);
      assert.equal(state.moreDevices[0].endpoint_id, "real-endpoint-id");
      assert.equal(state.moreDevices[0].local_key, LOCAL_BROWSER_KEY);
      assert.equal(state.selectedItem.key, LOCAL_BROWSER_KEY);
      assert.equal(
        dom.elements.get("sidebar-more-list").children[0].classList.contains("selected"),
        true
      );

      state.moreDevices[0] = {
        ...state.moreDevices[0],
        name: "服务端本机名",
        online: false,
        last_seen_at: "2025-03-04T05:06:07Z",
        relay_url: "https://desk.example/relay",
      };
      renderDevices(state);
      assert.equal(state.moreDevices[0].name, "服务端本机名");
      assert.equal(state.moreDevices[0].online, false);
      assert.equal(state.moreDevices[0].last_seen_at, "2025-03-04T05:06:07Z");
      assert.equal(state.moreDevices[0].relay_url, "https://desk.example/relay");

      switchConsoleView(state, "assist");
      assert.equal(state.activeConsoleView, "assist");
      assert.equal(isMoreDeviceSelected(state, state.moreDevices[0]), false);
      assert.equal(
        dom.elements.get("sidebar-more-list").children[0].classList.contains("selected"),
        false
      );
      renderDevices(state);
      assert.equal(
        dom.elements.get("sidebar-more-list").children[0].classList.contains("selected"),
        false
      );
    } finally {
      dom.restore();
    }
  });
});

test("清晰文字初始关闭，快速连接和设备列表共享浏览器上次选择", async () => {
  await withLocalStorage(async (storage) => {
    const dom = installFakeDom(["sidebar-device-list", "dev-workbench", "assist-text-clarity", "dev-text-clarity"]);
    try {
      const quick = dom.elements.get("assist-text-clarity");
      const device = dom.elements.get("dev-text-clarity");
      const open = () => {
        const state = makeSyncState({
          devices: [makeHost(), makeHost({ endpoint_id: "host-2" })],
          settings: loadServerSettings(),
        });
        wireTextModePreference(state);
        return state;
      };
      const state = open();
      assert.equal(quick.checked, false);
      assert.equal(device.checked, false);
      quick.checked = true;
      quick.onchange();
      assert.equal(device.checked, true);
      for (const endpointId of ["host-1", "host-2"]) {
        state.selectedItem = { kind: "host", endpointId };
        renderDevices(state);
        assert.equal(device.checked, true);
      }
      assert.equal(open().settings.textMode, true);
      assert.equal(quick.checked, true);
      device.checked = false;
      device.onchange();
      assert.equal(quick.checked, false);
      assert.equal(open().settings.textMode, false);
      assert.doesNotMatch(JSON.stringify([...storage]), /host-1|host-2|token-a/);
    } finally {
      dom.restore();
    }
  });
});

test("登出和跨账号切换只清除强制中继，保留本浏览器的画质偏好", () => {
  const dom = installFakeDom(["assist-text-clarity", "dev-text-clarity", "assist-force-relay"]);
  try {
    for (const reset of [restoreLoggedOutSession, resetAccountSessionUi]) {
      const state = makeSyncState({ settings: { textMode: true } });
      wireTextModePreference(state);
      dom.elements.get("assist-force-relay").checked = true;
      reset(state);
      assert.equal(dom.elements.get("assist-force-relay").checked, false);
      assert.equal(dom.elements.get("assist-text-clarity").checked, true);
      assert.equal(dom.elements.get("dev-text-clarity").checked, true);
    }
  } finally {
    dom.restore();
  }
});

test("记住画质选择不会重载其他标签的服务器和中继设置", async () => {
  await withLocalStorage(async () => {
    const dom = installFakeDom(["assist-text-clarity", "dev-text-clarity"]);
    try {
      const state = makeSyncState({ settings: { serverUrl: "https://desk.example", relayUrl: "https://relay.example" } });
      const before = Object.freeze(state.settings);
      wireTextModePreference(state);
      const box = dom.elements.get("assist-text-clarity");
      box.checked = true;
      box.onchange();
      assert.deepEqual(state.settings, { ...before, textMode: true });
      assert.equal(loadServerSettings().textMode, true);
    } finally {
      dom.restore();
    }
  });
});

test("文件和仅观看入口也沿用本次文字模式，断开授权后不启动会话", () => {
  const buttons = ["connect", "viewonly", "files", "force-relay"].map(id => "btn-dev-" + id);
  const dom = installFakeDom(["dev-text-clarity", ...buttons]);
  try {
    const state = { auth: { token: "local" } };
    const sessions = [];
    wireDeviceSessionButtons(state, () => makeHost({ online: true }), opts => sessions.push(opts));
    const open = id => dom.elements.get(id).onclick();
    open(buttons[0]);
    dom.elements.get("dev-text-clarity").checked = true;
    buttons.forEach(open);
    assert.deepEqual(sessions.map(s => s.textMode), [false, true, true, true, true]);
    assert.equal(sessions[2].viewOnly, true);
    assert.equal(sessions[3].openFilesAfter, true);
    assert.equal(sessions[4].forceRelay, true);
    state.auth = null;
    open(buttons[0]);
    assert.equal(sessions.length, 5);
  } finally {
    dom.restore();
  }
});

// @author kongweiguang
// 会话回归测试支撑：可延迟 Response、事件化 fake DOM、共享存储与完整 DeviceView/状态工厂。

import { AccountAuthController } from "../../web/auth_form.js";

/** 构造可延迟完成的 Promise，用于断言网络返回前的同步 UI 状态。 */
export function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/**
 * 构造按 lock name 真正串行化的内存 Web Locks 桩，并记录请求数、并发度与完成数。
 * callbacks 可以 awaiting，后续请求必须等待前一回调结束，用于确定性验证锁等待和冲突分支。
 */
export function createMemoryWebLocks({ onRequest = null } = {}) {
  const tails = new Map();
  let active = 0;
  let maxActive = 0;
  let requests = 0;
  let completed = 0;

  const request = (name, callback) => {
    requests += 1;
    onRequest?.({ name, request: requests });
    const previous = tails.get(name) || Promise.resolve();
    const result = previous.catch(() => {}).then(async () => {
      active += 1;
      maxActive = Math.max(maxActive, active);
      try {
        return await callback({ name });
      } finally {
        active -= 1;
        completed += 1;
      }
    });
    const tail = result.then(
      () => {},
      () => {}
    );
    tails.set(name, tail);
    tail.then(() => {
      if (tails.get(name) === tail) tails.delete(name);
    });
    return result;
  };

  return {
    request,
    get active() {
      return active;
    },
    get maxActive() {
      return maxActive;
    },
    get requests() {
      return requests;
    },
    get completed() {
      return completed;
    },
  };
}

/** 注入 locks.request rejected Promise，模拟锁获取被浏览器安全策略拒绝。 */
export function installLockRequestFailure(error) {
  Object.defineProperty(globalThis.navigator, "locks", {
    configurable: true,
    value: { request: () => Promise.reject(error) },
  });
}

/** 注入 navigator.locks getter 异常，模拟受限浏览器连能力探测都无法完成。 */
export function installLockGetterFailure(error) {
  Object.defineProperty(globalThis.navigator, "locks", {
    configurable: true,
    get() {
      throw error;
    },
  });
}

/** 执行异步场景并收集 unhandledRejection，setImmediate 后再返回，确保后台拒绝不会漏检。 */
export async function captureUnhandledRejections(run) {
  const errors = [];
  const listener = (error) => errors.push(error);
  process.on("unhandledRejection", listener);
  try {
    const value = await run();
    await new Promise((resolve) => setImmediate(resolve));
    return { value, errors };
  } finally {
    process.off("unhandledRejection", listener);
  }
}

/** 构造最小 JSON Response 替身。 */
export function jsonResponse(body, status = 200) {
  return {
    ok: status >= 200 && status < 300,
    status,
    headers: { get: () => null },
    json: async () => body,
  };
}

/** 构造网关误返回的 HTTP 200 HTML 响应。 */
export function htmlResponse() {
  return {
    ok: true,
    status: 200,
    headers: { get: () => "text/html" },
    json: async () => {
      throw new SyntaxError("Unexpected token < in JSON");
    },
  };
}

/** 构造无响应体的 204 Response，严格 DELETE 不应再调用 json()。 */
export function noContentResponse() {
  return {
    ok: true,
    status: 204,
    headers: { get: () => null },
    json: async () => {
      throw new Error("204 must not parse JSON");
    },
  };
}

/** 临时替换 fetch 并保证用例失败时也恢复全局网络接口。 */
export async function withFetch(handler, run) {
  const previous = globalThis.fetch;
  globalThis.fetch = handler;
  try {
    return await run();
  } finally {
    globalThis.fetch = previous;
  }
}

/** 构造最小可事件化 DOM 节点，覆盖 class、隐藏态、草稿和监听器。 */
function createFakeElement(tagName = "div") {
  const classes = new Set();
  const listeners = new Map();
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
    addEventListener(type, handler) {
      const handlers = listeners.get(type) || [];
      handlers.push(handler);
      listeners.set(type, handlers);
    },
    removeEventListener(type, handler) {
      listeners.set(type, (listeners.get(type) || []).filter((item) => item !== handler));
    },
    dispatch(type, event = {}) {
      return (listeners.get(type) || []).map((handler) =>
        handler({ target: element, preventDefault() {}, ...event })
      );
    },
    focus() {},
    select() {},
    querySelector() {
      return null;
    },
    querySelectorAll() {
      return [];
    },
  };
  return element;
}

const DOM_IDS = [
  "account-label",
  "account-dot",
  "account-logged-out",
  "account-logged-in",
  "acc-user-title",
  "acc-user-meta",
  "acc-server-url",
  "acc-username",
  "acc-password",
  "acc-invite",
  "acc-error",
  "acc-form-title",
  "btn-acc-submit",
  "btn-acc-toggle-mode",
  "local-ep-display",
  "sidebar-device-list",
  "sidebar-more-list",
  "devices-count",
  "more-devices-count",
  "btn-more-toggle",
  "more-chevron",
  "dev-empty-card",
  "dev-workbench",
  "dev-info-pane",
  "dev-empty-title",
  "dev-empty-desc",
  "btn-dev-empty-action",
  "view-assist",
  "view-devices",
  "view-account",
  "view-settings",
  "btn-nav-account",
  "btn-nav-settings",
  "btn-dev-favorite",
  "btn-dev-rename",
  "modal-device-rename",
  "form-device-rename",
  "input-device-rename",
  "error-device-rename",
  "btn-device-rename-submit",
  "btn-device-rename-cancel",
  "btn-dev-wol",
  "modal-device-wol",
  "form-device-wol",
  "input-device-wol-mac",
  "input-device-wol-broadcast",
  "input-device-wol-port",
  "error-device-wol",
  "btn-device-wol-save",
  "btn-device-wol-clear",
  "btn-device-wol-cancel",
  "btn-dev-delete",
  "modal-device-delete",
  "form-device-delete",
  "delete-device-name",
  "error-device-delete",
  "btn-device-delete-confirm",
  "btn-device-delete-cancel",
  "form-local-browser-name",
  "set-local-browser-name",
  "btn-save-local-browser-name",
  "set-local-browser-name-feedback",
];

/** 安装独立 fake DOM、window 和共享内存 localStorage，并返回完整恢复函数。 */
export function installHarness() {
  const elements = new Map(DOM_IDS.map((id) => [id, createFakeElement()]));
  const storage = new Map();
  const windowListeners = new Map();
  const localStorage = {
    getItem: (key) => storage.get(key) ?? null,
    setItem: (key, value) => storage.set(key, String(value)),
    removeItem: (key) => storage.delete(key),
    clear: () => storage.clear(),
  };
  const documentListeners = new Map();
  const fakeDocument = {
    activeElement: null,
    visibilityState: "visible",
    getElementById: (id) => elements.get(id) || null,
    createElement: (tag) => createFakeElement(tag),
    createElementNS: (_ns, tag) => createFakeElement(tag),
    querySelector: () => null,
    querySelectorAll: () => [],
    addEventListener(type, handler) {
      const handlers = documentListeners.get(type) || [];
      handlers.push(handler);
      documentListeners.set(type, handlers);
    },
    removeEventListener() {},
  };
  const fakeWindow = {
    location: { origin: "https://desk.example", protocol: "https:" },
    localStorage,
    addEventListener(type, handler) {
      const handlers = windowListeners.get(type) || [];
      handlers.push(handler);
      windowListeners.set(type, handlers);
    },
    removeEventListener(type, handler) {
      windowListeners.set(type, (windowListeners.get(type) || []).filter((item) => item !== handler));
    },
    async dispatch(type, event = {}) {
      return Promise.all((windowListeners.get(type) || []).map((handler) => handler(event)));
    },
  };

  const names = ["document", "window", "navigator", "localStorage"];
  const previous = new Map(names.map((name) => [name, Object.getOwnPropertyDescriptor(globalThis, name)]));
  Object.defineProperty(globalThis, "document", { configurable: true, value: fakeDocument });
  Object.defineProperty(globalThis, "window", { configurable: true, value: fakeWindow });
  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    value: { userAgent: "Mozilla/5.0 (Windows NT 10.0) Chrome/123.0" },
  });
  Object.defineProperty(globalThis, "localStorage", { configurable: true, value: localStorage });

  return {
    elements,
    storage,
    window: fakeWindow,
    restore() {
      for (const name of names.reverse()) {
        const descriptor = previous.get(name);
        if (descriptor) Object.defineProperty(globalThis, name, descriptor);
        else delete globalThis[name];
      }
    },
  };
}

/** 在独立全局环境中执行用例，避免 DOM、存储和 window 监听跨用例污染。 */
export async function withHarness(run) {
  const harness = installHarness();
  try {
    return await run(harness);
  } finally {
    harness.restore();
  }
}

/** 构造完整 DeviceView，避免测试桩本身违反被测响应契约。 */
export function makeDeviceView(overrides = {}) {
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
    relay_url: "https://desk.example/relay",
    direct_addrs: [],
    last_seen_at: "2025-03-04T05:06:07Z",
    online: true,
    ...overrides,
  };
}

/** 构造具有完整会话代次、取消控制和设备快照字段的独立标签页状态。 */
export function makeState(overrides = {}) {
  return {
    settings: { serverUrl: "https://desk.example", relayUrl: "" },
    auth: {
      token: "token-a",
      serverUrl: "https://desk.example",
      user: { username: "alice" },
    },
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
    sessionAbortController: null,
    sessionAbortGeneration: null,
    registerMode: false,
    registerPolicy: "unknown",
    ...overrides,
  };
}

/** 构造符合 AuthResponse 的并发测试响应。 */
export function makeAuthResponse(token, username) {
  return {
    token,
    expires_at: "2030-01-01T00:00:00Z",
    user: { id: `id-${username}`, username },
  };
}

/** 构造无设备同步副作用的轻量认证控制器，专用于存储锁和提交结果测试。 */
export function createLockController(mode, response, callbacks = {}) {
  const state = makeState({
    auth: null,
    registerMode: mode === "register",
    registerPolicy: mode === "register" ? "open" : "unknown",
  });
  const controller = new AccountAuthController({
    state,
    elements: {
      serverUrl: { value: "https://desk.example" },
      username: { value: "alice" },
      password: { value: "secret" },
      error: { hidden: true, textContent: "" },
      submit: { disabled: false, textContent: "", title: "" },
      toggle: { disabled: false, textContent: "" },
    },
    api: {
      loginAccount: async () => response,
      registerAccount: async () => response,
    },
    ...callbacks,
  });
  return { controller, state, elements: controller.el };
}

// @author kongweiguang
// B1/B3/B4 会话回归：立即登录恢复、弹层与密码清理及跨标签页存储所有权。

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";

import { AUTH_SESSION_KEY, saveAuthSession } from "../web/api.js";
import { AccountAuthController } from "../web/auth_form.js";
import { logoutCurrentAccount, wireAuthStorageEvents } from "../web/ui_console.js";
import { resetDeviceManagementState, wireDeviceManagementEvents } from "../web/ui_device_manage.js";
import {
  currentSessionGeneration, expireCurrentAuth, isCurrentAuthGeneration,
  registerAccountSessionResetHandler, stopAccountSyncTimer,
} from "../web/ui_device_session.js";
import {
  captureUnhandledRejections, createLockController, deferred, installLockGetterFailure,
  installLockRequestFailure, jsonResponse, makeAuthResponse, makeDeviceView, makeState,
  withFetch, withHarness,
} from "./support/account_session_harness.mjs";

// 与现有设备测试相同，只替换动态 WASM 胶水；被测会话、同步和 API 模块均走真实实现。
const wasmStubSource = `
export default async function init() {}
export function get_or_create_browser_identity() {
  const behavior = globalThis.__nndeskRegressionWasmIdentity;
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

test("B1 显式登出在 DELETE 返回前立即恢复登录 UI、清空设备并停止计时器", async () => {
  await withHarness(async (harness) => {
    const state = makeState({
      devices: [makeDeviceView()],
      selectedItem: { kind: "host", endpointId: "host-1" },
    });
    const timer = setInterval(() => {}, 60_000);
    timer.unref?.();
    state.accountSyncTimer = timer;
    const controller = new AbortController();
    state.sessionAbortController = controller;
    state.sessionAbortGeneration = 0;
    saveAuthSession(state.auth);

    const originalClearInterval = globalThis.clearInterval;
    let timerCleared = false;
    globalThis.clearInterval = (value) => {
      if (value === timer) timerCleared = true;
      return originalClearInterval(value);
    };
    const deleteGate = deferred();
    const toasts = [];
    try {
      await withFetch((url, init) => {
        if (init.method === "DELETE") return deleteGate.promise;
        if (url.endsWith("/api/v1/auth/logout") && init.method === "POST") {
          return Promise.resolve(jsonResponse({ status: "ok" }));
        }
        throw new Error(`unexpected ${init.method} ${url}`);
      }, async () => {
        const pending = logoutCurrentAccount(state, (message) => toasts.push(message), {
          resolveEndpointId: async () => {
            throw new Error("已有 EndpointId 时不应重新解析");
          },
        });

        // 关键断言位于 Resolve DELETE 之前：不能等网络 finally 才恢复界面。
        assert.equal(state.auth, null);
        assert.equal(state.localEndpointId, "");
        assert.equal(state.accountSyncTimer, null);
        assert.equal(timerCleared, true);
        assert.equal(controller.signal.aborted, true);
        assert.deepEqual(state.devices, []);
        assert.equal(state.selectedItem, null);
        assert.ok(state.moreDevices.every((device) => device.is_local));
        assert.equal(harness.elements.get("account-label").textContent, "登录账号");
        assert.equal(harness.elements.get("account-dot").className, "dot");
        assert.equal(harness.elements.get("account-logged-out").hidden, false);
        assert.equal(harness.elements.get("account-logged-in").hidden, true);
        assert.equal(harness.elements.get("view-account").hidden, false);
        assert.equal(harness.elements.get("local-ep-display").value, "");
        assert.equal(harness.storage.has(AUTH_SESSION_KEY), false);
        assert.equal(
          harness.elements.get("sidebar-device-list").children.some((item) => item.dataset.ep === "host-1"),
          false
        );

        deleteGate.resolve(jsonResponse({ status: "ok" }));
        const result = await pending;
        assert.equal(result.unbindStatus, "unbound");
        assert.equal(result.logoutStatus, "revoked");
        assert.equal(toasts.at(-1), "已退出登录并解绑当前浏览器");
      });
    } finally {
      globalThis.clearInterval = originalClearInterval;
      stopAccountSyncTimer(state);
    }
  });
});

test("B3 401 统一关闭弹层、清空草稿密码和忙碌态，且迟到回调不能恢复旧 UI", async () => {
  await withHarness(async (harness) => {
    const host = makeDeviceView();
    const state = makeState({
      devices: [host],
      selectedItem: { kind: "host", endpointId: host.endpoint_id },
    });
    const auth = state.auth;
    const generation = currentSessionGeneration(state);
    saveAuthSession(auth);
    const toasts = [];
    const showToast = (message) => toasts.push(message);
    const authController = new AccountAuthController({
      state,
      elements: {
        form: harness.elements.get("account-logged-out"),
        serverUrl: harness.elements.get("acc-server-url"),
        username: harness.elements.get("acc-username"),
        password: harness.elements.get("acc-password"),
        inviteInput: harness.elements.get("acc-invite"),
        error: harness.elements.get("acc-error"),
        submit: harness.elements.get("btn-acc-submit"),
        toggle: harness.elements.get("btn-acc-toggle-mode"),
        title: harness.elements.get("acc-form-title"),
      },
    });
    registerAccountSessionResetHandler(state, (_state, { resetAuthForm }) => {
      if (resetAuthForm) authController.resetForSession();
    });
    wireDeviceManagementEvents({
      state,
      showToast,
      selectedHost: () => state.devices[0] || null,
    });
    registerAccountSessionResetHandler(state, () => resetDeviceManagementState());

    // 打开三个弹层并留下草稿和错误，随后让三个提交都进入闭包忙碌态。
    for (const id of ["btn-dev-rename", "btn-dev-wol", "btn-dev-delete"]) {
      harness.elements.get(id).dispatch("click");
    }
    harness.elements.get("input-device-rename").value = "旧重命名草稿";
    harness.elements.get("input-device-wol-mac").value = "AA:BB:CC:DD:EE:FF";
    harness.elements.get("input-device-wol-broadcast").value = "255.255.255.255";
    harness.elements.get("input-device-wol-port").value = "9";
    harness.elements.get("acc-password").value = "do-not-retain";
    for (const id of ["error-device-rename", "error-device-wol", "error-device-delete"]) {
      const error = harness.elements.get(id);
      error.textContent = "旧错误";
      error.hidden = false;
    }

    const patchStarted = deferred();
    const patchGate = deferred();
    const requests = [];
    await withFetch((url, init) => {
      requests.push({ url, method: init.method });
      if (init.method === "PATCH") {
        patchStarted.resolve();
        return patchGate.promise;
      }
      throw new Error(`会话失效后不应发起新请求：${init.method} ${url}`);
    }, async () => {
      const renamePending = harness.elements.get("form-device-rename").dispatch("submit")[0];
      await patchStarted.promise;
      const wolPending = harness.elements.get("form-device-wol").dispatch("submit")[0];
      const deletePending = harness.elements.get("form-device-delete").dispatch("submit")[0];
      assert.equal(harness.elements.get("btn-device-rename-submit").disabled, true);
      assert.equal(harness.elements.get("btn-device-wol-save").disabled, true);
      assert.equal(harness.elements.get("btn-device-delete-confirm").disabled, true);

      assert.equal(expireCurrentAuth(state, generation, auth, showToast), true);
      for (const id of ["modal-device-rename", "modal-device-wol", "modal-device-delete"]) {
        assert.equal(harness.elements.get(id).hidden, true, id);
      }
      for (const id of [
        "input-device-rename",
        "input-device-wol-mac",
        "input-device-wol-broadcast",
        "input-device-wol-port",
        "acc-password",
      ]) {
        assert.equal(harness.elements.get(id).value, "", id);
      }
      for (const id of ["error-device-rename", "error-device-wol", "error-device-delete"]) {
        assert.equal(harness.elements.get(id).hidden, true, id);
        assert.equal(harness.elements.get(id).textContent, "", id);
      }
      for (const id of ["btn-device-rename-submit", "btn-device-wol-save", "btn-device-delete-confirm"]) {
        assert.equal(harness.elements.get(id).disabled, false, id);
      }
      assert.equal(harness.elements.get("btn-device-rename-submit").textContent, "保存名称");
      assert.equal(harness.elements.get("btn-device-wol-save").textContent, "保存 WoL 配置");
      assert.equal(harness.elements.get("btn-device-delete-confirm").textContent, "确认删除主机");
      assert.equal(state.auth, null);
      assert.deepEqual(state.devices, []);
      assert.equal(harness.elements.get("account-logged-out").hidden, false);
      assert.equal(harness.elements.get("account-logged-in").hidden, true);

      // 旧 PATCH 即使返回合法 DeviceView 也已失效；队列中的 WoL/DELETE 不得继续发出。
      patchGate.resolve(jsonResponse(makeDeviceView({ name: "迟到名称" })));
      await Promise.all([renamePending, wolPending, deletePending]);
      assert.equal(requests.length, 1);
      assert.equal(harness.elements.get("modal-device-rename").hidden, true);
      assert.equal(harness.elements.get("input-device-rename").value, "");
      assert.equal(harness.elements.get("error-device-rename").hidden, true);
      assert.equal(toasts.some((message) => message.includes("已更新设备名称")), false);
      assert.equal(toasts.some((message) => message.includes("已保存网络唤醒配置")), false);
      assert.equal(toasts.some((message) => message.includes("已删除主机")), false);
    });
    stopAccountSyncTimer(state);
  });
});

test("B3 登录成功进入后续同步前立即清空密码", async () => {
  await withHarness(async (harness) => {
    const state = makeState({ auth: null });
    const authenticated = deferred();
    const finishSync = deferred();
    const controller = new AccountAuthController({
      state,
      elements: {
        serverUrl: harness.elements.get("acc-server-url"),
        username: harness.elements.get("acc-username"),
        password: harness.elements.get("acc-password"),
        error: harness.elements.get("acc-error"),
        submit: harness.elements.get("btn-acc-submit"),
        toggle: harness.elements.get("btn-acc-toggle-mode"),
      },
      api: {
        loginAccount: async () => ({
          token: "token-a",
          expires_at: "2030-01-01T00:00:00Z",
          user: { id: "user-a", username: "alice" },
        }),
      },
      onAuthenticated: () => {
        authenticated.resolve();
        return finishSync.promise;
      },
    });
    harness.elements.get("acc-username").value = "alice";
    harness.elements.get("acc-password").value = "secret";
    const pending = controller.submit({ preventDefault() {} });
    await authenticated.promise;
    assert.equal(harness.elements.get("acc-password").value, "");
    finishSync.resolve();
    await pending;
    assert.equal(controller.authSubmitting, false);
    controller.destroy();
  });
});

test("B3 Toast 层级高于管理弹层", () => {
  const css = readFileSync(new URL("../web/styles.css", import.meta.url), "utf8");
  const toast = css.match(/\.toast\s*\{([\s\S]*?)\}/)?.[1] || "";
  const modal = css.match(/\.modal-backdrop\s*\{([\s\S]*?)\}/)?.[1] || "";
  const toastZ = Number(toast.match(/z-index:\s*(\d+)/)?.[1]);
  const modalZ = Number(modal.match(/z-index:\s*(\d+)/)?.[1]);
  assert.ok(toastZ > modalZ, `toast z-index ${toastZ} 必须高于 modal ${modalZ}`);
});

test("B4 旧页 401 不删除新页会话，storage 事件使旧代次失效并同步新账号", async () => {
  await withHarness(async (harness) => {
    const tabA = makeState({
      auth: {
        token: "token-a",
        serverUrl: "https://desk.example/",
        user: { username: "alice" },
      },
    });
    const tabB = makeState({ auth: null });
    const oldAuth = tabA.auth;
    const oldGeneration = currentSessionGeneration(tabA);
    saveAuthSession(oldAuth);
    const newSession = {
      token: "token-b",
      serverUrl: "https://desk.example",
      user: { username: "bob" },
    };
    const toasts = [];
    const showToast = (message) => toasts.push(message);
    const unwire = wireAuthStorageEvents(tabA, showToast);
    globalThis.__nndeskRegressionWasmIdentity = { identity: { endpoint_id: "tab-a-local" } };
    try {
      // Tab B 写入新会话；两个 state 独立，但共享同一个 localStorage Map。
      saveAuthSession(newSession);
      tabB.auth = newSession;
      assert.equal(expireCurrentAuth(tabA, oldGeneration, oldAuth, showToast), true);
      const generationAfterExpiry = currentSessionGeneration(tabA);
      assert.equal(JSON.parse(harness.storage.get(AUTH_SESSION_KEY)).token, "token-b");
      assert.equal(tabB.auth.token, "token-b");
      assert.equal(tabA.auth, null);

      await withFetch((url, init) => {
        assert.equal(init.headers.Authorization, "Bearer token-b");
        if (url.endsWith("/api/v1/devices/register")) {
          return Promise.resolve(
            jsonResponse({
              endpoint_id: "tab-a-local",
              name: "Tab A Browser",
              os: "windows",
              role: "controller",
              client_kind: "web",
            })
          );
        }
        if (url.includes("/api/v1/devices?include_controllers=true")) {
          return Promise.resolve(
            jsonResponse({
              devices: [makeDeviceView({ endpoint_id: "host-b", name: "B 主机" })],
              controller_endpoint_ids: [],
            })
          );
        }
        throw new Error(`unexpected ${init.method} ${url}`);
      }, async () => {
        const results = await harness.window.dispatch("storage", {
          key: AUTH_SESSION_KEY,
          newValue: JSON.stringify(newSession),
        });
        assert.deepEqual(results, [true]);
      });

      assert.equal(JSON.parse(harness.storage.get(AUTH_SESSION_KEY)).token, "token-b");
      assert.equal(tabA.auth.token, "token-b");
      assert.equal(tabA.devices[0].endpoint_id, "host-b");
      assert.ok(currentSessionGeneration(tabA) > generationAfterExpiry);
      assert.equal(isCurrentAuthGeneration(tabA, oldGeneration), false);
      assert.equal(isCurrentAuthGeneration(tabA, generationAfterExpiry), false);

      // 另一标签页清空认证键时，本页同样走统一登录恢复路径并停止轮询。
      harness.storage.delete(AUTH_SESSION_KEY);
      tabB.auth = null;
      const cleared = await harness.window.dispatch("storage", { key: AUTH_SESSION_KEY, newValue: null });
      assert.deepEqual(cleared, [true]);
      assert.equal(tabA.auth, null);
      assert.equal(tabA.accountSyncTimer, null);
      assert.equal(harness.elements.get("account-logged-out").hidden, false);
      assert.equal(harness.elements.get("account-logged-in").hidden, true);
    } finally {
      unwire();
      stopAccountSyncTimer(tabA);
      stopAccountSyncTimer(tabB);
      delete globalThis.__nndeskRegressionWasmIdentity;
    }
  });
});

test("R4 locks.request 拒绝时 401 同步恢复登录 UI 且无未处理拒绝", async () => {
  await withHarness(async (harness) => {
    const error = new Error("locks denied");
    error.name = "SecurityError";
    installLockRequestFailure(error);
    const state = makeState({
      devices: [makeDeviceView()],
      selectedItem: { kind: "host", endpointId: "host-1" },
    });
    const auth = state.auth;
    const generation = currentSessionGeneration(state);
    saveAuthSession(auth);
    const { value: expired, errors } = await captureUnhandledRejections(async () => {
      const result = expireCurrentAuth(state, generation, auth, () => {});
      assert.equal(state.auth, null);
      assert.equal(harness.elements.get("account-label").textContent, "登录账号");
      assert.equal(harness.elements.get("account-logged-out").hidden, false);
      assert.equal(harness.elements.get("account-logged-in").hidden, true);
      assert.deepEqual(state.devices, []);
      assert.ok(currentSessionGeneration(state) > generation);
      return result;
    });
    assert.equal(expired, true);
    assert.equal(errors.length, 0);
    assert.equal(harness.storage.has(AUTH_SESSION_KEY), false);
  });
});

test("R4 navigator.locks getter 异常时 401 与登录均安全降级", async () => {
  const error = new Error("locks getter denied");
  error.name = "SecurityError";
  await withHarness(async (harness) => {
    installLockGetterFailure(error);
    const state = makeState({ devices: [makeDeviceView()] });
    const auth = state.auth;
    const generation = currentSessionGeneration(state);
    saveAuthSession(auth);
    const { value: expired, errors } = await captureUnhandledRejections(async () => {
      const result = expireCurrentAuth(state, generation, auth, () => {});
      assert.equal(state.auth, null);
      assert.equal(harness.elements.get("account-label").textContent, "登录账号");
      assert.equal(harness.elements.get("account-logged-out").hidden, false);
      assert.equal(harness.elements.get("account-logged-in").hidden, true);
      assert.deepEqual(state.devices, []);
      return result;
    });
    assert.equal(expired, true);
    assert.equal(errors.length, 0);
    assert.equal(harness.storage.has(AUTH_SESSION_KEY), false);
  });

  await withHarness(async () => {
    installLockGetterFailure(error);
    let authenticated = 0;
    let external = 0;
    const { controller, elements } = createLockController(
      "login",
      makeAuthResponse("token-alice", "alice"),
      {
        onAuthenticated: () => { authenticated += 1; },
        onExternalSessionChange: () => { external += 1; },
      }
    );
    const { errors } = await captureUnhandledRejections(() =>
      controller.submit({ preventDefault() {} })
    );
    assert.equal(errors.length, 0);
    assert.equal(authenticated, 0);
    assert.equal(external, 0);
    assert.equal(elements.error.hidden, false);
    assert.equal(
      elements.error.textContent,
      "登录成功，但浏览器无法保存登录状态，请检查站点存储权限或清理存储空间"
    );
    assert.equal(elements.serverUrl.disabled, false);
    assert.equal(controller.authSubmitting, false);
  });
});

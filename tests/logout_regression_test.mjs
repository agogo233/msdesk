// @author kongweiguang
// B2 登出回归：旧身份解析、真实解绑/吊销结果、跨账号存储与浏览器密钥保护。

import assert from "node:assert/strict";
import test from "node:test";

import {
  AUTH_SESSION_KEY,
  clearAuthSessionIfMatchingLocked,
  commitAuthSessionIfUnchanged,
  loadAuthSession,
  logoutAccount,
  registerDevice,
  saveAuthSession,
} from "../web/api.js";
import { formatLogoutResultMessage, logoutCurrentAccount } from "../web/ui_console.js";
import { advanceAuthGeneration, stopAccountSyncTimer } from "../web/ui_device_session.js";
import {
  captureUnhandledRejections, createMemoryWebLocks, deferred, htmlResponse,
  installLockGetterFailure, installLockRequestFailure, jsonResponse, makeState,
  withFetch, withHarness,
} from "./support/account_session_harness.mjs";

test("B2 localEndpointId 为空时先解析旧身份再轮换密钥并解绑", async () => {
  await withHarness(async (harness) => {
    const state = makeState({ localEndpointId: "" });
    saveAuthSession(state.auth);
    harness.storage.set("nndesk_web_ed25519_sk_v1", "old-browser-key");
    const resolverGate = deferred();
    const calls = [];
    try {
      await withFetch((url, init) => {
        calls.push({ url, method: init.method });
        if (init.method === "DELETE") {
          assert.equal(harness.storage.has("nndesk_web_ed25519_sk_v1"), false);
          return Promise.resolve(jsonResponse({ status: "ok" }));
        }
        return Promise.resolve(jsonResponse({ status: "ok" }));
      }, async () => {
        const pending = logoutCurrentAccount(state, () => {}, {
          resolveEndpointId: () => {
            // 解析发生在身份轮换之前，且此时 UI 已同步清空。
            assert.equal(harness.storage.get("nndesk_web_ed25519_sk_v1"), "old-browser-key");
            assert.equal(state.auth, null);
            assert.equal(harness.elements.get("account-label").textContent, "登录账号");
            return resolverGate.promise;
          },
        });
        assert.equal(calls.length, 0);
        resolverGate.resolve("resolved-old-endpoint");
        const result = await pending;
        assert.equal(result.endpointId, "resolved-old-endpoint");
        assert.equal(result.unbindStatus, "unbound");
        assert.equal(result.logoutStatus, "revoked");
      });
    } finally {
      stopAccountSyncTimer(state);
    }
    assert.deepEqual(calls.map((call) => call.method), ["DELETE", "POST"]);
    assert.match(calls[0].url, /\/api\/v1\/devices\/resolved-old-endpoint$/);
  });
});

test("B2 DELETE 500 不阻断 POST 吊销，反馈明确说明解绑未完成", async () => {
  await withHarness(async (harness) => {
    const auth = makeState().auth;
    saveAuthSession(auth);
    const calls = [];
    await withFetch((url, init) => {
      calls.push({ url, method: init.method });
      if (init.method === "DELETE") {
        return Promise.resolve(jsonResponse({ error: { message: "删除失败" } }, 500));
      }
      return Promise.resolve(jsonResponse({ status: "ok" }));
    }, async () => {
      const result = await logoutAccount(auth.serverUrl, auth.token, "old-browser");
      assert.equal(result.unbindStatus, "failed");
      assert.equal(result.unbound, false);
      assert.equal(result.logoutStatus, "revoked");
      assert.equal(result.unbindError.status, 500);
      const message = formatLogoutResultMessage(result);
      assert.match(message, /设备解绑未完成/);
      assert.notEqual(message, "已退出登录并解绑当前浏览器");
    });
    assert.deepEqual(calls.map((call) => call.method), ["DELETE", "POST"]);
    assert.equal(harness.storage.has(AUTH_SESSION_KEY), false);
  });
});

test("B2 身份解析失败明确 skipped，不发送 DELETE 且不谎称已解绑", async () => {
  await withHarness(async () => {
    const auth = makeState().auth;
    const calls = [];
    await withFetch((url, init) => {
      calls.push({ url, method: init.method });
      return Promise.resolve(jsonResponse({ status: "ok" }));
    }, async () => {
      const result = await logoutAccount(auth.serverUrl, auth.token, "", {
        resolveEndpointId: async () => {
          throw new Error("WASM 不可用");
        },
      });
      assert.equal(result.unbindStatus, "skipped");
      assert.equal(result.unbound, null);
      assert.equal(result.logoutStatus, "revoked");
      assert.match(formatLogoutResultMessage(result), /身份尚未就绪，未执行设备解绑/);
    });
    assert.deepEqual(calls.map((call) => call.method), ["POST"]);
  });
});

test("B2 存储已属于新账号时跳过身份猜测并保留新会话和新密钥", async () => {
  await withHarness(async (harness) => {
    const oldAuth = makeState().auth;
    const newSession = {
      token: "token-b",
      serverUrl: "https://desk.example",
      user: { username: "bob" },
    };
    saveAuthSession(newSession);
    harness.storage.set("nndesk_web_ed25519_sk_v1", "new-browser-key");
    let resolverCalled = false;
    const calls = [];
    await withFetch((url, init) => {
      calls.push(init.method);
      assert.equal(init.headers.Authorization, "Bearer token-a");
      return Promise.resolve(jsonResponse({ status: "ok" }));
    }, async () => {
      const result = await logoutAccount(oldAuth.serverUrl, oldAuth.token, "", {
        resolveEndpointId: async () => {
          resolverCalled = true;
          return "must-not-guess-new-endpoint";
        },
      });
      assert.equal(result.unbindStatus, "skipped");
      assert.equal(result.logoutStatus, "revoked");
      assert.equal(resolverCalled, false);
    });
    assert.deepEqual(calls, ["POST"]);
    assert.equal(JSON.parse(harness.storage.get(AUTH_SESSION_KEY)).token, "token-b");
    assert.equal(harness.storage.get("nndesk_web_ed25519_sk_v1"), "new-browser-key");
  });
});

test("B2 浏览器解绑的 DELETE 404 视为目标已不存在", async () => {
  await withHarness(async () => {
    const auth = makeState().auth;
    const calls = [];
    await withFetch((url, init) => {
      calls.push(init.method);
      if (init.method === "DELETE") {
        return Promise.resolve(jsonResponse({ error: { message: "不存在" } }, 404));
      }
      return Promise.resolve(jsonResponse({ status: "ok" }));
    }, async () => {
      const result = await logoutAccount(auth.serverUrl, auth.token, "missing-browser");
      assert.equal(result.unbindStatus, "unbound");
      assert.equal(result.unbound, true);
      assert.equal(result.logoutStatus, "revoked");
      assert.equal(formatLogoutResultMessage(result), "已退出登录并解绑当前浏览器");
    });
    assert.deepEqual(calls, ["DELETE", "POST"]);
  });
});

test("R2 异步身份解析期间新登录并注册后，旧登出跳过 DELETE 并保留新私钥", async () => {
  await withHarness(async (harness) => {
    const state = makeState({ localEndpointId: "" });
    const oldAuth = state.auth;
    saveAuthSession(oldAuth);
    harness.storage.set("nndesk_web_ed25519_sk_v1", "old-browser-key");
    const resolverGate = deferred();
    const calls = [];
    let pending = null;
    try {
      await withFetch((url, init) => {
        const auth = init.headers.Authorization;
        if (url.endsWith("/api/v1/devices/register")) {
          calls.push({ kind: "register", auth });
          return Promise.resolve(
            jsonResponse({ endpoint_id: "new-browser-node", name: "Bob Browser", role: "controller" })
          );
        }
        if (url.endsWith("/api/v1/auth/logout")) {
          calls.push({ kind: "logout", auth });
          return Promise.resolve(jsonResponse({ status: "ok" }));
        }
        if (init.method === "DELETE") {
          calls.push({ kind: "delete", auth, url });
          return Promise.resolve(jsonResponse({ status: "ok" }));
        }
        throw new Error(`unexpected ${init.method} ${url}`);
      }, async () => {
        pending = logoutCurrentAccount(state, () => {}, {
          resolveEndpointId: () => resolverGate.promise,
        });

        // 解析等待期间，当前页已切到 Bob，并用新私钥注册了同名浏览器节点。
        const bobSession = {
          token: "token-bob",
          serverUrl: "https://desk.example",
          user: { username: "bob" },
        };
        saveAuthSession(bobSession);
        state.auth = bobSession;
        advanceAuthGeneration(state);
        harness.storage.set("nndesk_web_ed25519_sk_v1", "new-browser-key");
        await registerDevice(
          "https://desk.example",
          "token-bob",
          "new-browser-node",
          "Bob Browser",
          ""
        );

        resolverGate.resolve("new-browser-node");
        const result = await pending;
        assert.equal(result.unbindStatus, "skipped");
        assert.equal(result.unbound, null);
        assert.equal(result.endpointId, "");
        assert.equal(result.logoutStatus, "revoked");
        assert.equal(state.auth.token, "token-bob");
        assert.equal(JSON.parse(harness.storage.get(AUTH_SESSION_KEY)).token, "token-bob");
        assert.equal(harness.storage.get("nndesk_web_ed25519_sk_v1"), "new-browser-key");
      });
      assert.deepEqual(calls.map((call) => call.kind), ["register", "logout"]);
      assert.equal(calls[0].auth, "Bearer token-bob");
      assert.equal(calls[1].auth, "Bearer token-a");
    } finally {
      resolverGate.resolve("");
      if (pending) await pending;
      stopAccountSyncTimer(state);
    }
  });
});

test("R2 已知 EndpointId 在旧上下文失效时跳过 DELETE，常规登出仍正常解绑", async () => {
  await withHarness(async (harness) => {
    const oldAuth = makeState().auth;
    const bobSession = {
      token: "token-bob",
      serverUrl: "https://desk.example",
      user: { username: "bob" },
    };
    saveAuthSession(bobSession);
    harness.storage.set("nndesk_web_ed25519_sk_v1", "new-browser-key");
    const calls = [];
    await withFetch((url, init) => {
      calls.push({ method: init.method, auth: init.headers.Authorization });
      return Promise.resolve(jsonResponse({ status: "ok" }));
    }, async () => {
      const stale = await logoutAccount(oldAuth.serverUrl, oldAuth.token, "shared-node", {
        isStillCurrent: () => false,
      });
      assert.equal(stale.unbindStatus, "skipped");
      assert.equal(stale.endpointId, "");
      assert.equal(stale.logoutStatus, "revoked");
      assert.equal(harness.storage.get("nndesk_web_ed25519_sk_v1"), "new-browser-key");
      assert.deepEqual(calls.map((call) => call.method), ["POST"]);

      // 无冲突且代次仍有效的常规单一会话登出必须保留原有 DELETE 行为。
      harness.storage.delete(AUTH_SESSION_KEY);
      harness.storage.set("nndesk_web_ed25519_sk_v1", "normal-old-key");
      const normal = await logoutAccount(oldAuth.serverUrl, oldAuth.token, "shared-node", {
        isStillCurrent: () => true,
      });
      assert.equal(normal.unbindStatus, "unbound");
      assert.equal(normal.logoutStatus, "revoked");
      assert.equal(harness.storage.has("nndesk_web_ed25519_sk_v1"), false);
    });
    assert.deepEqual(calls.map((call) => call.method), ["POST", "DELETE", "POST"]);
  });
});

test("R3 LOGOUT 严格区分 status ok、HTML 和 status failed", async () => {
  const variants = [
    { name: "ok", expected: "revoked", response: () => jsonResponse({ status: "ok" }) },
    { name: "html", expected: "failed", response: () => htmlResponse() },
    { name: "failed", expected: "failed", response: () => jsonResponse({ status: "failed" }) },
  ];
  for (const variant of variants) {
    await withHarness(async () => {
      const auth = makeState().auth;
      const calls = [];
      await withFetch((url, init) => {
        calls.push({ url, method: init.method, auth: init.headers.Authorization });
        return Promise.resolve(variant.response());
      }, async () => {
        const result = await logoutAccount(auth.serverUrl, auth.token, "", {
          rotateIdentity: false,
        });
        assert.equal(result.unbindStatus, "skipped");
        assert.equal(result.logoutStatus, variant.expected, variant.name);
        if (variant.expected === "failed") {
          assert.equal(result.logoutError?.unconfirmed, true, variant.name);
          assert.match(formatLogoutResultMessage(result), /账号吊销未确认/);
        }
      });
      assert.equal(calls.length, 1);
      assert.equal(calls[0].method, "POST");
      assert.equal(calls[0].auth, "Bearer token-a");
    });
  }
});

test("R1.1 Web Locks 旧账号清理与新账号提交双向并发均保留新会话", async () => {
  for (const order of ["clear-first", "commit-first"]) {
    await withHarness(async (harness) => {
      const oldSession = {
        token: "token-old",
        serverUrl: "https://desk.example",
        user: { username: "alice" },
      };
      saveAuthSession(oldSession);
      const expectedRaw = harness.storage.get(AUTH_SESSION_KEY);
      const nextSession = {
        token: "token-new",
        serverUrl: "https://desk.example",
        user: { username: "bob" },
      };
      const locks = createMemoryWebLocks();
      globalThis.navigator.locks = { request: locks.request };
      const originalGet = globalThis.localStorage.getItem;
      let reads = 0;
      globalThis.localStorage.getItem = (key) => {
        if (key === AUTH_SESSION_KEY) reads += 1;
        return originalGet(key);
      };

      let clearPromise;
      let commitPromise;
      if (order === "clear-first") {
        clearPromise = clearAuthSessionIfMatchingLocked("https://desk.example", "token-old");
        commitPromise = commitAuthSessionIfUnchanged(expectedRaw, nextSession);
      } else {
        commitPromise = commitAuthSessionIfUnchanged(expectedRaw, nextSession);
        clearPromise = clearAuthSessionIfMatchingLocked("https://desk.example", "token-old");
      }
      const [cleared, committed] = await Promise.all([clearPromise, commitPromise]);

      assert.equal(committed.reason, "saved");
      assert.equal(cleared, order === "clear-first");
      assert.equal(reads, 2);
      assert.equal(loadAuthSession().token, "token-new");
      assert.equal(locks.maxActive, 1);
    });
  }
});

test("R4 锁异常时登出继续 DELETE/POST，并如实反馈本地清理成功或失败", async () => {
  for (const scenario of [
    { kind: "request", removeFails: false },
    { kind: "request", removeFails: true },
    { kind: "getter", removeFails: true },
  ]) {
    await withHarness(async (harness) => {
      const error = new Error("storage or locks denied");
      error.name = "SecurityError";
      if (scenario.kind === "getter") installLockGetterFailure(error);
      else installLockRequestFailure(error);
      const state = makeState({ localEndpointId: "old-browser" });
      saveAuthSession(state.auth);
      const rawBefore = harness.storage.get(AUTH_SESSION_KEY);
      if (scenario.removeFails) {
        const originalRemove = globalThis.localStorage.removeItem;
        globalThis.localStorage.removeItem = (key) => {
          if (key === AUTH_SESSION_KEY) throw error;
          return originalRemove(key);
        };
      }
      const deleteStarted = deferred();
      const deleteGate = deferred();
      const calls = [];
      const toasts = [];
      const { value: result, errors } = await captureUnhandledRejections(() =>
        withFetch((url, init) => {
          calls.push(init.method);
          if (init.method === "DELETE") {
            deleteStarted.resolve();
            return deleteGate.promise;
          }
          return Promise.resolve(jsonResponse({ status: "ok" }));
        }, async () => {
          const pending = logoutCurrentAccount(state, (message) => toasts.push(message));
          // 不等待锁或网络：显式登出入口返回前，同步 UI 必须已经恢复。
          assert.equal(state.auth, null);
          assert.equal(harness.elements.get("account-label").textContent, "登录账号");
          assert.equal(harness.elements.get("account-logged-out").hidden, false);
          assert.equal(harness.elements.get("account-logged-in").hidden, true);
          await deleteStarted.promise;
          deleteGate.resolve(jsonResponse({ status: "ok" }));
          return pending;
        })
      );

      assert.equal(errors.length, 0);
      assert.deepEqual(calls, ["DELETE", "POST"]);
      assert.equal(result.unbindStatus, "unbound");
      assert.equal(result.logoutStatus, "revoked");
      if (scenario.removeFails) {
        assert.equal(result.localCleared, false);
        assert.equal(result.localClearError, error);
        assert.equal(harness.storage.get(AUTH_SESSION_KEY), rawBefore);
        assert.match(toasts.at(-1), /本地登录状态可能未完全清除/);
        assert.match(toasts.at(-1), /服务器设备解绑已完成，账号吊销已完成/);
      } else {
        assert.equal(result.localCleared, true);
        assert.equal(result.localClearError, null);
        assert.equal(harness.storage.has(AUTH_SESSION_KEY), false);
        assert.equal(toasts.at(-1), "已退出登录并解绑当前浏览器");
      }
    });
  }
});

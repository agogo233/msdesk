// @author kongweiguang
// B5 与 Release 回归：设备写入严格响应契约、未确认重同步及全量 JS 测试门禁。

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

import { deleteDevice, patchDevice } from "../web/api.js";
import { deleteHostDevice, renameHostDevice } from "../web/ui_console.js";
import { stopAccountSyncTimer } from "../web/ui_device_session.js";
import {
  htmlResponse,
  jsonResponse,
  makeDeviceView,
  makeState,
  noContentResponse,
  withFetch,
  withHarness,
} from "./support/account_session_harness.mjs";

test("B5 PATCH HTTP 200 HTML 不提交草稿、不递增版本并触发重新同步", async () => {
  await withHarness(async () => {
    const original = makeDeviceView();
    const state = makeState({ devices: [original], mutationVersion: 7 });
    const toasts = [];
    let patchCalls = 0;
    let listCalls = 0;
    try {
      await withFetch((url, init) => {
        if (init.method === "PATCH") {
          patchCalls += 1;
          return Promise.resolve(htmlResponse());
        }
        if (url.endsWith("/api/v1/devices/register")) {
          return Promise.resolve(
            jsonResponse({ endpoint_id: "local-ep", name: "本机浏览器", role: "controller" })
          );
        }
        if (url.includes("/api/v1/devices?include_controllers=true")) {
          listCalls += 1;
          return Promise.resolve(jsonResponse({ devices: [original], controller_endpoint_ids: [] }));
        }
        throw new Error(`unexpected ${init.method} ${url}`);
      }, async () => {
        await assert.rejects(
          () => renameHostDevice(state, "host-1", "未确认草稿", {
            showToast: (message) => toasts.push(message),
          }),
          (error) => error.unconfirmed === true && error.code === "invalid_response"
        );
      });
      assert.equal(patchCalls, 1);
      assert.equal(listCalls, 1);
      assert.equal(state.devices.length, 1);
      assert.equal(state.devices[0].name, "工作室主机");
      assert.equal(state.mutationVersion, 7);
      assert.equal(toasts.filter((message) => message === "操作结果未确认，正在重新同步核实").length, 1);
      assert.equal(toasts.some((message) => message.includes("已更新设备名称")), false);
    } finally {
      stopAccountSyncTimer(state);
    }
  });
});

test("B5 DELETE HTTP 200 HTML 不本地删除、不递增版本并触发重新同步", async () => {
  await withHarness(async () => {
    const original = makeDeviceView();
    const state = makeState({ devices: [original], mutationVersion: 9 });
    const toasts = [];
    let deleteCalls = 0;
    let listCalls = 0;
    try {
      await withFetch((url, init) => {
        if (init.method === "DELETE") {
          deleteCalls += 1;
          return Promise.resolve(htmlResponse());
        }
        if (url.endsWith("/api/v1/devices/register")) {
          return Promise.resolve(
            jsonResponse({ endpoint_id: "local-ep", name: "本机浏览器", role: "controller" })
          );
        }
        if (url.includes("/api/v1/devices?include_controllers=true")) {
          listCalls += 1;
          return Promise.resolve(jsonResponse({ devices: [original], controller_endpoint_ids: [] }));
        }
        throw new Error(`unexpected ${init.method} ${url}`);
      }, async () => {
        await assert.rejects(
          () => deleteHostDevice(state, "host-1", { showToast: (message) => toasts.push(message) }),
          (error) => error.unconfirmed === true && error.code === "invalid_response"
        );
      });
      assert.equal(deleteCalls, 1);
      assert.equal(listCalls, 1);
      assert.equal(state.devices.length, 1);
      assert.equal(state.devices[0].endpoint_id, "host-1");
      assert.equal(state.mutationVersion, 9);
      assert.equal(toasts.filter((message) => message === "操作结果未确认，正在重新同步核实").length, 1);
      assert.equal(toasts.some((message) => message.includes("已删除主机")), false);
    } finally {
      stopAccountSyncTimer(state);
    }
  });
});

test("B5 合法 DeviceView、DELETE status ok/204 正常成功，错误 endpoint_id 拒绝提交", async () => {
  await withHarness(async () => {
    const original = makeDeviceView();
    const state = makeState({ devices: [original] });
    const requests = [];
    try {
      await withFetch((url, init) => {
        requests.push(init.method);
        if (init.method === "PATCH") {
          return Promise.resolve(jsonResponse(makeDeviceView({ name: "服务端新名称" })));
        }
        if (init.method === "DELETE") return Promise.resolve(jsonResponse({ status: "ok" }));
        throw new Error(`unexpected ${init.method} ${url}`);
      }, async () => {
        await renameHostDevice(state, "host-1", "请求草稿");
        assert.equal(state.devices[0].name, "服务端新名称");
        assert.equal(state.mutationVersion, 1);
        await deleteHostDevice(state, "host-1");
        assert.deepEqual(state.devices, []);
        assert.equal(state.mutationVersion, 2);
      });
      assert.deepEqual(requests, ["PATCH", "DELETE"]);
    } finally {
      stopAccountSyncTimer(state);
    }

    await withFetch(() => Promise.resolve(noContentResponse()), async () => {
      const result = await deleteDevice("https://desk.example", "token-a", "host-1");
      assert.equal(result.status, "ok");
      assert.equal(result.noContent, true);
    });
    for (const body of [
      makeDeviceView({ endpoint_id: "another-host" }),
      { endpoint_id: "host-1", name: "缺少 DeviceView 字段" },
    ]) {
      await withFetch(
        () => Promise.resolve(jsonResponse(body)),
        async () => {
          await assert.rejects(
            () => patchDevice("https://desk.example", "token-a", "host-1", { name: "x" }),
            (error) => error.unconfirmed === true && error.code === "invalid_response"
          );
        }
      );
    }
  });
});

test("N1 PATCH EndpointId 按服务端小写归一化规则比较", async () => {
  await withHarness(async () => {
    await withFetch((url) => {
      assert.match(url, /\/api\/v1\/devices\/HOST-1$/);
      return Promise.resolve(
        jsonResponse(makeDeviceView({ endpoint_id: "host-1", name: "Mixed Case" }))
      );
    }, async () => {
      const record = await patchDevice(
        "https://desk.example",
        "token-a",
        "HOST-1",
        { name: "Mixed Case" }
      );
      assert.equal(record.endpoint_id, "host-1");
      assert.equal(record.name, "Mixed Case");
    });
  });
});

test("Release workflow 使用通配符运行全部 JS 测试", () => {
  const release = readFileSync(new URL("../../.github/workflows/release-web.yml", import.meta.url), "utf8");
  assert.match(release, /node --test tests\/\*\.mjs/);
  assert.doesNotMatch(release, /node --test tests\/web_media_and_stream_test\.mjs/);
});

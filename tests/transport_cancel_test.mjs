// @author kongweiguang
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { NnDeskHybridTransport } from "../web/transport.js";
import { deferred } from "./support/account_session_harness.mjs";

/** 按测试指定的顺序完成握手，模拟旧版 WASM 忽略取消、迟到的状态、视频和控制消息。 */
function fixture(t) {
  const attempts = [];
  const events = [];
  const wasm = {
    get_or_create_browser_identity: () => ({ endpoint_id: "local" }),
    wasm_encode_request_idr: (id, reason) => Uint8Array.of(id, reason),
    NnDeskIrohSession: {
      connect(_cfg, control, video, datagram, status, signal) {
        const gate = deferred();
        const handle = { bootstrap_json: () => "{}", send_control_bytes: t.mock.fn(), close: t.mock.fn() };
        attempts.push({ control, video, datagram, status, signal, gate, handle });
        return gate.promise;
      },
    },
  };
  const transport = new NnDeskHybridTransport({
    onVideoFrame: () => events.push("video"),
    onControlEvent: () => events.push("control"),
    onDisconnected: () => events.push("disconnected"),
  }, wasm);
  t.after(() => transport.close());
  return { transport, attempts, events };
}

const opts = { endpointId: "host", forceRelay: true };

/** 只关心连接后的行为时立即完成本轮握手。 */
async function connectReady({ transport, attempts }) {
  const ready = transport.connect(opts);
  const { gate, handle } = attempts.at(-1);
  gate.resolve(handle);
  await ready;
  return handle;
}

test("页面启动后的首个关键帧请求不被吞掉，后续逐屏节流 200 ms", async (t) => {
  const f = fixture(t);
  let now = 0;
  t.mock.method(performance, "now", () => now);
  const handle = await connectReady(f);
  f.transport.requestIdrThrottled(0, 4);
  now = 199;
  f.transport.requestIdrThrottled(0, 4);
  f.transport.requestIdrThrottled(1, 4);
  now = 200;
  f.transport.requestIdrThrottled(0, 1);
  const sent = handle.send_control_bytes.mock.calls.map(({ arguments: [packet] }) => [...packet]);
  assert.deepEqual(sent, [[0, 4], [1, 4], [0, 1]]);
});

test("快速重连不会继承旧会话的关键帧节流和时延", async (t) => {
  const f = fixture(t);
  t.mock.method(performance, "now", () => 1000);
  const old = await connectReady(f);
  f.attempts[0].control({ Pong: { client_ts_us: 960_000 } });
  f.attempts[0].video(1, 1, 0, 1, 1, 2000);
  f.transport.requestIdrThrottled(0);
  assert.equal(old.send_control_bytes.mock.callCount(), 1);
  assert.equal(f.transport.rttMs, 40);
  assert.equal(f.transport.lastHostEncodeUs, 2000);
  f.transport.close();
  const current = await connectReady(f);
  f.transport.requestIdrThrottled(0);
  assert.equal(current.send_control_bytes.mock.callCount(), 1);
  assert.equal(f.transport.rttMs, 0);
  assert.equal(f.transport.lastHostEncodeUs, 0);
});

test("取消后立即重连，旧握手迟到时只关闭自己的句柄", async (t) => {
  const { transport, attempts, events } = fixture(t);
  const cancelled = transport.connect(opts);
  const first = attempts[0];
  transport.close();
  assert.equal(first.signal.aborted, true);
  const current = transport.connect(opts);
  const second = attempts[1];
  first.status("disconnected", "old");
  first.video();
  first.control({ HostInfo: {} });
  first.gate.resolve(first.handle);
  await assert.rejects(cancelled, /连接已取消/);
  second.gate.resolve(second.handle);
  await current;
  assert.deepEqual(events, []);
  assert.equal(first.handle.close.mock.callCount(), 1);
  assert.equal(second.handle.close.mock.callCount(), 0);
  assert.equal(second.signal.aborted, false);
  transport.close();
  assert.equal(second.handle.close.mock.callCount(), 1);
});

test("已连接的旧会话关闭后，晚到的断连通知不能中止下一次握手", async (t) => {
  const { transport, attempts, events } = fixture(t);
  const ready = transport.connect(opts);
  const first = attempts[0];
  first.gate.resolve(first.handle);
  await ready;
  transport.close();
  const current = transport.connect(opts);
  const second = attempts[1];
  first.status("disconnected", "old");
  second.gate.resolve(second.handle);
  await current;
  assert.deepEqual(events, []);
  assert.equal(second.handle.close.mock.callCount(), 0);
});

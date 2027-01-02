// @author kongweiguang
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { sanitizeRelayUrlsForPage } from "../web/api.js";
import { buildProfileUpdate } from "../web/transport.js";

const origin = "https://desk.example";
const page = { pageOrigin: origin, pageProtocol: "https:", serverUrl: origin };

test("会话内切换 8、14、30 Mbps 使用协议支持的档位并保留其余选项", () => {
  for (const [maxBitrateKbps, preset] of [[8000, "Custom"], [14000, "Balanced"], [30000, "Custom"]]) {
    for (const targetFps of [30, 60]) {
      for (const useHevc of [false, true]) {
        const audioEnabled = targetFps === 60;
        const { UpdateProfile: profile } = buildProfileUpdate({ maxBitrateKbps, targetFps, useHevc, audioEnabled });
        assert.equal(profile.quality_preset, preset);
        assert.equal(profile.max_bitrate_kbps, maxBitrateKbps);
        assert.equal(profile.min_bitrate_kbps, 2000);
        assert.equal(profile.target_fps, targetFps);
        assert.equal(profile.preferred_codec, useHevc ? "Hevc" : "H264");
        assert.equal(profile.audio_enabled, audioEnabled);
        assert.equal(profile.clipboard_sync, true);
      }
    }
  }
});

test("同源网关根地址与 /relay 只拨一次，保留设备通告的根地址和独立中继", () => {
  const relay = origin + "/relay";
  const other = "https://backup.example/relay";
  for (const root of [origin, origin + "/"]) {
    assert.deepEqual(sanitizeRelayUrlsForPage([root, relay + "/", other], page), [root, other]);
  }
  assert.deepEqual(sanitizeRelayUrlsForPage([origin, origin + "/"], page), [origin]);
  assert.deepEqual(sanitizeRelayUrlsForPage([relay + "/"], page), [relay]);
  assert.deepEqual(sanitizeRelayUrlsForPage([], page), [relay]);
  const custom = origin + "/regional";
  const scoped = relay + "?token=example";
  assert.deepEqual(sanitizeRelayUrlsForPage([origin, scoped, other], {
    ...page, customRelayUrl: custom,
  }), [custom, origin, scoped, other]);
  assert.deepEqual(sanitizeRelayUrlsForPage([other], page), [relay, other]);
});

test("同源中继按 URL 语义识别默认端口与大小写，保留路径、查询参数和独立端口", () => {
  const root = "https://DESK.example:443/";
  const relay = origin + "/relay";
  const external = "https://backup.example";
  const separate = [origin + ":3443", relay + "?key=one", relay + "?key=two", origin + "/region"];
  assert.deepEqual(
    sanitizeRelayUrlsForPage([external, root, origin, root + "relay/", ...separate], page),
    [root, external, ...separate],
  );
  assert.deepEqual(sanitizeRelayUrlsForPage([root + "relay/"], page), [relay]);
});

test("环回候选不能把已过滤的明文或无效自定义中继重新插回 HTTPS 列表", () => {
  const relay = origin + "/relay";
  for (const customRelayUrl of ["http://127.0.0.1:3340", "http://backup.example", "invalid"]) {
    assert.deepEqual(
      sanitizeRelayUrlsForPage(["http://localhost:3340"], { ...page, customRelayUrl }),
      [relay],
    );
  }
});

test("网页与自建服务不同源时，仅合并已知网关的根地址与 /relay", () => {
  const serverUrl = "https://gateway.example";
  const other = "https://backup.example";
  const scoped = [serverUrl + "/relay?token=one", serverUrl + ":444/relay", other, other + "/relay"];
  const urls = sanitizeRelayUrlsForPage([
    serverUrl + "/relay/", serverUrl + "/", ...scoped,
    "https://BACKUP.example:443/relay", other + "/relay",
  ], { ...page, serverUrl });
  assert.deepEqual(urls, [serverUrl + "/", origin + "/relay", ...scoped]);
});

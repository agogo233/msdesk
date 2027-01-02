// @author kongweiguang
// nnDesk Web Service Worker：基于构建内容哈希原子绑定缓存版本，绝不拦截 /api/v1/* 与 /relay*。
// 策略：HTML / JS / CSS 一律 Network-First（借助服务端 ETag/Last-Modified 校验）防新旧混配；
// 携带当前构建哈希 `?v=<BUILD_ID>` 的 `.wasm` 走安全 Cache-First 秒开，未匹配哈希走 Network-First。

const BUILD_ID = "__NNDESK_BUILD_ID__";
const CACHE_NAME = `nndesk-web-v3-${BUILD_ID}`;
const PRECACHE_URLS = [
  "./",
  "./index.html",
  "./popup.html",
  "./popup.js",
  "./styles.css",
  "./api.js",
  "./api_http.js",
  "./api_logout.js",
  "./api_session.js",
  "./device_projection.js",
  "./auth_form.js",
  "./cursor.js",
  "./diag_probe.js",
  "./webrtc_bulk.js",
  "./webrtc_p2p.js",
  "./transport.js",
  "./takeover_modal.js",
  "./media_audio.js",
  "./media_codec.js",
  "./media.js",
  "./video_stats.js",
  "./pixel_view.js",
  "./files.js",
  "./input_ime.js",
  "./input.js",
  "./wheel.js",
  "./popout.js",
  "./ui_icons.js",
  "./ui_console.js",
  "./ui_device_manage.js",
  "./ui_device_mutations.js",
  "./ui_device_session.js",
  "./ui_device_sync.js",
  "./ui_devices.js",
  "./ui_session_drawer.js",
  "./ui_session_panels.js",
  "./ui.js",
  "./manifest.webmanifest",
  "./assets/nndesk-logo.svg",
];

// 安装阶段以 `cache: "no-cache"` 预缓存同版本外壳并立即激活，确保发版后 JS 胶水与 WASM 原子切换。
self.addEventListener("install", (event) => {
  event.waitUntil(
    caches
      .open(CACHE_NAME)
      .then((cache) =>
        Promise.all(
          PRECACHE_URLS.map((url) =>
            fetch(new Request(url, { cache: "no-cache" }))
              .then((resp) => (resp.ok ? cache.put(url, resp) : undefined))
              .catch(() => {})
          )
        )
      )
      .then(() => self.skipWaiting())
  );
});

// 激活阶段清理旧构建哈希缓存并接管当前页。
self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(
          keys
            .filter((k) => k.startsWith("nndesk-web-") && k !== CACHE_NAME)
            .map((k) => caches.delete(k))
        )
      )
      .then(() => self.clients.claim())
  );
});

/**
 * Network-First 策略：优先向服务端校验最新响应（`cache: "no-cache"` 复用 ETag），仅离线时回退缓存。
 */
async function networkFirst(req) {
  const cache = await caches.open(CACHE_NAME);
  try {
    const fresh = await fetch(new Request(req, { cache: "no-cache" }));
    if (fresh && fresh.ok) cache.put(req, fresh.clone());
    return fresh;
  } catch {
    return (await cache.match(req)) || Response.error();
  }
}

self.addEventListener("fetch", (event) => {
  const req = event.request;
  if (req.method !== "GET") return;

  const url = new URL(req.url);
  if (url.origin !== self.location.origin) return;
  if (url.pathname.startsWith("/api/") || url.pathname.startsWith("/relay")) return;

  // 仅当 `.wasm` 请求携带与当前构建完全一致的内容哈希 `?v=<BUILD_ID>` 时允许 Cache-First 秒开
  const hasMatchingBuildHash =
    !BUILD_ID.startsWith("__") && url.searchParams.get("v") === BUILD_ID;
  if (url.pathname.endsWith(".wasm") && hasMatchingBuildHash) {
    event.respondWith(
      caches.open(CACHE_NAME).then(async (cache) => {
        const cached = await cache.match(req);
        if (cached) return cached;
        const fresh = await fetch(req);
        if (fresh && fresh.ok) cache.put(req, fresh.clone());
        return fresh;
      })
    );
    return;
  }

  // HTML / JS / CSS / 未带版本哈希的 WASM 全部 Network-First，杜绝发版新旧混配崩溃
  event.respondWith(networkFirst(req));
});

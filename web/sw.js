// @author kongweiguang
// nnDesk Web Service Worker：缓存静态 UI 资源与按需懒加载的 WASM 内核，绝不拦截 /api/v1/* 与 /relay*。

const CACHE_NAME = "nndesk-web-v0.1.10";
const PRECACHE_URLS = [
  "./",
  "./index.html",
  "./popup.html",
  "./styles.css",
  "./api.js",
  "./webrtc_p2p.js",
  "./transport.js",
  "./media_codec.js",
  "./media.js",
  "./files.js",
  "./input.js",
  "./popout.js",
  "./ui_console.js",
  "./ui_session_panels.js",
  "./ui.js",
  "./manifest.webmanifest",
  "./assets/nndesk-logo.svg",
];

// 安装阶段预缓存核心外壳，保持首次打开轻量化；WASM 二进制留待首次连接时按需缓存。
self.addEventListener("install", (event) => {
  event.waitUntil(
    caches
      .open(CACHE_NAME)
      .then((cache) => cache.addAll(PRECACHE_URLS).catch(() => {}))
      .then(() => self.skipWaiting())
  );
});

// 激活阶段清理旧版本缓存并立即接管当前页。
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

// 请求策略：API 与 /relay 透传；HTML 优先网络确保新版立即生效；WASM 优先缓存实现二次秒开。
self.addEventListener("fetch", (event) => {
  const req = event.request;
  if (req.method !== "GET") return;

  const url = new URL(req.url);
  if (url.origin !== self.location.origin) return;
  if (url.pathname.startsWith("/api/") || url.pathname.startsWith("/relay")) return;

  if (req.mode === "navigate" || url.pathname.endsWith(".html") || url.pathname.endsWith("/")) {
    event.respondWith(
      caches.open(CACHE_NAME).then(async (cache) => {
        try {
          const fresh = await fetch(req);
          if (fresh && fresh.ok) cache.put(req, fresh.clone());
          return fresh;
        } catch {
          return (await cache.match(req)) || Response.error();
        }
      })
    );
    return;
  }

  if (url.pathname.endsWith(".wasm")) {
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

  event.respondWith(
    caches.open(CACHE_NAME).then(async (cache) => {
      const cached = await cache.match(req);
      const net = fetch(req)
        .then((resp) => {
          if (resp && resp.ok) cache.put(req, resp.clone());
          return resp;
        })
        .catch(() => cached);
      return cached || net;
    })
  );
});

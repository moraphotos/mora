const CACHE = "mora-shell-v1";
const icons = new Set(["/mora-icon.svg", "/mora-icon-dark.svg", "/apple-touch-icon.png", "/icon-192.png", "/icon-512.png"]);
const hashed = /^\/assets\/[\w.-]+-[\w-]{8,}\.(?:js|mjs|css|woff2?|png|svg|webp)$/;

// Cache only the public shell. Save its entry files before replacing the offline HTML.
async function saveShell(response) {
  if (!response.ok || response.redirected || !response.headers.get("content-type")?.includes("text/html")) return;
  const cache = await caches.open(CACHE);
  const html = await response.clone().text();
  const entries = [...html.matchAll(/(?:src|href)="(\/assets\/[^"]+)"/g)].map(m => m[1]).filter(path => hashed.test(path));
  if (!entries.length) return;
  await Promise.all(entries.map(async path => {
    if (!await cache.match(path)) await cache.add(path);
  }));
  await cache.put("/", response);
}

self.addEventListener("install", event => {
  event.waitUntil(fetch("/", { cache: "reload" }).then(saveShell));
});

self.addEventListener("activate", event => {
  event.waitUntil(caches.keys().then(keys => Promise.all(
    keys.filter(key => key.startsWith("mora-shell-") && key !== CACHE).map(key => caches.delete(key))
  )));
});

self.addEventListener("fetch", event => {
  const request = event.request;
  const url = new URL(request.url);
  if (request.method !== "GET" || url.origin !== self.location.origin ||
      /^\/(api|maps)(\/|$)/.test(url.pathname) || request.headers.has("range")) return;

  if (request.mode === "navigate") {
    const network = fetch(request);
    if (url.pathname === "/" && !url.search) {
      event.waitUntil(network.then(response => saveShell(response.clone())).catch(() => {}));
    }
    event.respondWith(network.catch(async () =>
      (await caches.match("/", { cacheName: CACHE })) ?? Response.error()
    ));
  } else if (!url.search && (hashed.test(url.pathname) || icons.has(url.pathname))) {
    event.respondWith((async () => {
      const cache = await caches.open(CACHE).catch(() => null);
      const cached = await cache?.match(request).catch(() => null);
      if (cached) return cached;
      const response = await fetch(request);
      if (response.ok && !response.redirected && !response.headers.get("content-type")?.includes("text/html")) {
        await cache?.put(request, response.clone()).catch(() => {});
      }
      return response;
    })());
  }
});

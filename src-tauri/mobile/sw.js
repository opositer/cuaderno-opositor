/* Service worker: guarda la webapp para que se abra sin conexión. Los datos se guardan en la
   propia página y los audios de la clase en la caché «clase-media-v1» (que no se toca aquí). */
const SHELL = 'shell-v1';
const FILES = ['/', '/app.js', '/app.css', '/manifest.webmanifest', '/apple-touch-icon.png', '/icon-180.png', '/icon-192.png', '/icon-512.png'];

self.addEventListener('install', e => {
  e.waitUntil(caches.open(SHELL).then(c => c.addAll(FILES)).then(() => self.skipWaiting()));
});
self.addEventListener('activate', e => {
  e.waitUntil(caches.keys().then(keys => Promise.all(keys.filter(k => k.startsWith('shell-') && k !== SHELL).map(k => caches.delete(k)))).then(() => self.clients.claim()));
});
self.addEventListener('fetch', e => {
  const req = e.request, url = new URL(req.url);
  if (req.method !== 'GET' || url.origin !== location.origin) return;
  if (url.pathname.startsWith('/api/') || url.pathname.startsWith('/media/')) return; // red directa
  // Primero la red (para tener siempre la última versión); sin conexión, lo guardado.
  const key = req.mode === 'navigate' ? '/' : url.pathname;
  e.respondWith((async () => {
    try {
      const r = await fetch(req);
      if (r.ok && (req.mode === 'navigate' || FILES.includes(url.pathname))) {
        const c = await caches.open(SHELL);
        await c.put(key, r.clone());
      }
      return r;
    } catch (err) {
      const hit = await caches.match(key, { ignoreSearch: true });
      if (hit) return hit;
      throw err;
    }
  })());
});

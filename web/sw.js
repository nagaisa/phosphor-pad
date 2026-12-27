// Keeps a copy of the deck's own files, so a deck added to the home screen still opens while the
// computer is off or starting up (it then shows that it's waiting, and connects once it can).
// Only on a secure address (https, or localhost). Always asks the computer first: the files it
// has are the ones used. The copy is only for when it doesn't answer in time.

const CACHE = 'phosphor-shell-1';
const WAIT = 3000; // ms before giving up on the computer for now
const LIVE = ['/api/', '/ws', '/p/', '/uploads/', '/iconpacks/', '/phosphor-ca.crt', '/sw.js'];

self.addEventListener('install', (e) => {
  e.waitUntil((async () => {
    const c = await caches.open(CACHE);
    // the start page lists every script it needs (modulepreload), so that is the list to keep
    const res = await fetch('/', { cache: 'no-cache' });
    const html = await res.clone().text();
    await c.put('/', res);
    const files = [...html.matchAll(/(?:href|src)="(\/[^"]+)"/g)].map((m) => m[1]).filter((u) => !LIVE.some((p) => u.startsWith(p)));
    await Promise.all(files.map((u) => fetch(u, { cache: 'no-cache' }).then((r) => (r.ok ? c.put(u, r) : null)).catch(() => {})));
    await self.skipWaiting();
  })());
});

self.addEventListener('activate', (e) => {
  e.waitUntil((async () => {
    for (const k of await caches.keys()) if (k !== CACHE) await caches.delete(k);
    await self.clients.claim();
  })());
});

/** Scripts and styles live under their version (/v/<build>/…): once a newer one is kept, the older go. */
async function prune(c, key) {
  const now = key.split('/')[2];
  for (const r of await c.keys()) {
    const p = new URL(r.url).pathname;
    if (p.startsWith('/v/') && p.split('/')[2] !== now) await c.delete(r);
  }
}

/** The same for a theme pack's files (/themepacks/<id>@<build>/…). */
async function prunePack(c, key) {
  const [id, build] = key.split('/')[2].split('@');
  for (const r of await c.keys()) {
    const [, dir, pack = ''] = new URL(r.url).pathname.split('/');
    if (dir === 'themepacks' && pack.startsWith(`${id}@`) && pack !== `${id}@${build}`) await c.delete(r);
  }
}

self.addEventListener('fetch', (e) => {
  const req = e.request;
  const url = new URL(req.url);
  if (req.method !== 'GET' || url.origin !== location.origin || LIVE.some((p) => url.pathname.startsWith(p))) return;
  const key = req.mode === 'navigate' ? '/' : url.pathname;
  e.respondWith((async () => {
    const c = await caches.open(CACHE);
    const net = fetch(req).then((r) => {
      if (r.ok) c.put(key, r.clone()).then(() => (key.startsWith('/v/') ? prune(c, key) : key.startsWith('/themepacks/') ? prunePack(c, key) : null)).catch(() => {});
      return r;
    });
    net.catch(() => {}); // answered from the copy: a late failure is expected
    const kept = await c.match(key);
    if (!kept) return net;
    // the computer's answer if it comes quickly; otherwise the kept copy (the answer still updates it)
    const late = new Promise((ok) => setTimeout(() => ok(null), WAIT));
    try {
      return (await Promise.race([net, late])) || kept;
    } catch {
      return kept;
    }
  })());
});

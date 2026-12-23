/* ============================================================================
   Apex Maint — Service Worker (PWA & Cache Hors-ligne)
   Règles impératives :
   - Fichiers statiques mis en cache pour fonctionnement hors ligne.
   - JAMAIS de mise en cache des requêtes /api/ (gérées via IndexedDB).
   - Détection de nouvelle version sans forcer le rechargement en pleine saisie.
   ============================================================================ */
'use strict';

const CACHE_NAME = 'apex-maint-v0.9.1-a66f7ddc';

const STATIC_ASSETS = [
  '/',
  '/index.html',
  '/styles.css',
  '/print.css',
  '/theme.js',
  '/app.js',
  '/gmao.js',
  '/import.js',
  '/offline.js',
  '/manifest.webmanifest',
  '/icons/icon-192.png',
  '/icons/icon-512.png',
  '/icons/icon-512-maskable.png',
  '/icons/icon.svg',
  '/vendor/jsqr/jsQR.js'
];

self.addEventListener('install', event => {
  // Tout ou rien : si un seul fichier manque, l'installation échoue et l'ancienne version reste
  // en service. « reload » écarte le cache HTTP, qui pourrait mêler deux versions.
  event.waitUntil(
    caches.open(CACHE_NAME).then(cache =>
      cache.addAll(STATIC_ASSETS.map(path => new Request(path, { cache: 'reload' }))))
  );
});

self.addEventListener('activate', event => {
  event.waitUntil(
    caches.keys().then(keys => {
      return Promise.all(
        keys.filter(k => k !== CACHE_NAME).map(k => caches.delete(k))
      );
    }).then(() => self.clients.claim())
  );
});

self.addEventListener('fetch', event => {
  const url = new URL(event.request.url);

  // RÈGLE : JAMAIS de mise en cache du Service Worker pour les routes /api/
  if (url.pathname.startsWith('/api/')) {
    return;
  }

  // Ne pas intercepter les requêtes non-GET
  if (event.request.method !== 'GET') {
    return;
  }

  // La page et ses fichiers viennent tous du cache de cette version, jamais rafraîchi fichier
  // par fichier : une nouvelle version arrive entière, avec un nouveau CACHE_NAME.
  const navigation = event.request.mode === 'navigate';
  if (!navigation && !STATIC_ASSETS.includes(url.pathname)) {
    return;
  }

  event.respondWith(
    caches.open(CACHE_NAME).then(async cache => {
      const path = navigation && url.pathname === '/' ? '/index.html' : url.pathname;
      const cached = await cache.match(path);
      if (cached) return cached;
      return fetch(event.request).catch(async error => {
        if (!navigation) throw error;
        return await cache.match('/index.html') || new Response('Hors-ligne : interface non disponible en cache.', {
          status: 503,
          headers: { 'Content-Type': 'text/plain; charset=utf-8' }
        });
      });
    })
  );
});

self.addEventListener('message', event => {
  if (event.data && event.data.type === 'SKIP_WAITING') {
    self.skipWaiting();
  }
});

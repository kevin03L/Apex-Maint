'use strict';
/* Service worker, délais réseau, déconnexion hors ligne et double envoi. */
const test = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const statique = path.join(__dirname, '..', 'static');
const lire = file => fs.readFileSync(path.join(statique, file), 'utf8');
const app = lire('app.js');
const sw = lire('sw.js');
const assets = [...sw.split('const STATIC_ASSETS = [')[1].split('];')[0].matchAll(/'([^']+)'/g)].map(m => m[1]);

/** Portion d'app.js comprise entre deux repères. */
const extrait = (debut, fin) => app.slice(app.indexOf(debut), app.indexOf(fin));

/** Charge le service worker avec un cache et un réseau simulés. */
function worker({ cached = {}, addAll = async () => {}, network = async () => 'réseau' } = {}) {
  const listeners = {};
  const fetched = [];
  const cache = { addAll, match: async key => cached[key], put: async () => {} };
  vm.runInNewContext(sw, {
    self: { addEventListener: (name, cb) => { listeners[name] = cb; }, clients: {} },
    caches: { open: async () => cache, match: async request => cached[new URL(request.url).pathname], keys: async () => [] },
    fetch: async request => { fetched.push(request.url); return network(); },
    Request: class { constructor(url, options) { this.url = url; this.cache = options && options.cache; } },
    Response: class { constructor(body, options) { this.body = body; this.status = options.status; } },
    URL, console
  });
  const fetchEvent = (pathname, mode = 'no-cors') => {
    let answer;
    listeners.fetch({
      request: { url: `http://localhost${pathname}`, method: 'GET', mode },
      respondWith: value => { answer = value; }
    });
    return answer;
  };
  const install = () => {
    let done;
    listeners.install({ waitUntil: value => { done = value; } });
    return done;
  };
  return { fetchEvent, install, fetched };
}

test('Le pré-chargement est tout ou rien et ignore le cache HTTP', async () => {
  await assert.rejects(worker({ addAll: async () => { throw new Error('404'); } }).install());
  let requests;
  await worker({ addAll: async list => { requests = list; } }).install();
  assert.equal(requests.length, assets.length);
  assert.ok(requests.every(r => r.cache === 'reload'));
});

test('La page et ses fichiers viennent du même cache, sans rafraîchissement isolé', async () => {
  const { fetchEvent, fetched } = worker({ cached: { '/index.html': 'page en cache', '/app.js': 'app en cache' } });
  assert.equal(await fetchEvent('/', 'navigate'), 'page en cache');
  assert.equal(await fetchEvent('/app.js'), 'app en cache');
  assert.deepEqual(fetched, [], 'aucune requête de revalidation');
  assert.equal(fetchEvent('/api/health'), undefined);
  assert.equal(fetchEvent('/vendor/jsqr/LICENSE'), undefined);
});

test('Une navigation inconnue sans réseau retombe sur la page en cache', async () => {
  const { fetchEvent } = worker({
    cached: { '/index.html': 'page en cache' },
    network: async () => { throw new TypeError('réseau'); }
  });
  assert.equal(await fetchEvent('/inconnue', 'navigate'), 'page en cache');
});

test('CACHE_NAME porte l’empreinte des fichiers mis en cache', () => {
  const hash = crypto.createHash('sha256');
  for (const asset of assets.filter(a => a !== '/')) {
    const content = fs.readFileSync(path.join(statique, asset));
    hash.update(asset);
    hash.update(asset.endsWith('.png') ? content : content.toString('utf8').replace(/\r\n/g, '\n'));
  }
  const expected = hash.digest('hex').slice(0, 8);
  const name = /const CACHE_NAME = '([^']+)'/.exec(sw)[1];
  assert.ok(name.endsWith(`-${expected}`), `static/ a changé : terminer CACHE_NAME par « -${expected} » dans sw.js`);
});

test('Chaque envoi de la file porte un délai maximal', async () => {
  const offline = require('../static/offline.js');
  let options;
  // Base minimale : une opération en attente, aucun conflit.
  const op = { id: 'op', url: '/api/x', method: 'POST', status: 'pending', created_at: 'a', user_id: 'u' };
  const request = result => {
    const req = {};
    queueMicrotask(() => { req.result = result; req.onsuccess(); });
    return req;
  };
  offline.setOfflineDBInstance({
    transaction: () => ({
      objectStore: () => ({ index: () => ({ getAll: status => request(status === 'pending' ? [op] : []) }) })
    })
  });
  try {
    const report = await offline.syncOutbox(async (_url, o) => {
      options = o;
      throw new DOMException('délai dépassé', 'TimeoutError');
    }, 'u', 's');
    assert.ok(options.signal instanceof AbortSignal);
    assert.equal(report.stoppedReason, 'NETWORK_ERROR');
  } finally {
    offline.setOfflineDBInstance(null);
  }
});

test('api() borne les lectures, pas les écritures', async () => {
  const seen = [];
  const context = vm.createContext({
    state: {}, AbortSignal, FormData, Blob,
    fetch: async (_path, options) => { seen.push(options.signal); return { status: 204, ok: true }; }
  });
  vm.runInContext(extrait('const API_READ_TIMEOUT_MS', '/**\n * Télécharge un fichier'), context);
  await vm.runInContext("api('/api/a')", context);
  await vm.runInContext("api('/api/b', { method: 'POST', body: {} })", context);
  assert.ok(seen[0] instanceof AbortSignal);
  assert.equal(seen[1], undefined);
});

test('Une déconnexion sans serveur est rejouée avant de reprendre la session', async () => {
  const stored = new Map();
  let reachable = false;
  const calls = [];
  const context = vm.createContext({
    localStorage: {
      getItem: k => stored.get(k) ?? null,
      setItem: (k, v) => stored.set(k, v),
      removeItem: k => stored.delete(k)
    },
    api: async url => {
      calls.push(url);
      if (!reachable) throw Object.assign(new Error('injoignable'), { status: 0 });
    }
  });
  vm.runInContext(extrait('const PENDING_LOGOUT_KEY', '/** Durée pendant laquelle l\'application'), context);
  assert.equal(await vm.runInContext('finishPendingLogout()', context), true);
  assert.deepEqual(calls, []);
  vm.runInContext('setPendingLogout(true)', context);
  assert.equal(await vm.runInContext('finishPendingLogout()', context), false);
  reachable = true;
  assert.equal(await vm.runInContext('finishPendingLogout()', context), true);
  assert.equal(stored.size, 0);
  assert.equal(calls.length, 2);
});

test('Un tableau de bord chargé trop tard ne touche pas à l’écran suivant', async () => {
  let touched = false;
  const container = { isConnected: true };
  const context = vm.createContext({
    state: {},
    document: {
      getElementById: () => container,
      querySelector: () => { touched = true; return null; }
    },
    api: async () => { container.isConnected = false; return { widgets: [] }; },
    renderDashboardGrid: () => { touched = true; }
  });
  vm.runInContext('async ' + extrait('function loadDashboard()', 'async function loadDashboardWidgetData'), context);
  await vm.runInContext('loadDashboard()', context);
  assert.equal(touched, false);
});

test('Un second envoi du même formulaire est ignoré tant que le premier dure', async () => {
  const context = vm.createContext({});
  vm.runInContext(extrait('async function onceAtATime', 'function handleGlobalSubmit'), context);
  const form = { dataset: {} };
  let runs = 0;
  let release;
  context.form = form;
  context.task = () => { runs++; return new Promise(done => { release = done; }); };
  const first = vm.runInContext('onceAtATime(form, task)', context);
  await vm.runInContext('onceAtATime(form, task)', context);
  assert.equal(runs, 1);
  release();
  await first;
  assert.equal(form.dataset.busy, undefined);
});

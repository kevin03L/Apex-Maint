/* ============================================================================
   Apex Maint — Essai de bout en bout du mode hors ligne dans un vrai navigateur.
   Pilote un Chrome ou un Edge installé par son protocole de débogage (aucune dépendance),
   contre un moteur temporaire qui est réellement arrêté pendant la coupure.

     cargo build --release -p apex-server
     node tests/e2e/hors-ligne.mjs

   Variables facultatives : APEX_MAINT_BIN (moteur), APEX_MAINT_BROWSER (navigateur).
   Node 22 ou plus récent.
   ============================================================================ */
import { spawn } from 'node:child_process';
import { strict as assert } from 'node:assert';
import { copyFileSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');
const exe = process.platform === 'win32' ? '.exe' : '';
const engine = process.env.APEX_MAINT_BIN || join(root, 'target', 'release', `apex-maint${exe}`);
const browser = process.env.APEX_MAINT_BROWSER || [
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
  '/usr/bin/google-chrome', '/usr/bin/chromium', '/usr/bin/chromium-browser',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
].find(existsSync);

const sleep = ms => new Promise(done => setTimeout(done, ms));
async function until(label, probe, timeout = 15000) {
  const end = Date.now() + timeout;
  let last;
  while (Date.now() < end) {
    try { last = await probe(); if (last) return last; } catch (error) { last = error.message; }
    await sleep(150);
  }
  throw new Error(`Délai dépassé : ${label} (${JSON.stringify(last)})`);
}
const freePort = () => new Promise(done => {
  const server = createServer().listen(0, '127.0.0.1', () => {
    const { port } = server.address();
    server.close(() => done(port));
  });
});
const step = text => console.log(`ok - ${text}`);

assert.ok(existsSync(engine), `Moteur introuvable : ${engine} (cargo build --release -p apex-server)`);
assert.ok(browser, 'Aucun Chrome ni Edge trouvé : définissez APEX_MAINT_BROWSER');

const work = mkdtempSync(join(tmpdir(), 'apex-e2e-'));
const port = await freePort();
const base = `http://localhost:${port}`;
const config = join(work, 'apex-maint.toml');
// Copie du moteur : une recompilation ne doit pas être bloquée par l'essai.
const binary = join(work, `apex-maint${exe}`);
copyFileSync(engine, binary);
writeFileSync(config, [
  'config_version = 1', '[instance]', 'name = "Essai hors ligne"',
  '[server]', 'bind = "127.0.0.1"', `port = ${port}`,
  '[paths]', `web_dir = '${join(root, 'static')}'`,
  '[logging]', 'level = "warn"', 'file_enabled = false',
  '[demo]', 'enabled = true', ''
].join('\n'));

const processes = [];
let server;
async function startServer() {
  server = spawn(binary, ['run', '--config', config], { cwd: work, stdio: 'ignore' });
  processes.push(server);
  await until('démarrage du moteur', async () => (await fetch(`${base}/api/health`)).ok, 30000);
}
async function stopServer() {
  const exited = new Promise(done => server.once('exit', done));
  server.kill();
  await exited;
}

/** Session HTTP directe, pour préparer les données et vérifier le serveur. */
async function session(username, password) {
  const login = await fetch(`${base}/api/auth/login`, {
    method: 'POST', headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ username, password })
  });
  assert.equal(login.status, 200, `connexion ${username}`);
  const cookie = login.headers.get('set-cookie').split(';')[0];
  return async (path, method = 'GET', body) => {
    const response = await fetch(base + path, {
      method,
      headers: { Cookie: cookie, ...(body ? { 'Content-Type': 'application/json' } : {}) },
      body: body ? JSON.stringify(body) : undefined
    });
    const text = await response.text();
    assert.ok(response.ok, `${method} ${path} : ${response.status} ${text}`);
    return text ? JSON.parse(text) : null;
  };
}

/** Onglet du navigateur piloté par le protocole de débogage. */
async function openPage() {
  const profile = join(work, 'profil');
  const child = spawn(browser, [
    '--headless=new', '--remote-debugging-port=0', `--user-data-dir=${profile}`,
    '--no-first-run', '--no-default-browser-check', '--disable-gpu', 'about:blank'
  ], { stdio: 'ignore' });
  processes.push(child);
  const debugPort = await until('navigateur', () =>
    readFileSync(join(profile, 'DevToolsActivePort'), 'utf8').split('\n')[0]);
  const target = await until('onglet', async () =>
    (await (await fetch(`http://127.0.0.1:${debugPort}/json/list`)).json()).find(t => t.type === 'page'));
  const socket = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((done, fail) => { socket.onopen = done; socket.onerror = fail; });
  let id = 0;
  const waiting = new Map();
  const logs = [];
  socket.onmessage = event => {
    const message = JSON.parse(event.data);
    if (message.id) {
      waiting.get(message.id)?.(message);
      waiting.delete(message.id);
    } else if (message.method === 'Runtime.exceptionThrown') {
      const detail = message.params.exceptionDetails;
      logs.push(`exception : ${detail.exception?.description || detail.text}`);
    } else if (message.method === 'Log.entryAdded') {
      logs.push(`${message.params.entry.source} : ${message.params.entry.text}`);
    } else if (message.method === 'Runtime.consoleAPICalled' && message.params.type === 'error') {
      logs.push(`console : ${message.params.args.map(a => a.value ?? a.description).join(' ')}`);
    }
  };
  const send = (method, params = {}) => new Promise((done, fail) => {
    const current = ++id;
    waiting.set(current, message => message.error ? fail(new Error(message.error.message)) : done(message.result));
    socket.send(JSON.stringify({ id: current, method, params }));
  });
  const evaluate = async expression => {
    const result = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (result.exceptionDetails) {
      throw new Error(result.exceptionDetails.exception?.description || result.exceptionDetails.text);
    }
    return result.result.value;
  };
  for (const domain of ['Runtime', 'Log', 'Page', 'Network']) await send(`${domain}.enable`);
  await send('Page.addScriptToEvaluateOnNewDocument', {
    source: `window.__csp = []; addEventListener('securitypolicyviolation',
      e => __csp.push(e.violatedDirective + ' ' + e.blockedURI));`
  });
  return {
    logs, send, evaluate,
    close: () => socket.close(),
    wait: (label, expression) => until(label, () => evaluate(expression)),
    network: offline => send('Network.emulateNetworkConditions',
      { offline, latency: 0, downloadThroughput: -1, uploadThroughput: -1 })
  };
}

let page;
try {
  await startServer();
  const chief = await session('responsable', 'demo1234');
  const tech = await session('technicien', 'demo1234');
  const me = (await tech('/api/auth/me')).user;
  const equipment = (await chief('/api/equipments', 'POST', { code: 'E2E-1', name: 'Presse d’essai' })).id;
  const plan = await chief('/api/maintenance/plans', 'POST', {
    code: 'E2E', title: 'Contrôle hors ligne', equipment_id: equipment, frequency: 'monthly',
    auto_generate: false, anchor_date: '2027-01-01'
  });
  await chief(`/api/maintenance/plans/${plan.id}/operations`, 'PUT', { operations: [
    { label: 'Consigner la machine', required: true }, { label: 'Graisser', required: false }
  ] });
  const inter = (await chief(`/api/maintenance/plans/${plan.id}/generate`, 'POST')).intervention.id;
  await chief(`/api/interventions/${inter}/take`, 'POST', { technician_ids: [me.id] });

  page = await openPage();
  await page.send('Page.navigate', { url: base });
  await page.wait('écran de connexion', `!!document.querySelector('#authContent [name=password]')`);
  await page.evaluate(`(() => {
    const form = document.querySelector('#authContent form');
    form.querySelector('input:not([type=password])').value = 'technicien';
    form.querySelector('[type=password]').value = 'demo1234';
    form.requestSubmit();
  })()`);
  await page.wait('connexion', `typeof state !== 'undefined' && !!state.currentUser`);

  await page.wait('service worker actif', `navigator.serviceWorker.ready.then(r => r.active && r.active.state === 'activated')`);
  await page.send('Page.reload');
  await page.wait('page contrôlée', `!!navigator.serviceWorker.controller && typeof state !== 'undefined' && !!state.currentUser`);
  const sources = readFileSync(join(root, 'static', 'sw.js'), 'utf8');
  const expected = [...sources.split('const STATIC_ASSETS = [')[1].split('];')[0].matchAll(/'([^']+)'/g)].map(m => m[1]);
  await page.wait('cache complet', `caches.keys().then(async keys => {
    const cache = await caches.open(keys[0]);
    const cached = (await cache.keys()).map(r => new URL(r.url).pathname);
    return ${JSON.stringify(expected)}.every(path => cached.includes(path));
  })`);
  await page.wait('instantané local', `ApexOffline.getSnapshotItem('interventions', '${inter}').then(i => !!i && i.checklist.length === 2)`);
  step('service worker enregistré, actif, cache complet et instantané reçu');

  // Coupure réelle : moteur arrêté et navigateur hors ligne, puis réouverture de l'application.
  await stopServer();
  await page.network(true);
  // Un simple changement d'ancre ne rechargerait pas la page : on fixe l'ancre puis on recharge.
  await page.evaluate(`window.__avant = true; location.hash = '#/interventions/${inter}'`);
  await page.send('Page.reload');
  await page.wait('application rouverte hors ligne',
    `!window.__avant && typeof state !== 'undefined' && !!state.currentUser && !!document.querySelector('[data-action="open-complete-intervention"]')`);
  step('application rechargée hors ligne, session et fiche retrouvées');

  await page.evaluate(`document.querySelector('[data-action="open-complete-intervention"]').click()`);
  await page.wait('formulaire de clôture', `!!document.querySelector('#modalCompleteForm [data-check-id]')`);
  await page.evaluate(`(() => {
    const form = document.getElementById('modalCompleteForm');
    form.solution_report.value = 'Contrôle effectué hors ligne';
    form.symptom.value = 'Bruit';
    if (form.my_duration_minutes) form.my_duration_minutes.value = '25';
    form.requestSubmit();
  })()`);
  await page.wait('refus de la clôture incomplète',
    `document.getElementById('modalCompleteFormErrorBoxText').textContent.includes('obligatoires')`);
  assert.equal(await page.evaluate(`ApexOffline.getAllOperations().then(o => o.length)`), 0,
    'une clôture incomplète ne doit rien mettre en file');
  step('clôture incomplète refusée sans rien mettre en file');

  await page.evaluate(`(() => {
    const form = document.getElementById('modalCompleteForm');
    form.querySelector('[data-check-id][data-required="1"]').checked = true;
    form.requestSubmit();
  })()`);
  const queued = await page.wait('clôture en file', `ApexOffline.getAllOperations().then(o =>
    o.some(x => x.type === 'complete_intervention') ? o.map(x => x.type) : null)`);
  assert.deepEqual(queued, ['record_time', 'complete_intervention']);
  step('clôture complète mise en file');

  // Réseau présent mais serveur arrêté : la réouverture doit fonctionner de la même façon.
  await page.network(false);
  await page.evaluate('window.__avant = true');
  await page.send('Page.reload');
  await page.wait('application rouverte, serveur injoignable',
    `!window.__avant && typeof state !== 'undefined' && !!state.currentUser && state.offlineSession === true`);
  step('application rouverte avec réseau mais serveur arrêté');

  await startServer();
  // Le retour du serveur est détecté par l'application, sans action de l'utilisateur.
  await page.evaluate('checkHealth()');
  await page.wait('file vidée', `ApexOffline.getAllOperations().then(o => o.length === 0)`);
  const after = await (await session('responsable', 'demo1234'))(`/api/interventions/${inter}`);
  assert.equal(after.status, 'completed');
  assert.equal(after.symptom, 'Bruit');
  assert.equal(after.duration_minutes, 25);
  assert.equal(after.checklist[0].done_at !== null, true);
  step('resynchronisation vérifiée sur le serveur');

  // Changement de compte sur le même appareil : le cache est purgé, le nouveau profil conservé.
  await page.evaluate(`fetch('/api/auth/login', { method: 'POST', headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ username: 'responsable', password: 'demo1234' }) }).then(r => r.status)`);
  await page.evaluate('window.__avant = true');
  await page.send('Page.reload');
  await page.wait('profil du second compte', `!window.__avant && typeof ApexOffline !== 'undefined'
    && ApexOffline.getMeta('session_profile').then(p => !!p && p.user.username === 'responsable')
    && ApexOffline.getMeta('last_sync_at').then(Boolean)`);
  await stopServer();
  await page.evaluate('window.__avant = true');
  await page.send('Page.reload');
  await page.wait('réouverture du second compte', `!window.__avant && typeof state !== 'undefined'
    && !!state.currentUser && state.currentUser.username === 'responsable'`);
  await startServer();
  step('après un changement de compte, le second se rouvre sans serveur');
  assert.deepEqual(await page.evaluate('window.__csp'), [], 'violations de la politique de contenu');
  const defects = page.logs.filter(line => /content security policy|^exception/i.test(line));
  assert.deepEqual(defects, []);
  step('aucune violation CSP ni exception JavaScript');
} catch (error) {
  if (page) {
    console.error(page.logs.slice(-15).join('\n'));
    console.error(await page.evaluate('document.body.innerText.slice(0, 600)').catch(() => ''));
  }
  console.error(error.stack || error.message);
  process.exitCode = 1;
} finally {
  page?.close();
  for (const child of processes) child.kill();
  await sleep(1000);
  try { rmSync(work, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 }); } catch (_) {
    console.error(`Dossier temporaire à supprimer : ${work}`);
  }
}

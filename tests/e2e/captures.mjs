/* ============================================================================
   Apex Maint — Captures d'écran du README (docs/images/web-*.png).
   Moteur temporaire peuplé avec docs/demo/donnees-demo.json, navigateur piloté
   par son protocole de débogage (aucune dépendance).

     cargo build --release -p apex-server
     node tests/e2e/captures.mjs

   Variables facultatives : APEX_MAINT_BIN (moteur), APEX_MAINT_BROWSER (navigateur).
   Node 22 ou plus récent.
   ============================================================================ */
import { spawn } from 'node:child_process';
import { strict as assert } from 'node:assert';
import { randomBytes } from 'node:crypto';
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
const images = join(root, 'docs', 'images');
const demo = join(root, 'docs', 'demo', 'donnees-demo.json');

const sleep = ms => new Promise(done => setTimeout(done, ms));
async function until(label, probe, timeout = 20000) {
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

assert.ok(existsSync(engine), `Moteur introuvable : ${engine}`);
assert.ok(browser, 'Aucun Chrome ni Edge trouvé : définissez APEX_MAINT_BROWSER');

const work = mkdtempSync(join(tmpdir(), 'apex-captures-'));
const port = await freePort();
const base = `http://localhost:${port}`;
const config = join(work, 'apex-maint.toml');
const binary = join(work, `apex-maint${exe}`);
copyFileSync(engine, binary);
writeFileSync(config, [
  'config_version = 1', '[instance]', 'name = "Démonstration"',
  '[server]', 'bind = "127.0.0.1"', `port = ${port}`,
  '[paths]', `web_dir = '${join(root, 'static')}'`,
  '[logging]', 'level = "warn"', 'file_enabled = false',
  '[demo]', 'enabled = true', ''
].join('\n'));

const processes = [];

/** Session HTTP directe, pour préparer les données. */
async function session(username, password) {
  const login = await fetch(`${base}/api/auth/login`, {
    method: 'POST', headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ username, password })
  });
  assert.equal(login.status, 200, `connexion ${username}`);
  const cookie = login.headers.get('set-cookie').split(';')[0];
  return async (path, method = 'GET', body) => {
    const raw = body instanceof Uint8Array;
    const response = await fetch(base + path, {
      method,
      headers: { Cookie: cookie, ...(body ? { 'Content-Type': raw ? 'application/octet-stream' : 'application/json' } : {}) },
      body: body ? (raw ? body : JSON.stringify(body)) : undefined
    });
    const text = await response.text();
    assert.ok(response.ok, `${method} ${path} : ${response.status} ${text}`);
    return text ? JSON.parse(text) : null;
  };
}

/** Données de démonstration : import, puis activité de la semaine en cours. */
async function populate(adminPassword) {
  const first = await session('admin', 'admin123');
  await first('/api/auth/password', 'POST', { current_password: 'admin123', new_password: adminPassword });
  const admin = await session('admin', adminPassword);
  const site = (await admin('/api/sites')).find(s => s.name === 'Site de démonstration').id;
  let job = await admin(`/api/imports?filename=donnees-demo.json&profile=auto&site_id=${site}`, 'POST', readFileSync(demo));
  await admin(`/api/imports/${job.id}/simulate`, 'POST');
  await admin(`/api/imports/${job.id}/execute`, 'POST');
  job = await until('import', async () => {
    const current = await admin(`/api/imports/${job.id}`);
    return current.status !== 'running' && current;
  }, 60000);
  assert.equal(job.status, 'completed', 'import de démonstration');

  const chief = await session('responsable', 'demo1234');
  const tech = await session('technicien', 'demo1234');
  const me = (await tech('/api/auth/me')).user;
  const users = await chief('/api/users');
  const durand = users.find(u => u.username === 'c.durand');
  const items = async path => { const r = await chief(path); return Array.isArray(r) ? r : r.items; };
  const equipments = await items('/api/equipments?limit=100');
  const equipment = code => equipments.find(e => e.code === code).id;

  await admin('/api/settings/labor', 'PUT', { hourly_rate_cents: 4500 });
  for (const [code, name] of [['MECA', 'Usure mécanique'], ['ELEC', 'Défaut électrique'], ['REGL', 'Réglage incorrect']]) {
    await chief('/api/failure-causes', 'POST', { site_id: site, code, name });
  }

  const monday = new Date();
  monday.setHours(0, 0, 0, 0);
  monday.setDate(monday.getDate() - ((monday.getDay() + 6) % 7));
  const at = (day, hour) => { const d = new Date(monday); d.setDate(d.getDate() + day); d.setHours(hour); return d.toISOString(); };

  const plans = await items('/api/maintenance/plans?limit=100');
  const operations = {
    'PM-REM': [['Consigner la remplisseuse', true], ['Graisser les paliers', true], ['Contrôler la tension des courroies', true],
      ['Vérifier l\'étanchéité des raccords', false], ['Nettoyer les capteurs de niveau', false]],
    'PM-CMP': [['Contrôler le niveau d\'huile', true], ['Remplacer le filtre à air', true], ['Purger le réservoir', false]]
  };
  const generated = {};
  for (const [code, list] of Object.entries(operations)) {
    const plan = plans.find(p => p.code === code);
    await chief(`/api/maintenance/plans/${plan.id}/operations`, 'PUT', { operations: list.map(([label, required]) => ({ label, required })) });
    generated[code] = (await chief(`/api/maintenance/plans/${plan.id}/generate`, 'POST')).intervention.id;
  }

  const gamme = generated['PM-REM'];
  await chief(`/api/interventions/${gamme}`, 'PATCH', { planned_start: at(2, 8), planned_minutes: 90 });
  await chief(`/api/interventions/${gamme}/technicians`, 'POST', { user_id: me.id });
  await tech(`/api/interventions/${gamme}/take`, 'POST', {});
  const lines = (await tech(`/api/interventions/${gamme}`)).checklist;
  for (const line of lines.slice(0, 3)) {
    await tech(`/api/interventions/${gamme}/checklist/${line.id}`, 'PUT', { done: true, note: null });
  }
  await tech(`/api/interventions/${gamme}/technicians/${me.id}/time`, 'PUT', { duration_minutes: 50 });
  const part = (await items('/api/parts?limit=100')).find(p => p.reference === 'RLT-6205');
  const stock = (await items('/api/stock')).find(s => s.part_id === part.id);
  await tech(`/api/interventions/${gamme}/parts`, 'POST', { part_id: part.id, location_id: stock.location_id, quantity: 2 });

  await chief(`/api/interventions/${generated['PM-CMP']}`, 'PATCH', { planned_start: at(3, 9), planned_minutes: 120 });
  await chief(`/api/interventions/${generated['PM-CMP']}/technicians`, 'POST', { user_id: durand.id });

  const week = [
    ['Remplacer le capteur de présence', 'BOU-01', 'high', 0, 9, 120, durand.id],
    ['Réaligner le guidage du palettiseur', 'PAL-01', 'medium', 1, 14, 180, me.id],
    ['Contrôle vibratoire de la pompe', 'REM-01-POMPE', 'low', 3, 14, 60, me.id],
    ['Changer la courroie d\'entraînement', 'BOU-01', 'critical', 4, 10, 150, durand.id]
  ];
  for (const [title, code, priority, day, hour, minutes, user] of week) {
    await chief('/api/interventions', 'POST', {
      site_id: site, title, type: 'corrective', priority, equipment_id: equipment(code),
      technician_ids: [user], planned_start: at(day, hour), planned_minutes: minutes
    });
  }
  await chief('/api/interventions', 'POST', {
    site_id: site, title: 'Remettre en état le carter de protection', type: 'corrective',
    priority: 'medium', equipment_id: equipment('PAL-01')
  });
  const production = await session('production', 'demo1234');
  await production('/api/interventions', 'POST', {
    title: 'Fuite d\'air au poste de bouchage', type: 'corrective', priority: 'high', equipment_id: equipment('BOU-01')
  });
  return { gamme };
}

/** Onglet du navigateur piloté par le protocole de débogage. */
async function openPage() {
  const profile = join(work, 'profil');
  const child = spawn(browser, [
    '--headless=new', '--remote-debugging-port=0', `--user-data-dir=${profile}`,
    '--no-first-run', '--no-default-browser-check', '--disable-gpu', '--hide-scrollbars',
    '--lang=fr-FR', 'about:blank'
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
  const defects = [];
  socket.onmessage = event => {
    const message = JSON.parse(event.data);
    if (message.id) {
      waiting.get(message.id)?.(message);
      waiting.delete(message.id);
    } else if (message.method === 'Runtime.exceptionThrown') {
      const detail = message.params.exceptionDetails;
      defects.push(detail.exception?.description || detail.text);
    } else if (message.method === 'Log.entryAdded' && /content security policy/i.test(message.params.entry.text)) {
      defects.push(message.params.entry.text);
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
  for (const domain of ['Runtime', 'Log', 'Page', 'DOM']) await send(`${domain}.enable`);
  await send('Emulation.setTimezoneOverride', { timezoneId: Intl.DateTimeFormat().resolvedOptions().timeZone });
  return {
    defects, send, evaluate,
    close: () => socket.close(),
    wait: (label, expression) => until(label, () => evaluate(expression))
  };
}

let page;
const size = (width, height, scale = 1, mobile = false) =>
  page.send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: scale, mobile });

async function signIn(username, password) {
  await page.send('Network.clearBrowserCookies');
  await page.send('Page.navigate', { url: `${base}/?compte=${username}` });
  await page.wait('écran de connexion', `location.search === '?compte=${username}' && !!document.querySelector('#authContent [name=password]')`);
  await page.evaluate(`(() => {
    const form = document.querySelector('#authContent form');
    form.username.value = ${JSON.stringify(username)};
    form.password.value = ${JSON.stringify(password)};
    form.requestSubmit();
  })()`);
  await page.wait('connexion', `typeof state !== 'undefined' && !!state.currentUser && document.getElementById('authOverlay').hidden`);
}

/** Affiche une route et attend la fin de ses chargements. */
async function open(route, ready) {
  await page.evaluate(`location.hash = '#/${route}'`);
  await page.wait(route, ready);
  await sleep(700);
}

/** Enregistre la vue dans les deux thèmes, après contrôle de l'absence d'erreur. */
async function shoot(name, themes = ['clair', 'sombre']) {
  const failure = await page.evaluate(`(() => {
    document.getElementById('toastBox').replaceChildren();
    document.getElementById('globalBanner').hidden = true;
    const shown = [...document.querySelectorAll('.form-error, .state-ko.hint, #view .empty-state[role=status]')]
      .filter(el => el.offsetParent);
    return shown.map(el => el.textContent.trim()).join(' | ') || (/Chargement/.test(document.getElementById('view').innerText) ? 'chargement en cours' : '');
  })()`);
  assert.equal(failure, '', `${name} : écran en erreur ou incomplet`);
  for (const theme of themes) {
    await page.evaluate(`(() => { applyTheme(${JSON.stringify(theme === 'clair' ? 'light' : 'dark')}); renderThemeToggle(); })()`);
    await sleep(300);
    const shot = await page.send('Page.captureScreenshot', { format: 'png' });
    const file = themes.length > 1 ? `${name}-${theme}.png` : `${name}.png`;
    writeFileSync(join(images, file), Buffer.from(shot.data, 'base64'));
    console.log(file);
  }
}

const scrollTo = selector => page.evaluate(`(() => {
  const el = ${selector};
  el.scrollIntoView({ block: 'start', behavior: 'instant' });
})()`);

try {
  const server = spawn(binary, ['run', '--config', config], { cwd: work, stdio: 'ignore' });
  processes.push(server);
  await until('démarrage du moteur', async () => (await fetch(`${base}/api/health`)).ok, 30000);
  const adminPassword = randomBytes(12).toString('base64url');
  const { gamme } = await populate(adminPassword);

  page = await openPage();
  await page.send('Network.enable');
  await size(1440, 900);
  await signIn('responsable', 'demo1234');

  await open('tableau-de-bord', `document.querySelectorAll('[id^=widget-body-]').length > 0
    && ![...document.querySelectorAll('[id^=widget-body-]')].some(e => /Chargement/.test(e.textContent))`);
  await shoot('web-tableau-de-bord');
  await open('interventions', `document.querySelectorAll('#interventionsContainer tbody tr').length > 5`);
  await shoot('web-interventions');
  await open('maintenance-preventive', `document.querySelectorAll('#view tbody tr').length >= 2`);
  await shoot('web-preventif');
  await open('stock', `document.querySelectorAll('#view tbody tr').length >= 3`);
  await shoot('web-pieces');
  await open('equipements', `document.querySelectorAll('#equipmentsContainer tbody tr').length >= 5`);
  await shoot('web-parc');
  await open('referentiels', `document.querySelectorAll('#refBody tbody tr').length > 6`);
  await shoot('web-referentiels');
  await open('planning', `document.querySelectorAll('.plan-day .plan-card').length >= 4`);
  await shoot('web-planning');
  await open(`interventions/${gamme}`, `document.querySelectorAll('#interventionDetailContainer .checklist input:checked').length === 3`);
  await scrollTo(`document.querySelector('#interventionDetailContainer .checklist').closest('.card')`);
  await shoot('web-intervention-gamme');

  await size(412, 900, 3, true);
  await page.evaluate(`document.getElementById('view').scrollTop = 0; window.scrollTo(0, 0)`);
  await signIn('technicien', 'demo1234');
  await open('terrain', `document.getElementById('terrainSyncSummary')?.textContent.length > 0`);
  await shoot('web-terrain-mobile', ['web']);

  await size(1440, 900);
  await signIn('admin', adminPassword);
  await open('importation', `!!document.getElementById('importFile')`);
  const { root: doc } = await page.send('DOM.getDocument');
  const { nodeId } = await page.send('DOM.querySelector', { nodeId: doc.nodeId, selector: '#importFile' });
  await page.send('DOM.setFileInputFiles', { nodeId, files: [demo] });
  await page.evaluate(`(() => {
    const form = document.getElementById('importUploadForm');
    if (form.site_id) form.site_id.selectedIndex = [...form.site_id.options].findIndex(o => o.text.includes('démonstration'));
    form.requestSubmit();
  })()`);
  await page.wait('correspondance', `document.querySelectorAll('[data-dataset]').length > 3`);
  await sleep(4500);
  await shoot('web-import');
  await open('connecteur-ia', `!!document.getElementById('llmForm')`);
  assert.equal(await page.evaluate(`getComputedStyle(document.getElementById('llmUrlGroup')).display`), 'none',
    'URL de base masquée pour un fournisseur en ligne');
  await shoot('web-connecteur-ia');

  assert.deepEqual(page.defects, [], 'exceptions ou violations CSP');
} catch (error) {
  if (page) console.error(await page.evaluate('document.body.innerText.slice(0, 800)').catch(() => ''));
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

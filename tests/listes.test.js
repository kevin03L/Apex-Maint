'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const read = name => fs.readFileSync(require.resolve(`../static/${name}`), 'utf8').replace(/\r\n/g, '\n');
const app = read('app.js');
const gmao = read('gmao.js');

/** Source d'une fonction de premier niveau (absente : chaîne vide). */
function fonction(source, name) {
  const found = source.match(new RegExp(`^(?:async )?function ${name}\\([\\s\\S]*?\\n}\\n`, 'm'));
  return found ? found[0] : '';
}
/** Numérotation des demandes, telle que définie dans l'application. */
const sequence = (app.match(/^const listRequests[^\n]*\n/m) || [''])[0] + fonction(app, 'latestRequest');
const tick = () => new Promise(resolve => setImmediate(resolve));

/** Exécute de vraies fonctions de liste avec des réponses réseau déclenchées à la main. */
function banc(source, name, state = {}, extra = {}) {
  const pending = [];
  const containers = {};
  const noop = () => {};
  const context = vm.createContext({
    state, URLSearchParams,
    document: {
      getElementById: id => (containers[id] ||= { innerHTML: '' }),
      querySelector: () => ({ innerHTML: '' }),
    },
    api: path => new Promise((resolve, reject) => pending.push({ path, resolve, reject })),
    apiAllItems: async () => ({ items: [] }),
    esc: String, icon: () => '', hasPermission: () => false, notify: noop, localIso: () => '2026-01-01',
    adaptStock: v => v, adaptDocument: v => v,
    renderProductionLinesTable: noop, renderSuppliersTable: noop, renderInterventionsListView: noop,
    renderEquipmentsListView: noop, renderEquipmentsTreeView: noop, renderLocationsTreeView: noop,
    renderPartsListView: noop, renderStockMovementsListView: noop, renderStockLevelsView: noop,
    renderStockAlertsView: noop, renderMaintenancePlansTable: noop, renderCalendarMonthlyView: noop,
    renderScheduleUpcomingListView: noop, renderDocumentsListView: noop, renderAuditTable: noop,
    renderReportingContent: noop,
    ...extra,
  });
  vm.runInContext(sequence + fonction(source, name), context);
  return {
    pending, containers, context,
    run: expression => vm.runInContext(expression, context),
    shown: () => JSON.stringify(state, (_, v) => (v instanceof Set || v instanceof Map ? [...v] : v))
      + JSON.stringify(containers),
  };
}

const page = tag => ({ items: [{ id: tag }], next_cursor: null, data: tag });
const tree = tag => [{ id: tag }];
const baseState = () => ({
  locations: [{ id: 'l' }], equipmentsTreeExpanded: new Set(), locationsTreeExpanded: new Set(),
  maintenanceScheduleRange: '30', maintenancePlansActiveFilter: '',
});

const LISTES = [
  ['loadProductionLines', 'true', page],
  ['loadSuppliers', 'true', page],
  ['loadInterventionsList', 'true', page, { setInterventionFilterParams() {} }],
  ['loadEquipmentsList', 'true', page],
  ['loadEquipmentsTree', '', tree],
  ['loadLocationsTree', '', tree],
  ['loadPartsListView', 'true', page],
  ['loadStockMovementsListView', 'true', page],
  ['loadStockLevelsView', '', page],
  ['loadStockAlertsView', '', page],
  ['loadMaintenancePlans', 'true', page],
  ['loadMaintenanceSchedule', '', tree],
  ['loadDocumentsList', 'true', page],
  ['loadAuditList', 'true', page],
  ['loadReportingData', '', page],
];

for (const [name, args, shape, extra] of LISTES) {
  test(`${name} : une réponse ancienne n'écrase pas la plus récente`, async () => {
    for (const failure of [false, true]) {
      const b = banc(app, name, baseState(), extra);
      const first = b.run(`${name}(${args})`);
      const second = b.run(`${name}(${args})`);
      assert.equal(b.pending.length, 2);
      b.pending[1].resolve(shape('RECENT'));
      await second;
      if (failure) b.pending[0].reject(new Error('PERIME'));
      else b.pending[0].resolve(shape('PERIME'));
      await first;
      assert.match(b.shown(), /RECENT/);
      assert.doesNotMatch(b.shown(), /PERIME/);
    }
  });
}

const PAGINEES = [
  ['loadProductionLines', 'productionLines'], ['loadSuppliers', 'suppliers'],
  ['loadInterventionsList', 'interventions'], ['loadEquipmentsList', 'equipments'],
  ['loadPartsListView', 'parts'], ['loadStockMovementsListView', 'stockMovements'],
  ['loadMaintenancePlans', 'maintenancePlans'], ['loadDocumentsList', 'documents'],
  ['loadAuditList', 'auditItems', 'auditNextCursor'],
];

for (const [name, key, cursor = `${key}NextCursor`] of PAGINEES) {
  test(`${name} : « Charger plus » dépassé par un nouveau filtre est abandonné`, async () => {
    const state = { ...baseState(), [key]: [{ id: 'ANCIEN' }], [cursor]: 'c1' };
    const b = banc(app, name, state, { setInterventionFilterParams() {} });
    const more = b.run(`${name}(false)`);
    const filtered = b.run(`${name}(true)`);
    // Pendant le filtrage il n'y a plus de curseur : un clic tardif ne doit rien lancer.
    await b.run(`${name}(false)`);
    assert.equal(b.pending.length, 2);
    b.pending[1].resolve(page('FILTRE'));
    await filtered;
    b.pending[0].resolve(page('SUITE'));
    await more;
    assert.deepEqual(Array.from(state[key], i => i.id), ['FILTRE']);
  });
}

test('Planning et référentiels : la réponse du filtre précédent est ignorée', async () => {
  const gmaoExtra = () => ({
    planningView: { monday: new Date(2026, 0, 5) }, addDays: d => d, shortDay: () => '',
    technicianList: async () => [], refData: {}, refCard: () => '', jsArg: JSON.stringify,
    STATUS_LABELS: {}, PRIORITY_LABELS: {}, formatDurationMinutes: String,
    ApexUi: { withSite: p => p, failure: m => m, options: () => '' },
  });
  const planning = banc(gmao, 'loadPlanning', {}, gmaoExtra());
  const first = planning.run('loadPlanning()');
  const second = planning.run('loadPlanning()');
  planning.pending[1].resolve({ planned: [], load: [], unplanned: [] });
  await second;
  const shown = planning.containers.planningBody.innerHTML;
  planning.pending[0].reject(new Error('PERIME'));
  await first;
  assert.equal(planning.containers.planningBody.innerHTML, shown);

  const refs = banc(gmao, 'loadReferentials', {}, { ...gmaoExtra(), apiAllItems: async () => ({ items: [] }) });
  const a = refs.run('loadReferentials()');
  const b = refs.run('loadReferentials()');
  refs.pending[1].resolve([]);
  await b;
  const latest = refs.containers.refBody.innerHTML;
  refs.pending[0].reject(new Error('PERIME'));
  await a;
  assert.equal(refs.containers.refBody.innerHTML, latest);
});

test("Recherche d'équipements : une seule lecture après la saisie, sans relire la supervision", async () => {
  const timers = new Map();
  let id = 0;
  let statuses = 0;
  const b = banc(app, 'loadEquipmentsList', baseState(), {
    apiAllItems: async () => { statuses++; return { items: [] }; },
    setTimeout: fn => { timers.set(++id, fn); return id; },
    clearTimeout: key => timers.delete(key),
  });
  const debounce = app.slice(app.indexOf('const debounceTimers'), app.indexOf('function statusBadge('));
  b.run(debounce.replace(/\/\*\*[^\n]*\*\/\s*$/, '') + fonction(app, 'handleGlobalInput'));
  const list = b.run('loadEquipmentsList(true)');
  b.pending[0].resolve(page('a'));
  await list;
  assert.equal(statuses, 1);

  b.context.input = { dataset: { action: 'filter-equipments-search' }, value: '', closest: () => null };
  b.context.event = { target: { closest: selector => (selector === 'input[data-action]' ? b.context.input : null) } };
  for (const value of ['p', 'po', 'pom']) {
    b.context.input.value = value;
    b.run('handleGlobalInput(event)');
  }
  assert.equal(b.pending.length, 1);
  assert.equal(timers.size, 1);
  [...timers.values()][0]();
  assert.equal(b.pending.length, 2);
  assert.match(b.pending[1].path, /q=pom/);
  b.pending[1].resolve(page('b'));
  await tick();
  assert.equal(statuses, 1);
});

// --------------------------------------------------------------- Suivi d'import
const job = (status, extra = {}) => ({ id: 'j1', filename: 'f.csv', status, total_rows: 10, processed_rows: 2,
  report: {}, created_count: 0, updated_count: 0, skipped_count: 0, error_count: 0, ...extra });
const coupure = () => Object.assign(new Error('Serveur injoignable ou erreur réseau.'), { status: 0 });

async function suivi() {
  const body = { innerHTML: '' };
  const timers = [];
  const replies = [];
  const notices = [];
  const ApexUi = { clicks: {}, changes: {}, forms: {} };
  const window = { ApexPages: {} };
  const context = vm.createContext({
    window, ApexUi, location: { hash: '#/importation' }, document: { getElementById: () => body },
    esc: String, jsArg: JSON.stringify, icon: () => '', notify: m => notices.push(m), loadSites() {},
    setTimeout: (fn, delay) => timers.push({ fn, delay, cancelled: false }),
    clearTimeout: n => { if (n) timers[n - 1].cancelled = true; },
    api: async () => {
      const next = replies.shift();
      if (next instanceof Error) throw next;
      return next;
    },
  });
  vm.runInContext(read('import.js'), context);
  replies.push(job('running'));
  await ApexUi.clicks['import-open']('j1');
  /** Déclenche le prochain relevé prévu et renvoie son délai. */
  let done = 0;
  const next = async () => {
    while (timers[done] && timers[done].cancelled) done++;
    const timer = timers[done];
    if (!timer) return null;
    done++;
    await timer.fn();
    return timer.delay;
  };
  return { body, replies, notices, ApexUi, next };
}

test("Suivi d'import : de courtes coupures sont retentées avec un délai croissant", async () => {
  const s = await suivi();
  s.replies.push(coupure(), coupure(), coupure(), job('running', { processed_rows: 7 }), job('completed'));
  const delays = [];
  for (let i = 0; i < 5; i++) delays.push(await s.next());
  assert.deepEqual(delays, [800, 1000, 2000, 4000, 800]);
  assert.match(s.body.innerHTML, /Terminé/);
  assert.equal(await s.next(), null);
  assert.deepEqual(s.notices, []);
});

test("Suivi d'import : après plusieurs échecs, le suivi peut être repris", async () => {
  const s = await suivi();
  for (let i = 0; i < 6; i++) s.replies.push(coupure());
  let attempts = 0;
  while (await s.next() !== null) attempts++;
  assert.equal(attempts, 6);
  assert.match(s.body.innerHTML, /Suivi interrompu[\s\S]*data-x="import-resume"/);
  s.replies.push(job('running', { processed_rows: 9 }), job('completed'));
  await s.ApexUi.clicks['import-resume']('j1');
  assert.match(s.body.innerHTML, /Import en cours/);
  await s.next();
  assert.match(s.body.innerHTML, /Terminé/);
});

test("Suivi d'import : un refus du serveur arrête le suivi sans insister", async () => {
  const s = await suivi();
  s.replies.push(Object.assign(new Error('Lot introuvable.'), { status: 404 }));
  await s.next();
  assert.equal(await s.next(), null);
  assert.match(s.body.innerHTML, /Lot introuvable/);
});

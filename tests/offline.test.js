/* ============================================================================
   Apex Maint — Tests unitaires de offline.js (Node.js test runner)
   Vérifications exigées par phase-9.md :
   1. Ordre d'envoi.
   2. Dépendances sur un identifiant temporaire.
   3. Passage en « À résoudre ».
   4. Effacement à la déconnexion.
   5. Pas d'envoi sous une autre identité.
   ============================================================================ */
'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const offline = require('../static/offline.js');

test('U6. Les lectures par statut gardent le résultat et l’ordre de la lecture complète', async () => {
  const reads = [];
  const db = createMockIndexedDB(kind => reads.push(kind));
  offline.setOfflineDBInstance(null);
  for (const [id, status, created_at] of [
    ['p2', 'pending', '2026-10-19T12:00:00Z'],
    ['c1', 'conflict', '2026-10-19T10:00:00Z'],
    ['p1', 'pending', '2026-10-19T10:00:00Z'],
    ['terminee', 'done', '2026-10-19T09:00:00Z'],
    ['c2', 'conflict', '2026-10-19T13:00:00Z']
  ]) {
    const operation = await offline.enqueueOperation({ id, created_at, type: 'test', url: '/', method: 'POST' }, db);
    const opened = await offline.openOfflineDB(db);
    opened.transaction('outbox', 'readwrite').objectStore('outbox').put({ ...operation, status });
  }
  const all = await offline.getAllOperations(db);
  reads.length = 0;
  assert.deepEqual(await offline.getPendingOperations(db), all.filter(op => op.status === 'pending'));
  assert.deepEqual(await offline.getConflictOperations(db), all.filter(op => op.status === 'conflict'));
  assert.deepEqual(await offline.getUnsyncedOperations(db), all.filter(op => ['pending', 'conflict'].includes(op.status)));
  assert.deepEqual(reads, ['by_status', 'by_status', 'all']);
});

test('M3. La déclaration a posteriori conserve tous les champs saisis', async () => {
  const db = createMockIndexedDB();
  offline.setOfflineDBInstance(null);
  const fields = {
    title: 'Réparation', type: 'a_posteriori', solution_report: 'Joint remplacé',
    duration_minutes: 45, technician_ids: ['tech'],
    started_at: '2026-10-18T10:00:00.000Z', completed_at: '2026-10-18T10:45:00.000Z'
  };
  const item = await offline.localCreateIntervention(fields, 'tech', 'site', db);
  const [operation] = await offline.getAllOperations(db);
  for (const key of ['solution_report', 'duration_minutes', 'technician_ids', 'started_at', 'completed_at']) {
    assert.deepEqual(item[key], fields[key]);
    assert.deepEqual(operation.body[key], fields[key]);
  }
  assert.equal(item.status, 'completed');
});

test('M2. La progression locale conserve la prise en charge, le temps et la clôture', async () => {
  const db = createMockIndexedDB();
  offline.setOfflineDBInstance(null);
  const item = await offline.localCreateIntervention({ title: 'Panne' }, 'tech', 'site', db);
  await offline.localTakeIntervention(item.id, 'tech', 'site', db);
  await offline.localRecordTime(item.id, 20, 'tech', 'site', db);
  await offline.localRecordTime(item.id, 45, 'tech', 'site', db);
  await offline.localCompleteIntervention(item.id, { solution_report: 'Réparé' }, 'tech', 'site', db);
  const saved = await offline.getSnapshotItem('interventions', item.id, db);
  assert.equal(saved.duration_minutes, 45);
  assert.equal(saved.status, 'completed');
  assert.equal(saved.solution_report, 'Réparé');
  assert.equal((await offline.getAllOperations(db)).length, 5);
});

test('U22. Les intervenants de l’instantané sont rattachés et le temps est remplacé', async () => {
  const db = createMockIndexedDB();
  offline.setOfflineDBInstance(null);
  await offline.saveSnapshot({
    full: true,
    interventions: [{ id: 'I1', site_id: 'site', duration_minutes: 20, updated_at: '2026-10-18T10:00:00.000Z' }],
    technicians: [{ intervention_id: 'I1', user_id: 'tech', is_lead: true, duration_minutes: 20 }],
    users: [{ id: 'tech', display_name: 'Technicien' }]
  }, 'tech', 'site', db);
  const local = await offline.getLocalIntervention('I1', db);
  assert.equal(local.technicians[0].display_name, 'Technicien');
  await offline.localRecordTime('I1', 45, 'tech', 'site', db);
  const saved = await offline.getSnapshotItem('interventions', 'I1', db);
  assert.equal(saved.duration_minutes, 45);
});

test('U23. La création hors ligne garde le site choisi et le parent', async () => {
  const db = createMockIndexedDB();
  offline.setOfflineDBInstance(null);
  const item = await offline.localCreateIntervention(
    { title: 'Sous-tâche', site_id: 'site-b', parent_id: 'temp_parent' }, 'admin', null, db
  );
  const [operation] = await offline.getAllOperations(db);
  assert.equal(item.site_id, 'site-b');
  assert.equal(operation.body.site_id, 'site-b');
  assert.equal(operation.url, '/api/interventions/temp_parent/sub-interventions');
  assert.equal(operation.depends_on, 'temp_parent');
});

/** Mock IndexedDB en mémoire pour node:test */
test('A11. Un delta remplace les affectations, même par une liste vide', async () => {
  const db = createMockIndexedDB();
  offline.setOfflineDBInstance(null);
  await offline.saveSnapshot({ full: true,
    interventions: [{ id: 'i' }, { id: 'autre' }],
    technicians: [{ intervention_id: 'i', user_id: 'a' }, { intervention_id: 'i', user_id: 'b' },
      { intervention_id: 'autre', user_id: 'b' }],
  }, 'a', 'site', db);
  await offline.saveSnapshot({ full: false, interventions: [{ id: 'i' }],
    technicians: [{ intervention_id: 'i', user_id: 'a' }],
  }, 'a', 'site', db);
  assert.deepEqual((await offline.getLocalIntervention('i', db)).technicians.map(t => t.user_id), ['a']);
  await offline.saveSnapshot({ full: false, interventions: [{ id: 'i' }], technicians: [] }, 'a', 'site', db);
  assert.equal((await offline.getLocalIntervention('i', db)).technicians.length, 0);
  assert.equal((await offline.getLocalIntervention('autre', db)).technicians.length, 1);
});

test('A12. La modification locale conserve les champs et la précondition dans la file', async () => {
  const db = createMockIndexedDB();
  offline.setOfflineDBInstance(null);
  await offline.saveSnapshot({ full: true, interventions: [{ id: 'i', updated_at: '2026-10-18T10:00:00.000Z' }] }, 'a', 'site', db);
  await offline.localPatchIntervention('i', { description: 'Diagnostic', solution_report: 'Réparation' }, 'a', 'site', db);
  const [op] = await offline.getAllOperations(db);
  assert.equal(op.if_unmodified_since, '2026-10-18T10:00:00.000Z');
  assert.deepEqual(op.body, { description: 'Diagnostic', solution_report: 'Réparation' });
  assert.equal((await offline.getLocalIntervention('i', db)).solution_report, 'Réparation');
});

test('Deux PATCH successifs chaînent la version serveur, même après une coupure', async () => {
  for (const interrupted of [false, true]) {
    const db = createMockIndexedDB();
    offline.setOfflineDBInstance(null);
    const initial = '2026-10-18T10:00:00.000Z';
    const received = '2026-10-20T14:00:00.000Z';
    await offline.saveSnapshot({ full: true, interventions: [{ id: 'i', updated_at: initial }] }, 'a', 'site', db);
    await offline.localPatchIntervention('i', { description: 'Diagnostic' }, 'a', 'site', db);
    await offline.localPatchIntervention('i', { solution_report: 'Réparé' }, 'a', 'site', db);
    assert.deepEqual((await offline.getPendingOperations(db)).map(op => op.if_unmodified_since), [initial, initial]);
    let calls = 0;
    let version = initial;
    const send = async (url, options) => {
      calls++;
      assert.equal(options.headers['If-Unmodified-Since'], version);
      if (interrupted && calls === 2) throw new Error('Coupure réseau');
      version = received;
      return { status: 200, json: async () => ({ id: 'i', updated_at: version }) };
    };
    const report = await offline.syncOutbox(send, 'a', 'site', db);
    assert.equal(report.conflicts, 0);
    if (interrupted) {
      assert.equal(report.sent, 1);
      assert.equal(report.stoppedReason, 'NETWORK_ERROR');
      const [remaining] = await offline.getPendingOperations(db);
      assert.equal(remaining.if_unmodified_since, received);
      const local = await offline.getLocalIntervention('i', db);
      assert.equal(local.server_updated_at, received);
      assert.equal(local.solution_report, 'Réparé');
      const retry = await offline.syncOutbox(send, 'a', 'site', db);
      assert.equal(retry.sent, 1);
      assert.equal(retry.conflicts, 0);
    } else {
      assert.equal(report.sent, 2);
    }
    assert.equal((await offline.getPendingOperations(db)).length, 0);
  }
});

test('Une création locale initialise la précondition des deux PATCH suivants', async () => {
  const db = createMockIndexedDB();
  offline.setOfflineDBInstance(null);
  const item = await offline.localCreateIntervention({ title: 'Panne' }, 'a', 'site', db);
  await offline.localPatchIntervention(item.id, { description: 'Diagnostic' }, 'a', 'site', db);
  await offline.localPatchIntervention(item.id, { solution_report: 'Réparé' }, 'a', 'site', db);
  const urls = [];
  const report = await offline.syncOutbox(async (url, options) => {
    urls.push(url);
    assert.equal(options.headers['If-Unmodified-Since'], urls.length === 1 ? undefined : '2026-10-20T14:00:00.000Z');
    return { status: 200, json: async () => ({ id: 'réelle', updated_at: '2026-10-20T14:00:00.000Z' }) };
  }, 'a', 'site', db);
  assert.equal(report.sent, 3);
  assert.equal(report.conflicts, 0);
  assert.deepEqual(urls, ['/api/interventions', '/api/interventions/réelle', '/api/interventions/réelle']);
});

test('Prise en charge, temps et clôture chaînent le PATCH sans masquer une modification distante', async () => {
  for (const action of ['take', 'time', 'complete']) {
    for (const concurrent of [false, true]) {
      const db = createMockIndexedDB();
      offline.setOfflineDBInstance(null);
      const initial = '2026-10-18T10:00:00.000Z';
      const received = '2026-10-20T14:00:00.000Z';
      await offline.saveSnapshot({ full: true, interventions: [{ id: 'i', updated_at: initial }] }, 'a', 'site', db);
      if (action === 'take') await offline.localTakeIntervention('i', 'a', 'site', db);
      if (action === 'time') await offline.localRecordTime('i', 30, 'a', 'site', db);
      if (action === 'complete') await offline.localCompleteIntervention('i', { solution_report: 'Réparé' }, 'a', 'site', db);
      await offline.localPatchIntervention('i', { description: 'Diagnostic local' }, 'a', 'site', db);
      assert.deepEqual((await offline.getPendingOperations(db)).map(op => op.if_unmodified_since), [initial, initial]);
      let calls = 0;
      const report = await offline.syncOutbox(async (url, options) => {
        calls++;
        assert.equal(options.headers['If-Unmodified-Since'], calls === 1 ? initial : received);
        if (concurrent) return { status: 412, json: async () => ({ message: 'Modification distante' }) };
        return { status: 200, json: async () => action === 'time' && calls === 1
          ? { user_id: 'a', intervention_id: 'i', duration_minutes: 30, updated_at: received }
          : { id: 'i', updated_at: received } };
      }, 'a', 'site', db);
      assert.equal(report.sent, concurrent ? 0 : 2);
      assert.equal(report.conflicts, concurrent ? 1 : 0);
      assert.equal(report.blocked, concurrent ? 1 : 0);
      const local = await offline.getLocalIntervention('i', db);
      assert.equal(local.server_updated_at, concurrent ? initial : received);
      assert.equal(local.description, 'Diagnostic local');
      if (concurrent) assert.equal((await offline.getConflictOperations(db))[0].error_status, 412);
    }
  }
});

test('Une ancienne opération non conditionnée ne recale pas le PATCH suivant', async () => {
  const db = createMockIndexedDB();
  offline.setOfflineDBInstance(null);
  const initial = '2026-10-18T10:00:00.000Z';
  await offline.saveSnapshot({ full: true, interventions: [{ id: 'i', updated_at: initial }] }, 'a', 'site', db);
  await offline.enqueueOperation({ type: 'take_intervention', url: '/api/interventions/i/take', method: 'POST', depends_on: 'i' }, db);
  await offline.localPatchIntervention('i', { description: 'Local' }, 'a', 'site', db);
  const report = await offline.syncOutbox(async (url, options) => {
    if (url.endsWith('/take')) return { status: 200, json: async () => ({ id: 'i', updated_at: '2026-10-20T14:00:00.000Z' }) };
    assert.equal(options.headers['If-Unmodified-Since'], initial);
    return { status: 412, json: async () => ({ message: 'Modification distante' }) };
  }, 'a', 'site', db);
  assert.equal(report.sent, 1);
  assert.equal(report.conflicts, 1);
  assert.equal((await offline.getLocalIntervention('i', db)).server_updated_at, initial);
});

test('Les PATCH dépendants restent bloqués par une modification concurrente réelle', async () => {
  for (const concurrentAfterFirst of [false, true]) {
    const db = createMockIndexedDB();
    offline.setOfflineDBInstance(null);
    const initial = '2026-10-18T10:00:00.000Z';
    const received = '2026-10-20T14:00:00.000Z';
    await offline.saveSnapshot({ full: true, interventions: [{ id: 'i', updated_at: initial }] }, 'a', 'site', db);
    await offline.localPatchIntervention('i', { description: 'Diagnostic' }, 'a', 'site', db);
    await offline.localPatchIntervention('i', { solution_report: 'Réparé' }, 'a', 'site', db);
    let calls = 0;
    const report = await offline.syncOutbox(async (url, options) => {
      calls++;
      assert.equal(options.headers['If-Unmodified-Since'], calls === 1 ? initial : received);
      if (concurrentAfterFirst && calls === 1) {
        return { status: 200, json: async () => ({ id: 'i', updated_at: received }) };
      }
      return { status: 412, json: async () => ({ message: 'Modification concurrente' }) };
    }, 'a', 'site', db);
    assert.equal(report.conflicts, 1);
    assert.equal(report.sent, concurrentAfterFirst ? 1 : 0);
    assert.equal(report.blocked, concurrentAfterFirst ? 0 : 1);
    assert.equal((await offline.getConflictOperations(db))[0].error_status, 412);
  }
});

test('Une intervention supprimée sur le serveur (404) ne bloque pas le reste de la file', async () => {
  const db = createMockIndexedDB();
  offline.setOfflineDBInstance(null);
  await offline.saveSnapshot({ full: true, interventions: [{ id: 'partie' }, { id: 'presente' }] }, 'a', 'site', db);
  await offline.localTakeIntervention('partie', 'a', 'site', db);
  await offline.localPatchIntervention('presente', { description: 'Diagnostic' }, 'a', 'site', db);
  const report = await offline.syncOutbox(async url => url.includes('partie')
    ? { status: 404, json: async () => ({ message: 'Intervention introuvable' }) }
    : { status: 200, json: async () => ({ id: 'presente' }) }, 'a', 'site', db);
  assert.equal(report.conflicts, 1);
  assert.equal(report.sent, 1);
  assert.equal(report.stoppedReason, null);
  assert.equal((await offline.getConflictOperations(db))[0].error_status, 404);
});

test('Abandonner une déclaration retire ses dépendances et l’intervention provisoire', async () => {
  const db = createMockIndexedDB();
  offline.setOfflineDBInstance(null);
  const parent = await offline.localCreateIntervention({ title: 'Panne' }, 'a', 'site', db);
  const child = await offline.localCreateIntervention({ title: 'Sous-tâche', parent_id: parent.id }, 'a', 'site', db);
  await offline.localTakeIntervention(child.id, 'a', 'site', db);
  await offline.localCreateIntervention({ title: 'Autre' }, 'a', 'site', db);
  const [first] = (await offline.getAllOperations(db)).filter(op => op.temp_id === parent.id);
  await offline.abandonOperation(first.id, db);
  assert.deepEqual((await offline.getAllOperations(db)).map(op => op.body.title), ['Autre']);
  assert.equal(await offline.getSnapshotItem('interventions', parent.id, db), null);
  assert.equal(await offline.getSnapshotItem('interventions', child.id, db), null);
});

test('H1. Une clôture refusée garde la saisie et l’intervention reste à clôturer', async () => {
  const db = createMockIndexedDB();
  offline.setOfflineDBInstance(null);
  await offline.saveSnapshot({
    full: true,
    interventions: [{ id: 'I1', site_id: 'site', status: 'in_progress', updated_at: 'v1',
      checklist: [{ id: 'C1', label: 'Consigner', required: true, done_at: null }] }]
  }, 'tech', 'site', db);
  await offline.localCompleteIntervention('I1', {
    solution_report: 'Réparé', symptom: 'Bruit', checklist: [{ id: 'C1', done: false }]
  }, 'tech', 'site', db);
  const refusal = { message: 'Conflit', code: 'completion_incomplete',
    missing: [{ kind: 'operation', id: 'C1', label: 'Consigner' }] };
  const report = await offline.syncOutbox(
    async () => ({ status: 409, json: async () => refusal }), 'tech', 'site', db);
  assert.equal(report.conflicts, 1);
  const [conflict] = await offline.getConflictOperations(db);
  assert.equal(conflict.body.solution_report, 'Réparé');
  assert.equal(conflict.body.symptom, 'Bruit');
  assert.deepEqual(conflict.conflict_data.missing, refusal.missing);
  assert.equal((await offline.getSnapshotItem('interventions', 'I1', db)).status, 'in_progress');

  // La correction repart sous une nouvelle clé, précédée de la saisie de temps.
  await offline.replaceOperation(conflict.id, {
    body: { ...conflict.body, checklist: [{ id: 'C1', done: true }] }, if_unmodified_since: null
  }, [{ type: 'record_time', url: '/api/interventions/I1/technicians/tech/time', method: 'PUT',
    body: { duration_minutes: 30 } }], db);
  const operations = await offline.getAllOperations(db);
  assert.deepEqual(operations.map(op => op.type), ['record_time', 'complete_intervention']);
  assert.ok(operations.every(op => op.status === 'pending' && op.id !== conflict.id));
  assert.equal(operations[1].body.solution_report, 'Réparé');
});

test('H2. Une opération cochée hors ligne est gardée et envoyée avant la clôture', async () => {
  const db = createMockIndexedDB();
  offline.setOfflineDBInstance(null);
  await offline.saveSnapshot({
    full: true,
    interventions: [{ id: 'I1', site_id: 'site', status: 'in_progress', updated_at: 'v1',
      checklist: [{ id: 'C1', label: 'Graisser', required: false, done_at: null }] }]
  }, 'tech', 'site', db);
  await offline.localCheckItem('I1', 'C1', true, 'tech', 'site', db);
  const item = await offline.getSnapshotItem('interventions', 'I1', db);
  assert.ok(item.checklist[0].done_at);
  const [operation] = await offline.getAllOperations(db);
  assert.equal(operation.method, 'PUT');
  assert.equal(operation.url, '/api/interventions/I1/checklist/C1');
  assert.deepEqual(operation.body, { done: true, note: null });
  await assert.rejects(offline.localCheckItem('I1', 'inconnue', true, 'tech', 'site', db));
});

test('H3. Une réponse 200 illisible garde l’opération en file', async () => {
  const db = createMockIndexedDB();
  offline.setOfflineDBInstance(null);
  await offline.localCompleteIntervention('I1', { solution_report: 'Réparé' }, 'tech', 'site', db);
  const portal = async () => ({ status: 200, json: async () => { throw new SyntaxError('HTML'); } });
  const [first, second] = [offline.syncOutbox(portal, 'tech', 'site', db), offline.syncOutbox(portal, 'tech', 'site', db)];
  assert.equal(first, second);
  assert.equal((await first).stoppedReason, 'INVALID_RESPONSE');
  assert.equal((await offline.getPendingOperations(db)).length, 1);
});

test('H4. Renvoyer sur la version actuelle libère aussi les envois suivants', async () => {
  const db = createMockIndexedDB();
  offline.setOfflineDBInstance(null);
  for (const [id, type] of [['a', 'record_time'], ['b', 'complete_intervention']]) {
    await offline.enqueueOperation({ id, type, url: '/', depends_on: 'I1', if_unmodified_since: 'v1',
      created_at: `2026-10-18T10:00:0${id === 'a' ? 0 : 1}.000Z` }, db);
  }
  await offline.markOperationConflict('a', 'Modifiée', 412, null, db);
  await offline.replaceOperation('a', { if_unmodified_since: null }, [], db);
  const operations = await offline.getPendingOperations(db);
  assert.deepEqual(operations.map(op => [op.type, op.if_unmodified_since]),
    [['record_time', null], ['complete_intervention', null]]);
});

function createMockIndexedDB(onRead = () => {}) {
  const stores = new Map();

  function getStore(name) {
    if (!stores.has(name)) {
      stores.set(name, new Map());
    }
    return stores.get(name);
  }

  const db = {
    objectStoreNames: {
      contains(name) {
        return stores.has(name);
      }
    },
    createObjectStore(name, options = {}) {
      const data = getStore(name);
      const keyPath = options.keyPath || 'id';
      const indexes = new Map();

      return {
        name,
        keyPath,
        createIndex(idxName, idxKeyPath) {
          indexes.set(idxName, idxKeyPath);
        }
      };
    },
    transaction(storeNames) {
      const txStores = Array.isArray(storeNames) ? storeNames : [storeNames];
      const tx = {
        oncomplete: null,
        onerror: null,
        objectStore(name) {
          const map = getStore(name);
          return {
            put(item) {
              const req = { onsuccess: null, onerror: null };
              const key = item.key || item.store_key || item.id;
              map.set(key, JSON.parse(JSON.stringify(item)));
              queueMicrotask(() => {
                if (req.onsuccess) req.onsuccess({ target: { result: key } });
                if (tx.oncomplete) tx.oncomplete();
              });
              return req;
            },
            get(key) {
              const req = { onsuccess: null, onerror: null, result: undefined };
              const item = map.get(key);
              req.result = item ? JSON.parse(JSON.stringify(item)) : undefined;
              queueMicrotask(() => {
                if (req.onsuccess) req.onsuccess({ target: { result: req.result } });
              });
              return req;
            },
            getAll() {
              onRead('all');
              const req = { onsuccess: null, onerror: null, result: [] };
              req.result = Array.from(map.values()).map(v => JSON.parse(JSON.stringify(v)));
              queueMicrotask(() => {
                if (req.onsuccess) req.onsuccess({ target: { result: req.result } });
              });
              return req;
            },
            delete(key) {
              const req = { onsuccess: null, onerror: null };
              map.delete(key);
              queueMicrotask(() => {
                if (req.onsuccess) req.onsuccess({ target: {} });
                if (tx.oncomplete) tx.oncomplete();
              });
              return req;
            },
            clear() {
              const req = { onsuccess: null, onerror: null };
              map.clear();
              queueMicrotask(() => {
                if (req.onsuccess) req.onsuccess({ target: {} });
                if (tx.oncomplete) tx.oncomplete();
              });
              return req;
            },
            index(idxName) {
              return {
                getAll(query) {
                  onRead(idxName);
                  const req = { onsuccess: null, onerror: null, result: [] };
                  const all = Array.from(map.values()).map(v => JSON.parse(JSON.stringify(v)));
                  if (query !== undefined) {
                    req.result = all.filter(it => it.collection === query || it.status === query);
                  } else {
                    req.result = all;
                  }
                  queueMicrotask(() => {
                    if (req.onsuccess) req.onsuccess({ target: { result: req.result } });
                  });
                  return req;
                }
              };
            }
          };
        }
      };
      return tx;
    }
  };

  return {
    open(name, version) {
      const req = { onupgradeneeded: null, onsuccess: null, onerror: null };
      queueMicrotask(() => {
        if (req.onupgradeneeded) {
          req.onupgradeneeded({ target: { result: db } });
        }
        if (req.onsuccess) {
          req.onsuccess({ target: { result: db } });
        }
      });
      return req;
    }
  };
}

test('1. Ordre d\'envoi séquentiel des opérations', async () => {
  const mockIDB = createMockIndexedDB();
  offline.setOfflineDBInstance(null);

  await offline.enqueueOperation({
    id: 'op-1',
    type: 'take_intervention',
    url: '/api/interventions/INT-1/take',
    method: 'POST',
    created_at: '2026-10-18T10:00:00.000Z',
    user_id: 'user-tech-1',
    site_id: 'site-1'
  }, mockIDB);

  await offline.enqueueOperation({
    id: 'op-2',
    type: 'record_time',
    url: '/api/interventions/INT-1/technicians/user-tech-1/time',
    method: 'PUT',
    body: { duration_minutes: 45 },
    created_at: '2026-10-18T10:30:00.000Z',
    user_id: 'user-tech-1',
    site_id: 'site-1'
  }, mockIDB);

  await offline.enqueueOperation({
    id: 'op-3',
    type: 'complete_intervention',
    url: '/api/interventions/INT-1/complete',
    method: 'POST',
    created_at: '2026-10-18T11:00:00.000Z',
    user_id: 'user-tech-1',
    site_id: 'site-1'
  }, mockIDB);

  const sentOrder = [];
  const fakeFetch = async (url, options) => {
    sentOrder.push({ url, idempotency: options.headers['Idempotency-Key'] });
    return {
      status: 200,
      json: async () => ({ ok: true })
    };
  };

  const report = await offline.syncOutbox(fakeFetch, 'user-tech-1', 'site-1', mockIDB);
  assert.equal(report.sent, 3);
  assert.equal(report.conflicts, 0);
  assert.deepEqual(sentOrder.map(s => s.idempotency), ['op-1', 'op-2', 'op-3']);
});

test('2. Dépendances sur un identifiant temporaire', async () => {
  const mockIDB = createMockIndexedDB();
  offline.setOfflineDBInstance(null);

  // Étape A : Création locale d'une intervention hors-ligne avec identifiant temporaire
  const newInt = await offline.localCreateIntervention({
    title: 'Moteur en panne',
    description: 'Bruit anormal',
    equipment_id: 'EQ-42',
    occurred_at: '2026-10-18T10:00:00.000Z'
  }, 'user-tech-1', 'site-1', mockIDB);

  const tempId = newInt.id;
  assert.match(tempId, /^temp_/);

  // Étape B : Action dépendante (ex: prise en charge)
  await offline.enqueueOperation({
    id: 'op-take',
    type: 'take_intervention',
    url: `/api/interventions/${tempId}/take`,
    method: 'POST',
    depends_on: tempId,
    created_at: '2026-10-18T10:05:00.000Z',
    user_id: 'user-tech-1',
    site_id: 'site-1'
  }, mockIDB);

  const callLog = [];
  const fakeFetch = async (url, options) => {
    callLog.push({ url, options });
    if (url === '/api/interventions') {
      return {
        status: 201,
        json: async () => ({ id: 'INT-REAL-999', code: 'INT-2026-0999', title: 'Moteur en panne' })
      };
    }
    return {
      status: 200,
      json: async () => ({ ok: true })
    };
  };

  const report = await offline.syncOutbox(fakeFetch, 'user-tech-1', 'site-1', mockIDB);
  assert.equal(report.sent, 2);
  assert.equal(callLog.length, 2);
  // Vérifie que la 2ème opération a été réécrite avec l'identifiant réel 'INT-REAL-999'
  assert.equal(callLog[1].url, '/api/interventions/INT-REAL-999/take');
});

test('3. Passage en « À résoudre » en cas de refus ou conflit (409 / 412)', async () => {
  const mockIDB = createMockIndexedDB();
  offline.setOfflineDBInstance(null);

  await offline.enqueueOperation({
    id: 'op-conflict-1',
    type: 'patch_intervention',
    url: '/api/interventions/INT-BLOCKED',
    method: 'PATCH',
    body: { solution_report: 'Remplacement fusible' },
    if_unmodified_since: '2026-10-18T09:00:00.000Z',
    created_at: '2026-10-18T10:00:00.000Z',
    user_id: 'user-tech-1',
    site_id: 'site-1'
  }, mockIDB);

  const fakeFetch = async () => {
    return {
      status: 412,
      json: async () => ({ error: true, message: 'Conflit de modification (déjà modifié par un autre utilisateur)' })
    };
  };

  const report = await offline.syncOutbox(fakeFetch, 'user-tech-1', 'site-1', mockIDB);
  assert.equal(report.conflicts, 1);
  assert.equal(report.sent, 0);

  const conflicts = await offline.getConflictOperations(mockIDB);
  assert.equal(conflicts.length, 1);
  assert.equal(conflicts[0].status, 'conflict');
  assert.equal(conflicts[0].error_status, 412);
  assert.match(conflicts[0].error_message, /Conflit de modification/);
});

test('4. Effacement complet à la déconnexion', async () => {
  const mockIDB = createMockIndexedDB();
  offline.setOfflineDBInstance(null);

  await offline.setMeta('user_id', 'user-tech-1', mockIDB);
  await offline.putSnapshotItem('equipments', 'EQ-1', { id: 'EQ-1', name: 'Presse' }, mockIDB);
  await offline.enqueueOperation({
    id: 'op-x',
    type: 'take_intervention',
    url: '/api/interventions/1/take',
    user_id: 'user-tech-1'
  }, mockIDB);

  // Vérifier présence
  assert.equal(await offline.getMeta('user_id', mockIDB), 'user-tech-1');
  assert.ok(await offline.getSnapshotItem('equipments', 'EQ-1', mockIDB));
  const pending = await offline.getPendingOperations(mockIDB);
  assert.equal(pending.length, 1);

  // Effacement
  await offline.clearAllOfflineData(mockIDB);

  assert.equal(await offline.getMeta('user_id', mockIDB), null);
  assert.equal(await offline.getSnapshotItem('equipments', 'EQ-1', mockIDB), null);
  const remaining = await offline.getAllOperations(mockIDB);
  assert.equal(remaining.length, 0);
});

test('5. Pas d\'envoi sous une autre identité', async () => {
  const mockIDB = createMockIndexedDB();
  offline.setOfflineDBInstance(null);

  await offline.enqueueOperation({
    id: 'op-other-user',
    type: 'take_intervention',
    url: '/api/interventions/1/take',
    user_id: 'technicien-paul',
    site_id: 'site-1',
    created_at: '2026-10-18T10:00:00.000Z'
  }, mockIDB);

  let wasFetchCalled = false;
  const fakeFetch = async () => {
    wasFetchCalled = true;
    return { status: 200, json: async () => ({}) };
  };

  // Tentative de synchronisation par un autre utilisateur (technicien-marc)
  const report = await offline.syncOutbox(fakeFetch, 'technicien-marc', 'site-1', mockIDB);
  assert.equal(report.stoppedReason, 'USER_MISMATCH');
  assert.equal(wasFetchCalled, false);
  assert.equal(report.sent, 0);
});

test('6. Changement d\'identité détecté avant tout usage du cache', async () => {
  const mockIDB = createMockIndexedDB();
  offline.setOfflineDBInstance(null);

  // Cache vierge : pas de changement.
  assert.equal((await offline.checkCacheOwner('user-b', 'site-b', mockIDB)).changed, false);

  // Instantané chargé par A (site A), avec une opération non envoyée.
  await offline.saveSnapshot({ full: true, generated_at: '2026-10-18T10:00:00.000Z', equipments: [{ id: 'EQ-A' }] }, 'user-a', 'site-a', mockIDB);
  await offline.enqueueOperation({ id: 'op-a', type: 'take_intervention', url: '/api/interventions/1/take', user_id: 'user-a', site_id: 'site-a' }, mockIDB);

  // Même identité : aucun changement.
  assert.equal((await offline.checkCacheOwner('user-a', 'site-a', mockIDB)).changed, false);
  // Même utilisateur, autre site : changement.
  assert.equal((await offline.checkCacheOwner('user-a', 'site-b', mockIDB)).changed, true);

  // B se connecte : changement, et la file de A est remontée pour l'export.
  const check = await offline.checkCacheOwner('user-b', 'site-b', mockIDB);
  assert.equal(check.changed, true);
  assert.deepEqual(check.foreignOperations.map(op => op.id), ['op-a']);
});

test('7. Les opérations « À résoudre » comptent parmi les non synchronisées', async () => {
  const mockIDB = createMockIndexedDB();
  offline.setOfflineDBInstance(null);

  await offline.enqueueOperation({ id: 'op-1', type: 'take_intervention', url: '/api/interventions/1/take', user_id: 'u', created_at: '2026-10-18T10:00:00.000Z' }, mockIDB);
  await offline.enqueueOperation({ id: 'op-2', type: 'take_intervention', url: '/api/interventions/2/take', user_id: 'u', created_at: '2026-10-18T10:01:00.000Z' }, mockIDB);
  await offline.markOperationConflict('op-1', 'Clôturée entre-temps', 409, null, mockIDB);
  await offline.markOperationConflict('op-2', 'Clôturée entre-temps', 409, null, mockIDB);

  assert.equal((await offline.getPendingOperations(mockIDB)).length, 0);
  assert.equal((await offline.getUnsyncedOperations(mockIDB)).length, 2);
});

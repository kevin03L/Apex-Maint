/* ============================================================================
   Apex Maint — Compléments GMAO : planning des techniciens, référentiels, demandes
   d'intervention, gammes d'opérations et connecteur IA.
   S'appuie sur les utilitaires d'app.js (api, esc, jsArg, openFormModal…).
   Les gestionnaires sont déclarés par data-x (clic), data-x-change et data-x-form.
   ============================================================================ */
'use strict';

window.ApexPages = window.ApexPages || {};

const ApexUi = (() => {
  const clicks = {};
  const changes = {};
  const forms = {};

  function args(el) {
    if (!el.dataset.args) return null;
    try { return JSON.parse(el.dataset.args); } catch (_) { return el.dataset.args; }
  }

  document.addEventListener('click', e => {
    const el = e.target.closest('[data-x]');
    if (el && clicks[el.dataset.x]) run(() => clicks[el.dataset.x](args(el), el));
  });
  document.addEventListener('change', e => {
    const el = e.target.closest('[data-x-change]');
    if (el && changes[el.dataset.xChange]) run(() => changes[el.dataset.xChange](args(el), el));
  });
  document.addEventListener('submit', e => {
    const form = e.target.closest('form[data-x-form]');
    if (!form || !forms[form.dataset.xForm]) return;
    e.preventDefault();
    submit(form, () => forms[form.dataset.xForm](form, args(form)));
  });

  async function run(task) {
    try { await task(); } catch (err) { notify(err.message || 'Action impossible.', 'error'); }
  }

  /** Envoi d'un formulaire : bouton désactivé, erreur affichée dans le formulaire. */
  async function submit(form, task) {
    const button = document.getElementById(`${form.id}SubmitBtn`) || form.querySelector('button[type="submit"]');
    const box = document.getElementById(`${form.id}ErrorBox`);
    const text = document.getElementById(`${form.id}ErrorBoxText`);
    if (button) button.disabled = true;
    if (box) box.hidden = true;
    try {
      await task();
    } catch (err) {
      if (box && text) {
        text.textContent = err.message || 'Enregistrement impossible.';
        box.hidden = false;
      } else {
        notify(err.message || 'Enregistrement impossible.', 'error');
      }
    } finally {
      if (button && button.isConnected) button.disabled = false;
    }
  }

  function modal(title, formId, handler, fieldsHtml, submitLabel = 'Enregistrer', handlerArgs) {
    openFormModal({ title, formId, submitAction: 'x', submitLabel, fieldsHtml });
    const form = document.getElementById(formId);
    form.dataset.xForm = handler;
    if (handlerArgs !== undefined) form.dataset.args = JSON.stringify(handlerArgs);
  }

  const head = (iconId, title, subtitle, actions = '') => `
    <div class="page-head">
      <div class="page-head-title">
        ${icon(iconId)}
        <div><h1>${esc(title)}</h1><p class="page-subtitle">${esc(subtitle)}</p></div>
      </div>
      <div class="page-head-actions">${actions}</div>
    </div>`;

  const loading = '<div class="empty-state" role="status">Chargement…</div>';
  const failure = message => `<div class="form-error">${icon('i-alert')}<span>${esc(message)}</span></div>`;

  /** Paramètre de site courant, pour les listes et les créations. */
  function withSite(path) {
    if (!state.selectedSiteId) return path;
    return `${path}${path.includes('?') ? '&' : '?'}site_id=${encodeURIComponent(state.selectedSiteId)}`;
  }

  const options = (map, selected, empty) =>
    (empty !== undefined ? `<option value="">${esc(empty)}</option>` : '') +
    Object.entries(map).map(([key, label]) => `<option value="${esc(key)}" ${key === selected ? 'selected' : ''}>${esc(label)}</option>`).join('');

  /** Valeur d'un champ datetime-local à partir d'une date ISO, en heure locale. */
  function localInput(iso) {
    if (!iso) return '';
    const d = new Date(iso);
    const pad = n => String(n).padStart(2, '0');
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
  }
  const isoOrNull = value => (value ? new Date(value).toISOString() : null);

  return { clicks, changes, forms, run, modal, head, loading, failure, withSite, options, localInput, isoOrNull };
})();

const PRIORITY_LABELS = { low: 'Basse', medium: 'Moyenne', high: 'Haute', critical: 'Critique' };
const STATUS_LABELS = { open: 'Ouverte', in_progress: 'En cours', completed: 'Clôturée' };

const isSupervisor = () => hasPermission('interventions.edit') && (isAdmin() || isResponsable());

async function technicianList(siteId) {
  if (!hasPermission('users.view')) return [];
  const users = await api('/api/users');
  return users.filter(u => u.active && u.role !== 'production' && (!siteId || !u.site_id || u.site_id === siteId));
}

// ============================================================================
// PLANNING DES TECHNICIENS
// ============================================================================

const planningView = { monday: null, technician: '', status: '', priority: '' };

function mondayOf(date) {
  const d = new Date(date.getFullYear(), date.getMonth(), date.getDate());
  d.setDate(d.getDate() - ((d.getDay() + 6) % 7));
  return d;
}
const addDays = (date, n) => { const d = new Date(date); d.setDate(d.getDate() + n); return d; };
const shortDay = d => d.toLocaleDateString('fr-FR', { weekday: 'short', day: '2-digit', month: '2-digit' });

window.ApexPages.planning = async view => {
  planningView.monday = planningView.monday || mondayOf(new Date());
  view.innerHTML = `${ApexUi.head('i-clock', 'Planning', 'Interventions planifiées, travaux à planifier et charge des techniciens.')}
    <div id="planningBody">${ApexUi.loading}</div>`;
  await loadPlanning();
};

function planningCard(item, canPlan) {
  return `
    <div class="plan-card priority-${esc(item.priority)}">
      <a href="#/interventions/${esc(item.id)}" class="link-action"><b class="mono">${esc(item.code)}</b> ${esc(item.title)}</a>
      <div class="hint">${item.planned_start ? esc(new Date(item.planned_start).toLocaleTimeString('fr-FR', { hour: '2-digit', minute: '2-digit' })) : esc(PRIORITY_LABELS[item.priority] || '')}
        ${item.equipment_code ? ` · ${esc(item.equipment_code)}` : ''}${item.planned_minutes ? ` · ${esc(formatDurationMinutes(item.planned_minutes))}` : ''}</div>
      <div class="hint">${esc(item.technician_names || 'Non affectée')}${item.approval === 'pending' ? ' · <b>à valider</b>' : ''}</div>
      ${canPlan && item.approval !== 'pending' && item.status !== 'completed' ? `<button type="button" class="btn sm" data-x="plan-intervention" data-args="${jsArg(item.id)}">${icon('i-cal')} <span>Planifier</span></button>` : ''}
    </div>`;
}

async function loadPlanning() {
  const body = document.getElementById('planningBody');
  if (!body) return;
  const isLatest = latestRequest('planning');
  const from = planningView.monday;
  const to = addDays(from, 7);
  const query = new URLSearchParams({ from: from.toISOString(), to: to.toISOString() });
  if (planningView.technician) query.set('technician_id', planningView.technician);
  if (planningView.status) query.set('status', planningView.status);
  if (planningView.priority) query.set('priority', planningView.priority);
  let data;
  let technicians;
  try {
    [data, technicians] = await Promise.all([api(ApexUi.withSite(`/api/planning?${query}`)), technicianList(state.selectedSiteId)]);
  } catch (err) {
    if (!isLatest()) return;
    body.innerHTML = ApexUi.failure(err.message);
    return;
  }
  if (!isLatest()) return;
  const canPlan = hasPermission('interventions.edit');
  const days = Array.from({ length: 7 }, (_, i) => addDays(from, i));
  const columns = days.map(day => {
    const items = data.planned.filter(p => new Date(p.planned_start).toDateString() === day.toDateString());
    return `<div class="plan-day ${day.toDateString() === new Date().toDateString() ? 'today' : ''}">
      <h3>${esc(shortDay(day))}</h3>
      ${items.map(p => planningCard(p, canPlan)).join('') || '<p class="hint">Rien de prévu</p>'}
    </div>`;
  }).join('');
  body.innerHTML = `
    <div class="card toolbar-line">
      <button type="button" class="btn" data-x="planning-week" data-args="-7">Semaine précédente</button>
      <button type="button" class="btn" data-x="planning-week" data-args="0">Aujourd'hui</button>
      <button type="button" class="btn" data-x="planning-week" data-args="7">Semaine suivante</button>
      ${technicians.length ? `<select aria-label="Technicien" data-x-change="planning-filter" data-args="${jsArg('technician')}">
        <option value="">Tous les techniciens</option>
        ${technicians.map(u => `<option value="${esc(u.id)}" ${u.id === planningView.technician ? 'selected' : ''}>${esc(u.display_name)}</option>`).join('')}
      </select>` : ''}
      <select aria-label="Statut" data-x-change="planning-filter" data-args="${jsArg('status')}">${ApexUi.options(STATUS_LABELS, planningView.status, 'Tous les statuts')}</select>
      <select aria-label="Priorité" data-x-change="planning-filter" data-args="${jsArg('priority')}">${ApexUi.options(PRIORITY_LABELS, planningView.priority, 'Toutes les priorités')}</select>
    </div>
    <div class="plan-week">${columns}</div>
    <div class="card">
      <h2>Charge de la semaine</h2>
      ${data.load.length ? `<div class="table-container"><table class="data-table"><thead><tr><th>Technicien</th><th>Interventions</th><th>Temps prévu</th><th>Charge sur 35 h</th></tr></thead><tbody>
        ${data.load.map(l => `<tr><td>${esc(l.display_name)}</td><td class="mono">${esc(l.count)}</td><td class="mono">${esc(formatDurationMinutes(l.planned_minutes))}</td>
          <td><progress max="2100" value="${esc(Math.min(l.planned_minutes, 2100))}"></progress> ${esc(Math.round(l.planned_minutes / 21))} %</td></tr>`).join('')}
      </tbody></table></div>` : '<p class="hint">Aucune intervention affectée sur la semaine.</p>'}
    </div>
    <div class="card">
      <h2>À planifier (${esc(data.unplanned.length)})</h2>
      <div class="plan-unplanned">${data.unplanned.map(p => planningCard(p, canPlan)).join('') || '<p class="hint">Tout est planifié.</p>'}</div>
    </div>`;
}

ApexUi.clicks['planning-week'] = async days => {
  planningView.monday = Number(days) === 0 ? mondayOf(new Date()) : addDays(planningView.monday, Number(days));
  await loadPlanning();
};
ApexUi.changes['planning-filter'] = async (key, el) => {
  planningView[key] = el.value;
  await loadPlanning();
};

/** Rafraîchit l'écran courant après une action sur une intervention. */
async function refreshIntervention(id) {
  if (location.hash.startsWith('#/planning')) await loadPlanning();
  else await loadInterventionDetail(id);
}

ApexUi.clicks['plan-intervention'] = async id => {
  const inter = await api(`/api/interventions/${encodeURIComponent(id)}`);
  ApexUi.modal(`Planifier ${inter.code}`, 'planForm', 'plan-intervention', `
    <div class="form-group"><label for="plStart">Début prévu</label>
      <input type="datetime-local" id="plStart" name="planned_start" value="${esc(ApexUi.localInput(inter.planned_start))}" /></div>
    <div class="form-group"><label for="plMinutes">Durée prévue (minutes)</label>
      <input type="number" id="plMinutes" name="planned_minutes" min="0" max="525600" value="${esc(inter.planned_minutes ?? '')}" /></div>`,
    'Enregistrer', id);
};
ApexUi.forms['plan-intervention'] = async (form, id) => {
  await api(`/api/interventions/${encodeURIComponent(id)}`, {
    method: 'PATCH',
    body: {
      planned_start: ApexUi.isoOrNull(form.planned_start.value),
      planned_minutes: form.planned_minutes.value === '' ? null : Number(form.planned_minutes.value),
    },
  });
  closeModal();
  notify('Intervention planifiée.', 'success');
  await refreshIntervention(id);
};

// ============================================================================
// FICHE INTERVENTION : QUALIFICATION, DIAGNOSTIC, COÛTS ET CHECK-LIST
// ============================================================================

window.ApexGmao = {
  async decorateIntervention(inter) {
    const container = document.getElementById('interventionDetailContainer');
    if (!container) return;
    const active = inter.status === 'open' || inter.status === 'in_progress';
    const pending = inter.approval === 'pending' && active;
    const canEdit = hasPermission('interventions.edit');
    const buttons = [];
    if (pending && isSupervisor()) {
      buttons.push(`<button type="button" class="btn primary" data-x="approve-intervention" data-args="${jsArg(inter.id)}">${icon('i-check')} <span>Valider la demande</span></button>`);
    }
    if (!pending && active && canEdit) {
      buttons.push(`<button type="button" class="btn" data-x="plan-intervention" data-args="${jsArg(inter.id)}">${icon('i-cal')} <span>Planifier</span></button>`);
    }
    if (!active && isSupervisor() && !inter.maintenance_plan) {
      buttons.push(`<button type="button" class="btn" data-x="reopen-intervention" data-args="${jsArg(inter.id)}">${icon('i-history')} <span>Rouvrir</span></button>`);
    }
    const line = (label, value) => (value ? `<dt>${esc(label)}</dt><dd>${esc(value)}</dd>` : '');
    const checklist = Array.isArray(inter.checklist) ? inter.checklist : [];
    const card = document.createElement('div');
    card.className = 'card';
    card.innerHTML = `
      <h2>Suivi GMAO</h2>
      ${pending ? `<div class="machine-state-alert">${icon('i-alert')}<span><b>Demande à valider :</b> un responsable doit la qualifier avant toute prise en charge par un technicien.</span></div>` : ''}
      <dl>
        ${line('Début prévu', inter.planned_start ? formatDate(inter.planned_start) : '')}
        ${line('Durée prévue', inter.planned_minutes ? formatDurationMinutes(inter.planned_minutes) : '')}
        ${line('Symptôme', inter.symptom)}
        ${line('Cause', inter.cause)}
        ${line('Remède', inter.remedy)}
        ${line('Famille de cause', inter.failure_cause_label)}
        ${inter.parts_cost_cents === undefined ? '' : `
        <dt>Coût des pièces</dt><dd class="mono">${esc(formatCents(inter.parts_cost_cents))}</dd>
        <dt>Coût de main-d'œuvre</dt><dd class="mono">${esc(formatCents(inter.labor_cost_cents))}</dd>
        <dt>Coût total</dt><dd class="mono"><b>${esc(formatCents(inter.parts_cost_cents + inter.labor_cost_cents))}</b></dd>`}
      </dl>
      ${checklist.length ? `<h2>Gamme d'opérations</h2><ul class="checklist">
        ${checklist.map(item => `<li>
          <label><input type="checkbox" data-x-change="check-item" data-args="${jsArg({ id: inter.id, item: item.id })}" ${item.done_at ? 'checked' : ''} ${active && canEdit ? '' : 'disabled'} />
          <span>${esc(item.label)}${item.required ? ' <span class="badge">obligatoire</span>' : ''}</span></label>
          ${item.done_at ? `<div class="hint">Fait le ${esc(formatDate(item.done_at))}${item.done_by_name ? ` par ${esc(item.done_by_name)}` : ''}</div>` : ''}
        </li>`).join('')}</ul>` : ''}
      ${buttons.length && !isOffline() ? `<div class="toolbar-line">${buttons.join('')}</div>` : ''}`;
    container.prepend(card);
  },

  /**
   * Gamme reprise dans le formulaire de clôture, pour tout envoyer en une fois. `entries` donne
   * les coches d'une saisie à corriger, `missing` les opérations que le serveur a signalées.
   */
  completionChecklist(inter, entries = [], missing = []) {
    const lines = Array.isArray(inter.checklist) ? inter.checklist : [];
    if (!lines.length) return '';
    const typed = new Map(entries.map(e => [e.id, e.done]));
    const flagged = new Set(missing.filter(m => m.kind === 'operation').map(m => m.id));
    return `<fieldset class="form-group"><legend>Gamme d'opérations</legend><ul class="checklist">
      ${lines.map(line => `<li><label><input type="checkbox" data-check-id="${esc(line.id)}" data-required="${line.required ? '1' : ''}" ${(typed.has(line.id) ? typed.get(line.id) : line.done_at) ? 'checked' : ''} />
        <span>${esc(line.label)}${line.required ? ' <span class="badge">obligatoire</span>' : ''}${flagged.has(line.id) ? ' <span class="badge badge-supervision-alarm">à cocher</span>' : ''}</span></label></li>`).join('')}
      </ul></fieldset>`;
  },

  /** Coches saisies dans un formulaire de clôture. */
  readChecklist(form) {
    const notes = new Map(((state.currentInterventionDetail || {}).checklist || []).map(c => [c.id, c.note]));
    return Array.from(form.querySelectorAll('[data-check-id]')).map(box => ({
      id: box.dataset.checkId,
      done: box.checked,
      note: notes.get(box.dataset.checkId) || null,
    }));
  },

  /** Champs ajoutés au formulaire de clôture. */
  async diagnosisFields(inter) {
    let causes = [];
    try {
      causes = await api(`/api/failure-causes?site_id=${encodeURIComponent(inter.site_id)}`);
    } catch (_) {
      // Hors ligne : les causes viennent de l'instantané local.
      if (typeof ApexOffline !== 'undefined') {
        const local = await ApexOffline.getSnapshotCollection('failure_causes');
        causes = local.filter(c => c.site_id === inter.site_id);
      }
    }
    return `
      <div class="form-group"><label for="closeSymptom">Symptôme constaté</label>
        <input type="text" id="closeSymptom" name="symptom" maxlength="1024" value="${esc(inter.symptom || '')}" /></div>
      <div class="form-group"><label for="closeCause">Cause identifiée</label>
        <input type="text" id="closeCause" name="cause" maxlength="1024" value="${esc(inter.cause || '')}" /></div>
      <div class="form-group"><label for="closeRemedy">Remède appliqué</label>
        <input type="text" id="closeRemedy" name="remedy" maxlength="2048" value="${esc(inter.remedy || '')}" /></div>
      ${causes.length ? `<div class="form-group"><label for="closeFailure">Famille de cause</label>
        <select id="closeFailure" name="failure_cause_id"><option value="">Non classée</option>
        ${causes.map(c => `<option value="${esc(c.id)}" ${c.id === inter.failure_cause_id ? 'selected' : ''}>${esc(c.code)} — ${esc(c.name)}</option>`).join('')}
        </select></div>` : ''}`;
  },

  /** Gamme d'opérations d'un planning préventif. */
  async decoratePlan(plan) {
    const container = document.getElementById('planDetailContainer');
    if (!container) return;
    let operations;
    try {
      operations = await api(`/api/maintenance/plans/${encodeURIComponent(plan.id)}/operations`);
    } catch (_) {
      return;
    }
    const card = document.createElement('div');
    card.className = 'card';
    card.innerHTML = `
      <h2>Gamme d'opérations</h2>
      ${operations.length ? `<ol class="checklist">${operations.map(o => `<li>${esc(o.label)}${o.required ? ' <span class="badge">obligatoire</span>' : ''}</li>`).join('')}</ol>`
        : '<p class="hint">Aucune opération : les interventions générées n\'ont pas de liste à cocher.</p>'}
      ${hasPermission('maintenance.manage') ? `<div class="toolbar-line"><button type="button" class="btn" data-x="edit-operations" data-args="${jsArg(plan.id)}">${icon('i-edit')} <span>Modifier la gamme</span></button></div>` : ''}`;
    container.append(card);
  },
};

ApexUi.clicks['approve-intervention'] = async id => {
  const inter = await api(`/api/interventions/${encodeURIComponent(id)}`);
  const technicians = await technicianList(inter.site_id);
  ApexUi.modal(`Valider la demande ${inter.code}`, 'approveForm', 'approve-intervention', `
    <div class="form-group"><label for="apPriority">Priorité</label>
      <select id="apPriority" name="priority">${ApexUi.options(PRIORITY_LABELS, inter.priority)}</select></div>
    <div class="form-group"><label for="apTech">Technicien affecté</label>
      <select id="apTech" name="technician"><option value="">Plus tard</option>
      ${technicians.map(u => `<option value="${esc(u.id)}">${esc(u.display_name)}</option>`).join('')}</select></div>
    <div class="form-group"><label for="apStart">Début prévu</label><input type="datetime-local" id="apStart" name="planned_start" /></div>
    <div class="form-group"><label for="apMinutes">Durée prévue (minutes)</label><input type="number" id="apMinutes" name="planned_minutes" min="0" max="525600" /></div>
    <p class="hint">Pour refuser la demande, annulez l'intervention en indiquant le motif.</p>`,
    'Valider', id);
};
ApexUi.forms['approve-intervention'] = async (form, id) => {
  await api(`/api/interventions/${encodeURIComponent(id)}/approve`, {
    method: 'POST',
    body: {
      priority: form.priority.value,
      planned_start: ApexUi.isoOrNull(form.planned_start.value),
      planned_minutes: form.planned_minutes.value === '' ? null : Number(form.planned_minutes.value),
      technician_ids: form.technician.value ? [form.technician.value] : [],
    },
  });
  closeModal();
  notify('Demande validée.', 'success');
  await loadInterventionDetail(id);
};

ApexUi.clicks['reopen-intervention'] = id => {
  ApexUi.modal("Rouvrir l'intervention", 'reopenForm', 'reopen-intervention', `
    <div class="form-group"><label for="roReason">Motif de la réouverture *</label>
      <textarea id="roReason" name="reason" rows="3" maxlength="1024" required></textarea></div>`,
    'Rouvrir', id);
};
ApexUi.forms['reopen-intervention'] = async (form, id) => {
  await api(`/api/interventions/${encodeURIComponent(id)}/reopen`, { method: 'POST', body: { reason: form.reason.value } });
  closeModal();
  notify('Intervention rouverte.', 'success');
  await loadInterventionDetail(id);
};

ApexUi.changes['check-item'] = async (target, el) => {
  try {
    if (isOffline()) {
      await ensureOfflineCacheOwner();
      const local = await ApexOffline.getLocalIntervention(target.id);
      await ApexOffline.localCheckItem(target.id, target.item, el.checked, state.currentUser.id, local && local.site_id);
    } else {
      const line = ((state.currentInterventionDetail || {}).checklist || []).find(c => c.id === target.item);
      await api(`/api/interventions/${encodeURIComponent(target.id)}/checklist/${encodeURIComponent(target.item)}`, {
        method: 'PUT',
        body: { done: el.checked, note: (line && line.note) || null },
      });
    }
  } catch (err) {
    el.checked = !el.checked;
    throw err;
  }
  await loadInterventionDetail(target.id);
};

ApexUi.clicks['edit-operations'] = async planId => {
  const operations = await api(`/api/maintenance/plans/${encodeURIComponent(planId)}/operations`);
  ApexUi.modal("Gamme d'opérations", 'operationsForm', 'save-operations', `
    <div class="form-group"><label for="opList">Une opération par ligne</label>
      <textarea id="opList" name="list" rows="10">${esc(operations.map(o => `${o.required ? '* ' : ''}${o.label}`).join('\n'))}</textarea>
      <small class="hint">Commencez la ligne par « * » pour rendre l'opération obligatoire à la clôture. Les interventions déjà créées ne changent pas.</small></div>`,
    'Enregistrer', planId);
};
ApexUi.forms['save-operations'] = async (form, planId) => {
  const operations = form.list.value.split('\n').map(l => l.trim()).filter(Boolean).map(l => ({
    label: l.replace(/^\*\s*/, ''),
    required: l.startsWith('*'),
  }));
  await api(`/api/maintenance/plans/${encodeURIComponent(planId)}/operations`, { method: 'PUT', body: { operations } });
  closeModal();
  notify('Gamme enregistrée.', 'success');
  await initMaintenancePlanDetailPageView(planId);
};

// ============================================================================
// RÉFÉRENTIELS : ZONES, RATTACHEMENT DES LIGNES, CAUSES DE PANNE, TAUX HORAIRE
// ============================================================================

window.ApexPages.referentiels = async view => {
  view.innerHTML = `${ApexUi.head('i-layers', 'Référentiels', 'Zones et ateliers, causes de panne et coût de la main-d\'œuvre.')}
    <div id="refBody">${ApexUi.loading}</div>`;
  await loadReferentials();
};

const REF_KINDS = {
  zones: { title: 'Zones et ateliers', one: 'une zone', usage: 'Lignes', create: 'production_lines.edit', remove: 'production_lines.delete' },
  'failure-causes': { title: 'Causes de panne', one: 'une cause', usage: 'Interventions', create: 'maintenance.manage', remove: 'maintenance.manage' },
};
let refData = {};

function refCard(kind, items) {
  const info = REF_KINDS[kind];
  return `<div class="card">
    <h2>${esc(info.title)}</h2>
    ${items.length ? `<div class="table-container"><table class="data-table"><thead><tr><th>Code</th><th>Libellé</th><th>${esc(info.usage)}</th><th>Actions</th></tr></thead><tbody>
      ${items.map(i => `<tr><td class="mono">${esc(i.code)}</td><td>${esc(i.name)}</td><td class="mono">${esc(i.usage_count)}</td><td><div class="cell-actions">
        ${hasPermission(info.create) ? `<button type="button" class="btn sm" data-x="edit-ref" data-args="${jsArg({ kind, id: i.id })}">${icon('i-edit')} <span>Modifier</span></button>` : ''}
        ${hasPermission(info.remove) ? `<button type="button" class="btn sm danger" data-x="delete-ref" data-args="${jsArg({ kind, id: i.id })}" aria-label="Supprimer">${icon('i-trash')}</button>` : ''}
      </div></td></tr>`).join('')}
    </tbody></table></div>` : '<p class="hint">Aucun élément.</p>'}
    ${hasPermission(info.create) ? `<div class="toolbar-line"><button type="button" class="btn primary" data-x="edit-ref" data-args="${jsArg({ kind, id: null })}">${icon('i-plus')} <span>Ajouter ${esc(info.one)}</span></button></div>` : ''}
  </div>`;
}

async function loadReferentials() {
  const body = document.getElementById('refBody');
  if (!body) return;
  const isLatest = latestRequest('referentials');
  try {
    const [zones, causes, lines, labor] = await Promise.all([
      api(ApexUi.withSite('/api/zones')),
      hasPermission('interventions.view') ? api(ApexUi.withSite('/api/failure-causes')) : [],
      apiAllItems('/api/production-lines', state.selectedSiteId),
      hasPermission('settings.view') ? api('/api/settings/labor') : null,
    ]);
    if (!isLatest()) return;
    refData = { zones, 'failure-causes': causes };
    const canEditLines = hasPermission('production_lines.edit');
    body.innerHTML = `
      ${refCard('zones', zones)}
      <div class="card">
        <h2>Rattachement des lignes aux zones</h2>
        ${lines.items.length ? `<div class="table-container"><table class="data-table"><thead><tr><th>Ligne</th><th>Zone</th></tr></thead><tbody>
          ${lines.items.map(l => `<tr><td><span class="mono">${esc(l.code)}</span> ${esc(l.name)}</td><td>
            <select aria-label="Zone de la ligne ${esc(l.code)}" data-x-change="line-zone" data-args="${jsArg(l.id)}" ${canEditLines ? '' : 'disabled'}>
              <option value="">Aucune zone</option>
              ${zones.filter(z => z.site_id === l.site_id).map(z => `<option value="${esc(z.id)}" ${z.id === l.zone_id ? 'selected' : ''}>${esc(z.code)} — ${esc(z.name)}</option>`).join('')}
            </select></td></tr>`).join('')}
        </tbody></table></div>` : '<p class="hint">Aucune ligne de production.</p>'}
      </div>
      ${refCard('failure-causes', causes)}
      ${labor ? `<div class="card">
        <h2>Main-d'œuvre</h2>
        <form class="toolbar-line" id="laborForm" data-x-form="labor">
          <label for="laborRate">Taux horaire général</label>
          <input type="number" id="laborRate" name="rate" min="0" max="1000000" step="0.01" value="${esc((labor.hourly_rate_cents / 100).toFixed(2))}" ${hasPermission('settings.edit') ? '' : 'disabled'} />
          ${hasPermission('settings.edit') ? '<button type="submit" class="btn primary">Enregistrer</button>' : ''}
        </form>
        <p class="hint">Le taux s'applique aux temps saisis à partir de maintenant. Un taux propre à un technicien se règle sur sa fiche utilisateur.</p>
      </div>` : ''}`;
  } catch (err) {
    if (!isLatest()) return;
    body.innerHTML = ApexUi.failure(err.message);
  }
}

ApexUi.clicks['edit-ref'] = ({ kind, id }) => {
  const item = (refData[kind] || []).find(i => i.id === id);
  ApexUi.modal(item ? `Modifier ${item.code}` : `Ajouter ${REF_KINDS[kind].one}`, 'refForm', 'save-ref', `
    ${item ? '' : renderSiteFormField(state.selectedSiteId)}
    <div class="form-group"><label for="refCode">Code *</label><input type="text" id="refCode" name="code" maxlength="64" required value="${esc(item ? item.code : '')}" /></div>
    <div class="form-group"><label for="refName">Libellé *</label><input type="text" id="refName" name="name" maxlength="128" required value="${esc(item ? item.name : '')}" /></div>`,
    'Enregistrer', { kind, id });
};
ApexUi.forms['save-ref'] = async (form, { kind, id }) => {
  const body = { code: form.code.value, name: form.name.value };
  if (!id && form.site_id) body.site_id = form.site_id.value;
  await api(id ? `/api/${kind}/${encodeURIComponent(id)}` : `/api/${kind}`, { method: id ? 'PATCH' : 'POST', body });
  closeModal();
  notify('Référentiel enregistré.', 'success');
  await loadReferentials();
};
ApexUi.clicks['delete-ref'] = async ({ kind, id }) => {
  if (!await confirmDialog('Supprimer', 'Supprimer cet élément du référentiel ?', 'Supprimer', true)) return;
  closeModal();
  await api(`/api/${kind}/${encodeURIComponent(id)}`, { method: 'DELETE' });
  notify('Élément supprimé.', 'success');
  await loadReferentials();
};
ApexUi.changes['line-zone'] = async (lineId, el) => {
  await api(`/api/production-lines/${encodeURIComponent(lineId)}`, { method: 'PATCH', body: { zone_id: el.value || null } });
  notify('Ligne rattachée.', 'success');
  await loadReferentials();
};
ApexUi.forms.labor = async form => {
  await api('/api/settings/labor', { method: 'PUT', body: { hourly_rate_cents: Math.round(Number(form.rate.value || 0) * 100) } });
  notify('Taux horaire enregistré.', 'success');
};

// ============================================================================
// CONNECTEUR IA (ADMINISTRATEUR)
// ============================================================================

const PROVIDER_LABELS = {
  anthropic: 'Anthropic (Claude)',
  openai: 'OpenAI',
  gemini: 'Google Gemini',
  compatible: 'Compatible OpenAI / local (Ollama, vLLM, Mistral, Azure…)',
};
const MODEL_HINTS = {
  anthropic: 'claude-opus-5-6',
  openai: 'nom du modèle indiqué par OpenAI',
  gemini: 'gemini-3.8-flash',
  compatible: 'nom du modèle servi (ex. mistral)',
};

window.ApexPages['connecteur-ia'] = async view => {
  view.innerHTML = `${ApexUi.head('i-server', 'Connecteur IA', 'Assistance facultative à l\'analyse des imports. L\'application fonctionne entièrement sans.')}
    <div id="llmBody">${ApexUi.loading}</div>`;
  const body = document.getElementById('llmBody');
  let config;
  try {
    config = await api('/api/llm/config');
  } catch (err) {
    body.innerHTML = ApexUi.failure(err.message);
    return;
  }
  const keyState = config.key_from_env ? 'Clé fournie par la variable d\'environnement APEX_MAINT_LLM_API_KEY.'
    : config.has_key ? `Clé enregistrée${config.key_suffix ? ` (se termine par ${config.key_suffix})` : ''}. Laissez vide pour la conserver.`
      : 'Aucune clé enregistrée.';
  const keyLost = config.key_unreadable
    ? `<div class="form-error">${icon('i-alert')}<span>La clé d'API enregistrée est illisible : la clé secrète du serveur (secret.key) a été remplacée ou perdue. Ressaisissez la clé d'API, ou restaurez secret.key depuis une sauvegarde.</span></div>`
    : '';
  body.innerHTML = `
    <div class="card">
      ${keyLost}
      <form class="form-grid" id="llmForm" data-x-form="llm-save">
        <div class="form-error" id="llmFormErrorBox" hidden>${icon('i-alert')}<span id="llmFormErrorBoxText"></span></div>
        <label class="check-line"><input type="checkbox" name="enabled" ${config.enabled ? 'checked' : ''} /> <span>Activer le connecteur</span></label>
        <div class="form-group"><label for="llmProvider">Fournisseur</label>
          <select id="llmProvider" name="provider" data-x-change="llm-provider">${ApexUi.options(PROVIDER_LABELS, config.provider)}</select></div>
        <div class="form-group"><label for="llmModel">Modèle</label>
          <input type="text" id="llmModel" name="model" maxlength="128" value="${esc(config.model)}" placeholder="${esc(MODEL_HINTS[config.provider])}" /></div>
        <div class="form-group" id="llmUrlGroup" ${config.provider === 'compatible' ? '' : 'hidden'}><label for="llmUrl">URL de base</label>
          <input type="url" id="llmUrl" name="base_url" value="${esc(config.base_url)}" placeholder="http://127.0.0.1:11434/v1" />
          <small class="hint">Une adresse de cette machine ou du réseau local n'est jointe que si la variable APEX_MAINT_LLM_ALLOW_PRIVATE_NETWORKS du serveur l'autorise ; HTTP n'est admis que dans ce cas.</small></div>
        <div class="form-group"><label for="llmKey">Clé d'API</label>
          <input type="password" id="llmKey" name="api_key" autocomplete="new-password" maxlength="512" />
          <small class="hint">${esc(keyState)} La clé est chiffrée sur le serveur et n'est jamais réaffichée. Changer de fournisseur ou d'URL l'efface.</small></div>
        <label class="check-line"><input type="checkbox" name="clear_key" /> <span>Effacer la clé enregistrée</span></label>
        <div class="form-group"><label for="llmRows">Lignes d'exemple envoyées (0 à 10)</label>
          <input type="number" id="llmRows" name="sample_rows" min="0" max="10" required value="${esc(config.sample_rows)}" /></div>
        <label class="check-line"><input type="checkbox" name="anonymize" ${config.anonymize ? 'checked' : ''} /> <span>Masquer les noms de personnes, e-mails et téléphones avant envoi</span></label>
        <label class="check-line" id="llmFallbackLine" ${config.provider === 'anthropic' ? '' : 'hidden'}><input type="checkbox" name="allow_fallback" ${config.allow_fallback ? 'checked' : ''} /> <span>En cas de refus du modèle choisi, autoriser Anthropic à traiter la demande avec un autre de ses modèles (conditions de conservation de ce modèle)</span></label>
        <div class="form-row">
          <div class="form-group"><label for="llmTimeout">Délai maximal (secondes)</label>
            <input type="number" id="llmTimeout" name="timeout_seconds" min="5" max="120" required value="${esc(config.timeout_seconds)}" /></div>
          <div class="form-group"><label for="llmTokens">Limite de jetons en réponse</label>
            <input type="number" id="llmTokens" name="max_tokens" min="256" max="16000" required value="${esc(config.max_tokens)}" /></div>
        </div>
        <div class="toolbar-line">
          <button type="submit" class="btn primary">Enregistrer</button>
          <button type="button" class="btn" data-x="llm-test">Tester la connexion</button>
          <span id="llmTestResult" class="hint" role="status"></span>
        </div>
      </form>
      <p class="hint">Seuls les en-têtes et l'échantillon d'un fichier importé sont transmis, et seulement quand l'importateur le demande. Le test porte sur la configuration enregistrée. Avec un fournisseur en ligne, ces données quittent votre réseau ; vérifiez sa durée de conservation (certains modèles Claude imposent 30 jours).</p>
    </div>`;
};

ApexUi.changes['llm-provider'] = (_, el) => {
  document.getElementById('llmUrlGroup').hidden = el.value !== 'compatible';
  document.getElementById('llmFallbackLine').hidden = el.value !== 'anthropic';
  document.getElementById('llmModel').placeholder = MODEL_HINTS[el.value] || '';
};
ApexUi.forms['llm-save'] = async form => {
  const provider = form.provider.value;
  await api('/api/llm/config', {
    method: 'PUT',
    body: {
      enabled: form.enabled.checked,
      provider,
      model: form.model.value.trim() || (provider === 'anthropic' || provider === 'gemini' ? MODEL_HINTS[provider] : ''),
      base_url: provider === 'compatible' ? form.base_url.value.trim() : '',
      api_key: form.api_key.value || null,
      clear_key: form.clear_key.checked,
      sample_rows: Number(form.sample_rows.value),
      anonymize: form.anonymize.checked,
      allow_fallback: provider === 'anthropic' && form.allow_fallback.checked,
      timeout_seconds: Number(form.timeout_seconds.value),
      max_tokens: Number(form.max_tokens.value),
    },
  });
  notify('Connecteur enregistré.', 'success');
  await window.ApexPages['connecteur-ia'](document.getElementById('view'));
};
ApexUi.clicks['llm-test'] = async (_, button) => {
  const result = document.getElementById('llmTestResult');
  button.disabled = true;
  result.textContent = 'Essai en cours…';
  try {
    const answer = await api('/api/llm/test', { method: 'POST' });
    result.textContent = `${answer.ok ? 'Réussi' : 'Échec'} : ${answer.message} (${answer.latency_ms} ms)`;
  } catch (err) {
    result.textContent = err.message;
  } finally {
    button.disabled = false;
  }
};

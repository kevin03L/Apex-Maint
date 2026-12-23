/* ============================================================================
   Apex Maint — Assistant d'importation depuis une autre GMAO.
   Étapes : fichier → correspondance → simulation → exécution.
   ============================================================================ */
'use strict';

(() => {
  const wizard = { meta: null, assistance: null, job: null, timer: null, saved: [], follow: 0 };

  const POLL_MS = 800;
  /** Attentes successives après une coupure, avant de rendre la main à l'utilisateur. */
  const RETRY_MS = [1000, 2000, 4000, 8000, 16000];
  /** Coupure réseau, délai dépassé ou serveur momentanément indisponible. */
  const isTransient = err => !err.status || err.status >= 500 || err.status === 408 || err.status === 429;

  /** Arrête le suivi en cours : sa réponse, même tardive, sera ignorée. */
  function stopFollowing() {
    clearTimeout(wizard.timer);
    wizard.follow += 1;
  }

  const JOB_STATUS = {
    analyzed: 'À vérifier',
    running: 'En cours',
    completed: 'Terminé',
    failed: 'Interrompu',
    rolled_back: 'Annulé',
  };
  const SOURCE_LABELS = { local: 'auto', profile: 'préréglage', ai: 'suggestion IA', manual: 'manuel' };
  const PROVIDER_NAMES = { anthropic: 'Anthropic', openai: 'OpenAI', gemini: 'Google Gemini', compatible: 'serveur compatible' };

  const entityLabel = key => (wizard.meta.entities.find(e => e.key === key) || { label: key }).label;
  const body = () => document.getElementById('importBody');
  const onPage = () => location.hash.startsWith('#/importation') && body();

  window.ApexPages.importation = async view => {
    stopFollowing();
    view.innerHTML = `${ApexUi.head('i-upload', 'Importation', 'Reprise des données d\'une autre GMAO : analyse, simulation puis exécution.')}
      <div id="importBody">${ApexUi.loading}</div>`;
    try {
      [wizard.meta, wizard.assistance] = await Promise.all([api('/api/imports/meta'), api('/api/imports/assistance')]);
    } catch (err) {
      body().innerHTML = ApexUi.failure(err.message);
      return;
    }
    wizard.job = null;
    await showStart();
  };

  const steps = current => `<ol class="wizard-steps">${['Fichier', 'Correspondance', 'Simulation', 'Exécution']
    .map((label, i) => `<li class="${i === current ? 'current' : ''}" ${i === current ? 'aria-current="step"' : ''}>${i + 1}. ${label}</li>`).join('')}</ol>`;

  // ------------------------------------------------------------------ Étape 1
  async function showStart() {
    stopFollowing();
    let history = [];
    try {
      history = await api(ApexUi.withSite('/api/imports'));
    } catch (err) {
      notify(err.message, 'error');
    }
    if (!onPage()) return;
    const ai = wizard.assistance;
    body().innerHTML = `${steps(0)}
      <div class="card">
        <form class="form-grid" id="importUploadForm" data-x-form="import-upload">
          <div class="form-error" id="importUploadFormErrorBox" hidden>${icon('i-alert')}<span id="importUploadFormErrorBoxText"></span></div>
          ${isAdmin() ? `${renderSiteFormField(state.selectedSiteId)}
            <p class="hint">Les lignes sans colonne « Site » vont dans ce site. Un fichier peut aussi créer des sites puis y rattacher ses lignes.</p>` : ''}
          <div class="form-group"><label for="importFile">Fichier CSV, XLSX, XLS ou JSON (10 Mio, ${esc(wizard.meta.limits.max_rows.toLocaleString('fr-FR'))} lignes au maximum)</label>
            <input type="file" id="importFile" name="file" accept=".csv,.tsv,.txt,.xlsx,.xls,.json" required /></div>
          <div class="form-group"><label for="importProfile">GMAO d'origine</label>
            <select id="importProfile" name="profile"><option value="auto">Détection automatique</option>
              ${wizard.meta.profiles.map(p => `<option value="${esc(p.key)}">${esc(p.label)}</option>`).join('')}</select>
            <small class="hint">Les préréglages reprennent les noms de colonnes usuels : vérifiez toujours la correspondance proposée.</small></div>
          ${ai.enabled ? `<label class="check-line"><input type="checkbox" name="assist" /> <span>Demander l'aide de l'IA (${esc(PROVIDER_NAMES[ai.provider] || ai.provider)}, ${esc(ai.model)})</span></label>
            <p class="hint">Seront transmis : le nom des feuilles, les en-têtes et ${esc(ai.sample_rows)} ligne(s) d'exemple${ai.anonymize ? ', noms, e-mails et téléphones masqués' : ' sans masquage des données personnelles'}.</p>` : ''}
          <div class="toolbar-line"><button type="submit" class="btn primary">${icon('i-upload')} <span>Analyser le fichier</span></button></div>
        </form>
      </div>
      <div class="card">
        <h2>Lots précédents</h2>
        ${history.length ? `<div class="table-container"><table class="data-table"><thead><tr><th>Date</th><th>Fichier</th><th>État</th><th>Créés</th><th>Mis à jour</th><th>Ignorés</th><th>Rejetés</th><th>Actions</th></tr></thead><tbody>
          ${history.map(j => `<tr><td>${esc(formatDate(j.created_at))}</td><td>${esc(j.filename)}</td><td><span class="badge">${esc(JOB_STATUS[j.status] || j.status)}</span></td>
            <td class="mono">${esc(j.created_count)}</td><td class="mono">${esc(j.updated_count)}</td><td class="mono">${esc(j.skipped_count)}</td><td class="mono">${esc(j.error_count)}</td>
            <td><div class="cell-actions"><button type="button" class="btn sm" data-x="import-open" data-args="${jsArg(j.id)}">Ouvrir</button></div></td></tr>`).join('')}
        </tbody></table></div>` : '<p class="hint">Aucun import pour le moment.</p>'}
      </div>`;
  }

  ApexUi.forms['import-upload'] = async form => {
    const file = form.file.files[0];
    if (!file) throw new Error('Choisissez un fichier.');
    if (file.size > wizard.meta.limits.max_file_bytes) throw new Error('Fichier trop volumineux (10 Mio au maximum).');
    const query = new URLSearchParams({ filename: file.name, profile: form.profile.value });
    if (form.site_id && form.site_id.value) query.set('site_id', form.site_id.value);
    const assist = form.assist && form.assist.checked;
    let job = await api(`/api/imports?${query}`, { method: 'POST', body: file, headers: { 'Content-Type': 'application/octet-stream' } });
    if (assist) {
      notify('Analyse par l\'IA en cours…', 'info');
      job = await api(`/api/imports/${encodeURIComponent(job.id)}/assist`, { method: 'POST' });
    }
    await showMapping(job);
  };

  ApexUi.clicks['import-open'] = async id => {
    const job = await api(`/api/imports/${encodeURIComponent(id)}`);
    if (job.status === 'analyzed') await showMapping(job);
    else showResult(job);
  };
  ApexUi.clicks['import-home'] = () => showStart();

  // ------------------------------------------------------------------ Étape 2
  function confidence(map) {
    if (!map) return '<span class="hint">ignorée</span>';
    const percent = Math.round(map.confidence * 100);
    const level = percent >= 90 ? 'ok' : percent >= 70 ? 'warn' : 'ko';
    return `<span class="badge badge-state-${level}">${esc(percent)} %</span> <span class="badge ${map.source === 'ai' ? 'badge-ai' : ''}">${esc(SOURCE_LABELS[map.source] || map.source)}</span>
      ${map.reason ? `<div class="hint">${esc(map.reason)}</div>` : ''}`;
  }

  function datasetCard(dataset, index) {
    const entity = wizard.meta.entities.find(e => e.key === dataset.entity);
    const fieldOptions = current => `<option value="">— Ignorer —</option>${entity.fields
      .map(f => `<option value="${esc(f.key)}" ${f.key === current ? 'selected' : ''}>${esc(f.label)}${f.required ? ' *' : ''}</option>`).join('')}`;
    const missing = entity.fields.filter(f => f.required && !dataset.columns.some(c => c.mapping && c.mapping.field === f.key));
    const saved = wizard.saved.filter(p => p.name);
    return `<div class="card" data-dataset="${esc(index)}">
      <h2>${esc(dataset.name)} <span class="hint">${esc(dataset.rows)} ligne(s)</span></h2>
      <div class="toolbar-line">
        <label class="check-line"><input type="checkbox" data-role="enabled" ${dataset.enabled ? 'checked' : ''} /> <span>Importer</span></label>
        <label>Contenu
          <select data-x-change="import-entity" data-args="${jsArg(dataset.name)}">
            ${wizard.meta.entities.map(e => `<option value="${esc(e.key)}" ${e.key === dataset.entity ? 'selected' : ''}>${esc(e.label)}</option>`).join('')}
          </select></label>
        <span class="hint">Détection : ${esc(Math.round(dataset.entity_confidence * 100))} %</span>
        ${saved.length ? `<select aria-label="Profil enregistré" data-x-change="import-apply-profile" data-args="${jsArg(dataset.name)}">
          <option value="">Appliquer un profil enregistré…</option>${saved.map(p => `<option value="${esc(p.id)}">${esc(p.name)} (${esc(entityLabel(p.entity))})</option>`).join('')}</select>` : ''}
        <button type="button" class="btn sm" data-x="import-save-profile" data-args="${jsArg(dataset.name)}">Enregistrer cette correspondance</button>
      </div>
      ${dataset.entity === 'site' ? `<p class="hint">${isAdmin()
        ? 'Seul le nom d\'un site est enregistré. Son code sert uniquement à y rattacher les lignes de ce fichier.'
        : 'La création de sites est réservée à l\'administrateur : laissez ce contenu désactivé.'}</p>` : ''}
      <div class="table-container"><table class="data-table"><thead><tr><th>Colonne du fichier</th><th>Exemples</th><th>Champ Apex Maint</th><th>Confiance</th></tr></thead><tbody>
        ${dataset.columns.map((c, i) => `<tr><td><b>${esc(c.header)}</b></td><td class="hint">${esc(c.samples.join(' · ').slice(0, 120))}</td>
          <td><select aria-label="Champ pour ${esc(c.header)}" data-column="${esc(i)}">${fieldOptions(c.mapping ? c.mapping.field : '')}</select></td>
          <td>${confidence(c.mapping)}</td></tr>`).join('')}
      </tbody></table></div>
      ${missing.length ? `<div class="form-row">${missing.map(f => `<div class="form-group"><label>Valeur par défaut — ${esc(f.label)} *
          <input type="text" data-default="${esc(f.key)}" maxlength="512" value="${esc(dataset.defaults[f.key] || '')}" /></label></div>`).join('')}</div>
        <p class="hint">Champs requis sans colonne : affectez une colonne ou indiquez une valeur par défaut.</p>` : ''}
      ${dataset.values.length ? `<h3>Correspondance des valeurs</h3><div class="table-container"><table class="data-table"><thead><tr><th>Champ</th><th>Valeur du fichier</th><th>Lignes</th><th>Valeur Apex Maint</th></tr></thead><tbody>
        ${dataset.values.map(v => {
          const field = entity.fields.find(f => f.key === v.field);
          return `<tr><td>${esc(field.label)}</td><td>${esc(v.source)}</td><td class="mono">${esc(v.count)}</td>
            <td><select aria-label="Valeur pour ${esc(v.source)}" data-value-field="${esc(v.field)}" data-value-source="${esc(v.source)}">
              <option value="">— Non reconnue (ligne rejetée) —</option>
              ${field.values.map(t => `<option value="${esc(t)}" ${t === v.target ? 'selected' : ''}>${esc(VALUE_LABELS[t] || t)}</option>`).join('')}
            </select></td></tr>`;
        }).join('')}
      </tbody></table></div>` : ''}
    </div>`;
  }

  async function showMapping(job) {
    stopFollowing();
    wizard.job = job;
    try {
      wizard.saved = await api('/api/imports/profiles');
    } catch (_) {
      wizard.saved = [];
    }
    if (!onPage()) return;
    const ai = job.report.ai;
    body().innerHTML = `${steps(1)}
      ${ai ? (ai.used
        ? `<div class="card"><h2><span class="badge badge-ai">IA</span> Analyse de ${esc(ai.model)}</h2><p>${esc(ai.summary)}</p>
            ${ai.cleaning.length ? `<ul>${ai.cleaning.map(c => `<li>${esc(c)}</li>`).join('')}</ul>` : ''}
            <p class="hint">${esc(ai.applied)} proposition(s) reprise(s). Vérifiez-les : rien n'est écrit sans votre validation.</p></div>`
        : `<div class="machine-state-alert">${icon('i-info')}<span>IA indisponible (${esc(ai.error)}). L'analyse locale ci-dessous reste complète.</span></div>`) : ''}
      <div class="card toolbar-line">
        <b>${esc(job.filename)}</b>
        <span class="hint">GMAO détectée : ${esc((wizard.meta.profiles.find(p => p.key === job.profile) || {}).label || job.profile)}</span>
        <label>Doublons
          <select id="importStrategy">${ApexUi.options({ skip: 'Ignorer', update: 'Mettre à jour / fusionner', create: 'Créer quand même' }, job.options.strategy)}</select></label>
        <label>Format des dates
          <select id="importDates">${ApexUi.options({ auto: 'Automatique', dmy: 'jour/mois/année', mdy: 'mois/jour/année' }, job.options.date_order)}</select></label>
      </div>
      ${job.datasets.map(datasetCard).join('')}
      <div class="toolbar-line">
        <button type="button" class="btn" data-x="import-home">Retour</button>
        <button type="button" class="btn danger" data-x="import-discard">Abandonner ce lot</button>
        <button type="button" class="btn primary" data-x="import-simulate">Simuler l'import</button>
      </div>`;
  }

  /** Relit les choix de l'écran et les enregistre sur le serveur. */
  async function saveMapping() {
    const datasets = wizard.job.datasets.map((dataset, index) => {
      const card = body().querySelector(`[data-dataset="${index}"]`);
      const values = {};
      card.querySelectorAll('[data-value-field]').forEach(select => {
        if (!select.value) return;
        values[select.dataset.valueField] = values[select.dataset.valueField] || {};
        values[select.dataset.valueField][select.dataset.valueSource] = select.value;
      });
      const defaults = {};
      card.querySelectorAll('[data-default]').forEach(input => {
        if (input.value.trim()) defaults[input.dataset.default] = input.value.trim();
      });
      return {
        name: dataset.name,
        enabled: card.querySelector('[data-role="enabled"]').checked,
        entity: dataset.entity,
        mapping: Array.from(card.querySelectorAll('[data-column]')).map(select => select.value || null),
        values,
        defaults,
      };
    });
    wizard.job = await api(`/api/imports/${encodeURIComponent(wizard.job.id)}`, {
      method: 'PUT',
      body: {
        options: { strategy: document.getElementById('importStrategy').value, date_order: document.getElementById('importDates').value },
        datasets,
      },
    });
  }

  ApexUi.changes['import-entity'] = async (dataset, el) => {
    wizard.job = await api(`/api/imports/${encodeURIComponent(wizard.job.id)}/entity`, { method: 'PUT', body: { dataset, entity: el.value } });
    await showMapping(wizard.job);
  };
  ApexUi.changes['import-apply-profile'] = async (dataset, el) => {
    if (!el.value) return;
    const job = await api(`/api/imports/${encodeURIComponent(wizard.job.id)}/profiles/${encodeURIComponent(el.value)}`, { method: 'PUT', body: { dataset } });
    await showMapping(job);
  };
  ApexUi.clicks['import-save-profile'] = async dataset => {
    await saveMapping();
    ApexUi.modal('Enregistrer la correspondance', 'profileForm', 'import-profile', `
      <div class="form-group"><label for="profileName">Nom du profil *</label><input type="text" id="profileName" name="name" maxlength="80" required /></div>
      <p class="hint">Un profil du même nom est remplacé.</p>`, 'Enregistrer', dataset);
  };
  ApexUi.forms['import-profile'] = async (form, dataset) => {
    await api(`/api/imports/${encodeURIComponent(wizard.job.id)}/profiles`, { method: 'POST', body: { name: form.name.value, dataset } });
    closeModal();
    notify('Profil enregistré.', 'success');
    await showMapping(wizard.job);
  };
  ApexUi.clicks['import-discard'] = async () => {
    if (!await confirmDialog('Abandonner le lot', 'Le contenu du fichier analysé sera effacé.', 'Abandonner', true)) return;
    closeModal();
    await api(`/api/imports/${encodeURIComponent(wizard.job.id)}`, { method: 'DELETE' });
    await showStart();
  };

  // ------------------------------------------------------------------ Étape 3
  ApexUi.clicks['import-simulate'] = async (_, button) => {
    button.disabled = true;
    try {
      await saveMapping();
      wizard.job = await api(`/api/imports/${encodeURIComponent(wizard.job.id)}/simulate`, { method: 'POST' });
      showSimulation();
    } finally {
      button.disabled = false;
    }
  };
  ApexUi.clicks['import-back-mapping'] = () => showMapping(wizard.job);

  function report(summary, verbs) {
    return `<div class="stat-line">
        <span><b>${esc(summary.created)}</b> ${verbs[0]}</span><span><b>${esc(summary.updated)}</b> ${verbs[1]}</span>
        <span><b>${esc(summary.skipped)}</b> ${verbs[2]}</span><span><b>${esc(summary.errors)}</b> rejetées</span></div>
      <div class="table-container"><table class="data-table"><thead><tr><th>Contenu</th><th>${verbs[0]}</th><th>${verbs[1]}</th><th>${verbs[2]}</th><th>Rejetées</th></tr></thead><tbody>
        ${summary.by_entity.map(e => `<tr><td>${esc(entityLabel(e.entity))}</td><td class="mono">${esc(e.created)}</td><td class="mono">${esc(e.updated)}</td><td class="mono">${esc(e.skipped)}</td><td class="mono">${esc(e.errors)}</td></tr>`).join('')}
      </tbody></table></div>
      ${summary.warnings.length ? `<h3>Avertissements</h3><ul>${summary.warnings.map(w => `<li>${esc(w)}</li>`).join('')}</ul>` : ''}
      ${summary.rejected_sample.length ? `<h3>Premières lignes rejetées</h3><div class="table-container"><table class="data-table"><thead><tr><th>Feuille</th><th>Ligne</th><th>Cause</th></tr></thead><tbody>
        ${summary.rejected_sample.map(r => `<tr><td>${esc(r.dataset)}</td><td class="mono">${esc(r.line)}</td><td>${esc(r.reason)}</td></tr>`).join('')}
      </tbody></table></div>` : ''}`;
  }

  const rejectsButton = job => (job.error_count
    ? `<button type="button" class="btn" data-x="import-rejects" data-args="${jsArg(job.id)}">${icon('i-download')} <span>Lignes rejetées (CSV)</span></button>` : '');

  function showSimulation() {
    const job = wizard.job;
    const summary = job.report.simulation;
    const writes = summary.created + summary.updated;
    body().innerHTML = `${steps(2)}
      <div class="card"><h2>Résultat de la simulation</h2><p class="hint">Rien n'a encore été écrit.</p>${report(summary, ['à créer', 'à mettre à jour', 'ignorées'])}</div>
      <div class="toolbar-line">
        <button type="button" class="btn" data-x="import-back-mapping">Revoir la correspondance</button>
        ${rejectsButton(job)}
        <button type="button" class="btn primary" data-x="import-execute" ${writes ? '' : 'disabled'}>Exécuter l'import</button>
      </div>`;
  }

  ApexUi.clicks['import-rejects'] = id => downloadFile(`/api/imports/${encodeURIComponent(id)}/rejects`);

  // ------------------------------------------------------------------ Étape 4
  ApexUi.clicks['import-execute'] = async (_, button) => {
    if (!await confirmDialog('Exécuter l\'import', `Écrire les données de « ${wizard.job.filename} » dans la base ?`, 'Exécuter')) return;
    closeModal();
    button.disabled = true;
    const id = wizard.job.id;
    try {
      showResult(await api(`/api/imports/${encodeURIComponent(id)}/execute`, { method: 'POST' }));
    } catch (err) {
      if (!isTransient(err)) {
        button.disabled = false;
        throw err;
      }
      // La demande a pu aboutir malgré la coupure : l'état du lot fait foi.
      follow(id, RETRY_MS[0]);
    }
  };

  /** Relit le lot après `delay`, en patientant de plus en plus tant que le réseau manque. */
  function follow(id, delay, failures = 0) {
    stopFollowing();
    const current = wizard.follow;
    wizard.timer = setTimeout(async () => {
      if (current !== wizard.follow || !onPage()) return;
      let job;
      try {
        job = await api(`/api/imports/${encodeURIComponent(id)}`);
      } catch (err) {
        if (current !== wizard.follow || !onPage()) return;
        if (isTransient(err) && failures < RETRY_MS.length) follow(id, RETRY_MS[failures], failures + 1);
        else showInterrupted(id, err);
        return;
      }
      if (current === wizard.follow) showResult(job);
    }, delay);
  }

  function showInterrupted(id, err) {
    body().innerHTML = `${steps(3)}
      <div class="card" role="alert"><h2>Suivi interrompu</h2>
        <div class="form-error">${icon('i-alert')}<span>${esc(err.message)}</span></div>
        <p class="hint">L'import continue peut-être sur le serveur. Reprenez le suivi dès que la connexion est rétablie.</p></div>
      <div class="toolbar-line">
        <button type="button" class="btn" data-x="import-home">Nouvel import</button>
        <button type="button" class="btn primary" data-x="import-resume" data-args="${jsArg(id)}">${icon('i-refresh')} <span>Reprendre le suivi</span></button>
      </div>`;
  }

  ApexUi.clicks['import-resume'] = async id => showResult(await api(`/api/imports/${encodeURIComponent(id)}`));

  function showResult(job) {
    wizard.job = job;
    stopFollowing();
    if (!onPage()) return;
    // Exécution jamais reçue par le serveur : retour à la correspondance, rien n'a été écrit.
    if (job.status === 'analyzed') {
      notify('L\'import n\'a pas démarré. Relancez la simulation puis l\'exécution.', 'error');
      return showMapping(job);
    }
    if (job.status === 'running') {
      body().innerHTML = `${steps(3)}
        <div class="card" role="status"><h2>Import en cours</h2>
          <progress class="wide" max="${esc(Math.max(job.total_rows, 1))}" value="${esc(job.processed_rows)}"></progress>
          <p>${esc(job.processed_rows)} ligne(s) sur ${esc(job.total_rows)}</p></div>`;
      follow(job.id, POLL_MS);
      return;
    }
    const summary = job.report.result;
    const undone = job.report.rollback;
    // Des sites ont pu être créés ou retirés : le sélecteur d'en-tête suit.
    if (summary && summary.by_entity.some(e => e.entity === 'site')) loadSites();
    body().innerHTML = `${steps(3)}
      <div class="card"><h2>${esc(job.filename)} — ${esc(JOB_STATUS[job.status] || job.status)}</h2>
        ${job.status === 'failed' ? `<div class="form-error">${icon('i-alert')}<span>L'import a été interrompu. Les lots déjà écrits restent annulables.</span></div>` : ''}
        ${summary ? report(summary, ['créées', 'mises à jour', 'ignorées']) : `<p>${esc(job.created_count)} créées, ${esc(job.updated_count)} mises à jour, ${esc(job.skipped_count)} ignorées, ${esc(job.error_count)} rejetées.</p>`}
        ${undone ? `<h3>Annulation</h3><p>${esc(undone.undone)} écriture(s) annulée(s).
          ${Object.keys(undone.kept).length ? `Conservées car utilisées ou modifiées depuis : ${esc(Object.entries(undone.kept).map(([k, n]) => `${n} (${entityLabel(k)})`).join(', '))}.` : ''}</p>` : ''}
      </div>
      <div class="toolbar-line">
        <button type="button" class="btn" data-x="import-home">Nouvel import</button>
        ${rejectsButton(job)}
        ${job.status === 'completed' || job.status === 'failed' ? `<button type="button" class="btn danger" data-x="import-rollback">${icon('i-history')} <span>Annuler ce lot</span></button>` : ''}
      </div>`;
  }

  ApexUi.clicks['import-rollback'] = async () => {
    if (!await confirmDialog('Annuler ce lot', 'Les enregistrements créés seront supprimés et les valeurs mises à jour restaurées, sauf ceux utilisés ou modifiés depuis.', 'Annuler le lot', true)) return;
    closeModal();
    showResult(await api(`/api/imports/${encodeURIComponent(wizard.job.id)}/rollback`, { method: 'POST' }));
  };

  const VALUE_LABELS = {
    low: 'Basse / faible', medium: 'Moyenne', high: 'Haute', critical: 'Critique',
    operational: 'Opérationnel', degraded: 'Dégradé', out_of_service: 'Hors service',
    open: 'Ouverte', in_progress: 'En cours', completed: 'Clôturée', cancelled: 'Annulée',
    corrective: 'Corrective', preventive: 'Préventive', a_posteriori: 'A posteriori', hors_equipement: 'Hors équipement',
    piece: 'Pièce', metre: 'Mètre', litre: 'Litre', kg: 'Kilogramme', lot: 'Lot', boite: 'Boîte',
    magasin: 'Magasin', allee: 'Allée', rack: 'Rack', bac: 'Bac',
    technicien: 'Technicien', responsable: 'Responsable', production: 'Production',
    daily: 'Quotidienne', weekly: 'Hebdomadaire', monthly: 'Mensuelle', quarterly: 'Trimestrielle', yearly: 'Annuelle', interval_days: 'Intervalle en jours',
  };
})();

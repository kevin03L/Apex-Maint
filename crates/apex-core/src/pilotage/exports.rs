//! Exports filtrés : neutralisation des formules et types natifs dans les classeurs, et mise
//! en forme des PDF (listes, rapports, fiche d'intervention).
use super::pdf::{Body, Section};
use crate::{
    interventions, maintenance, referentiel, stock, store, Actor, Cursor, MaintError, Permission,
};
use chrono::{Datelike, Timelike};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use std::collections::BTreeMap;
pub type Params = BTreeMap<String, String>;
pub fn neutralize(s: &str) -> String {
    if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{s}")
    } else {
        s.into()
    }
}
fn fail(e: impl std::fmt::Display) -> MaintError {
    MaintError::Internal(format!("Génération du document impossible : {e}"))
}
fn string(p: &Params, k: &str) -> Option<String> {
    p.get(k).cloned().filter(|s| !s.is_empty())
}
fn boolean(p: &Params, k: &str) -> Result<Option<bool>, MaintError> {
    p.get(k)
        .map(|s| {
            s.parse()
                .map_err(|_| MaintError::BadRequest(format!("Filtre booléen invalide : {k}")))
        })
        .transpose()
}
pub async fn list(
    pool: &SqlitePool,
    actor: &Actor,
    name: &str,
    p: &Params,
) -> Result<Vec<Value>, MaintError> {
    actor.require_permission(Permission::ExportsRun)?;
    let mut cursor = None;
    let mut items = Vec::new();
    loop {
        let (mut rows, next) = match name {
            "interventions" => {
                let page = interventions::list_interventions(
                    pool,
                    actor,
                    interventions::InterventionFilter {
                        q: string(p, "q"),
                        site_id: string(p, "site_id"),
                        status: string(p, "status"),
                        r#type: string(p, "type"),
                        priority: string(p, "priority"),
                        machine_state: string(p, "machine_state"),
                        equipment_id: string(p, "equipment_id"),
                        assigned_to: string(p, "assigned_to"),
                        parent_id: string(p, "parent_id"),
                        date_from: string(p, "date_from"),
                        date_to: string(p, "date_to"),
                        cursor: cursor.clone(),
                        limit: 200,
                    },
                )
                .await?;
                (
                    page.items.into_iter().map(|v| json!(v)).collect::<Vec<_>>(),
                    page.next_cursor,
                )
            }
            "equipments" => {
                let page = referentiel::list_equipments(
                    pool,
                    actor,
                    referentiel::EquipmentFilter {
                        q: string(p, "q"),
                        site_id: string(p, "site_id"),
                        status: string(p, "status"),
                        criticality: string(p, "criticality"),
                        production_line_id: string(p, "production_line_id"),
                        parent_id: string(p, "parent_id"),
                        cursor: cursor.clone(),
                        limit: 200,
                    },
                )
                .await?;
                (
                    page.items.into_iter().map(|v| json!(v)).collect(),
                    page.next_cursor,
                )
            }
            "parts" => {
                let page = stock::list_parts(
                    pool,
                    actor,
                    stock::PartFilter {
                        q: string(p, "q"),
                        site_id: string(p, "site_id"),
                        category: string(p, "category"),
                        supplier_id: string(p, "supplier_id"),
                        low_stock: boolean(p, "low_stock")?,
                        cursor: cursor.clone(),
                        limit: 200,
                    },
                )
                .await?;
                (
                    page.items.into_iter().map(|v| json!(v)).collect(),
                    page.next_cursor,
                )
            }
            "stock" => {
                let rows = stock::list_stock(
                    pool,
                    actor,
                    stock::StockFilter {
                        site_id: string(p, "site_id"),
                        part_id: string(p, "part_id"),
                        location_id: string(p, "location_id"),
                    },
                )
                .await?;
                (rows.into_iter().map(|v| json!(v)).collect(), None)
            }
            "movements" => {
                let page = stock::list_stock_movements(
                    pool,
                    actor,
                    stock::StockMovementFilter {
                        q: string(p, "q"),
                        site_id: string(p, "site_id"),
                        part_id: string(p, "part_id"),
                        movement_type: string(p, "movement_type"),
                        intervention_id: string(p, "intervention_id"),
                        location_id: string(p, "location_id"),
                        user_id: string(p, "user_id"),
                        date_from: string(p, "date_from"),
                        date_to: string(p, "date_to"),
                        cursor: cursor.clone(),
                        limit: 200,
                    },
                )
                .await?;
                (
                    page.items.into_iter().map(|v| json!(v)).collect(),
                    page.next_cursor,
                )
            }
            "maintenance_plans" => {
                let page = maintenance::list_plans(
                    pool,
                    actor,
                    maintenance::PlanFilter {
                        q: string(p, "q"),
                        site_id: string(p, "site_id"),
                        equipment_id: string(p, "equipment_id"),
                        frequency: string(p, "frequency"),
                        active: boolean(p, "active")?,
                        due: string(p, "due"),
                        cursor: cursor.clone(),
                        limit: 200,
                    },
                )
                .await?;
                (
                    page.items.into_iter().map(|v| json!(v)).collect(),
                    page.next_cursor,
                )
            }
            "audit" => {
                let page = super::audit::list(
                    pool,
                    actor,
                    &super::audit::Filter {
                        from: string(p, "from"),
                        to: string(p, "to"),
                        site_id: string(p, "site_id"),
                        user_id: string(p, "user_id"),
                        entity: string(p, "entity"),
                        action: string(p, "action"),
                        entity_id: string(p, "entity_id"),
                        q: string(p, "q"),
                        cursor: cursor.as_ref().map(Cursor::encode),
                        limit: Some(1000),
                    },
                )
                .await?;
                (
                    page["items"].as_array().cloned().unwrap_or_default(),
                    page["next_cursor"].as_str().map(str::to_owned),
                )
            }
            _ => return Err(MaintError::NotFound("Liste à exporter".into())),
        };
        items.append(&mut rows);
        let limit = if p.get("format").is_some_and(|s| s == "pdf") {
            5000
        } else {
            100000
        };
        if items.len() > limit {
            return Err(MaintError::PayloadTooLarge(format!(
                "Export limité à {limit} lignes ; affinez les filtres"
            )));
        }
        match next {
            Some(c) => cursor = Some(Cursor::decode(&c)?),
            None => break,
        }
    }
    Ok(items)
}
pub async fn record(
    pool: &SqlitePool,
    actor: &Actor,
    name: &str,
    format: &str,
    params: &Params,
    count: usize,
) -> Result<(), MaintError> {
    actor.require_permission(Permission::ExportsRun)?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    store::audit(
        &mut tx,
        actor,
        store::Audit {
            action: "export",
            entity: "export",
            entity_id: None,
            site_id: actor.site_id.as_deref(),
            before: None,
            after: Some(json!({"type":name,"format":format,"filters":params,"row_count":count})),
            ip: None,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(())
}
/// Colonnes exportées par liste : chemin dans la représentation JSON (`a.b` pour un objet
/// imbriqué) et libellé de l'en-tête.
fn columns(name: &str) -> Option<&'static [(&'static str, &'static str)]> {
    Some(match name {
        "interventions" => &[
            ("code", "Code"),
            ("title", "Titre"),
            ("type", "Type"),
            ("priority", "Priorité"),
            ("status", "Statut"),
            ("machine_state", "État machine"),
            ("equipment.code", "Équipement"),
            ("equipment.name", "Nom de l'équipement"),
            ("reported_by.display_name", "Déclarée par"),
            ("reported_at", "Déclarée le"),
            ("started_at", "Démarrée le"),
            ("completed_at", "Terminée le"),
            ("duration_minutes", "Durée (min)"),
            ("solution_report", "Compte rendu"),
        ],
        "equipments" => &[
            ("code", "Code"),
            ("name", "Nom"),
            ("status", "Statut"),
            ("production_line.name", "Ligne de production"),
            ("parent.code", "Équipement parent"),
            ("manufacturer", "Fabricant"),
            ("model", "Modèle"),
            ("serial_number", "N° de série"),
            ("commissioned_on", "Mise en service"),
            ("children_count", "Sous-équipements"),
            ("documents_count", "Documents"),
        ],
        "parts" => &[
            ("reference", "Référence"),
            ("name", "Désignation"),
            ("category", "Catégorie"),
            ("unit", "Unité"),
            ("unit_price_cents", "Prix unitaire"),
            ("total_stock", "Stock"),
            ("total_reserved", "Réservé"),
            ("total_available", "Disponible"),
            ("effective_threshold", "Seuil d'alerte"),
            ("is_low_stock", "Stock bas"),
            ("supplier.name", "Fournisseur"),
            ("supplier_reference", "Réf. fournisseur"),
            ("manufacturer", "Fabricant"),
            ("manufacturer_reference", "Réf. fabricant"),
        ],
        "stock" => &[
            ("part_reference", "Référence"),
            ("part_name", "Désignation"),
            ("location_code", "Emplacement"),
            ("location_name", "Nom de l'emplacement"),
            ("quantity", "Quantité"),
            ("reserved_quantity", "Réservé"),
            ("available_quantity", "Disponible"),
            ("updated_at", "Mis à jour le"),
        ],
        "movements" => &[
            ("created_at", "Date"),
            ("movement_type", "Type"),
            ("part_reference", "Référence"),
            ("part_name", "Désignation"),
            ("quantity", "Quantité"),
            ("delta", "Écart d'inventaire"),
            ("from_location_code", "Depuis"),
            ("to_location_code", "Vers"),
            ("intervention_code", "Intervention"),
            ("unit_price_cents", "Prix unitaire"),
            ("reason", "Motif"),
            ("user_display_name", "Utilisateur"),
        ],
        "maintenance_plans" => &[
            ("code", "Code"),
            ("title", "Titre"),
            ("equipment.code", "Équipement"),
            ("equipment.name", "Nom de l'équipement"),
            ("frequency", "Fréquence"),
            ("interval_days", "Intervalle (jours)"),
            ("counter_interval", "Intervalle compteur"),
            ("priority", "Priorité"),
            ("next_due_date", "Prochaine échéance"),
            ("next_due_counter", "Échéance compteur"),
            ("lead_days", "Anticipation (jours)"),
            ("estimated_minutes", "Durée estimée (min)"),
            ("auto_generate", "Génération automatique"),
            ("active", "Actif"),
        ],
        "audit" => &[
            ("created_at", "Date"),
            ("user_display_name", "Utilisateur"),
            ("action", "Action"),
            ("entity", "Entité"),
            ("entity_id", "Identifiant"),
            ("ip", "Adresse IP"),
            ("before", "Avant"),
            ("after", "Après"),
        ],
        _ => return None,
    })
}
/// Libellé français d'une clé exportée ; à défaut, la clé elle-même.
pub fn label(key: &str) -> String {
    let known: &[(&str, &str)] = &[
        ("section", "Section"),
        ("equipment_code", "Code équipement"),
        ("equipment_name", "Équipement"),
        ("user_display_name", "Intervenant"),
        ("name", "Désignation"),
        ("reference", "Référence"),
        ("key", "Libellé"),
        ("count", "Nombre"),
        ("equipment_id", "Équipement"),
        ("user_id", "Utilisateur"),
        ("part_id", "Pièce"),
        ("failures", "Pannes"),
        ("closed_failures", "Pannes closes"),
        ("downtime_minutes", "Arrêt (min)"),
        ("mttr_minutes", "MTTR (min)"),
        ("mtbf_minutes", "MTBF (min)"),
        ("no_failures", "Aucune panne"),
        ("message", "Message"),
        ("due_count", "Échéances dues"),
        ("on_time_count", "Réalisées à l'heure"),
        ("compliance_percent", "Respect (%)"),
        ("parts_cost_cents", "Coût des pièces"),
        ("cost_cents", "Coût"),
        ("value_cents", "Valeur"),
        ("threshold", "Seuil"),
        ("low", "Stock bas"),
        ("response_mean_minutes", "Délai moyen de réponse (min)"),
        ("response_median_minutes", "Délai médian de réponse (min)"),
        ("code", "Code"),
        ("title", "Titre"),
        ("type", "Type"),
        ("priority", "Priorité"),
        ("status", "Statut"),
        ("machine_state", "État machine"),
        ("reported_at", "Déclarée le"),
        ("started_at", "Démarrée le"),
        ("completed_at", "Terminée le"),
        ("duration_minutes", "Durée (min)"),
        ("solution_report", "Compte rendu"),
        ("quantity", "Quantité"),
        ("unit_price_cents", "Prix unitaire"),
        ("labor_cost_cents", "Coût de la main-d'œuvre"),
        ("total_cost_cents", "Coût total"),
        ("backlog", "Arriéré"),
        ("pending_requests", "Demandes à qualifier"),
        ("overdue", "En retard"),
        ("preventive_overdue", "Préventif en retard"),
        ("preventive_completed", "Préventif réalisé"),
        ("corrective_completed", "Correctif réalisé"),
        ("preventive_ratio_percent", "Part du préventif (%)"),
        ("availability_percent", "Disponibilité (%)"),
    ];
    known
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, l)| (*l).to_string())
        .unwrap_or_else(|| key.to_string())
}
/// Colonne d'export : clé (chemin JSON, qui guide aussi le format) et en-tête affiché.
#[derive(Debug, Clone)]
pub struct Column {
    pub key: String,
    pub label: String,
}
impl From<&str> for Column {
    fn from(key: &str) -> Self {
        Self {
            key: key.into(),
            label: label(key),
        }
    }
}
/// Valeur d'une colonne : chemin `a.b` vers un objet imbriqué.
fn lookup(row: &Value, path: &str) -> Value {
    path.split('.')
        .try_fold(row, |v, k| v.get(k))
        .cloned()
        .unwrap_or(Value::Null)
}
/// Libellé français des codes d'énumération, pour une lecture directe du fichier.
pub fn code_label(key: &str, code: &str) -> Option<&'static str> {
    let field = key.rsplit('.').next().unwrap_or(key);
    Some(match (field, code) {
        ("status", "open") => "Ouverte",
        ("status", "in_progress") => "En cours",
        ("status", "completed") => "Clôturée",
        ("status", "cancelled") => "Annulée",
        ("status", "operational") => "En service",
        ("status", "degraded") => "Dégradé",
        ("status", "out_of_service") => "Hors service",
        ("priority", "low") => "Basse",
        ("priority", "medium") => "Moyenne",
        ("priority", "high") => "Haute",
        ("priority", "critical") => "Critique",
        ("type", "corrective") => "Corrective",
        ("type", "preventive") => "Préventive",
        ("type", "a_posteriori") => "A posteriori",
        ("type", "hors_equipement") => "Hors équipement",
        ("machine_state", "ARRET") => "À l'arrêt",
        ("machine_state", "DEGRADE") => "Dégradé",
        ("machine_state", "FONCTIONNEL") => "Fonctionnel",
        ("movement_type", "in") => "Entrée",
        ("movement_type", "out") => "Sortie",
        ("movement_type", "transfer") => "Transfert",
        ("movement_type", "adjustment") => "Inventaire",
        ("frequency", "daily") => "Quotidienne",
        ("frequency", "weekly") => "Hebdomadaire",
        ("frequency", "monthly") => "Mensuelle",
        ("frequency", "quarterly") => "Trimestrielle",
        ("frequency", "yearly") => "Annuelle",
        ("frequency", "interval_days") => "Tous les N jours",
        ("frequency", "counter") => "Compteur",
        ("unit", "piece") => "Pièce",
        ("unit", "metre") => "Mètre",
        ("unit", "litre") => "Litre",
        ("unit", "kg") => "kg",
        ("unit", "lot") => "Lot",
        ("unit", "boite") => "Boîte",
        _ => return None,
    })
}
/// Tableau d'export : colonnes choisies pour les listes connues ; sinon toutes les clés
/// simples, sans identifiants techniques ni objets imbriqués.
pub fn table(name: &str, rows: &[Value]) -> (Vec<Column>, Vec<Vec<Value>>) {
    let keys: Vec<Column> = match columns(name) {
        Some(cols) => cols
            .iter()
            .map(|(k, l)| Column {
                key: (*k).into(),
                label: (*l).into(),
            })
            .collect(),
        None => {
            let mut keys = std::collections::BTreeSet::new();
            for row in rows {
                if let Some(o) = row.as_object() {
                    keys.extend(
                        o.iter()
                            .filter(|(k, v)| {
                                !matches!(k.as_str(), "id" | "site_id")
                                    && !k.ends_with("_id")
                                    && !v.is_object()
                                    && !v.is_array()
                            })
                            .map(|(k, _)| k.clone()),
                    );
                }
            }
            // La section d'un rapport ouvre chaque ligne.
            let mut keys: Vec<String> = keys.into_iter().collect();
            if let Some(i) = keys.iter().position(|k| k == "section") {
                let section = keys.remove(i);
                keys.insert(0, section);
            }
            keys.into_iter().map(|k| Column::from(k.as_str())).collect()
        }
    };
    let data = rows
        .iter()
        .map(|r| {
            keys.iter()
                .map(|k| {
                    let v = lookup(r, &k.key);
                    match v.as_str().and_then(|s| code_label(&k.key, s)) {
                        Some(l) => json!(l),
                        None => v,
                    }
                })
                .collect()
        })
        .collect();
    (keys, data)
}
fn date(s: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::parse_from_rfc3339(s).ok()
}
/// Date civile `AAAA-MM-JJ` (mise en service, échéance), sans fuseau.
fn civil_date(s: &str) -> Option<chrono::NaiveDate> {
    if s.len() == 10 {
        chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
    } else {
        None
    }
}
/// Montant en euros à partir de centimes : « 1 234,56 € », espaces insécables.
fn money(cents: i64) -> String {
    let abs = cents.unsigned_abs();
    let units = (abs / 100).to_string();
    let mut grouped = String::new();
    for (i, c) in units.chars().enumerate() {
        if i > 0 && (units.len() - i).is_multiple_of(3) {
            grouped.push('\u{a0}');
        }
        grouped.push(c);
    }
    let sign = if cents < 0 { "-" } else { "" };
    format!("{sign}{grouped},{:02}\u{a0}€", abs % 100)
}
/// Valeur d'un PDF : texte intact (aucune formule à neutraliser) et montants en euros.
fn pdf_display(v: &Value, key: &str) -> String {
    match v.as_i64() {
        Some(n) if key.ends_with("_cents") => money(n),
        _ => match v.as_str() {
            Some(s) if civil_date(s).is_none() && date(s).is_none() => s.into(),
            _ => display(v, key),
        },
    }
}
fn display(v: &Value, key: &str) -> String {
    if v.is_null() {
        return String::new();
    }
    if let Some(b) = v.as_bool() {
        return if b { "Oui" } else { "Non" }.into();
    }
    if let Some(d) = v.as_str().and_then(civil_date) {
        return d.format("%d/%m/%Y").to_string();
    }
    if key.ends_with("_cents") {
        if let Some(n) = v.as_i64() {
            return format!("{:.2}", n as f64 / 100.).replace('.', ",");
        }
    }
    if let Some(s) = v.as_str() {
        if let Some(d) = date(s) {
            return d
                .with_timezone(&chrono::Local)
                .format("%d/%m/%Y %H:%M")
                .to_string();
        }
        return neutralize(s);
    }
    if v.is_number() {
        // Décimaux (délais, taux) arrondis au centième ; entiers inchangés.
        if let (None, Some(n)) = (v.as_i64(), v.as_f64()) {
            let rounded = format!("{n:.2}");
            let rounded = rounded.trim_end_matches('0').trim_end_matches('.');
            return rounded.replace('.', ",");
        }
        return v.to_string().replace('.', ",");
    }
    neutralize(&v.to_string())
}
pub fn csv_line(headers: &[Column], row: &[Value]) -> Vec<u8> {
    let mut s = row
        .iter()
        .enumerate()
        .map(|(i, v)| format!("\"{}\"", display(v, &headers[i].key).replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(";");
    s.push_str("\r\n");
    s.into_bytes()
}
pub fn csv(headers: &[Column], rows: &[Vec<Value>]) -> Vec<u8> {
    let mut out = vec![0xef, 0xbb, 0xbf];
    out.extend(csv_line(
        headers,
        &headers.iter().map(|c| json!(c.label)).collect::<Vec<_>>(),
    ));
    for r in rows {
        out.extend(csv_line(headers, r));
    }
    out
}
pub fn xlsx(headers: &[Column], rows: &[Vec<Value>]) -> Result<Vec<u8>, MaintError> {
    let mut workbook = rust_xlsxwriter::Workbook::new();
    let sheet = workbook.add_worksheet();
    let header = rust_xlsxwriter::Format::new().set_bold();
    let money = rust_xlsxwriter::Format::new().set_num_format("# ##0.00 \"€\"");
    let dt = rust_xlsxwriter::Format::new().set_num_format("dd/mm/yyyy hh:mm");
    let day = rust_xlsxwriter::Format::new().set_num_format("dd/mm/yyyy");
    for (col, key) in headers.iter().enumerate() {
        sheet
            .write_string_with_format(0, col as u16, neutralize(&key.label), &header)
            .map_err(fail)?;
    }
    for (row, values) in rows.iter().enumerate() {
        for (col, value) in values.iter().enumerate() {
            let (r, c) = (row as u32 + 1, col as u16);
            if let Some(n) = value.as_f64() {
                if headers[col].key.ends_with("_cents") {
                    sheet
                        .write_number_with_format(r, c, n / 100., &money)
                        .map_err(fail)?;
                } else {
                    sheet.write_number(r, c, n).map_err(fail)?;
                }
            } else if let Some(b) = value.as_bool() {
                sheet.write_boolean(r, c, b).map_err(fail)?;
            } else if let Some(d) = value.as_str().and_then(civil_date) {
                let value = rust_xlsxwriter::ExcelDateTime::from_ymd(
                    d.year() as u16,
                    d.month() as u8,
                    d.day() as u8,
                )
                .map_err(fail)?;
                sheet
                    .write_datetime_with_format(r, c, &value, &day)
                    .map_err(fail)?;
            } else if let Some(d) = value.as_str().and_then(date) {
                let d = d.with_timezone(&chrono::Local);
                let value = rust_xlsxwriter::ExcelDateTime::from_ymd(
                    d.year() as u16,
                    d.month() as u8,
                    d.day() as u8,
                )
                .and_then(|v| v.and_hms(d.hour() as u16, d.minute() as u8, d.second() as f64))
                .map_err(fail)?;
                sheet
                    .write_datetime_with_format(r, c, &value, &dt)
                    .map_err(fail)?;
            } else if !value.is_null() {
                sheet
                    .write_string(
                        r,
                        c,
                        neutralize(
                            value
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| value.to_string())
                                .as_str(),
                        ),
                    )
                    .map_err(fail)?;
            }
        }
    }
    sheet.set_freeze_panes(1, 0).map_err(fail)?;
    if !headers.is_empty() {
        sheet
            .autofilter(0, 0, rows.len() as u32, headers.len() as u16 - 1)
            .map_err(fail)?;
    }
    sheet.autofit();
    workbook.save_to_buffer().map_err(fail)
}
/// Titre français d'un export PDF ; les lignes d'un rapport commencent par leur section.
fn pdf_title<'a>(name: &'a str, headers: &[Column]) -> &'a str {
    let report = headers.first().is_some_and(|c| c.key == "section");
    match name {
        "activity" if report => "Rapport d'activité",
        "reliability" if report => "Rapport de fiabilité",
        "preventive" if report => "Rapport de maintenance préventive",
        "costs" if report => "Rapport des coûts",
        "stock" if report => "Rapport de stock",
        "kpi" if report => "Indicateurs de maintenance",
        "interventions" => "Liste des interventions",
        "equipments" => "Liste des équipements",
        "parts" => "Liste des pièces",
        "stock" => "État du stock",
        "movements" => "Mouvements de stock",
        "maintenance_plans" => "Plans de maintenance préventive",
        other => other,
    }
}
pub fn pdf(
    name: &str,
    headers: &[Column],
    rows: &[Vec<Value>],
    landscape: bool,
) -> Result<Vec<u8>, MaintError> {
    let records = rows.iter().map(|row| {
        headers
            .iter()
            .zip(row)
            .filter(|(_, value)| !value.is_null())
            .map(|(key, value)| (key.label.as_str(), pdf_display(value, &key.key)))
            .collect()
    });
    super::pdf::render(pdf_title(name, headers), records, landscape)
}

const MISSING: &str = "Non renseigné";

/// Date et heure locales d'un horodatage ; date civile ou texte tel quel à défaut.
fn when(s: &str) -> String {
    pdf_display(&json!(s), "")
}
fn translated(key: &str, code: &str) -> String {
    code_label(key, code).unwrap_or(code).to_string()
}
/// Durée en minutes, doublée en heures à partir d'une heure.
fn minutes(m: i64) -> String {
    if m < 60 {
        format!("{m} min")
    } else {
        format!("{m} min ({} h {:02})", m / 60, m % 60)
    }
}
fn filled(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Gamme cochée : une ligne par opération.
fn checklist_section(checklist: Option<&Value>) -> Section {
    let items = checklist.and_then(Value::as_array);
    let Some(items) = items.filter(|items| !items.is_empty()) else {
        return Section {
            title: "Gamme opératoire".into(),
            body: Body::Fields(vec![("Gamme", "Aucune opération".into())]),
        };
    };
    let mut done = 0;
    let rows = items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let at = item["done_at"].as_str();
            done += usize::from(at.is_some());
            let trace = match (at, item["done_by_name"].as_str()) {
                (Some(at), Some(by)) => format!("{}\n{by}", when(at)),
                (Some(at), None) => when(at),
                _ => String::new(),
            };
            vec![
                (i + 1).to_string(),
                item["label"].as_str().unwrap_or_default().into(),
                if item["required"].as_bool() == Some(true) {
                    "Oui"
                } else {
                    "Non"
                }
                .into(),
                if at.is_some() { "Oui" } else { "Non" }.into(),
                trace,
                item["note"].as_str().unwrap_or_default().into(),
            ]
        })
        .collect();
    Section {
        title: format!(
            "Gamme opératoire ({done} sur {} opérations réalisées)",
            items.len()
        ),
        body: Body::Table {
            widths: &[0.05, 0.34, 0.11, 0.08, 0.17, 0.25],
            header: &[
                "N°",
                "Opération",
                "Obligatoire",
                "Faite",
                "Fait le / par",
                "Note",
            ],
            rows,
        },
    }
}

/// Fiche PDF d'une intervention. `parts` vaut `None` sans la permission de consulter le stock :
/// ni pièces ni aucun coût (pièces, main-d'œuvre, total) ne sont alors écrits.
pub fn intervention_sheet(
    i: &interventions::Intervention,
    parts: Option<&[stock::InterventionPart]>,
    plan_url: Option<&str>,
) -> Result<Vec<u8>, MaintError> {
    let mut general = vec![
        ("Code", i.code.clone()),
        ("Titre", i.title.clone()),
        ("Type", translated("type", &i.r#type)),
        ("Priorité", translated("priority", &i.priority)),
        ("Statut", translated("status", &i.status)),
    ];
    if i.approval == "pending" {
        general.push(("Validation", "Demande à qualifier".into()));
    }
    general.push((
        "État machine",
        translated("machine_state", &i.machine_state),
    ));
    general.push((
        "Équipement",
        i.equipment
            .as_ref()
            .map_or("Aucun".into(), |e| format!("{} — {}", e.code, e.name)),
    ));
    if let Some(p) = &i.parent {
        general.push(("Intervention parente", format!("{} — {}", p.code, p.title)));
    }
    if let Some(plan) = &i.maintenance_plan {
        let text = |k: &str| plan[k].as_str().unwrap_or_default();
        general.push((
            "Plan préventif",
            format!("{} — {}", text("code"), text("title")),
        ));
    }
    if let Some(occurrence) = &i.maintenance_occurrence {
        if let Some(due) = occurrence["due_date"].as_str() {
            general.push(("Échéance traitée", when(due)));
        }
        if let Some(due) = occurrence["due_counter"].as_i64() {
            general.push(("Échéance compteur", due.to_string()));
        }
    }
    if let Some(url) = plan_url {
        general.push(("Lien vers le plan", url.into()));
    }
    if let Some(u) = &i.reported_by {
        general.push(("Déclarée par", u.display_name.clone()));
    }
    if let Some(d) = filled(i.description.as_deref()) {
        general.push(("Description", d));
    }
    if i.documents_count > 0 {
        general.push(("Documents joints", i.documents_count.to_string()));
    }

    let mut dates = vec![("Déclarée le", when(&i.reported_at))];
    if let Some(d) = &i.planned_start {
        dates.push(("Planifiée le", when(d)));
    }
    if let Some(m) = i.planned_minutes {
        dates.push(("Durée prévue", minutes(m)));
    }
    let optional = |d: &Option<String>| d.as_deref().map_or(MISSING.into(), when);
    dates.push(("Démarrée le", optional(&i.started_at)));
    dates.push(("Terminée le", optional(&i.completed_at)));
    dates.push((
        "Durée de l'intervention",
        i.duration_minutes.map_or(MISSING.into(), minutes),
    ));
    if let Some(d) = &i.cancelled_at {
        dates.push(("Annulée le", when(d)));
        if let Some(u) = &i.cancelled_by {
            dates.push(("Annulée par", u.display_name.clone()));
        }
        if let Some(reason) = filled(i.cancel_reason.as_deref()) {
            dates.push(("Motif d'annulation", reason));
        }
    }

    let text = |v: &Option<String>| filled(v.as_deref()).unwrap_or_else(|| MISSING.into());
    let diagnosis = vec![
        ("Symptôme", text(&i.symptom)),
        ("Cause", text(&i.cause)),
        ("Remède", text(&i.remedy)),
        ("Famille de cause", text(&i.failure_cause_label)),
        ("Compte rendu", text(&i.solution_report)),
    ];

    let mut sections = vec![
        Section {
            title: "Informations générales".into(),
            body: Body::Fields(general),
        },
        Section {
            title: "Dates et durées".into(),
            body: Body::Fields(dates),
        },
        Section {
            title: "Diagnostic et compte rendu".into(),
            body: Body::Fields(diagnosis),
        },
        checklist_section(i.checklist.as_ref()),
    ];

    let time: i64 = i
        .technicians
        .iter()
        .filter_map(|t| t.duration_minutes)
        .sum();
    let mut team: Vec<Vec<String>> = i
        .technicians
        .iter()
        .map(|t| {
            vec![
                t.display_name.clone(),
                if t.is_lead {
                    "Responsable"
                } else {
                    "Intervenant"
                }
                .into(),
                t.duration_minutes.map_or(MISSING.into(), minutes),
            ]
        })
        .collect();
    if team.is_empty() {
        team.push(vec![
            "Aucun intervenant".into(),
            String::new(),
            String::new(),
        ]);
    } else {
        team.push(vec!["Temps total".into(), String::new(), minutes(time)]);
    }
    sections.push(Section {
        title: "Intervenants et temps passés".into(),
        body: Body::Table {
            widths: &[0.5, 0.2, 0.3],
            header: &["Intervenant", "Rôle", "Temps passé"],
            rows: team,
        },
    });

    if let Some(subs) = i.sub_interventions.as_ref().filter(|s| !s.is_empty()) {
        sections.push(Section {
            title: "Sous-interventions".into(),
            body: Body::Table {
                widths: &[0.2, 0.6, 0.2],
                header: &["Code", "Titre", "Statut"],
                rows: subs
                    .iter()
                    .map(|s| {
                        vec![
                            s.code.clone(),
                            s.title.clone(),
                            translated("status", &s.status),
                        ]
                    })
                    .collect(),
            },
        });
    }

    if let Some(parts) = parts {
        let mut total = 0;
        let mut rows: Vec<Vec<String>> = parts
            .iter()
            .map(|p| {
                let amount = p.quantity.saturating_mul(p.unit_price_cents);
                total = i64::saturating_add(total, amount);
                vec![
                    p.part_reference.clone(),
                    p.part_name.clone(),
                    p.location_code.clone(),
                    p.quantity.to_string(),
                    money(p.unit_price_cents),
                    money(amount),
                ]
            })
            .collect();
        if rows.is_empty() {
            let mut none = vec![String::new(); 6];
            none[1] = "Aucune pièce consommée".into();
            rows.push(none);
        }
        sections.push(Section {
            title: "Pièces consommées".into(),
            body: Body::Table {
                widths: &[0.22, 0.3, 0.14, 0.09, 0.125, 0.125],
                header: &[
                    "Référence",
                    "Désignation",
                    "Emplacement",
                    "Quantité",
                    "Prix unitaire",
                    "Montant",
                ],
                rows,
            },
        });
        sections.push(Section {
            title: "Coûts".into(),
            body: Body::Fields(vec![
                ("Coût des pièces", money(total)),
                ("Coût de la main-d'œuvre", money(i.labor_cost_cents)),
                ("Coût total", money(total + i.labor_cost_cents)),
            ]),
        });
    }

    super::pdf::document(&format!("Fiche d'intervention {}", i.code), &sections)
}

#[cfg(test)]
#[path = "pdf_tests.rs"]
mod pdf_tests;

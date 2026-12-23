//! Importation depuis une GMAO concurrente : analyse, simulation, exécution par lots,
//! rejets et annulation. Chaque lot est rattaché à un site et journalisé.

pub mod ai;
pub mod exec;
pub mod fields;
pub mod parse;

use crate::{
    documents::storage::FileStore,
    domain::{
        password,
        site::{resolve_site_id_for_create, resolve_site_id_for_query, SitePolicy},
    },
    llm,
    store::{self, Audit},
    Actor, MaintError, Permission,
};
use exec::{Item, Run, Strategy};
use fields::{DateOrder, Decimals, Kind};
use parse::Table;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{FromRow, SqliteConnection, SqlitePool};
use std::collections::{BTreeMap, HashMap, HashSet};

const BATCH: usize = 200;
const MAX_STORED_ERRORS: usize = 20_000;
/// Au-delà, un lot « en cours » sans progrès a été interrompu (arrêt du serveur).
const STALE_MINUTES: i64 = 10;
/// L'analyse d'un fichier coûte du CPU et de la mémoire : deux à la fois au plus, les suivantes
/// patientent puis sont refusées.
static ANALYSES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
const ANALYSIS_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

async fn analysis_slot(
    wait: std::time::Duration,
) -> Result<tokio::sync::SemaphorePermit<'static>, MaintError> {
    tokio::time::timeout(wait, ANALYSES.acquire())
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or_else(|| {
            MaintError::TooManyRequests(
                "Trop d'analyses de fichiers en cours : réessayez dans un instant".into(),
            )
        })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColumnMap {
    pub field: String,
    pub confidence: f64,
    /// « local », « profile », « ai » ou « manual ».
    pub source: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Dataset {
    #[serde(flatten)]
    pub table: Table,
    pub enabled: bool,
    pub entity: String,
    pub entity_confidence: f64,
    pub mapping: Vec<Option<ColumnMap>>,
    /// champ → valeur d'origine → valeur cible.
    #[serde(default)]
    pub values: BTreeMap<String, BTreeMap<String, String>>,
    /// champ → valeur appliquée aux cellules vides.
    #[serde(default)]
    pub defaults: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Options {
    pub strategy: String,
    /// « auto », « dmy » ou « mdy ».
    pub date_order: String,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            strategy: "skip".into(),
            date_order: "auto".into(),
        }
    }
}

#[derive(Debug, Clone, FromRow)]
struct Job {
    id: String,
    site_id: String,
    status: String,
    filename: String,
    format: String,
    profile: String,
    datasets: String,
    options: String,
    report: String,
    simulated: bool,
    total_rows: i64,
    processed_rows: i64,
    created_count: i64,
    updated_count: i64,
    skipped_count: i64,
    error_count: i64,
    created_at: String,
    updated_at: String,
    executed_at: Option<String>,
    rolled_back_at: Option<String>,
}

fn require(actor: &Actor) -> Result<(), MaintError> {
    actor.require_permission(Permission::ImportsRun)?;
    if actor.user_id.is_empty() {
        return Err(MaintError::Forbidden("Utilisateur requis".into()));
    }
    Ok(())
}

fn internal(e: serde_json::Error) -> MaintError {
    MaintError::Internal(format!("Lot d'import illisible : {e}"))
}

async fn job(conn: &mut SqliteConnection, actor: &Actor, id: &str) -> Result<Job, MaintError> {
    // Un lot d'administrateur visant plusieurs sites reste invisible aux autres rôles.
    sqlx::query_as("SELECT * FROM import_jobs WHERE id=?1 AND (?2 OR (site_id=?3 AND COALESCE(json_extract(report,'$.multi_site'),0)=0))")
        .bind(id)
        .bind(actor.is_admin())
        .bind(&actor.site_id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(|| MaintError::NotFound("Lot d'import".into()))
}

fn datasets(job: &Job) -> Result<Vec<Dataset>, MaintError> {
    serde_json::from_str(&job.datasets).map_err(internal)
}

fn options(job: &Job) -> Result<Options, MaintError> {
    serde_json::from_str(&job.options).map_err(internal)
}

// ============================================================================
// ANALYSE
// ============================================================================

fn mapping_for(
    entity: &'static fields::Entity,
    profile: &fields::Profile,
    table: &Table,
) -> Vec<Option<ColumnMap>> {
    fields::map_columns(entity, profile, &table.headers, &table.rows)
        .into_iter()
        .map(|m| {
            m.map(|m| ColumnMap {
                field: m.field.to_string(),
                confidence: (m.confidence * 100.0).round() / 100.0,
                source: m.source.to_string(),
                reason: None,
            })
        })
        .collect()
}

/// Analyse locale : entité et correspondance de chaque tableau.
pub fn analyze(tables: Vec<Table>, profile: &fields::Profile) -> Vec<Dataset> {
    let mut list: Vec<Dataset> = tables
        .into_iter()
        .map(|table| {
            let (entity, confidence) =
                fields::detect_entity(profile, &table.name, &table.headers, &table.rows);
            Dataset {
                mapping: mapping_for(entity, profile, &table),
                enabled: true,
                entity: entity.key.to_string(),
                entity_confidence: (confidence * 100.0).round() / 100.0,
                values: BTreeMap::new(),
                defaults: BTreeMap::new(),
                table,
            }
        })
        .collect();
    sort_by_dependency(&mut list);
    list
}

fn rank(entity: &str) -> usize {
    fields::ENTITIES
        .iter()
        .position(|e| e.key == entity)
        .unwrap_or(usize::MAX)
}

fn sort_by_dependency(list: &mut [Dataset]) {
    list.sort_by_key(|d| rank(&d.entity));
}

/// Vrai si un administrateur prépare un lot qui peut écrire sur d'autres sites que le sien.
fn spans_sites(actor: &Actor, list: &[Dataset]) -> bool {
    actor.is_admin()
        && list.iter().any(|d| {
            d.entity == "site"
                || d.defaults.contains_key("site")
                || d.mapping.iter().flatten().any(|m| m.field == "site")
        })
}

/// Vue d'un jeu de données pour l'assistant : colonnes, valeurs à faire correspondre et manques.
fn describe(dataset: &Dataset) -> Value {
    let entity = fields::entity(&dataset.entity);
    let table = &dataset.table;
    let columns: Vec<Value> = table
        .headers
        .iter()
        .enumerate()
        .map(|(c, header)| {
            let samples: Vec<&str> = table
                .rows
                .iter()
                .map(|r| r[c].as_str())
                .filter(|v| !parse::clean(v).is_empty())
                .take(3)
                .collect();
            json!({"header": header, "mapping": dataset.mapping[c], "samples": samples})
        })
        .collect();
    let mut values = Vec::new();
    for (c, map) in dataset.mapping.iter().enumerate() {
        let Some(map) = map else { continue };
        let Some(Kind::Enum(targets)) = entity
            .and_then(|e| e.fields.iter().find(|f| f.key == map.field))
            .map(|f| f.kind)
        else {
            continue;
        };
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for row in &table.rows {
            let value = parse::clean(&row[c]);
            if !value.is_empty() && (counts.len() < 60 || counts.contains_key(&value)) {
                *counts.entry(value).or_default() += 1;
            }
        }
        for (value, count) in counts {
            let chosen = dataset.values.get(&map.field).and_then(|m| m.get(&value));
            let target = chosen
                .map(String::as_str)
                .or_else(|| fields::enum_value(targets, &value));
            values.push(
                json!({"field": map.field, "source": value, "target": target, "count": count}),
            );
        }
    }
    let missing: Vec<&str> = entity
        .map(|e| {
            e.fields
                .iter()
                .filter(|f| {
                    f.required
                        && !dataset.mapping.iter().flatten().any(|m| m.field == f.key)
                        && !dataset.defaults.contains_key(f.key)
                })
                .map(|f| f.label)
                .collect()
        })
        .unwrap_or_default();
    json!({
        "name": table.name,
        "enabled": dataset.enabled,
        "entity": dataset.entity,
        "entity_confidence": dataset.entity_confidence,
        "rows": table.rows.len(),
        "columns": columns,
        "values": values,
        "defaults": dataset.defaults,
        "missing_required": missing,
        "preview": table.rows.iter().take(5).collect::<Vec<_>>(),
    })
}

fn view(job: &Job, with_datasets: bool) -> Result<Value, MaintError> {
    let report: Value = serde_json::from_str(&job.report).map_err(internal)?;
    let mut value = json!({
        "id": job.id, "site_id": job.site_id, "status": job.status, "filename": job.filename,
        "format": job.format, "profile": job.profile, "options": options(job)?,
        "simulated": job.simulated, "total_rows": job.total_rows,
        "processed_rows": job.processed_rows, "created_count": job.created_count,
        "updated_count": job.updated_count, "skipped_count": job.skipped_count,
        "error_count": job.error_count, "created_at": job.created_at,
        "executed_at": job.executed_at, "rolled_back_at": job.rolled_back_at,
        "report": report,
    });
    if with_datasets {
        value["datasets"] = Value::Array(datasets(job)?.iter().map(describe).collect());
    }
    Ok(value)
}

/// Catalogue affiché par l'assistant : entités, champs et préréglages.
pub fn meta(actor: &Actor) -> Result<Value, MaintError> {
    require(actor)?;
    let entities: Vec<Value> = fields::ENTITIES
        .iter()
        .map(|e| {
            json!({"key": e.key, "label": e.label, "fields": e.fields.iter().map(|f| {
                let values: Vec<&str> = match f.kind { Kind::Enum(t) => t.iter().map(|v| v.0).collect(), _ => Vec::new() };
                json!({"key": f.key, "label": f.label, "required": f.required, "values": values})
            }).collect::<Vec<_>>()})
        })
        .collect();
    Ok(json!({
        "entities": entities,
        "profiles": fields::PROFILES.iter().map(|p| json!({"key": p.key, "label": p.label})).collect::<Vec<_>>(),
        "limits": {"max_file_bytes": parse::MAX_FILE_BYTES, "max_rows": parse::MAX_ROWS, "max_columns": parse::MAX_COLUMNS},
    }))
}

pub struct Upload {
    pub site_id: Option<String>,
    pub filename: String,
    /// « auto » ou clé d'un préréglage.
    pub profile: String,
    pub bytes: Vec<u8>,
}

/// Lit le fichier, l'analyse localement et enregistre un lot à vérifier.
pub async fn create(pool: &SqlitePool, actor: &Actor, upload: Upload) -> Result<Value, MaintError> {
    require(actor)?;
    let site = resolve_site_id_for_create(actor, upload.site_id.as_deref(), SitePolicy::Strict)?;
    // Seul le nom est conservé : il n'est jamais utilisé comme chemin.
    let filename: String = upload
        .filename
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(160)
        .collect();
    if filename.is_empty() {
        return Err(MaintError::BadRequest("Nom de fichier requis".into()));
    }
    let requested = upload.profile.clone();
    if requested != "auto" && fields::profile(&requested).is_none() {
        return Err(MaintError::BadRequest("Préréglage inconnu".into()));
    }
    let bytes = upload.bytes;
    let name = filename.clone();
    let admin = actor.is_admin();
    let slot = analysis_slot(ANALYSIS_WAIT).await?;
    let parsed = tokio::task::spawn_blocking(move || {
        // Le créneau suit le calcul, même si la requête est abandonnée.
        let _slot = slot;
        let (format, tables) = parse::read(&name, &bytes)?;
        let detected = fields::detect_profile(
            tables
                .iter()
                .flat_map(|t| t.headers.iter().map(String::as_str)),
        );
        let key = if requested == "auto" {
            detected
        } else {
            &requested
        };
        let profile = fields::profile(key).expect("préréglage contrôlé");
        let mut list = analyze(tables, profile);
        // Seul un administrateur crée des sites : le jeu est proposé désactivé aux autres.
        if !admin {
            list.iter_mut()
                .filter(|d| d.entity == "site")
                .for_each(|d| d.enabled = false);
        }
        Ok::<_, MaintError>((format, profile.key, detected, list))
    })
    .await
    .map_err(|_| MaintError::BadRequest("Fichier illisible ou corrompu".into()))??;
    let (format, profile, detected, list) = parsed;
    let total: usize = list.iter().map(|d| d.table.rows.len()).sum();
    let id = store::id();
    let now = store::now();
    let report = json!({"profile_detected": detected, "ai": null, "simulation": null, "multi_site": spans_sites(actor, &list)});
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    crate::domain::sql::ensure_site_exists(&mut tx, &site).await?;
    // Les brouillons abandonnés ne conservent pas indéfiniment le contenu des fichiers.
    let cutoff = (chrono::Utc::now() - chrono::Duration::days(7))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    sqlx::query("UPDATE import_jobs SET datasets='[]',status='failed' WHERE status='analyzed' AND updated_at<?")
        .bind(cutoff)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO import_jobs(id,site_id,status,filename,format,profile,datasets,options,report,total_rows,created_by_id,created_at,updated_at) VALUES(?,?,'analyzed',?,?,?,?,?,?,?,?,?,?)")
        .bind(&id).bind(&site).bind(&filename).bind(format).bind(profile)
        .bind(serde_json::to_string(&list).map_err(internal)?)
        .bind(serde_json::to_string(&Options::default()).map_err(internal)?)
        .bind(report.to_string()).bind(total as i64).bind(&actor.user_id).bind(&now).bind(&now)
        .execute(&mut *tx).await?;
    store::audit(
        &mut tx,
        actor,
        Audit {
            action: "import_upload",
            entity: "import_job",
            entity_id: Some(&id),
            site_id: Some(&site),
            before: None,
            after: Some(json!({"filename": filename, "format": format, "rows": total})),
            ip: None,
        },
    )
    .await?;
    let created = job(&mut tx, actor, &id).await?;
    tx.commit().await?;
    view(&created, true)
}

async fn draft(conn: &mut SqliteConnection, actor: &Actor, id: &str) -> Result<Job, MaintError> {
    let job = job(conn, actor, id).await?;
    if job.status != "analyzed" {
        return Err(MaintError::Conflict("Ce lot n'est plus modifiable".into()));
    }
    Ok(job)
}

/// Enregistre un lot modifié ; la simulation précédente ne vaut plus.
async fn store_draft(
    pool: &SqlitePool,
    actor: &Actor,
    id: &str,
    previous: &str,
    list: &[Dataset],
    options: &Options,
    report: &Value,
) -> Result<Value, MaintError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    draft(&mut tx, actor, id).await?;
    let mut report = report.clone();
    if spans_sites(actor, list) {
        report["multi_site"] = json!(true);
    }
    let changed = sqlx::query("UPDATE import_jobs SET datasets=?,options=?,report=?,simulated=0,error_count=0,updated_at=? WHERE id=? AND updated_at=?")
        .bind(serde_json::to_string(list).map_err(internal)?)
        .bind(serde_json::to_string(options).map_err(internal)?)
        .bind(report.to_string())
        .bind(store::now())
        .bind(id)
        .bind(previous)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if changed == 0 {
        return Err(MaintError::Conflict(
            "Le lot a changé entre-temps : rechargez-le".into(),
        ));
    }
    sqlx::query("DELETE FROM import_job_errors WHERE job_id=?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let updated = job(&mut tx, actor, id).await?;
    tx.commit().await?;
    view(&updated, true)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetEdit {
    pub name: String,
    pub enabled: bool,
    pub entity: String,
    /// Champ choisi pour chaque colonne, dans l'ordre ; `null` pour ignorer la colonne.
    pub mapping: Vec<Option<String>>,
    #[serde(default)]
    pub values: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default)]
    pub defaults: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    pub options: Options,
    pub datasets: Vec<DatasetEdit>,
}

fn edited(dataset: &Dataset, edit: DatasetEdit) -> Result<Dataset, MaintError> {
    let entity = fields::entity(&edit.entity)
        .ok_or_else(|| MaintError::BadRequest("Entité inconnue".into()))?;
    if edit.mapping.len() != dataset.table.headers.len() {
        return Err(MaintError::BadRequest(
            "Correspondance incomplète des colonnes".into(),
        ));
    }
    let valid = |key: &str| entity.fields.iter().any(|f| f.key == key);
    let mut used = HashSet::new();
    let same_entity = edit.entity == dataset.entity;
    let mut mapping = Vec::with_capacity(edit.mapping.len());
    for (index, field) in edit.mapping.into_iter().enumerate() {
        let Some(field) = field.filter(|f| !f.is_empty()) else {
            mapping.push(None);
            continue;
        };
        if !valid(&field) || !used.insert(field.clone()) {
            return Err(MaintError::BadRequest(
                "Champ inconnu ou affecté à deux colonnes".into(),
            ));
        }
        let kept = dataset.mapping[index]
            .as_ref()
            .filter(|m| same_entity && m.field == field)
            .cloned();
        mapping.push(Some(kept.unwrap_or(ColumnMap {
            field,
            confidence: 1.0,
            source: "manual".into(),
            reason: None,
        })));
    }
    let size = edit.values.values().map(BTreeMap::len).sum::<usize>() + edit.defaults.len();
    if size > 2000
        || edit
            .values
            .keys()
            .chain(edit.defaults.keys())
            .any(|k| !valid(k))
        || edit
            .values
            .values()
            .flat_map(|m| m.iter().flat_map(|(a, b)| [a, b]))
            .chain(edit.defaults.values())
            .any(|v| v.len() > 512)
    {
        return Err(MaintError::BadRequest(
            "Règles de transformation invalides".into(),
        ));
    }
    Ok(Dataset {
        table: dataset.table.clone(),
        enabled: edit.enabled,
        entity: edit.entity,
        entity_confidence: if same_entity {
            dataset.entity_confidence
        } else {
            1.0
        },
        mapping,
        values: edit.values,
        defaults: edit
            .defaults
            .into_iter()
            .filter(|(_, v)| !v.is_empty())
            .collect(),
    })
}

/// Correspondances et règles revues par l'utilisateur.
pub async fn update(
    pool: &SqlitePool,
    actor: &Actor,
    id: &str,
    edit: Edit,
) -> Result<Value, MaintError> {
    require(actor)?;
    Strategy::parse(&edit.options.strategy)?;
    if !["auto", "dmy", "mdy"].contains(&edit.options.date_order.as_str()) {
        return Err(MaintError::BadRequest("Format de date inconnu".into()));
    }
    let current = draft(&mut *pool.acquire().await?, actor, id).await?;
    let list = datasets(&current)?;
    if edit.datasets.len() != list.len() {
        return Err(MaintError::BadRequest("Jeux de données incomplets".into()));
    }
    let mut updated = Vec::with_capacity(list.len());
    for dataset_edit in edit.datasets {
        let source = list
            .iter()
            .find(|d| d.table.name == dataset_edit.name)
            .ok_or_else(|| MaintError::BadRequest("Jeu de données inconnu".into()))?;
        updated.push(edited(source, dataset_edit)?);
    }
    sort_by_dependency(&mut updated);
    let mut report: Value = serde_json::from_str(&current.report).map_err(internal)?;
    report["simulation"] = Value::Null;
    store_draft(
        pool,
        actor,
        id,
        &current.updated_at,
        &updated,
        &edit.options,
        &report,
    )
    .await
}

/// Changement d'entité : la correspondance locale est recalculée pour la nouvelle cible.
pub async fn retarget(
    pool: &SqlitePool,
    actor: &Actor,
    id: &str,
    name: &str,
    entity: &str,
) -> Result<Value, MaintError> {
    require(actor)?;
    let entity =
        fields::entity(entity).ok_or_else(|| MaintError::BadRequest("Entité inconnue".into()))?;
    let current = draft(&mut *pool.acquire().await?, actor, id).await?;
    let profile = fields::profile(&current.profile).unwrap_or(&fields::PROFILES[0]);
    let mut list = datasets(&current)?;
    let dataset = list
        .iter_mut()
        .find(|d| d.table.name == name)
        .ok_or_else(|| MaintError::BadRequest("Jeu de données inconnu".into()))?;
    dataset.mapping = mapping_for(entity, profile, &dataset.table);
    dataset.entity = entity.key.to_string();
    dataset.entity_confidence = 1.0;
    dataset.values.clear();
    dataset.defaults.clear();
    sort_by_dependency(&mut list);
    let mut report: Value = serde_json::from_str(&current.report).map_err(internal)?;
    report["simulation"] = Value::Null;
    store_draft(
        pool,
        actor,
        id,
        &current.updated_at,
        &list,
        &options(&current)?,
        &report,
    )
    .await
}

/// Assistance IA demandée pour ce lot. Sans connecteur ou en cas d'échec, l'analyse locale reste.
pub async fn assist(
    pool: &SqlitePool,
    files: &FileStore,
    actor: &Actor,
    id: &str,
) -> Result<Value, MaintError> {
    require(actor)?;
    let current = draft(&mut *pool.acquire().await?, actor, id).await?;
    let client = llm::active(pool, files)
        .await?
        .ok_or_else(|| MaintError::Conflict("Aucun connecteur IA actif".into()))?;
    let mut list = datasets(&current)?;
    let outcome = ai::enrich(&client, &mut list).await;
    sort_by_dependency(&mut list);
    let mut report: Value = serde_json::from_str(&current.report).map_err(internal)?;
    report["ai"] = outcome.clone();
    report["simulation"] = Value::Null;
    let result = store_draft(
        pool,
        actor,
        id,
        &current.updated_at,
        &list,
        &options(&current)?,
        &report,
    )
    .await?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    store::audit(
        &mut tx,
        actor,
        Audit {
            action: "import_ai",
            entity: "import_job",
            entity_id: Some(id),
            site_id: Some(&current.site_id),
            before: None,
            after: Some(json!({"model": client.label(), "used": outcome["used"], "sample_rows": client.sample_rows, "anonymized": client.anonymize})),
            ip: None,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(result)
}

// ============================================================================
// SIMULATION ET EXÉCUTION
// ============================================================================

struct Work {
    dataset: usize,
    row: usize,
}

struct Rejected {
    dataset: String,
    line: usize,
    reason: String,
    raw: Value,
}

struct Plan {
    list: Vec<Dataset>,
    entities: Vec<&'static str>,
    orders: Vec<HashMap<String, DateOrder>>,
    decimals: Vec<HashMap<String, Decimals>>,
    /// Interprétations de formats à signaler à l'utilisateur.
    notes: Vec<String>,
    work: Vec<Work>,
    strategy: Strategy,
}

/// Ordre jour/mois d'une colonne entière : une composante supérieure à 12 tranche ; des
/// indices contradictoires interdisent de deviner. La note explique le choix fait.
fn date_order(option: &str, values: &[String]) -> (DateOrder, Option<&'static str>) {
    match option {
        "dmy" => return (DateOrder::DayFirst, None),
        "mdy" => return (DateOrder::MonthFirst, None),
        _ => {}
    }
    let parts: Vec<(u32, u32)> = values
        .iter()
        .filter_map(|v| fields::leading_parts(v))
        .collect();
    let day_first = parts.iter().any(|(a, b)| *a > 12 && *b <= 12);
    let month_first = parts.iter().any(|(a, b)| *b > 12 && *a <= 12);
    let undecided = parts.iter().any(|(a, b)| *a <= 12 && *b <= 12 && a != b);
    match (day_first, month_first) {
        (true, true) => (
            DateOrder::Ambiguous,
            Some("formats de date contradictoires, les dates ambiguës sont rejetées"),
        ),
        (false, true) => (
            DateOrder::MonthFirst,
            Some("dates lues en mois/jour/année d'après l'ensemble de la colonne"),
        ),
        (true, false) => (DateOrder::DayFirst, None),
        (false, false) => (
            DateOrder::DayFirst,
            undecided.then_some(
                "aucun jour supérieur à 12, dates lues en jour/mois/année : vérifiez le format",
            ),
        ),
    }
}

/// Convention décimale d'une colonne et avertissement éventuel.
fn decimals(kind: Kind, values: &[String]) -> (Decimals, Option<&'static str>) {
    let convention = fields::decimal_convention(values.iter().map(String::as_str));
    let ambiguous = matches!(kind, Kind::Int | Kind::Decimal)
        && values.iter().any(|v| fields::is_ambiguous_number(v));
    let note = match convention {
        Decimals::Unknown if ambiguous => Some(
            "séparateur suivi de trois chiffres lu comme virgule décimale (« 1,250 » vaut 1,25) : vérifiez",
        ),
        Decimals::Mixed if ambiguous => {
            Some("écritures décimales contradictoires, les montants ambigus sont rejetés")
        }
        _ => None,
    };
    (convention, note)
}

/// Les parents passent avant leurs enfants, quel que soit l'ordre du fichier.
fn parents_first(dataset: &Dataset) -> Vec<usize> {
    let column = |field: &str| {
        dataset
            .mapping
            .iter()
            .position(|m| m.as_ref().is_some_and(|m| m.field == field))
    };
    let all: Vec<usize> = (0..dataset.table.rows.len()).collect();
    let (Some(code), Some(parent)) = (column("code"), column("parent")) else {
        return all;
    };
    let site = column("site");
    let key = |row: usize, col: usize| {
        let scope = site.map(|s| parse::clean(&dataset.table.rows[row][s]).to_lowercase());
        (
            scope.unwrap_or_default(),
            parse::clean(&dataset.table.rows[row][col]).to_lowercase(),
        )
    };
    let index: HashMap<(String, String), usize> = all.iter().map(|&r| (key(r, code), r)).collect();
    let mut depth: Vec<usize> = vec![0; all.len()];
    for &row in &all {
        let (mut current, mut steps) = (row, 0);
        while steps < 64 {
            let above = key(current, parent);
            match index.get(&above) {
                Some(&next) if !above.1.is_empty() && next != current => current = next,
                _ => break,
            }
            steps += 1;
        }
        depth[row] = steps;
    }
    let mut sorted = all;
    sorted.sort_by_key(|&r| depth[r]);
    sorted
}

fn plan_of(actor: &Actor, job: &Job) -> Result<Plan, MaintError> {
    let options = options(job)?;
    let strategy = Strategy::parse(&options.strategy)?;
    let list: Vec<Dataset> = datasets(job)?.into_iter().filter(|d| d.enabled).collect();
    if list.is_empty() {
        return Err(MaintError::BadRequest("Aucun jeu de données activé".into()));
    }
    let mut entities = Vec::new();
    let mut orders = Vec::new();
    let mut conventions = Vec::new();
    let mut notes = Vec::new();
    let mut work = Vec::new();
    for (index, dataset) in list.iter().enumerate() {
        let entity = fields::entity(&dataset.entity)
            .ok_or_else(|| MaintError::BadRequest("Entité inconnue".into()))?;
        let missing = describe(dataset)["missing_required"].clone();
        if missing.as_array().is_some_and(|m| !m.is_empty()) {
            return Err(MaintError::BadRequest(format!(
                "« {} » : champs requis sans colonne ni valeur par défaut : {}",
                dataset.table.name,
                missing
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        let with_stock = dataset
            .mapping
            .iter()
            .flatten()
            .any(|m| m.field == "quantity");
        exec::check_permission(actor, entity.key, strategy, with_stock)?;
        let mut order = HashMap::new();
        let mut convention = HashMap::new();
        for (c, map) in dataset.mapping.iter().enumerate() {
            let Some(map) = map else { continue };
            let Some(kind) = entity
                .fields
                .iter()
                .find(|f| f.key == map.field)
                .map(|f| f.kind)
            else {
                continue;
            };
            let values: Vec<String> = dataset
                .table
                .rows
                .iter()
                .map(|r| parse::clean(&r[c]))
                .collect();
            let note = match kind {
                Kind::Date | Kind::DateTime => {
                    let (found, note) = date_order(&options.date_order, &values);
                    order.insert(map.field.clone(), found);
                    note
                }
                Kind::Int | Kind::Decimal => {
                    let (found, note) = decimals(kind, &values);
                    convention.insert(map.field.clone(), found);
                    note
                }
                _ => None,
            };
            if let Some(note) = note {
                notes.push(format!(
                    "« {} », colonne « {} » : {note}",
                    dataset.table.name, dataset.table.headers[c]
                ));
            }
        }
        entities.push(entity.key);
        orders.push(order);
        conventions.push(convention);
        work.extend(parents_first(dataset).into_iter().map(|row| Work {
            dataset: index,
            row,
        }));
    }
    Ok(Plan {
        list,
        entities,
        orders,
        decimals: conventions,
        notes,
        work,
        strategy,
    })
}

async fn process(
    conn: &mut SqliteConnection,
    run: &mut Run<'_>,
    plan: &Plan,
    batch: &[Work],
    rejected: &mut Vec<Rejected>,
    by_entity: &mut BTreeMap<&'static str, [i64; 4]>,
) {
    for work in batch {
        let dataset = &plan.list[work.dataset];
        let entity = plan.entities[work.dataset];
        let cells = &dataset.table.rows[work.row];
        let mut values: HashMap<&str, String> = dataset
            .defaults
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect();
        for (c, map) in dataset.mapping.iter().enumerate() {
            let Some(map) = map else { continue };
            let raw = parse::clean(&cells[c]);
            if raw.is_empty() {
                continue;
            }
            let value = dataset
                .values
                .get(&map.field)
                .and_then(|m| m.get(&raw))
                .cloned()
                .unwrap_or(raw);
            values.insert(map.field.as_str(), value);
        }
        let order = plan.orders[work.dataset]
            .iter()
            .map(|(k, v)| (k.as_str(), *v))
            .collect();
        let decimals = plan.decimals[work.dataset]
            .iter()
            .map(|(k, v)| (k.as_str(), *v))
            .collect();
        let row = exec::Row {
            values,
            order,
            decimals,
        };
        let counts = by_entity.entry(entity).or_default();
        match exec::apply(conn, run, entity, &row).await {
            Ok(exec::Outcome::Created) => counts[0] += 1,
            Ok(exec::Outcome::Updated) => counts[1] += 1,
            Ok(exec::Outcome::Skipped) => counts[2] += 1,
            Err(reason) => {
                counts[3] += 1;
                if rejected.len() < MAX_STORED_ERRORS {
                    let raw: serde_json::Map<String, Value> = dataset
                        .table
                        .headers
                        .iter()
                        .zip(cells)
                        .map(|(h, v)| (h.clone(), json!(v)))
                        .collect();
                    rejected.push(Rejected {
                        dataset: dataset.table.name.clone(),
                        line: dataset.table.line_of(work.row),
                        reason,
                        raw: Value::Object(raw),
                    });
                }
            }
        }
    }
}

fn summary(run: &Run<'_>, by_entity: &BTreeMap<&str, [i64; 4]>, rejected: &[Rejected]) -> Value {
    json!({
        "created": run.counts.created,
        "updated": run.counts.updated,
        "skipped": run.counts.skipped,
        "errors": run.counts.errors,
        "by_entity": by_entity.iter().map(|(entity, c)| json!({
            "entity": entity, "created": c[0], "updated": c[1], "skipped": c[2], "errors": c[3],
        })).collect::<Vec<_>>(),
        "warnings": run.warnings,
        "rejected_sample": rejected.iter().take(50).map(|r| json!({
            "dataset": r.dataset, "line": r.line, "reason": r.reason,
        })).collect::<Vec<_>>(),
    })
}

async fn save_errors(
    conn: &mut SqliteConnection,
    id: &str,
    start: usize,
    rejected: &[Rejected],
) -> Result<(), MaintError> {
    for (offset, item) in rejected.iter().enumerate() {
        sqlx::query(
            "INSERT INTO import_job_errors(job_id,seq,dataset,line,reason,raw) VALUES(?,?,?,?,?,?)",
        )
        .bind(id)
        .bind((start + offset) as i64)
        .bind(&item.dataset)
        .bind(item.line as i64)
        .bind(&item.reason)
        .bind(item.raw.to_string())
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

async fn unusable_password() -> Result<String, MaintError> {
    password::hash(password::generate_token()).await
}

/// Simulation complète dans une transaction annulée : mêmes contrôles que l'exécution.
pub async fn simulate(pool: &SqlitePool, actor: &Actor, id: &str) -> Result<Value, MaintError> {
    require(actor)?;
    let current = draft(&mut *pool.acquire().await?, actor, id).await?;
    let plan = plan_of(actor, &current)?;
    let hash = unusable_password().await?;
    let mut run = Run::new(actor, &current.site_id, plan.strategy, hash);
    run.warnings.clone_from(&plan.notes);
    let mut rejected = Vec::new();
    let mut by_entity = BTreeMap::new();
    {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        process(
            &mut tx,
            &mut run,
            &plan,
            &plan.work,
            &mut rejected,
            &mut by_entity,
        )
        .await;
        tx.rollback().await?;
    }
    let mut report: Value = serde_json::from_str(&current.report).map_err(internal)?;
    report["simulation"] = summary(&run, &by_entity, &rejected);
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let changed = sqlx::query("UPDATE import_jobs SET report=?,simulated=1,error_count=?,updated_at=? WHERE id=? AND status='analyzed' AND updated_at=?")
        .bind(report.to_string())
        .bind(run.counts.errors)
        .bind(store::now())
        .bind(id)
        .bind(&current.updated_at)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if changed == 0 {
        return Err(MaintError::Conflict(
            "Le lot a changé pendant la simulation : relancez-la".into(),
        ));
    }
    sqlx::query("DELETE FROM import_job_errors WHERE job_id=?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    save_errors(&mut tx, id, 0, &rejected).await?;
    let updated = job(&mut tx, actor, id).await?;
    tx.commit().await?;
    view(&updated, true)
}

/// Lot réservé pour l'exécution, à confier à [`execute`].
pub struct Prepared {
    id: String,
    site: String,
    report: Value,
    plan: Plan,
    actor: Actor,
}

/// Passe le lot à « en cours ». Un seul appel réussit, même en concurrence.
pub async fn prepare(pool: &SqlitePool, actor: &Actor, id: &str) -> Result<Prepared, MaintError> {
    require(actor)?;
    let current = draft(&mut *pool.acquire().await?, actor, id).await?;
    if !current.simulated {
        return Err(MaintError::Conflict("Lancez d'abord la simulation".into()));
    }
    let plan = plan_of(actor, &current)?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let changed = sqlx::query("UPDATE import_jobs SET status='running',total_rows=?,processed_rows=0,updated_at=? WHERE id=? AND status='analyzed' AND updated_at=?")
        .bind(plan.work.len() as i64)
        .bind(store::now())
        .bind(id)
        .bind(&current.updated_at)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if changed == 0 {
        return Err(MaintError::Conflict("Lot déjà lancé".into()));
    }
    sqlx::query("DELETE FROM import_job_errors WHERE job_id=?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    store::audit(
        &mut tx,
        actor,
        Audit {
            action: "import_execute",
            entity: "import_job",
            entity_id: Some(id),
            site_id: Some(&current.site_id),
            before: None,
            after: Some(json!({"filename": current.filename, "rows": plan.work.len()})),
            ip: None,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Prepared {
        id: current.id,
        site: current.site_id,
        report: serde_json::from_str(&current.report).map_err(internal)?,
        plan,
        actor: actor.clone(),
    })
}

async fn run_batches(pool: &SqlitePool, prepared: &mut Prepared) -> Result<(), MaintError> {
    let hash = unusable_password().await?;
    let mut run = Run::new(
        &prepared.actor,
        &prepared.site,
        prepared.plan.strategy,
        hash,
    );
    run.warnings.clone_from(&prepared.plan.notes);
    let mut by_entity = BTreeMap::new();
    let mut sample = Vec::new();
    let (mut processed, mut stored_errors, mut sequence) = (0usize, 0usize, 0i64);
    for batch in prepared.plan.work.chunks(BATCH) {
        let mut rejected = Vec::new();
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        process(
            &mut tx,
            &mut run,
            &prepared.plan,
            batch,
            &mut rejected,
            &mut by_entity,
        )
        .await;
        // La trace d'annulation est validée avec les écritures qu'elle décrit.
        for item in run.items.drain(..) {
            let Item {
                entity,
                id,
                action,
                before,
                stamp,
            } = item;
            sqlx::query("INSERT INTO import_job_items(job_id,seq,entity,entity_id,action,before_json,after_stamp) VALUES(?,?,?,?,?,?,?)")
                .bind(&prepared.id).bind(sequence).bind(entity).bind(id).bind(action)
                .bind(before.map(|v| v.to_string())).bind(stamp)
                .execute(&mut *tx).await?;
            sequence += 1;
        }
        save_errors(&mut tx, &prepared.id, stored_errors, &rejected).await?;
        stored_errors += rejected.len();
        processed += batch.len();
        sqlx::query("UPDATE import_jobs SET processed_rows=?,created_count=?,updated_count=?,skipped_count=?,error_count=?,updated_at=? WHERE id=?")
            .bind(processed as i64).bind(run.counts.created).bind(run.counts.updated)
            .bind(run.counts.skipped).bind(run.counts.errors).bind(store::now()).bind(&prepared.id)
            .execute(&mut *tx).await?;
        tx.commit().await?;
        sample.extend(
            rejected
                .into_iter()
                .take(50usize.saturating_sub(sample.len())),
        );
        // Laisse passer les autres écritures entre deux lots.
        tokio::task::yield_now().await;
    }
    prepared.report["result"] = summary(&run, &by_entity, &sample);
    Ok(())
}

/// Exécute un lot préparé. Un échec garde les lots déjà validés, annulables.
pub async fn execute(pool: &SqlitePool, mut prepared: Prepared) {
    let result = run_batches(pool, &mut prepared).await;
    let status = if result.is_ok() {
        "completed"
    } else {
        "failed"
    };
    if let Err(error) = result {
        tracing::error!("Import {} interrompu : {error}", prepared.id);
    }
    let now = store::now();
    // Le contenu du fichier n'est plus utile : seul le compte rendu est conservé.
    if let Err(error) = sqlx::query("UPDATE import_jobs SET status=?,datasets='[]',report=?,executed_at=?,updated_at=? WHERE id=?")
        .bind(status)
        .bind(prepared.report.to_string())
        .bind(&now)
        .bind(&now)
        .bind(&prepared.id)
        .execute(pool)
        .await
    {
        tracing::error!("Import {} : état final non enregistré ({error})", prepared.id);
    }
}

async fn expire_stale(pool: &SqlitePool) -> Result<(), MaintError> {
    let cutoff = (chrono::Utc::now() - chrono::Duration::minutes(STALE_MINUTES))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let stale: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM import_jobs WHERE status='running' AND updated_at<?)",
    )
    .bind(&cutoff)
    .fetch_one(pool)
    .await?;
    if stale {
        sqlx::query("UPDATE import_jobs SET status='failed',datasets='[]' WHERE status='running' AND updated_at<?")
            .bind(cutoff)
            .execute(pool)
            .await?;
    }
    Ok(())
}

pub async fn get(pool: &SqlitePool, actor: &Actor, id: &str) -> Result<Value, MaintError> {
    require(actor)?;
    expire_stale(pool).await?;
    let found = job(&mut *pool.acquire().await?, actor, id).await?;
    view(&found, found.status == "analyzed")
}

pub async fn list(
    pool: &SqlitePool,
    actor: &Actor,
    site_id: Option<&str>,
) -> Result<Vec<Value>, MaintError> {
    require(actor)?;
    expire_stale(pool).await?;
    let site =
        resolve_site_id_for_query(actor, site_id, SitePolicy::Strict)?.map(|s| s.to_string());
    let jobs: Vec<Job> = sqlx::query_as(
        "SELECT id,site_id,status,filename,format,profile,'[]' AS datasets,options,'{}' AS report,simulated,total_rows,processed_rows,created_count,updated_count,skipped_count,error_count,created_at,updated_at,executed_at,rolled_back_at FROM import_jobs WHERE (?1 IS NULL OR site_id=?1) AND (?2 OR COALESCE(json_extract(import_jobs.report,'$.multi_site'),0)=0) ORDER BY id DESC LIMIT 100",
    )
    .bind(site)
    .bind(actor.is_admin())
    .fetch_all(pool)
    .await?;
    jobs.iter().map(|j| view(j, false)).collect()
}

/// Supprime un brouillon jamais exécuté, avec le contenu du fichier.
pub async fn discard(pool: &SqlitePool, actor: &Actor, id: &str) -> Result<(), MaintError> {
    require(actor)?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    draft(&mut tx, actor, id).await?;
    for sql in [
        "DELETE FROM import_job_errors WHERE job_id=?",
        "DELETE FROM import_jobs WHERE id=?",
    ] {
        sqlx::query(sql).bind(id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Neutralisation des exports, étendue aux formules précédées d'espaces ou de sauts de
/// ligne et aux signes pleine chasse : ces cellules viennent d'un fichier tiers.
fn neutralize(value: &str) -> String {
    let safe = crate::pilotage::exports::neutralize(value);
    let start = value.trim_start_matches(|c: char| {
        c.is_whitespace() || c.is_control() || matches!(c, '\u{200b}' | '\u{feff}')
    });
    if safe == value && start.starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠']) {
        format!("'{value}")
    } else {
        safe
    }
}

/// Lignes rejetées en CSV, cellules neutralisées contre l'injection de formules.
pub async fn rejects(pool: &SqlitePool, actor: &Actor, id: &str) -> Result<Vec<u8>, MaintError> {
    require(actor)?;
    let mut conn = pool.acquire().await?;
    job(&mut conn, actor, id).await?;
    let rows: Vec<(String, i64, String, String)> = sqlx::query_as(
        "SELECT dataset,line,reason,raw FROM import_job_errors WHERE job_id=? ORDER BY seq",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let raws = rows
        .iter()
        .map(|r| serde_json::from_str::<serde_json::Map<String, Value>>(&r.3).map_err(internal))
        .collect::<Result<Vec<_>, _>>()?;
    let mut headers: Vec<&String> = Vec::new();
    let mut seen = HashSet::new();
    for raw in &raws {
        for key in raw.keys() {
            if seen.insert(key) {
                headers.push(key);
            }
        }
    }
    let cell = |value: &str| format!("\"{}\"", neutralize(value).replace('"', "\"\""));
    let mut out = String::from("\u{feff}");
    let mut line: Vec<String> = ["Feuille", "Ligne", "Cause du rejet"].map(cell).to_vec();
    line.extend(headers.iter().map(|h| cell(h)));
    out.push_str(&line.join(";"));
    out.push_str("\r\n");
    for ((dataset, number, reason, _), raw) in rows.iter().zip(&raws) {
        let mut line = vec![cell(dataset), cell(&number.to_string()), cell(reason)];
        line.extend(
            headers
                .iter()
                .map(|h| cell(raw.get(*h).and_then(Value::as_str).unwrap_or_default())),
        );
        out.push_str(&line.join(";"));
        out.push_str("\r\n");
    }
    Ok(out.into_bytes())
}

/// Annule un lot : ce qui a servi ou changé depuis est conservé et signalé.
pub async fn rollback(pool: &SqlitePool, actor: &Actor, id: &str) -> Result<Value, MaintError> {
    require(actor)?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let current = job(&mut tx, actor, id).await?;
    if !["completed", "failed"].contains(&current.status.as_str()) {
        return Err(MaintError::Conflict(
            "Seul un lot exécuté peut être annulé".into(),
        ));
    }
    let items: Vec<exec::Trace> = sqlx::query_as(
        "SELECT entity,entity_id,action,before_json,after_stamp FROM import_job_items WHERE job_id=? ORDER BY seq DESC",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    if items.is_empty() {
        return Err(MaintError::Conflict("Ce lot n'a rien écrit".into()));
    }
    let (mut undone, mut kept) = (0, BTreeMap::<String, i64>::new());
    for trace in &items {
        if exec::undo(&mut tx, actor, trace).await? {
            undone += 1;
        } else {
            *kept.entry(trace.entity.clone()).or_default() += 1;
        }
    }
    let mut report: Value = serde_json::from_str(&current.report).map_err(internal)?;
    report["rollback"] = json!({"undone": undone, "kept": kept});
    let now = store::now();
    sqlx::query("UPDATE import_jobs SET status='rolled_back',report=?,rolled_back_at=?,updated_at=? WHERE id=?")
        .bind(report.to_string())
        .bind(&now)
        .bind(&now)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    store::audit(
        &mut tx,
        actor,
        Audit {
            action: "import_rollback",
            entity: "import_job",
            entity_id: Some(id),
            site_id: Some(&current.site_id),
            before: None,
            after: Some(report["rollback"].clone()),
            ip: None,
        },
    )
    .await?;
    let updated = job(&mut tx, actor, id).await?;
    tx.commit().await?;
    view(&updated, false)
}

// ============================================================================
// PROFILS DE CORRESPONDANCE ENREGISTRÉS
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveProfile {
    pub name: String,
    /// Jeu de données du lot dont on mémorise la correspondance.
    pub dataset: String,
}

#[derive(FromRow, Serialize)]
struct SavedProfile {
    id: String,
    name: String,
    entity: String,
}

pub async fn profiles(pool: &SqlitePool, actor: &Actor) -> Result<Value, MaintError> {
    require(actor)?;
    let list: Vec<SavedProfile> = sqlx::query_as(
        "SELECT id,name,entity FROM import_profiles WHERE deleted_at IS NULL AND (? OR site_id=?) ORDER BY name COLLATE NOCASE",
    )
    .bind(actor.is_admin())
    .bind(&actor.site_id)
    .fetch_all(pool)
    .await?;
    Ok(json!(list))
}

pub async fn save_profile(
    pool: &SqlitePool,
    actor: &Actor,
    id: &str,
    input: SaveProfile,
) -> Result<Value, MaintError> {
    require(actor)?;
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(MaintError::BadRequest("Nom : de 1 à 80 caractères".into()));
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let current = draft(&mut tx, actor, id).await?;
    let list = datasets(&current)?;
    let dataset = list
        .iter()
        .find(|d| d.table.name == input.dataset)
        .ok_or_else(|| MaintError::BadRequest("Jeu de données inconnu".into()))?;
    // Par nom d'en-tête : le profil s'applique à un export dont les colonnes ont bougé.
    let mapping: BTreeMap<String, String> = dataset
        .table
        .headers
        .iter()
        .zip(&dataset.mapping)
        .filter_map(|(h, m)| m.as_ref().map(|m| (fields::normalize(h), m.field.clone())))
        .collect();
    let now = store::now();
    let profile_id = store::id();
    sqlx::query("UPDATE import_profiles SET deleted_at=?,updated_at=? WHERE site_id=? AND name=? COLLATE NOCASE AND deleted_at IS NULL")
        .bind(&now).bind(&now).bind(&current.site_id).bind(name)
        .execute(&mut *tx).await?;
    sqlx::query("INSERT INTO import_profiles(id,site_id,name,entity,mapping,options,created_by_id,created_at,updated_at) VALUES(?,?,?,?,?,?,?,?,?)")
        .bind(&profile_id).bind(&current.site_id).bind(name).bind(&dataset.entity)
        .bind(serde_json::to_string(&mapping).map_err(internal)?)
        .bind(serde_json::to_string(&json!({"values": dataset.values, "defaults": dataset.defaults})).map_err(internal)?)
        .bind(&actor.user_id).bind(&now).bind(&now)
        .execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(json!({"id": profile_id, "name": name, "entity": dataset.entity}))
}

pub async fn apply_profile(
    pool: &SqlitePool,
    actor: &Actor,
    id: &str,
    profile_id: &str,
    name: &str,
) -> Result<Value, MaintError> {
    require(actor)?;
    let current = draft(&mut *pool.acquire().await?, actor, id).await?;
    let (entity, mapping, rules): (String, String, String) = sqlx::query_as(
        "SELECT entity,mapping,options FROM import_profiles WHERE id=? AND deleted_at IS NULL AND (? OR site_id=?)",
    )
    .bind(profile_id)
    .bind(actor.is_admin())
    .bind(&actor.site_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| MaintError::NotFound("Profil".into()))?;
    let mapping: BTreeMap<String, String> = serde_json::from_str(&mapping).map_err(internal)?;
    let rules: Value = serde_json::from_str(&rules).map_err(internal)?;
    let mut list = datasets(&current)?;
    let dataset = list
        .iter_mut()
        .find(|d| d.table.name == name)
        .ok_or_else(|| MaintError::BadRequest("Jeu de données inconnu".into()))?;
    dataset.entity = entity;
    dataset.entity_confidence = 1.0;
    dataset.mapping = dataset
        .table
        .headers
        .iter()
        .map(|h| {
            mapping.get(&fields::normalize(h)).map(|field| ColumnMap {
                field: field.clone(),
                confidence: 1.0,
                source: "profile".into(),
                reason: None,
            })
        })
        .collect();
    dataset.values = serde_json::from_value(rules["values"].clone()).unwrap_or_default();
    dataset.defaults = serde_json::from_value(rules["defaults"].clone()).unwrap_or_default();
    sort_by_dependency(&mut list);
    let mut report: Value = serde_json::from_str(&current.report).map_err(internal)?;
    report["simulation"] = Value::Null;
    store_draft(
        pool,
        actor,
        id,
        &current.updated_at,
        &list,
        &options(&current)?,
        &report,
    )
    .await
}

pub async fn delete_profile(
    pool: &SqlitePool,
    actor: &Actor,
    profile_id: &str,
) -> Result<(), MaintError> {
    require(actor)?;
    let changed = sqlx::query("UPDATE import_profiles SET deleted_at=?,updated_at=? WHERE id=? AND deleted_at IS NULL AND (? OR site_id=?)")
        .bind(store::now()).bind(store::now()).bind(profile_id).bind(actor.is_admin()).bind(&actor.site_id)
        .execute(pool).await?.rows_affected();
    if changed == 0 {
        return Err(MaintError::NotFound("Profil".into()));
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

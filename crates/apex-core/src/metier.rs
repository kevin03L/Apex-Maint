//! Compléments métier : zones, causes de panne, qualification et réouverture des
//! interventions, gammes d'opérations et planning des techniciens.

use crate::{
    domain::site::{resolve_site_id_for_create, resolve_site_id_for_query, SitePolicy},
    interventions::{self, normalize_date, Intervention},
    store::{self, Audit},
    Actor, MaintError, Permission, Role,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::AssertSqlSafe;
use sqlx::{FromRow, QueryBuilder, Sqlite, SqliteConnection, SqlitePool};

fn text(value: &str, max: usize, label: &str) -> Result<String, MaintError> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(MaintError::BadRequest(format!(
            "{label} : de 1 à {max} caractères"
        )));
    }
    Ok(value.to_string())
}

/// La qualification et la réouverture reviennent à la maintenance.
fn require_supervisor(actor: &Actor) -> Result<(), MaintError> {
    actor.require_permission(Permission::InterventionsEdit)?;
    if matches!(actor.role, Role::Admin | Role::Responsable) {
        Ok(())
    } else {
        Err(MaintError::Forbidden(
            "Réservé aux responsables de maintenance".into(),
        ))
    }
}

// ============================================================================
// RÉFÉRENTIELS : ZONES ET CAUSES DE PANNE
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Referential {
    Zone,
    FailureCause,
}

impl Referential {
    const fn table(self) -> &'static str {
        match self {
            Self::Zone => "zones",
            Self::FailureCause => "failure_causes",
        }
    }
    const fn label_column(self) -> &'static str {
        match self {
            Self::Zone => "name",
            Self::FailureCause => "label",
        }
    }
    const fn entity(self) -> &'static str {
        match self {
            Self::Zone => "zone",
            Self::FailureCause => "failure_cause",
        }
    }
    fn view(self) -> Permission {
        match self {
            Self::Zone => Permission::ProductionLinesView,
            Self::FailureCause => Permission::InterventionsView,
        }
    }
    fn manage(self, delete: bool) -> Permission {
        match (self, delete) {
            (Self::Zone, false) => Permission::ProductionLinesEdit,
            (Self::Zone, true) => Permission::ProductionLinesDelete,
            (Self::FailureCause, _) => Permission::MaintenanceManage,
        }
    }
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct RefItem {
    pub id: String,
    pub site_id: String,
    pub code: String,
    pub name: String,
    /// Lignes rattachées (zone) ou interventions concernées (cause).
    pub usage_count: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefInput {
    pub site_id: Option<String>,
    pub code: String,
    pub name: String,
}

fn ref_select(kind: Referential) -> String {
    let usage = match kind {
        Referential::Zone => {
            "(SELECT count(*) FROM production_lines l WHERE l.zone_id=r.id AND l.deleted_at IS NULL)"
        }
        Referential::FailureCause => {
            "(SELECT count(*) FROM interventions i WHERE i.failure_cause_id=r.id AND i.deleted_at IS NULL)"
        }
    };
    format!(
        "SELECT r.id,r.site_id,r.code,r.{} AS name,{usage} AS usage_count FROM {} r",
        kind.label_column(),
        kind.table()
    )
}

pub async fn list_referential(
    pool: &SqlitePool,
    actor: &Actor,
    kind: Referential,
    site_id: Option<&str>,
) -> Result<Vec<RefItem>, MaintError> {
    actor.require_permission(kind.view())?;
    let site =
        resolve_site_id_for_query(actor, site_id, SitePolicy::Strict)?.map(|s| s.to_string());
    let mut query = QueryBuilder::<Sqlite>::new(ref_select(kind));
    query.push(" WHERE r.deleted_at IS NULL");
    if let Some(site) = site {
        query.push(" AND r.site_id=").push_bind(site);
    }
    query.push(" ORDER BY r.code COLLATE NOCASE LIMIT 2000");
    Ok(query.build_query_as().fetch_all(pool).await?)
}

async fn scoped_ref(
    conn: &mut SqliteConnection,
    actor: &Actor,
    kind: Referential,
    id: &str,
) -> Result<RefItem, MaintError> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{} WHERE r.id=? AND r.deleted_at IS NULL AND (? OR r.site_id=?)",
        ref_select(kind)
    )))
    .bind(id)
    .bind(actor.is_admin())
    .bind(&actor.site_id)
    .fetch_optional(conn)
    .await?
    .ok_or_else(|| MaintError::NotFound("Référentiel".into()))
}

/// Crée (`id` absent) ou modifie un élément de référentiel.
pub async fn save_referential(
    pool: &SqlitePool,
    actor: &Actor,
    kind: Referential,
    id: Option<&str>,
    input: RefInput,
    ip: Option<&str>,
) -> Result<RefItem, MaintError> {
    actor.require_permission(kind.manage(false))?;
    let code = text(&input.code, 64, "Code")?;
    let name = text(&input.name, 128, "Libellé")?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let before = match id {
        Some(id) => Some(scoped_ref(&mut tx, actor, kind, id).await?),
        None => None,
    };
    let site = match &before {
        Some(item) => item.site_id.clone(),
        None => resolve_site_id_for_create(actor, input.site_id.as_deref(), SitePolicy::Strict)?,
    };
    crate::domain::sql::ensure_site_exists(&mut tx, &site).await?;
    let duplicate: bool = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT EXISTS(SELECT 1 FROM {} WHERE site_id=? AND code=? COLLATE NOCASE AND id<>? AND deleted_at IS NULL)",
        kind.table()
    )))
    .bind(&site)
    .bind(&code)
    .bind(id.unwrap_or_default())
    .fetch_one(&mut *tx)
    .await?;
    if duplicate {
        return Err(MaintError::Conflict(
            "Ce code existe déjà sur ce site".into(),
        ));
    }
    let now = store::now();
    let item_id = match id {
        Some(id) => {
            sqlx::query(AssertSqlSafe(format!(
                "UPDATE {} SET code=?,{}=?,updated_at=? WHERE id=?",
                kind.table(),
                kind.label_column()
            )))
            .bind(&code)
            .bind(&name)
            .bind(&now)
            .bind(id)
            .execute(&mut *tx)
            .await?;
            id.to_string()
        }
        None => {
            let new_id = store::id();
            sqlx::query(AssertSqlSafe(format!(
                "INSERT INTO {}(id,site_id,code,{},created_at,updated_at) VALUES(?,?,?,?,?,?)",
                kind.table(),
                kind.label_column()
            )))
            .bind(&new_id)
            .bind(&site)
            .bind(&code)
            .bind(&name)
            .bind(&now)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
            new_id
        }
    };
    let after = scoped_ref(&mut tx, actor, kind, &item_id).await?;
    store::audit(
        &mut tx,
        actor,
        Audit {
            action: if id.is_some() { "update" } else { "create" },
            entity: kind.entity(),
            entity_id: Some(&item_id),
            site_id: Some(&site),
            before: before.map(|v| json!(v)),
            after: Some(json!(after)),
            ip,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(after)
}

pub async fn delete_referential(
    pool: &SqlitePool,
    actor: &Actor,
    kind: Referential,
    id: &str,
    ip: Option<&str>,
) -> Result<(), MaintError> {
    actor.require_permission(kind.manage(true))?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let before = scoped_ref(&mut tx, actor, kind, id).await?;
    if before.usage_count > 0 {
        return Err(MaintError::Conflict(
            "Élément utilisé : détachez-le avant de le supprimer".into(),
        ));
    }
    sqlx::query(AssertSqlSafe(format!(
        "UPDATE {} SET deleted_at=?,updated_at=? WHERE id=?",
        kind.table()
    )))
    .bind(store::now())
    .bind(store::now())
    .bind(id)
    .execute(&mut *tx)
    .await?;
    store::audit(
        &mut tx,
        actor,
        Audit {
            action: "delete",
            entity: kind.entity(),
            entity_id: Some(id),
            site_id: Some(&before.site_id),
            before: Some(json!(before)),
            after: None,
            ip,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

// ============================================================================
// QUALIFICATION ET RÉOUVERTURE
// ============================================================================

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Approve {
    pub priority: Option<String>,
    pub planned_start: Option<String>,
    pub planned_minutes: Option<i64>,
    #[serde(default)]
    pub technician_ids: Vec<String>,
}

/// Valide une demande d'intervention : priorité, planification et affectation.
pub async fn approve(
    pool: &SqlitePool,
    actor: &Actor,
    id: &str,
    input: Approve,
    ip: Option<&str>,
) -> Result<Intervention, MaintError> {
    require_supervisor(actor)?;
    let priority = input
        .priority
        .as_deref()
        .map(interventions::InterventionPriority::parse)
        .transpose()?;
    let planned_start = normalize_date(input.planned_start, "planned_start")?;
    if input
        .planned_minutes
        .is_some_and(|v| !(0..=525_600).contains(&v))
    {
        return Err(MaintError::BadRequest("Durée prévue invalide".into()));
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let current = interventions::scoped_intervention_raw(&mut tx, actor, id).await?;
    if current.approval != "pending" || current.status != "open" {
        return Err(MaintError::Conflict(
            "Cette demande n'est plus en attente de validation".into(),
        ));
    }
    let now = store::now();
    sqlx::query(
        "UPDATE interventions SET approval='approved', priority=COALESCE(?,priority), planned_start=?, planned_minutes=?, updated_at=? WHERE id=?",
    )
    .bind(priority.map(|p| p.as_str()))
    .bind(planned_start)
    .bind(input.planned_minutes)
    .bind(&now)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    for (index, user_id) in input.technician_ids.iter().take(20).enumerate() {
        interventions::validate_user_for_assignment(&mut tx, actor, &current.site_id, user_id)
            .await?;
        sqlx::query(
            "INSERT OR IGNORE INTO intervention_technicians(intervention_id,user_id,is_lead,assigned_at) VALUES(?,?,?,?)",
        )
        .bind(id)
        .bind(user_id)
        .bind(i64::from(index == 0))
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    }
    if !input.technician_ids.is_empty() {
        crate::pilotage::notifications::intervention(&mut tx, actor, id, false).await?;
    }
    let updated = interventions::fetch_single_intervention_with_conn(&mut tx, id).await?;
    store::audit(
        &mut tx,
        actor,
        Audit {
            action: "approve",
            entity: "intervention",
            entity_id: Some(id),
            site_id: Some(&current.site_id),
            before: None,
            after: Some(json!(updated)),
            ip,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(updated)
}

/// Réouverture contrôlée : motif obligatoire, journalisé. Une intervention issue d'un planning
/// préventif reste close, car son échéance a déjà fait avancer le calendrier.
pub async fn reopen(
    pool: &SqlitePool,
    actor: &Actor,
    id: &str,
    reason: &str,
    ip: Option<&str>,
) -> Result<Intervention, MaintError> {
    require_supervisor(actor)?;
    let reason = text(reason, 1024, "Motif de réouverture")?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let current = interventions::scoped_intervention_raw(&mut tx, actor, id).await?;
    if !["completed", "cancelled"].contains(&current.status.as_str()) {
        return Err(MaintError::Conflict(
            "Seule une intervention clôturée ou annulée peut être rouverte".into(),
        ));
    }
    let preventive: bool = sqlx::query_scalar(
        "SELECT maintenance_occurrence_id IS NOT NULL FROM interventions WHERE id=?",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if preventive {
        return Err(MaintError::Conflict(
            "Une intervention préventive ne se rouvre pas : créez une intervention corrective"
                .into(),
        ));
    }
    let parent_closed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM interventions p JOIN interventions c ON c.parent_id=p.id WHERE c.id=? AND p.status IN ('completed','cancelled') AND p.deleted_at IS NULL)",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if parent_closed {
        return Err(MaintError::Conflict(
            "Rouvrez d'abord l'intervention principale".into(),
        ));
    }
    let status = if current.status == "completed" && current.started_at.is_some() {
        "in_progress"
    } else {
        "open"
    };
    sqlx::query(
        "UPDATE interventions SET status=?, completed_at=NULL, cancelled_at=NULL, cancelled_by_id=NULL, cancel_reason=NULL, updated_at=? WHERE id=?",
    )
    .bind(status)
    .bind(store::now())
    .bind(id)
    .execute(&mut *tx)
    .await?;
    if let Some(equipment) = &current.equipment_id {
        interventions::recalculate_equipment_status(&mut tx, equipment, None).await?;
    }
    let updated = interventions::fetch_single_intervention_with_conn(&mut tx, id).await?;
    store::audit(
        &mut tx,
        actor,
        Audit {
            action: "reopen",
            entity: "intervention",
            entity_id: Some(id),
            site_id: Some(&current.site_id),
            before: Some(json!({"status": current.status})),
            after: Some(json!({"status": status, "reason": reason})),
            ip,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(updated)
}

// ============================================================================
// GAMMES ET CHECK-LISTS
// ============================================================================

#[derive(FromRow, Serialize)]
struct ChecklistItem {
    id: String,
    position: i64,
    label: String,
    required: bool,
    done_at: Option<String>,
    done_by_name: Option<String>,
    note: Option<String>,
}

/// Check-list d'une intervention déjà contrôlée par l'appelant.
pub(crate) async fn checklist_json(pool: &SqlitePool, id: &str) -> Result<Value, MaintError> {
    let items: Vec<ChecklistItem> = sqlx::query_as(
        "SELECT c.id,c.position,c.label,c.required,c.done_at,u.display_name AS done_by_name,c.note FROM intervention_checklist c LEFT JOIN users u ON u.id=c.done_by_id WHERE c.intervention_id=? AND c.deleted_at IS NULL ORDER BY c.position,c.id",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    Ok(json!(items))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckItem {
    pub done: bool,
    pub note: Option<String>,
}

/// Opération de gamme cochée en même temps que la clôture.
#[derive(Debug, Clone, Deserialize)]
pub struct CheckEntry {
    pub id: String,
    pub done: bool,
    pub note: Option<String>,
}

/// Écrit l'état d'une opération d'une intervention déjà contrôlée et renvoie la note retenue.
/// La date et l'auteur d'une coche déjà posée sont conservés.
pub(crate) async fn apply_check_item(
    conn: &mut sqlx::SqliteConnection,
    actor: &Actor,
    id: &str,
    entry: &CheckEntry,
) -> Result<Option<String>, MaintError> {
    // Note absente : celle enregistrée est conservée ; chaîne vide : elle est effacée.
    let note = match entry.note.as_deref().map(str::trim) {
        Some(n) if !n.is_empty() => Some(text(n, 500, "Note")?),
        _ => None,
    };
    let now = store::now();
    let done_by = (entry.done && !actor.user_id.is_empty()).then_some(&actor.user_id);
    let changed = sqlx::query(
        "UPDATE intervention_checklist SET done_by_id=CASE WHEN ?1 IS NULL THEN NULL WHEN done_at IS NULL THEN ?2 ELSE done_by_id END, done_at=CASE WHEN ?1 IS NULL THEN NULL ELSE COALESCE(done_at,?1) END, note=CASE WHEN ?7 THEN ?3 ELSE note END, updated_at=?4 WHERE id=?5 AND intervention_id=?6 AND deleted_at IS NULL",
    )
    .bind(entry.done.then(|| now.clone()))
    .bind(done_by)
    .bind(&note)
    .bind(&now)
    .bind(&entry.id)
    .bind(id)
    .bind(entry.note.is_some())
    .execute(conn)
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(MaintError::NotFound("Opération".into()));
    }
    Ok(note)
}

pub async fn set_check_item(
    pool: &SqlitePool,
    actor: &Actor,
    id: &str,
    item_id: &str,
    input: CheckItem,
    ip: Option<&str>,
) -> Result<Value, MaintError> {
    actor.require_permission(Permission::InterventionsEdit)?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let current = interventions::scoped_intervention_raw(&mut tx, actor, id).await?;
    if !["open", "in_progress"].contains(&current.status.as_str()) {
        return Err(MaintError::Conflict("Intervention déjà close".into()));
    }
    // Comme la prise en charge : une demande non qualifiée reste à la maintenance.
    if current.approval == "pending" && !matches!(actor.role, Role::Admin | Role::Responsable) {
        return Err(MaintError::Conflict(
            "Cette demande doit d'abord être validée par un responsable".into(),
        ));
    }
    let entry = CheckEntry {
        id: item_id.to_string(),
        done: input.done,
        note: input.note,
    };
    let note = apply_check_item(&mut tx, actor, id, &entry).await?;
    store::audit(
        &mut tx,
        actor,
        Audit {
            action: "check",
            entity: "intervention",
            entity_id: Some(id),
            site_id: Some(&current.site_id),
            before: None,
            after: Some(json!({"item": item_id, "done": input.done, "note": note})),
            ip,
        },
    )
    .await?;
    tx.commit().await?;
    checklist_json(pool, id).await
}

#[derive(Debug, Clone, Deserialize, Serialize, FromRow)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    pub label: String,
    #[serde(default)]
    pub required: bool,
}

async fn plan_site(
    conn: &mut SqliteConnection,
    actor: &Actor,
    plan_id: &str,
) -> Result<String, MaintError> {
    sqlx::query_scalar(
        "SELECT site_id FROM maintenance_plans WHERE id=? AND deleted_at IS NULL AND (? OR site_id=?)",
    )
    .bind(plan_id)
    .bind(actor.is_admin())
    .bind(&actor.site_id)
    .fetch_optional(conn)
    .await?
    .ok_or_else(|| MaintError::NotFound("Planning".into()))
}

pub async fn plan_operations(
    pool: &SqlitePool,
    actor: &Actor,
    plan_id: &str,
) -> Result<Vec<Operation>, MaintError> {
    actor.require_permission(Permission::MaintenanceView)?;
    let mut conn = pool.acquire().await?;
    plan_site(&mut conn, actor, plan_id).await?;
    Ok(sqlx::query_as(
        "SELECT label,required FROM maintenance_plan_operations WHERE plan_id=? AND deleted_at IS NULL ORDER BY position",
    )
    .bind(plan_id)
    .fetch_all(&mut *conn)
    .await?)
}

/// Remplace la gamme d'un planning. Les interventions déjà générées gardent leur check-list.
pub async fn set_plan_operations(
    pool: &SqlitePool,
    actor: &Actor,
    plan_id: &str,
    operations: Vec<Operation>,
    ip: Option<&str>,
) -> Result<Vec<Operation>, MaintError> {
    actor.require_permission(Permission::MaintenanceManage)?;
    if operations.len() > 100 {
        return Err(MaintError::BadRequest("100 opérations au maximum".into()));
    }
    let operations = operations
        .into_iter()
        .map(|op| {
            Ok(Operation {
                label: text(&op.label, 300, "Opération")?,
                required: op.required,
            })
        })
        .collect::<Result<Vec<_>, MaintError>>()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let site = plan_site(&mut tx, actor, plan_id).await?;
    let now = store::now();
    sqlx::query(
        "UPDATE maintenance_plan_operations SET deleted_at=?, updated_at=? WHERE plan_id=? AND deleted_at IS NULL",
    )
    .bind(&now)
    .bind(&now)
    .bind(plan_id)
    .execute(&mut *tx)
    .await?;
    for (position, op) in operations.iter().enumerate() {
        sqlx::query(
            "INSERT INTO maintenance_plan_operations(id,site_id,plan_id,position,label,required,created_at,updated_at) VALUES(?,?,?,?,?,?,?,?)",
        )
        .bind(store::id())
        .bind(&site)
        .bind(plan_id)
        .bind(position as i64)
        .bind(&op.label)
        .bind(op.required)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    }
    store::audit(
        &mut tx,
        actor,
        Audit {
            action: "update_operations",
            entity: "maintenance_plan",
            entity_id: Some(plan_id),
            site_id: Some(&site),
            before: None,
            after: Some(json!(operations)),
            ip,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(operations)
}

// ============================================================================
// PLANNING DES TECHNICIENS
// ============================================================================

#[derive(FromRow, Serialize)]
struct PlanningRow {
    id: String,
    site_id: String,
    code: String,
    title: String,
    r#type: String,
    status: String,
    priority: String,
    approval: String,
    planned_start: Option<String>,
    planned_minutes: Option<i64>,
    equipment_code: Option<String>,
    technician_ids: Option<String>,
    technician_names: Option<String>,
    #[serde(skip)]
    technician_load: Option<String>,
}

const PLANNING_SELECT: &str = "SELECT i.id,i.site_id,i.code,i.title,i.type,i.status,i.priority,i.approval,i.planned_start,i.planned_minutes,e.code AS equipment_code,\
    (SELECT group_concat(t.user_id,',') FROM intervention_technicians t WHERE t.intervention_id=i.id) AS technician_ids,\
    (SELECT group_concat(u.display_name,', ') FROM intervention_technicians t JOIN users u ON u.id=t.user_id WHERE t.intervention_id=i.id) AS technician_names,\
    (SELECT group_concat(t.user_id||char(31)||u.display_name,char(30)) FROM intervention_technicians t JOIN users u ON u.id=t.user_id WHERE t.intervention_id=i.id) AS technician_load \
    FROM interventions i LEFT JOIN equipments e ON e.id=i.equipment_id WHERE i.deleted_at IS NULL";

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PlanningFilter {
    pub site_id: Option<String>,
    pub from: String,
    pub to: String,
    pub technician_id: Option<String>,
    pub status: Option<String>,
    pub priority: Option<String>,
}

/// Interventions planifiées sur l'intervalle `[from, to[`, travaux à planifier et charge.
pub async fn planning(
    pool: &SqlitePool,
    actor: &Actor,
    filter: PlanningFilter,
) -> Result<Value, MaintError> {
    actor.require_permission(Permission::InterventionsView)?;
    let site = resolve_site_id_for_query(actor, filter.site_id.as_deref(), SitePolicy::Strict)?
        .map(|s| s.to_string());
    let from = normalize_date(Some(filter.from.clone()), "from")?
        .ok_or_else(|| MaintError::BadRequest("Date de début requise".into()))?;
    let to = normalize_date(Some(filter.to.clone()), "to")?
        .ok_or_else(|| MaintError::BadRequest("Date de fin requise".into()))?;
    if from >= to {
        return Err(MaintError::BadRequest("Intervalle invalide".into()));
    }
    let technician = filter.technician_id.filter(|s| !s.is_empty());
    let status = filter.status.filter(|s| !s.is_empty());
    let priority = filter.priority.filter(|s| !s.is_empty());
    let common = |query: &mut QueryBuilder<Sqlite>| {
        if let Some(site) = &site {
            query.push(" AND i.site_id=").push_bind(site.clone());
        }
        if let Some(status) = &status {
            query.push(" AND i.status=").push_bind(status.clone());
        }
        if let Some(priority) = &priority {
            query.push(" AND i.priority=").push_bind(priority.clone());
        }
        if let Some(technician) = &technician {
            query
                .push(" AND EXISTS(SELECT 1 FROM intervention_technicians t WHERE t.intervention_id=i.id AND t.user_id=")
                .push_bind(technician.clone())
                .push(")");
        }
    };
    let mut query = QueryBuilder::<Sqlite>::new(PLANNING_SELECT);
    query
        .push(" AND i.status<>'cancelled' AND i.planned_start>=")
        .push_bind(from.clone())
        .push(" AND i.planned_start<")
        .push_bind(to.clone());
    common(&mut query);
    query.push(" ORDER BY i.planned_start,i.code LIMIT 2000");
    let planned: Vec<PlanningRow> = query.build_query_as().fetch_all(pool).await?;

    let mut query = QueryBuilder::<Sqlite>::new(PLANNING_SELECT);
    query.push(" AND i.status IN ('open','in_progress') AND i.planned_start IS NULL");
    common(&mut query);
    query.push(" ORDER BY CASE i.priority WHEN 'critical' THEN 0 WHEN 'high' THEN 1 WHEN 'medium' THEN 2 ELSE 3 END, i.reported_at LIMIT 200");
    let unplanned: Vec<PlanningRow> = query.build_query_as().fetch_all(pool).await?;

    let mut load: std::collections::BTreeMap<String, (String, i64, i64)> = Default::default();
    for row in &planned {
        let Some(technicians) = &row.technician_load else {
            continue;
        };
        // Séparateurs de contrôle : un nom peut contenir une virgule.
        for (id, name) in technicians
            .split('\u{1e}')
            .filter_map(|t| t.split_once('\u{1f}'))
        {
            let entry = load
                .entry(id.to_string())
                .or_insert_with(|| (name.to_string(), 0, 0));
            entry.1 += 1;
            entry.2 += row.planned_minutes.unwrap_or(0);
        }
    }
    let load: Vec<Value> = load
        .into_iter()
        .map(|(id, (name, count, minutes))| {
            json!({"user_id": id, "display_name": name, "count": count, "planned_minutes": minutes})
        })
        .collect();
    Ok(json!({"from": from, "to": to, "planned": planned, "unplanned": unplanned, "load": load}))
}

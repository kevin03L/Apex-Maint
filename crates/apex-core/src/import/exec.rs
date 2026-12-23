//! Validation et écriture ligne par ligne, utilisées à l'identique par la simulation (annulée
//! en fin de course) et par l'exécution réelle ; annulation d'un lot.

use super::fields::{self, DateOrder, Decimals, Kind};
use crate::{store, Actor, MaintError, Permission, Role};
use serde_json::{json, Value};
use sqlx::AssertSqlSafe;
use sqlx::{Connection, QueryBuilder, Sqlite, SqliteConnection};
use std::collections::{HashMap, HashSet};

const MAX_WARNINGS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strategy {
    Skip,
    Update,
    Create,
}

impl Strategy {
    pub fn parse(value: &str) -> Result<Self, MaintError> {
        match value {
            "skip" => Ok(Self::Skip),
            "update" => Ok(Self::Update),
            "create" => Ok(Self::Create),
            _ => Err(MaintError::BadRequest(
                "Stratégie de doublon inconnue".into(),
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Created,
    Updated,
    Skipped,
}

/// Trace d'une écriture, pour l'annulation du lot.
pub struct Item {
    pub entity: &'static str,
    pub id: String,
    pub action: &'static str,
    pub before: Option<Value>,
    pub stamp: Option<String>,
}

#[derive(Default, Clone, Copy)]
pub struct Counts {
    pub created: i64,
    pub updated: i64,
    pub skipped: i64,
    pub errors: i64,
}

pub struct Run<'a> {
    pub actor: &'a Actor,
    /// Site de la ligne en cours ; entre deux lignes, le site de rattachement du lot.
    pub site: String,
    /// Codes (en minuscules) des sites décrits par le fichier, valables pour ce seul lot.
    pub site_codes: HashMap<String, String>,
    pub strategy: Strategy,
    /// Mot de passe inutilisable : un administrateur le réinitialise avant la première connexion.
    pub password_hash: String,
    pub counts: Counts,
    pub warnings: Vec<String>,
    pub items: Vec<Item>,
    pub seen: HashSet<(&'static str, String)>,
}

impl<'a> Run<'a> {
    pub fn new(actor: &'a Actor, site: &'a str, strategy: Strategy, password_hash: String) -> Self {
        Self {
            actor,
            site: site.to_string(),
            site_codes: HashMap::new(),
            strategy,
            password_hash,
            counts: Counts::default(),
            warnings: Vec::new(),
            items: Vec::new(),
            seen: HashSet::new(),
        }
    }
    fn warn(&mut self, message: String) {
        if self.warnings.len() < MAX_WARNINGS && !self.warnings.contains(&message) {
            self.warnings.push(message);
        }
    }
}

/// Droits nécessaires pour écrire une entité, en plus du droit d'importer.
pub fn check_permission(
    actor: &Actor,
    entity: &str,
    strategy: Strategy,
    with_stock: bool,
) -> Result<(), MaintError> {
    use Permission as P;
    // Même règle que la création d'un site par l'API : administrateur uniquement.
    if entity == "site" && !actor.is_admin() {
        return Err(MaintError::Forbidden(
            "La création de sites est réservée à l'administrateur : désactivez ce jeu de données"
                .into(),
        ));
    }
    let (create, edit) = match entity {
        "site" => return Ok(()),
        "zone" | "production_line" => (P::ProductionLinesCreate, P::ProductionLinesEdit),
        "location" => (P::LocationsManage, P::LocationsManage),
        "supplier" => (P::SuppliersManage, P::SuppliersManage),
        "equipment" => (P::EquipmentsCreate, P::EquipmentsEdit),
        "part" => (P::PartsCreate, P::PartsEdit),
        "user" => (P::UsersManage, P::UsersManage),
        "plan" => (P::MaintenanceManage, P::MaintenanceManage),
        "intervention" => (P::InterventionsCreate, P::InterventionsEdit),
        _ => return Err(MaintError::BadRequest("Entité inconnue".into())),
    };
    actor.require_permission(create)?;
    if strategy == Strategy::Update || entity == "intervention" {
        actor.require_permission(edit)?;
    }
    if with_stock {
        actor.require_permission(P::StockMovements)?;
    }
    Ok(())
}

// ============================================================================
// VALEURS D'UNE LIGNE
// ============================================================================

/// Valeurs d'une ligne par champ cible, après nettoyage, correspondances et valeurs par défaut.
pub struct Row<'a> {
    pub values: HashMap<&'a str, String>,
    pub order: HashMap<&'a str, DateOrder>,
    pub decimals: HashMap<&'a str, Decimals>,
}

type RowResult<T> = Result<T, String>;

fn label(entity: &str, key: &str) -> &'static str {
    fields::entity(entity)
        .and_then(|e| e.fields.iter().find(|f| f.key == key))
        .map(|f| f.label)
        .unwrap_or("champ")
}

impl Row<'_> {
    fn raw(&self, key: &str) -> Option<&str> {
        self.values
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }

    /// Texte sur une ligne, borné.
    fn text(&self, key: &str, max: usize) -> RowResult<Option<String>> {
        let Some(value) = self.raw(key) else {
            return Ok(None);
        };
        let value: String = value
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let value = value.trim().to_string();
        if value.chars().count() > max {
            return Err(format!(
                "« {} » dépasse {max} caractères",
                key.replace('_', " ")
            ));
        }
        Ok(Some(value).filter(|v| !v.is_empty()))
    }

    /// Texte long, sauts de ligne conservés.
    fn long(&self, key: &str, max: usize) -> RowResult<Option<String>> {
        let Some(value) = self.raw(key) else {
            return Ok(None);
        };
        let value: String = value
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .collect();
        if value.chars().count() > max {
            return Err(format!(
                "« {} » dépasse {max} caractères",
                key.replace('_', " ")
            ));
        }
        Ok(Some(value.trim().to_string()).filter(|v| !v.is_empty()))
    }

    fn required(&self, entity: &str, key: &str, max: usize) -> RowResult<String> {
        self.text(key, max)?
            .ok_or_else(|| format!("Champ requis manquant : {}", label(entity, key)))
    }

    fn choice(&self, entity: &str, key: &str) -> RowResult<Option<&'static str>> {
        let Some(value) = self.raw(key) else {
            return Ok(None);
        };
        let table = fields::entity(entity)
            .and_then(|e| e.fields.iter().find(|f| f.key == key))
            .and_then(|f| match f.kind {
                Kind::Enum(table) => Some(table),
                _ => None,
            })
            .ok_or_else(|| "Champ à liste fermée inconnu".to_string())?;
        fields::enum_value(table, value).map(Some).ok_or_else(|| {
            format!(
                "Valeur « {} » hors référentiel pour {}",
                value.chars().take(60).collect::<String>(),
                label(entity, key)
            )
        })
    }

    fn integer(&self, key: &str, min: i64, max: i64) -> RowResult<Option<i64>> {
        let Some(value) = self.raw(key) else {
            return Ok(None);
        };
        fields::parse_int_with(value, self.convention(key))
            .filter(|v| (min..=max).contains(v))
            .map(Some)
            .ok_or_else(|| format!("Nombre entier invalide pour « {} »", key.replace('_', " ")))
    }

    fn convention(&self, key: &str) -> Decimals {
        self.decimals.get(key).copied().unwrap_or_default()
    }

    fn date_time(&self, key: &str) -> RowResult<Option<chrono::NaiveDateTime>> {
        let Some(value) = self.raw(key) else {
            return Ok(None);
        };
        let order = self.order.get(key).copied().unwrap_or(DateOrder::DayFirst);
        fields::parse_date_time(value, order)
            .map(Some)
            .ok_or_else(|| {
                let shown: String = value.chars().take(40).collect();
                if order == DateOrder::Ambiguous
                    && fields::parse_date_time(value, DateOrder::DayFirst).is_some()
                {
                    format!("Date ambiguë : « {shown} » (la colonne mélange jour/mois et mois/jour : choisissez le format des dates)")
                } else {
                    format!("Date incohérente : « {shown} »")
                }
            })
    }

    fn date(&self, key: &str) -> RowResult<Option<String>> {
        Ok(self
            .date_time(key)?
            .map(|d| d.date().format("%Y-%m-%d").to_string()))
    }

    fn utc(&self, key: &str) -> RowResult<Option<String>> {
        match self.date_time(key)? {
            Some(value) => fields::to_utc(value)
                .map(Some)
                .ok_or_else(|| "Heure locale inexistante".to_string()),
            None => Ok(None),
        }
    }

    fn email(&self, key: &str) -> RowResult<Option<String>> {
        let value = self.text(key, 254)?;
        if value.as_deref().is_some_and(|v| !fields::is_email(v)) {
            return Err("Adresse e-mail invalide".into());
        }
        Ok(value)
    }
}

// ============================================================================
// ÉCRITURE GÉNÉRIQUE
// ============================================================================

#[derive(Debug, Clone)]
pub enum Sql {
    Text(String),
    Int(i64),
}

type Columns = Vec<(&'static str, Sql)>;

fn push_text(columns: &mut Columns, name: &'static str, value: Option<String>) {
    if let Some(value) = value {
        columns.push((name, Sql::Text(value)));
    }
}

fn database(error: sqlx::Error) -> String {
    let message = error
        .as_database_error()
        .map(|e| e.message().to_string())
        .unwrap_or_default();
    if message.contains("UNIQUE") {
        "Valeur déjà utilisée par un autre enregistrement".into()
    } else if message.contains("CHECK") || message.contains("FOREIGN KEY") {
        "Données incohérentes, refusées par la base".into()
    } else {
        tracing::warn!("Import : écriture refusée ({error})");
        "Écriture impossible".into()
    }
}

fn domain(error: MaintError) -> String {
    match error {
        MaintError::DatabaseError(detail) => {
            tracing::warn!("Import : {detail}");
            "Écriture impossible".into()
        }
        other => other.to_string(),
    }
}

async fn find(
    conn: &mut SqliteConnection,
    table: &'static str,
    column: &'static str,
    site: &str,
    value: &str,
) -> RowResult<Option<String>> {
    sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT id FROM {table} WHERE site_id=? AND {column}=? COLLATE NOCASE AND deleted_at IS NULL LIMIT 1"
    )))
    .bind(site)
    .bind(value)
    .fetch_optional(conn)
    .await
    .map_err(database)
}

async fn insert(
    conn: &mut SqliteConnection,
    run: &mut Run<'_>,
    entity: &'static str,
    table: &'static str,
    mut columns: Columns,
) -> RowResult<String> {
    let id = store::id();
    let now = store::now();
    columns.push(("id", Sql::Text(id.clone())));
    columns.push(("created_at", Sql::Text(now.clone())));
    columns.push(("updated_at", Sql::Text(now.clone())));
    let mut query = QueryBuilder::<Sqlite>::new(format!("INSERT INTO {table}("));
    let mut names = query.separated(",");
    for (name, _) in &columns {
        names.push(*name);
    }
    query.push(") VALUES(");
    let mut values = query.separated(",");
    for (_, value) in columns.iter().cloned() {
        match value {
            Sql::Text(v) => values.push_bind(v),
            Sql::Int(v) => values.push_bind(v),
        };
    }
    query.push(")");
    query.build().execute(&mut *conn).await.map_err(database)?;
    run.items.push(Item {
        entity,
        id: id.clone(),
        action: "created",
        before: None,
        stamp: Some(now),
    });
    audit(conn, run, "import_create", entity, &id, &columns).await?;
    Ok(id)
}

async fn update(
    conn: &mut SqliteConnection,
    run: &mut Run<'_>,
    entity: &'static str,
    table: &'static str,
    id: &str,
    mut columns: Columns,
) -> RowResult<()> {
    if columns.is_empty() {
        return Ok(());
    }
    let pairs: Vec<String> = columns
        .iter()
        .map(|(name, _)| format!("'{name}',{name}"))
        .collect();
    let before: String = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT json_object({}) FROM {table} WHERE id=?",
        pairs.join(",")
    )))
    .bind(id)
    .fetch_one(&mut *conn)
    .await
    .map_err(database)?;
    let now = store::now();
    columns.push(("updated_at", Sql::Text(now.clone())));
    let mut query = QueryBuilder::<Sqlite>::new(format!("UPDATE {table} SET "));
    let mut sets = query.separated(",");
    for (name, value) in columns.iter().cloned() {
        sets.push(format!("{name}="));
        match value {
            Sql::Text(v) => sets.push_bind_unseparated(v),
            Sql::Int(v) => sets.push_bind_unseparated(v),
        };
    }
    query.push(" WHERE id=").push_bind(id.to_string());
    query.build().execute(&mut *conn).await.map_err(database)?;
    run.items.push(Item {
        entity,
        id: id.to_string(),
        action: "updated",
        before: serde_json::from_str(&before).ok(),
        stamp: Some(now),
    });
    audit(conn, run, "import_update", entity, id, &columns).await
}

async fn audit(
    conn: &mut SqliteConnection,
    run: &Run<'_>,
    action: &str,
    entity: &str,
    id: &str,
    columns: &Columns,
) -> RowResult<()> {
    let after: serde_json::Map<String, Value> = columns
        .iter()
        .filter(|(name, _)| !["password_hash", "created_at", "updated_at"].contains(name))
        .map(|(name, value)| {
            let value = match value {
                Sql::Text(v) => json!(v),
                Sql::Int(v) => json!(v),
            };
            (name.to_string(), value)
        })
        .collect();
    store::audit(
        conn,
        run.actor,
        store::Audit {
            action,
            entity: if entity == "plan" {
                "maintenance_plan"
            } else {
                entity
            },
            entity_id: Some(id),
            site_id: Some(&run.site),
            before: None,
            after: Some(Value::Object(after)),
            ip: None,
        },
    )
    .await
    .map_err(domain)
}

/// Applique la stratégie de doublon : `None` si la ligne doit être créée.
async fn duplicate(
    conn: &mut SqliteConnection,
    run: &mut Run<'_>,
    entity: &'static str,
    table: &'static str,
    existing: Option<String>,
    columns: Columns,
) -> RowResult<Option<Outcome>> {
    let Some(id) = existing else {
        return Ok(None);
    };
    match run.strategy {
        Strategy::Skip => Ok(Some(Outcome::Skipped)),
        Strategy::Update => {
            update(conn, run, entity, table, &id, columns).await?;
            Ok(Some(Outcome::Updated))
        }
        Strategy::Create => Ok(None),
    }
}

/// Code encore libre, pour la stratégie « créer » : « P-01 », « P-01-2 », …
async fn free_code(
    conn: &mut SqliteConnection,
    table: &'static str,
    column: &'static str,
    site: &str,
    code: &str,
) -> RowResult<String> {
    if find(conn, table, column, site, code).await?.is_none() {
        return Ok(code.to_string());
    }
    for n in 2..1000 {
        let candidate = format!("{code}-{n}");
        if find(conn, table, column, site, &candidate).await?.is_none() {
            return Ok(candidate);
        }
    }
    Err("Aucun code libre pour créer un doublon".into())
}

/// Référence vers un autre enregistrement, désigné par son code puis par son nom.
async fn lookup(
    conn: &mut SqliteConnection,
    table: &'static str,
    site: &str,
    value: &str,
    columns: [&'static str; 2],
) -> RowResult<Option<String>> {
    for column in columns {
        if let Some(id) = find(conn, table, column, site, value).await? {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

fn short_code(value: &str) -> String {
    value.chars().take(64).collect()
}

// ============================================================================
// ENTITÉS
// ============================================================================

/// Écrit une ligne dans un point de sauvegarde : un refus n'affecte pas les autres lignes.
pub async fn apply(
    conn: &mut SqliteConnection,
    run: &mut Run<'_>,
    entity: &'static str,
    row: &Row<'_>,
) -> Result<Outcome, String> {
    let items = run.items.len();
    let mut savepoint = conn.begin().await.map_err(database)?;
    let result = write(&mut savepoint, run, entity, row).await;
    match result {
        Ok(outcome) => {
            savepoint.commit().await.map_err(database)?;
            match outcome {
                Outcome::Created => run.counts.created += 1,
                Outcome::Updated => run.counts.updated += 1,
                Outcome::Skipped => run.counts.skipped += 1,
            }
            Ok(outcome)
        }
        Err(reason) => {
            savepoint.rollback().await.map_err(database)?;
            run.items.truncate(items);
            run.counts.errors += 1;
            Err(reason)
        }
    }
}

/// Deux lignes du même fichier ne décrivent pas deux fois le même enregistrement.
/// Les codes sont propres à un site ; les identifiants de connexion sont globaux.
fn unique(run: &mut Run<'_>, entity: &'static str, key: &str) -> RowResult<()> {
    let scope = if entity == "user" || entity == "site" {
        ""
    } else {
        run.site.as_str()
    };
    if run
        .seen
        .insert((entity, format!("{scope}\u{1f}{}", key.to_lowercase())))
    {
        Ok(())
    } else {
        Err(format!(
            "Doublon dans le fichier : « {} » figure déjà plus haut",
            key.chars().take(60).collect::<String>()
        ))
    }
}

async fn write(
    conn: &mut SqliteConnection,
    run: &mut Run<'_>,
    entity: &'static str,
    row: &Row<'_>,
) -> RowResult<Outcome> {
    if entity == "site" {
        return site(conn, run, row).await;
    }
    let target = row_site(conn, run, row).await?;
    let home = std::mem::replace(&mut run.site, target);
    let result = write_in_site(conn, run, entity, row).await;
    run.site = home;
    result
}

/// Sites actifs portant ce nom, à la casse près (accents compris).
async fn sites_named(conn: &mut SqliteConnection, name: &str) -> RowResult<Vec<String>> {
    let sites: Vec<(String, String)> =
        sqlx::query_as("SELECT id,name FROM sites WHERE deleted_at IS NULL")
            .fetch_all(conn)
            .await
            .map_err(database)?;
    let wanted = name.to_lowercase();
    Ok(sites
        .into_iter()
        .filter(|(_, name)| name.trim().to_lowercase() == wanted)
        .map(|(id, _)| id)
        .collect())
}

/// Site désigné par la colonne « site » ; à défaut, celui du lot. Un non-administrateur ne
/// peut désigner que le sien, sans apprendre quels autres sites existent.
async fn row_site(
    conn: &mut SqliteConnection,
    run: &mut Run<'_>,
    row: &Row<'_>,
) -> RowResult<String> {
    let Some(value) = row.text("site", 128)? else {
        return Ok(run.site.clone());
    };
    if !run.actor.is_admin() {
        let own = run.actor.site_id.clone().unwrap_or_default();
        return if sites_named(conn, &value).await?.contains(&own) {
            Ok(own)
        } else {
            Err(format!(
                "Site « {value} » non autorisé : vous ne pouvez importer que sur votre site"
            ))
        };
    }
    if let Some(id) = run.site_codes.get(&value.to_lowercase()) {
        // Le site a pu être créé par une ligne dont la transaction n'a pas abouti.
        let active: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sites WHERE id=? AND deleted_at IS NULL)",
        )
        .bind(id)
        .fetch_one(&mut *conn)
        .await
        .map_err(database)?;
        if active {
            return Ok(id.clone());
        }
    }
    let mut found = sites_named(conn, &value).await?;
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(format!("Référence orpheline : site « {value} »")),
        _ => Err(format!("Plusieurs sites portent le nom « {value} »")),
    }
}

/// Création d'un site : mêmes droit et contrôles que `store::save_site`, dans la transaction
/// du lot (la simulation doit pouvoir l'annuler). Seul le nom est conservé en base.
async fn site(conn: &mut SqliteConnection, run: &mut Run<'_>, row: &Row<'_>) -> RowResult<Outcome> {
    store::require_admin(run.actor).map_err(domain)?;
    let name = row.required("site", "name", 128)?;
    let code = row.text("code", 64)?.map(|c| c.to_lowercase());
    unique(run, "site", &name)?;
    if code
        .as_ref()
        .is_some_and(|c| run.site_codes.contains_key(c))
    {
        return Err("Doublon dans le fichier : ce code de site figure déjà plus haut".into());
    }
    let mut found = sites_named(conn, &name).await?;
    if found.len() > 1 {
        return Err(format!("Plusieurs sites portent le nom « {name} »"));
    }
    let (id, outcome) = match found.pop() {
        Some(id) => match run.strategy {
            Strategy::Skip => (id, Outcome::Skipped),
            Strategy::Update => {
                let home = std::mem::replace(&mut run.site, id.clone());
                let columns = vec![("name", Sql::Text(name))];
                let updated = update(conn, run, "site", "sites", &id, columns).await;
                run.site = home;
                updated?;
                (id, Outcome::Updated)
            }
            Strategy::Create => return Err("Un site ne peut pas être dupliqué".into()),
        },
        None => {
            let home = run.site.clone();
            let id = store::id();
            run.site.clone_from(&id);
            let created = insert_site(conn, run, &id, name).await;
            run.site = home;
            created?;
            (id, Outcome::Created)
        }
    };
    if let Some(code) = code {
        run.warn(
            "Les codes de site ne servent qu'à ce fichier : les imports suivants désignent un site par son nom"
                .into(),
        );
        run.site_codes.insert(code, id);
    }
    Ok(outcome)
}

async fn insert_site(
    conn: &mut SqliteConnection,
    run: &mut Run<'_>,
    id: &str,
    name: String,
) -> RowResult<()> {
    let now = store::now();
    store::insert_site(conn, id, &name, &now)
        .await
        .map_err(database)?;
    run.items.push(Item {
        entity: "site",
        id: id.to_string(),
        action: "created",
        before: None,
        stamp: Some(now),
    });
    let columns = vec![("name", Sql::Text(name))];
    audit(conn, run, "import_create", "site", id, &columns).await
}

async fn write_in_site(
    conn: &mut SqliteConnection,
    run: &mut Run<'_>,
    entity: &'static str,
    row: &Row<'_>,
) -> RowResult<Outcome> {
    match entity {
        "zone" => zone(conn, run, row).await,
        "production_line" => production_line(conn, run, row).await,
        "location" => location(conn, run, row).await,
        "supplier" => supplier(conn, run, row).await,
        "equipment" => equipment(conn, run, row).await,
        "part" => part(conn, run, row).await,
        "user" => user(conn, run, row).await,
        "plan" => plan(conn, run, row).await,
        "intervention" => intervention(conn, run, row).await,
        _ => Err("Entité inconnue".into()),
    }
}

async fn zone(conn: &mut SqliteConnection, run: &mut Run<'_>, row: &Row<'_>) -> RowResult<Outcome> {
    let code = row.required("zone", "code", 64)?;
    let name = row.required("zone", "name", 128)?;
    unique(run, "zone", &code)?;
    let existing = find(conn, "zones", "code", &run.site, &code).await?;
    let columns = vec![("name", Sql::Text(name.clone()))];
    if let Some(done) = duplicate(conn, run, "zone", "zones", existing, columns).await? {
        return Ok(done);
    }
    let code = free_code(conn, "zones", "code", &run.site, &code).await?;
    let columns = vec![
        ("site_id", Sql::Text(run.site.clone())),
        ("code", Sql::Text(code)),
        ("name", Sql::Text(name)),
    ];
    insert(conn, run, "zone", "zones", columns).await?;
    Ok(Outcome::Created)
}

async fn production_line(
    conn: &mut SqliteConnection,
    run: &mut Run<'_>,
    row: &Row<'_>,
) -> RowResult<Outcome> {
    let code = row.required("production_line", "code", 64)?;
    let name = row.required("production_line", "name", 128)?;
    unique(run, "production_line", &code)?;
    let mut columns = vec![("name", Sql::Text(name))];
    if let Some(zone) = row.text("zone", 128)? {
        let id = match lookup(conn, "zones", &run.site, &zone, ["code", "name"]).await? {
            Some(id) => id,
            None => {
                run.warn(format!("Zone « {zone} » créée d'après les lignes"));
                let columns = vec![
                    ("site_id", Sql::Text(run.site.clone())),
                    ("code", Sql::Text(short_code(&zone))),
                    ("name", Sql::Text(zone.clone())),
                ];
                insert(conn, run, "zone", "zones", columns).await?
            }
        };
        columns.push(("zone_id", Sql::Text(id)));
    }
    push_text(&mut columns, "description", row.long("description", 1024)?);
    let existing = find(conn, "production_lines", "code", &run.site, &code).await?;
    if let Some(done) = duplicate(
        conn,
        run,
        "production_line",
        "production_lines",
        existing,
        columns.clone(),
    )
    .await?
    {
        return Ok(done);
    }
    let code = free_code(conn, "production_lines", "code", &run.site, &code).await?;
    columns.push(("site_id", Sql::Text(run.site.clone())));
    columns.push(("code", Sql::Text(code)));
    insert(conn, run, "production_line", "production_lines", columns).await?;
    Ok(Outcome::Created)
}

async fn location(
    conn: &mut SqliteConnection,
    run: &mut Run<'_>,
    row: &Row<'_>,
) -> RowResult<Outcome> {
    let code = row.required("location", "code", 64)?;
    let name = row.required("location", "name", 128)?;
    unique(run, "location", &code)?;
    let mut columns = vec![("name", Sql::Text(name))];
    if let Some(kind) = row.choice("location", "kind")? {
        columns.push(("kind", Sql::Text(kind.into())));
    }
    if let Some(parent) = row.text("parent", 64)? {
        let id = find(conn, "locations", "code", &run.site, &parent)
            .await?
            .ok_or_else(|| format!("Référence orpheline : emplacement parent « {parent} »"))?;
        columns.push(("parent_id", Sql::Text(id)));
    }
    let existing = find(conn, "locations", "code", &run.site, &code).await?;
    if let Some(done) = duplicate(
        conn,
        run,
        "location",
        "locations",
        existing,
        columns.clone(),
    )
    .await?
    {
        return Ok(done);
    }
    if !columns.iter().any(|c| c.0 == "kind") {
        columns.push(("kind", Sql::Text("magasin".into())));
    }
    let code = free_code(conn, "locations", "code", &run.site, &code).await?;
    columns.push(("site_id", Sql::Text(run.site.clone())));
    columns.push(("code", Sql::Text(code)));
    insert(conn, run, "location", "locations", columns).await?;
    Ok(Outcome::Created)
}

async fn supplier(
    conn: &mut SqliteConnection,
    run: &mut Run<'_>,
    row: &Row<'_>,
) -> RowResult<Outcome> {
    let name = row.required("supplier", "name", 128)?;
    unique(run, "supplier", &name)?;
    let mut columns: Columns = Vec::new();
    push_text(&mut columns, "contact_name", row.text("contact_name", 128)?);
    push_text(&mut columns, "email", row.email("email")?);
    push_text(&mut columns, "phone", row.text("phone", 64)?);
    push_text(&mut columns, "address", row.long("address", 512)?);
    push_text(&mut columns, "website", row.text("website", 256)?);
    push_text(&mut columns, "notes", row.long("notes", 2048)?);
    let existing = find(conn, "suppliers", "name", &run.site, &name).await?;
    if let Some(done) = duplicate(
        conn,
        run,
        "supplier",
        "suppliers",
        existing,
        columns.clone(),
    )
    .await?
    {
        return Ok(done);
    }
    let name = free_code(conn, "suppliers", "name", &run.site, &name).await?;
    columns.push(("site_id", Sql::Text(run.site.clone())));
    columns.push(("name", Sql::Text(name)));
    insert(conn, run, "supplier", "suppliers", columns).await?;
    Ok(Outcome::Created)
}

async fn equipment(
    conn: &mut SqliteConnection,
    run: &mut Run<'_>,
    row: &Row<'_>,
) -> RowResult<Outcome> {
    let code = row.required("equipment", "code", 64)?;
    let name = row.required("equipment", "name", 128)?;
    unique(run, "equipment", &code)?;
    let mut columns = vec![("name", Sql::Text(name))];
    let mut line_id = None;
    if let Some(line) = row.text("line", 128)? {
        let id = match lookup(conn, "production_lines", &run.site, &line, ["code", "name"]).await? {
            Some(id) => id,
            None => {
                run.actor
                    .require_permission(Permission::ProductionLinesCreate)
                    .map_err(domain)?;
                run.warn(format!("Ligne « {line} » créée d'après les équipements"));
                let columns = vec![
                    ("site_id", Sql::Text(run.site.clone())),
                    ("code", Sql::Text(short_code(&line))),
                    ("name", Sql::Text(line.clone())),
                ];
                insert(conn, run, "production_line", "production_lines", columns).await?
            }
        };
        columns.push(("production_line_id", Sql::Text(id.clone())));
        line_id = Some(id);
    }
    let mut parent_id = None;
    if let Some(parent) = row.text("parent", 64)? {
        let id = find(conn, "equipments", "code", &run.site, &parent)
            .await?
            .ok_or_else(|| format!("Référence orpheline : équipement parent « {parent} »"))?;
        columns.push(("parent_id", Sql::Text(id.clone())));
        parent_id = Some(id);
    }
    if let Some(status) = row.choice("equipment", "status")? {
        columns.push(("status", Sql::Text(status.into())));
    }
    if let Some(criticality) = row.choice("equipment", "criticality")? {
        columns.push(("criticality", Sql::Text(criticality.into())));
    }
    push_text(&mut columns, "manufacturer", row.text("manufacturer", 128)?);
    push_text(&mut columns, "model", row.text("model", 128)?);
    push_text(
        &mut columns,
        "serial_number",
        row.text("serial_number", 128)?,
    );
    push_text(
        &mut columns,
        "commissioned_on",
        row.date("commissioned_on")?,
    );
    push_text(&mut columns, "description", row.long("description", 2048)?);

    let existing = find(conn, "equipments", "code", &run.site, &code).await?;
    // Mêmes règles d'arborescence que la saisie manuelle (cycles, ligne du parent).
    let checked = existing
        .as_deref()
        .filter(|_| run.strategy == Strategy::Update);
    let writes = existing.is_none() || run.strategy != Strategy::Skip;
    if writes && (line_id.is_some() || parent_id.is_some()) {
        crate::referentiel::validate_equipment_parent_and_line(
            conn,
            checked,
            &run.site,
            line_id.as_deref(),
            parent_id.as_deref(),
        )
        .await
        .map_err(domain)?;
    }
    if let Some(done) = duplicate(
        conn,
        run,
        "equipment",
        "equipments",
        existing,
        columns.clone(),
    )
    .await?
    {
        return Ok(done);
    }
    let code = free_code(conn, "equipments", "code", &run.site, &code).await?;
    columns.push(("site_id", Sql::Text(run.site.clone())));
    columns.push(("code", Sql::Text(code)));
    insert(conn, run, "equipment", "equipments", columns).await?;
    Ok(Outcome::Created)
}

async fn part(conn: &mut SqliteConnection, run: &mut Run<'_>, row: &Row<'_>) -> RowResult<Outcome> {
    let reference = row.required("part", "reference", 64)?;
    let name = row.required("part", "name", 128)?;
    unique(run, "part", &reference)?;
    let mut columns = vec![("name", Sql::Text(name))];
    push_text(&mut columns, "description", row.long("description", 2048)?);
    push_text(&mut columns, "category", row.text("category", 128)?);
    if let Some(unit) = row.choice("part", "unit")? {
        columns.push(("unit", Sql::Text(unit.into())));
    }
    if let Some(price) = row.raw("unit_price") {
        let cents = fields::parse_decimal_with(price, row.convention("unit_price"))
            .map(|v| (v * 100.0).round())
            .filter(|v| (0.0..=1e12).contains(v))
            .ok_or_else(|| "Prix unitaire invalide".to_string())?;
        columns.push(("unit_price_cents", Sql::Int(cents as i64)));
    }
    if let Some(supplier) = row.text("supplier", 128)? {
        let id = match find(conn, "suppliers", "name", &run.site, &supplier).await? {
            Some(id) => id,
            None => {
                run.actor
                    .require_permission(Permission::SuppliersManage)
                    .map_err(domain)?;
                run.warn(format!(
                    "Fournisseur « {supplier} » créé d'après les pièces"
                ));
                let columns = vec![
                    ("site_id", Sql::Text(run.site.clone())),
                    ("name", Sql::Text(supplier.clone())),
                ];
                insert(conn, run, "supplier", "suppliers", columns).await?
            }
        };
        columns.push(("supplier_id", Sql::Text(id)));
    }
    push_text(
        &mut columns,
        "supplier_reference",
        row.text("supplier_reference", 128)?,
    );
    push_text(&mut columns, "manufacturer", row.text("manufacturer", 128)?);
    push_text(
        &mut columns,
        "manufacturer_reference",
        row.text("manufacturer_reference", 128)?,
    );
    push_text(&mut columns, "barcode", row.text("barcode", 128)?);
    if let Some(threshold) = row.integer("alert_threshold", 0, 1_000_000_000)? {
        columns.push(("alert_threshold", Sql::Int(threshold)));
    }
    let quantity = row.integer("quantity", 0, 1_000_000_000)?.unwrap_or(0);

    let existing = find(conn, "parts", "reference", &run.site, &reference).await?;
    let (id, outcome) = match duplicate(
        conn,
        run,
        "part",
        "parts",
        existing.clone(),
        columns.clone(),
    )
    .await?
    {
        Some(Outcome::Skipped) => return Ok(Outcome::Skipped),
        Some(outcome) => (existing.expect("doublon existant"), outcome),
        None => {
            let reference = free_code(conn, "parts", "reference", &run.site, &reference).await?;
            columns.push(("site_id", Sql::Text(run.site.clone())));
            columns.push(("reference", Sql::Text(reference)));
            (
                insert(conn, run, "part", "parts", columns).await?,
                Outcome::Created,
            )
        }
    };
    if quantity > 0 {
        initial_stock(conn, run, row, &id, &reference, quantity).await?;
    }
    Ok(outcome)
}

/// Reprise du stock par un mouvement d'entrée, sans jamais cumuler avec un stock existant.
async fn initial_stock(
    conn: &mut SqliteConnection,
    run: &mut Run<'_>,
    row: &Row<'_>,
    part: &str,
    reference: &str,
    quantity: i64,
) -> RowResult<()> {
    run.actor
        .require_permission(Permission::StockMovements)
        .map_err(domain)?;
    let code = row.text("location", 64)?.unwrap_or_else(|| {
        run.warn("Stock sans emplacement : rangé dans « IMPORT »".into());
        "IMPORT".into()
    });
    let location = match lookup(conn, "locations", &run.site, &code, ["code", "name"]).await? {
        Some(id) => id,
        None => {
            run.actor
                .require_permission(Permission::LocationsManage)
                .map_err(domain)?;
            run.warn(format!("Emplacement « {code} » créé d'après le stock"));
            let columns = vec![
                ("site_id", Sql::Text(run.site.clone())),
                ("code", Sql::Text(code.clone())),
                ("name", Sql::Text(code.clone())),
                ("kind", Sql::Text("magasin".into())),
            ];
            insert(conn, run, "location", "locations", columns).await?
        }
    };
    let current: i64 = sqlx::query_scalar(
        "SELECT COALESCE(sum(quantity),0) FROM stock WHERE part_id=? AND location_id=?",
    )
    .bind(part)
    .bind(&location)
    .fetch_one(&mut *conn)
    .await
    .map_err(database)?;
    if current > 0 {
        run.warn(format!(
            "Stock de « {reference} » déjà renseigné : quantité du fichier ignorée"
        ));
        return Ok(());
    }
    let now = store::now();
    let movement = store::id();
    sqlx::query("INSERT INTO stock_movements(id,site_id,part_id,movement_type,quantity,to_location_id,user_id,unit_price_cents,reason,created_at) SELECT ?,?,id,'in',?,?,?,unit_price_cents,'Reprise de stock par import',? FROM parts WHERE id=?")
        .bind(&movement).bind(&run.site).bind(quantity).bind(&location).bind(&run.actor.user_id).bind(&now).bind(part)
        .execute(&mut *conn).await.map_err(database)?;
    sqlx::query("INSERT INTO stock(id,site_id,part_id,location_id,quantity,updated_at) VALUES(?,?,?,?,?,?) ON CONFLICT(part_id,location_id) DO UPDATE SET quantity=excluded.quantity,updated_at=excluded.updated_at")
        .bind(store::id()).bind(&run.site).bind(part).bind(&location).bind(quantity).bind(&now)
        .execute(&mut *conn).await.map_err(database)?;
    run.items.push(Item {
        entity: "stock_movement",
        id: movement,
        action: "stocked",
        before: None,
        stamp: None,
    });
    Ok(())
}

async fn user(conn: &mut SqliteConnection, run: &mut Run<'_>, row: &Row<'_>) -> RowResult<Outcome> {
    let username = row.required("user", "username", 32)?;
    store::username(&username).map_err(domain)?;
    let display_name = row.required("user", "display_name", 128)?;
    unique(run, "user", &username)?;
    let email = row.email("email")?;
    let role = row.choice("user", "role")?.unwrap_or("technicien");
    let role = Role::parse(role).map_err(|e| e.to_string())?;
    let existing: Option<(String, Option<String>, String)> = sqlx::query_as(
        "SELECT id,site_id,role FROM users WHERE username=? COLLATE NOCASE AND deleted_at IS NULL",
    )
    .bind(&username)
    .fetch_optional(&mut *conn)
    .await
    .map_err(database)?;
    if let Some((id, site, current)) = existing {
        if site.as_deref() != Some(run.site.as_str()) || current == "admin" {
            return Err("Identifiant déjà utilisé hors de ce site".into());
        }
        // Un import ne modifie ni le rôle ni le mot de passe d'un compte existant.
        let mut columns = vec![("display_name", Sql::Text(display_name))];
        push_text(&mut columns, "email", email);
        return match run.strategy {
            Strategy::Update => {
                // Adresse de récupération changée : un lien envoyé à l'ancienne ne vaut plus.
                let changed = columns.iter().any(|(name, _)| *name == "email")
                    && sqlx::query_scalar::<_, Option<String>>(
                        "SELECT email FROM users WHERE id=?",
                    )
                    .bind(&id)
                    .fetch_one(&mut *conn)
                    .await
                    .map_err(database)?
                        != columns.iter().find_map(|(name, value)| match value {
                            Sql::Text(v) if *name == "email" => Some(v.clone()),
                            _ => None,
                        });
                update(conn, run, "user", "users", &id, columns).await?;
                if changed {
                    store::revoke_reset_tokens(conn, run.actor, &id)
                        .await
                        .map_err(domain)?;
                }
                Ok(Outcome::Updated)
            }
            Strategy::Skip => Ok(Outcome::Skipped),
            Strategy::Create => Err("Un identifiant ne peut pas être dupliqué".into()),
        };
    }
    store::check_assignment(conn, run.actor, role, Some(&run.site))
        .await
        .map_err(domain)?;
    let mut columns = vec![
        ("site_id", Sql::Text(run.site.clone())),
        ("username", Sql::Text(username)),
        ("display_name", Sql::Text(display_name)),
        ("role", Sql::Text(role.as_str().into())),
        ("password_hash", Sql::Text(run.password_hash.clone())),
        ("must_change_password", Sql::Int(1)),
    ];
    push_text(&mut columns, "email", email);
    insert(conn, run, "user", "users", columns).await?;
    run.warn(
        "Comptes importés sans mot de passe utilisable : réinitialisez-les avant connexion".into(),
    );
    Ok(Outcome::Created)
}

async fn plan(conn: &mut SqliteConnection, run: &mut Run<'_>, row: &Row<'_>) -> RowResult<Outcome> {
    let code = row.required("plan", "code", 64)?;
    let title = row.required("plan", "title", 200)?;
    unique(run, "plan", &code)?;
    let mut columns = vec![("title", Sql::Text(title))];
    push_text(&mut columns, "description", row.long("description", 4096)?);
    push_text(
        &mut columns,
        "instructions",
        row.long("instructions", 8192)?,
    );
    if let Some(priority) = row.choice("plan", "priority")? {
        columns.push(("priority", Sql::Text(priority.into())));
    }
    if let Some(minutes) = row.integer("estimated_minutes", 0, 525_600)? {
        columns.push(("estimated_minutes", Sql::Int(minutes)));
    }
    let existing = find(conn, "maintenance_plans", "code", &run.site, &code).await?;
    // La fréquence d'un planning existant n'est pas réécrite : le calendrier en dépend.
    if let Some(done) = duplicate(
        conn,
        run,
        "plan",
        "maintenance_plans",
        existing,
        columns.clone(),
    )
    .await?
    {
        return Ok(done);
    }
    let equipment = row.required("plan", "equipment", 64)?;
    let equipment_id = lookup(conn, "equipments", &run.site, &equipment, ["code", "name"])
        .await?
        .ok_or_else(|| format!("Référence orpheline : équipement « {equipment} »"))?;
    let frequency = row
        .choice("plan", "frequency")?
        .ok_or_else(|| "Champ requis manquant : Fréquence".to_string())?;
    let interval = row.integer("interval_days", 1, 3650)?;
    if frequency == "interval_days" {
        let interval =
            interval.ok_or_else(|| "Intervalle en jours requis pour ce plan".to_string())?;
        columns.push(("interval_days", Sql::Int(interval)));
    }
    let next = row
        .date("next_due_date")?
        .unwrap_or_else(|| chrono::Local::now().date_naive().to_string());
    let code = free_code(conn, "maintenance_plans", "code", &run.site, &code).await?;
    columns.extend([
        ("site_id", Sql::Text(run.site.clone())),
        ("code", Sql::Text(code)),
        ("equipment_id", Sql::Text(equipment_id)),
        ("frequency", Sql::Text(frequency.into())),
        ("anchor_date", Sql::Text(next.clone())),
        ("next_due_date", Sql::Text(next)),
        // Sans cela, chaque échéance passée déclencherait aussitôt une intervention.
        ("auto_generate", Sql::Int(0)),
    ]);
    insert(conn, run, "plan", "maintenance_plans", columns).await?;
    run.warn(
        "Plans importés avec la génération automatique désactivée : activez-la après contrôle"
            .into(),
    );
    Ok(Outcome::Created)
}

async fn intervention(
    conn: &mut SqliteConnection,
    run: &mut Run<'_>,
    row: &Row<'_>,
) -> RowResult<Outcome> {
    let title = row.required("intervention", "title", 200)?;
    let provided = row.text("code", 64)?;
    let reported = row
        .utc("reported_at")?
        .ok_or_else(|| "Champ requis manquant : Date de création".to_string())?;
    let mut started = row.utc("started_at")?;
    let mut completed = row.utc("completed_at")?;
    let equipment_id = match row.text("equipment", 128)? {
        Some(value) => Some(
            lookup(conn, "equipments", &run.site, &value, ["code", "name"])
                .await?
                .ok_or_else(|| format!("Référence orpheline : équipement « {value} »"))?,
        ),
        None => None,
    };
    let kind = match (row.choice("intervention", "type")?, &equipment_id) {
        (Some("hors_equipement"), Some(_)) => "corrective",
        (Some(kind), Some(_)) => kind,
        (None, Some(_)) => "corrective",
        (_, None) => "hors_equipement",
    };
    let status = row
        .choice("intervention", "status")?
        .unwrap_or(if completed.is_some() {
            "completed"
        } else {
            "open"
        });
    let description = row.long("description", 4096)?;
    let solution = row.long("solution_report", 16384)?;
    let priority = row.choice("intervention", "priority")?;
    let symptom = row.text("symptom", 1024)?;
    let cause = row.text("cause", 1024)?;
    let remedy = row.long("remedy", 2048)?;
    let duration = row.integer("duration_minutes", 0, 525_600)?;

    let mut columns = vec![("title", Sql::Text(title.clone()))];
    push_text(&mut columns, "description", description);
    push_text(&mut columns, "solution_report", solution);
    push_text(&mut columns, "priority", priority.map(str::to_string));
    push_text(&mut columns, "symptom", symptom);
    push_text(&mut columns, "cause", cause);
    push_text(&mut columns, "remedy", remedy);

    let existing = match &provided {
        Some(code) => {
            unique(run, "intervention", code)?;
            find(conn, "interventions", "code", &run.site, code).await?
        }
        // Sans numéro, le même objet à la même date sur le même équipement est un doublon.
        None => {
            unique(
                run,
                "intervention",
                &format!(
                    "{title}|{reported}|{}",
                    equipment_id.as_deref().unwrap_or_default()
                ),
            )?;
            sqlx::query_scalar("SELECT id FROM interventions WHERE site_id=? AND title=? AND reported_at=? AND equipment_id IS ? AND deleted_at IS NULL LIMIT 1")
                .bind(&run.site).bind(&title).bind(&reported).bind(&equipment_id)
                .fetch_optional(&mut *conn).await.map_err(database)?
        }
    };
    // Statut et dates d'une intervention existante restent sous la machine à états.
    if let Some(done) = duplicate(
        conn,
        run,
        "intervention",
        "interventions",
        existing,
        columns.clone(),
    )
    .await?
    {
        return Ok(done);
    }

    if status == "completed" {
        completed.get_or_insert_with(|| reported.clone());
        started.get_or_insert_with(|| reported.clone().min(completed.clone().unwrap_or_default()));
    } else {
        completed = None;
    }
    if status == "in_progress" {
        started.get_or_insert_with(|| reported.clone());
    }
    if matches!((&started, &completed), (Some(s), Some(c)) if c < s) {
        return Err("Date de fin antérieure à la date de début".into());
    }
    let requested = match &provided {
        Some(code) if run.strategy == Strategy::Create => {
            Some(free_code(conn, "interventions", "code", &run.site, code).await?)
        }
        other => other.clone(),
    };
    let code = crate::interventions::resolve_or_generate_code(
        conn,
        run.actor,
        &run.site,
        requested.as_deref(),
        &reported,
    )
    .await
    .map_err(domain)?;
    columns.extend([
        ("site_id", Sql::Text(run.site.clone())),
        ("code", Sql::Text(code)),
        ("type", Sql::Text(kind.into())),
        ("status", Sql::Text(status.into())),
        ("reported_by_id", Sql::Text(run.actor.user_id.clone())),
        ("reported_at", Sql::Text(reported.clone())),
    ]);
    push_text(&mut columns, "equipment_id", equipment_id);
    push_text(&mut columns, "started_at", started);
    push_text(&mut columns, "completed_at", completed.clone());
    if let Some(duration) = duration {
        columns.push(("duration_minutes", Sql::Int(duration)));
    }
    if status == "cancelled" {
        columns.push(("cancelled_at", Sql::Text(reported.clone())));
        columns.push((
            "cancel_reason",
            Sql::Text("Annulée dans l'ancienne GMAO".into()),
        ));
    }
    let id = insert(conn, run, "intervention", "interventions", columns).await?;

    if let Some(technician) = row.text("technician", 128)? {
        let found: Option<String> = sqlx::query_scalar("SELECT id FROM users WHERE site_id=? AND deleted_at IS NULL AND (username=?2 COLLATE NOCASE OR display_name=?2 COLLATE NOCASE OR email=?2 COLLATE NOCASE) ORDER BY username=?2 COLLATE NOCASE DESC, display_name=?2 COLLATE NOCASE DESC LIMIT 1")
            .bind(&run.site).bind(&technician)
            .fetch_optional(&mut *conn).await.map_err(database)?;
        match found {
            Some(user) => {
                sqlx::query("INSERT INTO intervention_technicians(intervention_id,user_id,is_lead,assigned_at,duration_minutes,hourly_rate_cents) VALUES(?,?,1,?,?,0)")
                    .bind(&id).bind(user).bind(&reported).bind(duration)
                    .execute(&mut *conn).await.map_err(database)?;
            }
            None => run.warn(format!(
                "Technicien « {technician} » inconnu : intervention importée sans affectation"
            )),
        }
    }
    Ok(Outcome::Created)
}

// ============================================================================
// ANNULATION D'UN LOT
// ============================================================================

fn table_of(entity: &str) -> Option<(&'static str, &'static str)> {
    // (table, requête comptant ce qui dépend encore de l'enregistrement)
    Some(match entity {
        // Les dépendances d'un site sont comptées table par table (`site_in_use`).
        "site" => ("sites", ""),
        "zone" => ("zones", "SELECT count(*) FROM production_lines WHERE zone_id=?1 AND deleted_at IS NULL"),
        "production_line" => ("production_lines", "SELECT count(*) FROM equipments WHERE production_line_id=?1 AND deleted_at IS NULL"),
        "location" => ("locations", "SELECT (SELECT count(*) FROM locations WHERE parent_id=?1 AND deleted_at IS NULL)+(SELECT count(*) FROM stock WHERE location_id=?1 AND quantity>0)"),
        "supplier" => ("suppliers", "SELECT count(*) FROM parts WHERE supplier_id=?1 AND deleted_at IS NULL"),
        "equipment" => ("equipments", "SELECT (SELECT count(*) FROM equipments WHERE parent_id=?1 AND deleted_at IS NULL)+(SELECT count(*) FROM interventions WHERE equipment_id=?1 AND deleted_at IS NULL)+(SELECT count(*) FROM maintenance_plans WHERE equipment_id=?1 AND deleted_at IS NULL)+(SELECT count(*) FROM equipment_counters WHERE equipment_id=?1 AND deleted_at IS NULL)+(SELECT count(*) FROM equipment_parts WHERE equipment_id=?1)+(SELECT count(*) FROM documents WHERE entity_id=?1 AND deleted_at IS NULL)"),
        "part" => ("parts", "SELECT (SELECT count(*) FROM stock WHERE part_id=?1 AND quantity>0)+(SELECT count(*) FROM intervention_parts WHERE part_id=?1 AND deleted_at IS NULL)+(SELECT count(*) FROM stock_reservations WHERE part_id=?1 AND status='prepared')+(SELECT count(*) FROM equipment_parts WHERE part_id=?1)"),
        "user" => ("users", "SELECT (SELECT count(*) FROM interventions WHERE reported_by_id=?1 AND deleted_at IS NULL)+(SELECT count(*) FROM intervention_technicians t JOIN interventions i ON i.id=t.intervention_id WHERE t.user_id=?1 AND i.deleted_at IS NULL)+(SELECT count(*) FROM users WHERE id=?1 AND last_login_at IS NOT NULL)"),
        "plan" => ("maintenance_plans", "SELECT count(*) FROM maintenance_occurrences WHERE plan_id=?1 AND deleted_at IS NULL"),
        "intervention" => ("interventions", "SELECT (SELECT count(*) FROM intervention_parts WHERE intervention_id=?1 AND deleted_at IS NULL)+(SELECT count(*) FROM interventions WHERE parent_id=?1 AND deleted_at IS NULL)+(SELECT count(*) FROM stock_reservations WHERE intervention_id=?1 AND status='prepared')+(SELECT count(*) FROM documents WHERE entity_id=?1 AND deleted_at IS NULL)"),
        _ => return None,
    })
}

/// Écriture d'un lot, telle que journalisée pour son annulation.
#[derive(sqlx::FromRow)]
pub struct Trace {
    pub entity: String,
    pub entity_id: String,
    pub action: String,
    pub before_json: Option<String>,
    pub after_stamp: Option<String>,
}

/// Vrai si le site contient encore quoi que ce soit : toute table portant `site_id` compte,
/// hors journaux (audit, mouvements de stock, lots d'import) qui conservent l'historique.
async fn site_in_use(conn: &mut SqliteConnection, site: &str) -> Result<bool, MaintError> {
    let tables: Vec<(String, bool)> = sqlx::query_as(
        "SELECT m.name, EXISTS(SELECT 1 FROM pragma_table_info(m.name) WHERE name='deleted_at') \
         FROM sqlite_master m WHERE m.type='table' \
         AND EXISTS(SELECT 1 FROM pragma_table_info(m.name) WHERE name='site_id') \
         AND m.name NOT IN ('audit_log','import_jobs','stock_movements')",
    )
    .fetch_all(&mut *conn)
    .await?;
    for (table, soft_delete) in tables {
        let filter = if table == "stock" {
            " AND quantity>0"
        } else if soft_delete {
            " AND deleted_at IS NULL"
        } else {
            ""
        };
        // Les noms de tables viennent du schéma, jamais du fichier.
        let used: bool = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT EXISTS(SELECT 1 FROM \"{table}\" WHERE site_id=?{filter})"
        )))
        .bind(site)
        .fetch_one(&mut *conn)
        .await?;
        if used {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Défait une écriture ; `false` si l'enregistrement a servi ou changé depuis l'import.
/// Un non-administrateur ne défait rien hors de son site.
pub async fn undo(
    conn: &mut SqliteConnection,
    actor: &Actor,
    trace: &Trace,
) -> Result<bool, MaintError> {
    let (entity, id) = (trace.entity.as_str(), trace.entity_id.as_str());
    let (before, stamp) = (trace.before_json.as_deref(), trace.after_stamp.as_deref());
    let action = trace.action.as_str();
    let allowed = |site: &str| actor.is_admin() || actor.site_id.as_deref() == Some(site);
    if action == "stocked" {
        let movement: Option<(String, String, String, i64)> = sqlx::query_as(
            "SELECT site_id,part_id,to_location_id,quantity FROM stock_movements WHERE id=?",
        )
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
        let Some((site, part, location, quantity)) = movement.filter(|m| allowed(&m.0)) else {
            return Ok(false);
        };
        let changed = sqlx::query("UPDATE stock SET quantity=quantity-?3,updated_at=?4 WHERE part_id=?1 AND location_id=?2 AND quantity>=?3")
            .bind(&part).bind(&location).bind(quantity).bind(store::now())
            .execute(&mut *conn).await?.rows_affected();
        if changed == 0 {
            return Ok(false);
        }
        sqlx::query("INSERT INTO stock_movements(id,site_id,part_id,movement_type,quantity,from_location_id,user_id,reason,adjustment_kind,delta,created_at) VALUES(?,?,?,'adjustment',?,?,?,'Annulation d''import','inventaire',?,?)")
            .bind(store::id()).bind(&site).bind(&part).bind(quantity).bind(&location).bind(&actor.user_id).bind(-quantity).bind(store::now())
            .execute(&mut *conn).await?;
        return Ok(true);
    }
    let Some((table, dependents)) = table_of(entity) else {
        return Ok(false);
    };
    let owner = if table == "sites" { "id" } else { "site_id" };
    let found: Option<String> = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT {owner} FROM {table} WHERE id=? AND updated_at=? AND deleted_at IS NULL"
    )))
    .bind(id)
    .bind(stamp)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(site) = found.filter(|site| allowed(site)) else {
        return Ok(false);
    };
    if action == "updated" {
        let Some(before) = before else {
            return Ok(false);
        };
        let columns: serde_json::Map<String, Value> = serde_json::from_str(before)
            .map_err(|_| MaintError::Internal("Trace d'import illisible".into()))?;
        // Les noms de colonnes viennent du moteur d'import, jamais du fichier.
        let sets: Vec<String> = columns
            .keys()
            .filter(|k| k.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
            .map(|k| format!("{k}=json_extract(?1,'$.{k}')"))
            .collect();
        // Même règle qu'à l'import : l'adresse restaurée invalide les liens déjà émis.
        if table == "users" && columns.contains_key("email") {
            store::revoke_reset_tokens(conn, actor, id).await?;
        }
        sqlx::query(AssertSqlSafe(format!(
            "UPDATE {table} SET {},updated_at=?2 WHERE id=?3",
            sets.join(",")
        )))
        .bind(before)
        .bind(store::now())
        .bind(id)
        .execute(&mut *conn)
        .await?;
    } else {
        let used = if table == "sites" {
            site_in_use(conn, id).await?
        } else {
            sqlx::query_scalar::<_, i64>(dependents)
                .bind(id)
                .fetch_one(&mut *conn)
                .await?
                > 0
        };
        if used {
            return Ok(false);
        }
        let extra = if table == "users" { ",active=0" } else { "" };
        sqlx::query(AssertSqlSafe(format!(
            "UPDATE {table} SET deleted_at=?1,updated_at=?1{extra} WHERE id=?2"
        )))
        .bind(store::now())
        .bind(id)
        .execute(&mut *conn)
        .await?;
    }
    store::audit(
        conn,
        actor,
        store::Audit {
            action: "import_rollback",
            entity: if entity == "plan" {
                "maintenance_plan"
            } else {
                entity
            },
            entity_id: Some(id),
            site_id: Some(&site),
            before: None,
            after: None,
            ip: None,
        },
    )
    .await?;
    Ok(true)
}

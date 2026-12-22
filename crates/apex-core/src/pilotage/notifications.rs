//! File d'envoi transactionnelle et transport SMTP sans secrets dans les erreurs publiées.
use super::settings::{put, raw};
use crate::{documents::storage::FileStore, store, Actor, MaintError, Permission, Role};
use lettre::{
    message::{Mailbox, MultiPart},
    transport::smtp::{
        authentication::Credentials,
        client::{Certificate, Tls, TlsParameters},
    },
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
};
use serde_json::{json, Value};
use sqlx::{SqliteConnection, SqlitePool};
pub const EVENTS: &[&str] = &[
    "stock_low",
    "maintenance_generated",
    "maintenance_overdue",
    "intervention_critical",
    "intervention_assigned",
];
pub fn event_permission(event: &str) -> Result<Permission, MaintError> {
    Ok(match event {
        "stock_low" => Permission::StockView,
        "maintenance_overdue" => Permission::MaintenanceManage,
        "maintenance_generated" => Permission::InterventionsView,
        "intervention_critical" => Permission::InterventionsEdit,
        "intervention_assigned" => Permission::InterventionsView,
        _ => return Err(MaintError::BadRequest("Alerte inconnue".into())),
    })
}
pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
pub fn content(title: &str, text: &str, url: &str) -> (String, String) {
    let mut plain = format!("{title}\n\n{text}");
    let mut html = format!("<h1>{}</h1><p>{}</p>", escape(title), escape(text));
    // Sans adresse (e-mail de test), aucun lien vide.
    if !url.is_empty() {
        plain.push_str(&format!("\n\n{url}"));
        html.push_str(&format!(
            "<p><a href=\"{}\">Ouvrir dans Apex Maint</a></p>",
            escape(url)
        ));
    }
    (plain, html)
}
// Les champs restent explicites pour les appels effectués dans les transactions métier.
#[allow(clippy::too_many_arguments)]
pub async fn queue(
    conn: &mut SqliteConnection,
    site: Option<&str>,
    to: &str,
    event: &str,
    dedup: Option<&str>,
    title: &str,
    text: &str,
    url: &str,
) -> Result<(), MaintError> {
    if raw(conn, "smtp.enabled").await? != "true" {
        return Ok(());
    }
    let (plain, html) = content(title, text, url);
    sqlx::query("INSERT OR IGNORE INTO outbox_emails(id,site_id,to_address,subject,body_text,body_html,event,dedup_key,created_at,next_attempt_at) VALUES(?,?,?,?,?,?,?,?,?,?)")
 .bind(store::id()).bind(site).bind(to).bind(title).bind(plain).bind(html).bind(event).bind(dedup).bind(store::now()).bind(store::now()).execute(conn).await?;
    Ok(())
}
async fn enabled(
    conn: &mut SqliteConnection,
    uid: &str,
    role: Role,
    event: &str,
) -> Result<bool, MaintError> {
    let own: Option<bool> = sqlx::query_scalar(
        "SELECT enabled FROM notification_preferences WHERE user_id=? AND event=?",
    )
    .bind(uid)
    .bind(event)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(b) = own {
        return Ok(b);
    }
    let defaults: Value =
        serde_json::from_str(&raw(conn, "alerts.defaults").await?).unwrap_or(json!({}));
    Ok(defaults[role.as_str()][event]
        .as_bool()
        .unwrap_or(role != Role::Admin))
}
#[allow(clippy::too_many_arguments)]
async fn recipients(
    conn: &mut SqliteConnection,
    actor: &Actor,
    site: &str,
    event: &str,
    target: Option<&str>,
    entity: &str,
    title: &str,
    path: &str,
) -> Result<(), MaintError> {
    if !actor.is_admin() && actor.site_id.as_deref() != Some(site) {
        return Err(MaintError::NotFound("Site".into()));
    }
    if raw(conn, "smtp.enabled").await? != "true" {
        return Ok(());
    }
    let users:Vec<(String,String,String)>=sqlx::query_as("SELECT id,role,email FROM users WHERE site_id=? AND active=1 AND deleted_at IS NULL AND email IS NOT NULL AND (? IS NULL OR id=?)").bind(site).bind(target).bind(target).fetch_all(&mut *conn).await?;
    let base = raw(conn, "public_base_url").await?;
    for (uid, role, email) in users {
        let role = Role::parse(&role).map_err(|_| MaintError::Internal("Rôle invalide".into()))?;
        let permission = if event == "maintenance_generated" && target.is_none() {
            Permission::MaintenanceManage
        } else {
            event_permission(event)?
        };
        let can = role == Role::Admin
            || sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM role_permissions WHERE role=? AND permission=?)",
            )
            .bind(role.as_str())
            .bind(permission.as_str())
            .fetch_one(&mut *conn)
            .await?;
        if can && enabled(conn, &uid, role, event).await? {
            let dedup = format!("{event}:{entity}:{uid}");
            queue(
                conn,
                Some(site),
                &email,
                event,
                Some(&dedup),
                title,
                title,
                &format!("{}{path}", base.trim_end_matches('/')),
            )
            .await?;
        }
    }
    Ok(())
}
pub async fn intervention(
    conn: &mut SqliteConnection,
    actor: &Actor,
    id: &str,
    critical: bool,
) -> Result<(), MaintError> {
    let (site,title,priority,state):(String,String,String,String)=sqlx::query_as("SELECT site_id,title,priority,machine_state FROM interventions WHERE id=? AND deleted_at IS NULL AND (? OR site_id=?)").bind(id).bind(actor.is_admin()).bind(&actor.site_id).fetch_one(&mut *conn).await?;
    if critical && (priority == "critical" || state == "ARRET") {
        recipients(
            conn,
            actor,
            &site,
            "intervention_critical",
            None,
            id,
            &format!("Intervention urgente : {title}"),
            &format!("/#/interventions/{id}"),
        )
        .await?;
    }
    let assigned: Vec<(String, String)> = sqlx::query_as(
        "SELECT user_id,assigned_at FROM intervention_technicians WHERE intervention_id=?",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    for (uid, assigned_at) in assigned {
        recipients(
            conn,
            actor,
            &site,
            "intervention_assigned",
            Some(&uid),
            &format!("{id}:{assigned_at}"),
            &format!("Intervention affectée : {title}"),
            &format!("/#/interventions/{id}"),
        )
        .await?;
    }
    Ok(())
}
pub async fn stock(conn: &mut SqliteConnection, actor: &Actor) -> Result<(), MaintError> {
    if raw(conn, "smtp.enabled").await? != "true" {
        return Ok(());
    }
    // La jointure évite une lecture par pièce sans réduire le contrôle global : une
    // activation SMTP ou un nouveau seuil doit encore révéler toutes les alertes.
    let rows:Vec<(String,String,String,i64,i64,String)>=sqlx::query_as("SELECT p.id,p.site_id,p.name,COALESCE((SELECT SUM(quantity) FROM stock WHERE part_id=p.id AND site_id=p.site_id),0),COALESCE(p.alert_threshold,CAST((SELECT value FROM app_settings WHERE key='stock_alert_threshold') AS INTEGER)),COALESCE(a.value,'') FROM parts p LEFT JOIN app_settings a ON a.key='alerts.stock_low.' || p.id WHERE p.deleted_at IS NULL AND (? OR p.site_id=?)")
 .bind(actor.is_admin()).bind(&actor.site_id).fetch_all(&mut *conn).await?;
    for (id, site, name, quantity, threshold, previous) in rows {
        let key = format!("alerts.stock_low.{id}");
        if quantity <= threshold {
            if previous != "low" {
                recipients(
                    conn,
                    actor,
                    &site,
                    "stock_low",
                    None,
                    &format!("{id}:{}", store::id()),
                    &format!("Stock bas : {name}"),
                    &format!("/#/pieces/{id}"),
                )
                .await?;
                put(conn, &key, "low").await?;
            }
        } else {
            put(conn, &key, "normal").await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod equivalence_stock {
    use super::*;

    // Calcul antérieur conservé comme oracle, avec les lectures individuelles d'état.
    async fn ancien_stock(conn: &mut SqliteConnection, actor: &Actor) {
        if raw(conn, "smtp.enabled").await.unwrap() != "true" {
            return;
        }
        let rows: Vec<(String,String,String,i64,i64)> = sqlx::query_as("SELECT p.id,p.site_id,p.name,COALESCE((SELECT SUM(quantity) FROM stock WHERE part_id=p.id AND site_id=p.site_id),0),COALESCE(p.alert_threshold,CAST((SELECT value FROM app_settings WHERE key='stock_alert_threshold') AS INTEGER)) FROM parts p WHERE p.deleted_at IS NULL AND (? OR p.site_id=?)")
            .bind(actor.is_admin()).bind(&actor.site_id).fetch_all(&mut *conn).await.unwrap();
        for (id, site, name, quantity, threshold) in rows {
            let key = format!("alerts.stock_low.{id}");
            let previous = raw(conn, &key).await.unwrap();
            if quantity <= threshold {
                if previous != "low" {
                    recipients(
                        conn,
                        actor,
                        &site,
                        "stock_low",
                        None,
                        &format!("{id}:{}", store::id()),
                        &format!("Stock bas : {name}"),
                        &format!("/#/pieces/{id}"),
                    )
                    .await
                    .unwrap();
                    put(conn, &key, "low").await.unwrap();
                }
            } else {
                put(conn, &key, "normal").await.unwrap();
            }
        }
    }

    #[tokio::test]
    async fn c7_alertes_et_etats_identiques_apres_changements_globaux() {
        for global in [false, true] {
            let mut databases = Vec::new();
            for _ in 0..2 {
                let (pool, admin) = crate::audit_tests::fixture().await;
                sqlx::query("UPDATE users SET site_id='a',role='technicien',email='a@example.test' WHERE id=?").bind(&admin.user_id).execute(&pool).await.unwrap();
                for sql in [
                    "INSERT INTO users(id,site_id,username,display_name,role,password_hash,email,created_at,updated_at) VALUES('b','b','b','B','technicien','hash','b@example.test','2026','2026')",
                    "INSERT INTO parts(id,site_id,reference,name,created_at,updated_at) VALUES('normale','a','N','Normale','2026','2026'),('supprimee','a','S','Supprimée','2026','2026')",
                    "UPDATE parts SET deleted_at='2026' WHERE id='supprimee'",
                    "INSERT INTO stock(id,site_id,part_id,location_id,quantity,updated_at) VALUES('normal','a','normale','loc',6,'2026')",
                ] { sqlx::query(sql).execute(&pool).await.unwrap(); }
                let actor = if global {
                    admin
                } else {
                    Actor::new(&admin.user_id, Some("a".into()), Role::Technicien, [])
                };
                databases.push((pool, actor));
            }
            for (smtp, threshold, quantity) in [
                ("false", "5", 1),
                ("true", "5", 1),
                ("true", "10", 1),
                ("true", "10", 1),
                ("true", "0", 20),
                ("false", "10", 1),
                ("true", "10", 1),
            ] {
                let mut snapshots = Vec::new();
                for (index, (pool, actor)) in databases.iter().enumerate() {
                    let mut conn = pool.acquire().await.unwrap();
                    put(&mut conn, "smtp.enabled", smtp).await.unwrap();
                    put(&mut conn, "stock_alert_threshold", threshold)
                        .await
                        .unwrap();
                    sqlx::query("UPDATE stock SET quantity=? WHERE id='stock'")
                        .bind(quantity)
                        .execute(&mut *conn)
                        .await
                        .unwrap();
                    sqlx::query("UPDATE app_settings SET updated_at='ancien' WHERE key LIKE 'alerts.stock_low.%'").execute(&mut *conn).await.unwrap();
                    if index == 0 {
                        ancien_stock(&mut conn, actor).await;
                    } else {
                        stock(&mut conn, actor).await.unwrap();
                    }
                    let states: Vec<(String,String,bool)> = sqlx::query_as("SELECT key,value,updated_at='ancien' FROM app_settings WHERE key LIKE 'alerts.stock_low.%' ORDER BY key").fetch_all(&mut *conn).await.unwrap();
                    let messages: Vec<(Option<String>,String,String,String,String,String)> = sqlx::query_as("SELECT site_id,to_address,event,subject,body_text,body_html FROM outbox_emails ORDER BY rowid").fetch_all(&mut *conn).await.unwrap();
                    snapshots.push((states, messages));
                }
                assert_eq!(
                    snapshots[0], snapshots[1],
                    "SMTP {smtp}, seuil {threshold}, quantité {quantity}, global {global}"
                );
            }
        }
    }
}

pub async fn generated(
    conn: &mut SqliteConnection,
    actor: &Actor,
    plan: &str,
    intervention: &str,
) -> Result<(), MaintError> {
    let (site,title,target):(String,String,Option<String>)=sqlx::query_as("SELECT site_id,title,default_technician_id FROM maintenance_plans WHERE id=? AND deleted_at IS NULL AND (? OR site_id=?)").bind(plan).bind(actor.is_admin()).bind(&actor.site_id).fetch_one(&mut *conn).await?;
    recipients(
        conn,
        actor,
        &site,
        "maintenance_generated",
        target.as_deref(),
        intervention,
        &format!("Maintenance générée : {title}"),
        &format!("/#/interventions/{intervention}"),
    )
    .await
}
pub async fn preferences(
    pool: &SqlitePool,
    actor: &Actor,
    input: Option<Value>,
) -> Result<Value, MaintError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if let Some(input) = input {
        let before: Vec<(String, bool)> = sqlx::query_as(
            "SELECT event,enabled FROM notification_preferences WHERE user_id=? ORDER BY event",
        )
        .bind(&actor.user_id)
        .fetch_all(&mut *tx)
        .await?;
        let map = input
            .as_object()
            .ok_or_else(|| MaintError::BadRequest("Objet JSON attendu".into()))?;
        for (event, v) in map {
            actor.require_permission(event_permission(event)?)?;
            let b = v
                .as_bool()
                .ok_or_else(|| MaintError::BadRequest("Préférence booléenne attendue".into()))?;
            sqlx::query("INSERT INTO notification_preferences(user_id,event,enabled) VALUES(?,?,?) ON CONFLICT(user_id,event) DO UPDATE SET enabled=excluded.enabled").bind(&actor.user_id).bind(event).bind(b).execute(&mut *tx).await?;
        }
        store::audit(
            &mut tx,
            actor,
            store::Audit {
                action: "update",
                entity: "notification_preferences",
                entity_id: Some(&actor.user_id),
                site_id: actor.site_id.as_deref(),
                before: Some(json!(before
                    .into_iter()
                    .collect::<std::collections::BTreeMap<_, _>>())),
                after: Some(input),
                ip: None,
            },
        )
        .await?;
    }
    let mut out = serde_json::Map::new();
    for event in EVENTS {
        if actor.can(event_permission(event)?) {
            out.insert(
                (*event).into(),
                json!(enabled(&mut tx, &actor.user_id, actor.role, event).await?),
            );
        }
    }
    tx.commit().await?;
    Ok(Value::Object(out))
}
#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutboxFilter {
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}
pub async fn outbox(
    pool: &SqlitePool,
    actor: &Actor,
    filter: &OutboxFilter,
) -> Result<Value, MaintError> {
    actor.require_permission(Permission::SettingsView)?;
    type OutboxRow = (
        String,
        Option<String>,
        String,
        String,
        String,
        i64,
        Option<String>,
        String,
        Option<String>,
    );
    let cursor = filter
        .cursor
        .as_deref()
        .map(crate::Cursor::decode)
        .transpose()?;
    let timestamp = cursor.as_ref().and_then(|c| c.timestamp.as_deref());
    if cursor.is_some() && timestamp.is_none() {
        return Err(MaintError::BadRequest("Curseur temporel attendu".into()));
    }
    let limit = filter.limit.unwrap_or(100).clamp(1, 1000);
    let mut rows:Vec<OutboxRow>=sqlx::query_as("SELECT id,site_id,to_address,event,status,attempts,last_error,created_at,sent_at FROM outbox_emails WHERE (? OR site_id=?) AND (? IS NULL OR (created_at,id)<(?,?)) ORDER BY created_at DESC,id DESC LIMIT ?")
        .bind(actor.is_admin()).bind(&actor.site_id).bind(timestamp).bind(timestamp).bind(cursor.as_ref().map(|c|&c.id)).bind(i64::from(limit)+1).fetch_all(pool).await?;
    let more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    let next_cursor = if more {
        rows.last()
            .map(|r| crate::Cursor::with_timestamp(&r.0, &r.7).encode())
    } else {
        None
    };
    Ok(
        json!({"items":rows.into_iter().map(|r|json!({"id":r.0,"site_id":r.1,"to_address":r.2,"event":r.3,"status":r.4,"attempts":r.5,"last_error":r.6,"created_at":r.7,"sent_at":r.8})).collect::<Vec<_>>(),"next_cursor":next_cursor}),
    )
}
pub async fn test(pool: &SqlitePool, actor: &Actor) -> Result<(), MaintError> {
    actor.require_permission(Permission::SettingsEdit)?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if raw(&mut tx, "smtp.enabled").await? != "true" {
        return Err(MaintError::BadRequest("SMTP désactivé".into()));
    }
    let address:Option<Option<String>>=sqlx::query_scalar("SELECT email FROM users WHERE id=? AND active=1 AND deleted_at IS NULL AND (? OR site_id=?)").bind(&actor.user_id).bind(actor.is_admin()).bind(&actor.site_id).fetch_optional(&mut *tx).await?;
    // Compte introuvable dans le périmètre ou sans adresse : même refus explicite, jamais une 500.
    let address = address.flatten().ok_or_else(|| {
        MaintError::BadRequest("Votre compte ne possède pas d'adresse e-mail".into())
    })?;
    queue(
        &mut tx,
        actor.site_id.as_deref(),
        &address,
        "test",
        None,
        "Test Apex Maint",
        "La configuration SMTP permet l'envoi d'e-mails.",
        "",
    )
    .await?;
    tx.commit().await?;
    Ok(())
}
/// Fichier PEM d'une autorité d'entreprise, ajoutée à celles du système.
pub const SMTP_CA_ENV: &str = "APEX_MAINT_SMTP_CA_CERT";

/// Vérification stricte du certificat et du nom du serveur ; rien ne permet de la désactiver.
fn tls_parameters(host: String) -> Result<TlsParameters, MaintError> {
    let refused = |reason: String| {
        tracing::warn!("SMTP : {reason}");
        MaintError::BadRequest(reason)
    };
    let mut builder = TlsParameters::builder(host);
    if let Some(path) = std::env::var_os(SMTP_CA_ENV).filter(|v| !v.is_empty()) {
        // Un fichier demandé mais inutilisable arrête l'envoi au lieu d'être ignoré.
        let unreadable = || {
            refused(format!(
                "certificat d'autorité inutilisable ({SMTP_CA_ENV})"
            ))
        };
        let pem = std::fs::read(path).map_err(|_| unreadable())?;
        if !pem.windows(17).any(|w| w == b"BEGIN CERTIFICATE") {
            return Err(unreadable());
        }
        builder =
            builder.add_root_certificate(Certificate::from_pem(&pem).map_err(|_| unreadable())?);
    }
    builder
        .build()
        .map_err(|_| refused("configuration TLS impossible (nom du serveur, autorités)".into()))
}

pub async fn send_pending(pool: &SqlitePool, files: &FileStore) -> Result<(), MaintError> {
    let mut conn = pool.acquire().await?;
    // Un jeton expiré ne sert plus : son message n'attend pas un SMTP coupé ou en panne pour être
    // effacé.
    let expired = (chrono::Utc::now() - chrono::Duration::minutes(30))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    sqlx::query("UPDATE outbox_emails SET status='failed',body_text='',body_html='',last_error='Lien de réinitialisation expiré avant envoi' WHERE event='password_reset' AND status='pending' AND created_at<?")
        .bind(expired)
        .execute(&mut *conn)
        .await?;
    if raw(&mut conn, "smtp.enabled").await? != "true" {
        return Ok(());
    }
    let host = raw(&mut conn, "smtp.host").await?;
    let port = raw(&mut conn, "smtp.port")
        .await?
        .parse::<u16>()
        .unwrap_or(587);
    let security = raw(&mut conn, "smtp.security").await?;
    let mut builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&host)
        .port(port)
        .timeout(Some(std::time::Duration::from_secs(10)));
    if security != "none" {
        let tls = tls_parameters(host)?;
        builder = builder.tls(if security == "tls" {
            Tls::Wrapper(tls)
        } else {
            Tls::Required(tls)
        });
    }
    let username = raw(&mut conn, "smtp.username").await?;
    let enc = raw(&mut conn, "smtp.password_enc").await?;
    if !username.is_empty() {
        builder = builder.credentials(Credentials::new(
            username,
            if enc.is_empty() {
                String::new()
            } else {
                files.decrypt(&enc)?
            },
        ));
    }
    let transport = builder.build();
    let from = Mailbox::new(
        Some(raw(&mut conn, "smtp.from_name").await?),
        raw(&mut conn, "smtp.from_address")
            .await?
            .parse()
            .map_err(|_| MaintError::BadRequest("Expéditeur SMTP invalide".into()))?,
    );
    let rows:Vec<(String,String,String,String,String,i64)>=sqlx::query_as("SELECT id,to_address,subject,body_text,body_html,attempts FROM outbox_emails WHERE status='pending' AND next_attempt_at<=? ORDER BY created_at LIMIT 50").bind(store::now()).fetch_all(&mut *conn).await?;
    drop(conn);
    for (id, to, subject, text, html, attempts) in rows {
        let message = to.parse().ok().and_then(|to| {
            Message::builder()
                .from(from.clone())
                .to(Mailbox::new(None, to))
                .subject(subject)
                .multipart(MultiPart::alternative_plain_html(text, html))
                .ok()
        });
        let success = if let Some(message) = message {
            transport.send(message).await.is_ok()
        } else {
            false
        };
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let delay = [1, 5, 30, 120].get(attempts as usize).copied();
        let status = if success {
            "sent"
        } else if delay.is_some() {
            "pending"
        } else {
            "failed"
        };
        let next = (chrono::Utc::now() + chrono::Duration::minutes(delay.unwrap_or(120)))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        sqlx::query("UPDATE outbox_emails SET status=?,attempts=attempts+1,last_error=?,sent_at=?,next_attempt_at=? WHERE id=? AND status='pending'").bind(status).bind(if success{None}else{Some("Échec de l'envoi SMTP ; vérifiez la connexion et les paramètres")}).bind(if success{Some(store::now())}else{None}).bind(next).bind(&id).execute(&mut *tx).await?;
        // Le corps porte le jeton de réinitialisation en clair, alors que seule son empreinte
        // doit rester en base (et dans les sauvegardes) : effacé dès l'envoi terminé.
        sqlx::query("UPDATE outbox_emails SET body_text='',body_html='' WHERE id=? AND event='password_reset' AND status<>'pending'")
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }
    Ok(())
}
pub async fn digest(pool: &SqlitePool) -> Result<(), MaintError> {
    use chrono::Timelike;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if raw(&mut tx, "smtp.enabled").await? != "true" {
        return Ok(());
    }
    let now = chrono::Local::now();
    let hour = raw(&mut tx, "alerts.overdue_digest_hour")
        .await?
        .parse::<u32>()
        .unwrap_or(7);
    let today = now.date_naive().to_string();
    if now.hour() < hour || raw(&mut tx, "alerts.last_digest_date").await? == today {
        return Ok(());
    }
    let sites:Vec<String>=sqlx::query_scalar("SELECT DISTINCT p.site_id FROM maintenance_plans p LEFT JOIN equipment_counters c ON c.id=p.counter_id AND c.active=1 AND c.deleted_at IS NULL WHERE p.deleted_at IS NULL AND p.active=1 AND (p.next_due_date<? OR c.current_value>=p.next_due_counter)").bind(&today).fetch_all(&mut *tx).await?;
    let system = Actor::new("", None, Role::Admin, []);
    for site in sites {
        recipients(
            &mut tx,
            &system,
            &site,
            "maintenance_overdue",
            None,
            &today,
            "Des échéances de maintenance sont en retard",
            "/#/maintenance",
        )
        .await?;
    }
    put(&mut tx, "alerts.last_digest_date", &today).await?;
    tx.commit().await?;
    Ok(())
}
/// Phase 8 : échec d'une sauvegarde, signalé aux comptes qui ont `settings.edit`, une fois par
/// jour et par compte. Sans SMTP actif, `queue` n'écrit rien.
pub async fn backup_failed(pool: &SqlitePool, message: &str) -> Result<(), MaintError> {
    let mut conn = pool.acquire().await?;
    if raw(&mut conn, "smtp.enabled").await? != "true" {
        return Ok(());
    }
    let users: Vec<(String, String, Option<String>, String)> = sqlx::query_as(
        "SELECT id,role,site_id,email FROM users WHERE active=1 AND deleted_at IS NULL AND email IS NOT NULL",
    )
    .fetch_all(&mut *conn)
    .await?;
    let base = raw(&mut conn, "public_base_url").await?;
    let url = format!("{}/#/parametres", base.trim_end_matches('/'));
    let day = chrono::Local::now().date_naive();
    for (uid, role, site, email) in users {
        let can = role == Role::Admin.as_str()
            || sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM role_permissions WHERE role=? AND permission=?)",
            )
            .bind(&role)
            .bind(Permission::SettingsEdit.as_str())
            .fetch_one(&mut *conn)
            .await?;
        if can {
            queue(
                &mut conn,
                site.as_deref(),
                &email,
                "backup_failed",
                Some(&format!("backup_failed:{day}:{uid}")),
                "Échec de la sauvegarde d'Apex Maint",
                &format!("La dernière sauvegarde a échoué : {message}"),
                &url,
            )
            .await?;
        }
    }
    Ok(())
}

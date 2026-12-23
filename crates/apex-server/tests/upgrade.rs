//! Mise à niveau d'une base d'exploitation antérieure à la migration 0017.
//!
//! La base est construite avec les seules migrations 0001 à 0016, peuplée en SQL dans le schéma
//! d'alors, puis mise à niveau par le même chemin que le serveur au démarrage
//! (`apex_core::db::open`). On vérifie qu'aucune ancienne donnée n'est perdue ni altérée, puis
//! que les anciens OT restent lisibles, modifiables et clôturables avec le moteur actuel.

#[allow(dead_code)]
mod common;

use std::{collections::BTreeMap, path::Path, time::Duration};

use common::{
    free_port, request, request_with_headers, spawn_engine, write_config, ChildGuard, Response,
    Settings, TempDir, STARTUP_TIMEOUT,
};
use serde_json::{json, Value};
use sqlx::{
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    AssertSqlSafe, SqlitePool,
};

const DERNIERE_ANCIENNE_MIGRATION: i64 = 16;
const MOT_DE_PASSE: &str = "demo1234";

/// Tables dans lesquelles une migration peut légitimement ajouter des lignes.
const AJOUTS_PERMIS: [&str; 2] = ["app_settings", "role_permissions"];

// ============================================================================
// BASE ANCIENNE
// ============================================================================

const DONNEES: &str = r#"
INSERT INTO sites(id,name,created_at,updated_at) VALUES
 ('sa','Usine Nord','2026-01-05T08:00:00.000Z','2026-01-05T08:00:00.000Z'),
 ('sb','Usine Sud','2026-01-06T08:00:00.000Z','2026-01-06T08:00:00.000Z');

INSERT INTO users(id,site_id,username,display_name,role,password_hash,must_change_password,active,email,created_at,updated_at) VALUES
 ('admin',NULL,'admin','Administrateur','admin','@HASH@',0,1,'admin@exemple.test','2026-01-05T08:00:00.000Z','2026-01-05T08:00:00.000Z'),
 ('resp-a','sa','resp.a','Régine Aubert','responsable','@HASH@',0,1,'resp.a@exemple.test','2026-01-05T08:00:00.000Z','2026-01-05T08:00:00.000Z'),
 ('tech-a','sa','tech.a','Théo Arnaud','technicien','@HASH@',0,1,NULL,'2026-01-05T08:00:00.000Z','2026-01-05T08:00:00.000Z'),
 ('tech-a2','sa','tech.a2','Zoé Blanc','technicien','@HASH@',0,1,NULL,'2026-01-05T08:00:00.000Z','2026-01-05T08:00:00.000Z'),
 ('prod-a','sa','prod.a','Paul Roux','production','@HASH@',0,1,NULL,'2026-01-05T08:00:00.000Z','2026-01-05T08:00:00.000Z'),
 ('ancien','sa','ancien','Ancien salarié','technicien','@HASH@',0,0,NULL,'2026-01-05T08:00:00.000Z','2026-04-01T08:00:00.000Z'),
 ('resp-b','sb','resp.b','Rémi Bonnet','responsable','@HASH@',0,1,NULL,'2026-01-06T08:00:00.000Z','2026-01-06T08:00:00.000Z'),
 ('tech-b','sb','tech.b','Inès Caron','technicien','@HASH@',0,1,NULL,'2026-01-06T08:00:00.000Z','2026-01-06T08:00:00.000Z');

INSERT INTO production_lines(id,site_id,code,name,description,created_at,updated_at) VALUES
 ('la','sa','L1','Ligne emboutissage','Atelier 1','2026-01-10T08:00:00.000Z','2026-01-10T08:00:00.000Z'),
 ('lb','sb','L1','Ligne peinture',NULL,'2026-01-10T08:00:00.000Z','2026-01-10T08:00:00.000Z');

INSERT INTO equipments(id,site_id,code,name,production_line_id,parent_id,status,manufacturer,model,serial_number,commissioned_on,description,external_ref,created_at,updated_at) VALUES
 ('eq-a1','sa','PR-01','Presse 100 t','la',NULL,'operational','Schuler','P100','SN-001','2019-05-02','Presse principale','SUP-PR01','2026-01-10T09:00:00.000Z','2026-01-10T09:00:00.000Z'),
 ('eq-a2','sa','PR-01-H','Groupe hydraulique','la','eq-a1','degraded',NULL,NULL,NULL,NULL,NULL,NULL,'2026-01-10T09:00:00.000Z','2026-08-01T09:00:00.000Z'),
 ('eq-b1','sb','CAB-01','Cabine de peinture','lb',NULL,'operational',NULL,NULL,NULL,NULL,NULL,NULL,'2026-01-10T09:00:00.000Z','2026-01-10T09:00:00.000Z');

INSERT INTO locations(id,site_id,code,name,kind,parent_id,created_at,updated_at) VALUES
 ('mag-a','sa','MAG','Magasin','magasin',NULL,'2026-01-11T08:00:00.000Z','2026-01-11T08:00:00.000Z'),
 ('bac-a','sa','BAC-1','Bac 1','bac','mag-a','2026-01-11T08:00:00.000Z','2026-01-11T08:00:00.000Z'),
 ('mag-b','sb','MAG','Magasin','magasin',NULL,'2026-01-11T08:00:00.000Z','2026-01-11T08:00:00.000Z');

INSERT INTO suppliers(id,site_id,name,email,created_at,updated_at) VALUES
 ('four-a','sa','Hydro Service','contact@exemple.test','2026-01-11T08:00:00.000Z','2026-01-11T08:00:00.000Z');

INSERT INTO parts(id,site_id,reference,name,category,unit,unit_price_cents,supplier_id,alert_threshold,created_at,updated_at) VALUES
 ('p-joint','sa','JT-40','Joint 40 mm','Étanchéité','piece',1500,'four-a',3,'2026-01-12T08:00:00.000Z','2026-01-12T08:00:00.000Z'),
 ('p-filtre','sb','FL-9','Filtre cabine',NULL,'piece',800,NULL,NULL,'2026-01-12T08:00:00.000Z','2026-01-12T08:00:00.000Z');

INSERT INTO stock(id,site_id,part_id,location_id,quantity,updated_at) VALUES
 ('st-a','sa','p-joint','bac-a',10,'2026-07-02T10:00:00.000Z'),
 ('st-b','sb','p-filtre','mag-b',4,'2026-02-01T10:00:00.000Z');

INSERT INTO equipment_parts(equipment_id,part_id,quantity_recommended,notes) VALUES ('eq-a1','p-joint',2,'Jeu de rechange');

INSERT INTO equipment_counters(id,site_id,equipment_id,name,unit,current_value,last_reading_at,external_ref,created_at,updated_at) VALUES
 ('cpt-b','sb','eq-b1','Heures','h',1200,'2026-06-01T08:00:00.000Z','CPT-B','2026-01-12T08:00:00.000Z','2026-06-01T08:00:00.000Z');

INSERT INTO counter_readings(id,site_id,counter_id,value,read_at,source,recorded_by_id,note,created_at,updated_at) VALUES
 ('rel-b','sb','cpt-b',1200,'2026-06-01T08:00:00.000Z','manual','tech-b','Relevé mensuel','2026-06-01T08:00:00.000Z','2026-06-01T08:00:00.000Z');

INSERT INTO maintenance_plans(id,site_id,code,title,equipment_id,description,instructions,priority,frequency,interval_days,counter_id,counter_interval,anchor_date,next_due_date,anchor_counter,next_due_counter,lead_days,auto_generate,estimated_minutes,default_technician_id,created_at,updated_at) VALUES
 ('pl-int','sa','GAM-01','Graissage presse','eq-a1','Graissage','Suivre la notice','high','interval_days',30,NULL,NULL,'2026-07-01','2026-08-30',NULL,NULL,7,0,45,'tech-a','2026-01-13T08:00:00.000Z','2026-08-01T08:00:00.000Z'),
 ('pl-mois','sa','GAM-02','Contrôle mensuel','eq-a1',NULL,'Contrôler les fuites','medium','monthly',NULL,NULL,NULL,'2026-03-01','2026-04-01',NULL,NULL,7,0,NULL,NULL,'2026-01-13T08:00:00.000Z','2026-03-01T12:00:00.000Z'),
 ('pl-auto','sa','GAM-03','Vidange automatique','eq-a2',NULL,NULL,'medium','interval_days',90,NULL,NULL,'2026-06-01','2026-06-01',NULL,NULL,7,1,NULL,NULL,'2026-01-13T08:00:00.000Z','2026-01-13T08:00:00.000Z'),
 ('pl-cpt','sb','GAM-01','Révision 500 h','eq-b1',NULL,NULL,'low','counter',NULL,'cpt-b',500,NULL,NULL,500,1500,7,0,NULL,NULL,'2026-01-13T08:00:00.000Z','2026-06-01T08:00:00.000Z');

INSERT INTO maintenance_occurrences(id,site_id,plan_id,due_date,due_counter,status,generated_at,closed_at,generation,skip_reason,created_at,updated_at) VALUES
 ('occ-done','sa','pl-mois','2026-03-01',NULL,'done','2026-02-22T08:00:00.000Z','2026-03-01T11:00:00.000Z','manual',NULL,'2026-02-22T08:00:00.000Z','2026-03-01T11:00:00.000Z'),
 ('occ-gen','sa','pl-int','2026-08-30',NULL,'generated','2026-08-23T08:00:00.000Z',NULL,'auto',NULL,'2026-08-23T08:00:00.000Z','2026-08-23T08:00:00.000Z'),
 ('occ-skip','sb','pl-cpt',NULL,1000,'skipped',NULL,'2026-05-01T08:00:00.000Z',NULL,'Cabine à l''arrêt','2026-05-01T08:00:00.000Z','2026-05-01T08:00:00.000Z');

INSERT INTO interventions(id,site_id,code,title,description,type,priority,status,machine_state,equipment_id,parent_id,reported_by_id,reported_at,started_at,completed_at,duration_minutes,solution_report,cancelled_at,cancelled_by_id,cancel_reason,maintenance_occurrence_id,created_at,updated_at,deleted_at) VALUES
 ('i-open','sa','INT-2026-0001','Fuite d''huile','Flaque sous la presse','corrective','high','open','FONCTIONNEL','eq-a1',NULL,'prod-a','2026-08-01T08:00:00.000Z',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,'2026-08-01T08:00:00.000Z','2026-08-01T08:00:00.000Z',NULL),
 ('i-cours','sa','INT-2026-0002','Pression instable',NULL,'corrective','critical','in_progress','DEGRADE','eq-a2',NULL,'resp-a','2026-08-01T09:00:00.000Z','2026-08-01T10:00:00.000Z',NULL,NULL,NULL,NULL,NULL,NULL,NULL,'2026-08-01T09:00:00.000Z','2026-08-01T10:00:00.000Z',NULL),
 ('i-sous','sa','INT-2026-0003','Remplacer le flexible',NULL,'corrective','medium','open','FONCTIONNEL','eq-a2','i-cours','tech-a','2026-08-01T11:00:00.000Z',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,'2026-08-01T11:00:00.000Z','2026-08-01T11:00:00.000Z',NULL),
 ('i-clos','sa','INT-2026-0004','Joint usé','Remplacement','corrective','medium','completed','ARRET','eq-a1',NULL,'prod-a','2026-07-02T07:00:00.000Z','2026-07-02T08:00:00.000Z','2026-07-02T10:00:00.000Z',120,'Joint remplacé, essais corrects',NULL,NULL,NULL,NULL,'2026-07-02T07:00:00.000Z','2026-07-02T10:00:00.000Z',NULL),
 ('i-clos-prev','sa','INT-2026-0005','Contrôle mensuel',NULL,'preventive','medium','completed','FONCTIONNEL','eq-a1',NULL,'resp-a','2026-02-22T08:00:00.000Z','2026-03-01T10:00:00.000Z','2026-03-01T11:00:00.000Z',60,'Aucune fuite',NULL,NULL,NULL,'occ-done','2026-02-22T08:00:00.000Z','2026-03-01T11:00:00.000Z',NULL),
 ('i-annule','sa','INT-2026-0006','Bruit anormal',NULL,'corrective','low','cancelled','FONCTIONNEL','eq-a1',NULL,'prod-a','2026-04-02T08:00:00.000Z',NULL,NULL,NULL,NULL,'2026-04-02T09:00:00.000Z','resp-a','Doublon',NULL,'2026-04-02T08:00:00.000Z','2026-04-02T09:00:00.000Z',NULL),
 ('i-apost','sa','INT-2026-0007','Réarmement',NULL,'a_posteriori','medium','completed','ARRET','eq-a1',NULL,'tech-a','2026-05-03T08:00:00.000Z','2026-05-03T08:00:00.000Z','2026-05-03T08:20:00.000Z',20,'Disjoncteur réarmé',NULL,NULL,NULL,NULL,'2026-05-03T08:00:00.000Z','2026-05-03T08:20:00.000Z',NULL),
 ('i-hors','sa','INT-2026-0008','Éclairage atelier',NULL,'hors_equipement','low','open','FONCTIONNEL',NULL,NULL,'prod-a','2026-08-04T08:00:00.000Z',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,'2026-08-04T08:00:00.000Z','2026-08-04T08:00:00.000Z',NULL),
 ('i-prev','sa','INT-2026-0009','Graissage presse','Suivre la notice','preventive','high','open','FONCTIONNEL','eq-a1',NULL,'resp-a','2026-08-23T08:00:00.000Z',NULL,NULL,NULL,NULL,NULL,NULL,NULL,'occ-gen','2026-08-23T08:00:00.000Z','2026-08-23T08:00:00.000Z',NULL),
 ('i-suppr','sa','INT-2026-0010','Saisie erronée',NULL,'corrective','low','open','FONCTIONNEL','eq-a1',NULL,'prod-a','2026-08-05T08:00:00.000Z',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,'2026-08-05T08:00:00.000Z','2026-08-05T09:00:00.000Z','2026-08-05T09:00:00.000Z'),
 ('i-b-open','sb','INT-2026-0001','Buse bouchée',NULL,'corrective','medium','open','FONCTIONNEL','eq-b1',NULL,'resp-b','2026-08-06T08:00:00.000Z',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,'2026-08-06T08:00:00.000Z','2026-08-06T08:00:00.000Z',NULL),
 ('i-b-clos','sb','INT-2026-0002','Filtre colmaté',NULL,'corrective','medium','completed','FONCTIONNEL','eq-b1',NULL,'resp-b','2026-06-06T08:00:00.000Z','2026-06-06T09:00:00.000Z','2026-06-06T09:30:00.000Z',30,'Filtre changé',NULL,NULL,NULL,NULL,'2026-06-06T08:00:00.000Z','2026-06-06T09:30:00.000Z',NULL);

UPDATE maintenance_occurrences SET intervention_id='i-clos-prev' WHERE id='occ-done';
UPDATE maintenance_occurrences SET intervention_id='i-prev' WHERE id='occ-gen';

INSERT INTO intervention_technicians(intervention_id,user_id,is_lead,assigned_at,duration_minutes) VALUES
 ('i-cours','tech-a',1,'2026-08-01T10:00:00.000Z',NULL),
 ('i-clos','tech-a',1,'2026-07-02T08:00:00.000Z',90),
 ('i-clos','tech-a2',0,'2026-07-02T08:00:00.000Z',30),
 ('i-clos-prev','tech-a',1,'2026-03-01T10:00:00.000Z',60),
 ('i-apost','tech-a',1,'2026-05-03T08:00:00.000Z',20),
 ('i-b-clos','tech-b',1,'2026-06-06T09:00:00.000Z',30);

INSERT INTO stock_movements(id,site_id,part_id,movement_type,quantity,from_location_id,to_location_id,intervention_id,user_id,unit_price_cents,reason,created_at) VALUES
 ('mv-in','sa','p-joint','in',12,NULL,'bac-a',NULL,'resp-a',1500,'Réception','2026-06-01T08:00:00.000Z'),
 ('mv-out','sa','p-joint','out',2,'bac-a',NULL,'i-clos','tech-a',1500,NULL,'2026-07-02T09:00:00.000Z');

INSERT INTO intervention_parts(id,site_id,intervention_id,part_id,location_id,quantity,unit_price_cents,movement_id,created_at) VALUES
 ('ip-1','sa','i-clos','p-joint','bac-a',2,1500,'mv-out','2026-07-02T09:00:00.000Z');

INSERT INTO stock_reservations(id,site_id,intervention_id,part_id,location_id,quantity,status,prepared_by_id,prepared_at,created_at,updated_at) VALUES
 ('res-1','sa','i-cours','p-joint','bac-a',1,'prepared','resp-a','2026-08-01T10:00:00.000Z','2026-08-01T10:00:00.000Z','2026-08-01T10:00:00.000Z');

INSERT INTO audit_log(id,site_id,user_id,action,entity,entity_id,before_json,after_json,ip,created_at) VALUES
 ('au-1','sa','tech-a','complete','intervention','i-clos',NULL,'{"status":"completed"}','127.0.0.1','2026-07-02T10:00:00.000Z');

INSERT INTO idempotency_keys(key,user_id,site_id,route,response_code,response_body,created_at,request_hash) VALUES
 ('0190b000-0000-7000-8000-000000000001','tech-a','sa','POST /interventions/i-clos/complete',200,'{}','2026-07-02T10:00:00.000Z',NULL);
"#;

async fn connexion(base: &Path, creation: bool) -> SqlitePool {
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(base)
                .create_if_missing(creation)
                .foreign_keys(true)
                .busy_timeout(Duration::from_secs(5)),
        )
        .await
        .expect("ouverture directe de la base")
}

/// Base au schéma 0016, construite avec les migrations embarquées dans le moteur.
async fn creer_base_ancienne(base: &Path) {
    std::fs::create_dir_all(base.parent().expect("dossier de la base")).expect("dossier data");
    let pool = connexion(base, true).await;
    let mut anciennes = sqlx::migrate!("../apex-core/migrations");
    anciennes.migrations = apex_core::db::MIGRATOR
        .iter()
        .filter(|m| m.version <= DERNIERE_ANCIENNE_MIGRATION)
        .cloned()
        .collect::<Vec<_>>()
        .into();
    anciennes.run(&pool).await.expect("migrations 0001 à 0016");

    assert_eq!(
        version_schema(&pool).await,
        DERNIERE_ANCIENNE_MIGRATION,
        "la base de départ doit s'arrêter à 0016"
    );
    let zones: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_master WHERE name='zones'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(zones, 0, "le schéma de départ ne connaît pas les zones");

    let empreinte = apex_core::domain::password::hash_password(MOT_DE_PASSE).expect("hachage");
    sqlx::raw_sql(AssertSqlSafe(DONNEES.replace("@HASH@", &empreinte)))
        .execute(&pool)
        .await
        .expect("peuplement au schéma 0016");
    pool.close().await;
}

async fn version_schema(pool: &SqlitePool) -> i64 {
    sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success")
        .fetch_one(pool)
        .await
        .expect("version du schéma")
}

/// Colonnes de chaque table métier.
async fn colonnes(pool: &SqlitePool) -> BTreeMap<String, Vec<String>> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name<>'_sqlx_migrations' ORDER BY name",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let mut resultat = BTreeMap::new();
    for table in tables {
        let noms: Vec<String> =
            sqlx::query_scalar("SELECT name FROM pragma_table_info(?) ORDER BY cid")
                .bind(&table)
                .fetch_all(pool)
                .await
                .unwrap();
        resultat.insert(table, noms);
    }
    resultat
}

/// Lignes d'une table restreintes aux colonnes données ; `quote` conserve type et valeur exacts.
async fn lignes(pool: &SqlitePool, table: &str, noms: &[String]) -> Vec<String> {
    let liste = noms
        .iter()
        .map(|c| format!("quote(\"{c}\")"))
        .collect::<Vec<_>>()
        .join(",");
    sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT json_array({liste}) AS ligne FROM \"{table}\" ORDER BY ligne"
    )))
    .fetch_all(pool)
    .await
    .unwrap_or_else(|e| panic!("lecture de {table} : {e}"))
}

async fn verifier_integrite(pool: &SqlitePool) {
    let integrite: Vec<String> = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_all(pool)
        .await
        .unwrap();
    assert_eq!(integrite, ["ok"], "integrity_check");
    let orphelines = sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(pool)
        .await
        .unwrap();
    assert!(
        orphelines.is_empty(),
        "foreign_key_check : {} violation(s)",
        orphelines.len()
    );
}

/// Met à niveau par le chemin du serveur et compare toutes les anciennes colonnes.
async fn mettre_a_niveau(base: &Path) {
    let pool = connexion(base, false).await;
    let schema = colonnes(&pool).await;
    let mut avant = BTreeMap::new();
    for (table, noms) in &schema {
        avant.insert(table.clone(), lignes(&pool, table, noms).await);
    }
    pool.close().await;
    for table in [
        "sites",
        "users",
        "equipments",
        "interventions",
        "intervention_technicians",
        "intervention_parts",
        "maintenance_plans",
        "maintenance_occurrences",
        "stock",
    ] {
        assert!(!avant[table].is_empty(), "{table} doit être peuplée");
    }

    let pool = apex_core::db::open(Some(base))
        .await
        .expect("mise à niveau par le chemin du serveur");
    assert_eq!(version_schema(&pool).await, apex_core::db::schema_version());
    let apres_schema = colonnes(&pool).await;
    for (table, noms) in &schema {
        let actuelles = apres_schema
            .get(table)
            .unwrap_or_else(|| panic!("table {table} disparue"));
        for colonne in noms {
            assert!(
                actuelles.contains(colonne),
                "colonne {table}.{colonne} disparue"
            );
        }
        let apres = lignes(&pool, table, noms).await;
        if AJOUTS_PERMIS.contains(&table.as_str()) {
            for ligne in &avant[table] {
                assert!(apres.contains(ligne), "{table} : ligne altérée {ligne}");
            }
        } else {
            assert_eq!(
                avant[table], apres,
                "table {table} modifiée par la mise à niveau"
            );
        }
    }

    // Valeurs par défaut des nouvelles colonnes.
    for (requete, libelle) in [
        ("SELECT count(*) FROM interventions WHERE approval<>'approved' OR planned_start IS NOT NULL OR planned_minutes IS NOT NULL OR symptom IS NOT NULL OR cause IS NOT NULL OR remedy IS NOT NULL OR failure_cause_id IS NOT NULL", "interventions"),
        ("SELECT count(*) FROM equipments WHERE criticality<>'medium'", "equipments.criticality"),
        ("SELECT count(*) FROM production_lines WHERE zone_id IS NOT NULL", "production_lines.zone_id"),
        ("SELECT count(*) FROM users WHERE hourly_rate_cents IS NOT NULL", "users.hourly_rate_cents"),
        ("SELECT count(*) FROM intervention_technicians WHERE hourly_rate_cents IS NOT NULL", "taux des temps historiques"),
        ("SELECT count(*) FROM intervention_checklist", "aucune gamme inventée"),
    ] {
        let n: i64 = sqlx::query_scalar(requete).fetch_one(&pool).await.unwrap();
        assert_eq!(n, 0, "{libelle}");
    }
    verifier_integrite(&pool).await;

    // Un second démarrage ne change rien.
    apex_core::db::migrate(&pool)
        .await
        .expect("migrations rejouées");
    apex_core::db::close(&pool).await;
}

// ============================================================================
// MOTEUR SUR LA BASE MISE À NIVEAU
// ============================================================================

struct Moteur {
    port: u16,
    // L'ordre compte : le processus est arrêté avant la suppression du dossier.
    processus: ChildGuard,
    dossier: TempDir,
}

impl Moteur {
    fn appel(&self, methode: &str, chemin: &str, cookie: &str, corps: Option<&Value>) -> Response {
        request_with_headers(
            self.port,
            methode,
            chemin,
            None,
            corps,
            &[("Cookie", cookie)],
        )
        .unwrap_or_else(|e| panic!("{methode} {chemin} : {e}\n{}", self.journaux()))
    }

    fn attendu(
        &self,
        statut: u16,
        methode: &str,
        chemin: &str,
        cookie: &str,
        corps: Option<Value>,
    ) -> Response {
        let r = self.appel(methode, chemin, cookie, corps.as_ref());
        assert_eq!(r.status, statut, "{methode} {chemin} : {}", r.text());
        r
    }

    fn lire(&self, chemin: &str, cookie: &str) -> Value {
        self.attendu(200, "GET", chemin, cookie, None).json()
    }

    fn connecter(&self, nom: &str) -> String {
        let r = self.attendu(
            200,
            "POST",
            "/api/auth/login",
            "",
            Some(json!({"username": nom, "password": MOT_DE_PASSE})),
        );
        let cookie = r.header("set-cookie").expect("cookie de connexion");
        cookie.split(';').next().unwrap().to_owned()
    }

    fn journaux(&self) -> String {
        format!(
            "--- stdout ---\n{}\n--- stderr ---\n{}",
            common::read_text(&self.dossier.path.join("engine.stdout.log")),
            common::read_text(&self.dossier.path.join("engine.stderr.log")),
        )
    }

    fn demarrer(dossier: TempDir, config: &Path, port: u16) -> Self {
        let processus = ChildGuard(Some(spawn_engine(&dossier.path, config, "engine")));
        let mut moteur = Self {
            port,
            processus,
            dossier,
        };
        let limite = std::time::Instant::now() + STARTUP_TIMEOUT;
        loop {
            if let Ok(Some(statut)) = moteur.processus.get().try_wait() {
                panic!("arrêt au démarrage ({statut})\n{}", moteur.journaux());
            }
            if request(port, "GET", "/api/health", None, None).is_ok_and(|r| r.status == 200) {
                return moteur;
            }
            assert!(
                std::time::Instant::now() < limite,
                "pas de réponse\n{}",
                moteur.journaux()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Prise en charge (si besoin), saisie du temps et clôture avec compte rendu.
fn cloturer(m: &Moteur, cookie: &str, id: &str, technicien: &str) -> Value {
    let url = format!("/api/interventions/{id}");
    let ot = m.lire(&url, cookie);
    if ot["status"] == "open" {
        m.attendu(
            200,
            "POST",
            &format!("{url}/take"),
            cookie,
            Some(json!({"technician_ids": [technicien]})),
        );
    } else {
        let affecte = ot["technicians"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["user_id"] == technicien);
        if !affecte {
            m.attendu(
                200,
                "POST",
                &format!("{url}/technicians"),
                cookie,
                Some(json!({"user_id": technicien})),
            );
        }
    }
    m.attendu(
        200,
        "PUT",
        &format!("{url}/technicians/{technicien}/time"),
        cookie,
        Some(json!({"duration_minutes": 30})),
    );
    let compte_rendu = format!("Clôture après mise à niveau de {id}");
    m.attendu(
        200,
        "POST",
        &format!("{url}/complete"),
        cookie,
        Some(json!({
            "solution_report": compte_rendu,
            "symptom": "Symptôme saisi",
            "cause": "Cause saisie",
            "remedy": "Remède saisi"
        })),
    );
    let fini = m.lire(&url, cookie);
    assert_eq!(fini["status"], "completed", "{id}");
    assert_eq!(fini["solution_report"], compte_rendu.as_str(), "{id}");
    assert_eq!(fini["symptom"], "Symptôme saisi", "{id}");
    assert_eq!(fini["cause"], "Cause saisie", "{id}");
    assert_eq!(fini["remedy"], "Remède saisi", "{id}");
    // 30 min à 60,00 € de l'heure, taux figé à la saisie postérieure à la mise à niveau.
    assert_eq!(fini["labor_cost_cents"], 3000, "{id}");
    fini
}

#[test]
fn base_anterieure_a_0017_mise_a_niveau_sans_perte() {
    let dossier = TempDir::new("upgrade-0017");
    let mut reglages = Settings::new();
    reglages.port = free_port();
    let port = reglages.port;
    let config = write_config(&dossier.path, &reglages.render());
    let effective = apex_config::store::load(&config).expect("configuration d'essai");
    let base = apex_config::Layout::for_config_file(&config).database_file(&effective.config);
    assert!(
        base.starts_with(&dossier.path),
        "base hors du dossier temporaire"
    );

    let execution = tokio::runtime::Runtime::new().expect("runtime");
    execution.block_on(async {
        creer_base_ancienne(&base).await;
        mettre_a_niveau(&base).await;
    });

    let m = Moteur::demarrer(dossier, &config, port);
    let admin = m.connecter("admin");
    let resp = m.connecter("resp.a");
    let tech = m.connecter("tech.a");
    let resp_b = m.connecter("resp.b");
    m.connecter("prod.a");
    m.connecter("tech.b");

    // --- Lecture de tous les anciens OT ----------------------------------------------------
    let anciens = [
        ("i-open", "INT-2026-0001", "open"),
        ("i-cours", "INT-2026-0002", "in_progress"),
        ("i-sous", "INT-2026-0003", "open"),
        ("i-clos", "INT-2026-0004", "completed"),
        ("i-clos-prev", "INT-2026-0005", "completed"),
        ("i-annule", "INT-2026-0006", "cancelled"),
        ("i-apost", "INT-2026-0007", "completed"),
        ("i-hors", "INT-2026-0008", "open"),
        ("i-prev", "INT-2026-0009", "open"),
        ("i-b-open", "INT-2026-0001", "open"),
        ("i-b-clos", "INT-2026-0002", "completed"),
    ];
    for (id, code, statut) in anciens {
        let ot = m.lire(&format!("/api/interventions/{id}"), &admin);
        assert_eq!(ot["code"], code, "{id}");
        assert_eq!(ot["status"], statut, "{id}");
        assert_eq!(ot["approval"], "approved", "{id}");
        for champ in [
            "planned_start",
            "planned_minutes",
            "symptom",
            "cause",
            "remedy",
            "failure_cause_id",
            "failure_cause_label",
        ] {
            assert!(ot[champ].is_null(), "{id}.{champ} : {}", ot[champ]);
        }
        assert_eq!(ot["checklist"], json!([]), "{id}");
        assert_eq!(ot["labor_cost_cents"], 0, "{id}");
        let pieces = if id == "i-clos" { 3000 } else { 0 };
        assert_eq!(ot["parts_cost_cents"], pieces, "{id}");
    }
    m.attendu(404, "GET", "/api/interventions/i-suppr", &admin, None);
    let liste = m.lire("/api/interventions?limit=100", &admin);
    // La liste peut déjà contenir l'OT généré au démarrage par le plan automatique.
    let listes: Vec<&str> = liste["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|ot| ot["id"].as_str())
        .collect();
    for (id, _, _) in anciens {
        assert!(listes.contains(&id), "{id} absent de la liste");
    }
    assert!(!listes.contains(&"i-suppr"));
    let clos = m.lire("/api/interventions/i-clos", &resp);
    assert_eq!(clos["technicians"].as_array().unwrap().len(), 2);
    let parent = m.lire("/api/interventions/i-cours", &resp);
    assert_eq!(parent["sub_interventions_count"], 1);
    let preventif = m.lire("/api/interventions/i-prev", &resp);
    assert_eq!(preventif["maintenance_plan"]["id"], "pl-int");

    // --- Référentiel, rapports, exports, instantané hors ligne sur les anciennes données ----
    let equipement = m.lire("/api/equipments/eq-a1", &resp);
    assert_eq!(equipement["criticality"], "medium");
    for chemin in [
        "/api/equipments",
        "/api/production-lines",
        "/api/parts",
        "/api/stock",
        "/api/zones",
        "/api/failure-causes",
        "/api/maintenance/plans",
        "/api/maintenance/plans/pl-mois/occurrences",
        "/api/maintenance/plans/pl-mois/operations",
        "/api/dashboard",
    ] {
        m.attendu(200, "GET", chemin, &resp, None);
    }
    let periode = "from=2026-01-01&to=2026-12-31";
    for rapport in [
        "activity",
        "reliability",
        "preventive",
        "costs",
        "stock",
        "kpi",
    ] {
        let r = m.lire(&format!("/api/reports/{rapport}?{periode}"), &resp);
        assert_eq!(r["report"], rapport);
    }
    let couts = m.lire(&format!("/api/reports/costs?{periode}"), &resp);
    assert!(
        couts["data"].to_string().contains("3000"),
        "coût des pièces historiques : {couts}"
    );
    let export = m.attendu(
        200,
        "GET",
        "/api/exports/interventions?format=csv",
        &resp,
        None,
    );
    let csv = export.text();
    for code in ["INT-2026-0001", "INT-2026-0004", "INT-2026-0009"] {
        assert!(csv.contains(code), "export sans {code}");
    }
    m.attendu(
        200,
        "GET",
        &format!("/api/reports/costs/export?format=csv&{periode}"),
        &resp,
        None,
    );
    let pdf = m.attendu(200, "GET", "/api/interventions/i-clos/pdf", &resp, None);
    assert!(pdf.body.starts_with(b"%PDF"), "fiche PDF d'un ancien OT");

    let instantane = m.lire("/api/offline/snapshot", &admin);
    let ids = instantane["intervention_ids"].to_string();
    for id in [
        "i-open", "i-cours", "i-sous", "i-hors", "i-prev", "i-b-open",
    ] {
        assert!(
            ids.contains(&format!("\"{id}\"")),
            "instantané sans {id} : {ids}"
        );
    }
    assert_eq!(instantane["equipments"].as_array().unwrap().len(), 3);
    let instantane_tech = m.lire("/api/offline/snapshot", &tech);
    assert!(instantane_tech["intervention_ids"]
        .to_string()
        .contains("\"i-cours\""));

    // --- Modification et clôture des anciens OT --------------------------------------------
    m.attendu(
        200,
        "PUT",
        "/api/settings/labor",
        &admin,
        Some(json!({"hourly_rate_cents": 6000})),
    );
    for id in ["i-open", "i-cours", "i-sous", "i-hors", "i-prev"] {
        let url = format!("/api/interventions/{id}");
        m.attendu(
            200,
            "PATCH",
            &url,
            &resp,
            Some(json!({"symptom": "Constat ajouté", "planned_minutes": 60})),
        );
        let ot = m.lire(&url, &resp);
        assert_eq!(ot["symptom"], "Constat ajouté", "{id}");
        assert_eq!(ot["planned_minutes"], 60, "{id}");
    }
    // Sortie de pièce sur un ancien OT.
    m.attendu(
        201,
        "POST",
        "/api/interventions/i-open/parts",
        &resp,
        Some(json!({"part_id": "p-joint", "location_id": "bac-a", "quantity": 1})),
    );

    // Le technicien traite lui-même son ancien OT en cours (sous-OT clos d'abord).
    cloturer(&m, &resp, "i-sous", "tech-a");
    cloturer(&m, &tech, "i-cours", "tech-a");
    let ot = cloturer(&m, &resp, "i-open", "tech-a");
    assert_eq!(ot["parts_cost_cents"], 1500);
    cloturer(&m, &resp, "i-hors", "tech-a");
    cloturer(&m, &resp_b, "i-b-open", "tech-b");
    cloturer(&m, &resp, "i-prev", "tech-a");
    let plan = m.lire("/api/maintenance/plans/pl-int", &resp);
    assert!(plan["open_occurrence"].is_null(), "{plan}");
    assert_ne!(plan["next_due_date"], "2026-08-30", "échéance non avancée");
    let echeances = m
        .lire("/api/maintenance/plans/pl-int/occurrences", &resp)
        .to_string();
    assert!(echeances.contains("\"done\""), "{echeances}");

    // Anciens OT clos ou annulés : réouverture, modification puis nouvelle clôture.
    for (cookie, id, technicien) in [
        (&resp, "i-clos", "tech-a"),
        (&resp, "i-annule", "tech-a"),
        (&resp, "i-apost", "tech-a"),
        (&resp_b, "i-b-clos", "tech-b"),
    ] {
        let url = format!("/api/interventions/{id}");
        m.attendu(
            200,
            "POST",
            &format!("{url}/reopen"),
            cookie,
            Some(json!({"reason": "Complément après mise à niveau"})),
        );
        m.attendu(
            200,
            "PATCH",
            &url,
            cookie,
            Some(json!({"description": "Complétée après mise à niveau"})),
        );
        cloturer(&m, cookie, id, technicien);
    }
    // Règle métier actuelle : un préventif clos ne se rouvre pas, mais reste lisible.
    m.attendu(
        409,
        "POST",
        "/api/interventions/i-clos-prev/reopen",
        &resp,
        Some(json!({"reason": "Essai"})),
    );
    let prev = m.lire("/api/interventions/i-clos-prev", &resp);
    assert_eq!(prev["solution_report"], "Aucune fuite");

    // --- Les anciens plans génèrent toujours des OT ----------------------------------------
    // Génération automatique au démarrage du moteur.
    let limite = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let plan = m.lire("/api/maintenance/plans/pl-auto", &resp);
        if !plan["open_occurrence"].is_null() {
            break;
        }
        assert!(
            std::time::Instant::now() < limite,
            "pas de génération automatique : {plan}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    // Ancien plan complété d'une gamme, puis généré à la demande.
    m.attendu(
        200,
        "PUT",
        "/api/maintenance/plans/pl-mois/operations",
        &resp,
        Some(json!({"operations": [
            {"label": "Contrôler les flexibles", "required": true},
            {"label": "Nettoyer le bac", "required": false}
        ]})),
    );
    let genere = m
        .attendu(
            201,
            "POST",
            "/api/maintenance/plans/pl-mois/generate",
            &resp,
            None,
        )
        .json();
    let nouveau = genere["intervention"]["id"].as_str().unwrap().to_owned();
    let url = format!("/api/interventions/{nouveau}");
    let ot = m.lire(&url, &resp);
    assert_eq!(ot["type"], "preventive");
    let code = ot["code"].as_str().unwrap();
    assert!(
        anciens.iter().all(|(_, ancien, _)| *ancien != code),
        "code réutilisé : {code}"
    );
    let gamme = ot["checklist"].as_array().unwrap();
    assert_eq!(gamme.len(), 2, "{ot}");
    m.attendu(
        200,
        "POST",
        &format!("{url}/take"),
        &resp,
        Some(json!({"technician_ids": ["tech-a"]})),
    );
    m.attendu(
        200,
        "PUT",
        &format!("{url}/technicians/tech-a/time"),
        &resp,
        Some(json!({"duration_minutes": 30})),
    );
    m.attendu(
        409,
        "POST",
        &format!("{url}/complete"),
        &resp,
        Some(json!({"solution_report": "Trop tôt"})),
    );
    let obligatoire = gamme[0]["id"].as_str().unwrap();
    m.attendu(
        200,
        "PUT",
        &format!("{url}/checklist/{obligatoire}"),
        &resp,
        Some(json!({"done": true})),
    );
    cloturer(&m, &resp, &nouveau, "tech-a");
    // Ancien plan à compteur du second site.
    let genere_b = m
        .attendu(
            201,
            "POST",
            "/api/maintenance/plans/pl-cpt/generate",
            &resp_b,
            None,
        )
        .json();
    let nouveau_b = genere_b["intervention"]["id"].as_str().unwrap().to_owned();
    cloturer(&m, &resp_b, &nouveau_b, "tech-b");

    // Les rapports restent calculables sur le mélange d'anciennes et de nouvelles données.
    for rapport in [
        "activity",
        "reliability",
        "preventive",
        "costs",
        "stock",
        "kpi",
    ] {
        m.attendu(200, "GET", &format!("/api/reports/{rapport}"), &resp, None);
    }

    let Moteur {
        mut processus,
        dossier,
        ..
    } = m;
    processus.kill();
    execution.block_on(async {
        let pool = connexion(&base, false).await;
        verifier_integrite(&pool).await;
        pool.close().await;
    });
    drop(dossier);
}

// ============================================================================
// BASE CRÉÉE PAR SQLX 0.8
// ============================================================================

/// Table de suivi telle que sqlx 0.8 la créait.
const SUIVI_SQLX_08: &str = "CREATE TABLE _sqlx_migrations (
    version BIGINT PRIMARY KEY,
    description TEXT NOT NULL,
    installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    success BOOLEAN NOT NULL,
    checksum BLOB NOT NULL,
    execution_time BIGINT NOT NULL
)";

/// Sommes de contrôle enregistrées par un moteur construit avec sqlx 0.8 (SHA-384 du SQL).
/// Elles ne doivent jamais changer : une base existante refuserait de s'ouvrir.
const SOMMES_SQLX_08: [(i64, &str); 19] = [
    (1, "593a0f41e9fbb6d7b3266709a105d8b89654cb9b3d046d9acb455c7cd11b336f166e2f5bee7cfb33744d1db1de133e89"),
    (2, "a02d578912df28d372a3c1ce76e052145753a466da8b0e66a137773d25e3605bbe8f65a5f628454cb61ad79e41f77914"),
    (3, "6734797497a339ed50dbaf9a8e7f565721d8a537374b5d4053a5ce362e92ddfb4a482d09225c871b92a8c6a0b731556e"),
    (4, "eaee0267683e8b475592ec6841747ac87bf6d74d70a656d36ae8f3e137b9441999c4515a80dd91a9febb461909e51834"),
    (5, "0ca14ceffc3d9d4925d14bb21fa3dddf326156d173583c5e909216653db3319d18a50742505f51dd206036da819e7f80"),
    (6, "322503e794a741acf0e9ee6e43d2e779d2d5a19ddba293cfea1d2d780dc169040b290de34c189fe07a2fa09bdc52f2e1"),
    (7, "c8182b87ea0743767148a6e01f38fd051afdf1ba97629f8f87559896f07d2734cdf69b4ec9b144ed554aae6ae010292f"),
    (8, "3c92de5d8edc2777f992f4a675ab2e64f8ce16e11ef24f8aa31dcdbefe60d77fa9fc0414cef784db3d3a95c7711e5efb"),
    (9, "1960a3f3cb8e0589b4209d778695a0faa2257d36fbd6b311081207454101a9195b5521070a0396ed5a2b2bc8ee707f2c"),
    (10, "4653bf58199dd1cd4c30deddc4e2f0b6e214f8055836fa5e9ae3f1979d256efa96fcef551301573fa651ecb9efbacb75"),
    (11, "d357ab197fa86ffb9153220de653be968d8ac598263991836fdb7cbc907422fae699faf55f8e11810deb0911dc850e99"),
    (12, "d4180afef040bbeed435ff28e93c893e8f868477dd3d7ebd18f9ca9a961837cfdd026b6bec79a33bdafe4d3d4346d46a"),
    (13, "f564866095c847261d84655fc059a2288879be9f6660be6c815dddfab6bc7e63f15cca42230b30ace8ffff003d2d0b7b"),
    (14, "2f3447e280a42214652d4777501141c26a2ad5711628123bd4d1d9dd17e8d0edef847d89427a1bbcf08e4a6123c1bc48"),
    (15, "53ffe6fd7ea6f44211521f33d7038a0bfa82db6126a151de00879c0e143641d0705c20155e25c1a3fca8fd5f5cd0719b"),
    (16, "8eabc5c110803bef6459a02924940d9ea12eebcb8f6b9a1615e71703517662d912f92edd074a203b79a2cbb241717fc8"),
    (17, "24e4027dfced5f9edc5551c338d153a14667095d45235f2ebdd7238a2628c93e464913ce5e8b3009ad7e090087f8e9b2"),
    (18, "15ffb72e460674370dc4292d4643f04f4f8d6aa843e96d58968cdd8246d8eed7a49b8cc0b4d8ad78c5b63ae49fb17389"),
    (19, "e259fa07c7d24e9ba67823124b86dc479b650cb90cff19e4b6ce9a2a0d0f5558b6207ce04533db965b67ceb6e68c1ea7"),
];

#[tokio::test]
async fn base_creee_par_sqlx_08_ouverte_sans_rejouer_les_migrations() {
    let dossier = TempDir::new("upgrade-sqlx08");
    let base = dossier.path.join("apex-maint.db");
    let pool = connexion(&base, true).await;
    sqlx::raw_sql(SUIVI_SQLX_08).execute(&pool).await.unwrap();
    for (version, somme) in SOMMES_SQLX_08 {
        let migration = apex_core::db::MIGRATOR
            .iter()
            .find(|m| m.version == version)
            .unwrap_or_else(|| panic!("migration {version} disparue"));
        let actuelle: String = migration
            .checksum
            .iter()
            .map(|o| format!("{o:02x}"))
            .collect();
        assert_eq!(actuelle, somme, "somme de la migration {version} modifiée");
        sqlx::raw_sql(migration.sql.clone())
            .execute(&pool)
            .await
            .unwrap_or_else(|e| panic!("migration {version} : {e}"));
        sqlx::query("INSERT INTO _sqlx_migrations(version,description,installed_on,success,checksum,execution_time) VALUES(?,?,'2026-01-01 00:00:00',TRUE,?,1)")
            .bind(version)
            .bind(migration.description.as_ref())
            .bind(migration.checksum.as_ref())
            .execute(&pool)
            .await
            .unwrap();
    }
    pool.close().await;

    let pool = apex_core::db::open(Some(&base))
        .await
        .expect("ouverture d'une base créée par sqlx 0.8");
    let conservees: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM _sqlx_migrations WHERE version<=19 AND installed_on='2026-01-01 00:00:00' AND execution_time=1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(conservees, 19, "suivi des migrations réécrit");
    assert_eq!(version_schema(&pool).await, apex_core::db::schema_version());
    verifier_integrite(&pool).await;
    apex_core::db::close(&pool).await;
}

/// Base 0.9.0 (schéma 0019) : la migration 0020 n'ajoute que des index, sans toucher aux données.
#[tokio::test]
async fn base_0019_mise_a_niveau_ajoute_les_index_sans_perte() {
    let dossier = TempDir::new("upgrade-0019");
    let base = dossier.path.join("apex-maint.db");
    let pool = connexion(&base, true).await;
    let mut anciennes = sqlx::migrate!("../apex-core/migrations");
    anciennes.migrations = apex_core::db::MIGRATOR
        .iter()
        .filter(|m| m.version <= 19)
        .cloned()
        .collect::<Vec<_>>()
        .into();
    anciennes.run(&pool).await.expect("migrations 0001 à 0019");
    let empreinte = apex_core::domain::password::hash_password(MOT_DE_PASSE).expect("hachage");
    sqlx::raw_sql(AssertSqlSafe(DONNEES.replace("@HASH@", &empreinte)))
        .execute(&pool)
        .await
        .expect("peuplement au schéma 0019");
    pool.close().await;

    let pool = connexion(&base, false).await;
    let mut avant = BTreeMap::new();
    for (table, noms) in colonnes(&pool).await {
        let contenu = lignes(&pool, &table, &noms).await;
        avant.insert(table, (noms, contenu));
    }
    pool.close().await;

    let pool = apex_core::db::open(Some(&base))
        .await
        .expect("mise à niveau");
    assert_eq!(version_schema(&pool).await, apex_core::db::schema_version());
    for (table, (noms, contenu)) in &avant {
        assert_eq!(
            &lignes(&pool, table, noms).await,
            contenu,
            "table {table} modifiée"
        );
    }
    verifier_integrite(&pool).await;
    pool.close().await;

    let pool = connexion(&base, false).await;
    let index: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sqlite_master WHERE type='index' AND name IN ('idx_interventions_parent','idx_interventions_recent','idx_interventions_site_recent','idx_stock_movements_recent','idx_interventions_reported_all','idx_interventions_completed','idx_interventions_open','idx_stock_reservations_part','idx_equipments_parent','idx_interventions_equipment','idx_maintenance_plans_equipment','idx_documents_entity_id')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(index, 12);
    pool.close().await;
}

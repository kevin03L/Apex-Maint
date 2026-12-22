//! Exports réels « sales » : encodages, séparateurs, espaces parasites, formats de dates et
//! de montants, doublons, références orphelines et injections de formule.

use super::*;
use chrono::NaiveDate;

const WIN1252: &[u8] = include_bytes!("fixtures/equipements_win1252.csv");
const BOM_TAB: &[u8] = include_bytes!("fixtures/pieces_utf8_bom.tsv");
const US_AMOUNTS: &[u8] = include_bytes!("fixtures/pieces_montants_us.csv");
const US_DATES: &[u8] = include_bytes!("fixtures/interventions_dates_us.csv");
const MIXED_DATES: &[u8] = include_bytes!("fixtures/interventions_dates_melangees.csv");
const EXCEL_DATES: &[u8] = include_bytes!("fixtures/interventions_dates_excel_iso.csv");
const INJECTIONS: &[u8] = include_bytes!("fixtures/equipements_injections.csv");

async fn import(pool: &SqlitePool, actor: &Actor, name: &str, bytes: &[u8]) -> Value {
    let job = upload_on(pool, actor, name, bytes, None).await;
    run(pool, actor, job["id"].as_str().unwrap()).await
}

/// Horodatage de base d'une date locale.
fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> String {
    fields::to_utc(
        NaiveDate::from_ymd_opt(year, month, day)
            .unwrap()
            .and_hms_opt(hour, minute, 0)
            .unwrap(),
    )
    .unwrap()
}

async fn reported(pool: &SqlitePool) -> Vec<(String, String)> {
    sqlx::query_as("SELECT title,reported_at FROM interventions ORDER BY title")
        .fetch_all(pool)
        .await
        .unwrap()
}

/// Lignes rejetées : (numéro dans le fichier, cause).
async fn errors(pool: &SqlitePool, job: &Value) -> Vec<(i64, String)> {
    sqlx::query_as("SELECT line,reason FROM import_job_errors WHERE job_id=? ORDER BY seq")
        .bind(job["id"].as_str().unwrap())
        .fetch_all(pool)
        .await
        .unwrap()
}

fn warned(job: &Value, part: &str) -> bool {
    job["report"]["result"]["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().contains(part))
}

#[tokio::test]
async fn windows_1252_accents_multilignes_espaces_colonnes_et_lignes_vides() {
    assert!(
        String::from_utf8(WIN1252.to_vec()).is_err(),
        "fixture réencodée"
    );
    let (pool, actor) = setup().await;
    let done = import(&pool, &actor, "equipements.csv", WIN1252).await;
    assert_eq!(done["created_count"], 3, "{done}");
    let rejected = errors(&pool, &done).await;
    // Numéros de ligne du fichier, malgré les lignes vides et la cellule multiligne.
    assert_eq!(
        rejected.iter().map(|r| r.0).collect::<Vec<_>>(),
        [8, 9],
        "{rejected:?}"
    );
    assert!(rejected[0].1.contains("Doublon dans le fichier"));
    assert!(rejected[1].1.contains("Champ requis manquant : Code"));

    let (code, name, criticality, date, text): (String, String, String, String, String) =
        sqlx::query_as("SELECT code,name,criticality,commissioned_on,description FROM equipments WHERE code LIKE 'EQ-%01'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(code, "EQ-É01");
    assert_eq!(name, "Pompe à huile n° 1");
    assert_eq!(criticality, "high");
    assert_eq!(date, "2021-03-15");
    assert_eq!(
        text.replace('\r', ""),
        "Première ligne\nDeuxième ligne; avec point-virgule et \"guillemets\""
    );
    assert_eq!(count(&pool, "SELECT count(*) FROM equipments WHERE code='EQ-02' AND name='Compresseur « Atlas » – 8 bars' AND status='out_of_service' AND commissioned_on='2021-03-01' AND description='Coût : 1 250 €'").await, 1);
    assert_eq!(count(&pool, "SELECT count(*) FROM equipments WHERE code='EQ-03' AND status='degraded' AND commissioned_on='2020-12-31'").await, 1);

    // Second passage : doublons contre la base ignorés, rien n'est créé.
    let again = import(&pool, &actor, "equipements.csv", WIN1252).await;
    assert_eq!(again["created_count"], 0, "{again}");
    assert_eq!(again["skipped_count"], 3, "{again}");
}

#[tokio::test]
async fn utf8_avec_marque_tabulations_et_montants_francais() {
    assert!(BOM_TAB.starts_with(&[0xEF, 0xBB, 0xBF]));
    let (pool, actor) = setup().await;
    let done = import(&pool, &actor, "pieces.tsv", BOM_TAB).await;
    assert_eq!(done["created_count"], 3, "{done}");
    let rejected = errors(&pool, &done).await;
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0], (5, "Prix unitaire invalide".to_string()));
    let prices: Vec<(String, i64)> =
        sqlx::query_as("SELECT name,unit_price_cents FROM parts ORDER BY reference")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        prices,
        [
            ("Roulement étanche".to_string(), 125_050),
            ("Joint".to_string(), 840),
            ("Moteur".to_string(), 125_075),
        ]
    );
    assert_eq!(
        count(
            &pool,
            "SELECT s.quantity FROM stock s JOIN parts p ON p.id=s.part_id WHERE p.reference='R-2'"
        )
        .await,
        1000
    );
}

#[tokio::test]
async fn montants_anglais_lus_d_apres_toute_la_colonne() {
    let (pool, actor) = setup().await;
    let done = import(&pool, &actor, "parts.csv", US_AMOUNTS).await;
    assert_eq!(done["error_count"], 0, "{done}");
    let prices: Vec<i64> =
        sqlx::query_scalar("SELECT unit_price_cents FROM parts ORDER BY reference")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(prices, [125_050, 125_000, 125_000_000]);

    // Sans indice dans la colonne, la virgule reste décimale mais le choix est signalé.
    let done = import(
        &pool,
        &actor,
        "pieces.csv",
        "reference;designation;prix\nQ-1;Seul;1,250\n".as_bytes(),
    )
    .await;
    assert!(warned(&done, "trois chiffres"), "{done}");
    assert_eq!(
        count(
            &pool,
            "SELECT unit_price_cents FROM parts WHERE reference='Q-1'"
        )
        .await,
        125
    );
}

#[tokio::test]
async fn dates_americaines_detectees_sur_toute_la_colonne() {
    let (pool, actor) = setup().await;
    let done = import(&pool, &actor, "work orders.csv", US_DATES).await;
    assert_eq!(done["error_count"], 0, "{done}");
    assert!(warned(&done, "mois/jour/année"), "{done}");
    assert_eq!(
        reported(&pool).await,
        [
            ("Casse".to_string(), at(2024, 12, 31, 13, 30)),
            ("Fuite".to_string(), at(2024, 3, 4, 12, 0)),
        ]
    );
}

#[tokio::test]
async fn dates_contradictoires_jamais_inversees_en_silence() {
    let (pool, actor) = setup().await;
    let done = import(&pool, &actor, "interventions.csv", MIXED_DATES).await;
    assert!(warned(&done, "contradictoires"), "{done}");
    let rejected = errors(&pool, &done).await;
    assert_eq!(rejected.len(), 2, "{rejected:?}");
    assert_eq!(rejected[0].0, 4);
    assert!(rejected[0].1.contains("Date ambiguë"), "{rejected:?}");
    assert!(rejected[1].1.contains("Date incohérente"), "{rejected:?}");
    assert_eq!(
        reported(&pool).await,
        [
            ("Jour d'abord".to_string(), at(2024, 4, 25, 12, 0)),
            ("Mois d'abord".to_string(), at(2024, 4, 25, 12, 0)),
            ("Sans équivoque".to_string(), at(2024, 5, 5, 12, 0)),
        ]
    );
}

#[tokio::test]
async fn dates_sans_indice_signalees_et_format_impose_respecte() {
    let (pool, actor) = setup().await;
    let csv = "Objet;Date de création\nA;03/04/2024 12:00\n".as_bytes();
    let done = import(&pool, &actor, "interventions.csv", csv).await;
    assert!(warned(&done, "vérifiez le format"), "{done}");
    assert_eq!(reported(&pool).await[0].1, at(2024, 4, 3, 12, 0));

    let job = upload_on(&pool, &actor, "interventions.csv", MIXED_DATES, None).await;
    let id = job["id"].as_str().unwrap().to_string();
    let edit = Edit {
        options: Options {
            strategy: "skip".into(),
            date_order: "mdy".into(),
        },
        datasets: vec![DatasetEdit {
            name: "interventions.csv".into(),
            enabled: true,
            entity: "intervention".into(),
            mapping: vec![Some("title".into()), Some("reported_at".into())],
            values: BTreeMap::new(),
            defaults: BTreeMap::new(),
        }],
    };
    update(&pool, &actor, &id, edit).await.unwrap();
    let done = run(&pool, &actor, &id).await;
    // Le format imposé rejette ce qu'il ne peut pas lire, sans le réinterpréter.
    assert_eq!(done["error_count"], 2, "{done}");
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM interventions WHERE title='Équivoque'"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM interventions WHERE title='Jour d''abord'"
        )
        .await,
        0
    );
}

#[tokio::test]
async fn dates_serielles_excel_et_iso() {
    let (pool, actor) = setup().await;
    let done = import(&pool, &actor, "interventions.csv", EXCEL_DATES).await;
    let rejected = errors(&pool, &done).await;
    assert_eq!(rejected.len(), 1, "{rejected:?}");
    assert!(rejected[0].1.contains("« 2024 »"), "{rejected:?}");
    assert_eq!(
        reported(&pool).await,
        [
            ("ISO".to_string(), at(2024, 1, 2, 12, 0)),
            ("Sérielle point".to_string(), at(2024, 1, 3, 12, 0)),
            ("Sérielle virgule".to_string(), at(2024, 1, 1, 12, 0)),
        ]
    );
}

#[tokio::test]
async fn injections_de_formule_neutralisees_dans_le_csv_des_rejets() {
    let (pool, actor) = setup().await;
    let done = import(&pool, &actor, "equipements.csv", INJECTIONS).await;
    assert_eq!(done["error_count"], 4, "{done}");
    assert!(errors(&pool, &done)
        .await
        .iter()
        .all(|r| r.1.contains("Référence orpheline")));
    let csv = rejects(&pool, &actor, done["id"].as_str().unwrap())
        .await
        .unwrap();
    let (_, tables) = parse::read("rejets.csv", &csv).unwrap();
    let cells: Vec<&String> = tables[0]
        .headers
        .iter()
        .chain(tables[0].rows.iter().flatten())
        .collect();
    for cell in &cells {
        let start = cell.trim_start_matches(|c: char| c.is_whitespace() || c.is_control());
        assert!(
            !start.starts_with(['=', '+', '-', '@', '＝']),
            "cellule active : {cell:?}"
        );
        assert!(!cell.starts_with(['\t', '\r', '\n']), "{cell:?}");
    }
    for expected in [
        "'=CMD|' /C calc'!A0",
        "'+33 1 23",
        "'@SUM(1)",
        "'-2+3",
        "'\t=1+1",
        "'\u{a0}\u{a0}=1+1",
        "'＝2+2",
        "'=Titre piégé",
    ] {
        assert!(
            cells.iter().any(|c| *c == expected),
            "{expected:?} absent de {cells:?}"
        );
    }
    assert!(cells
        .iter()
        .any(|c| c.starts_with('\'') && c.ends_with("\n=3+3")));
}

#[test]
fn separateur_detecte_apres_des_lignes_vides_et_doublons_de_titres() {
    let (_, tables) = parse::read("a.tsv", b"\n\n\tcode\tnom\tnom\n\t1\tA\tB\n").unwrap();
    assert_eq!(tables[0].headers, ["Colonne 1", "code", "nom", "nom (2)"]);
    assert_eq!(tables[0].lines, [4]);
}

#[tokio::test]
async fn technicien_reconnu_par_son_adresse_de_courriel() {
    let (pool, admin) = setup().await;
    sqlx::query("UPDATE users SET email='Jean.Dupont@exemple.fr' WHERE id=?")
        .bind(&admin.user_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE users SET site_id=? WHERE id=?")
        .bind(&admin.site_id)
        .bind(&admin.user_id)
        .execute(&pool)
        .await
        .unwrap();
    let csv = "Objet;Date de création;Technicien\nRévision;2024-01-02;jean.dupont@exemple.fr\n";
    import(&pool, &admin, "interventions.csv", csv.as_bytes()).await;
    let assigned: i64 = sqlx::query_scalar("SELECT count(*) FROM intervention_technicians")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(assigned, 1);
}

//! Import des sites et rattachement des lignes aux sites d'un même fichier.

use super::*;

const MULTI: &[u8] = include_bytes!("fixtures/multi_sites.json");

async fn names(pool: &SqlitePool, sql: &'static str) -> Vec<String> {
    sqlx::query_scalar(sql).fetch_all(pool).await.unwrap()
}

fn edit(job: &Value, strategy: &str) -> Edit {
    Edit {
        options: Options {
            strategy: strategy.into(),
            date_order: "auto".into(),
        },
        datasets: job["datasets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| DatasetEdit {
                name: d["name"].as_str().unwrap().into(),
                enabled: true,
                entity: d["entity"].as_str().unwrap().into(),
                mapping: d["columns"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|c| c["mapping"]["field"].as_str().map(Into::into))
                    .collect(),
                values: BTreeMap::new(),
                defaults: BTreeMap::new(),
            })
            .collect(),
    }
}

#[tokio::test]
async fn sites_puis_lignes_rattachees_par_code_ou_nom_puis_annulation() {
    let (pool, _) = setup().await;
    let admin = administrateur();
    let job = upload_on(&pool, &admin, "multi.json", MULTI, Some("s")).await;
    assert_eq!(job["datasets"][0]["entity"], "site", "{job}");
    let id = job["id"].as_str().unwrap().to_string();

    let simulated = simulate(&pool, &admin, &id).await.unwrap();
    assert_eq!(
        simulated["report"]["simulation"]["errors"], 1,
        "{simulated}"
    );
    assert_eq!(count(&pool, "SELECT count(*) FROM sites").await, 2);

    let done = run(&pool, &admin, &id).await;
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["error_count"], 1, "{}", done["report"]["result"]);
    assert_eq!(
        names(&pool, "SELECT s.name || '|' || e.code || '|' || e.name FROM equipments e JOIN sites s ON s.id=e.site_id ORDER BY e.name").await,
        [
            "Établissement d'Évry|P-01|Pompe d'Évry",
            "Usine de Lyon|P-01|Pompe de Lyon",
            "s|P-02|Pompe sans site",
        ]
    );
    assert_eq!(count(&pool, "SELECT count(*) FROM zones z JOIN sites s ON s.id=z.site_id WHERE s.name IN ('Usine de Lyon','Établissement d''Évry')").await, 2);
    assert_eq!(count(&pool, "SELECT count(*) FROM stock k JOIN sites s ON s.id=k.site_id WHERE s.name='Usine de Lyon' AND k.quantity=4").await, 1);
    assert_eq!(count(&pool, "SELECT count(*) FROM interventions i JOIN equipments e ON e.id=i.equipment_id AND e.site_id=i.site_id WHERE e.name='Pompe d''Évry'").await, 1);
    // Chaque écriture est journalisée sur son site.
    assert_eq!(count(&pool, "SELECT count(*) FROM audit_log a JOIN sites s ON s.id=a.entity_id AND a.site_id=s.id WHERE a.entity='site' AND a.action='import_create'").await, 2);
    assert_eq!(count(&pool, "SELECT count(*) FROM audit_log a JOIN equipments e ON e.id=a.entity_id WHERE a.entity='equipment' AND a.site_id<>e.site_id").await, 0);

    let undone = rollback(&pool, &admin, &id).await.unwrap();
    assert!(
        undone["report"]["rollback"]["kept"]
            .as_object()
            .unwrap()
            .is_empty(),
        "{undone}"
    );
    assert_eq!(
        count(&pool, "SELECT count(*) FROM sites WHERE deleted_at IS NULL").await,
        2
    );
    assert_eq!(count(&pool, "SELECT count(*) FROM sites").await, 4);
}

#[tokio::test]
async fn un_site_utilise_depuis_l_import_est_conserve() {
    let (pool, _) = setup().await;
    let admin = administrateur();
    let job = upload_on(
        &pool,
        &admin,
        "sites.csv",
        "code;nom\nNTE;Nantes\n".as_bytes(),
        Some("s"),
    )
    .await;
    assert_eq!(job["datasets"][0]["entity"], "site", "{job}");
    let id = job["id"].as_str().unwrap().to_string();
    run(&pool, &admin, &id).await;
    sqlx::query("INSERT INTO suppliers(id,site_id,name,created_at,updated_at) SELECT 'f',id,'Ajouté après','','' FROM sites WHERE name='Nantes'")
        .execute(&pool)
        .await
        .unwrap();
    let undone = rollback(&pool, &admin, &id).await.unwrap();
    assert_eq!(undone["report"]["rollback"]["kept"]["site"], 1, "{undone}");
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM sites WHERE name='Nantes' AND deleted_at IS NULL"
        )
        .await,
        1
    );
}

#[tokio::test]
async fn doublons_de_sites_et_noms_ambigus() {
    let (pool, _) = setup().await;
    let admin = administrateur();
    sqlx::query("INSERT INTO sites(id,name,created_at,updated_at) VALUES('e','Évry','',''),('j1','Jumeau','',''),('j2','Jumeau','','')")
        .execute(&pool)
        .await
        .unwrap();
    let csv = "nom du site\névry\nDijon\nDIJON\nJumeau\n".as_bytes();
    let job = upload_on(&pool, &admin, "sites.csv", csv, Some("s")).await;
    let done = run(&pool, &admin, job["id"].as_str().unwrap()).await;
    assert_eq!(done["created_count"], 1, "{done}");
    assert_eq!(done["skipped_count"], 1, "{done}");
    assert_eq!(done["error_count"], 2, "{done}");

    // « Créer quand même » ne duplique jamais un site : le rattachement deviendrait ambigu.
    let job = upload_on(
        &pool,
        &admin,
        "sites.csv",
        "nom\nDijon\n".as_bytes(),
        Some("s"),
    )
    .await;
    let id = job["id"].as_str().unwrap().to_string();
    update(&pool, &admin, &id, edit(&job, "create"))
        .await
        .unwrap();
    let done = run(&pool, &admin, &id).await;
    assert_eq!(done["error_count"], 1, "{done}");
    assert_eq!(
        count(&pool, "SELECT count(*) FROM sites WHERE name='Dijon'").await,
        1
    );
}

#[tokio::test]
async fn un_non_administrateur_ne_cree_pas_de_site_et_n_ecrit_que_chez_lui() {
    let (pool, actor) = setup().await;
    let job = upload_on(&pool, &actor, "multi.json", MULTI, None).await;
    let id = job["id"].as_str().unwrap().to_string();
    // Réactiver le jeu des sites à la main ne contourne pas le droit.
    update(&pool, &actor, &id, edit(&job, "skip"))
        .await
        .unwrap();
    assert!(matches!(
        simulate(&pool, &actor, &id).await,
        Err(MaintError::Forbidden(_))
    ));
    assert_eq!(count(&pool, "SELECT count(*) FROM sites").await, 2);

    let csv = "code;nom;site\nA;Chez moi;s\nB;Chez l'autre;autre\nC;Nulle part;inexistant\nD;Sans site;\n";
    let job = upload_on(&pool, &actor, "equipements.csv", csv.as_bytes(), None).await;
    let done = run(&pool, &actor, job["id"].as_str().unwrap()).await;
    assert_eq!(done["created_count"], 2, "{done}");
    assert_eq!(done["error_count"], 2, "{done}");
    assert_eq!(
        count(&pool, "SELECT count(*) FROM equipments WHERE site_id<>'s'").await,
        0
    );
    // Un site existant et un site inconnu reçoivent la même réponse.
    let reasons = names(
        &pool,
        "SELECT DISTINCT substr(reason, instr(reason,'non autorisé')) FROM import_job_errors",
    )
    .await;
    assert_eq!(reasons.len(), 1, "{reasons:?}");
}

#[tokio::test]
async fn un_lot_multi_sites_d_administrateur_est_cache_aux_autres_roles() {
    let (pool, actor) = setup().await;
    let admin = administrateur();
    let job = upload_on(&pool, &admin, "multi.json", MULTI, Some("s")).await;
    let id = job["id"].as_str().unwrap().to_string();
    for _ in 0..2 {
        assert!(matches!(
            get(&pool, &actor, &id).await,
            Err(MaintError::NotFound(_))
        ));
        assert!(matches!(
            rejects(&pool, &actor, &id).await,
            Err(MaintError::NotFound(_))
        ));
        assert!(matches!(
            rollback(&pool, &actor, &id).await,
            Err(MaintError::NotFound(_))
        ));
        assert!(list(&pool, &actor, None).await.unwrap().is_empty());
        if get(&pool, &admin, &id).await.unwrap()["status"] == "analyzed" {
            run(&pool, &admin, &id).await;
        }
    }
    assert_eq!(list(&pool, &admin, None).await.unwrap().len(), 1);
}

#[tokio::test]
async fn detection_des_sites_sans_faux_positif() {
    let (pool, _) = setup().await;
    let admin = administrateur();
    for (file, csv, entity) in [
        ("export.csv", "code;nom\nZ1;Atelier\n", "zone"),
        ("liste des sites.csv", "nom\nNantes\n", "site"),
        ("export.csv", "nom du site\nNantes\n", "site"),
        (
            "equipements site Lyon.csv",
            "code equipement;nom;code site\nA;Pompe;LYO\n",
            "equipment",
        ),
    ] {
        let job = upload_on(&pool, &admin, file, csv.as_bytes(), Some("s")).await;
        assert_eq!(job["datasets"][0]["entity"], entity, "{file} : {csv}");
    }
    let job = upload_on(
        &pool,
        &admin,
        "fournisseurs.csv",
        "raison sociale;site internet\nSKF;www.skf.example\n".as_bytes(),
        Some("s"),
    )
    .await;
    assert_eq!(
        job["datasets"][0]["columns"][1]["mapping"]["field"],
        "website"
    );
}

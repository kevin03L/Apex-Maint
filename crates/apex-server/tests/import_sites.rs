//! Parcours HTTP de l'import des sites : droits, rattachement et cloisonnement.
#[allow(dead_code)]
mod common;
use common::Server;
use serde_json::{json, Value};

const FICHIER: &[u8] = br#"{
 "sites": [{"code site": "NTE", "nom du site": "Usine de Nantes"}],
 "equipements": [{"code equipement": "NTE-01", "nom": "Presse", "site": "NTE"}]
}"#;

fn upload(s: &Server, cookie: &str, query: &str) -> Value {
    let r = common::request_bytes(
        s.port(),
        "POST",
        &format!("/api/imports?filename=sites.json{query}"),
        None,
        FICHIER,
        &[
            ("Cookie", cookie),
            ("Content-Type", "application/octet-stream"),
        ],
    )
    .unwrap();
    assert_eq!(r.status, 201, "{}", r.text());
    r.json()
}

fn call(s: &Server, cookie: &str, method: &str, path: &str, status: u16) -> Value {
    let r = s.session_call(method, path, Some(cookie), None);
    assert_eq!(r.status, status, "{method} {path} : {}", r.text());
    if r.body.is_empty() {
        Value::Null
    } else {
        r.json()
    }
}

fn execute(s: &Server, cookie: &str, base: &str) -> Value {
    call(s, cookie, "POST", &format!("{base}/simulate"), 200);
    call(s, cookie, "POST", &format!("{base}/execute"), 202);
    for _ in 0..200 {
        let job = call(s, cookie, "GET", base, 200);
        if job["status"] != "running" {
            return job;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("import non terminé");
}

#[test]
fn seul_l_administrateur_importe_des_sites() {
    let s = common::demo("import-sites");
    let (admin, _) = common::admin(&s);
    let (resp, me) = common::login(&s, "responsable", "demo1234");
    let own = me["site"]["id"].as_str().map(str::to_owned);
    let sites_before = call(&s, &admin, "GET", "/api/sites", 200)
        .as_array()
        .unwrap()
        .len();

    // Responsable : le jeu des sites est désactivé et la ligne rattachée ailleurs est refusée.
    let job = upload(&s, &resp, "");
    assert_eq!(job["datasets"][0]["entity"], "site");
    assert_eq!(job["datasets"][0]["enabled"], false);
    if let Some(own) = &own {
        assert_eq!(job["site_id"], own.as_str());
    }
    let done = execute(
        &s,
        &resp,
        &format!("/api/imports/{}", job["id"].as_str().unwrap()),
    );
    assert_eq!(done["created_count"], 0, "{done}");
    assert_eq!(done["error_count"], 1, "{done}");

    // Administrateur : le site est créé puis reçoit l'équipement.
    let site = call(&s, &admin, "GET", "/api/sites", 200)[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let job = upload(&s, &admin, &format!("&site_id={site}"));
    let base = format!("/api/imports/{}", job["id"].as_str().unwrap());
    let done = execute(&s, &admin, &base);
    assert_eq!(done["created_count"], 2, "{done}");
    let sites = call(&s, &admin, "GET", "/api/sites", 200);
    assert_eq!(sites.as_array().unwrap().len(), sites_before + 1);

    // Le lot multi-sites de l'administrateur reste invisible au responsable.
    call(&s, &resp, "GET", &base, 404);
    call(&s, &resp, "GET", &format!("{base}/rejects"), 404);
    call(&s, &resp, "POST", &format!("{base}/rollback"), 404);
    let listed = call(&s, &resp, "GET", "/api/imports", 200);
    assert!(
        listed
            .as_array()
            .unwrap()
            .iter()
            .all(|j| j["id"] != job["id"]),
        "{listed}"
    );

    let undone = call(&s, &admin, "POST", &format!("{base}/rollback"), 200);
    assert_eq!(undone["report"]["rollback"]["undone"], 2, "{undone}");
    let sites = call(&s, &admin, "GET", "/api/sites", 200);
    assert_eq!(
        sites.as_array().unwrap().len(),
        sites_before,
        "{}",
        json!(sites)
    );
}

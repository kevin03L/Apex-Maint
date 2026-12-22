//! PDF servis par une instance portable temporaire : fiche d'intervention (contenu issu de la
//! base, droits sur les coûts, cloisonnement des sites), listes et rapports.
#[allow(dead_code)]
mod common;
#[allow(dead_code)]
#[path = "../../apex-core/src/pilotage/pdf_reader.rs"]
mod reader;

use common::{Server, Settings};
use serde_json::{json, Value};

fn login(s: &Server, name: &str, password: &str) -> String {
    let r = s.session_call(
        "POST",
        "/api/auth/login",
        None,
        Some(&json!({"username":name,"password":password})),
    );
    assert_eq!(r.status, 200, "{}", r.text());
    r.header("set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .into()
}

fn call(
    s: &Server,
    cookie: &str,
    method: &str,
    path: &str,
    input: Option<Value>,
    status: u16,
) -> Value {
    let r = s.session_call(method, path, Some(cookie), input.as_ref());
    assert_eq!(r.status, status, "{method} {path} : {}", r.text());
    if status == 204 || r.body.is_empty() {
        Value::Null
    } else {
        r.json()
    }
}

fn id(value: &Value) -> String {
    value["id"].as_str().unwrap().to_string()
}

fn pdf(s: &Server, cookie: &str, path: &str) -> reader::Document {
    let r = s.session_call("GET", path, Some(cookie), None);
    assert_eq!(r.status, 200, "{path} : {}", r.text());
    assert_eq!(r.header("content-type"), Some("application/pdf"));
    assert!(r
        .header("content-disposition")
        .unwrap()
        .starts_with("attachment;"));
    reader::read(&r.body)
}

#[test]
fn fiche_issue_de_la_base_droits_et_listes() {
    let mut settings = Settings::new();
    settings.demo = true;
    let s = Server::start_with("pdf-fiche", settings);
    let admin = login(&s, "admin", "admin123");
    call(
        &s,
        &admin,
        "POST",
        "/api/auth/password",
        Some(json!({"current_password":"admin123","new_password":"Admin-pdf-123456"})),
        204,
    );
    let resp = login(&s, "responsable", "demo1234");
    let me = call(&s, &resp, "GET", "/api/auth/me", None, 200)["user"].clone();
    call(
        &s,
        &resp,
        "PATCH",
        &format!("/api/users/{}", id(&me)),
        Some(json!({"hourly_rate_cents":6000})),
        200,
    );
    let equipment = call(
        &s,
        &resp,
        "POST",
        "/api/equipments",
        Some(json!({"code":"PMP-01","name":"Pompe d’alimentation « nord »"})),
        201,
    );
    let plan = call(
        &s,
        &resp,
        "POST",
        "/api/maintenance/plans",
        Some(
            json!({"code":"PM-1","title":"Contrôle trimestriel","equipment_id":id(&equipment),
            "frequency":"monthly","auto_generate":false,"anchor_date":"2027-01-01"}),
        ),
        201,
    );
    call(
        &s,
        &resp,
        "PUT",
        &format!("/api/maintenance/plans/{}/operations", id(&plan)),
        Some(json!({"operations":[
            {"label":"Consigner l’énergie","required":true},
            {"label":"Vérifier la garniture mécanique","required":false}
        ]})),
        200,
    );
    let generated = call(
        &s,
        &resp,
        "POST",
        &format!("/api/maintenance/plans/{}/generate", id(&plan)),
        None,
        201,
    );
    let base = format!("/api/interventions/{}", id(&generated["intervention"]));
    call(
        &s,
        &resp,
        "POST",
        &format!("{base}/take"),
        Some(json!({"technician_ids":[me["id"]]})),
        200,
    );
    let location = call(
        &s,
        &resp,
        "POST",
        "/api/locations",
        Some(json!({"code":"MAG-9","name":"Magasin","kind":"magasin"})),
        201,
    );
    let part = call(
        &s,
        &resp,
        "POST",
        "/api/parts",
        Some(json!({"reference":"JNT-40","name":"Joint Ø 40","unit_price_cents":123450})),
        201,
    );
    call(
        &s,
        &resp,
        "POST",
        "/api/stock/movements",
        Some(
            json!({"part_id":id(&part),"movement_type":"in","quantity":5,
            "unit_price_cents":123450,"to_location_id":id(&location)}),
        ),
        201,
    );
    call(
        &s,
        &resp,
        "POST",
        &format!("{base}/parts"),
        Some(json!({"part_id":id(&part),"location_id":id(&location),"quantity":2})),
        201,
    );
    call(
        &s,
        &resp,
        "PUT",
        &format!("{base}/technicians/{}/time", id(&me)),
        Some(json!({"duration_minutes":90})),
        200,
    );
    let detail = call(&s, &resp, "GET", &base, None, 200);
    let items = detail["checklist"].as_array().unwrap();
    let cause = call(
        &s,
        &resp,
        "POST",
        "/api/failure-causes",
        Some(json!({"code":"USURE","name":"Usure mécanique"})),
        201,
    );
    call(
        &s,
        &resp,
        "POST",
        &format!("{base}/complete"),
        Some(json!({
            "solution_report":"Garniture remplacée\nÉtanchéité vérifiée",
            "symptom":"Fuite au presse-étoupe","cause":"Joint usé","remedy":"Remplacement",
            "failure_cause_id":id(&cause),
            "checklist":[{"id":items[0]["id"],"done":true,"note":"Cadenas posé — n° 12"}]
        })),
        200,
    );

    let route = format!("{base}/pdf");
    let full = pdf(&s, &resp, &route);
    let technician = me["display_name"].as_str().unwrap();
    for expected in [
        "Fiche d'intervention",
        "Préventive",
        "Clôturée",
        "PMP-01 — Pompe d’alimentation « nord »",
        "PM-1 — Contrôle trimestriel",
        "SymptômeFuite au presse-étoupe",
        "CauseJoint usé",
        "RemèdeRemplacement",
        "Famille de causeUsure mécanique",
        "Garniture remplacée",
        "Étanchéité vérifiée",
        "Gamme opératoire (1 sur 2 opérations réalisées)",
        "Consigner l’énergieOuiOui",
        "Cadenas posé — n° 12",
        "Vérifier la garniture mécaniqueNonNon",
        "Responsable90 min (1 h 30)",
        "JNT-40Joint Ø 40MAG-921 234,50 €2 469,00 €",
        "Coût des pièces2 469,00 €",
        "Coût de la main-d'œuvre90,00 €",
        "Coût total2 559,00 €",
    ] {
        full.assert_contains(expected);
    }
    full.assert_contains(technician);

    // Sans la consultation du stock : la fiche reste complète, sans pièces ni coûts.
    call(
        &s,
        &admin,
        "PUT",
        "/api/permissions/technicien",
        Some(json!({"permissions":["interventions.view","exports.run"]})),
        204,
    );
    let tech = login(&s, "technicien", "demo1234");
    let restricted = pdf(&s, &tech, &route);
    restricted.assert_contains("Famille de causeUsure mécanique");
    restricted.assert_contains("Cadenas posé — n° 12");
    let text = restricted.text();
    for hidden in ["Coût", "JNT-40", "Piècesconsommées", "€"] {
        assert!(!text.contains(hidden), "{hidden}");
    }

    // Un autre site ne lit pas la fiche.
    let foreign = call(
        &s,
        &admin,
        "POST",
        "/api/sites",
        Some(json!({"name":"Autre site"})),
        201,
    );
    let other = call(
        &s,
        &admin,
        "POST",
        "/api/interventions",
        Some(json!({"site_id":id(&foreign),"title":"Ailleurs","type":"hors_equipement"})),
        201,
    );
    assert_eq!(
        s.session_call(
            "GET",
            &format!("/api/interventions/{}/pdf", id(&other)),
            Some(&resp),
            None
        )
        .status,
        404
    );

    for (path, title) in [
        ("interventions", "Liste des interventions"),
        ("equipments", "Liste des équipements"),
        ("parts", "Liste des pièces"),
        ("stock", "État du stock"),
        ("movements", "Mouvements de stock"),
        ("maintenance_plans", "Plans de maintenance préventive"),
    ] {
        pdf(&s, &resp, &format!("/api/exports/{path}?format=pdf")).assert_contains(title);
    }
    for (report, title) in [
        ("activity", "Rapport d'activité"),
        ("reliability", "Rapport de fiabilité"),
        ("preventive", "Rapport de maintenance préventive"),
        ("costs", "Rapport des coûts"),
        ("stock", "Rapport de stock"),
        ("kpi", "Indicateurs de maintenance"),
    ] {
        let document = pdf(
            &s,
            &resp,
            &format!("/api/reports/{report}/export?format=pdf"),
        );
        document.assert_contains(title);
        assert!(
            !document.text().contains('_'),
            "{report} : {}",
            document.text()
        );
    }
}

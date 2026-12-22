//! Parcours HTTP des compléments GMAO, de l'import et du connecteur IA.
#[allow(dead_code)]
mod common;
use common::{Server, Settings};
use serde_json::{json, Value};

struct Env {
    s: Server,
    admin: String,
    resp: String,
    tech: String,
    prod: String,
}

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

fn setup(name: &str) -> Env {
    setup_with(name, &[])
}

fn setup_with(name: &str, envs: &[(&str, &str)]) -> Env {
    let mut settings = Settings::new();
    settings.demo = true;
    let s = Server::start_with_env(name, settings, envs);
    let admin = login(&s, "admin", "admin123");
    call(
        &s,
        &admin,
        "POST",
        "/api/auth/password",
        Some(json!({"current_password":"admin123","new_password":"Admin-gmao-123456"})),
        204,
    );
    let resp = login(&s, "responsable", "demo1234");
    let tech = login(&s, "technicien", "demo1234");
    let prod = login(&s, "production", "demo1234");
    Env {
        s,
        admin,
        resp,
        tech,
        prod,
    }
}

fn upload(env: &Env, cookie: &str, name: &str, body: &[u8], status: u16) -> Value {
    let r = common::request_bytes(
        env.s.port(),
        "POST",
        &format!("/api/imports?filename={name}"),
        None,
        body,
        &[
            ("Cookie", cookie),
            ("Content-Type", "application/octet-stream"),
        ],
    )
    .unwrap();
    assert_eq!(r.status, status, "{}", r.text());
    r.json()
}

fn id(value: &Value) -> String {
    value["id"].as_str().unwrap().to_string()
}

#[test]
fn demande_validation_stock_cloture_reouverture_et_indicateurs() {
    let env = setup("gmao-parcours");
    let Env {
        s,
        resp,
        tech,
        prod,
        ..
    } = &env;
    let zone = call(
        s,
        resp,
        "POST",
        "/api/zones",
        Some(json!({"code":"AT1","name":"Atelier 1"})),
        201,
    );
    let line = call(
        s,
        resp,
        "POST",
        "/api/production-lines",
        Some(json!({"code":"L1","name":"Ligne 1","zone_id":id(&zone)})),
        201,
    );
    assert_eq!(line["zone_name"], "Atelier 1");
    call(
        s,
        resp,
        "DELETE",
        &format!("/api/zones/{}", id(&zone)),
        None,
        409,
    );
    let equipment = call(
        s,
        resp,
        "POST",
        "/api/equipments",
        Some(
            json!({"code":"P1","name":"Pompe","production_line_id":id(&line),"criticality":"critical"}),
        ),
        201,
    );
    assert_eq!(equipment["criticality"], "critical");
    let cause = call(
        s,
        resp,
        "POST",
        "/api/failure-causes",
        Some(json!({"code":"USURE","name":"Usure"})),
        201,
    );
    call(
        s,
        tech,
        "POST",
        "/api/failure-causes",
        Some(json!({"code":"X","name":"X"})),
        403,
    );

    // Demande d'un opérateur : à valider avant toute prise en charge.
    let di = call(
        s,
        prod,
        "POST",
        "/api/interventions",
        Some(
            json!({"title":"Fuite","type":"corrective","equipment_id":id(&equipment),"machine_state":"ARRET"}),
        ),
        201,
    );
    assert_eq!(di["approval"], "pending");
    let base = format!("/api/interventions/{}", id(&di));
    call(s, tech, "POST", &format!("{base}/take"), None, 409);
    call(
        s,
        tech,
        "POST",
        &format!("{base}/approve"),
        Some(json!({})),
        403,
    );
    let users = call(s, resp, "GET", "/api/users", None, 200);
    let tech_id = users
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == "technicien")
        .map(id)
        .unwrap();
    call(
        s,
        resp,
        "PATCH",
        &format!("/api/users/{tech_id}"),
        Some(json!({"hourly_rate_cents":6000})),
        200,
    );
    let approved = call(
        s,
        resp,
        "POST",
        &format!("{base}/approve"),
        Some(
            json!({"priority":"high","planned_start":"2027-01-04T08:00:00Z","planned_minutes":120,"technician_ids":[tech_id]}),
        ),
        200,
    );
    assert_eq!(approved["approval"], "approved");
    let planning = call(
        s,
        tech,
        "GET",
        "/api/planning?from=2027-01-01T00:00:00Z&to=2027-02-01T00:00:00Z",
        None,
        200,
    );
    assert_eq!(planning["planned"].as_array().unwrap().len(), 1);
    assert_eq!(planning["load"][0]["planned_minutes"], 120);

    call(s, tech, "POST", &format!("{base}/take"), None, 200);
    let supplier = call(
        s,
        resp,
        "POST",
        "/api/suppliers",
        Some(json!({"name":"SKF"})),
        201,
    );
    let location = call(
        s,
        resp,
        "POST",
        "/api/locations",
        Some(json!({"code":"M1","name":"Magasin","kind":"magasin"})),
        201,
    );
    let part = call(
        s,
        resp,
        "POST",
        "/api/parts",
        Some(
            json!({"reference":"R1","name":"Joint","unit_price_cents":500,"supplier_id":id(&supplier)}),
        ),
        201,
    );
    call(
        s,
        resp,
        "POST",
        "/api/stock/movements",
        Some(
            json!({"part_id":id(&part),"movement_type":"in","quantity":10,"unit_price_cents":500,"to_location_id":id(&location)}),
        ),
        201,
    );
    call(
        s,
        tech,
        "POST",
        &format!("{base}/parts"),
        Some(json!({"part_id":id(&part),"location_id":id(&location),"quantity":2})),
        201,
    );
    call(
        s,
        tech,
        "PUT",
        &format!("{base}/technicians/{tech_id}/time"),
        Some(json!({"duration_minutes":90})),
        200,
    );
    let done = call(
        s,
        tech,
        "POST",
        &format!("{base}/complete"),
        Some(
            json!({"solution_report":"Joint remplacé","symptom":"Fuite","cause":"Usure du joint","remedy":"Remplacement","failure_cause_id":id(&cause)}),
        ),
        200,
    );
    assert_eq!(done["failure_cause_label"], "Usure");
    assert_eq!(done["parts_cost_cents"], 1000);
    assert_eq!(done["labor_cost_cents"], 9000);

    call(
        s,
        tech,
        "POST",
        &format!("{base}/reopen"),
        Some(json!({"reason":"Fuite revenue"})),
        403,
    );
    call(
        s,
        resp,
        "POST",
        &format!("{base}/reopen"),
        Some(json!({"reason":"  "})),
        400,
    );
    let reopened = call(
        s,
        resp,
        "POST",
        &format!("{base}/reopen"),
        Some(json!({"reason":"Fuite revenue"})),
        200,
    );
    assert_eq!(reopened["status"], "in_progress");

    let kpi = call(s, resp, "GET", "/api/reports/kpi", None, 200);
    assert_eq!(kpi["data"]["backlog"], 1, "{kpi}");
    assert_eq!(kpi["data"]["total_cost_cents"], 10000, "{kpi}");
    assert!(kpi["data"]["availability_percent"].as_f64().unwrap() <= 100.0);
}

#[test]
fn gamme_recopiee_et_operation_obligatoire() {
    let env = setup("gmao-gamme");
    let Env { s, resp, tech, .. } = &env;
    let equipment = common::create_equipment(s, resp, "C1", "Convoyeur");
    let plan = call(
        s,
        resp,
        "POST",
        "/api/maintenance/plans",
        Some(
            json!({"code":"G1","title":"Graissage","equipment_id":equipment,"frequency":"monthly","auto_generate":false,"anchor_date":"2027-01-01"}),
        ),
        201,
    );
    let operations = format!("/api/maintenance/plans/{}/operations", id(&plan));
    call(
        s,
        tech,
        "PUT",
        &operations,
        Some(json!({"operations":[{"label":"X"}]})),
        403,
    );
    call(
        s,
        resp,
        "PUT",
        &operations,
        Some(
            json!({"operations":[{"label":"Graisser les paliers","required":true},{"label":"Nettoyer"}]}),
        ),
        200,
    );
    let generated = call(
        s,
        resp,
        "POST",
        &format!("/api/maintenance/plans/{}/generate", id(&plan)),
        None,
        201,
    );
    let intervention = generated["intervention"]["id"]
        .as_str()
        .or_else(|| generated["intervention_id"].as_str())
        .or_else(|| generated["id"].as_str())
        .unwrap_or_else(|| panic!("{generated}"))
        .to_string();
    let base = format!("/api/interventions/{intervention}");
    let detail = call(s, resp, "GET", &base, None, 200);
    let list = detail["checklist"].as_array().unwrap();
    assert_eq!(list.len(), 2, "{detail}");
    call(s, resp, "POST", &format!("{base}/take"), None, 200);
    let refused = call(
        s,
        resp,
        "POST",
        &format!("{base}/complete"),
        Some(json!({"solution_report":"ok"})),
        409,
    );
    // L'opération obligatoire bloque avant tout, puis le temps passé manquerait.
    assert!(refused["message"].is_string());
    let me = call(s, resp, "GET", "/api/auth/me", None, 200);
    let user = me["user"]["id"].as_str().unwrap();
    call(
        s,
        resp,
        "PUT",
        &format!("{base}/technicians/{user}/time"),
        Some(json!({"duration_minutes":10})),
        200,
    );
    call(
        s,
        resp,
        "POST",
        &format!("{base}/complete"),
        Some(json!({"solution_report":"ok"})),
        409,
    );
    call(
        s,
        tech,
        "PUT",
        &format!("{base}/checklist/{}", list[0]["id"].as_str().unwrap()),
        Some(json!({"done":true,"note":"fait"})),
        200,
    );
    call(
        s,
        resp,
        "POST",
        &format!("{base}/complete"),
        Some(json!({"solution_report":"ok"})),
        200,
    );
    call(
        s,
        resp,
        "POST",
        &format!("{base}/reopen"),
        Some(json!({"reason":"essai"})),
        409,
    );
}

#[test]
fn import_complet_et_controles_d_acces() {
    let env = setup_with(
        "gmao-import",
        &[("APEX_MAINT_LLM_ALLOW_PRIVATE_NETWORKS", "127.0.0.1")],
    );
    let Env {
        s,
        admin,
        resp,
        tech,
        prod,
    } = &env;
    for cookie in [tech, prod] {
        upload(&env, cookie, "a.csv", b"code;name\nA;B\n", 403);
        call(s, cookie, "GET", "/api/imports", None, 403);
        call(s, cookie, "GET", "/api/imports/meta", None, 403);
        call(s, cookie, "GET", "/api/imports/assistance", None, 403);
    }
    assert_eq!(
        s.session_call("GET", "/api/imports", None, None).status,
        401
    );
    assert_eq!(
        s.session_call("GET", "/api/llm/config", None, None).status,
        401
    );
    for cookie in [resp, tech] {
        call(s, cookie, "GET", "/api/llm/config", None, 403);
        call(s, cookie, "POST", "/api/llm/test", None, 403);
    }
    upload(&env, resp, "a.exe", b"MZ\x90\x00", 415);

    // Fichier au-delà de la limite générale de 64 Kio.
    let mut csv = String::from("code;name;description\n");
    for n in 0..700 {
        csv.push_str(&format!("E-{n};Équipement {n};{}\n", "x".repeat(120)));
    }
    csv.push_str("=1+1;;\n");
    let site = call(s, resp, "GET", "/api/auth/me", None, 200)["site"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let job = upload(&env, resp, "equipements.csv", csv.as_bytes(), 201);
    assert_eq!(job["site_id"], site.as_str());
    let base = format!("/api/imports/{}", id(&job));
    call(s, resp, "POST", &format!("{base}/execute"), None, 409);
    let simulated = call(s, resp, "POST", &format!("{base}/simulate"), None, 200);
    assert_eq!(simulated["report"]["simulation"]["created"], 700);
    assert_eq!(simulated["report"]["simulation"]["errors"], 1);
    call(s, resp, "POST", &format!("{base}/execute"), None, 202);
    let mut done = Value::Null;
    for _ in 0..200 {
        done = call(s, resp, "GET", &base, None, 200);
        if done["status"] != "running" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["created_count"], 700);
    let rejects = s.session_call("GET", &format!("{base}/rejects"), Some(resp), None);
    assert_eq!(rejects.status, 200);
    assert!(rejects.text().contains("\"'=1+1\""), "{}", rejects.text());
    let undone = call(s, resp, "POST", &format!("{base}/rollback"), None, 200);
    assert_eq!(undone["report"]["rollback"]["undone"], 700);

    // Connecteur : clé jamais renvoyée, URL de métadonnées refusée.
    let config = |url: &str| {
        json!({"enabled":true,"provider":"compatible","model":"m","base_url":url,
            "api_key":"sk-tres-secret-0001","sample_rows":5,"anonymize":true,"timeout_seconds":5,"max_tokens":512})
    };
    call(
        s,
        admin,
        "PUT",
        "/api/llm/config",
        Some(config("http://169.254.169.254/latest")),
        400,
    );
    // Seule l'adresse autorisée par le serveur est acceptée sur le réseau local.
    for url in ["http://127.0.0.2:9/v1", "http://10.0.0.5:9/v1"] {
        let refused = call(s, admin, "PUT", "/api/llm/config", Some(config(url)), 400);
        assert!(refused["message"]
            .as_str()
            .unwrap()
            .contains("APEX_MAINT_LLM_ALLOW_PRIVATE_NETWORKS"));
    }
    call(
        s,
        admin,
        "PUT",
        "/api/llm/config",
        Some(config("http://127.0.0.1:9/v1")),
        200,
    );
    let view = s.session_call("GET", "/api/llm/config", Some(admin), None);
    assert!(!view.text().contains("sk-tres-secret"));
    assert!(view.text().contains("0001"));
    let tested = call(s, admin, "POST", "/api/llm/test", None, 200);
    assert_eq!(tested["ok"], false);
    // Connecteur injoignable : l'import reste utilisable.
    let job = upload(&env, resp, "z.csv", b"code;name\nZ1;Zone\n", 201);
    let assisted = call(
        s,
        resp,
        "POST",
        &format!("/api/imports/{}/assist", id(&job)),
        None,
        200,
    );
    assert_eq!(assisted["report"]["ai"]["used"], false);
    call(
        s,
        resp,
        "DELETE",
        &format!("/api/imports/{}", id(&job)),
        None,
        204,
    );
    assert!(!s.logs().contains("sk-tres-secret"));
    let audit = s.session_call("GET", "/api/audit?limit=200", Some(admin), None);
    assert!(!audit.text().contains("sk-tres-secret"));
}

#[test]
fn cloture_hors_ligne_refusee_avec_le_detail_puis_corrigee() {
    let env = setup("gmao-hors-ligne");
    let Env { s, resp, .. } = &env;
    let equipment = call(
        s,
        resp,
        "POST",
        "/api/equipments",
        Some(json!({"code":"HL-1","name":"Presse","criticality":"critical"})),
        201,
    );
    let plan = call(
        s,
        resp,
        "POST",
        "/api/maintenance/plans",
        Some(
            json!({"code":"HL1","title":"Graissage","equipment_id":id(&equipment),
            "frequency":"monthly","auto_generate":false,"anchor_date":"2027-01-01"}),
        ),
        201,
    );
    call(
        s,
        resp,
        "PUT",
        &format!("/api/maintenance/plans/{}/operations", id(&plan)),
        Some(
            json!({"operations":[{"label":"Consigner","required":true},{"label":"Graisser","required":false}]}),
        ),
        200,
    );
    let generated = call(
        s,
        resp,
        "POST",
        &format!("/api/maintenance/plans/{}/generate", id(&plan)),
        None,
        201,
    );
    let inter = id(&generated["intervention"]);
    let me = call(s, resp, "GET", "/api/auth/me", None, 200)["user"].clone();
    call(
        s,
        resp,
        "POST",
        &format!("/api/interventions/{inter}/take"),
        Some(json!({"technician_ids":[me["id"]]})),
        200,
    );

    let snapshot = call(s, resp, "GET", "/api/offline/snapshot", None, 200);
    let find = |list: &str, wanted: &str| {
        snapshot[list]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == wanted)
            .cloned()
            .unwrap_or_else(|| panic!("{wanted} absent de {list}"))
    };
    let local = find("interventions", &inter);
    let lines = local["checklist"].as_array().unwrap();
    assert_eq!(lines.len(), 2, "{local}");
    assert_eq!(lines[0]["required"], true);
    assert_eq!(
        find("equipments", &id(&equipment))["criticality"],
        "critical"
    );
    assert!(snapshot["zones"].is_array() && snapshot["failure_causes"].is_array());

    let complete = format!("/api/interventions/{inter}/complete");
    let send = |key: &str, body: Value| {
        let text = key.to_string();
        common::request_with_headers(
            s.port(),
            "POST",
            &complete,
            None,
            Some(&body),
            &[
                ("Cookie", resp.as_str()),
                ("Idempotency-Key", text.as_str()),
            ],
        )
        .unwrap()
    };
    let refused = send(
        "0b9e6c1e-1111-4222-8333-000000000001",
        json!({"solution_report":"Fait"}),
    );
    assert_eq!(refused.status, 409, "{}", refused.text());
    let body = refused.json();
    assert_eq!(body["code"], "completion_incomplete");
    let missing = body["missing"].as_array().unwrap();
    assert!(missing
        .iter()
        .any(|m| m["kind"] == "operation" && m["id"] == lines[0]["id"]));
    assert!(missing.iter().any(|m| m["id"] == "duration_minutes"));

    call(
        s,
        resp,
        "PUT",
        &format!(
            "/api/interventions/{inter}/technicians/{}/time",
            me["id"].as_str().unwrap()
        ),
        Some(json!({"duration_minutes":30})),
        200,
    );
    // Correction renvoyée sous une nouvelle clé, gamme comprise.
    let done = send(
        "0b9e6c1e-1111-4222-8333-000000000002",
        json!({"solution_report":"Fait","symptom":"Bruit",
            "checklist":[{"id":lines[0]["id"],"done":true,"note":"cadenas posé"}]}),
    );
    assert_eq!(done.status, 200, "{}", done.text());
    let detail = call(
        s,
        resp,
        "GET",
        &format!("/api/interventions/{inter}"),
        None,
        200,
    );
    assert_eq!(detail["status"], "completed");
    assert_eq!(detail["symptom"], "Bruit");
    assert_eq!(detail["checklist"][0]["note"], "cadenas posé");
    assert!(detail["checklist"][0]["done_at"].is_string());
}

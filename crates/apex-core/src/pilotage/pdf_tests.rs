//! Non-régression des PDF produits : fiche d'intervention, listes et rapports, relus par un
//! lecteur indépendant (voir `pdf_reader.rs`). Aucun fichier n'est écrit.
use super::*;
use crate::{
    interventions::{AssignedTechnician, Intervention, ParentRef, UserRef},
    referentiel::NamedRef,
    stock::InterventionPart,
};

#[path = "pdf_reader.rs"]
mod reader;

const ACCENTS: &str = "é è ê ë à â ç ù û ô î œ æ € ° « » — É À Ç Œ Æ l’atelier";

fn long_text(tag: &str, lines: usize) -> String {
    (1..=lines)
        .map(|i| {
            format!(
                "{tag} {i:03} : {ACCENTS}, contrôle détaillé de l’ensemble mécanique, resserrage \
                 au couple et vérification des jeux avant remise en service."
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn empty_sheet() -> Intervention {
    Intervention {
        id: "i".into(),
        site_id: "s".into(),
        code: "DI-2026-0001".into(),
        title: "Contrôle".into(),
        description: None,
        r#type: "hors_equipement".into(),
        priority: "low".into(),
        status: "open".into(),
        machine_state: "FONCTIONNEL".into(),
        equipment_id: None,
        parent_id: None,
        reported_by_id: "u".into(),
        reported_at: "2026-12-01T08:30:00Z".into(),
        started_at: None,
        completed_at: None,
        duration_minutes: None,
        solution_report: None,
        cancelled_at: None,
        cancelled_by_id: None,
        cancel_reason: None,
        created_at: String::new(),
        updated_at: String::new(),
        equipment: None,
        reported_by: None,
        cancelled_by: None,
        parent: None,
        technicians: Vec::new(),
        sub_interventions_count: 0,
        documents_count: 0,
        approval: "approved".into(),
        planned_start: None,
        planned_minutes: None,
        symptom: None,
        cause: None,
        remedy: None,
        failure_cause_id: None,
        failure_cause_label: None,
        parts_cost_cents: 0,
        labor_cost_cents: 0,
        checklist: None,
        sub_interventions: None,
        maintenance_plan: None,
        maintenance_occurrence: None,
    }
}

fn technician(name: &str, lead: bool, minutes: Option<i64>) -> AssignedTechnician {
    AssignedTechnician {
        user_id: name.into(),
        display_name: name.into(),
        username: name.into(),
        is_lead: lead,
        assigned_at: String::new(),
        duration_minutes: minutes,
    }
}

fn part(i: i64) -> InterventionPart {
    InterventionPart {
        id: i.to_string(),
        site_id: "s".into(),
        intervention_id: "i".into(),
        part_id: "p".into(),
        location_id: "l".into(),
        quantity: 2,
        unit_price_cents: 61_725,
        movement_id: "m".into(),
        created_at: String::new(),
        part_reference: format!("RÉF-{i:03}-ROULEMENT-À-BILLES-SKF6204"),
        part_name: format!("Pièce n° {i} : joint d’étanchéité Ø 40 mm « renforcé »"),
        location_code: "MAG-A1".into(),
        location_name: "Magasin".into(),
    }
}

/// Fiche remplie, gamme de 60 opérations, textes sur plusieurs pages et mot sans espace.
fn full_sheet() -> Intervention {
    let checklist: Vec<Value> = (1..=60)
        .map(|i| {
            let done = i % 3 != 0;
            json!({
                "id": format!("c{i}"),
                "position": i,
                "label": format!("Opération {i:02} : vérifier l’état du carter (œillet, écrou)"),
                "required": i % 2 == 0,
                "done_at": done.then_some("2026-12-02T10:15:00Z"),
                "done_by_name": done.then_some("Hélène Lefèvre"),
                "note": (i % 5 == 0).then(|| format!("Note {i:02} : jeu mesuré à 0,05 mm — conforme")),
            })
        })
        .collect();
    let mut sheet = empty_sheet();
    sheet.title = format!("Fuite sur la pompe : {ACCENTS}");
    sheet.description = Some(long_text("Description", 4));
    sheet.r#type = "corrective".into();
    sheet.priority = "critical".into();
    sheet.status = "completed".into();
    sheet.machine_state = "ARRET".into();
    sheet.approval = "pending".into();
    sheet.equipment = Some(NamedRef {
        id: "e".into(),
        code: "PMP-01".into(),
        name: "Pompe d’alimentation du réacteur".into(),
    });
    sheet.parent = Some(ParentRef {
        id: "p".into(),
        code: "DI-2026-0000".into(),
        title: "Arrêt de ligne".into(),
    });
    sheet.reported_by = Some(UserRef {
        id: "u".into(),
        display_name: "Gaël Müller".into(),
    });
    sheet.planned_start = Some("2026-12-02T08:00:00Z".into());
    sheet.planned_minutes = Some(45);
    sheet.started_at = Some("2026-12-02T08:05:00Z".into());
    sheet.completed_at = Some("2026-12-02T11:20:00Z".into());
    sheet.duration_minutes = Some(195);
    sheet.solution_report = Some(long_text("Compte-rendu", 90));
    sheet.symptom = Some("- Fuite au presse-étoupe\n+ bruit anormal".into());
    sheet.cause = Some(format!("Usure du joint {}FIN", "Z".repeat(400)));
    sheet.remedy = Some("Remplacement du joint et de la bague".into());
    sheet.failure_cause_label = Some("Usure mécanique".into());
    sheet.technicians = vec![
        technician("Hélène Lefèvre", true, Some(150)),
        technician("José Ibáñez", false, Some(45)),
        technician("Zoë Coërs", false, None),
    ];
    sheet.documents_count = 2;
    sheet.labor_cost_cents = 11_700;
    sheet.checklist = Some(Value::Array(checklist));
    let mut sub = empty_sheet();
    sub.code = "DI-2026-0002".into();
    sub.title = "Sous-travail d’électricité".into();
    sheet.sub_interventions = Some(vec![sub]);
    sheet.maintenance_plan = Some(json!({"id":"m","code":"PM-7","title":"Graissage trimestriel"}));
    sheet.maintenance_occurrence = Some(json!({"due_date":"2026-12-05","due_counter":null}));
    sheet
}

#[test]
fn fiche_complete_contenu_structure_et_sauts_de_page() {
    let sheet = full_sheet();
    let parts: Vec<_> = (1..=30).map(part).collect();
    let url = "https://maint.example.test/#/maintenance/m";
    let bytes = intervention_sheet(&sheet, Some(&parts), Some(url)).unwrap();
    reader::sample("fiche-complete", &bytes);
    let document = reader::read(&bytes);
    assert!(document.pages() >= 4, "{} pages", document.pages());
    assert!(document.sizes.iter().all(|(w, h)| h > w));
    for expected in [
        "Fiche d'intervention DI-2026-0001",
        ACCENTS,
        sheet.description.as_deref().unwrap(),
        sheet.solution_report.as_deref().unwrap(),
        sheet.cause.as_deref().unwrap(),
        "- Fuite au presse-étoupe",
        "+ bruit anormal",
        "Symptôme",
        "Cause",
        "Remède",
        "Famille de cause",
        "Usure mécanique",
        "Corrective",
        "Critique",
        "Clôturée",
        "Demande à qualifier",
        "À l'arrêt",
        "PMP-01 — Pompe d’alimentation du réacteur",
        "DI-2026-0000 — Arrêt de ligne",
        "PM-7 — Graissage trimestriel",
        "05/12/2026",
        "Gaël Müller",
        url,
        "Durée prévue45 min",
        "195 min (3 h 15)",
        "Gamme opératoire (40 sur 60 opérations réalisées)",
        "Hélène LefèvreResponsable150 min (2 h 30)",
        "José IbáñezIntervenant45 min",
        "Zoë CoërsIntervenantNon renseigné",
        "Temps total195 min (3 h 15)",
        "DI-2026-0002Sous-travail d’électricitéOuverte",
        "Coût des pièces37 035,00 €",
        "Coût de la main-d'œuvre117,00 €",
        "Coût total37 152,00 €",
        "617,25 €1 234,50 €",
    ] {
        document.assert_contains(expected);
    }
    for i in 1..=60 {
        document.assert_contains(&format!("Opération {i:02} : vérifier l’état du carter"));
    }
    document.assert_contains("Note 60 : jeu mesuré à 0,05 mm — conforme");
    let done_at = when("2026-12-02T10:15:00Z");
    // Opération obligatoire et faite, avec date et auteur.
    document.assert_contains(&format!("(œillet, écrou)OuiOui{done_at}Hélène Lefèvre"));
    // Opération non faite : ni date ni auteur.
    document.assert_contains(
        "Opération 03 : vérifier l’état du carter (œillet, écrou)NonNon4Opération 04",
    );
    for part in &parts {
        document.assert_contains(&part.part_reference);
        document.assert_contains(&part.part_name);
    }
    // Ni code anglais ni centimes bruts, et aucun caractère remplacé.
    let text = document.text();
    for raw in [
        "corrective",
        "critical",
        "completed",
        "ARRET",
        "pending",
        "approved",
        "_cents",
        "_id",
        "61725",
        "11700",
        "?",
    ] {
        assert!(!text.contains(raw), "{raw}");
    }
    // Les en-têtes de tableau sont répétés, et aucun titre de section ne finit une page.
    for page in 0..document.pages() {
        let text = document.page_text(page);
        assert!(!text.is_empty());
        if text.contains("Opération2") || text.contains("(œillet") {
            assert!(text.contains("N°OpérationObligatoireFaite"), "page {page}");
        }
        if text.contains("Pièceno") || text.contains("RÉF-") {
            assert!(
                text.contains("RéférenceDésignationEmplacement"),
                "page {page}"
            );
        }
        let last = document
            .lines
            .iter()
            .rfind(|l| l.page == page)
            .unwrap()
            .text
            .as_str();
        for heading in ["Dates et durées", "Coûts", "Pièces consommées", "Gamme"] {
            assert!(!last.starts_with(heading), "titre orphelin : {last}");
        }
    }
}

#[test]
fn fiche_sans_permission_stock_sans_piece_ni_cout() {
    let mut sheet = full_sheet();
    sheet.parts_cost_cents = 3_703_500;
    let document = reader::read(&intervention_sheet(&sheet, None, None).unwrap());
    let text = document.text();
    for hidden in [
        "Coût",
        "Piècesconsommées",
        "RÉF-",
        "117,00",
        "37035",
        "Prixunitaire",
        "Lienvers",
    ] {
        assert!(!text.contains(hidden), "{hidden}");
    }
    document.assert_contains("Gamme opératoire");
}

#[test]
fn fiche_aux_champs_vides() {
    let bytes = intervention_sheet(&empty_sheet(), Some(&[]), None).unwrap();
    reader::sample("fiche-vide", &bytes);
    let document = reader::read(&bytes);
    for expected in [
        "Hors équipement",
        "ÉquipementAucun",
        "SymptômeNon renseigné",
        "CauseNon renseigné",
        "RemèdeNon renseigné",
        "Famille de causeNon renseigné",
        "Terminée leNon renseigné",
        "GammeAucune opération",
        "Aucun intervenant",
        "Aucune pièce consommée",
        "Coût total0,00 €",
    ] {
        document.assert_contains(expected);
    }
    let text = document.text();
    assert!(!text.contains("Description") && !text.contains("Sous-interventions"));
}

fn export(name: &str, rows: &[Value], landscape: bool) -> Vec<u8> {
    let (headers, data) = table(name, rows);
    pdf(name, &headers, &data, landscape).unwrap()
}

#[test]
fn listes_francaises_sur_plusieurs_pages() {
    let row = |i: usize| {
        json!({
            "id": "x", "code": format!("DI-{i:04}"), "title": format!("=Panne n° {i} : {ACCENTS}"),
            "name": format!("-Désignation {i}"), "type": "corrective", "priority": "high",
            "status": "in_progress", "machine_state": "DEGRADE", "frequency": "monthly",
            "movement_type": "out", "unit": "boite", "unit_price_cents": 123_456,
            "reference": format!("REF-{i:04}"), "part_reference": format!("REF-{i:04}"),
            "part_name": "Courroie", "location_code": "A1", "quantity": 3, "is_low_stock": true,
            "solution_report": null, "reported_at": "2026-12-01T08:30:00Z",
            "next_due_date": "2027-01-31", "active": false,
            "equipment": {"code": "E-1", "name": "Presse"},
        })
    };
    let rows: Vec<_> = (0..120).map(row).collect();
    for (name, title, column) in [
        ("interventions", "Liste des interventions", "DI-"),
        ("equipments", "Liste des équipements", "DI-"),
        ("parts", "Liste des pièces", "REF-"),
        ("stock", "État du stock", "REF-"),
        ("movements", "Mouvements de stock", "REF-"),
        (
            "maintenance_plans",
            "Plans de maintenance préventive",
            "DI-",
        ),
    ] {
        let bytes = export(name, &rows, true);
        reader::sample(&format!("liste-{name}"), &bytes);
        let document = reader::read(&bytes);
        assert!(document.pages() > 3, "{name}");
        assert!(document.sizes.iter().all(|(w, h)| w > h));
        document.assert_contains(title);
        for i in 0..120 {
            document.assert_contains(&format!("{column}{i:04}"));
        }
        let text = document.text();
        for raw in [
            "corrective",
            "in_progress",
            "DEGRADE",
            "monthly",
            "boite",
            "123456",
            "'",
            "?",
        ] {
            // « Nom de l'équipement » porte une apostrophe droite.
            assert!(raw == "'" || !text.contains(raw), "{name} : {raw}");
        }
        assert!(!text.contains("'=") && !text.contains("'-"), "{name}");
    }
    let parts = reader::read(&export("parts", &rows[..1], true));
    parts.assert_contains("Prix unitaire1 234,56 €");
    parts.assert_contains("UnitéBoîte");
    parts.assert_contains("Stock basOui");
    let empty = reader::read(&export("equipments", &[], true));
    assert_eq!(empty.text(), reader::squash("Liste des équipements"));
}

#[test]
fn rapports_titres_et_libelles_francais() {
    let summary = json!({
        "section": "Synthèse", "response_mean_minutes": 12.345, "response_median_minutes": 10,
        "parts_cost_cents": 150_000, "labor_cost_cents": 5_000, "total_cost_cents": 155_000,
        "value_cents": 99, "failures": 2, "closed_failures": 1, "downtime_minutes": 30,
        "mttr_minutes": 30, "mtbf_minutes": 100, "no_failures": false, "message": null,
        "due_count": 4, "on_time_count": 3, "compliance_percent": 75.0, "backlog": 5,
        "pending_requests": 1, "overdue": 2, "preventive_overdue": 1, "preventive_completed": 3,
        "corrective_completed": 2, "preventive_ratio_percent": 60.0,
        "availability_percent": 99.5,
    });
    let item = json!({
        "section": "Détail", "equipment_id": "x", "equipment_code": "E-1",
        "equipment_name": "Presse à injecter", "user_id": "u", "user_display_name": "Zoé",
        "cost_cents": 1_234, "duration_minutes": 60, "reference": "R1", "name": "Joint",
        "quantity": 1, "unit_price_cents": 500, "threshold": 2, "low": true, "part_id": "p",
        "key": "Ouverte", "count": 7,
    });
    let rows = [summary, item];
    for (name, title) in [
        ("activity", "Rapport d'activité"),
        ("reliability", "Rapport de fiabilité"),
        ("preventive", "Rapport de maintenance préventive"),
        ("costs", "Rapport des coûts"),
        ("stock", "Rapport de stock"),
        ("kpi", "Indicateurs de maintenance"),
    ] {
        let (headers, data) = table("rapport", &rows);
        let bytes = pdf(name, &headers, &data, false).unwrap();
        if name == "kpi" {
            reader::sample("rapport-kpi", &bytes);
        }
        let document = reader::read(&bytes);
        document.assert_contains(title);
        document.assert_contains("Coût total1 550,00 €");
        document.assert_contains("Coût12,34 €");
        // Aucune clé technique en guise de libellé.
        assert!(!document.text().contains('_'), "{}", document.text());
    }
}

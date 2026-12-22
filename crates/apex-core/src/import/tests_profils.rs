//! En-têtes FR et EN par préréglage, confusions à éviter et détection de la GMAO.
//! Les en-têtes sont fictifs ou issus de documentations publiques : aucun export réel.

use super::*;

fn mapping(profile_key: &str, entity_key: &str, headers: &[&str]) -> Vec<Option<&'static str>> {
    let headers: Vec<String> = headers.iter().map(|h| h.to_string()).collect();
    map_columns(
        entity(entity_key).unwrap(),
        profile(profile_key).unwrap(),
        &headers,
        &[],
    )
    .into_iter()
    .map(|m| m.map(|m| m.field))
    .collect()
}

/// Vérifie chaque couple (en-tête, champ attendu) d'un même tableau.
fn check(profile_key: &str, entity_key: &str, columns: &[(&str, &str)]) {
    let headers: Vec<&str> = columns.iter().map(|c| c.0).collect();
    let expected: Vec<Option<&str>> = columns.iter().map(|c| Some(c.1)).collect();
    assert_eq!(
        mapping(profile_key, entity_key, &headers),
        expected,
        "{profile_key}/{entity_key} : {headers:?}"
    );
}

fn detected(headers: &[&str]) -> &'static str {
    detect_profile(headers.iter().copied())
}

#[test]
fn generique_fr_et_en() {
    check(
        "generic",
        "equipment",
        &[
            ("Code équipement", "code"),
            ("Libellé équipement", "name"),
            ("Équipement supérieur", "parent"),
            ("Poste technique", "line"),
            ("Indicateur ABC", "criticality"),
        ],
    );
    check(
        "generic",
        "equipment",
        &[
            ("Equipment Number", "code"),
            ("Equipment Description", "name"),
            ("Superior Equipment", "parent"),
            ("Functional Location", "line"),
            ("Model Number", "model"),
            ("Manufacturer Serial Number", "serial_number"),
        ],
    );
    check(
        "generic",
        "part",
        &[
            ("Référence article", "reference"),
            ("Désignation article", "name"),
            ("Unité de mesure", "unit"),
            ("Prix moyen pondéré", "unit_price"),
            ("Stock disponible", "quantity"),
            ("Stock min", "alert_threshold"),
        ],
    );
    check(
        "generic",
        "intervention",
        &[
            ("N° intervention", "code"),
            ("Objet de l'intervention", "title"),
            ("Type de maintenance", "type"),
            ("Degré d'urgence", "priority"),
            ("Statut OT", "status"),
            ("Date de déclaration", "reported_at"),
            ("Date début réelle", "started_at"),
            ("Date de fin", "completed_at"),
        ],
    );
}

#[test]
fn mobility_work_fr_et_en() {
    check(
        "mobility_work",
        "intervention",
        &[
            ("Tâche", "title"),
            ("Date de la tâche", "reported_at"),
            ("Durée réalisée", "duration_minutes"),
            ("Intervenants", "technician"),
            ("Type de tâche", "type"),
        ],
    );
    check(
        "mobility_work",
        "intervention",
        &[
            ("Equipment name", "equipment"),
            ("Intervention date", "reported_at"),
            ("Description of interventions", "title"),
            ("Name of those assigned to the intervention", "technician"),
        ],
    );
    assert_eq!(
        detected(&["Tâche", "Date de la tâche", "Durée réalisée"]),
        "mobility_work"
    );
}

#[test]
fn carl_fr_et_balises_mr() {
    check(
        "carl",
        "equipment",
        &[
            ("Code bien", "code"),
            ("Libellé bien", "name"),
            ("Bien père", "parent"),
        ],
    );
    check(
        "carl",
        "intervention",
        &[
            ("mr_code", "code"),
            ("mr_description", "title"),
            ("mr_material", "equipment"),
            ("mr_workPriority", "priority"),
            ("mr_status", "status"),
            ("mr_symptom", "symptom"),
        ],
    );
    assert_eq!(
        detected(&["mr_code", "mr_description", "mr_material"]),
        "carl"
    );
    assert_eq!(
        detected(&["Code bien", "Libellé bien", "Bien père"]),
        "carl"
    );
}

#[test]
fn coswin_mainti4_dimo_fr_et_en() {
    check(
        "coswin",
        "intervention",
        &[
            ("Numéro bon de travail", "code"),
            ("Libellé bon de travail", "title"),
        ],
    );
    check(
        "mainti4",
        "equipment",
        &[("Code matériel", "code"), ("Libellé matériel", "name")],
    );
    check(
        "dimomaint",
        "intervention",
        &[
            ("Numéro intervention", "code"),
            ("Objet intervention", "title"),
        ],
    );
    // Les mêmes préréglages lisent des intitulés anglais courants.
    for key in ["coswin", "mainti4", "dimomaint"] {
        check(
            key,
            "intervention",
            &[
                ("Work Order Number", "code"),
                ("Work Order Title", "title"),
                ("Work Order Status", "status"),
                ("Created Date", "reported_at"),
                ("Completed Date", "completed_at"),
            ],
        );
    }
    assert_eq!(
        detected(&[
            "Description équipement",
            "Équipement père",
            "Description OT"
        ]),
        "coswin"
    );
    assert_eq!(
        detected(&["Code matériel", "Libellé matériel", "Numéro BT"]),
        "mainti4"
    );
    assert_eq!(
        detected(&[
            "Désignation matériel",
            "Objet intervention",
            "Numéro intervention"
        ]),
        "dimomaint"
    );
}

#[test]
fn sap_pm_fr_et_en() {
    check(
        "sap_pm",
        "intervention",
        &[
            ("Ordre", "code"),
            ("Désignation", "title"),
            ("Type d'ordre", "type"),
            ("Statut système", "status"),
            ("Équipement", "equipment"),
        ],
    );
    check(
        "sap_pm",
        "intervention",
        &[
            ("Order", "code"),
            ("Description", "title"),
            ("Order Type", "type"),
            ("System Status", "status"),
            ("Created On", "reported_at"),
        ],
    );
    check(
        "sap_pm",
        "equipment",
        &[
            ("Equipment", "code"),
            ("Description", "name"),
            ("Functional Location", "line"),
        ],
    );
    assert_eq!(
        detected(&["Order Type", "System Status", "Functional Location"]),
        "sap_pm"
    );
    assert_eq!(
        detected(&["Type d'ordre", "Statut système", "Poste technique"]),
        "sap_pm"
    );
}

#[test]
fn maintainx_export_documente() {
    check(
        "maintainx",
        "intervention",
        &[
            ("ID", "code"),
            ("Title", "title"),
            ("Status", "status"),
            ("Priority", "priority"),
            ("Work Type", "type"),
            ("Assigned to", "technician"),
            ("Created on", "reported_at"),
            ("Started on", "started_at"),
            ("Completed on", "completed_at"),
            ("Asset", "equipment"),
        ],
    );
    check(
        "maintainx",
        "equipment",
        &[
            ("Name", "name"),
            ("QR/Barcode", "code"),
            ("Criticality", "criticality"),
            ("Serial Number", "serial_number"),
        ],
    );
    check(
        "maintainx",
        "part",
        &[
            ("Name", "name"),
            ("Part Numbers", "reference"),
            ("Unit Cost", "unit_price"),
            ("Minimum Quantity", "alert_threshold"),
            ("Quantity", "quantity"),
        ],
    );
    assert_eq!(
        detected(&[
            "Title",
            "Teams Assigned to",
            "Planned Start Date",
            "Time to Complete"
        ]),
        "maintainx"
    );
    // Export de rapport francisé : non documenté, le générique suffit.
    check(
        "maintainx",
        "intervention",
        &[("Titre", "title"), ("Date de création", "reported_at")],
    );
}

#[test]
fn upkeep_modele_documente() {
    check(
        "upkeep",
        "intervention",
        &[
            ("Work Order ID", "code"),
            ("Work Order Title", "title"),
            ("Work Order Description", "description"),
            ("Work Order Status", "status"),
            ("Start Date (Date)", "started_at"),
            ("Completed On (Date)", "completed_at"),
            ("Priority", "priority"),
            ("Assigned To Email", "technician"),
            ("Asset Name", "equipment"),
        ],
    );
    check(
        "upkeep",
        "part",
        &[
            ("Name", "name"),
            ("Part Number", "reference"),
            ("Quantity", "quantity"),
            ("Cost per Unit", "unit_price"),
            ("Minimum Quantity", "alert_threshold"),
        ],
    );
    assert_eq!(
        detected(&["Work Order Title", "Due Date (Date)", "Assigned To Email"]),
        "upkeep"
    );
    // Intitulés français : reconnus par les synonymes génériques.
    check(
        "upkeep",
        "intervention",
        &[("Objet", "title"), ("Date de création", "reported_at")],
    );
}

#[test]
fn fiix_noms_internes_et_libelles() {
    check(
        "fiix",
        "equipment",
        &[("strCode", "code"), ("strName", "name")],
    );
    check(
        "fiix",
        "equipment",
        &[("Asset Code", "code"), ("Asset Name", "name")],
    );
    check(
        "fiix",
        "equipment",
        &[("Code équipement", "code"), ("Nom équipement", "name")],
    );
    assert_eq!(detected(&["strCode", "strName", "strMake"]), "fiix");
}

#[test]
fn en_tetes_banals_ne_designent_aucun_logiciel() {
    for headers in [
        &[
            "Title",
            "Asset",
            "Assigned to",
            "Created on",
            "Completed on",
        ][..],
        &["Name", "Barcode", "Description", "Status", "Priority"],
        &["Part Number", "Part Name", "Quantity in Stock", "Location"],
        &["Code équipement", "Code article", "Libellé article"],
        &["Equipment", "Description", "Order", "Notification"],
        // Deux en-têtes distinctifs seulement.
        &["Code bien", "Libellé bien", "Nom"],
    ] {
        assert_eq!(detected(headers), "generic", "{headers:?}");
    }
}

#[test]
fn alias_ambigus_ne_detournent_pas_les_colonnes() {
    for (entity_key, header, forbidden) in [
        ("intervention", "Due Date (Date)", "reported_at"),
        ("intervention", "Date d'échéance", "reported_at"),
        ("intervention", "Planned Start Date", "started_at"),
        ("intervention", "Date de fin prévue", "completed_at"),
        ("intervention", "Time (Hours)", "duration_minutes"),
        ("intervention", "Temps passé (h)", "duration_minutes"),
        ("intervention", "Estimated Time", "duration_minutes"),
        ("part", "Maximum Quantity", "quantity"),
        ("part", "Reserved Quantity", "quantity"),
        ("part", "Total Cost", "unit_price"),
    ] {
        assert_ne!(
            mapping("generic", entity_key, &[header]),
            [Some(forbidden)],
            "{header}"
        );
    }
    // Une échéance présente avant la date de création ne prend pas sa place.
    assert_eq!(
        mapping("generic", "intervention", &["Due Date", "Created on"]),
        [None, Some("reported_at")]
    );
}

#[test]
fn valeurs_fr_et_en() {
    for (table, raw, expected) in [
        (PRIORITIES, "1-Very high", "critical"),
        (PRIORITIES, "None", "medium"),
        (PRIORITIES, "Très élevée", "critical"),
        (CRITICALITIES, "Important", "high"),
        (CRITICALITIES, "Normal", "medium"),
        (EQUIPMENT_STATUSES, "In Service", "operational"),
        (EQUIPMENT_STATUSES, "Indisponible", "out_of_service"),
        (INTERVENTION_STATUSES, "CRTD", "open"),
        (INTERVENTION_STATUSES, "Complete", "completed"),
        (INTERVENTION_STATUSES, "Soldée", "completed"),
        (INTERVENTION_STATUSES, "On Hold", "in_progress"),
        (INTERVENTION_TYPES, "Reactive", "corrective"),
        (INTERVENTION_TYPES, "Maintenance préventive", "preventive"),
        (UNITS, "Units", "piece"),
        (UNITS, "KGS", "kg"),
    ] {
        assert_eq!(enum_value(table, raw), Some(expected), "{raw}");
    }
    // Valeurs ambiguës : à faire correspondre à la main.
    assert_eq!(enum_value(INTERVENTION_TYPES, "Other"), None);
    assert_eq!(enum_value(EQUIPMENT_STATUSES, "Do Not Track"), None);
    assert_eq!(enum_value(INTERVENTION_STATUSES, "REL CNF PRT"), None);
}

//! Moteur d'auto-analyse local : description des entités importables, synonymes métier FR/EN,
//! préréglages par GMAO d'origine, correspondance des colonnes et des valeurs.

use chrono::{Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use serde::Serialize;

/// Nature d'un champ, pour l'analyse du contenu et la conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Code,
    Int,
    Decimal,
    Date,
    DateTime,
    Email,
    /// Liste fermée : (valeur, synonymes normalisés séparés par « | »).
    Enum(&'static [(&'static str, &'static str)]),
}

#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub required: bool,
    pub kind: Kind,
    /// Synonymes d'en-tête normalisés, séparés par « | ».
    pub synonyms: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct Entity {
    pub key: &'static str,
    pub label: &'static str,
    /// Noms de feuille, de liste ou de fichier qui désignent cette entité.
    pub names: &'static str,
    pub fields: &'static [Field],
}

const fn f(
    key: &'static str,
    label: &'static str,
    required: bool,
    kind: Kind,
    synonyms: &'static str,
) -> Field {
    Field {
        key,
        label,
        required,
        kind,
        synonyms,
    }
}

pub const PRIORITIES: &[(&str, &str)] = &[
    ("low", "low|basse|faible|mineure|minor|p4|4 low"),
    ("medium", "medium|moyenne|normale|normal|moyen|standard|p3|3 medium|none|aucune"),
    (
        "high",
        "high|haute|elevee|importante|majeure|major|p2|forte|2 high",
    ),
    (
        "critical",
        "critical|critique|urgente|urgent|immediate|bloquante|highest|p1|tres haute|tres elevee|very high|1 very high",
    ),
];
pub const CRITICALITIES: &[(&str, &str)] = &[
    ("low", "low|faible|basse|c|3|mineure"),
    ("medium", "medium|moyenne|normale|normal|b|2"),
    ("high", "high|haute|forte|elevee|importante|important"),
    ("critical", "critical|critique|vitale|a|1|aa"),
];
pub const EQUIPMENT_STATUSES: &[(&str, &str)] = &[
    (
        "operational",
        "operational|operationnel|en service|actif|active|running|online|ok|marche|en marche|fonctionnel|in service|disponible",
    ),
    ("degraded", "degraded|degrade|mode degrade|partiel|warning"),
    (
        "out_of_service",
        "out of service|hors service|arret|a l arret|en panne|inactif|inactive|offline|down|hs|indisponible|rebut|reforme|scrapped|decommissioned",
    ),
];
pub const INTERVENTION_STATUSES: &[(&str, &str)] = &[
    (
        "open",
        "open|ouvert|ouverte|nouveau|new|a faire|to do|todo|en attente|pending|planifie|scheduled|demande|created|cree|lance|a planifier|planned|assigned|affecte|crtd|rel|ouvr|lanc",
    ),
    (
        "in_progress",
        "in progress|en cours|started|demarre|wip|in work|on hold|suspendu|en cours de realisation",
    ),
    (
        "completed",
        "completed|complete|done|termine|terminee|clos|close|closed|cloture|cloturee|realise|fait|resolved|resolu|solde|soldee|terminees|realisee|teco|clsd|tclo|clot|finished",
    ),
    (
        "cancelled",
        "cancelled|canceled|annule|annulee|rejete|rejected|abandonne",
    ),
];
pub const INTERVENTION_TYPES: &[(&str, &str)] = &[
    (
        "corrective",
        "corrective|correctif|curative|curatif|depannage|panne|breakdown|reactive|repair|reparation|pm01|cm|corrective maintenance|maintenance corrective",
    ),
    (
        "preventive",
        "preventive|preventif|systematique|conditionnel|planned|inspection|ronde|pm02|pm|graissage|controle|preventive maintenance|maintenance preventive|conditionnelle|previsionnel|predictive|systematic",
    ),
    ("a_posteriori", "a posteriori|a_posteriori|posteriori"),
    (
        "hors_equipement",
        "hors equipement|hors_equipement|amelioration|travaux neufs|divers|general",
    ),
];
pub const UNITS: &[(&str, &str)] = &[
    (
        "piece",
        "piece|pieces|pce|pc|pcs|u|un|unite|unites|unit|units|each|ea|st|nb|ud|unt",
    ),
    ("metre", "metre|metres|m|ml|meter|meters|mtr"),
    ("litre", "litre|litres|l|liter|liters|lt"),
    (
        "kg",
        "kg|kilo|kilos|kgs|kilogramme|kilogrammes|kilogram|kilograms",
    ),
    ("lot", "lot|lots|set|jeu|kit|ensemble"),
    ("boite", "boite|boites|bte|box|carton|paquet|pack|sachet"),
];
pub const LOCATION_KINDS: &[(&str, &str)] = &[
    ("magasin", "magasin|warehouse|store|storeroom|depot|stock"),
    ("allee", "allee|aisle|travee|zone|row"),
    (
        "rack",
        "rack|etagere|rayonnage|shelf|shelving|armoire|cabinet",
    ),
    ("bac", "bac|bin|casier|tiroir|case|emplacement|drawer|box"),
];
pub const ROLES: &[(&str, &str)] = &[
    (
        "technicien",
        "technicien|technician|tech|mecanicien|electricien|intervenant|maintenance",
    ),
    (
        "responsable",
        "responsable|manager|chef|superviseur|supervisor|planner|methodes",
    ),
    (
        "production",
        "production|operateur|operator|demandeur|requester|requestor|user|utilisateur",
    ),
];
pub const FREQUENCIES: &[(&str, &str)] = &[
    (
        "daily",
        "daily|quotidien|quotidienne|journalier|journaliere|jour",
    ),
    ("weekly", "weekly|hebdomadaire|hebdo|semaine"),
    ("monthly", "monthly|mensuel|mensuelle|mois"),
    ("quarterly", "quarterly|trimestriel|trimestrielle|trimestre"),
    ("yearly", "yearly|annual|annuel|annuelle|an|annee"),
    (
        "interval_days",
        "interval days|interval_days|intervalle|jours|days|periodique",
    ),
];

use Kind::{Code, Date, DateTime, Decimal, Email, Enum, Int, Text};

/// Colonne de rattachement d'une ligne à un site, commune aux entités importables.
const SITE: Field = f(
    "site",
    "Site (nom, ou code d'un site du fichier)",
    false,
    Text,
    "site|nom du site|nom site|code site|site code|site name|usine|etablissement|swerk",
);

/// Entités dans l'ordre d'exécution : chacune ne dépend que des précédentes.
pub const ENTITIES: &[Entity] = &[
    Entity {
        key: "site",
        label: "Sites",
        names: "sites|site|usines|usine|etablissements|etablissement",
        fields: &[
            f("code", "Code (référence dans ce fichier)", false, Code, "code|code site|site code|code usine|ref"),
            f("name", "Nom", true, Text, "nom du site|nom site|site name|nom|libelle|designation|name|site|usine|etablissement"),
        ],
    },
    Entity {
        key: "zone",
        label: "Zones et ateliers",
        names: "zones|zone|ateliers|atelier|areas|area|secteurs",
        fields: &[
            f("code", "Code", true, Code, "code|code zone|code atelier|zone code|area code|ref"),
            f("name", "Nom", true, Text, "nom|libelle|designation|name|zone|atelier|area|secteur|description"),
            SITE,
        ],
    },
    Entity {
        key: "production_line",
        label: "Lignes de production",
        names: "lignes|ligne|lines|production lines|lignes de production",
        fields: &[
            f("code", "Code", true, Code, "code|code ligne|line code|ref ligne"),
            f("name", "Nom", true, Text, "nom|libelle|designation|name|ligne|line|line name|nom de la ligne"),
            f("zone", "Zone / atelier", false, Text, "zone|atelier|area|secteur|batiment|building"),
            f("description", "Description", false, Text, "description|commentaire|notes"),
            SITE,
        ],
    },
    Entity {
        key: "location",
        label: "Emplacements de stock",
        names: "emplacements|emplacement|locations|bins|magasins",
        fields: &[
            f("code", "Code", true, Code, "code|code emplacement|location code|bin|adresse magasin"),
            f("name", "Nom", true, Text, "nom|libelle|designation|name|emplacement|location"),
            f("kind", "Type d'emplacement", false, Enum(LOCATION_KINDS), "type|kind|niveau|categorie"),
            f("parent", "Emplacement parent (code)", false, Text, "parent|code parent|parent code|magasin|contenu dans"),
            SITE,
        ],
    },
    Entity {
        key: "supplier",
        label: "Fournisseurs",
        names: "fournisseurs|fournisseur|suppliers|supplier|vendors|vendor|tiers",
        fields: &[
            f("name", "Raison sociale", true, Text, "nom|raison sociale|fournisseur|name|supplier|supplier name|vendor|vendor name|societe|company|name1|libelle"),
            f("contact_name", "Contact", false, Text, "contact|contact name|interlocuteur|nom contact"),
            f("email", "E-mail", false, Email, "email|e mail|mail|courriel|adresse mail"),
            f("phone", "Téléphone", false, Text, "telephone|tel|phone|phone number|mobile"),
            f("address", "Adresse", false, Text, "adresse|address|rue|adresse postale"),
            f("website", "Site web", false, Text, "site web|website|url|web|site internet"),
            f("notes", "Notes", false, Text, "notes|commentaire|commentaires|remarques"),
            SITE,
        ],
    },
    Entity {
        key: "equipment",
        label: "Équipements",
        names: "equipements|equipement|equipments|equipment|assets|asset|materiels|materiel|machines|parc|biens",
        fields: &[
            f("code", "Code", true, Code, "code|code equipement|code materiel|code bien|code actif|asset code|asset tag|tag|equipment code|repere|numero equipement|equnr|strcode|matricule|reference|numero materiel|code machine|equipment number"),
            f("name", "Nom", true, Text, "nom|libelle|designation|name|asset name|equipment name|equipement|materiel|eqktx|strname|intitule|libelle equipement|designation equipement|nom equipement|nom de l equipement|description equipement|libelle materiel|nom materiel|nom machine|equipment description"),
            f("line", "Ligne (code ou nom)", false, Text, "ligne|line|production line|ligne de production|code ligne|atelier|localisation|location|tplnr|emplacement|functional location|poste technique|location name"),
            f("parent", "Équipement parent (code)", false, Text, "parent|code parent|parent code|equipement parent|parent asset|parent equipment|pere|code pere|hequi|sous ensemble de|equipement superieur|superior equipment"),
            f("status", "Statut", false, Enum(EQUIPMENT_STATUSES), "statut|etat|status|condition|state"),
            f("criticality", "Criticité", false, Enum(CRITICALITIES), "criticite|criticality|importance|classe|abc|abckz|abc indicator|indicateur abc|code abc"),
            f("manufacturer", "Fabricant", false, Text, "fabricant|constructeur|marque|manufacturer|make|brand|herst|strmake"),
            f("model", "Modèle", false, Text, "modele|model|type materiel|typbz|strmodel|model number"),
            f("serial_number", "Numéro de série", false, Text, "numero de serie|n serie|num serie|serial|serial number|sn|serge|strserialnumber|manufacturer serial number|manufserialnumber"),
            f("commissioned_on", "Mise en service", false, Date, "mise en service|date de mise en service|date mise en service|commissioning date|installation date|service date|purchase date|inbdt|date installation|start up date"),
            f("description", "Description", false, Text, "description|commentaire|notes|observations"),
            SITE,
        ],
    },
    Entity {
        key: "part",
        label: "Pièces détachées et stock",
        names: "pieces|piece|parts|part|articles|article|stock|inventory|spare parts|pdr|consommables",
        fields: &[
            f("reference", "Référence", true, Code, "reference|ref|code article|code piece|article|part number|part code|sku|matnr|strcode|code|reference article|ref article|numero article|article number|code produit|item code|item number|part no|part numbers"),
            f("name", "Désignation", true, Text, "designation|libelle|nom|name|part name|maktx|strname|intitule|libelle article|designation article|description article|material description|item name"),
            f("description", "Description", false, Text, "description|commentaire|notes"),
            f("category", "Catégorie", false, Text, "categorie|famille|category|group|groupe|matkl"),
            f("unit", "Unité", false, Enum(UNITS), "unite|unit|uom|unit of measure|meins|udm|base unit of measure|unite de base|unite de mesure"),
            f("unit_price", "Prix unitaire", false, Decimal, "prix|prix unitaire|pu|unit price|unit cost|cost|cout unitaire|price|pmp|stprs|verpr|cost per unit|prix unitaire ht|pu ht|moving price|prix moyen pondere"),
            f("supplier", "Fournisseur", false, Text, "fournisseur|supplier|vendor|lifnr|fournisseur principal|vendors|fournisseur habituel|supplier name"),
            f("supplier_reference", "Référence fournisseur", false, Text, "reference fournisseur|ref fournisseur|supplier reference|vendor part number"),
            f("manufacturer", "Fabricant", false, Text, "fabricant|constructeur|marque|manufacturer|brand"),
            f("manufacturer_reference", "Référence fabricant", false, Text, "reference fabricant|ref fabricant|manufacturer part number|mpn"),
            f("barcode", "Code-barres", false, Text, "code barres|code barre|barcode|ean|gtin|upc"),
            f("alert_threshold", "Seuil d'alerte", false, Int, "seuil|stock mini|stock minimum|seuil alerte|minimum|min quantity|min qty|reorder point|minbe|point de commande|minimum quantity|stock min|min stock|seuil de reapprovisionnement"),
            f("location", "Emplacement (code)", false, Text, "emplacement|location|bin|casier|magasin|lgpbe"),
            f("quantity", "Quantité en stock", false, Int, "quantite|quantite en stock|stock|qte|quantity|qty|on hand|quantity on hand|stock actuel|labst|available quantity|quantity available|quantite disponible|stock disponible|stock physique"),
            SITE,
        ],
    },
    Entity {
        key: "user",
        label: "Utilisateurs",
        names: "utilisateurs|utilisateur|users|user|techniciens|technicians|intervenants|personnel",
        fields: &[
            f("username", "Identifiant", true, Code, "identifiant|login|username|user name|matricule|code utilisateur|bname"),
            f("display_name", "Nom affiché", true, Text, "nom complet|nom|name|full name|display name|prenom nom|intervenant|technicien"),
            f("email", "E-mail", false, Email, "email|e mail|mail|courriel|email address|adresse e mail|adresse email"),
            f("role", "Rôle", false, Enum(ROLES), "role|profil|fonction|metier|type|job title"),
            SITE,
        ],
    },
    Entity {
        key: "plan",
        label: "Plans préventifs",
        names: "preventif|preventive|plans|plan|gammes|gamme|maintenance plans|schedules|pm",
        fields: &[
            f("code", "Code", true, Code, "code|code gamme|code plan|reference|plan code|warpl|numero"),
            f("title", "Intitulé", true, Text, "titre|intitule|libelle|designation|title|name|gamme|wptxt|tache"),
            f("equipment", "Équipement (code)", true, Text, "equipement|code equipement|materiel|asset|asset code|equipment|equipment code|equnr|bien"),
            f("frequency", "Fréquence", true, Enum(FREQUENCIES), "frequence|frequency|periodicite|recurrence|cycle|unite frequence"),
            f("interval_days", "Intervalle (jours)", false, Int, "intervalle|intervalle jours|interval|interval days|periode jours|every"),
            f("next_due_date", "Prochaine échéance", false, Date, "prochaine echeance|echeance|next due|next due date|due date|prochaine date|nplda"),
            f("priority", "Priorité", false, Enum(PRIORITIES), "priorite|priority"),
            f("instructions", "Instructions", false, Text, "instructions|mode operatoire|consignes|procedure|operations"),
            f("estimated_minutes", "Durée estimée (min)", false, Int, "duree estimee|duree prevue|estimated duration|estimated minutes|temps prevu"),
            f("description", "Description", false, Text, "description|commentaire"),
            SITE,
        ],
    },
    Entity {
        key: "intervention",
        label: "Historique des interventions",
        names: "interventions|intervention|work orders|workorders|work order|ot|bt|bons de travail|ordres de travail|demandes|di|tickets|historique",
        fields: &[
            f("code", "Numéro d'origine", false, Code, "code|numero|n ot|numero ot|numero bt|work order|work order id|wo number|wo|aufnr|qmnum|id|ticket|reference|numero intervention|code intervention|n intervention|numero ordre|numero di|n di|numero avis|work order number|work order no|wo id"),
            f("title", "Objet", true, Text, "titre|objet|intitule|libelle|title|summary|short description|qmtxt|ktext|sujet|designation|work order title|libelle intervention|objet intervention|objet de l intervention|description courte"),
            f("type", "Type", false, Enum(INTERVENTION_TYPES), "type|type intervention|type ot|work type|nature|auart|qmart|categorie|type de maintenance|maintenance type|type de travail|type bt|type de tache|work order type|order type|type d ordre"),
            f("priority", "Priorité", false, Enum(PRIORITIES), "priorite|priority|urgence|priok|degre d urgence|niveau de priorite|priority code"),
            f("status", "Statut", false, Enum(INTERVENTION_STATUSES), "statut|etat|status|state|sttxt|work order status|statut ot|statut bt|etat ot|system status|statut systeme"),
            f("equipment", "Équipement (code)", false, Text, "equipement|code equipement|materiel|asset|asset code|equipment|equipment code|machine|equnr|bien"),
            f("description", "Description", false, Text, "description|demande|detail|details|work requested|work order description|work description|description detaillee"),
            f("reported_at", "Date de création", true, DateTime, "date|date creation|date de creation|date demande|created|created on|created at|date ouverture|reported at|qmdat|erdat|date de la demande|date created|created date|requested on|request date|date de declaration|date emission|date demande intervention|date intervention|intervention date"),
            f("started_at", "Début", false, DateTime, "date debut|debut|start date|started on|date de debut|actual start|gstri|started at|actual start date|date debut reelle|date de debut reelle"),
            f("completed_at", "Fin", false, DateTime, "date fin|fin|date cloture|date de cloture|completed|completed on|completion date|date realisation|actual finish|getri|closed on|date de fin|completed date|date completed|closed date|closed at|date de realisation|date solde|date fin reelle|date de fin reelle"),
            f("duration_minutes", "Durée (min)", false, Int, "duree|duree minutes|temps passe|duration|duration minutes|time spent|temps|duree en minutes|duree min|duree realisee|time spent minutes"),
            f("solution_report", "Compte rendu", false, Text, "compte rendu|rapport|solution|resolution|completion notes|travaux realises|work performed"),
            f("technician", "Technicien (identifiant ou nom)", false, Text, "technicien|intervenant|technician|assigned to|assignee|realise par|completed by|affecte a|assigned technician"),
            f("symptom", "Symptôme", false, Text, "symptome|defaut|symptom|failure mode|fecod"),
            f("cause", "Cause", false, Text, "cause|root cause|cause panne|urcod"),
            f("remedy", "Remède", false, Text, "remede|action|remedy|action corrective|corrective action"),
            SITE,
        ],
    },
];

pub fn entity(key: &str) -> Option<&'static Entity> {
    ENTITIES.iter().find(|e| e.key == key)
}

// ============================================================================
// PRÉRÉGLAGES PAR GMAO D'ORIGINE
// ============================================================================

/// Préréglage indicatif : noms de colonnes usuels de la GMAO, à vérifier sur l'export réel.
/// Sauf mention « documentation publique », un alias est plausible mais non validé.
pub struct Profile {
    pub key: &'static str,
    pub label: &'static str,
    /// (en-tête normalisé, entité ou « * », champ)
    pub columns: &'static [(&'static str, &'static str, &'static str)],
    /// En-têtes propres au logiciel, sans champ imposé : ils ne servent qu'à la détection.
    pub signature: &'static [&'static str],
}

/// En-têtes que n'importe quel tableur ou GMAO peut porter : ils restent appliqués par le
/// préréglage choisi, mais ne comptent pas pour reconnaître un logiciel.
const COMMON_HEADERS: &[&str] = &[
    "article",
    "asset",
    "asset name",
    "assigned to",
    "avis",
    "barcode",
    "code",
    "code article",
    "code equipement",
    "completed on",
    "created on",
    "date completed",
    "date created",
    "description",
    "description of interventions",
    "designation",
    "designation article",
    "equipement",
    "equipment",
    "equipment name",
    "id",
    "intervenants",
    "libelle article",
    "location",
    "material",
    "material description",
    "minimum quantity",
    "name",
    "notification",
    "numero",
    "order",
    "ordre",
    "part name",
    "part number",
    "priority",
    "qr barcode",
    "quantity",
    "quantity in stock",
    "status",
    "title",
    "unit cost",
    "work order",
    "work order id",
    "work order number",
    "work type",
];

pub const PROFILES: &[Profile] = &[
    Profile {
        key: "generic",
        label: "Générique",
        columns: &[],
        signature: &[],
    },
    Profile {
        key: "mobility_work",
        label: "Mobility Work",
        columns: &[
            ("equipement", "equipment", "name"),
            ("numero", "equipment", "code"),
            ("tache", "intervention", "title"),
            ("date de la tache", "intervention", "reported_at"),
            ("duree realisee", "intervention", "duration_minutes"),
            ("intervenants", "intervention", "technician"),
            ("date intervention", "intervention", "reported_at"),
            ("type de tache", "intervention", "type"),
            ("equipment name", "equipment", "name"),
            ("equipment name", "intervention", "equipment"),
            ("intervention date", "intervention", "reported_at"),
            ("description of interventions", "intervention", "title"),
            (
                "name of those assigned to the intervention",
                "intervention",
                "technician",
            ),
        ],
        signature: &[],
    },
    Profile {
        key: "carl",
        label: "CARL Source",
        columns: &[
            ("code bien", "equipment", "code"),
            ("libelle bien", "equipment", "name"),
            ("bien pere", "equipment", "parent"),
            ("code di", "intervention", "code"),
            ("libelle di", "intervention", "title"),
            ("code bt", "intervention", "code"),
            ("libelle bt", "intervention", "title"),
            ("code bien", "intervention", "equipment"),
            ("code article", "part", "reference"),
            ("libelle article", "part", "name"),
            ("mr code", "intervention", "code"),
            ("mr description", "intervention", "title"),
            ("mr material", "intervention", "equipment"),
            ("mr workpriority", "intervention", "priority"),
            ("mr status", "intervention", "status"),
            ("mr symptom", "intervention", "symptom"),
        ],
        signature: &[],
    },
    Profile {
        key: "coswin",
        label: "Coswin",
        columns: &[
            ("code equipement", "equipment", "code"),
            ("description equipement", "equipment", "name"),
            ("equipement pere", "equipment", "parent"),
            ("numero ot", "intervention", "code"),
            ("description ot", "intervention", "title"),
            ("code article", "part", "reference"),
            ("description article", "part", "name"),
            ("numero bon de travail", "intervention", "code"),
            ("libelle bon de travail", "intervention", "title"),
        ],
        signature: &[],
    },
    Profile {
        key: "mainti4",
        label: "Mainti4",
        columns: &[
            ("code materiel", "equipment", "code"),
            ("libelle materiel", "equipment", "name"),
            ("numero bt", "intervention", "code"),
            ("libelle bt", "intervention", "title"),
            ("code materiel", "intervention", "equipment"),
        ],
        signature: &[],
    },
    Profile {
        key: "dimomaint",
        label: "DIMO Maint",
        columns: &[
            ("code materiel", "equipment", "code"),
            ("designation materiel", "equipment", "name"),
            ("numero intervention", "intervention", "code"),
            ("objet intervention", "intervention", "title"),
            ("code article", "part", "reference"),
            ("designation article", "part", "name"),
        ],
        signature: &[],
    },
    Profile {
        key: "sap_pm",
        label: "SAP PM",
        columns: &[
            ("equnr", "equipment", "code"),
            ("eqktx", "equipment", "name"),
            ("hequi", "equipment", "parent"),
            ("tplnr", "equipment", "line"),
            ("herst", "equipment", "manufacturer"),
            ("typbz", "equipment", "model"),
            ("serge", "equipment", "serial_number"),
            ("inbdt", "equipment", "commissioned_on"),
            ("aufnr", "intervention", "code"),
            ("ktext", "intervention", "title"),
            ("qmnum", "intervention", "code"),
            ("qmtxt", "intervention", "title"),
            ("qmdat", "intervention", "reported_at"),
            ("erdat", "intervention", "reported_at"),
            ("equnr", "intervention", "equipment"),
            ("matnr", "part", "reference"),
            ("maktx", "part", "name"),
            ("meins", "part", "unit"),
            ("lifnr", "supplier", "name"),
            // Titres de colonnes des listes exportées (anglais et français).
            ("equipment", "equipment", "code"),
            ("description", "equipment", "name"),
            ("functional location", "equipment", "line"),
            ("poste technique", "equipment", "line"),
            ("order", "intervention", "code"),
            ("ordre", "intervention", "code"),
            ("notification", "intervention", "code"),
            ("avis", "intervention", "code"),
            ("description", "intervention", "title"),
            ("designation", "intervention", "title"),
            ("order type", "intervention", "type"),
            ("type d ordre", "intervention", "type"),
            ("system status", "intervention", "status"),
            ("statut systeme", "intervention", "status"),
            ("material", "part", "reference"),
            ("article", "part", "reference"),
            ("material description", "part", "name"),
            ("designation article", "part", "name"),
            ("base unit of measure", "part", "unit"),
        ],
        signature: &[
            "planner group",
            "maintenance plant",
            "planning plant",
            "statut utilisateur",
            "user status",
        ],
    },
    Profile {
        key: "maintainx",
        label: "MaintainX",
        columns: &[
            ("title", "intervention", "title"),
            ("work order id", "intervention", "code"),
            ("asset", "intervention", "equipment"),
            ("work type", "intervention", "type"),
            ("created on", "intervention", "reported_at"),
            ("completed on", "intervention", "completed_at"),
            ("assigned to", "intervention", "technician"),
            ("name", "equipment", "name"),
            ("barcode", "equipment", "code"),
            ("qr barcode", "equipment", "code"),
            ("part numbers", "part", "reference"),
            ("name", "part", "name"),
            ("qr barcode", "part", "barcode"),
            ("minimum quantity", "part", "alert_threshold"),
            ("unit cost", "part", "unit_price"),
        ],
        signature: &[
            "teams assigned to",
            "planned start date",
            "time to complete",
            "total parts cost",
            "total time cost",
            "procedure name",
            "all parent locations",
            "last cycle count",
        ],
    },
    Profile {
        key: "fiix",
        label: "Fiix",
        columns: &[
            ("strcode", "equipment", "code"),
            ("strname", "equipment", "name"),
            ("strmake", "equipment", "manufacturer"),
            ("strmodel", "equipment", "model"),
            ("strserialnumber", "equipment", "serial_number"),
            ("strcode", "part", "reference"),
            ("strname", "part", "name"),
            ("dtmdatecreated", "intervention", "reported_at"),
            ("dtmdatecompleted", "intervention", "completed_at"),
            ("strdescription", "intervention", "title"),
        ],
        signature: &[],
    },
    Profile {
        key: "upkeep",
        label: "UpKeep",
        columns: &[
            ("title", "intervention", "title"),
            ("work order number", "intervention", "code"),
            ("asset", "intervention", "equipment"),
            ("date created", "intervention", "reported_at"),
            ("date completed", "intervention", "completed_at"),
            ("primary assignee", "intervention", "technician"),
            ("asset name", "equipment", "name"),
            ("asset barcode", "equipment", "code"),
            ("part number", "part", "reference"),
            ("part name", "part", "name"),
            ("quantity in stock", "part", "quantity"),
            ("work order id", "intervention", "code"),
            ("work order title", "intervention", "title"),
            ("work order description", "intervention", "description"),
            ("work order status", "intervention", "status"),
            ("start date date", "intervention", "started_at"),
            ("completed on date", "intervention", "completed_at"),
            ("assigned to email", "intervention", "technician"),
            ("cost per unit", "part", "unit_price"),
            ("minimum quantity", "part", "alert_threshold"),
        ],
        signature: &[
            "custom work order status",
            "due date date",
            "additional assignee emails",
            "mark non stock",
            "mark critical",
            "warranty expiration date",
            "residual price",
            "parent asset id",
        ],
    },
];

pub fn profile(key: &str) -> Option<&'static Profile> {
    PROFILES.iter().find(|p| p.key == key)
}

/// Reconnaît la GMAO d'origine à au moins trois en-têtes distinctifs de son préréglage.
pub fn detect_profile<'a>(headers: impl Iterator<Item = &'a str>) -> &'static str {
    let headers: std::collections::HashSet<String> = headers.map(normalize).collect();
    // Deux en-têtes ne suffisent pas à désigner un logiciel, et une égalité ne désigne rien.
    let mut best = ("generic", 2usize);
    for profile in PROFILES {
        let hits: std::collections::HashSet<&str> = profile
            .columns
            .iter()
            .map(|(header, _, _)| *header)
            .filter(|header| !COMMON_HEADERS.contains(header))
            .chain(profile.signature.iter().copied())
            .filter(|header| headers.contains(*header))
            .collect();
        if hits.len() > best.1 {
            best = (profile.key, hits.len());
        } else if hits.len() == best.1 && hits.len() > 2 {
            best.0 = "generic";
        }
    }
    best.0
}

// ============================================================================
// NORMALISATION ET SIMILARITÉ
// ============================================================================

/// Minuscules sans accents, ponctuation remplacée par une seule espace.
pub fn normalize(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars().flat_map(char::to_lowercase) {
        let plain = match c {
            'à' | 'â' | 'ä' | 'á' | 'ã' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' | 'í' | 'ì' => 'i',
            'ô' | 'ö' | 'ó' | 'ò' | 'õ' => 'o',
            'ù' | 'û' | 'ü' | 'ú' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            _ => c,
        };
        if plain.is_alphanumeric() {
            out.push(plain);
        } else if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.trim_end().to_string()
}

fn levenshtein(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut current = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = previous[j] + usize::from(ca != *cb);
            current.push(cost.min(previous[j + 1] + 1).min(current[j] + 1));
        }
        previous = current;
    }
    previous[b.len()]
}

/// Mots qui interdisent de rapprocher un en-tête d'un champ : une échéance n'est pas une date
/// de création, une durée en heures n'est pas une durée en minutes, un maximum n'est pas un
/// stock.
fn forbidden_words(key: &str) -> &'static [&'static str] {
    match key {
        "reported_at" => &[
            "due",
            "echeance",
            "deadline",
            "planned",
            "planifiee",
            "prevue",
            "prevu",
            "target",
            "souhaitee",
        ],
        "started_at" | "completed_at" => &[
            "due",
            "echeance",
            "deadline",
            "planned",
            "planifiee",
            "planifie",
            "prevue",
            "prevu",
            "estimated",
            "estimee",
            "target",
            "souhaitee",
            "basic",
            "base",
        ],
        "duration_minutes" => &[
            "h",
            "hr",
            "hrs",
            "hour",
            "hours",
            "heure",
            "heures",
            "estimate",
            "estimated",
            "estimee",
            "prevue",
            "planned",
        ],
        "estimated_minutes" => &["h", "hr", "hrs", "hour", "hours", "heure", "heures"],
        "quantity" => &[
            "min",
            "mini",
            "minimum",
            "max",
            "maxi",
            "maximum",
            "reserved",
            "reservee",
            "ordered",
            "commandee",
        ],
        "unit_price" => &["total"],
        _ => &[],
    }
}

/// Ressemblance entre un en-tête et un champ, de 0 à 1.
pub fn name_score(header: &str, field: &Field) -> f64 {
    // Un titre démesuré n'identifie rien et coûterait un temps quadratique.
    if header.chars().nth(super::parse::MAX_HEADER_CHARS).is_some() {
        return 0.0;
    }
    let header = normalize(header);
    if header.is_empty() {
        return 0.0;
    }
    let mut best: f64 = 0.0;
    let own = [normalize(field.label), normalize(field.key)];
    let forbidden = forbidden_words(field.key);
    if !own.contains(&header) && header.split(' ').any(|w| forbidden.contains(&w)) {
        return 0.0;
    }
    let synonyms: Vec<&str> = field.synonyms.split('|').collect();
    for (index, synonym) in synonyms
        .iter()
        .copied()
        .chain(own.iter().map(String::as_str))
        .enumerate()
    {
        let score = if header == synonym {
            // Les premiers synonymes sont les plus spécifiques.
            1.0 - (index as f64 * 0.002).min(0.05)
        } else {
            let words: Vec<&str> = header.split(' ').collect();
            let wanted: Vec<&str> = synonym.split(' ').collect();
            if synonym.len() >= 4 && wanted.iter().all(|w| words.contains(w)) {
                0.55 + 0.25 * wanted.len() as f64 / words.len() as f64
            } else if header.len() >= 4 && synonym.len() >= 4 {
                let (a, b) = (header.chars().count(), synonym.chars().count());
                let longest = a.max(b);
                // La distance vaut au moins l'écart de longueur : au-delà d'1/5, le seuil
                // de 0,8 est hors d'atteinte.
                if a.abs_diff(b) * 5 > longest {
                    0.0
                } else {
                    let ratio = 1.0 - levenshtein(&header, synonym) as f64 / longest as f64;
                    if ratio >= 0.8 {
                        ratio * 0.85
                    } else {
                        0.0
                    }
                }
            } else {
                0.0
            }
        };
        best = best.max(score);
    }
    best
}

// ============================================================================
// CONVERSION DES VALEURS
// ============================================================================

/// Valeur d'une liste fermée reconnue par ses synonymes.
pub fn enum_value(table: &[(&'static str, &'static str)], raw: &str) -> Option<&'static str> {
    let wanted = normalize(raw);
    table
        .iter()
        .find(|(value, synonyms)| {
            normalize(value) == wanted || synonyms.split('|').any(|s| normalize(s) == wanted)
        })
        .map(|(value, _)| *value)
}

/// Ordre des composantes d'une date écrite avec des séparateurs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum DateOrder {
    DayFirst,
    MonthFirst,
    /// La colonne mélange les deux ordres : seules les dates sans équivoque sont lues.
    Ambiguous,
}

/// Jour et mois écrits en tête d'une date « JJ/MM/AAAA » ou « MM/JJ/AAAA ».
pub fn leading_parts(raw: &str) -> Option<(u32, u32)> {
    let date = raw.trim().split([' ', 'T']).next()?;
    let mut parts = date.split(['/', '-', '.']);
    let (first, second, _year) = (parts.next()?, parts.next()?, parts.next()?);
    if first.len() > 2 {
        return None;
    }
    Some((first.parse().ok()?, second.parse().ok()?))
}

/// Date « sérielle » Excel (jours depuis le 30/12/1899), telle qu'exportée en CSV.
/// Seuls cinq chiffres sont admis (1927 à 2119) : une année seule n'est pas une date.
fn excel_serial(raw: &str) -> Option<NaiveDateTime> {
    let (days, fraction) = raw.split_once(['.', ',']).unwrap_or((raw, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if days.len() != 5 || !digits(days) || !digits(fraction) {
        return None;
    }
    let days: u64 = days.parse().ok()?;
    let part: f64 = format!("0.{fraction}0").parse().ok()?;
    let seconds = (part * 86_400.0).round() as i64;
    NaiveDate::from_ymd_opt(1899, 12, 30)?
        .checked_add_days(chrono::Days::new(days))?
        .and_hms_opt(0, 0, 0)?
        .checked_add_signed(chrono::Duration::seconds(seconds))
}

pub fn parse_date_time(raw: &str, order: DateOrder) -> Option<NaiveDateTime> {
    let raw = raw.trim();
    if let Some(date) = excel_serial(raw) {
        return Some(date);
    }
    if let Ok(date) = chrono::DateTime::parse_from_rfc3339(raw) {
        let date = date.with_timezone(&Local).naive_local();
        return crate::maintenance::CALENDAR_YEARS
            .contains(&chrono::Datelike::year(&date))
            .then_some(date);
    }
    let (date, time) = match raw.split_once([' ', 'T']) {
        Some((d, t)) => (d, Some(t.trim().trim_end_matches('Z'))),
        None => (raw, None),
    };
    let parts: Vec<&str> = date.split(['/', '-', '.']).collect();
    let [a, b, c] = parts.as_slice() else {
        return None;
    };
    let number = |s: &str| s.parse::<u32>().ok();
    let (year, month, day) = if a.len() == 4 {
        (number(a)?, number(b)?, number(c)?)
    } else {
        let mut year = number(c)?;
        if c.len() == 2 {
            year += if year < 70 { 2000 } else { 1900 };
        }
        match order {
            DateOrder::DayFirst => (year, number(b)?, number(a)?),
            DateOrder::MonthFirst => (year, number(a)?, number(b)?),
            DateOrder::Ambiguous => {
                let (first, second) = (number(a)?, number(b)?);
                if first > 12 {
                    (year, second, first)
                } else if second > 12 || first == second {
                    (year, first, second)
                } else {
                    return None;
                }
            }
        }
    };
    if !(1900..=2200).contains(&year) {
        return None;
    }
    let date = NaiveDate::from_ymd_opt(year as i32, month, day)?;
    match time {
        None | Some("") => date.and_hms_opt(0, 0, 0),
        Some(time) => {
            let time = time.split(['.', '+']).next().unwrap_or(time);
            let parsed = ["%H:%M:%S", "%H:%M", "%I:%M:%S %p", "%I:%M %p"]
                .iter()
                .find_map(|f| chrono::NaiveTime::parse_from_str(time, f).ok())?;
            Some(date.and_time(parsed))
        }
    }
}

/// Date et heure locales converties au format de la base (UTC, millisecondes).
pub fn to_utc(value: NaiveDateTime) -> Option<String> {
    Local.from_local_datetime(&value).earliest().map(|d| {
        d.with_timezone(&Utc)
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    })
}

/// Séparateur décimal d'une colonne de nombres.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Decimals {
    /// Aucun indice : un séparateur unique est lu comme séparateur décimal.
    #[default]
    Unknown,
    Comma,
    Dot,
    /// La colonne mélange les deux écritures : les valeurs ambiguës sont refusées.
    Mixed,
}

/// Chiffres, séparateurs et signe d'un montant ; `None` si le texte n'est pas un nombre.
fn numeric(raw: &str) -> Option<String> {
    let digit = |c: char| c.is_ascii_digit();
    let (first, last) = (raw.find(digit)?, raw.rfind(digit)?);
    // « 1e5 » ou « 12A4 » ne sont pas des nombres ; « EUR 12 » et « 12 € » le restent.
    if raw[first..last].chars().any(char::is_alphabetic)
        || raw.chars().filter(|c| c.is_alphabetic()).count() > 3
    {
        return None;
    }
    Some(
        raw.chars()
            .filter(|c| c.is_ascii_digit() || matches!(c, ',' | '.' | '-'))
            .collect(),
    )
}

/// Vrai pour « 1,250 » ou « 12.500 » : milliers ou trois décimales, selon l'origine.
fn ambiguous_separator(text: &str) -> Option<char> {
    let mut found = text.match_indices([',', '.']);
    let (index, separator) = found.next()?;
    if found.next().is_some() || text.len() - index - 1 != 3 {
        return None;
    }
    let before = text[..index].trim_start_matches('-');
    ((1..=3).contains(&before.len()) && before != "0").then(|| separator.chars().next())?
}

pub fn is_ambiguous_number(raw: &str) -> bool {
    numeric(raw).is_some_and(|text| ambiguous_separator(&text).is_some())
}

/// Déduit le séparateur décimal de l'ensemble d'une colonne.
pub fn decimal_convention<'a>(values: impl Iterator<Item = &'a str>) -> Decimals {
    let (mut comma, mut dot) = (false, false);
    for text in values.filter_map(numeric) {
        if ambiguous_separator(&text).is_some() {
            continue;
        }
        let commas = text.matches(',').count();
        let dots = text.matches('.').count();
        let decimal_comma = match (text.rfind(','), text.rfind('.')) {
            (Some(c), Some(d)) => Some(c > d),
            (Some(_), None) => Some(commas == 1),
            (None, Some(_)) => Some(dots > 1),
            (None, None) => None,
        };
        match decimal_comma {
            Some(true) => comma = true,
            Some(false) => dot = true,
            None => {}
        }
    }
    match (comma, dot) {
        (true, true) => Decimals::Mixed,
        (true, false) => Decimals::Comma,
        (false, true) => Decimals::Dot,
        (false, false) => Decimals::Unknown,
    }
}

/// « 1 234,56 € », « 1,234.56 » ou « 12.5 », selon la convention de la colonne.
pub fn parse_decimal_with(raw: &str, convention: Decimals) -> Option<f64> {
    let mut text = numeric(raw)?;
    match (text.rfind(','), text.rfind('.')) {
        (Some(comma), Some(dot)) if comma > dot => {
            text = text.replace('.', "").replace(',', ".");
        }
        (Some(_), Some(_)) => text = text.replace(',', ""),
        (None, None) => {}
        (comma, _) => {
            let separator = if comma.is_some() { ',' } else { '.' };
            let thousands = if text.matches(separator).count() > 1 {
                // Plusieurs séparateurs identiques : uniquement des groupes de trois chiffres.
                if text.split(separator).skip(1).any(|group| group.len() != 3) {
                    return None;
                }
                true
            } else if ambiguous_separator(&text).is_some() {
                match convention {
                    Decimals::Mixed => return None,
                    Decimals::Comma => separator == '.',
                    Decimals::Dot => separator == ',',
                    Decimals::Unknown => false,
                }
            } else {
                false
            };
            text = text.replace(separator, if thousands { "" } else { "." });
        }
    }
    text.parse::<f64>().ok().filter(|v| v.is_finite())
}

pub fn parse_decimal(raw: &str) -> Option<f64> {
    parse_decimal_with(raw, Decimals::Unknown)
}

pub fn parse_int_with(raw: &str, convention: Decimals) -> Option<i64> {
    let value = parse_decimal_with(raw, convention)?;
    (value.fract() == 0.0 && value.abs() < 1e12).then_some(value as i64)
}

pub fn parse_int(raw: &str) -> Option<i64> {
    parse_int_with(raw, Decimals::Unknown)
}

pub fn is_email(raw: &str) -> bool {
    raw.trim().parse::<lettre::Address>().is_ok()
}

// ============================================================================
// CORRESPONDANCE DES COLONNES
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
pub struct Match {
    pub field: &'static str,
    pub confidence: f64,
    pub source: &'static str,
}

/// Part des échantillons non vides compatibles avec la nature du champ.
fn content_ratio(kind: Kind, samples: &[&str]) -> Option<f64> {
    if samples.is_empty() {
        return None;
    }
    let ok = |s: &&str| match kind {
        Kind::Int => parse_int(s).is_some(),
        Kind::Decimal => parse_decimal(s).is_some(),
        Kind::Date | Kind::DateTime => {
            parse_date_time(s, DateOrder::DayFirst).is_some()
                || parse_date_time(s, DateOrder::MonthFirst).is_some()
        }
        Kind::Email => is_email(s),
        Kind::Enum(table) => enum_value(table, s).is_some(),
        Kind::Code => s.len() <= 64,
        Kind::Text => true,
    };
    Some(samples.iter().filter(|s| ok(s)).count() as f64 / samples.len() as f64)
}

/// Associe chaque colonne à au plus un champ de l'entité, par confiance décroissante.
pub fn map_columns(
    entity: &Entity,
    profile: &Profile,
    headers: &[String],
    rows: &[Vec<String>],
) -> Vec<Option<Match>> {
    let mut candidates: Vec<(f64, usize, &'static str, &'static str)> = Vec::new();
    for (column, header) in headers.iter().enumerate() {
        let samples: Vec<&str> = rows
            .iter()
            .filter_map(|r| r.get(column))
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .take(200)
            .collect();
        let normalized = normalize(header);
        for field in entity.fields {
            let preset = profile
                .columns
                .iter()
                .any(|(h, e, f)| *h == normalized && *e == entity.key && *f == field.key);
            let (mut score, source) = if preset {
                (1.01, "profile")
            } else if field.key == "site" {
                // Le rattachement à un site n'est proposé que sur un titre exact, et jamais
                // pour une colonne d'adresses web.
                let exact = field.synonyms.split('|').any(|s| s == normalized);
                let web = samples
                    .iter()
                    .any(|v| v.contains("://") || v.contains("www."));
                (if exact && !web { 0.95 } else { 0.0 }, "local")
            } else {
                (name_score(header, field), "local")
            };
            let ratio = content_ratio(field.kind, &samples);
            match (field.kind, ratio) {
                // Une colonne d'adresses est reconnue même sous un nom inattendu.
                (Kind::Email, Some(r)) if r > 0.8 => score = score.max(0.75),
                (Kind::Int | Kind::Decimal | Kind::Date | Kind::DateTime, Some(r)) if r < 0.5 => {
                    score *= 0.4;
                }
                (Kind::Enum(_), Some(r)) if r > 0.8 && score > 0.3 => score += 0.05,
                (Kind::Enum(_), Some(r)) if r < 0.2 => score *= 0.85,
                _ => {}
            }
            if score >= 0.5 {
                candidates.push((score, column, field.key, source));
            }
        }
    }
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut result = vec![None; headers.len()];
    let mut used = std::collections::HashSet::new();
    for (score, column, field, source) in candidates {
        if result[column].is_none() && used.insert(field) {
            result[column] = Some(Match {
                field,
                confidence: score.min(1.0),
                source,
            });
        }
    }
    result
}

/// Entité la plus probable d'un tableau, avec sa confiance.
pub fn detect_entity(
    profile: &Profile,
    name: &str,
    headers: &[String],
    rows: &[Vec<String>],
) -> (&'static Entity, f64) {
    let name = normalize(name);
    let words: Vec<&str> = name.split(' ').collect();
    let sample: Vec<Vec<String>> = rows.iter().take(50).cloned().collect();
    // Créer un site est réservé et structurant : il faut que la feuille, la liste, le fichier
    // ou un titre de colonne le désigne sans équivoque.
    let meaningful: Vec<&str> = words
        .iter()
        .copied()
        .filter(|w| {
            !matches!(
                *w,
                "csv" | "txt" | "tsv" | "xlsx" | "xls" | "json" | "liste" | "des" | "de" | "export"
            ) && !w.chars().all(|c| c.is_ascii_digit())
        })
        .collect();
    let about_sites = matches!(
        meaningful.as_slice(),
        ["site" | "sites" | "usine" | "usines" | "etablissement" | "etablissements"]
    ) || headers.iter().any(|h| {
        matches!(
            normalize(h).as_str(),
            "nom du site" | "nom site" | "site name"
        )
    });
    let fallback = ENTITIES
        .iter()
        .find(|e| e.key == "equipment")
        .unwrap_or(&ENTITIES[0]);
    let mut best = (fallback, 0.0_f64);
    for entity in ENTITIES {
        if entity.key == "site" && !about_sites {
            continue;
        }
        let mapping = map_columns(entity, profile, headers, &sample);
        let mapped: f64 = mapping.iter().flatten().map(|m| m.confidence).sum();
        let required = entity.fields.iter().filter(|f| f.required).count() as f64;
        let covered = entity
            .fields
            .iter()
            .filter(|f| f.required && mapping.iter().flatten().any(|m| m.field == f.key))
            .count() as f64;
        let named = entity
            .names
            .split('|')
            .any(|n| n == name || (!n.contains(' ') && words.contains(&n)));
        let score = 0.45 * mapped / headers.len().max(1) as f64
            + 0.35 * covered / required
            + if named { 0.45 } else { 0.0 }
            + 0.01 * mapped;
        if score > best.1 {
            best = (entity, score);
        }
    }
    (best.0, best.1.min(1.0))
}

#[cfg(test)]
#[path = "tests_profils.rs"]
mod tests_profils;

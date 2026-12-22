-- Compléments métier : zones, criticité, qualification des demandes, planification,
-- compte rendu structuré, coût de main-d'œuvre et gammes d'opérations.

CREATE TABLE zones (
    id TEXT PRIMARY KEY NOT NULL,
    site_id TEXT NOT NULL REFERENCES sites(id),
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT
) STRICT;
CREATE UNIQUE INDEX idx_zones_site_code ON zones(site_id, code COLLATE NOCASE) WHERE deleted_at IS NULL;

ALTER TABLE production_lines ADD COLUMN zone_id TEXT REFERENCES zones(id);
CREATE INDEX idx_production_lines_zone ON production_lines(zone_id);

ALTER TABLE equipments ADD COLUMN criticality TEXT NOT NULL DEFAULT 'medium'
    CHECK (criticality IN ('low','medium','high','critical'));

CREATE TABLE failure_causes (
    id TEXT PRIMARY KEY NOT NULL,
    site_id TEXT NOT NULL REFERENCES sites(id),
    code TEXT NOT NULL,
    label TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT
) STRICT;
CREATE UNIQUE INDEX idx_failure_causes_site_code ON failure_causes(site_id, code COLLATE NOCASE) WHERE deleted_at IS NULL;

-- « pending » : demande d'intervention en attente de qualification par la maintenance.
ALTER TABLE interventions ADD COLUMN approval TEXT NOT NULL DEFAULT 'approved'
    CHECK (approval IN ('pending','approved'));
ALTER TABLE interventions ADD COLUMN planned_start TEXT;
ALTER TABLE interventions ADD COLUMN planned_minutes INTEGER
    CHECK (planned_minutes IS NULL OR planned_minutes >= 0);
ALTER TABLE interventions ADD COLUMN symptom TEXT;
ALTER TABLE interventions ADD COLUMN cause TEXT;
ALTER TABLE interventions ADD COLUMN remedy TEXT;
ALTER TABLE interventions ADD COLUMN failure_cause_id TEXT REFERENCES failure_causes(id);
CREATE INDEX idx_interventions_planned ON interventions(site_id, planned_start) WHERE deleted_at IS NULL;
CREATE INDEX idx_interventions_cause ON interventions(failure_cause_id);

-- Le taux est figé sur la ligne de temps : modifier un taux ne réécrit pas l'historique.
ALTER TABLE users ADD COLUMN hourly_rate_cents INTEGER
    CHECK (hourly_rate_cents IS NULL OR hourly_rate_cents >= 0);
ALTER TABLE intervention_technicians ADD COLUMN hourly_rate_cents INTEGER
    CHECK (hourly_rate_cents IS NULL OR hourly_rate_cents >= 0);
INSERT OR IGNORE INTO app_settings(key,value,updated_at) VALUES
    ('labor.hourly_rate_cents','0',strftime('%Y-%m-%dT%H:%M:%fZ','now'));

CREATE TRIGGER technician_rate_insert
AFTER INSERT ON intervention_technicians
WHEN NEW.duration_minutes IS NOT NULL AND NEW.hourly_rate_cents IS NULL
BEGIN
    UPDATE intervention_technicians SET hourly_rate_cents = COALESCE(
        (SELECT hourly_rate_cents FROM users WHERE id = NEW.user_id),
        (SELECT CAST(value AS INTEGER) FROM app_settings WHERE key = 'labor.hourly_rate_cents'), 0)
    WHERE intervention_id = NEW.intervention_id AND user_id = NEW.user_id;
END;

CREATE TRIGGER technician_rate_update
AFTER UPDATE OF duration_minutes ON intervention_technicians
WHEN NEW.duration_minutes IS NOT NULL AND NEW.hourly_rate_cents IS NULL
BEGIN
    UPDATE intervention_technicians SET hourly_rate_cents = COALESCE(
        (SELECT hourly_rate_cents FROM users WHERE id = NEW.user_id),
        (SELECT CAST(value AS INTEGER) FROM app_settings WHERE key = 'labor.hourly_rate_cents'), 0)
    WHERE intervention_id = NEW.intervention_id AND user_id = NEW.user_id;
END;

CREATE TABLE maintenance_plan_operations (
    id TEXT PRIMARY KEY NOT NULL,
    site_id TEXT NOT NULL REFERENCES sites(id),
    plan_id TEXT NOT NULL REFERENCES maintenance_plans(id),
    position INTEGER NOT NULL,
    label TEXT NOT NULL CHECK (length(trim(label)) > 0),
    required INTEGER NOT NULL DEFAULT 0 CHECK (required IN (0,1)),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT
) STRICT;
CREATE INDEX idx_plan_operations ON maintenance_plan_operations(plan_id, position);

CREATE TABLE intervention_checklist (
    id TEXT PRIMARY KEY NOT NULL,
    site_id TEXT NOT NULL REFERENCES sites(id),
    intervention_id TEXT NOT NULL REFERENCES interventions(id),
    position INTEGER NOT NULL,
    label TEXT NOT NULL CHECK (length(trim(label)) > 0),
    required INTEGER NOT NULL DEFAULT 0 CHECK (required IN (0,1)),
    done_at TEXT,
    done_by_id TEXT REFERENCES users(id),
    note TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT
) STRICT;
CREATE INDEX idx_intervention_checklist ON intervention_checklist(intervention_id, position);

-- Toute intervention préventive reprend la gamme de son planning, quel que soit son mode de
-- génération (automatique, manuel ou compteur).
CREATE TRIGGER intervention_checklist_from_plan
AFTER UPDATE OF maintenance_occurrence_id ON interventions
WHEN NEW.maintenance_occurrence_id IS NOT NULL
  AND NOT EXISTS (SELECT 1 FROM intervention_checklist c WHERE c.intervention_id = NEW.id)
BEGIN
    INSERT INTO intervention_checklist(id,site_id,intervention_id,position,label,required,created_at,updated_at)
    SELECT lower(hex(randomblob(16))), NEW.site_id, NEW.id, o.position, o.label, o.required,
           strftime('%Y-%m-%dT%H:%M:%fZ','now'), strftime('%Y-%m-%dT%H:%M:%fZ','now')
    FROM maintenance_plan_operations o
    JOIN maintenance_occurrences m ON m.plan_id = o.plan_id
    WHERE m.id = NEW.maintenance_occurrence_id AND o.deleted_at IS NULL AND o.site_id = NEW.site_id;
END;

CREATE TRIGGER intervention_checklist_from_plan_insert
AFTER INSERT ON interventions
WHEN NEW.maintenance_occurrence_id IS NOT NULL
BEGIN
    INSERT INTO intervention_checklist(id,site_id,intervention_id,position,label,required,created_at,updated_at)
    SELECT lower(hex(randomblob(16))), NEW.site_id, NEW.id, o.position, o.label, o.required,
           strftime('%Y-%m-%dT%H:%M:%fZ','now'), strftime('%Y-%m-%dT%H:%M:%fZ','now')
    FROM maintenance_plan_operations o
    JOIN maintenance_occurrences m ON m.plan_id = o.plan_id
    WHERE m.id = NEW.maintenance_occurrence_id AND o.deleted_at IS NULL AND o.site_id = NEW.site_id;
END;

-- Module d'importation depuis une autre GMAO et connecteur IA facultatif.

CREATE TABLE import_jobs (
    id TEXT PRIMARY KEY NOT NULL,
    site_id TEXT NOT NULL REFERENCES sites(id),
    status TEXT NOT NULL CHECK (status IN ('analyzed','running','completed','failed','rolled_back')),
    filename TEXT NOT NULL,
    format TEXT NOT NULL,
    profile TEXT NOT NULL,
    -- Jeux de données lus (en-têtes, lignes, correspondance) ; vidé après exécution.
    datasets TEXT NOT NULL CHECK (json_valid(datasets)),
    options TEXT NOT NULL CHECK (json_valid(options)),
    report TEXT NOT NULL CHECK (json_valid(report)),
    simulated INTEGER NOT NULL DEFAULT 0 CHECK (simulated IN (0,1)),
    total_rows INTEGER NOT NULL DEFAULT 0,
    processed_rows INTEGER NOT NULL DEFAULT 0,
    created_count INTEGER NOT NULL DEFAULT 0,
    updated_count INTEGER NOT NULL DEFAULT 0,
    skipped_count INTEGER NOT NULL DEFAULT 0,
    error_count INTEGER NOT NULL DEFAULT 0,
    created_by_id TEXT NOT NULL REFERENCES users(id),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    executed_at TEXT,
    rolled_back_at TEXT
) STRICT;
CREATE INDEX idx_import_jobs_site ON import_jobs(site_id, id);

CREATE TABLE import_job_items (
    job_id TEXT NOT NULL REFERENCES import_jobs(id),
    seq INTEGER NOT NULL,
    entity TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    action TEXT NOT NULL CHECK (action IN ('created','updated','stocked')),
    before_json TEXT,
    after_stamp TEXT,
    PRIMARY KEY (job_id, seq)
) STRICT;

CREATE TABLE import_job_errors (
    job_id TEXT NOT NULL REFERENCES import_jobs(id),
    seq INTEGER NOT NULL,
    dataset TEXT NOT NULL,
    line INTEGER NOT NULL,
    reason TEXT NOT NULL,
    raw TEXT NOT NULL CHECK (json_valid(raw)),
    PRIMARY KEY (job_id, seq)
) STRICT;

CREATE TABLE import_profiles (
    id TEXT PRIMARY KEY NOT NULL,
    site_id TEXT NOT NULL REFERENCES sites(id),
    name TEXT NOT NULL,
    entity TEXT NOT NULL,
    mapping TEXT NOT NULL CHECK (json_valid(mapping)),
    options TEXT NOT NULL CHECK (json_valid(options)),
    created_by_id TEXT NOT NULL REFERENCES users(id),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT
) STRICT;
CREATE UNIQUE INDEX idx_import_profiles_name ON import_profiles(site_id, name COLLATE NOCASE) WHERE deleted_at IS NULL;

CREATE TABLE llm_config (
    id INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
    enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0,1)),
    provider TEXT NOT NULL DEFAULT 'anthropic' CHECK (provider IN ('anthropic','openai','gemini','compatible')),
    model TEXT NOT NULL DEFAULT '',
    base_url TEXT NOT NULL DEFAULT '',
    api_key_enc TEXT,
    key_suffix TEXT,
    sample_rows INTEGER NOT NULL DEFAULT 5 CHECK (sample_rows BETWEEN 0 AND 10),
    anonymize INTEGER NOT NULL DEFAULT 1 CHECK (anonymize IN (0,1)),
    timeout_seconds INTEGER NOT NULL DEFAULT 30 CHECK (timeout_seconds BETWEEN 5 AND 120),
    max_tokens INTEGER NOT NULL DEFAULT 4000 CHECK (max_tokens BETWEEN 256 AND 16000),
    updated_at TEXT NOT NULL,
    updated_by_id TEXT REFERENCES users(id)
) STRICT;
INSERT INTO llm_config(id, updated_at) VALUES (1, strftime('%Y-%m-%dT%H:%M:%fZ','now'));

INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('responsable','imports.run');

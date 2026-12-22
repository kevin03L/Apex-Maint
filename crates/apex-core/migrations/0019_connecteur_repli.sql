-- Repli vers un autre modèle en cas de refus : consentement explicite de l'administrateur,
-- désactivé par défaut.
ALTER TABLE llm_config ADD COLUMN allow_fallback INTEGER NOT NULL DEFAULT 0
    CHECK (allow_fallback IN (0,1));

-- Index mesurés sur une base de 5 sites, 50 000 interventions et 100 000 mouvements de stock.

-- Compte des sous-interventions (une sous-requête par ligne listée) : sans lui, chaque ligne
-- parcourait toute la table.
CREATE INDEX idx_interventions_parent ON interventions(parent_id) WHERE parent_id IS NOT NULL;

-- Listes paginées, les plus récentes d'abord : toute la base (administrateur) et par site.
CREATE INDEX idx_interventions_recent ON interventions(created_at DESC, id DESC) WHERE deleted_at IS NULL;
CREATE INDEX idx_interventions_site_recent ON interventions(site_id, created_at DESC, id DESC) WHERE deleted_at IS NULL;
CREATE INDEX idx_stock_movements_recent ON stock_movements(created_at DESC, id DESC);

-- Indicateurs tous sites : périodes de déclaration et de clôture, arriéré.
CREATE INDEX idx_interventions_reported_all ON interventions(reported_at) WHERE deleted_at IS NULL;
CREATE INDEX idx_interventions_completed ON interventions(completed_at) WHERE deleted_at IS NULL AND status = 'completed';
CREATE INDEX idx_interventions_open ON interventions(status) WHERE deleted_at IS NULL AND status IN ('open', 'in_progress');

-- Réservations d'une pièce (état du stock, contrôle de chaque sortie, instantané hors ligne) :
-- l'historique des réservations était parcouru en entier.
CREATE INDEX idx_stock_reservations_part ON stock_reservations(part_id, status, location_id);

-- Contrôle « encore utilisé » d'un équipement (annulation d'import, purge) : sans ces index,
-- chaque enregistrement parcourait quatre tables.
CREATE INDEX idx_equipments_parent ON equipments(parent_id) WHERE parent_id IS NOT NULL;
CREATE INDEX idx_interventions_equipment ON interventions(equipment_id) WHERE equipment_id IS NOT NULL;
CREATE INDEX idx_maintenance_plans_equipment ON maintenance_plans(equipment_id);
CREATE INDEX idx_documents_entity_id ON documents(entity_id);

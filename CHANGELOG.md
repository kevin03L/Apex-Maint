# Journal des modifications

Les changements notables sont consignés ici selon la structure de Keep a Changelog : ajouts, modifications et corrections. Les versions suivent la convention SemVer du workspace.

Ce journal est reconstitué depuis l’historique Git local. Aucun tag n’est présent lors de sa rédaction : la date ci-dessous correspond à l’introduction de la version dans le workspace, et ne constitue pas une date de publication d’un paquet.

## [Non publié]

## [0.9.1] - 2026-12-23

Version de pré-production. Passe d'audit et de durcissement après `0.9.0`. Migration `0020` (index
de performance), appliquée au premier démarrage et non réversible : sauvegarder avant la mise à
jour. Client Android `0.9.1` (code 3).

**Attention** : `secret.key` n'entre plus dans une sauvegarde réglée dans l'application sans mot de
passe de sauvegarde.

### Sécurité

- Import : en-têtes et textes partagés (CSV, XLSX, XLS, JSON) bornés, surface des classeurs XLS
  limitée ; deux analyses au plus à la fois.
- Connexion : un compte verrouillé compte dans la limite par adresse et répond comme un identifiant
  inconnu (401 au lieu de 429).
- Sauvegarde : inclure `secret.key` exige désormais un mot de passe de sauvegarde.
- La liste des stockages est réservée à l'administrateur.
- Clés d'intégration : format contrôlé avant la base, essais refusés limités par adresse.
- Jetons de réinitialisation révoqués quand un import change l'adresse e-mail.
- Sessions : durée de vie maximale, 30 jours par défaut (`APEX_MAINT_SESSION_MAX_DAYS`).
- Connexions lentes : en-têtes attendus 20 s au plus, débit minimal des envois ; HTTP/1.1 seul.
- Tests d'injection de consignes dans les fichiers soumis à l'IA.
- CI : droits en lecture seule, actions épinglées ; somme de contrôle de Gradle vérifiée.

### Modifié

- Listes, exports, stock, alertes, indicateurs et instantané hors ligne nettement plus rapides.
- Exports XLSX et PDF hors de la boucle asynchrone ; PDF de rapport limité à 5 000 lignes.
- Quantités, prix, durées et années d'échéance bornés ; 1 000 échéances manquées au plus par plan.
- Android : version de publication minifiée par R8 (APK réduit d'environ 36 %).

### Corrigé

- Service worker : plus de mélange entre deux versions, installation complète ou refusée.
- Hors ligne : déconnexion rejouée au retour du réseau, délai maximal sur les lectures.
- IHM : champs masqués réellement cachés, doubles envois, rafraîchissement au changement de site.
- Connecteur IA compatible : les modèles à raisonnement (Ollama) ne répondent plus « tronqué ».
- Android : photo conservée si l'écran pivote ; accès hors ligne quand le serveur répond mal.
- Web : une réponse tardive n'écrase plus un filtre récent ; recherche d'équipements allégée ; suivi
  d'import repris après une coupure réseau.
- Android : absence de navigateur signalée ; document téléchargé conservé quand l'application passe
  en arrière-plan, copie partielle effacée en cas d'échec.

## [0.9.0] - 2026-12-22

Version de pré-production. Migrations `0017` (métier), `0018` (import et connecteur IA) et `0019`
(repli du connecteur), appliquées au premier démarrage et non réversibles : voir
[MISE-EN-PRODUCTION.md](docs/MISE-EN-PRODUCTION.md). Client Android `0.9.0` (code 2).

- **Sécurité** : SQLite 3.54.1, PDF sans `lopdf`, anti-SSRF et secrets du connecteur IA.
- **GMAO** : zones, criticité, gammes, diagnostic, coûts, planning, demandes à valider.
- **Hors ligne** : réouverture sans serveur, conflits corrigeables sur le web et Android.
- **Import** : reprise depuis une autre GMAO, sites compris, avec simulation et annulation.
- **Connecteur IA** : facultatif, désactivé par défaut.
- **PDF** : fiche d'intervention complète en français.
- **E-mails** : autorités de certification du système et autorité d'entreprise
  (`APEX_MAINT_SMTP_CA_CERT`), vérification TLS toujours stricte.
### Ajouté

- Client Android natif Kotlin / Jetpack Compose pour téléphone et tablette : interventions terrain, déclaration, scan QR, catalogue de pièces et documents (`ac3010b`, 20 octobre 2026).
- Cache Room, file persistante des opérations terrain et résolution des conflits ; chiffrement local avec Android Keystore et protections des données de session (`ac3010b`, `6ea810d`).
- Configuration de signature de la version Android release, avec clé conservée hors du dépôt (`8f86cff`, 21 octobre 2026).
- Présentation GitHub illustrée, bannière SVG, guide de contribution, politique de sécurité et modèles de tickets et de pull requests.
- Modification des portées d'une clé d'intégration et consultation des erreurs d'un lot dans l'IHM.
- `GET /api/documents/limits` : l'application Android applique le plafond d'envoi réel au lieu de 1 Mio.
- Importation depuis une autre GMAO (CSV, XLSX, XLS, JSON) : auto-analyse, simulation, exécution par lots, rejets et annulation ([documentation](docs/IMPORT-ET-IA.md)).
- Connecteur IA facultatif (Anthropic, OpenAI, Gemini, compatible ou local) pour l'analyse des imports.
- Zones et ateliers, criticité des équipements, demandes à valider, planning des techniciens, symptôme/cause/remède, causes de panne, coût de main-d'œuvre, gammes d'opérations, réouverture contrôlée et indicateurs de synthèse (migrations 0017 et 0018).
- Hors ligne (web et Android) : gammes à cocher, diagnostic de clôture, criticité, zones et causes de panne ; clôture refusée conservée, détaillée et corrigeable.
- Import des sites, et tests sur des exports difficiles (encodages, dates, montants, formules).

### Sécurité

- SQLite embarqué porté en 3.54.1 (RUSTSEC-2026-0459) par le passage à `sqlx` 0.9 (`libsqlite3-sys` 0.40) ; la version minimale de Rust déclarée passe à 1.95. Les bases existantes s'ouvrent sans changement.
- Connecteur IA : repli vers un autre modèle désactivé par défaut (migration 0019), réseau local sur autorisation du serveur, clé d'environnement réservée à sa destination.
- Une clé secrète abîmée n'empêche plus le démarrage ; l'instantané hors ligne respecte les droits de consultation.
- Génération PDF réécrite sans `lopdf` (RUSTSEC-2026-0187) ; `url` 2.5.9.
- Limite des échecs de connexion par adresse et politique de sécurité du contenu renforcée.

- Le serveur SMTP et l'adresse publique, qui décident où partent les liens de réinitialisation, sont réservés à l'administrateur.
- Derrière un proxy de confiance, l'adresse du client n'est plus lue dans la partie de `X-Forwarded-For` que celui-ci peut forger.
- Dépendances vulnérables mises à jour : `zip`, `lettre`, `object_store`, `calamine`, `rustls-webpki`, `serde_json`, entre autres.

### Corrigé (revue de pré-production)

- L'application web se rouvre sans réseau ou sans serveur (24 h après la dernière connexion), envoie la file avant de reprendre un instantané, et traite un serveur injoignable comme une coupure.
- Fiche PDF d'intervention refaite en français avec gamme, diagnostic et coûts ; les coûts exigent le droit de voir le stock.
- Impression des étiquettes limitée à une seule page.
- Jeton de réinitialisation effacé de la file d'e-mails après envoi ou expiration.
- Sauvegarde : avertissement sans `secret.key`, clé jamais copiée en clair sans nécessité, confirmation de restauration possible avec `--password-file -`.
- Import : technicien reconnu par son adresse de courriel, alias de colonnes étendus.
- Une réponse « 200 » illisible (portail d'accès, proxy) effaçait la saisie hors ligne de la file.
- Après une version périmée, renvoyer une saisie bloquait les envois suivants de la même intervention.
- Import : dates jour/mois contradictoires, montants à virgule de milliers, numéros de ligne des rejets et formules précédées d'espaces.
- Une sauvegarde de plus de 512 Mio pouvait être créée mais pas restaurée.
- Une intervention supprimée sur le serveur bloquait la file hors ligne (web et Android).
- L'abandon d'une déclaration hors ligne retire aussi les opérations qui en dépendent.
- La modification d'un équipement ne propose plus ses descendants comme parent.
- Sans échéance due, le respect du préventif n'est plus affiché à 0 %.
- Icônes d'en-tête des boutons et des plannings d'un équipement.
- La clôture avec saisie de « votre temps » échouait pour un intervenant non affecté.
- Code web mort supprimé (écran des phases à venir, champs d'état, styles et icônes inutilisés).

### Modifié

- Ergonomie Android : navigation adaptative, deux volets sur tablette, conservation de l’état et thèmes Système/Clair/Sombre alignés sur le web (`6ea810d`, `6a0708a`, 20–22 octobre 2026).
- Renforcement des préconditions de synchronisation hors ligne sur les opérations d’intervention (`83dbfd9`, 20 octobre 2026).
- Sorties de pièces et consommations de réservations rejouables avec `Idempotency-Key` ; empreinte du corps des requêtes dans la migration 0016 (`69c5a49`, 20 octobre 2026).

### Corrigé

- Corrections d’audit du référentiel, des rapports, de l’isolation et des droits, des sauvegardes/restaurations et de l’utilitaire d’administration (`0ed499c` à `46e8a27`, 19–20 octobre 2026).
- Remplacement des affectations dans les deltas terrain, création idempotente de sous-interventions et prise en compte des modifications dans la file hors ligne (`120e670`).
- Fichiers temporaires Android, reprise réseau en atelier, envois de documents, abandon des conflits et navigation vers la synchronisation (`69c5a49`, `a924b8c`).
- Packaging Linux : construction de l’utilitaire, recette DEB et compatibilité arm64 Debian 12 ; vérifications JavaScript du workflow (`119166d`, `1463f76`, `1689b9c`, `e504ad8`).

Les résultats et les vérifications encore nécessaires pour Android sont détaillés dans [son README](android/README.md) et [son audit](android/AUDIT.md). La présence d’un changement dans ce journal ne vaut pas validation de compilation ou de recette.

## [0.8.0-alpha.1] - 2026-10-18

Version introduite par `2989ddd`. Cette section regroupe le socle et les phases fonctionnelles intégrées le 18 octobre jusqu’à `00b9958`, complétant cette première alpha ; les travaux ultérieurs figurent dans « Non publié ».

### Ajouté

- Workspace Rust, configuration TOML, CLI, journaux, instance unique, SQLite et interface web statique (`1e8cbb0`).
- Authentification, sessions par cookie `HttpOnly`, sites, utilisateurs, rôles et permissions (`9abd527`).
- Référentiel : équipements en arborescence, lignes de production, emplacements et fournisseurs (`4b8123f`).
- Interventions, transitions de statut, sous-interventions et suivi des techniciens (`714631c`).
- Pièces, stocks par emplacement, mouvements, réservations et consommations (`439ab45`).
- Maintenance préventive calendaire ou sur compteur, occurrences et échéances (`99507f9`).
- Documents versionnés, stockage dossier/S3, QR codes et formats d’étiquettes (`8eaf86e`, `16522bc`).
- Tableaux de bord, rapports, exports, audit et paramètres (`35e561b`, `eb5586f`).
- Exploitation : sauvegardes/restaurations, services Windows/systemd, utilitaire graphique et packaging (`2989ddd`, `b8501b8`).
- TLS, PWA et file d’interventions hors ligne (`2989ddd`, `da13541`).
- Liaison Apex Supervision : clés de service, ingestion des compteurs et états, journal des échanges et affichage dans l’IHM (`38e85ac`, `5acb28f`).

### Corrigé

- Raccordements des modules d’exploitation et d’intégration avec le pilotage (`e4aa289`).
- Corrections issues de la relecture de code à la fin des intégrations (`00b9958`).

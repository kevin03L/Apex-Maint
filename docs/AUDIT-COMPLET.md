# Audit complet après `0.9.0`

23 décembre 2026. Audit puis correctifs complémentaires publiés en `0.9.1`.

## Synthèse

Aucune faille critique trouvée. Les défauts élevés (déni de service par fichier importé, lenteurs
de plusieurs secondes à plusieurs minutes, versions mélangées de la PWA, photo Android perdue) sont
corrigés. Le produit est prêt pour une `0.9.1`. Une publication hors pré-version demande d'abord les
essais sur appareil réel listés en fin de document.

| Composant | Maturité | Réserve principale |
|---|---|---|
| Backend Rust | Bonne | Relecture ciblée sur les zones à risque, pas ligne à ligne |
| SQLite | Bonne | Migration `0020` non réversible |
| Web / PWA | Bonne | Ni mobile réel, ni mise à jour d'une PWA déjà installée |
| Android | Correcte | Jamais exécuté sur appareil ni émulateur avec R8 |
| Import / IA | Bonne | XLS testé sur des fichiers construits, pas produits par Excel |
| CI / paquets | Correcte | Modifications de la CI non exécutées ; Linux non testé ici |

## Intervenants

Quatre agents (Web/PWA/captures, Rust/SQLite, Android, sécurité en lecture seule), puis deux
relectures indépendantes par Antigravity (sécurité, clients). Une première relecture sur le diff
complet avait dépassé son délai sans résultat.

### Constats d'Antigravity

| Constat | Suite donnée |
|---|---|
| Haute : XLS de moins de 2 Kio consommant environ 2 Gio | Corrigé, testé |
| Moyenne : clés d'intégration refusées bloquant aussi les clés valides (proxy, NAT) | Corrigé, testé |
| Moyenne : refus d'intégration contournable en rafale | Comptage et contrôle réunis sous un même verrou |
| Moyenne : cache Android resté ouvert après un refus 403 | Corrigé, testé |
| Basse : délai d'anticipation extrême pouvant faire paniquer | Corrigé |
| Basse : texte UTF-16 des XLS sous-estimé | Corrigé |
| Basse : navigateurs sans `AbortSignal.timeout` | Corrigé |
| « Haute » : mise à jour PWA bloquée | Écarté : voulu, un bandeau propose de recharger |
| Moyenne : versions mélangées hors de `/` | Écarté : l'application n'a qu'une page |
| Basse : débordement d'échéance | Écarté : l'API borne l'intervalle |
| Faible : réponse 404 quand la liaison est désactivée | Inchangé : comportement documenté |

## Corrections par gravité

Aucune critique.

### Élevée

- Import : en-têtes très longs (80 Ko de CSV : 57 s de processeur, puis 98 ms).
- Import : chaînes partagées XLSX (125 Ko de fichier : 992 Mo de mémoire) et même défaut en XLS.
- Liste et export des interventions : parcours complet de la table à chaque ligne.
- Annulation d'import : 23,8 s dans une seule transaction, bloquant les autres écritures.
- Dates d'échéance extrêmes pouvant faire paniquer la tâche de fond (lu dans le code).
- Service worker : deux versions mélangées ; erreurs de mise en cache ignorées.
- Android : photo perdue si l'activité est recréée pendant la prise de vue.

### Moyenne

- Sécurité : compte verrouillé hors de la limite par adresse ; identifiants devinables par la
  réponse 429 ; `secret.key` sauvegardable sans mot de passe ; stockages visibles du responsable ;
  jetons de réinitialisation conservés après changement d'adresse par import.
- Robustesse : échéances manquées, quantités, prix et durées sans plafond ; XLSX et PDF produits sur
  la boucle asynchrone ; une requête par plan dans l'échéancier ; paniques de fond sans trace.
- Web : en-tête écrasé par un chargement tardif ; champs `[hidden]` affichés ; déconnexion hors
  ligne annulée au retour du réseau ; aucune limite de temps réseau ; bandeau de mise à jour absent.
- Connecteur IA : modèles à raisonnement répondant « Réponse tronquée ».
- Android : pas d'accès hors ligne quand le serveur répond mal ; version de publication non minifiée.

### Faible

Doubles envois sur cinq formulaires, rafraîchissement au changement de site, tableaux débordants,
charge du planning faussée par une virgule, erreurs de génération avalées, format des clés
d'intégration contrôlé avant la base.

### Changements de comportement

- Un compte verrouillé répond 401 « identifiants invalides » au lieu de 429.
- Inclure `secret.key` dans les sauvegardes exige un mot de passe. Une instance réglée autrement
  sauvegarde désormais sans la clé, avec un avertissement au journal : **à vérifier avant mise à
  jour**.
- La liste des stockages est réservée à l'administrateur.
- Années d'échéance limitées à 1900–2200.

## Nettoyage

Code mort retiré (`removeOperation` côté web, `watchOperations` côté Android), `rustls-pemfile`
remplacé (`axum-server` passé en 0.8). Aucun fichier découpé. Aucun keystore, APK ou secret dans Git.

## Optimisations mesurées

Base de 5 sites, 5 000 équipements, 50 000 OT, 100 000 mouvements. La migration `0020` ajoute
12 index ; les gains sont mesurés par groupe, pas index par index.

| Traitement | Avant | Après |
|---|---|---|
| Export des interventions | 309 s | 1,8 à 2,5 s |
| Export des mouvements | 27,7 s | 3,1 à 4,0 s |
| OT ouverts | 3 916 ms | 1,2 ms |
| Liste des OT | 296 ms | 0,9 ms |
| État du stock | 2 252 ms | 52 à 79 ms |
| Instantané hors ligne | 1 670 ms | 158 à 287 ms |
| Indicateurs | 860 ms | 74 à 124 ms |
| Annulation d'un import de 20 000 lignes | 23,8 s | 2,1 s |
| Fichiers redemandés au rechargement web | 12 | 2 |
| APK de publication | 38,4 Mo | 24,7 Mo |

Import de 20 000 lignes : simulation 4,3 à 9,2 s, exécution 5,7 à 10,8 s, pic mémoire cumulé
149 Mio (export compris) ; `/api/health` sous 119 ms pendant la simulation.

## Résultats de validation

| Commande | Résultat |
|---|---|
| `cargo fmt --all --check` | 0 écart |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | 0 alerte |
| `cargo test --workspace --locked` | 335 réussis, 0 échec, 1 ignoré (S3) |
| `cargo audit` | 0 vulnérabilité, 4 paquets non maintenus (`chrono`, `zbus_names`, `zvariant`, `zvariant_derive`) |
| `node --check static/*.js` | 0 erreur |
| `node --test tests/*.test.js` | 40 sur 40 |
| `node tests/e2e/hors-ligne.mjs` | 8 étapes sur 8 |
| `cargo build --release --locked -p apex-server` | réussi |
| `gradlew test assembleDebug lintDebug assembleRelease` | réussi ; 106 tests par variante (3 ignorés en release) ; lint sans constat |

Essais réels :

- **SMTP TLS** : serveur de test local ; autorité d'entreprise acceptée en STARTTLS et en TLS,
  autorité étrangère et certificat non reconnu refusés avant authentification.
- **S3** : `integration_minio` réussi contre un MinIO compilé sur le poste (écriture, relecture,
  suppression).
- **IA** : Ollama `qwen3.5:4b` ; connexion réussie et import assisté en 6,9 s, la colonne
  « Matricule usine », laissée vide par l'analyse locale, reconnue comme numéro de série.
- **Signature Android** : APK signé avec une clé jetable, `apksigner verify` valide, clé et APK
  supprimés.
- **Captures** : régénérées depuis une instance temporaire `0.9.0`, par `tests/e2e/captures.mjs`.

Non vérifié : la CI modifiée (droits, actions épinglées, `assembleRelease`) et le téléchargement
de Gradle avec la nouvelle somme de contrôle n'ont pas été exécutés.

## Points résiduels

À essayer sur appareil avec l'APK de publication signé :

1. Connexion, synchronisation, puis mise à jour par-dessus la version installée avec une file non vide.
2. Scan QR et envoi différé (CameraX, ML Kit et WorkManager minifiés).
3. Photo avec rotation dans l'appareil photo.
4. Ajout et ouverture d'un document.
5. Redémarrage avec le serveur arrêté.

Sur le web : caméra d'un téléphone réel, mise à jour d'une PWA déjà installée.

Connus, non corrigés (reportés à `1.0`) :

- Un tiers peut toujours verrouiller un compte en connaissant son identifiant (un verrou par compte
  et adresse demande une nouvelle table).
- Android déchiffre tout le cache à chaque rafraîchissement : lent possible sur un gros site, non
  mesuré.
- Web : « Charger plus » des sauvegardes et des événements d'intégration sans numéro de séquence
  (listes sans filtre) ; compteur d'alertes du magasin chargé sans filtre de site.
- Limite par adresse partagée derrière un proxy non déclaré.

## Compléments livrés en `0.9.1`

| Résiduel | Correctif | Preuve |
|---|---|---|
| Sessions glissantes sans durée maximale | 30 jours par défaut, `APEX_MAINT_SESSION_MAX_DAYS` (1 à 365), purge comprise | Session active expirée au 30e jour |
| Requêtes lentes (slowloris) | En-têtes attendus 20 s au plus ; corps interrompu après 30 s de silence ou sous 4 Kio/s au-delà d'une minute ; HTTP/1.1 seul, y compris en TLS | Connexions muettes ou incomplètes fermées ; corps au goutte-à-goutte coupé, envoi normal de 10 minutes accepté |
| Injection de consignes dans un fichier importé | Aucun changement nécessaire : le validateur refuse déjà tout hors catalogue, et `admin` n'est pas un rôle importable | Sept réponses hostiles ou altérées : aucun champ inventé, aucun compte écrit |
| Recherche d'équipements relisant la supervision | Seule la liste est relue à la frappe | `tests/listes.test.js` |
| Réponse tardive écrasant un filtre récent | Numéro de séquence par liste | `tests/listes.test.js` |
| Suivi d'import arrêté à la première coupure | Nouvelles tentatives (1 à 16 s), puis « Reprendre le suivi » | `tests/listes.test.js` |
| Android : « Télécharger l'autorité » sans navigateur | Message au lieu d'un plantage | Code ; non essayé sur appareil |
| Android : document perdu en quittant l'application | Copie privée jusqu'à l'ouverture, ouverture au retour, restes partiels effacés | `DocumentDownloadTest` |

HTTP/2 n'est plus proposé en TLS : la détection automatique du protocole attendait les premiers
octets sans aucun délai.

## Intégration continue rejouée sur le poste (`0.9.1`)

| Job de la CI | En local | Résultat |
|---|---|---|
| `rust` (Windows) | oui | `fmt` et `clippy` propres ; 339 tests, 1 ignoré (S3) |
| `rust` (Ubuntu) | **non** | ni Docker ni distribution WSL utilisable avant redémarrage du poste |
| `msrv` | en partie | `cargo +1.95.0 check` sous Windows ; la cible Linux reste à la CI GitHub |
| `audit` | oui | 0 vulnérabilité, 4 paquets non maintenus |
| `js` | oui | `node --check` propre ; 69 tests sur 69 |
| `e2e` | oui (Windows) | 8 étapes sur 8 |
| `android` | oui | 112 tests par variante (3 ignorés en release), lint sans constat, APK release non signé |
| `windows` | oui | installateur `0.9.1` construit avec Inno Setup, non signé |
| `deb` (amd64, arm64) | **non** | faute de Linux ; scripts seulement contrôlés par `sh -n` |

La CI GitHub de la version `0.9.1` exécute ensuite tous ces jobs, Linux et DEB compris : au premier
passage un test Android sensible aux deux adresses de `localhost` sous Linux a échoué, corrigé
avant la fusion.

Le workflow passe `actionlint` 1.7.7. La somme `distributionSha256Sum` a été éprouvée dans un
dossier Gradle neuf : distribution officielle acceptée, somme fausse refusée.
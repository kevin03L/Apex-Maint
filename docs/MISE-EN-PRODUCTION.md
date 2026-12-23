# Runbook de mise en production

Procédure pour passer une instance existante à la version `0.9.1`, qui ajoute les migrations
`0017` à `0020`. La migration `0020` (index de performance) s'applique aussi à une instance déjà en
`0.9.0` : une sauvegarde préalable reste nécessaire. Les commandes détaillées de sauvegarde,
restauration et retour arrière sont dans [ADMINISTRATION.md](ADMINISTRATION.md).

> **Attention, sauvegardes automatiques.** Depuis `0.9.1`, `secret.key` n'est incluse dans une
> sauvegarde réglée dans l'application que si un **mot de passe de sauvegarde** est configuré. Une
> instance réglée sans mot de passe continue de sauvegarder, mais **sans la clé** (avertissement au
> journal) : sans elle, les secrets chiffrés (SMTP, S3, connecteur IA) sont perdus à la
> restauration. Avant la mise à jour, définir le mot de passe dans « Paramètres → Sauvegardes ».

## 0. Préparer les paquets

1. Pousser la version `0.9.1` et son tag : la CI construit l'installateur Windows (non signé), les
   DEB amd64 et arm64 et un APK **de mise au point**. Attendre que tous les travaux soient verts,
   dont `msrv`, `audit`, `e2e` et `android`.
2. Construire l'APK de publication sur le poste qui détient la clé de signature (la **même** que
   celle de la version installée sur les appareils), dans `android\` :
   `.\gradlew.bat assembleRelease`, puis
   `apksigner verify --print-certs app\build\outputs\apk\release\app-release.apk`.
3. Conserver l'installateur et le paquet de la version **actuellement** en service
   (`0.9.0` ou antérieure).

## 1. Répéter sur une instance de recette

Restaurer une copie de la base de production sur une instance distincte, l'ouvrir avec la
nouvelle version, et y faire les essais de l'étape 6.

## 2. Sauvegarder, avec l'ancien moteur encore installé

Windows (PowerShell administrateur) :

```powershell
$apex = 'C:\Program Files\Apex Maint\apex-maint.exe'
```

```powershell
$cfg = 'C:\ProgramData\Apex Maint\config\apex-maint.toml'
```

Écrire le mot de passe d'archive dans un fichier réservé à l'administrateur (`$mdp`), puis :

```powershell
& $apex backup --config $cfg --with-secret-key --password-file $mdp
```

Linux :

```sh
read -rsp 'Mot de passe de l'\''archive : ' MDP; echo
printf '%s' "$MDP" | sudo -u apex-maint apex-maint backup --config /etc/apex-maint/apex-maint.toml --with-secret-key --password-file -
```

- [ ] Archive copiée **hors du serveur**, mot de passe rangé séparément.
- [ ] Archive restaurée une fois sur l'instance de recette.
- [ ] Ne pas compter sur la sauvegarde automatique de l'installateur Windows : elle n'inclut pas
      `secret.key`. Le paquet DEB ne sauvegarde rien.

## 3. Vérifier la configuration

- [ ] Connecteur IA (facultatif) : `APEX_MAINT_LLM_API_KEY`, `APEX_MAINT_LLM_API_KEY_HOST`
      (serveur compatible), `APEX_MAINT_LLM_ALLOW_PRIVATE_NETWORKS` (Ollama, vLLM : **refusés par
      défaut**).
- [ ] SMTP : le certificat du serveur doit être reconnu par le magasin du système. Pour une
      autorité interne absente de ce magasin, définir `APEX_MAINT_SMTP_CA_CERT` (certificat PEM de
      l'autorité, lisible par le compte du service). La vérification ne se désactive pas ; le nom
      ou l'adresse saisi doit figurer dans le certificat.
- [ ] HTTPS en place (mode TLS du serveur ou proxy) : le mode hors ligne du navigateur l'exige
      hors `localhost`.
- [ ] Derrière un proxy : `trusted_proxies` et `secure_cookie = true`.
- [ ] `demo.enabled = false`, mot de passe administrateur changé.
- [ ] Durée maximale d'une session : 30 jours par défaut, même en activité, à régler au besoin par
      `APEX_MAINT_SESSION_MAX_DAYS` (1 à 365). Les sessions ouvertes depuis plus longtemps se
      reconnectent après la mise à jour : synchroniser les saisies avant.
- [ ] Le serveur ne parle plus que HTTP/1.1, ferme une connexion qui n'envoie pas ses en-têtes en
      20 s et interrompt un envoi sous 4 Kio/s au-delà d'une minute. Un proxy frontal doit s'en
      accommoder (c'est le cas des réglages courants).
- [ ] Les techniciens ont **synchronisé leurs saisies en attente** (web et Android).

## 4. Déployer

1. Arrêter le service (`Stop-Service ApexMaint` ou `sudo systemctl stop apex-maint`).
2. Installer le nouveau paquet. Les migrations s'appliquent au premier démarrage.
3. Démarrer le service, puis contrôler :
   - [ ] `GET /api/health` répond 200 et annonce la nouvelle version ;
   - [ ] aucune erreur au journal ;
   - [ ] connexion, anciens ordres de travail lisibles, clôture d'un ordre d'essai ;
   - [ ] rechargement des navigateurs (nouvelle version du service worker).
4. Publier l'APK par-dessus la version installée, **sans désinstaller**.

## 5. Retour arrière

Les migrations ne sont pas réversibles : l'ancien moteur refuse une base plus récente (code de
sortie 6). Décider le retour **avant** que des saisies importantes ne s'accumulent : tout ce qui
suit la sauvegarde est perdu.

1. Arrêter le service.
2. Réinstaller l'ancien paquet, service arrêté.
3. Mettre de côté les seuls fichiers `apex-maint.db*` (pas le dossier de données).
4. Restaurer l'archive de l'étape 2 (`apex-maint restore <archive> --config <fichier>
   --password-file <fichier>`, confirmation `RESTAURER`), rendre les droits au compte du service
   sous Linux, redémarrer.

Commandes complètes : [ADMINISTRATION.md](ADMINISTRATION.md#revenir-en-arrière).

## 6. Derniers essais manuels, sur matériel et services réels

- [ ] Fournisseur IA réel : « Tester la connexion », puis un import assisté.
- [ ] SMTP réel : e-mail de test et réinitialisation de mot de passe, rendu dans la messagerie.
- [ ] S3 ou MinIO réel, si utilisé :
      `cargo test -p apex-core --locked --lib integration_minio -- --ignored` avec
      `APEX_MINIO_ENDPOINT`, `APEX_MINIO_BUCKET`, `APEX_MINIO_ACCESS_KEY`, `APEX_MINIO_SECRET`.
- [ ] Appareil Android : saisir hors ligne avec l'ancienne version, mettre à jour, synchroniser.
- [ ] Téléphone en HTTPS : couper le réseau, fermer puis rouvrir l'application, clôturer,
      reconnecter.
- [ ] Imprimante : une planche d'étiquettes (deux pages pour 27), scanner les codes QR ; une fiche
      d'intervention PDF.
- [ ] Export réel de l'ancienne GMAO, en simulation
      ([IMPORT-ET-IA.md](IMPORT-ET-IA.md)). Aucun préréglage n'est validé sur un export réel.
- [ ] Les temps saisis avant la mise à niveau n'ont pas de coût de main-d'œuvre ; les ressaisir
      applique le taux actuel.

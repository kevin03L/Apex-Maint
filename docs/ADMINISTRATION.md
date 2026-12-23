# Administration d'Apex Maint

L'utilitaire `apex-maint-admin` reprend celui de Supervision : configuration, assistant initial,
état local, service, journaux, diagnostics, sauvegardes et maintenance. Les opérations longues
s'exécutent hors du fil graphique. Fermer l'utilitaire n'arrête pas le moteur.

## Sauvegarde et restauration

`apex-maint backup [--output <dossier>] [--include-files folder_only|all|none]`
`[--with-secret-key] [--password-file <fichier|->]` crée une archive cohérente **à chaud**
(`VACUUM INTO` : le moteur peut rester démarré). Aucun script supplémentaire n'est nécessaire.

- Contenu : base SQLite, `apex-maint.toml`, documents des stockages en dossier (`folder_only`,
  défaut ; `all` ajoute S3) et, avec `--with-secret-key` seulement, `secret.key`.
- Sans `--with-secret-key`, la commande avertit que la clé manque. Avec la clé mais sans mot de
  passe, elle avertit que l'archive est en clair. Les avertissements vont sur la sortie d'erreur ;
  la sortie standard reste en JSON. Ni la clé ni le mot de passe ne sont journalisés.
- Le mot de passe (AES-256) se lit dans un fichier **UTF-8 sans BOM**, ou sur l'entrée standard
  avec `-`. Le mot de passe enregistré dans l'interface ne s'applique qu'aux sauvegardes lancées
  par le moteur (interface web et planification), pas à la ligne de commande.
- Destination par défaut : dossier réglé dans l'interface, sinon `backups` du dossier de données.
  **Copiez les archives hors du serveur.** Sous Linux, elles sont créées en `0600` ; sous Windows,
  elles héritent des droits du dossier de destination : choisissez un dossier restreint.

### Windows (PowerShell ouvert en administrateur)

````powershell
$apex = 'C:\Program Files\Apex Maint\apex-maint.exe'
$cfg = 'C:\ProgramData\Apex Maint\config\apex-maint.toml'
$mdp = 'C:\ProgramData\Apex Maint\data\mdp-sauvegarde.txt'
# Écrire le mot de passe dans $mdp avec un éditeur (UTF-8 sans BOM), puis :
& $apex backup --config $cfg --with-secret-key --password-file $mdp

# Restauration, moteur arrêté (taper RESTAURER à la confirmation)
Stop-Service ApexMaint
& $apex restore 'D:\coffre\apex-maint-....zip' --config $cfg --password-file $mdp
Start-Service ApexMaint
Remove-Item $mdp
````

### Linux (paquet DEB)

````sh
cfg=/etc/apex-maint/apex-maint.toml
read -rsp 'Mot de passe de l'\''archive : ' MDP; echo
printf '%s' "$MDP" | sudo -u apex-maint apex-maint backup --config $cfg --with-secret-key --password-file -

# Restauration, moteur arrêté. En root, car la configuration est réécrite, puis les droits sont
# rendus au compte du service. La confirmation est lue dans le terminal : le mot de passe passe
# donc par un fichier temporaire réservé à root.
sudo systemctl stop apex-maint
sudo install -m600 /dev/null /root/mdp-sauvegarde
printf '%s' "$MDP" | sudo tee /root/mdp-sauvegarde >/dev/null
sudo apex-maint restore /chemin/apex-maint-....zip --config $cfg --password-file /root/mdp-sauvegarde
sudo chown -R apex-maint:apex-maint /var/lib/apex-maint
sudo rm /root/mdp-sauvegarde
sudo systemctl start apex-maint
````

Une instance portable s'utilise de la même façon avec son propre `--config`. Sur un poste neuf,
créez d'abord la configuration (`apex-maint config init`) : la restauration conserve les chemins
et le fichier de base de la cible.

La restauration vérifie les empreintes et l'intégrité de la base, et refuse une archive d'un schéma
plus récent que le binaire. Sans `--force`, elle demande confirmation puis, si une base existe,
crée une sauvegarde de sécurité (mot de passe de l'archive restaurée, clé secrète incluse).
`--force` supprime la confirmation **et** cette sauvegarde. L'option interne `--confirmed` sert à
la confirmation graphique et conserve la sauvegarde. Si l'archive ne contient pas `secret.key`, la
clé en place est conservée ; à défaut, ressaisissez les secrets (IA, SMTP, S3).

## Mise à niveau et retour arrière

Les migrations (dont `0017` à `0020`) sont compilées dans le moteur et appliquées au premier
démarrage. **Elles ne sont pas réversibles**, et un moteur plus ancien refuse de démarrer sur une
base plus récente (code de sortie 6). Le retour arrière consiste à réinstaller l'ancienne version
et à restaurer la sauvegarde faite **avant** la mise à niveau ; les saisies postérieures sont
perdues.

### Avant la mise à niveau

1. Sauvegardez avec l'**ancien** moteur encore installé (commandes ci-dessus). Ne lancez pas
   `backup` avec le nouveau binaire sur l'ancienne base : il la migrerait d'abord.
2. Copiez l'archive hors du serveur et conservez l'installateur ou le paquet de l'ancienne version.

L'installateur Windows sauvegarde de lui-même quand le service existe, mais **sans**
`secret.key` ni mot de passe. Le paquet DEB ne sauvegarde rien.

### Revenir en arrière

La base migrée doit être mise de côté **après** la réinstallation et **avant** la restauration :
sinon la sauvegarde de sécurité de l'ancien moteur échoue sur ce schéma inconnu. Déplacez
seulement les fichiers `apex-maint.db*`, pas le dossier de données (il contient les sauvegardes,
les documents et la clé).

Windows (administrateur), avec les variables `$apex`, `$cfg`, `$mdp` ci-dessus :

````powershell
Stop-Service ApexMaint
# Lancer l'ancien installateur, sans démarrer le service ensuite.
$data = 'C:\ProgramData\Apex Maint\data'
New-Item -ItemType Directory "$data\base-apres-maj"
Move-Item "$data\apex-maint.db*" "$data\base-apres-maj"
& $apex restore 'D:\coffre\avant-maj.zip' --config $cfg --password-file $mdp
Start-Service ApexMaint
````

Linux :

````sh
sudo systemctl stop apex-maint
sudo apt-get install --allow-downgrades ./apex-maint_ANCIENNE_amd64.deb
# Le paquet relance le service, qui échoue sur la base récente : c'est attendu.
sudo systemctl stop apex-maint
sudo mkdir /var/lib/apex-maint/base-apres-maj
sudo sh -c 'mv /var/lib/apex-maint/apex-maint.db* /var/lib/apex-maint/base-apres-maj/'
# Puis restaurer comme ci-dessus (restore, chown, start).
````

## Variables d'environnement du service

Facultatives, pour le [connecteur IA](IMPORT-ET-IA.md) : `APEX_MAINT_LLM_API_KEY`,
`APEX_MAINT_LLM_API_KEY_HOST`, `APEX_MAINT_LLM_ALLOW_PRIVATE_NETWORKS`.

Pour les e-mails : les autorités de certification du système sont acceptées ;
`APEX_MAINT_SMTP_CA_CERT` ajoute le certificat PEM d'une autorité interne.

Pour les sessions : `APEX_MAINT_SESSION_MAX_DAYS` fixe leur durée de vie maximale, même en
activité (1 à 365 jours, 30 par défaut).

**Linux** : une ligne `NOM=valeur` par variable dans `/etc/apex-maint/environment`, lu par l'unité
systemd s'il existe.

````sh
sudo install -m600 /dev/null /etc/apex-maint/environment   # seulement s'il n'existe pas
sudoedit /etc/apex-maint/environment
sudo systemctl restart apex-maint
````

**Windows** (administrateur) : la commande remplace toute la liste, indiquez chaque variable voulue.

````powershell
New-ItemProperty -Path 'HKLM:\SYSTEM\CurrentControlSet\Services\ApexMaint' -Name Environment `
    -PropertyType MultiString -Force -Value @('APEX_MAINT_LLM_ALLOW_PRIVATE_NETWORKS=127.0.0.1')
Restart-Service ApexMaint
````

Cette valeur du registre est lisible par les utilisateurs du poste : préférez saisir la clé d'API
dans l'interface, où elle est chiffrée.

## Maintenance

`apex-maint purge [--dry-run] [--older-than <années>]` (minimum 2 ans) conserve les références
encore utilisées. Une sauvegarde précède toute purge réelle. Les orphelins ne sont jamais effacés.
`apex-maint files verify [--storage <id>] [--sample <n>]` contrôle les empreintes et les orphelins.
`apex-maint files migrate --from <id> --to <id> [--dry-run]` copie et vérifie avant de changer les
références ; les fichiers source sont conservés et l'opération peut reprendre.

Les réglages et les formats JSON sont décrits dans [API phase 8](API-PHASE-8.md).

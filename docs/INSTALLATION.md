# Installation d'Apex Maint

La construction exige Rust 1.95 ou plus récent.

Windows : construire avec `packaging/windows/build-installer.ps1` et Inno Setup 6.
Le service `ApexMaint` utilise LocalService. Les données sont dans `%ProgramData%\Apex Maint`.
Pour un partage UNC, installer avec `apex-maint service install --account DOMAINE\compte` ;
le mot de passe est demandé dans le terminal et transmis uniquement au gestionnaire Windows.
Le compte doit aussi être autorisé par le serveur de fichiers.

Debian / Ubuntu : `sh packaging/linux/build-deb.sh`, sur une machine amd64 ou arm64.
Installer le DEB, lancer l'assistant en administrateur, puis démarrer `apex-maint.service`.
Le paquet active le service mais ne le démarre pas sans configuration.
Pour les chemins personnalisés, ajouter les droits Unix et une surcharge systemd
`ReadWritePaths=`. Les données restent présentes après `apt remove`, et disparaissent avec
`apt purge`. L'interface web est installée dans `/usr/share/apex-maint/static`.

À la première connexion : `admin` / `admin123`, changement du mot de passe obligatoire.
Les variables facultatives (connecteur IA `APEX_MAINT_LLM_*`, e-mails, durée maximale des
sessions) se déclarent pour le service
(`/etc/apex-maint/environment` sous Linux, registre du service sous Windows) : voir
[Administration](ADMINISTRATION.md#variables-denvironnement-du-service).

Avant toute mise à niveau, sauvegardez la base et `secret.key` avec la version en place : les
migrations ne sont pas réversibles. Voir
[Mise à niveau et retour arrière](ADMINISTRATION.md#mise-à-niveau-et-retour-arrière).

Les paquets embarquent cette documentation et le jeu de démonstration (`docs\demo` sous Windows,
`/usr/share/doc/apex-maint/demo` sous Linux).

Ne jamais utiliser une base d'exploitation pour les tests.

La signature Windows reste désactivée ; aucune clé de signature n'est livrée.

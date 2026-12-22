# Importation depuis une autre GMAO et connecteur IA

## Importation

Menu **Administration → Importation** (droit `imports.run` : administrateur et responsable par
défaut). Un lot est toujours rattaché à un site.

1. **Fichier** : CSV ou texte tabulé (UTF-8, UTF-16 ou Windows-1252 ; séparateur `;` `,`
   tabulation ou `|`), XLSX, XLS ou JSON. 10 Mio, 20 000 lignes, 200 colonnes au maximum.
2. **Correspondance** : entité et colonnes détectées, avec un taux de confiance. On corrige les
   colonnes, les valeurs (statuts, priorités, unités…), les valeurs par défaut, le format des dates
   et la stratégie de doublon (ignorer, mettre à jour, créer). La correspondance peut être
   enregistrée sous un nom et réappliquée.
3. **Simulation** obligatoire : mêmes contrôles et mêmes écritures que l'exécution, dans une
   transaction annulée. Les lignes rejetées sont téléchargeables avec leur cause.
4. **Exécution** par lots de 200 lignes, avec progression et compte rendu.

### Contenus et ordre d'exécution

Sites, zones, lignes de production, emplacements, fournisseurs, équipements (parents avant
enfants), pièces et stock, utilisateurs, plans préventifs, historique des interventions.

### Sites

Les sites s'importent en premier, et seul un administrateur peut les créer. Chaque autre contenu
accepte une colonne « Site » : nom d'un site existant, ou nom ou code d'un site décrit dans le même
fichier. Seul le nom est enregistré ; le code ne vaut que pour le lot en cours. Une ligne sans site
va dans le site de rattachement du lot. Un utilisateur non administrateur ne peut désigner que son
propre site. Un lot d'administrateur portant sur plusieurs sites n'est visible que des
administrateurs. L'annulation conserve un site qui contient encore des données.

### Formats reconnus

CSV UTF-8 (avec ou sans BOM), UTF-16 ou Windows-1252 ; séparateur `;`, tabulation, `,` ou `|`.
Dates `JJ/MM/AAAA`, `AAAA-MM-JJ`, `MM/JJ/AAAA` et sérielles Excel (cinq chiffres). L'ordre
jour/mois est déduit de toute la colonne ; si elle se contredit, les dates ambiguës sont rejetées.
Sans indice, la lecture est jour/mois et un avertissement le signale. Montants `1 250,50 €` ou
`1,250.50` ; la convention est déduite de la colonne. Sans indice, `1,250` vaut 1,25 et un
avertissement le signale.
### Règles à connaître

- Les comptes importés n'ont pas de mot de passe utilisable : un responsable le réinitialise.
  Le rôle administrateur ne s'importe pas, et un import ne change jamais le rôle d'un compte.
- Les plans préventifs arrivent avec la **génération automatique désactivée**.
- Les plans à compteur ne s'importent pas.
- Une mise à jour ne change ni le statut ni les dates d'une intervention existante, ni la
  fréquence d'un plan existant.
- **Annuler un lot** supprime (logiquement) ce qu'il a créé et restaure ce qu'il a modifié, sauf
  les enregistrements utilisés ou modifiés depuis, qui sont signalés.
- Le contenu du fichier est effacé après exécution ou après 7 jours.

### Préréglages

Générique, Mobility Work, CARL Source, Coswin, Mainti4, DIMO Maint, SAP PM, MaintainX, Fiix,
UpKeep. **Aucun n'a été validé sur un export réel.** Vérifiez toujours la correspondance proposée.

| Préréglage | Origine des alias | Reste à vérifier |
|---|---|---|
| MaintainX | Listes de colonnes publiées des exports [interventions](https://help.getmaintainx.com/export-work-order-data), [équipements](https://help.getmaintainx.com/export-asset-data) et [pièces](https://help.getmaintainx.com/export-part-data) (en anglais) | Intitulés français, valeurs de statut et de priorité |
| UpKeep | Modèles d'import publiés des [interventions](https://help.onupkeep.com/en/articles/1746947-how-to-import-or-update-work-orders-and-work-order-history), [équipements](https://help.onupkeep.com/en/articles/4723801-how-to-import-update-assets) et [pièces](https://help.onupkeep.com/en/articles/4727791-how-to-import-parts) | Les exports peuvent différer des modèles |
| CARL Source | Balises `mr_*` des [exemples d'échange des demandes](https://webgate.ec.europa.eu/gmao/public/Help/fr/factory/default/ExemplesDeFichiersDechange.html) (format XML, non lu tel quel) | Tous les intitulés des listes exportées en CSV ou Excel |
| Mobility Work | Données [demandées pour une reprise](https://www.mobility-work.com/en/support/excel-cmms-import-data) (libellés descriptifs, pas des en-têtes d'export) | Tous les en-têtes d'export |
| Coswin, Mainti4, DIMO Maint, SAP PM, Fiix, Générique | Alias plausibles, sans source publique vérifiée | Tout |

La détection automatique exige au moins trois en-têtes propres à un logiciel ; les intitulés banals
(`Title`, `Status`, `Asset`, `Code article`…) ne comptent pas et une égalité donne « Générique ».
Si l'origine est connue, choisissez-la dans la liste **GMAO d'origine**.

Ne sont pas devinés, pour éviter les contresens : les échéances et dates prévues (jamais prises
pour une date de création, de début ou de fin), les durées en heures ou estimées (la durée
attendue est en minutes), les quantités minimales, maximales ou réservées (jamais prises pour le
stock). Les statuts composés (statut système SAP « REL CNF PRT »), la valeur « Other » d'un type et
« Do Not Track » se font correspondre à la main. La priorité « None » ou « Aucune » est proposée en
« Moyenne ».

### Tester un export client en simulation

La simulation écrit dans une transaction puis l'annule : aucune donnée métier n'est créée. Le lot
analysé (contenu du fichier compris) et ses rejets sont néanmoins enregistrés dans la base.

**Avant de commencer**

1. De préférence, travaillez sur une **instance de recette** (copie de la base, port distinct de la
   production). Sinon, faites une **sauvegarde** de l'instance (`apex-maint-admin`, voir
   [ADMINISTRATION.md](ADMINISTRATION.md)) et notez l'archive produite.
2. Gardez une copie intacte du fichier reçu. Il contient des données personnelles : ne le placez
   pas dans le dépôt et supprimez les copies de travail à la fin.
3. Connectez-vous avec un compte ayant le droit d'importation. La création de sites demande un
   administrateur.

**À l'écran, menu Administration → Importation**

1. Étape **Fichier** : choisissez le fichier et, si elle est connue, la **GMAO d'origine** (sinon
   « Détection automatique »). Si la case « Demander l'aide de l'IA » est proposée, laissez-la
   décochée sans accord du client. Cliquez sur **Analyser le fichier**.
2. Étape **Correspondance** : contrôlez « GMAO détectée », puis pour chaque tableau la case
   **Importer**, le **Contenu** et, colonne par colonne, le **Champ Apex Maint** (« — Ignorer — »
   pour une colonne inutile). Renseignez les « Valeur par défaut » des champs requis sans colonne.
   Dans **Correspondance des valeurs**, aucune ligne ne doit rester sur « — Non reconnue (ligne
   rejetée) — » sans décision.
3. Choisissez **Doublons** (« Ignorer » pour un premier essai) et **Format des dates** (imposez
   jour/mois/année ou mois/jour/année si le client le confirme).
4. Cliquez sur **Simuler l'import**.

**Lire le résultat**

- « Résultat de la simulation » donne les totaux **à créer**, **à mettre à jour**, **ignorées** et
  **rejetées**, puis le détail par contenu.
- **Avertissements** : ordre jour/mois, séparateur décimal, techniciens inconnus (l'intervention
  serait importée sans affectation ; la recherche porte sur l'identifiant, le nom affiché ou
  l'e-mail, sur le site de la ligne).
- **Premières lignes rejetées** n'est qu'un extrait. Téléchargez **Lignes rejetées (CSV)** :
  séparateur `;`, colonnes « Feuille », « Ligne », « Cause du rejet », suivies des valeurs
  d'origine. Triez par cause et traitez d'abord les plus fréquentes : « Champ requis manquant »
  (colonne ou valeur par défaut), « Référence orpheline » (équipements absents ou code différent),
  « hors référentiel » (correspondance des valeurs), « Doublon dans le fichier ».
- Corrigez avec **Revoir la correspondance** (ou le fichier, puis un nouveau lot) et simulez à
  nouveau jusqu'à un résultat stable.

**Points à contrôler**

- Le nombre de lignes lues correspond à l'export (créées + mises à jour + ignorées + rejetées).
- Accents corrects dans les exemples (encodage).
- Au moins cinq dates comparées à la GMAO d'origine, dont un jour supérieur à 12.
- Quelques prix et quantités (virgule ou point, milliers), unité des durées (minutes).
- Statuts, priorités, criticités et types ; codes d'équipement et hiérarchie parent/enfant.
- Le site de rattachement et l'ordre des fichiers : équipements et utilisateurs avant plans et
  interventions. Entre deux fichiers distincts, la simulation du second ne voit pas ce que le
  premier créerait : exécutez le premier sur la recette avant de simuler le second.

**Critères pour autoriser l'exécution**

- Aucune colonne importante ignorée ou mal affectée, aucune valeur non reconnue sans décision.
- Chaque rejet restant est compris et accepté par écrit par le client (nombre et cause).
- Avertissements relus ; comptages cohérents avec l'export.
- Sauvegarde récente disponible avant toute exécution en production.

Exécutez avec **Exécuter l'import** puis confirmez (**Exécuter**). Sans ces critères, cliquez sur
**Abandonner ce lot** à l'étape Correspondance (accessible par **Revoir la correspondance**) : le
contenu du fichier est effacé.

**Annuler un lot exécuté** : dans **Lots précédents**, **Ouvrir** le lot puis **Annuler ce lot** et
confirmer (**Annuler le lot**). Les éléments utilisés ou modifiés depuis sont conservés et
signalés ; s'il faut revenir exactement à l'état antérieur, restaurez la sauvegarde.

### Jeu de démonstration

`docs/demo/donnees-demo.json` s'importe tel quel (site de démonstration avec `demo.enabled =
true`) et remplit zones, lignes, équipements, stock, utilisateurs, plans et interventions.

## Connecteur IA (facultatif)

Menu **Administration → Connecteur IA**, administrateur uniquement. Désactivé par défaut ;
l'application fonctionne entièrement sans.

| Fournisseur | Adresse | Modèle |
|---|---|---|
| Anthropic | `https://api.anthropic.com` | ex. `claude-opus-5-6` |
| OpenAI | `https://api.openai.com/v1` | à saisir |
| Google Gemini | `https://generativelanguage.googleapis.com/v1beta` | ex. `gemini-3.8-flash` |
| Compatible (Ollama, vLLM, Mistral, Azure…) | saisie par l'administrateur | à saisir |

- **Clé** chiffrée (AES-256-GCM, clé maître `secret.key` du dossier de données), jamais renvoyée
  ni journalisée. La variable d'environnement `APEX_MAINT_LLM_API_KEY` du service la remplace ;
  vers un serveur compatible, elle n'est envoyée que si `APEX_MAINT_LLM_API_KEY_HOST` nomme son hôte.
  Changer de fournisseur ou d'URL efface la clé enregistrée.
- **Données transmises**, seulement si l'importateur coche l'assistance : noms des feuilles,
  en-têtes et au plus 10 lignes, avec noms de personnes, e-mails et téléphones masqués par défaut.
  Le masquage repère les colonnes par leur nom : un nom écrit dans un texte libre peut passer.
- **Réponse** : JSON contrôlé champ par champ. Le modèle propose ; il n'écrit rien. En cas
  d'échec (délai, quota, format), l'analyse locale reste.
- **Anti-SSRF** : liaison locale, métadonnées des nuages, diffusion et plages réservées toujours
  refusées (y compris sous forme IPv6 encapsulée) ; aucune redirection suivie ; l'hôte est résolu,
  chaque adresse contrôlée, puis ces adresses sont imposées au client HTTP (pas de seconde
  résolution). Derrière un proxy sortant (fournisseurs en ligne), la résolution finale est celle du
  proxy.
- Appels limités à 20 par minute.

### Modèle local ou sur le réseau privé

La boucle locale et les réseaux privés sont **refusés par défaut**. Pour Ollama, vLLM ou un autre
serveur local, déclarez dans l'environnement du service moteur, puis redémarrez-le :

````text
APEX_MAINT_LLM_ALLOW_PRIVATE_NETWORKS=127.0.0.1
````

La valeur est une liste d'hôtes ou d'adresses séparés par des virgules, ou `true` pour toute
adresse locale. HTTP non chiffré n'est admis que vers ces adresses.

### Refus du modèle (Claude)

Par défaut, un refus est définitif : la demande n'est envoyée qu'au modèle choisi, et l'analyse
locale reste. L'administrateur peut cocher le repli : la requête porte alors `fallbacks: "default"`
et l'en-tête `anthropic-beta: server-side-fallback-2026-07-01` (modèles Claude Opus 5, Fable 5 et
Sonnet 5.5 et 5.6). Anthropic, et lui seul, peut alors traiter la demande refusée avec un autre de
ses modèles, choisi selon le motif du refus, avec les conditions de conservation de ce modèle. Aucun
repli ne va vers un autre fournisseur, et une erreur (délai, quota, panne) n'en déclenche aucun.
La durée de conservation dépend d'abord du modèle choisi : certains modèles Claude imposent 30 jours.

## Clé secrète du serveur (`secret.key`)

`data/secret.key` (32 octets, lecture réservée au compte du service : `0600` sous Linux, droits
restreints sous Windows) chiffre les secrets enregistrés : clé d'API IA, mot de passe SMTP, secrets
S3. Elle ne doit jamais être versée dans Git.

- **Sauvegarde** : elle n'est pas incluse par défaut. Activez l'inclusion de la clé secrète dans les
  sauvegardes (outil d'administration, ou option `--with-secret-key`) et protégez ces archives par
  un mot de passe, ou copiez le fichier à part, dans un coffre.
- **Restauration** : restaurez une archive qui la contient, ou, moteur arrêté, remettez le fichier à
  sa place en conservant ses droits, puis redémarrez.
- **Absente, abîmée ou remplacée** : le moteur démarre. Une clé absente est recréée ; un fichier de
  taille invalide est conservé sous `secret.key.invalide-<date>` puis remplacé, avec un
  avertissement au journal. Les secrets enregistrés deviennent illisibles : la page Connecteur IA le
  signale ; ressaisissez la clé d'API (ou définissez `APEX_MAINT_LLM_API_KEY`), le mot de passe
  SMTP et le secret S3.
- **Rotation** : moteur arrêté, renommez le fichier, redémarrez, puis ressaisissez ces secrets.

## Compléments métier

- **Demandes d'intervention** : créées par un profil sans droit de modification, elles sont « à
  valider ». Un responsable les qualifie (priorité, technicien, date) ; un technicien ne peut pas
  les prendre en charge avant.
- **Réouverture** d'une intervention close (responsable, motif obligatoire), sauf préventive.
- **Gammes** : opérations d'un planning, recopiées dans chaque intervention générée ; les
  opérations obligatoires bloquent la clôture.
- **Planning** : semaine par technicien, travaux à planifier, charge.
- **Référentiels** : zones et ateliers, causes de panne, taux horaire.
- **Indicateurs** (`/api/reports/kpi`, widget « Indicateurs de maintenance ») : arriéré,
  retards, part du préventif, disponibilité, coûts pièces et main-d'œuvre.

### Limites

- Hors ligne (web et Android) : gammes à cocher, diagnostic de clôture, criticité, zones et causes
  de panne sont disponibles. Une clôture refusée à la synchronisation reste dans « À résoudre », avec
  la liste de ce qui manque, pour être corrigée et renvoyée. Les coûts sont calculés par le serveur.
- Le temps repris d'une autre GMAO n'a pas de coût de main-d'œuvre.

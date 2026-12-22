# Capacités et validation

Cette page distingue le code présent, les contrôles automatisés et les comportements qui nécessitent Windows. Elle doit être mise à jour à partir des résultats réellement obtenus, sans déduire un succès de la seule présence d'un module.

## État des modules

| Capacité | Portée visée dans cette version | Limites et vérification |
| --- | --- | --- |
| Interface | Dashboard, volumes, explorateur, inventaires, doublons, historique, paramètres, aide | Aucun disque fictif en navigateur ; contrôles automatisés ciblés du clavier et des thèmes ; Narrateur et échelles Windows à valider |
| Volumes | GUID de volume et points de montage Windows, capacité et libre, association aux disques physiques et indicateur de pénalité de recherche si disponible | Volume ≠ disque physique ; type SSD inconnu si non établi ; remplissage distinct des indications matérielles |
| Analyse | Parcours réel en profondeur, compteurs, catégories, identités, liens/reparse/autres périphériques signalés et ignorés, annulation | Lecture non atomique ; chemins accessibles et identifiés seulement ; allocation de fichiers hors métadonnées répertoires ; essais Windows requis |
| Index local | SQLite WAL par lots de 1 000, recherche bornée à 500 et interface paginée à 50, historique et différences par chemin entre analyses ; résultats durables consultables après échec ou interruption | Synthèse interrompue partielle, statut `failed`, fin et exclusions inconnues ; comparaison refusée si volumes/racines/couverture divergent ou analyses incomplètes ; pas d'USN ; performances non mesurées à plusieurs millions de fichiers |
| Jeux | Steam via bibliothèque/manifeste vérifiés ; Epic via `.item` et dossier existant ; Xbox standard via manifeste GDK `MicrosoftGame.config`, version et exécutable local vérifiés | Xbox limité aux dossiers `XboxGames` des volumes ; bibliothèques personnalisées et anciennes installations WindowsApps non couvertes ; EA, Ubisoft, Battle.net et Riot absents ; aucune extrapolation depuis un `.exe` |
| Applications | Registres Windows HKCU/HKLM 32/64 bits ; packages MSIX du compte via commande PowerShell fixe en lecture seule ; dossier lisible canonique pour les recherches dans l'index Windows | MSIX ne prouve pas une origine Microsoft Store ; taille déclarée = estimation ; pas de date d'utilisation inventée ; inventaire Linux explicitement indisponible |
| Désinstallation | MSI GUID cible explicite, exécutable local enregistré, Steam et retrait MSIX du compte courant ; confirmation à usage unique, attente du processus, codes documentés et historique durable | Réussite/annulation/échec/redémarrage connus pour MSI ; absence du package MSIX vérifiée par script fixe ; délégation Steam ou suivi interrompu = inconnu ; mécanismes Epic/Xbox non intégrés ; exécution réelle à valider sous Windows |
| Résidus | Identité canonique de l'installation persistée avant retrait, données d'une famille MSIX et cache shaders Steam quand liés à un identifiant vérifié ; réexamen après retrait | À vérifier et non supprimable ; remplacement/lien refusé ; inventaire incomplet ne prouve pas l'absence ; aucun balayage général AppData/registre ni preuve d'appartenance exclusive |
| Nettoyage | Catalogue des temporaires utilisateur connus, certains caches Chrome/Edge/Firefox et fichiers Cargo/npm justifiés par manifestes ; identité et modification revérifiées ; sélection manuelle | Limites 50 000 fichiers examinés/10 000 candidats, troncature visible ; tailles logiques ≠ gain garanti ; usage actif non établi ; exécution bloquée, purge définitive non implémentée et aucun nettoyage système automatique |
| Doublons | Taille, SHA-256 complet, comparaison octets, identité du handle et dates avant/après ; liens physiques exclus | Résultats bornés à 1 000 chemins par groupe et 10 000 au total, troncature signalée ; sélection manuelle ; pas de preuve que deux copies sont inutiles |
| Quarantaine | Moteur Windows par handles, destination UUID sur le même volume, sans écrasement, journal durable et restauration liée aux identités de parents ; reprise conservatrice après interruption | Production bloquée par `NATIVE_MUTATIONS_ENABLED = false` ; fixtures unitaires peuvent éprouver le moteur sur des fichiers temporaires ; 0 octet libéré ; permissions fichier conservées, sans chiffrement ni garantie de confidentialité |
| Rapports | JSON de synthèse et diagnostics disponibles, CSV limité à 100 000 entrées avec colonnes `scan_status` et `scan_finished_unix` | Fin inconnue = cellule vide ; CSV sans entrée = en-tête seul, consulter le JSON pour la synthèse ; diagnostics de synthèse bornés à 100 ; chemins privés possibles ; export exhaustif au-delà de la borne et PDF non disponibles |
| Informations matérielles | Lecture manuelle de `Get-PhysicalDisk` / `Get-Disk` / `Get-StorageReliabilityCounter` avec durée et sortie bornées, statut Windows et compteurs disponibles | Lecture réelle sur matériel Windows à valider ; association inconnue sans identifiant commun ; absence conservée ; endurance consommée ≠ santé restante ; pas de SMART constructeur universel |

## Vérifications

Les fixtures Playwright simulent uniquement les réponses natives et ne valident pas les APIs Windows. Les tests Rust et IPC utilisent de vrais fichiers et SQLite dans des répertoires isolés. La présence de tests Windows compilables ne vaut pas exécution de ces tests sur Windows.

| Contrôle | Résultat |
| --- | --- |
| Construction frontend TypeScript/Vite | Réussie ; aucune erreur TypeScript |
| Tests Rust atlas-core | **81 réussis, 0 échec** sur Linux : 43 tests unitaires, 10 tests du catalogue de nettoyage et 28 tests d'intégration `storage_workflow` ; index, interruptions, journal et résultats officiels couverts |
| Tests unitaires frontend | **4 réussis** : unités, valeurs invalides, proportions de treemap et liens comptés une fois |
| Test adaptateur Tauri / IPC | **1 réussi** sur les modules complémentaires : vrai index SQLite, requêtes par volume, export, catalogue de nettoyage, annulation, informations matérielles Linux explicitement indisponibles et refus des mutations |
| Clippy Rust | Réussi sur tout le workspace avec `--all-targets -- -D warnings`, sur Linux et cible Windows GNU ; les contrôles Windows sont des compilations depuis Linux |
| Tests interface Playwright/Chromium | **21 réussis, 0 échec**, puis vérification ciblée réussie après la correction à 150 % : isolation des volumes et réponses anciennes, treemap sans tailles imbriquées, résultats durables après échec fatal, catalogue de nettoyage, suivi officiel, historique, lecture matérielle sur demande, erreurs et états inconnus ; clavier, thèmes et petite fenêtre |
| Audit des dépendances npm | **0 vulnérabilité signalée**, dépendances de production et de développement incluses |
| Vérification adaptateur Tauri pour cible Windows GNU | `cargo check` réussi depuis Linux ; compilation des tests/clippy du cœur pour Windows réussie ; aucun lancement natif Windows déduit |
| Construction adaptateur Tauri Linux | Binaire construit avec `--features custom-protocol --locked`, lancé avec son frontend embarqué et capacité réelle du volume affichée. Absence du serveur Vite vérifiée : aucun port 1420 à l'écoute et connexion directe refusée. Les analyses et résultats SQLite réels ont également été consultés dans la fenêtre native |
| Récupération sous Wine | **13 tests exécutés, 13 réussis**, dans un préfixe isolé. **3 scénarios exclus explicitement** parce que leurs namespaces ne sont pas correctement reproduits par cet environnement : substitution par jonction, lien symbolique et alias DOS de sous-dossier. Ils restent obligatoires sur Windows réel ; l'activation de production demeure bloquée |
| APIs sur Windows réel | Non exécutées dans l'environnement Linux ; Wine ne valide pas NTFS/ReFS, ACL, périphériques et gestionnaires de packages réels |
| Construction Windows croisée | Exécutable Windows x64 construit avec `custom-protocol` ; interface finale `index-Cwk5DUDX.js` et `index-Ca1bbur9.css` vérifiée dans le binaire. Installateur NSIS courant utilisateur et ZIP portable réellement produits ; DLL WebView2, licences et notices incluses ; intégrité ZIP, imports PE et SHA-256 contrôlés |
| Installation Windows et SmartScreen | Non exécutés dans l'environnement Linux ; les artefacts sont non signés et nécessitent le Runtime Microsoft Edge WebView2 |
| Lecteur d'écran Narrateur | Validation manuelle Windows requise |
| Script PowerShell de fixtures | Fourni, non exécuté dans l'environnement Linux |
| Workflow GitHub Actions distant | Fourni, aucun résultat de run distant revendiqué |
| Configuration cloud réutilisable | Brouillon enregistré (`saved`, `requires_publish: true`) avec `install_script` et `start_skill` uniquement ; publication encore nécessaire dans l'interface de configuration |

Une analyse réelle du volume Linux de cette instance a examiné **270 853 fichiers et 33 537 dossiers**, produit **304 390 entrées indexées** et signalé **16 erreurs ou exclusions**. Le statut final est `complete` : il indique que le parcours est terminé, sans rendre accessibles les chemins signalés. Il s'agit d'un constat sur cette instance, pas d'un benchmark, d'une validation Windows ni d'une promesse de couverture parfaite. Aucune mutation de fichiers n'a été exécutée. L'annulation native n'est pas revendiquée comme validée par ce parcours, qui s'est terminé avant la tentative d'annulation.

Le contrôle de la fenêtre native Linux a utilisé un auxiliaire local Xvfb/PRoot. Les restrictions d'espaces de noms du cloud ont nécessité `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS` dans cet auxiliaire uniquement. L'auxiliaire Chromium des tests utilise également `--no-sandbox` pour les fixtures. Ces adaptations ne figurent ni dans les paramètres de l'application ni dans ses instructions ordinaires de démarrage ; elles ne valident pas la sécurité d'un déploiement Windows. Les vérifications TLS, signatures des paquets et intégrité des artefacts d'installation ont été conservées. Le brouillon cloud conserve les étapes de compilation et de démarrage de l'interface, sans enregistrer cet auxiliaire natif. Les réglages de dépôt, réseau et identifiants n'ont pas été modifiés par cet enregistrement.

Un écran vide a été observé après interaction dans le chemin de composition graphique de WebKit sous Xvfb/PRoot. L'auxiliaire local utilise `WEBKIT_DISABLE_COMPOSITING_MODE=1` pour cet essai cloud sans périphérique graphique `/dev/dri`. Défilement, navigation, résultats indexés et treemap réels ont été inspectés ; le binaire construit avec `custom-protocol` a ensuite été lancé sans serveur Vite pour vérifier les ressources embarquées. Les bibliothèques WebKit et JavaScriptCore correspondent et aucune dépendance manquante n'a été signalée. L'absence de journal d'erreur ne permet pas d'établir la cause exacte du défaut de composition. Ce réglage ne fait pas partie du produit ni du démarrage ordinaire.

## Préparer des données Windows isolées

Les fichiers de livraison construits sont disponibles sous `target/x86_64-pc-windows-gnu/release/bundle/nsis/` : `Atlas_Storage_0.1.0_x64_current-user_setup.exe`, `Atlas_Storage_0.1.0_x64_portable.zip` et `SHA256SUMS.txt`. Le paquet portable contient l'exécutable et sa DLL, à conserver dans le même dossier. Le NSIS croisé explique le prérequis WebView2 et s'arrête avant installation si le runtime manque. Le MSI nécessite le build Windows natif ; aucun MSI n'a été produit dans ce cloud.

Utiliser une machine virtuelle ou un compte de test. Créer une arborescence jetable :

```powershell
pwsh -File tests/windows/create-fixtures.ps1
```

Options facultatives : `-IncludeSymbolicLink` nécessite une capacité Windows appropriée ; `-IncludeSparseFile` utilise `fsutil sparse setflag` et crée une taille logique de 1 Gio. Le script utilise uniquement un nouveau dossier `AtlasStorage-Fixture-<identifiant>` sous Temp et produit `atlas-fixture.json`. Les médias et archives sont des fichiers de test portant une extension, pas des données personnelles ni des formats valides à lire.

Ne pas appliquer les scénarios de suppression à `C:\Users`, aux vrais jeux ou aux fichiers personnels. Pour les tests multi-volumes, préparer des volumes de test dans une VM et copier la fixture sur chacun. Le script ne crée ni ne repartitionne des disques. Les tests de logiciels et de registre utilisent des installateurs factices ou un compte/VM jetable, jamais les applications personnelles.

Les tests unitaires Windows activent le moteur de récupération uniquement dans leur binaire de test et leurs dossiers temporaires. Ils ne modifient pas l'indicateur de production ni les capacités présentées par l'application. Sur Windows, exécuter la suite complète et, pour cibler les protections natives :

```powershell
cargo test -p atlas-core --locked recovery::tests::windows_ -- --test-threads=1
cargo test -p atlas-core --locked
cargo test -p atlas-storage --lib --locked
```

Le lancement des exécutables de test sous Wine constitue un contrôle complémentaire de compatibilité. Il ne remplace pas NTFS/ReFS, les ACL, alias, verrouillages et mécanismes de packages d'une machine Windows réelle.

Les trois tests natifs écartés du contrôle Wine doivent être exécutés intégralement sur Windows : `windows_junction_substitution_is_rejected_before_any_move`, `windows_symbolic_link_substitution_is_rejected_before_any_move` et `windows_dos_subdirectory_alias_is_rejected_before_preparing_a_move`. Le test de parent verrouillé vérifie le refus du partage avant la tentative d'écriture d'un point de reparse ; il ne remplace pas la création et la substitution d'une jonction réelle.

## Procédure native

| Scénario | Action sur données isolées | Résultat attendu |
| --- | --- | --- |
| SSD unique | Découvrir les volumes de la VM | Capacité et libre cohérents avec Windows ; aucun type matériel inventé |
| Deux SSD | Analyser un volume puis changer le sélecteur | Aucune analyse automatique de l'autre volume ; listes et graphiques correctement isolés |
| Deux partitions | Deux volumes d'un disque de test | Distinction explicite entre volumes et disque ; pas de double comptage silencieux |
| Gros fichier sparse | Comparer taille logique et allocation | Valeurs distinctes ou allocation explicitement inconnue |
| Arborescence profonde | Scanner la fixture profonde | Résultat réel ou limite signalée ; pas de crash ni de taille inventée |
| Droits refusés | Retirer les droits d'un sous-dossier de test | Erreur signalée, résultat partiel, fichiers inchangés |
| Fichier verrouillé | Ouvrir un fichier de test sans partage | Échec lisible si l'opération nécessite l'accès ; aucun succès inventé |
| Liens | Inclure un lien symbolique, une jonction et un lien physique de test | Pas de cycle ni de sortie silencieuse de racine ; identité partagée reconnue |
| Scan annulé | Annuler pendant un grand parcours de fixture | Statut annulé/partiel avec compteurs réellement atteints |
| Scan interrompu ou échoué | Arrêter l'application après quelques lots d'une grande fixture, puis relancer | Résultats durables visibles dans historique et dernière analyse ; statut `failed`, fin et exclusions inconnues ; export JSON partiel, CSV avec statut pour chaque entrée |
| Recherche | Filtrer volume, extension, catégorie et taille | Résultats cohérents avec l'index du volume sélectionné |
| Doublons | Analyser original, copie, lien physique et nom identique différent | Original/copie groupés ; lien partagé distingué ; contenu différent exclu |
| Désinstallation annulée | Annuler le désinstalleur factice ou test | ATLAS ne déclare pas la suppression complète |
| Désinstallation échouée | Faire retourner un code d'échec au désinstalleur de test | Code/erreur rapportés ; absence d'effacement de secours |
| MSI, classique, MSIX | Installer seulement des packages de test dans une VM | Mécanisme documenté ; plateforme non prise en charge explicite ; provenance Microsoft Store non inférée du format |
| Jeux | Manifestes Steam/Epic/GDK Xbox de test, faux `.exe`, XML invalide et dossier lié | Seules sources vérifiables présentées ; les launchers non intégrés ne sont pas inventoriés fictivement |
| Catalogue de nettoyage | Caches/temp de test et projets Cargo/npm avec et sans marqueurs, fichiers modifiés, sauvegardes et liens | Identification justifiée, taille réelle, inconnus écartés ; aucune sélection ou mutation automatique ; limites signalées |
| Matériel | Consulter les compteurs puis comparer avec le fournisseur Windows | Source et état connus explicites ; compteur absent inconnu ; aucune confusion capacité/santé ; aucun réglage modifié |
| Suivi officiel | Désinstalleur factice qui attend, renvoie un code, délègue ou est interrompu | Attente réelle, code conservé, historique persistant et résultat inconnu lorsque la fin ne peut être prouvée |
| Résidu ambigu | Dossier partagé avec nom approchant | Pas de sélection ou de suppression automatique |
| Sauvegarde | Fichier `Saves\sauvegarde.dat` de la fixture | Conservé par défaut ; avertissement avant toute décision explicite |
| Confirmation annulée | Préparer une quarantaine puis annuler | Arborescence et contenu strictement inchangés |
| Quarantaine, version actuelle | Tenter une exécution de fixture via une commande native | Refus explicite ; aucun fichier déplacé |
| Quarantaine, binaire de test | Exécuter les fixtures unitaires Windows de déplacement | Journal exact, plan consommé une fois et espace libéré égal à zéro ; source et destination du même volume |
| Restauration, binaire de test | Restaurer puis créer un conflit ou remplacer un parent et réessayer | Contenu conservé, aucun écrasement et remplacement de parent refusé ; production toujours bloquée |
| Interruption, binaire de test | Rejouer les intentions avant/après déplacement sur fixtures isolées | Identité retrouvée ou état incertain sans mouvement automatique ; rapport original et restauration cohérents |
| Alias et zones protégées | Présenter via alias de test un fichier système, une jonction ou une sauvegarde | Refus par le moteur natif, indépendamment du nom présenté par le frontend |

## Validation ergonomique

Tester en thèmes sombre, clair et système, à 1280 × 720 puis sur petite fenêtre. Vérifier l'agrandissement du texte, un zoom de 200 % et les échelles Windows 125/150/200 %. Les commandes doivent rester accessibles et les panneaux ne doivent pas déborder sans possibilité de lecture.

Parcourir toutes les actions avec Tab, Maj+Tab, Entrée, Espace et Échap. Ouvrir une confirmation puis vérifier le confinement et le retour du focus. Utiliser Narrateur pour les titres, tableaux/listes, erreurs et statut de progression. Activer la réduction du mouvement dans Windows et dans ATLAS. Les aides doivent être utilisables au focus sans souris.

Les contrôles axe automatisés ont trouvé **0 violation critique ou sérieuse** sur Vue d'ensemble, Paramètres et Aide dans les thèmes sombre et clair, soit six combinaisons. Le parcours de cinq pages à 900 × 650 dans les deux thèmes n'a pas produit de débordement horizontal du document ; la navigation latérale reste accessible par défilement. Un test ciblé vérifie également que le sélecteur reste visible sans chevauchement après défilement et que la navigation ramène au début de la page. Le test de découverte vérifie le confinement du focus, sa restitution avec Échap et le raccourci Ctrl+K. L'aide du graphique est consultable avec Entrée et fermable avec Échap.

Ces contrôles ciblés ne prouvent pas à eux seuls une conformité WCAG 2.2 AA, une navigation intégrale de tous les écrans ni la compatibilité avec les lecteurs d'écran. Narrateur, zoom et échelles Windows restent à contrôler sur Windows.

## Mesurer les performances

Produire un jeu de données déterministe de taille connue sur un volume de test, noter version Windows, système de fichiers, matériel et nombre de fichiers. Mesurer durée d'analyse, pic mémoire, CPU, latence de recherche et réactivité de l'annulation. Ne pas promettre 60 FPS ou plusieurs millions de fichiers sans mesure. Comparer une deuxième analyse avec la première ; distinguer le cache système d'une réelle indexation incrémentale.

## Suite du produit

La publication d'un produit complet exige les tests Windows ci-dessus, l'activation contrôlée de la récupération après revue, le packaging signé, EA/Ubisoft/Battle.net/Riot, les chemins Xbox manquants, l'attribution prudente des résidus, le nettoyage système documenté, la lecture matérielle validée, l'analyse incrémentale/USN lorsqu'elle est fiable, les performances mesurées et la validation UX avec des débutants. L'export PDF reste absent. Ces évolutions doivent conserver la même frontière de sécurité.

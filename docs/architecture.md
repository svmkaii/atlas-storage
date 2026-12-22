# Architecture ATLAS STORAGE

ATLAS STORAGE est une application locale Windows. Le navigateur sert au développement de l'interface ; l'accès aux fichiers, aux volumes et aux logiciels appartient au processus Rust de Tauri. Une page ouverte avec Vite sans Tauri doit afficher une explication et aucun inventaire inventé.

## Organisation

| Partie | Rôle |
| --- | --- |
| `src/` | React, TypeScript strict, navigation, graphiques, thèmes et explications françaises |
| `src-tauri/` | Adaptateur Tauri 2 : commandes autorisées, état des opérations, dialogue de sélection |
| `crates/atlas-core/` | Analyse, index SQLite, applications/jeux, catalogue de nettoyage, doublons, matériel, contrôle des chemins, récupération, rapports |
| `tests/e2e/` | Vérification de l'interface dans Chromium ; données isolées au sein des tests uniquement |
| `tests/windows/` | Préparation d'une arborescence jetable et protocole de validation native Windows |
| `.github/workflows/` | Construction et contrôles reproductibles, lorsqu'un workflow est présent |

Le cœur peut être testé sans fenêtre Tauri. Les détails propres à Windows sont conditionnés par `cfg(windows)`. Le frontend ne peut pas exécuter librement une commande shell. Chaque commande Tauri doit transmettre des données structurées ; Rust valide les paramètres avant d'agir.

## Analyse et exactitude

Un volume est un espace adressable par Windows. Il ne constitue pas nécessairement un disque physique et peut partager ce disque avec d'autres volumes. La capacité totale du volume et son espace libre proviennent du système. Les tailles des fichiers examinés proviennent des métadonnées effectivement accessibles. Ces valeurs répondent à des questions différentes : la somme d'une analyse partielle ne doit pas être présentée comme l'occupation complète du volume.

L'analyse s'exécute en arrière-plan, avec annulation coopérative et parcours en profondeur. Les compteurs d'éléments et d'octets sont des observations ; ils ne produisent pas de pourcentage artificiel. Les identités sont conservées dans une base temporaire sur disque et les 50 plus gros éléments sont maintenus en mémoire. L'index SQLite utilise WAL et des lots de 1 000 entrées. Il permet de rechercher par volume, chemin, taille et catégorie sans reparcourir le disque à chaque frappe. Les requêtes sont bornées à 500 résultats et l'interface les présente par pages de 50 : cette version utilise une pagination, pas une promesse de virtualisation à l'échelle de millions de lignes.

Les liens, jonctions, points de reparse et passages vers un autre périphérique sont ignorés avec un signalement afin de limiter les cycles et mélanges de volumes. Les identités des fichiers servent à distinguer les chemins d'accès de la consommation physique : deux liens physiques vers le même fichier ne représentent pas deux copies indépendantes. Un fichier dont l'identité ne peut pas être établie est signalé et ignoré. L'allocation provient des blocs Unix ou de `FileStandardInfo.AllocationSize` sous Windows pour les fichiers ; elle n'inclut pas toutes les métadonnées des répertoires. Une taille allouée absente reste inconnue. La limite de profondeur par défaut est 512, configurable jusqu'à 4 096.

L'analyse n'est pas un instantané atomique et ne verrouille pas les handles d'énumération contre un adversaire qui renommerait simultanément les dossiers ou substituerait une jonction. Les résultats décrivent les métadonnées observées pendant le parcours. Un statut `complete` peut coexister avec des chemins inaccessibles : la fin du parcours ne rend pas ces chemins connus. Le rapport conserve ces limites.

Un échec peut survenir après l'enregistrement de plusieurs lots. Une analyse interrompue avant la synthèse finale est marquée `failed` au démarrage suivant, avec un diagnostic persistant. Sa synthèse est reconstruite uniquement depuis les entrées et erreurs durables : les fichiers physiques sont comptés une fois et les totaux de dossiers ne sont pas additionnés à ceux de leurs descendants. Des observations non enregistrées peuvent manquer. La date de fin et le périmètre des exclusions restent inconnus, et aucune comparaison complète n'est permise. Ces résultats sont visibles dans la dernière analyse, l'historique et les exports. Une analyse encore active conserve sa progression réelle et n'est pas remplacée par cette reconstruction.

Après un échec fatal signalé pendant l'utilisation, l'interface relit immédiatement la dernière analyse du volume concerné. La synthèse partielle remplace l'ancienne analyse complète sans redémarrage ; un changement de volume empêche d'appliquer cette réponse à un autre emplacement. Le message d'erreur reste visible et aucune réussite complète n'est annoncée.

La carte proportionnelle représente les éléments de la page affichée, au maximum 50. Elle est disponible pour les enfants directs d'un dossier ou un ensemble filtré de fichiers. Lorsqu'une recherche globale peut réunir dossiers et descendants, la carte est désactivée : leurs tailles imbriquées représenteraient plusieurs fois les mêmes octets.

Les catégories donnent une explication de leur origine. Une extension permet d'identifier un format probable ; elle ne prouve ni que le fichier est utile, ni qu'il est supprimable. Un jeu est identifié par une source vérifiable : manifeste Steam relié à sa bibliothèque et son dossier installé, métadonnées Epic avec emplacement existant, ou manifeste Xbox/GDK `MicrosoftGame.config` vérifié avec un exécutable local correspondant. Un exécutable dans un dossier inconnu n'est pas une preuve suffisante. Xbox couvre les dossiers standard `XboxGames` de chaque volume ; les anciennes installations protégées WindowsApps et les bibliothèques personnalisées ne sont pas devinées.

La recherche de doublons traite les candidats depuis SQL et annonce son activité pendant le hachage. Les résultats sont bornés à 1 000 chemins par groupe et 10 000 chemins au total ; `truncated` et une erreur `result_limit` signalent la borne atteinte. Une recherche bornée ne prétend pas que la liste affichée contient tous les doublons. Les fichiers candidats peuvent être parcourus au-delà du nombre de chemins finalement conservés dans le résultat.

## Inventaires et désinstallation

L'inventaire des applications et jeux se distingue de l'analyse des fichiers. Les noms, éditeurs, versions et commandes d'installation peuvent provenir du registre ou d'un manifeste, tandis qu'une taille déclarée par l'éditeur demeure une estimation. Le volume ne doit être attribué que si un emplacement pertinent est connu. Une date de dernière utilisation n'est pas fabriquée.

Un dossier d'installation lisible est converti en chemin canonique pour utiliser le même espace de noms Windows que l'index. Un emplacement inaccessible reste une information déclarée ; sa taille mesurée et son attribution ne sont pas inventées.

La désinstallation utilise MSI, un exécutable local enregistré, Steam ou le gestionnaire de packages MSIX du compte courant. L'inventaire MSIX ne prouve pas une provenance Microsoft Store. La confirmation est à usage unique, valable dix minutes, et la procédure enregistrée est relue avant lancement. Les GUID MSI sont liés à l'argument `/x` ou `/i` ; les commandes ambiguës sont refusées. Les arguments des exécutables restent séparés, sans shell. MSIX utilise un script PowerShell constant, une identité strictement validée et transmise comme donnée, sans interpolation de code. Les packages système, ressources et frameworks ne sont pas retirés.

Une intention durable précède le lancement. Le moteur attend la fin du processus et conserve PID, code de sortie, résultat disponible et indication de redémarrage. MSI distingue réussite, annulation, échec et redémarrage ; le script MSIX vérifie l'absence du package pour le compte courant. Une sortie classique sans erreur ne confirme le retrait que si un inventaire accessible et complet ne retrouve plus l'entrée. Une délégation à un autre processus, notamment Steam, conserve un résultat inconnu. Une interruption du suivi est signalée dans l'historique et ne devient pas une réussite. Le moteur ne remplace jamais la procédure officielle par l'effacement du dossier ; Epic et Xbox demandent encore de passer par leur application ou les Paramètres Windows.

La recherche de résidus affiche ses indices d'attribution et ses incertitudes. Elle conserve avant désinstallation l'identité du dossier d'installation et peut également enregistrer les données d'une famille de package MSIX ou un cache de shaders lié à un identifiant Steam vérifié. Un inventaire partiel ne prouve pas l'absence d'une application. Un dossier remplacé ou devenu lien est refusé. Les résultats restent non supprimables : une identité d'installation ne démontre pas la propriété exclusive de chaque fichier, et les sauvegardes ou données partagées ne sont pas sélectionnées automatiquement.

## Nettoyage et informations matérielles

Le catalogue de nettoyage examine les fichiers physiques déjà indexés pour un seul scan/volume. Il reconnaît certains emplacements temporaires utilisateur, caches Chrome/Edge/Firefox et fichiers Cargo/npm justifiés par leurs manifestes ou marqueurs. Il vérifie de nouveau identité, taille, modification et absence de liens ; les fichiers devenus inaccessibles ou modifiés sont écartés. La consultation est limitée à 50 000 fichiers examinés et 10 000 candidats, puis paginée. La troncature et la couverture partielle sont visibles. Les tailles sont logiques, sans promesse d'espace récupérable ni détection d'usage par un processus. Le catalogue ne crée pas lui-même une autorisation de déplacement ; une sélection manuelle passe par le moteur de récupération indépendant.

La lecture matérielle est déclenchée par l'utilisateur. Un script Windows constant consulte `Get-PhysicalDisk`, `Get-Disk` et `Get-StorageReliabilityCounter`, sans élévation ni modification du périphérique. Le processus est borné en durée et en sortie. L'association avec les volumes n'est présentée que si Windows rapporte un identifiant partagé vérifiable. Statut Windows, température, endurance consommée, heures et erreurs restent inconnus s'ils ne sont pas exposés. Cette version n'analyse pas directement les attributs SMART de tous les constructeurs et ne calcule pas de pourcentage de santé restante.

## Frontière de sécurité

La navigation et l'analyse sont en lecture seule. Les opérations sensibles suivent une séparation entre **préparation** et **exécution** : la préparation produit une sélection et des avertissements ; la confirmation concerne cette sélection précise ; le backend revérifie le contexte au moment de l'exécution. Une modification des fichiers après préparation doit invalider ou faire échouer l'opération plutôt qu'élargir silencieusement sa portée.

La quarantaine et la restauration sont **bloquées en production** par `NATIVE_MUTATIONS_ENABLED = false`, indépendamment du frontend. Le moteur Windows implémenté ouvre chaque composant de dossier relativement au handle parent par `NtCreateFile` et garde la chaîne ouverte sans partage en écriture ou suppression. Il refuse reparse, liens physiques multiples, fichier modifié, volume changé et zones protégées. Les dossiers critiques connus sont également comparés par identité physique ; un alias de lecteur vers un sous-dossier, tel que `SUBST`, est refusé. Les chemins réseau et les parcours de jonctions ou points de montage ne sont pas des destinations de récupération prises en charge. Le renommage utilise `NtSetInformationFile` avec un handle de destination, un nom de fichier relatif et aucun écrasement.

Chaque fichier a une destination sur le même volume, sous son dossier parent : `.atlas-quarantine/<opération UUID>/<élément UUID>/item.atlas`. Les nouveaux dossiers sont créés avec une ACL utilisateur courant + SYSTEM. Une intention par élément et les identités des parents sont persistées dans SQLite WAL avec `synchronous=FULL` avant le déplacement. La restauration exige ces mêmes identités et refuse un fichier déjà présent. Sa finalisation et le rapport de l'opération d'origine sont enregistrés dans une seule transaction. Après interruption, le journal retrouve les identités observables et conserve un état incertain sans déplacement automatique quand la situation ne peut pas être établie.

Les fichiers conservent leurs ACL antérieures ; un dossier de quarantaine préexistant n'est pas réécrit arbitrairement. La fonctionnalité vise la récupération contrôlée, sans chiffrement ni garantie de confidentialité. Un déplacement sur le même volume conserve son allocation : le rapport annonce zéro espace libéré. La présence du moteur et de ses tests compilables n'autorise pas à annoncer une exécution native validée.

Les protections ne dépendent pas du mode Simple ou Avancé. Le mode Avancé expose davantage de détails, sans contourner la validation native. Aucun droit administrateur ne doit être demandé au lancement si les opérations ordinaires fonctionnent avec les droits de l'utilisateur.

## Persistance et données personnelles

L'index et le journal peuvent contenir des noms de fichiers personnels. Ils restent dans le dossier local de l'application, sans télémétrie ni service distant nécessaire. Les rapports exportés peuvent révéler des chemins privés ; l'utilisateur choisit leur destination. Les préférences de thème et de présentation sont distinctes du contenu de l'analyse.

Le CSV ajoute `scan_status` et `scan_finished_unix` à chaque entrée. Une date de fin inconnue produit une cellule vide. Sans entrée, le CSV ne contient que son en-tête : le JSON est alors nécessaire pour connaître le statut et les diagnostics. Le JSON exporte la synthèse, les conventions de mesure et l'absence d'instantané atomique ; la liste de diagnostics de la synthèse est bornée à 100 et ne constitue pas l'export exhaustif du journal d'erreurs.

## Évolutions qui demandent une validation dédiée

L'USN Journal, la lecture SMART directe, ReFS, les packages MSIX et installations Xbox réels, les launchers manquants, les tâches/services associés et le nettoyage de composants Windows exigent une validation dédiée. Le suivi MSIX et les manifestes Xbox sont implémentés, mais leur compilation depuis Linux ne prouve pas leur comportement sur un poste Windows. EA, Ubisoft, Battle.net et Riot restent à intégrer ; les performances de plusieurs millions de fichiers restent à mesurer. Voir [la matrice de validation](validation.md).

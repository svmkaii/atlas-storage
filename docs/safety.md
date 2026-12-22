# Protection des données

## Contrat utilisateur

L'analyse observe les fichiers accessibles et ne les supprime pas. Une proposition de nettoyage décrit ce qui a été trouvé et pourquoi. Elle ne garantit pas que le fichier est inutile. Aucun fichier personnel ambigu, sauvegarde de jeu ou donnée partagée n'est sélectionné automatiquement.

Les tests utilisent des répertoires temporaires isolés. Aucun scénario destructif n'est exécuté sur le profil, les disques ou les logiciels personnels de l'utilisateur. La quarantaine et sa restauration sont bloquées en production par un indicateur Rust, indépendamment du mode ou de la confirmation frontend, tant que la vérification native par handles n'est pas validée.

## Moteur de récupération implémenté, activation bloquée

1. Le backend reçoit une liste précise de chemins, pas une commande shell libre.
2. Les chemins sont normalisés et revérifiés ; les racines protégées et les liens dangereux sont rejetés.
3. Une préparation affiche la portée, la taille observée, les risques et les exclusions.
4. La confirmation porte sur cette préparation. Le backend refuse une requête qui ne correspond plus à l'état contrôlé.
5. L'exécution rapporte chaque réussite et chaque échec, sans annoncer une annulation totale si des changements ont déjà eu lieu.
6. La restauration doit refuser d'écraser un fichier présent et rendre les conflits compréhensibles.

La préparation conserve une sélection à usage unique pendant cinq minutes, avec identité physique, taille et modification précise de chaque fichier. Le moteur natif de `native_recovery.rs` ouvre les dossiers relativement aux handles déjà verrouillés et refuse de suivre les points de reparse. Il garde le fichier et les parents ouverts jusqu'au renommage natif, refuse les liens physiques multiples et revalide le fichier après écriture de l'intention durable. Le nom de destination est une feuille relative à un handle et aucun fichier existant n'est remplacé. Ces protections ne se limitent donc pas à une comparaison préalable de chemins.

Le journal SQLite conserve l'intention et les identités des parents avant chaque tentative. Après interruption, une identité retrouvée permet de décrire l'emplacement observé ; une situation ambiguë reste incertaine et ne provoque aucun déplacement automatique. La restauration revérifie les identités du fichier, du volume et des deux parents, puis refuse tout conflit. Le rapport de restauration et l'état du rapport original sont finalisés dans la même transaction. Une annulation entre deux éléments conserve le résultat des éléments déjà déplacés.

Les nouveaux dossiers UUID de quarantaine ont des permissions utilisateur courant + SYSTEM. **Les fichiers conservent leurs permissions antérieures.** La quarantaine ne chiffre pas les données, ne garantit pas leur confidentialité face aux autres comptes déjà autorisés et n'est pas une sauvegarde sur un autre disque. Les permissions d'un dossier de quarantaine préexistant ne sont pas modifiées arbitrairement. La lecture du code et la compilation ne remplacent pas les fixtures natives, en particulier pour les partages de handles, alias, droits et interruptions Windows.

## Ce qui n'est pas un nettoyage automatique

Déplacer un fichier en quarantaine ne récupère pas de capacité sur le même volume. Une taille logique de 4 Go ne prouve pas que 4 Go d'espace alloué ont été libérés. Un résultat d'analyse interrompue reste partiel. Un chemin inaccessible reste inconnu. Un fichier portant le même nom qu'un autre n'est pas nécessairement un doublon.

Le catalogue de nettoyage reconnaît des emplacements temporaires utilisateur, certains caches de navigateurs et des fichiers Cargo/npm avec marqueurs vérifiables. Il ne déduit pas d'un nom, d'une ancienneté ou d'une extension qu'un fichier est inutile. Les fichiers modifiés depuis l'analyse, liens, sauvegardes et zones protégées sont écartés ; les autres restent à examiner manuellement. Le moteur ne vérifie pas qu'un processus a cessé d'utiliser le cache et ne garantit pas sa reconstruction. Aucune action système globale ou vidage automatique de corbeille n'est activé. La purge définitive des fichiers mis en quarantaine n'est pas implémentée ; cette version n'annonce donc pas un nettoyage qui aurait réellement libéré de la capacité.

Après un échec ou un arrêt de l'application, seuls les lots déjà enregistrés servent à reconstruire la synthèse partielle. Le statut demeure `failed`, la date de fin et le périmètre des exclusions restent inconnus. Les éléments non enregistrés ne sont ni estimés ni remplacés par des données fictives. Les exports conservent cette distinction ; un CSV sans entrée ne peut pas porter le statut sur une ligne, donc sa synthèse doit être consultée en JSON.

Les doublons sont regroupés par taille, puis vérifiés par SHA-256 complet et comparaison des octets. L'identité du handle ouvert et la date de modification sont contrôlées avant et après lecture ; les liens physiques vers la même identité sont exclus. Deux copies identiques peuvent être nécessaires à deux applications : le moteur ne choisit pas automatiquement laquelle retirer.

## Logiciels et résidus

Une désinstallation est lancée par le mécanisme enregistré de l'éditeur ou Windows. Les arguments sont traités comme des données, sans shell libre. Le GUID MSI doit être la cible explicite de `/x` ou `/i` ; les multiples cibles ou commandes ambiguës sont refusées. Les chemins d'exécutables doivent être locaux, explicites et existants ; les interpréteurs identifiés sont refusés. Cette validation du mécanisme enregistré ne constitue pas une certification du logiciel par ATLAS.

Le retrait MSIX concerne le compte courant, avec script fixe et identité validée ; frameworks, ressources et packages protégés sont exclus. Le format et l'inventaire ne prouvent pas une origine Microsoft Store. L'intention et le résultat officiel sont journalisés. Le moteur attend le processus, interprète les codes documentés et conserve un résultat inconnu pour une délégation ou un suivi interrompu. La fermeture d'un launcher ne suffit pas à déclarer un jeu désinstallé. Une annulation ou un échec n'est pas présentée comme l'absence de tout changement, et aucun effacement de dossier n'est utilisé en secours.

La présence d'un nom d'application dans AppData ou ProgramData est un indice, pas une preuve de propriété exclusive. Avant la préparation de désinstallation, le moteur conserve les métadonnées, le chemin canonique et l'identité physique de l'installation dans SQLite. Il peut conserver quelques emplacements documentés liés à une identité vérifiée, comme une famille de package MSIX ou un cache de shaders Steam. Après disparition de l'entrée, il peut réexaminer ces chemins si les identités correspondent toujours ; remplacement et liens sont refusés. Un inventaire incomplet ne prouve pas la désinstallation. Tous ces résultats restent à vérifier et non supprimables. Cela ne constitue ni un balayage général AppData/registre, ni une preuve de propriété exclusive. Les profils, sauvegardes et données partagées ne sont pas nettoyés.

Les répertoires Windows, WinSxS, Windows Installer, pilotes actifs, démarrage et bases système ne sont pas des cibles d'effacement arbitraire. Le moteur refuse notamment les zones de démarrage, les composants Windows, les sauvegardes et les fichiers portant l'attribut système. Les mécanismes de nettoyage Windows documentés doivent être intégrés et testés avant d'exposer une action correspondante.

Les données matérielles proviennent des indications accessibles du fournisseur de stockage Windows. Elles ne constituent pas un diagnostic indépendant d'ATLAS et ne sont jamais calculées à partir de l'espace libre. Un compteur absent ou inexploitable reste inconnu ; l'endurance consommée n'est pas un pourcentage de santé restante.

## Limites à publier

La signature de l'installateur, le comportement UAC, les verrouillages Windows, les jonctions, les ACL, les chemins étendus, la reprise après arrêt brutal et les données matérielles des disques requièrent un environnement Windows. Un test Linux ou une fixture navigateur ne valide pas ces comportements. [La procédure Windows](validation.md) sépare les vérifications réalisées des vérifications à exécuter.

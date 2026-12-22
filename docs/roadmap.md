# Feuille de route et critères de livraison

Le produit demandé comprend davantage qu'une première interface et un scanner. Les étapes ci-dessous ne sont pas une promesse de disponibilité immédiate. Une étape n'est terminée qu'après comportement réel, erreurs traitées, protections, tests utiles et validation ergonomique.

| Étape | Base actuelle | Travail et condition de livraison |
| --- | --- | --- |
| Identité et interface | Navigation française, thèmes, états sans données, préférences, aide | Validation Narrateur, échelles Windows, petite fenêtre, contraste et flux avec débutants |
| Volumes et stockage | Détection Windows, analyse locale, catégories, index SQLite | Exécuter la matrice native ; mesurer plusieurs millions de fichiers ; prendre en charge les cas de liens et systèmes de fichiers établis |
| Exploration | Recherche bornée, visualisations basées sur l'analyse, détail des chemins | Affiner navigation dans l'arbre, comparaison d'historique par dossier et présentation des erreurs complètes |
| Inventaires | Applications Windows, packages MSIX du compte courant, Steam/Epic et Xbox standard via manifeste GDK vérifié | Tester bibliothèques réelles et volumes multiples ; couvrir les chemins Xbox personnalisés ; intégrer EA, Ubisoft, Battle.net et Riot sans heuristiques de nom seules |
| Désinstallation | Confirmation à usage unique, MSI/EXE enregistré/Steam/MSIX, attente du processus, codes documentés et historique durable | Tester retrait, annulation, erreurs et redémarrage sur Windows ; limiter les résultats inconnus des procédures déléguées ; intégrer les mécanismes vérifiables Epic/Xbox et autres launchers |
| Résidus | Identités persistées de l'installation et de quelques emplacements MSIX/Steam documentés ; résultats en lecture seule | Valider le flux Windows ; ajouter des indices multiples, recherche AppData/registre et analyse des dépendances partagées ; aucun nettoyage global du registre |
| Doublons | Contenu vérifié, sélection manuelle | Valider Windows verrouillages/identités ; mesure sur grands volumes ; prévisualisation adaptée aux formats pris en charge |
| Protection et récupération | Moteur Windows par handles, quarantaine même volume, restauration sans écrasement et journal par élément avec reprise prudente | Exécuter les fixtures natives et revue des alias/partages/ACL/interruption avant activation ; mutations actuellement bloquées ; aucune garantie de confidentialité ou chiffrement |
| Nettoyage | Catalogue réel des temporaires utilisateur, certains caches navigateur et fichiers Cargo/npm identifiés ; sélection manuelle | Détecter usages actifs, élargir les sources avec preuves, intégrer les mécanismes Windows documentés ; aucune suppression activée avant validation de récupération |
| Historique et rapports | Analyses locales, résultats durables après interruption, différences par chemin à portée et couverture comparables, JSON/CSV avec état de l'analyse | Valider la reprise Windows ; affiner les différences par dossiers et nouveaux gros fichiers ; option PDF seulement si utile et effectivement implémentée |
| Matériel | Lecture manuelle du fournisseur de stockage Windows : statut et compteurs disponibles, inconnus conservés | Valider sur périphériques et pilotes réels ; lecture SMART directe constructeur non livrée ; aucune déduction de santé depuis le remplissage |
| Livraison | Configuration de bundles NSIS/MSI | Compiler sous Windows, signer avec un certificat géré de façon sécurisée, installation/mise à jour/retrait en VM, vérifier WebView2 et SmartScreen |

## Revue avant activation des opérations sensibles

La frontière native doit résister à des paramètres frontend invalides, à la modification d'un fichier après aperçu, à la substitution concurrente d'un parent par une jonction et à une destination de restauration déjà occupée. Une confirmation affichée ne remplace pas cette validation.

Les tests de récupération doivent utiliser des fixtures et une machine virtuelle jetable. Les résultats d'une exécution doivent conserver les éléments déjà déplacés lorsqu'une annulation ou une erreur survient. Les nombres annoncés distinguent les octets examinés, déplacés et réellement récupérés. La sélection ambiguë reste vide par défaut.

## Revue avant publication

Publier une liste de plateformes, versions et mécanismes effectivement testés. Consigner la mesure des performances plutôt qu'un objectif non vérifié. Tester l'aide et les confirmations avec une personne débutante : elle doit pouvoir expliquer ce qui sera lu, conservé ou modifié avant de confirmer. L'absence de test natif, de signature ou de prise en charge d'un launcher reste une limite visible.

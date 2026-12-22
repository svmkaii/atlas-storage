# Identité et design system

## Intention

L'interface commence par « Votre stockage, en toute clarté. ». Un lecteur doit comprendre le volume sélectionné, la différence entre capacité et analyse, puis l'action disponible. Les valeurs sont dominantes ; les explications restent proches des informations qu'elles éclairent. Les recommandations invitent à examiner un fichier, sans le qualifier arbitrairement d'inutile.

## Couleurs et typographie

Le thème sombre utilise une base presque noire, des surfaces légèrement élevées et un accent bleu maîtrisé. Le thème clair possède ses propres surfaces et contrastes. Les couleurs de catégorie constituent un repère complémentaire ; le nom et la valeur donnent toujours la même information. Les états de danger et de réussite utilisent texte et icône en plus de la couleur.

| Token | Sombre | Clair |
| --- | --- | --- |
| Fond | `#080A0E` | `#F8F9FC` |
| Navigation | `#0C0F15` | `#F0F2F7` |
| Surface / surface élevée | `#101319` / `#151922` | `#FFFFFF` / `#F3F5FA` |
| Bordure | `#252B36` | `#D9DFEA` |
| Texte principal | `#F4F6FA` | `#1B2336` |
| Texte secondaire | `#A0A9B8` | `#586579` |
| Texte discret | `#8792A4` | `#59657A` |
| Accent texte / bouton | `#92A6FF` / `#829AFF` | `#405CC3` / `#4464D1` |

Les tokens effectifs et leurs variantes sont définis dans la feuille de style. La police système évite une dépendance réseau et conserve une bonne lisibilité Windows. Les chiffres utilisent des largeurs tabulaires. Les unités sont affichées selon la préférence sélectionnée, avec explication de la convention décimale ou binaire. Les nombres utilisent les formats français.

## Composants et parcours

- Navigation latérale : destinations limitées, état actif explicite, réduction possible et défilement interne pour conserver l'accès aux outils sur petite fenêtre.
- Sélecteur d'emplacement : visible avec l'en-tête pendant le défilement, volume et lettre visibles, changement limité aux données de ce volume.
- Carte de volume : nom, capacité système, occupé, libre, date de l'analyse, action d'exploration.
- Répartition et treemap : fondées sur les résultats mesurés, légende textuelle, exploration au clavier lorsque disponible ; carte désactivée dans une recherche globale mêlant dossiers et descendants.
- Liste de fichiers : chemins lisibles, taille, catégorie, filtre et tri ; détail avant action sensible.
- Panneau de progression : compteurs réels, état d'activité, annulation, distinction entre résultat partiel et terminé.
- Confirmation : sélection concrète, portée, risques, possibilité de récupération et action d'annulation.
- Nettoyage : catégories provenant du catalogue réel, motif d'identification, risque et cases vides par défaut ; sélection limitée puis revérification indépendante.
- Désinstallation : procédure annoncée avant confirmation, attente et résultat officiel, code et détails consultables ; un résultat inconnu demeure clairement inconnu.
- Matériel : consultation manuelle, source Windows et valeurs absentes visibles ; aucune jauge de santé calculée depuis le remplissage.
- Historique des opérations : état par élément, incidents et conflits, restauration proposée uniquement si les capacités natives l'autorisent ; zéro espace libéré pour la quarantaine même volume.
- Aide : textes courts, approfondissement facultatif et lien depuis l'écran concerné.

La première visite propose un accueil facultatif. Le mode Simple garde les actions essentielles et explique leurs effets. Le mode Avancé montre les chemins et les méthodes sans supprimer les protections. Les écrans ne doivent pas présenter de statistiques d'exemple en l'absence d'analyse. Un changement de page ramène au début du contenu ; le focus rejoint le panneau principal sans provoquer un second défilement.

## Interactions et accessibilité

Les mouvements d'entrée et les transitions de surfaces durent environ 150 à 220 ms. Les animations portent principalement sur l'opacité et de petits déplacements. La préférence système `prefers-reduced-motion` ainsi que l'option locale doivent réduire les mouvements. Les opérations longues demeurent utilisables pendant l'animation.

Un bouton possède un libellé explicite. Une aide complémentaire est disponible au clavier comme à la souris ; une icône seule ne décrit pas une action sensible. Le focus reste visible, les dialogues ont un titre accessible et le clavier ne s'échappe pas d'une confirmation ouverte. Le focus revient à l'action d'origine après fermeture. Les erreurs sont annoncées et conservées assez longtemps pour être lues.

Les contrôles automatiques de contraste et de rôles ne remplacent pas une validation native avec Narrateur, un zoom de 200 %, une mise à l'échelle Windows et la navigation complète au clavier. Voir [validation.md](validation.md).

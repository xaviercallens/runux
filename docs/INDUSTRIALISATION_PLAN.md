# Plan d'industrialisation des preuves de raffinement

Statut : plan, rien n'est exécuté. À lancer quand les paliers de
[REFINEMENT_PLAN.md](REFINEMENT_PLAN.md) justifient d'aller plus loin.

Vocabulaire : « certification » désigne ici des preuves vérifiées par machine
et reproductibles. RunuX n'est pas certifié par un organisme et n'est pas le
premier noyau vérifié (seL4, CertiKOS et Hyperkernel existent).

## Étape 1 : un seul Lean

- Problème : `specs/lean4` est en Lean 4.29.1, `specs/aeneas` en 4.36.0.
  `KcoreProofs/FramesModel.lean` est une copie textuelle de 6 définitions de
  `Frames.lean`, surveillée par `check_model_copy.py`.
- Travail : migrer `specs/lean4` vers 4.36, corriger les preuves qui cassent
  (`lowest_free` échoue déjà en 4.36), puis faire importer `Frames` par
  `specs/aeneas` et supprimer la copie et son script.
- Sortie : une seule version de Lean, le modèle est unique.
- Critère de réussite : `lake build --wfail` vert dans les deux dossiers,
  133 théorèmes toujours présents, dette de preuve à 0/0/0.
- Risque : des lemmes de la bibliothèque standard renommés ; effort non mesuré.

## Étape 2 : gabarit et tactiques de raffinement

- Gabarit : un énoncé générique (état concret, état modèle, relation R,
  opération) avec les trois obligations : non-panique, résultat, état final.
- Tactique pour les mots 64 bits, dont `trailing_zeros` prouvé une fois comme
  lemme (sans axiome, sans changer le code Rust). Débloque `alloc`.
- Entrée : les 5 théorèmes de `KcoreProofs/Bitmap.lean` servent d'exemples.
- Critère : une fonction de plus coûte nettement moins d'itérations d'agent
  (à mesurer sur `alloc` puis sur deux autres fonctions).

## Étape 3 : vérification déterministe

- `make verify` : build Lean, `check_axioms.sh --check`, `translate_*.sh
  --check`, dette de preuve, couverture. Appelé par la CI et par les agents.
- `coverage.py` lit les énoncés réels des théorèmes (pas les noms), refuse une
  relation triviale ou un théorème sans résultat et sans état final.
- Test de mutation : casser volontairement une fonction Rust et vérifier que
  la preuve échoue ; échec attendu, sinon le théorème est trop faible.
- Cache du `.lake` dans la CI pour tenir le job aeneas sous 5 minutes.

## Étape 4 : registre des hypothèses et propriété transversale

- `docs/ASSUMPTIONS.md` : tout ce qui est supposé sans preuve (compilateur,
  matériel, concurrence, modèle mémoire, fidélité d'Aeneas). Chaque théorème
  y renvoie.
- Première propriété transversale, à la manière de Hyperkernel : par exemple
  « un processus n'accède jamais à une page d'un autre processus », exprimée
  sur le modèle d'interface, puis reliée au code par les raffinements.
- Couches à la manière de CertiKOS : bitmap, allocateur de pages, mémoire
  virtuelle, processus ; un théorème de composition par couche.

## Étape 5 : agents en parallèle

- Un worktree et un agent par fonction indépendante, fusion séquentielle.
- Prouveur Sonnet 5.5 au premier essai, Opus 5.5 en cas d'échec ; vérificateur
  Opus 5.5 indépendant ; contrôleur Haiku 5.5 limité à lancer `make verify`.
- Consignes du planificateur reformulées (deux appels ont été refusés par les
  garde-fous) : demander un plan et ses justifications, jamais le raisonnement
  interne.
- Plafond de jetons par palier et rapport après chaque itération.

## Étape 6 : publication

- Tableau N0/N2/N3 généré à chaque PR, badge dans le README.
- Relecture externe par une personne experte Lean ou seL4 avant tout emploi du
  mot « vérifié » hors de ce dépôt.
- Nouvelle version Zenodo : seulement avec le nom d'auteur confirmé par le
  propriétaire.

## Ordre et décisions ouvertes

Ordre : 1, 2, 3, puis 4, puis 5, 6 en continu.

À décider par le propriétaire : dénominateur des « 20 % les plus
importants » (194 fonctions critiques, ou mémoire et isolation seulement) ;
nom d'auteur pour Zenodo ; relecteur externe.

## État d'avancement

- Étape 1 (un seul Lean) : faite. `specs/lean4` est en Lean 4.36, `specs/aeneas`
  importe `RunuxSpec.Frames`, la copie du modèle est supprimée.
- Étape 2 (gabarit de raffinement, lemmes sur mots de 64 bits) : faite.
- Étape 3 (`make verify`) : livrée mais NON validée. Le contrôle qui lit
  l'énoncé des théorèmes `_refines` crédite encore des énoncés affaiblis,
  triviaux ou vides, et `make verify` passe avec eux. Le chiffre N3 doit donc
  être relu à la main tant que ce contrôle n'est pas durci. Le test de mutation
  tue 12 mutants sur 12 du code, mais pas ces trois cas d'énoncés faibles.

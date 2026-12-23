# Plan d'industrialisation des preuves de raffinement

Statut au 2026-12-23 : étapes 1, 2 et 3 faites (détail et limites sous chaque étape) ;
étapes 4 à 6 non commencées. À poursuivre quand les paliers de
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
  135 théorèmes de `specs/lean4` toujours présents, dette de preuve à 0/0/0.
  (Compte : les lignes qui commencent par `theorem` dans les fichiers `.lean`
  suivis de `specs/lean4`, hors 6 `private theorem` ; 134 noms courts
  distincts, car `rxPayload_in_bounds` existe dans `RunuxSpec.Virtio` et dans
  `RunuxSpec.VirtioLegacy`. La première version de ce plan disait 133 : le
  compte d'avant le lot R1, qui a ajouté `init_all_used` et `freeCount_init`.)
- Risque : des lemmes de la bibliothèque standard renommés ; effort non mesuré.
- **Fait** (commit 524db6f) : `specs/lean4` est en 4.36.0 (`lowest_free`
  réécrit, `if_pos`/`if_neg`/`dif_pos`/`dif_neg` remplacés, aucun énoncé
  changé) ; `specs/aeneas` exige `specs/lean4` par chemin et importe
  `RunuxSpec.Frames` ; `FramesModel.lean`, `check_model_copy.py`, son test et
  l'étape de CI sont supprimés.

## Étape 2 : gabarit et tactiques de raffinement

- Gabarit : un énoncé générique (état concret, état modèle, relation R,
  opération) avec les trois obligations : non-panique, résultat, état final.
- Tactique pour les mots 64 bits, dont `trailing_zeros` prouvé une fois comme
  lemme (sans axiome, sans changer le code Rust). Débloque `alloc`.
- Entrée : les 5 théorèmes de `KcoreProofs/Bitmap.lean` servent d'exemples.
- Critère : une fonction de plus coûte nettement moins d'itérations d'agent
  (à mesurer sur `alloc` puis sur deux autres fonctions).
- **Fait** (section 4 bis de [REFINEMENT_PLAN.md](REFINEMENT_PLAN.md)) :
  `KcoreProofs/Refinement.lean` (`Rel`, `Sim`, `Refines`, `Observes`,
  `Initial`, `accepts`, `sim_accept`, `sim_refuse`, tactiques `as_sim` et
  `sim_of_match`) ; `KcoreProofs/Word64.lean` (tester, mettre et effacer un
  bit tels que la traduction les calcule, bits d'un tableau de mots, plus bas
  bit nul, `leading_zeros`, et `trailingZeros` prouvé égal à `BitVec.ctz`) ;
  `reserve`, `release` et `alloc` réexprimés par le gabarit, énoncés
  identiques ; `implements_frames` énonce les six résultats du bitmap sous les
  formes génériques. Longueur mesurée par `scripts/aeneas/proof_size.py`.
- **Écarts avec le plan.** `alloc` avait déjà été débloqué avant cette étape,
  par une réécriture du code Rust avec `leading_zeros` (lot R1, palier 3 %).
  Le lemme sur `trailing_zeros` ne change rien à la traduction : la
  bibliothèque d'Aeneas ne modélise ni `trailing_zeros` ni `count_zeros`, donc
  `alloc_from` et `scan_free` restent à réécrire en Rust avant d'être traduits.
  La porte de performance n'a pas été passée sur la réécriture d'`alloc`
  (QEMU absent de la machine).
- **Critère non mesuré.** Aucune fonction nouvelle n'a encore été prouvée
  avec le gabarit, donc le nombre d'itérations d'agent par fonction n'est pas
  connu. À mesurer sur les deux ou trois prochaines (`alloc_from` après
  réécriture, ou des fonctions de R2), en notant pour chacune le nombre de
  compilations et d'échanges jusqu'à une preuve acceptée.

## Étape 3 : vérification déterministe

- `make verify` : build Lean, `check_axioms.sh --check`, `translate_*.sh
  --check`, dette de preuve, couverture. Appelé par la CI et par les agents.
- `coverage.py` lit les énoncés réels des théorèmes (pas les noms), refuse une
  relation triviale ou un théorème sans résultat et sans état final.
- Test de mutation : casser volontairement une fonction Rust et vérifier que
  la preuve échoue ; échec attendu, sinon le théorème est trop faible.
- Cache du `.lake` dans la CI pour tenir le job aeneas sous 5 minutes.
- **Fait.**
  - `make verify` (`scripts/verify.sh`) enchaîne, du moins cher au plus cher,
    en s'arrêtant au premier échec : les tests des outils de contrôle ; la
    dette de preuve (`proof_debt.py --check`) ; la couverture (`coverage.py
    --strict --check`) ; `lake build --wfail` dans `specs/lean4` ; `translate_kcore.sh
    --check` et `translate_int8.sh --check` ; `lake build --wfail` dans `specs/aeneas` ;
    `check_axioms.sh --check`. Le journal de chaque étape est dans
    `target/verify/<étape>.log` (affiché si l'étape échoue), un tableau des
    durées termine l'exécution et est ajouté au résumé du job GitHub.
    `--keep-going` poursuit après un échec, `--with-mutation` ajoute le test de
    mutation, `--skip-translate` (sans Aeneas) termine par le code 3 : résultat
    partiel, pas une vérification. Mesuré le 2026-12-23, machine à 8 cœurs,
    caches Lake chauds : 48 s en tout (tests 5 s, dette 3 s, couverture 3 s, modèles
    1 s, traduction 23 s, preuves 5 s, axiomes 8 s).
  - `coverage.py` ne crédite N3 qu'à un théorème `<fn>_refines` dont l'énoncé a
    la forme voulue, lue dans le texte (commentaires retirés) : (1) `f args ⦃ r
    => post ⦄` où `f` est la fonction traduite elle-même (un `def` de
    `Kcore.lean`, du module du fichier), ou un énoncé générique `Initial`,
    `Observes`, `Refines` de `Refinement.lean` sur cette fonction ; (2) une
    relation `R` déclarée dans les fichiers de preuve, de valeur `Prop`, dont la
    définition mentionne ses deux paramètres et n'est pas `True` : hypothèse
    `R b m` sur l'état `b` passé à `f` (méthode), ou `R` appliquée au résultat
    (constructeur) ; (3) une postcondition qui mentionne le résultat, l'état
    modèle `m` et, si la fonction rend le nouvel état (`Result (T × État)` dans
    `Kcore.lean`), l'état final avec `R` appliquée à `r.2` ; ni `True` ni `x =
    x` ; (4) ni `sorry`, `admit`, `native_decide`, `bv_decide` dans le théorème.
    Un théorème nommé `*_refines` sans cette forme n'est pas compté et est
    signalé sur stderr avec la raison ; `--strict` en fait une erreur. Le
    fichier `scripts/aeneas/n3_baseline.json` liste les fonctions N3 : `make
    verify` échoue si l'une sort de la liste ou y entre sans mise à jour du
    fichier (`--write-baseline`). Une fonction sans état (ni `self` ni état
    rendu) ne peut pas être créditée N3 : rien à relier par `R`. Un théorème
    commenté, `private` ou indenté n'est pas vu.
  - `scripts/aeneas/test_coverage.py` (46 tests) : un énoncé honnête de chaque
    sorte (méthode qui rend résultat et état, observateur, constructeur, état
    seul, motif en paire, énoncés génériques, relation écrite en `def`) est
    accepté ; 29 énoncés faux ou faibles sont refusés, avec la raison attendue
    (`True`, `x = x`, énoncé sans forme de spécification, aucune fonction, autre
    fonction, fonction que `Kcore.lean` ne définit pas, autre module ou espace de
    noms, pas d'hypothèse sur la relation, hypothèse sur un autre état, relation
    non déclarée, triviale, ou qui ignore le modèle ou l'état, résultat, état
    final ou modèle non mentionné, constructeur sans relation, fonction sans
    état, relation générique triviale, `sorry`, `admit`, `native_decide`,
    `bv_decide`, sans preuve, théorème commenté, `private`, indenté). Sur le dépôt, les 6
    théorèmes de `bitmap.rs` sont acceptés et le total reste 6/194.
  - `scripts/aeneas/mutation_test.py` (`make mutation`, `make mutation-quick`) :
    dans une copie de travail (`target/mutation`), applique à `bitmap.rs`
    un changement de comportement à la fois, retraduit avec Charon et Aeneas,
    reconstruit les preuves et exige une erreur dans `KcoreProofs/Bitmap.lean`.
    Un mutant qui passe est un survivant ; un mutant qui ne se traduit pas ou
    casse ailleurs est invalide et fait échouer l'exécution. Le source réel
    n'est jamais écrit (empreinte vérifiée avant et après). Douze mutants, au
    moins un par fonction N3 (`new`, `is_used`, `reserve`, `release`,
    `free_count`, `alloc`) ; un test unitaire exige un mutant pour chaque
    fonction de `n3_baseline.json`, et que chaque mutant s'applique encore au
    source. **Mesuré le 2026-12-23 : 12 mutants sur 12 tués**, aucun survivant ni
    invalide, 48 à 52 s par mutant, un seul à 113 s (traduction 14 s, le reste est la
    reconstruction de `Kcore.lean` et du fichier de preuve), 11 minutes en tout ; `--quick`
    (un mutant par fonction) en demande environ 5. Tableau dans la section 4 ter
    de [REFINEMENT_PLAN.md](REFINEMENT_PLAN.md).
  - CI : le job `aeneas` appelle `make verify` (action locale
    `.github/actions/setup-aeneas` : elan, Charon et Aeneas, Rust nightly, caches).
    Cache des paquets Lean de `specs/aeneas/.lake/packages` (clé : manifeste,
    chaîne d'outils, version d'Aeneas ; 7,8 Go sur disque, 2,15 Go compressés en
    zstd) et du build des modèles et des preuves (clé : sources Lean, repli sur
    le dernier build). Le job de mutation (`aeneas-mutation`) ne tourne que sur
    `main` et à la demande, pas sur les demandes de fusion.
  - **Limites.** (a) Le contrôle de forme est textuel, nécessaire et non
    suffisant : un énoncé comme `r.1 = true ∨ R r.2 m` a la forme et ne dit
    presque rien ; seul le test de mutation le détecte, et seulement pour les
    comportements que les mutants changent (12 pour `bitmap.rs` ; aucun pour un
    autre module tant qu'on n'en a pas ajouté). (b) Un survivant peut être un
    mutant équivalent : les tests de l'hôte départagent. (c) Le temps de CI n'a
    pas été mesuré sur un exécuteur GitHub : sur la machine locale à 8 cœurs, la
    construction à froid des modules du dépôt (paquets présents) prend 2 min
    11 s (10 min 51 s de processeur), donc probablement 4 à 5 minutes sur 4
    cœurs sans le cache du build ; le critère « sous 5 minutes » est à vérifier
    sur la première exécution, dont le résumé du job donne la durée de chaque
    étape. (d) Les axiomes ne sont vérifiés par `#print axioms` que pour
    `specs/aeneas` (`check_axioms.sh`) ; pour `specs/lean4`, la dette de preuve
    compte `sorry`, `admit` et `axiom`, pas `native_decide` ni `bv_decide`
    (aucun aujourd'hui). (e) `make verify` ne rejoue ni `cargo test` ni la
    porte de performance.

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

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
    en s'arrêtant au premier échec : les tests des outils de contrôle (sans
    Lean) ; la dette de preuve (`proof_debt.py --check`) ; `lake build --wfail`
    dans `specs/lean4` ; `translate_kcore.sh --check` et `translate_int8.sh
    --check` ; `lake build --wfail` dans `specs/aeneas` (preuves et
    vérificateur `KcoreAudit.lean`) ; `checker`, les verdicts du vérificateur
    sur les cas d'essai `specs/aeneas/tests/N3Fixtures.lean` ; `audit`
    (`scripts/aeneas/audit.py`) ; `check_axioms.sh --check` ; la couverture
    (`coverage.py --strict --check`). Journal de chaque étape dans
    `target/verify/<étape>.log`, tableau des durées en fin d'exécution et
    dans le résumé du job GitHub. `--keep-going`, `--with-mutation`,
    `--skip-translate` (code 3, résultat partiel) inchangés ; avec
    `--keep-going`, `axioms` et `coverage` refusent de lire un audit qui
    n'est pas celui de l'exécution. Mesuré le 2026-12-23, machine à 8 cœurs,
    caches Lake chauds : 59 s en tout (tests 3 s, dette 2 s, modèles 1 s,
    traduction 26 s, preuves 7 s, cas d'essai 11 s, audit 8 s, axiomes 1 s,
    couverture moins d'une seconde).
  - **Le verdict N3 vient de Lean, plus du texte.** `audit.py` lit les
    `lean_lib` de `specs/aeneas/lakefile.lean` avec les règles de Lake
    (`.one`, `.andSubmodules`, `.submodules` ; tout autre réglage est une
    erreur), écrit `target/aeneas/Audit.lean` qui importe chaque module
    construit (et `RunuxSpec`), l'exécute avec `lake env lean` et garde ce
    qu'imprime `KcoreAudit.main` dans `target/aeneas/audit.json`. Un fichier
    hors des bibliothèques (`Notes/Draft.lean`, les cas d'essai) n'est jamais
    importé, donc jamais compté ; un théorème n'existe pour le compte que si
    Lean l'a élaboré, avec l'énoncé élaboré (hypothèses venues de `variable …
    include` comprises). Un théorème `<fn>_refines` est crédité si : sa
    preuve n'utilise que `propext`, `Classical.choice`, `Quot.sound` ; tout
    l'énoncé, après les `∀`, est `f args ⦃ r => post ⦄` ou `Initial`,
    `Observes`, `Refines` de `Refinement.lean` ; `f` est une définition de la
    traduction de dernier composant `<fn>` (autant de composants que l'on
    veut avant : `kcore.linux.Pipe.impl.len`,
    `kcore.elf.Segment.Insts.CoreDefaultDefault.default`), pas une boucle
    d'Aeneas, avec un état ; la relation `R` a deux certificats, `Functional
    (R ps)` pour tous ses paramètres (un état concret représente au plus un
    état modèle) et `Distinguishes (R ts)` pour une instance (deux états
    représentent deux états modèles différents) — `True`, `s = s ∧ n = n` ou
    une relation qui ignore le modèle échouent à l'un ou l'autre ; pour
    `bitmap.rs`, `R_functional` et `R_distinguishes`, ajoutés sans toucher
    aux énoncés existants ; une méthode a l'hypothèse `R ps self a`, la
    postcondition (forme normale de `simp`, `Sim` déplié) mentionne `a`,
    contraint le résultat et relie le nouvel état par le **même** `R` ; un
    constructeur relie son résultat par `R` ; l'étape du modèle utilise une
    définition de `RunuxSpec` (pas seulement ses types) ; rien n'est trivial :
    `simp` et `tauto` ne prouvent ni la postcondition, ni la relation de
    résultat, ni le prédicat de refus sans hypothèses, et `contradiction`,
    `simp_all`, `omega`, `decide` ne tirent pas `False` des hypothèses.
  - Crédit côté Rust : un théorème accepté compte pour la `fn <fn>` de
    `<module>.rs` dans `impl … <Type>` quand le nom Lean est
    `kcore.<module>.<Type>.….<fn>`, pour la fonction libre quand il est
    `kcore.<module>.<fn>` (les trois `fn new` de `linux.rs` ne se confondent
    plus). `n3_baseline.json` nomme donc `bitmap::Bitmap::reserve`, etc. N2
    ne lit plus que les fichiers que Lake construit. Le total reste **6/194**
    (21,1 % en N2 ou mieux), même compte de fonctions (343, dont 194
    critiques).
  - Cas d'essai (`specs/aeneas/tests/N3Fixtures.lean`, hors bibliothèque,
    lancé par `test_audit.py`) : 6 énoncés honnêtes acceptés (formes WP,
    `uncurry'`, `Sim`, `Initial`, `Observes`, `Refines` sur `(f · i)`) et 19
    faux refusés avec la raison attendue, dont les cinq de la revue (`(h :
    False)`, `variable (hbad : False)` + `include`, `Observes … ∨ True`,
    relation `s = s ∧ n = n`, relation de résultat `0 = 0`), plus : refus
    `fun _ => True`, autre relation sur l'état final, postcondition `True`,
    `r.1 = r.1`, pas de modèle, modèle réécrit hors de `RunuxSpec`, autre
    fonction, fonction déclarée hors de la traduction, fonction sans état,
    relation sur un autre état, tiers exclu, boucle `alloc_loop`, hypothèses
    arithmétiques contradictoires, axiome ajouté par une commande. Plus un
    contrôle direct des noms (`impl`, `Insts`, boucles). Rejoué de bout en
    bout dans une copie de l'arbre : le brouillon `Notes/Draft.lean` et les
    cinq faux de la revue (mis dans `KcoreProofs/Fakes.lean`, qui passe
    `lake build --wfail`) laissent N3 à 6/194, et `--strict` échoue.
  - Axiomes : `check_axioms.sh` appelle `audit.py axioms` ; la liste vient de
    l'environnement de Lean (théorèmes privés compris), pour **tous** les
    modules construits : `specs/aeneas/AXIOMS.txt`, 140 théorèmes (les 111
    d'avant, inchangés, les 2 certificats et les 27 de `KcoreInt8Proofs` que
    l'ancien script sautait), et le nouveau `specs/lean4/AXIOMS.txt`, 141
    théorèmes de `RunuxSpec`.
  - Test de mutation (`mutation_test.py`, `make mutation`, `make
    mutation-quick`) : le contrôle construit tout et lance l'audit dans la
    copie ; un mutant n'est tué que si une erreur tombe dans une déclaration
    que le théorème de raffinement de la fonction utilise (sa clôture dans les
    modules de preuve, donnée par l'audit). Lean continue après une erreur :
    un lemme cassé montre son erreur au lemme, et une erreur dans un lemme que
    le théorème n'utilise pas ne compte pas (survivant). Toute fonction N3
    doit avoir un mutant rapide (test unitaire contre `n3_baseline.json`,
    et échec de l'exécution sinon) : une hausse de N3 apporte ses mutants.
    `--functions` choisit des fonctions. **Mesuré le 2026-12-23 : `--quick`, 6
    mutants sur 6 tués**, chacun attribué au bon théorème (`alloc` à
    `alloc_loop_spec`, de la clôture d'`alloc_refines`), 5 min 30 s.
  - CI : le job `aeneas` appelle `make verify` (caches inchangés ; la clé du
    build couvre `KcoreAudit.lean`). Le job `aeneas-mutation` tourne en
    entier sur `main` et à la demande, et en `--quick` sur une demande de
    fusion qui touche la base N3, un fichier qui contient un théorème
    `*_refines` ou une ligne qui en nomme un, le module Rust d'une fonction N3
    ou les outils de contrôle (`mutation_test.py --relevant-change`) ; job à
    part, il n'allonge pas `aeneas`.
  - **Limites.** (a) Les règles N3 sont nécessaires, pas suffisantes : elles
    ne disent pas que le modèle est le bon, et une hypothèse contradictoire
    qu'aucune des tactiques essayées ne réfute passe ; le test de mutation
    est le contrôle sémantique, et seulement pour les comportements que les
    mutants changent (12 pour `bitmap.rs`). (b) Un survivant peut être un
    mutant équivalent : les tests de l'hôte départagent. (c) Le temps de CI
    n'a pas été mesuré sur un exécuteur GitHub (le dépôt n'a pas été poussé) ;
    les durées ci-dessus sont locales, et la construction à froid (2 min 11 s
    sur 8 cœurs) reste le coût dominant sans cache. (d) `make verify` ne
    rejoue ni `cargo test` ni la porte de performance. (e) La correspondance
    nom Lean → `impl` Rust suppose qu'un composant après le module est un
    type ; une fonction d'un sous-module Rust (`mod x { fn f }`) ne serait pas
    créditée (aucune aujourd'hui).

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

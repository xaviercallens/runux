<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Relier les preuves au noyau : plan par raffinement (N3)

2026-12-23. État mesuré aujourd'hui, méthode reprise de CertiKOS et de Hyperkernel,
ce qui manque, et un ordre de travail. **Le lot R1 est fait en partie : six
fonctions de `bitmap.rs` raffinent le modèle `Frames`** (section 4). Aucune autre
fonction du noyau n'est reliée à un modèle par une preuve.

## 1. Mesure (script `scripts/aeneas/coverage.py`, reproductible)

Niveaux : N0 rien ; N2 traduit par Aeneas et nommé par un théorème (propriété de la
fonction Rust elle-même) ; N3 théorème de **raffinement** reliant la fonction Rust
traduite à un modèle Lean : un théorème `<fn>_refines` (en colonne 0) dans un fichier
dont le premier espace de noms est `kcore.<module>...` ; il ne compte que pour la
fonction `<fn>` de `<module>.rs`. Un tel nom n'est donné qu'à un énoncé de simulation
(relation entre l'état Rust et l'état du modèle, même pas, même résultat).

| Ensemble | Fonctions | N2 ou mieux | N3 |
|---|---|---|---|
| `kcore`, modules critiques (liste `CRITICAL` du script) | 194 | 41, soit 21,1 % | **6/194, soit 3,09 %** |
| `kcore` + crate noyau | 1093 | n/d | **6/1093, soit 0,54 %** |

Avant le lot R1 : 35 fonctions (18,0 %) en N2 ou mieux, 0 en N3. Les six fonctions
N3 sont `bitmap::{new, is_used, reserve, release, free_count, alloc}`. Le script imprime la
fraction et arrondit le pourcentage à la baisse (il affiche « 6/194 (3.0%, rounded down) ») ; les
pourcentages de ce document sont aussi arrondis à la baisse.

Limites de la mesure : unité = fonction (ni lignes, ni risque) ; N2 se reconnaît au
nom seul (peut surévaluer N2) ; N3 se reconnaît au couple (module, nom) : avec le nom
seul, `new_refines` aurait aussi compté pour les trois `fn new` de `linux.rs`, soit
8 fonctions N3 au lieu de 5 (mesuré avec l'ancien script) ; dans un même module la
correspondance reste par nom (exacte pour `bitmap.rs`, qui n'a qu'un type) ; la liste
« critique » est un choix humain, à valider ; les 750 fonctions du crate noyau
(assembleur, `unsafe`, matériel) sont hors de portée d'Aeneas aujourd'hui et comptent
dans le dénominateur « noyau entier ».

**Cible demandée : au moins 20 % des fonctions les plus importantes en N3.** Sur le
périmètre critique actuel, 20 % de 194 = 39 fonctions. Si le périmètre est resserré
(par exemple mémoire et isolation seulement), le chiffre change : **la définition du
dénominateur est une décision du propriétaire**, pas un détail ; la changer pour
atteindre la cible serait de la comptabilité, pas de la vérification.

Paliers intermédiaires sur ce dénominateur (194 fonctions) : 1 % = 2 fonctions,
2 % = 4, 3 % = 6, 5 % = 10. Atteints : 1 %, 2 % et 3 % (6 fonctions ; `alloc`, la
sixième, section 4). Le palier 5 % demande 4 fonctions de plus : les 4 restantes de
`bitmap.rs` (`alloc_from`, `alloc_contiguous`, `scan_free`, `default`), ou d'autres
modules (lots R2 et R3).

## 2. Ce que font CertiKOS et Hyperkernel (de mémoire, à relire avant citation précise)

- **CertiKOS** : le noyau est découpé en couches d'abstraction certifiées. Chaque
  couche a une spécification profonde (machine à états) et une preuve que le code de
  la couche, au-dessus de la spécification de la couche inférieure, la raffine
  (raffinement contextuel, en Coq). Les couches se composent. La concurrence se traite
  avec des journaux d'événements (CCAL).
- **Hyperkernel** : interface du noyau **finie** (appels sans boucle ni récursion non
  bornées) ; une spécification en machine à états ; la vérification « bouton » par un
  solveur SMT que l'implémentation (IR LLVM) correspond à la spécification ; puis une
  spécification déclarative de propriétés transversales (isolation) vérifiée contre la
  machine à états. Le code d'espace utilisateur et le matériel sont hors périmètre.

## 3. Ce qu'on en reprend pour RunuX (Rust, Aeneas, Lean 4)

1. **Couches et relation d'abstraction** (CertiKOS). Pour chaque module de `kcore`,
   une relation `R : état Rust → état modèle → Prop` et, par opération, un théorème
   de simulation : si `R c a` et `f c = ok (r, c')`, alors le modèle fait le même pas
   `(r, a')` avec `R c' a'`. Les modèles existent déjà pour `Frames`, `Deferred`,
   `Smp`, `Process`, `UserMode`, `LinuxAbi`, `ElfLoader`.
2. **Opérations bornées** (Hyperkernel). Les boucles à borne fixe (`WORDS`, 7 processus,
   16 descripteurs) se prêtent à la preuve ; réécrire `for i in 0..N` en `while`
   quand Aeneas ne traduit pas l'itérateur.
3. **Propriétés transversales** sur les modèles : isolation (les pages d'un processus
   ne sont jamais celles d'un autre), non-fuite de frames, pas de double libération.
   Elles se prouvent une fois sur le modèle, et N3 les transporte au code.

## 4. Premier essai (fait) et ce qu'il a montré

Charon et Aeneas (nightly 2026-12-20, comme la CI) traduisent `Bitmap::{new, is_used,
release, reserve, free_count, alloc}` en Lean sans axiome. Obstacles trouvés :

- `Bitmap::alloc` appelait `u64::trailing_zeros`, que la bibliothèque Lean d'Aeneas ne
  modélise pas : la traduction contenait un `axiom`, ce que la CI interdit. Choix fait
  (palier 3 %) : réécrire l'expression avec `leading_zeros`, que la bibliothèque
  modélise (voir « Lot R1 » ci-dessous) ; `alloc_from` garde `trailing_zeros`.
- `alloc_from` (fermeture et `find`) et `alloc_contiguous` (itérateur `Range`) ne se
  traduisent pas sans axiomes : à réécrire avec des `while` et des index.
- Les opérations sur `u64` (`<<<`, `&&&`, `|||`, `~~~`) doivent être reliées à
  `List Bool` : c'est le lemme de fond de `Frames`, à prouver une fois, sans
  `bv_decide` ni `native_decide` (interdits par `specs/aeneas/README.md`).

### Lot R1 : ce qui est prouvé (`specs/aeneas/KcoreProofs/Bitmap.lean`)

Relation `R b m` entre un `Bitmap<W>` traduit et une carte `m : List Bool` du modèle
(`true` = occupé) : `m` a `64 * W` drapeaux ; le drapeau `i` est le bit `i % 64` du
mot `i / 64` ; le compteur `free` vaut `Frames.freeCount m`. Les énoncés sont sous la
forme WP d'Aeneas : la fonction rend un résultat (ni débordement, ni indice hors
bornes, ni panique) et ce résultat vérifie l'énoncé.

| Fonction | Théorème | Énoncé (sous `R b m` et `W * 64 ≤ Usize.max`) |
|---|---|---|
| `new` | `new_refines` | `R (new W) (Frames.init (64 * W))` : tout occupé, `free = 0` |
| `is_used` | `is_used_refines` | résultat = `Frames.isUsed m i` pour tout `i`, y compris `i ≥ BITS` ; état inchangé |
| `reserve` | `reserve_refines` | `Frames.reserve m i = some m'` : `true` et `R b' m'` ; `none` : `false`, état inchangé |
| `release` | `release_refines` | de même avec `Frames.release` |
| `free_count` | `free_count_refines` | résultat = `Frames.freeCount m` ; état inchangé |
| `alloc` | `alloc_refines` | `Frames.alloc m = some (i, m')` (`i` = `Frames.lowest m`, le plus bas libre) : rend `Some(i)` et `R b' m'` ; `none` : rend `None`, état inchangé |

Vingt-cinq théorèmes en tout (avec les lemmes sur les masques de bits, prouvés bit à
bit, sans `bv_decide`), axiomes standard seulement (`AXIOMS.txt`, 88 théorèmes à ce
stade, 127 avec le gabarit de la section 4 bis), `lake build --wfail` vert,
traduction sans `axiom`.

Choix faits, à connaître :

- **Le modèle est importé, plus copié.** `specs/lean4` et `specs/aeneas` utilisent
  la même chaîne d'outils (Lean 4.36.0) ; `specs/aeneas/lakefile.lean` exige
  `specs/lean4` comme dépendance par chemin et `KcoreProofs/Bitmap.lean` importe
  `RunuxSpec.Frames`. Les théorèmes du modèle (`double_release`, `reserve_release`,
  …) atteignent donc le code par une preuve Lean, et non plus par identité
  textuelle. La copie `FramesModel.lean`, le script `check_model_copy.py`, son
  test et l'étape de CI qui les appelait sont supprimés. Migration de
  `specs/lean4` vers 4.36.0 : `lowest_free` (`Frames.lean`) réécrit (`simp at h`
  puis `exact h` au lieu de `simpa [lowest] using h`) et les lemmes dépréciés
  `if_pos`, `if_neg`, `dif_pos`, `dif_neg` remplacés par `ite_eq_left`,
  `ite_eq_right`, `dite_eq_left`, `dite_eq_right` (`Acpi.lean`, `Process.lean`) ;
  aucun énoncé ni théorème n'a changé.
- **Ajout au modèle** : `init` (`List.replicate n true`, l'état de `Bitmap::new`),
  avec `init_all_used` et `freeCount_init`. Aucune définition existante du modèle
  n'a changé.
- **Hypothèse `W * 64 ≤ Usize.max`** : `BITS` ne déborde pas. Rust l'évalue à la
  compilation : elle vaut pour toute instanciation qui compile (noyau : `W = 4096`).

Hors de R1 : `alloc_from`, `alloc_contiguous`, `scan_free` et l'impl
`Default` (non traduits) ; la concurrence (une mise à jour perdue, sans verrou, casse
la partie `free` de `R`) ; l'enveloppe du noyau (`kernel/x86_64/src/frames.rs` :
verrou à tickets, `with_state`, `Shares`) ; `unsafe`, assembleur, compilateur.

Fait pour `alloc` (palier 3 %), sans axiome : `(!word).trailing_zeros()` est
remplacé par `63 - (!word & (word + 1)).leading_zeros()` dans `bitmap.rs` ;
`leading_zeros` est modélisé par la bibliothèque d'Aeneas (`BitVec.leadingZeros`),
`trailing_zeros` ne l'est pas ; `word + 1` ne déborde pas car `word != u64::MAX`.
Test hôte `alloc_matches_trailing_zeros` : comparaison avec `trailing_zeros` sur les
64 mots à un seul zéro, les 64 mots `2^k - 1` et 10 000 mots pseudo-aléatoires, en
premier et en second mot de la carte. Preuve : `!w & (w + 1) = 2^r` où `r` est le
plus bas bit nul (`lowest_clear_mask`, par `Nat.testBit`), et `Nat.log 2 (2^r) = r`
(`leadingZeros_twoPow`) ; la boucle a pour invariant « toutes les frames des mots
déjà lus sont occupées » (`alloc_loop_spec`). **Porte de performance
`frame_alloc_free` (`scripts/bench/perf_gate.sh`, KVM) : pas encore passée sur ce
changement**, à lancer avant fusion (QEMU manquait sur la machine de ce lot). Ce que
change le code machine, en `release` : environ dix instructions de plus par appel
réussi, une fois, après le parcours des mots (calcul de l'indice par `bsr` au lieu de
`tzcnt`, et le test `i >= BITS` de `reserve`, que le compilateur ne retire plus car il
ne sait plus que l'indice est dans le mot `w`) ; le banc parcourt 1024 mots par
appel, et la marge actuelle est grande (Rust 23,7 % plus rapide que son jumeau C
sur KVM local, limite +5 %). Le jumeau C (`kernel/x86_64/c/twins.c`) garde
`__builtin_ctzll` : la comparaison ne favorise pas Rust.

## 4 bis. Gabarit et lemmes sur les mots de 64 bits (étape 2 de l'industrialisation)

Dans le lot R1, chaque fonction refaisait le même raisonnement (masque de bit, accès au
mot, compteur, découpe selon le modèle). Ce qui est commun est maintenant écrit une fois,
dans deux fichiers de `specs/aeneas/KcoreProofs/` :

- `Word64.lean` (espace de noms `kcore.word64.proof`) : tester, mettre et effacer un
  bit (`test_bit`, `set_bit_getLsbD`, `clear_bit_getLsbD`), le bit `i` d'un tableau de
  mots (`bitOf`, `bitOf_set_bit`, `bitOf_clear_bit`, `test_bitOf`), le plus bas bit
  nul ou non nul d'un mot, et `leading_zeros` / `trailing_zeros`. La bibliothèque
  d'Aeneas modélise `leading_zeros` et pas `trailing_zeros` : `trailingZeros` est la
  définition écrite à la main de `u64::trailing_zeros` (indice du plus bas bit à 1, 64
  pour 0) ; c'est une spécification, pas une preuve sur la bibliothèque standard.
  `trailingZeros_eq_clz` et `trailingZeros_not_eq_clz` prouvent que
  `63 - (x & -x).leading_zeros()` et `63 - (!x & (x + 1)).leading_zeros()` la
  calculent, et `alloc_index_eq_trailing_zeros` l'applique aux valeurs de la
  traduction de `Bitmap::alloc` : l'équivalence que le test hôte
  `alloc_matches_trailing_zeros` vérifiait par échantillon est maintenant un théorème
  (sur la spécification, pas sur `core`). Deux tactiques : `word_ext`, `bit_cases`.
- `Refinement.lean` (espace de noms `kcore.refinement`) : le gabarit. Une étape de
  simulation a trois obligations : l'appel rend un résultat (c'est ce que dit
  `f x ⦃ r => … ⦄` : ni débordement, ni indice hors bornes, ni panique), le résultat est
  celui du modèle, et l'état final est lié à l'état final du modèle par `R`. `Rel`,
  `Transition` (postcondition des deux dernières pour un pas du modèle qui peut être
  refusé), `transition_spec` (un but par cas du modèle) et la tactique `as_transition`
  (qui transforme le `match` d'un énoncé `*_refines` en `Transition`).

Ce qui reste propre à un module : la relation `R`, les bornes d'arithmétique (indice
dans le mot, compteur sans débordement) et le lemme qui dit ce qu'une écriture fait à
`R` (`R_write`, `R_set_bit`, `R_clear_bit` pour le bitmap).

Réexpression : `is_used_refines`, `reserve_refines` et `release_refines` passent par le
gabarit et les lemmes, **sans changer leurs énoncés** (même type, même nom). Longueur
de chaque théorème, énoncé compris, lignes non vides : 16 → 11, 50 → 25 et 58 → 34. Les
lemmes partagés coûtent environ 90 lignes dans `Bitmap.lean`, et `Word64.lean` (343
lignes, dont des lemmes neufs sur `trailing_zeros` et sur les écritures de bits) et
`Refinement.lean` (87 lignes) sont neufs : le total augmente, c'est le coût par fonction
qui baisse. Les neuf lemmes de mots que `Bitmap.lean` contenait sont gardés sous leur
nom (chacun est maintenant le lemme générique de `Word64.lean`) : aucune ligne de
`AXIOMS.txt` n'a disparu (les 88 lignes d'avant, avec les mêmes axiomes, y sont
encore ; 39 s'y ajoutent).

**Ce qui n'est pas mesuré** : le gain en itérations d'agent sur la fonction suivante
(`alloc_from` ou une fonction d'un autre module). Il faut le mesurer sur le prochain lot
(R2 ou les quatre fonctions restantes de `bitmap.rs`) avant de dire que le gabarit
« coûte nettement moins ». Il n'a servi, pour l'instant, qu'à des fonctions qui avaient
déjà une preuve ; le code Rust et `Kcore.lean` n'ont pas changé, `coverage.py` donne le même
résultat qu'avant (6/194, soit 3,09 %), et une mutation de la traduction de `reserve`
(`|||` remplacé par `&&&`) fait échouer `reserve_refines`.

## 5. Ordre de travail proposé

| Lot | Contenu | Résultat attendu |
|---|---|---|
| R1 | `bitmap.rs` : relation `words ↔ List Bool`, `is_used`, `reserve`, `release`, `new`, `free_count`, `alloc` raffinent `Frames` | **fait pour 6 fonctions** (6/194, soit 3,09 % N3) ; reste `alloc_from`, `alloc_contiguous`, `scan_free`, `default` |
| gabarit | `Word64.lean` et `Refinement.lean`, trois preuves de `bitmap.rs` réexprimées | fait (section 4 bis) ; le gain par fonction reste à mesurer sur R2 |
| R2 | `ticket.rs`, `queue.rs`, `timer.rs`, `workq.rs` contre `Deferred` et `Smp` | N3 sur les structures de contrôle |
| R3 | `elf.rs`, `linux.rs` (descripteurs, tubes, signaux) contre `ElfLoader`, `LinuxAbi`, `Process` | N3 sur la frontière appel système |
| R4 | `heap.rs`, `cow.rs`, `usermem.rs` : spécification neuve, puis raffinement | mémoire et isolation |
| R5 | propriété d'isolation transversale sur le modèle | théorème de haut niveau |

Chaque lot : `coverage.py` avant et après, `lake build`, liste d'axiomes, CI. Le
pourcentage N3 est publié avec ses limites, jamais arrondi à la hausse.

## 6. Ce qui reste hors de portée (à dire dans tout résumé)

Concurrence entre CPU (pas de verrou sur le tas), assembleur de démarrage et
d'interruptions, parcours des tables de pages et TLB, pilotes (accès au matériel),
`unsafe` (Aeneas ne traduit pas les pointeurs bruts), compilateur et édition de
liens. Tant que ceux-ci ne sont pas couverts, le noyau n'est **pas** vérifié de bout
en bout, quel que soit le pourcentage N3.

<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Relier les preuves au noyau : plan par raffinement (N3)

2026-12-23. État mesuré aujourd'hui, méthode reprise de CertiKOS et de Hyperkernel,
ce qui manque, et un ordre de travail. **Le lot R1 est fait en partie : six
fonctions de `bitmap.rs` raffinent le modèle `Frames`** (section 4). Aucune autre
fonction du noyau n'est reliée à un modèle par une preuve.

## 1. Mesure (script `scripts/aeneas/coverage.py`, reproductible)

Niveaux : N0 rien ; N2 traduit par Aeneas et nommé par un théorème (propriété de la
fonction Rust elle-même) ; N3 théorème de **raffinement** reliant la fonction Rust
traduite à un modèle Lean : un théorème `<fn>_refines` d'un module de preuve que Lake
construit, sur la fonction traduite `kcore.<module>.….<fn>` ; il ne compte que pour la
`fn <fn>` de `<module>.rs` (dans `impl … <Type>` quand le nom Lean porte le type). Un tel
nom n'est donné qu'à un énoncé de simulation (relation entre l'état Rust et l'état du
modèle, même pas, même résultat). Depuis l'étape 3 de l'industrialisation (section 4 ter),
ce n'est plus le script qui lit l'énoncé dans le texte : Lean vérifie l'énoncé élaboré
(`KcoreAudit.lean`), et le script compte ce que Lean accepte.

| Ensemble | Fonctions | N2 ou mieux | N3 |
|---|---|---|---|
| `kcore`, modules critiques (liste `CRITICAL` du script) | 194 | 41, soit 21,1 % | **6/194, soit 3,09 %** |
| `kcore` + crate noyau | 1093 | n/d | **6/1093, soit 0,54 %** |

Avant le lot R1 : 35 fonctions (18,0 %) en N2 ou mieux, 0 en N3. Les six fonctions
N3 sont `bitmap::{new, is_used, reserve, release, free_count, alloc}`. Le script imprime la
fraction et arrondit le pourcentage à la baisse (il affiche « 6/194 (3.0%, rounded down) ») ; les
pourcentages de ce document sont aussi arrondis à la baisse.

Limites de la mesure : unité = fonction (ni lignes, ni risque) ; N2 se reconnaît au
nom seul (peut surévaluer N2) ; N3 se reconnaît au triplet (module, type de l'`impl`,
nom) : avec le nom seul, `new_refines` aurait aussi compté pour les trois `fn new` de
`linux.rs`, soit 8 fonctions N3 au lieu de 5 (mesuré avec l'ancien script) ; la liste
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
stade, 111 avec le gabarit de la section 4 bis, 140 depuis l'étape 3 qui compte aussi
`KcoreInt8Proofs` et les certificats de la relation), `lake build --wfail` vert,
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
dans deux fichiers de `specs/aeneas/KcoreProofs/` qui ne dépendent pas du bitmap :

- `Refinement.lean` (espace de noms `kcore.refinement`) : le gabarit. Un état concret
  `C`, un état modèle `A`, une relation `R : Rel C A` et, par opération, la fonction
  traduite `f` et le pas du modèle `g`. Trois énoncés génériques : `Initial R f a₀`
  (constructeur), `Observes R Q f g` (méthode `&self` : résultat lié par `Q` à la valeur
  du modèle) et `Refines R Q refused f g` (méthode `&mut self`). `Refines` porte les trois
  obligations : sous `R c a`, `f c` rend un résultat (ni débordement, ni indice hors
  bornes, ni panique) ; si `g a = some (v, a')`, le résultat `u` vérifie `Q u v` (même
  résultat) et le nouvel état représente `a'` (`R` après) ; si `g a = none`, le résultat
  vérifie `refused` et l'état ne change pas. `Sim` est cette postcondition ; un pas du
  modèle sans valeur (`Option A`, comme `Frames.reserve`) passe par `accepts`, avec la
  valeur `()`. Aides : `sim_accept`, `sim_refuse`, les tactiques `as_sim` (de la forme
  `match` des énoncés de R1 vers `Sim`) et `sim_of_match` (l'inverse).
- `Word64.lean` (espace de noms `kcore.word64.proof`) : `test_bit_spec`, `set_bit_spec`
  et `clear_bit_spec` donnent les bits du résultat de `x & (1 << (n % 64)) != 0`,
  `x | (1 << (n % 64))` et `x & !(1 << (n % 64))` à partir des hypothèses que laisse
  `step*` (par `BitVec.and_twoPow` et `BitVec.getLsbD_twoPow` de la bibliothèque de Lean) ;
  `word_at` et `bitOf_set` relient un tableau de mots à ses bits ; `exists_lowest_clear`,
  `lowest_clear_mask` et `leadingZeros_twoPow` donnent le plus bas bit nul comme `alloc`
  le calcule ; `trailingZeros` et ses lemmes (plus bas) ; une tactique, `word_ext`,
  utilisée dans ce fichier seulement pour l'instant.

Propre au bitmap (`Bitmap.lean`) : `R`, `word_lt` (l'indice de mot est dans les bornes),
`free_write` (le compteur quand une frame change, et sa borne) et `R_write_bit` (ce
qu'écrire un bit fait à `R`, le même lemme pour `reserve` et `release`).
`implements_frames` énonce les six résultats sous les formes génériques : `Initial`
(`new`), `Observes` (`is_used`, `free_count`), `Refines` (`reserve` et `release`, pas
sans valeur ; `alloc`, dont le pas rend la frame, reliée à l'`Option<usize>` de Rust par
`Some(i)`). C'est la forme qu'auraient `alloc_from` et `alloc_contiguous`.

Réexpression, **sans changer les énoncés** : `reserve_refines`, `release_refines` et la
boucle d'`alloc` (`alloc_loop_spec`) passent par `Sim` (`as_sim`, `sim_accept`,
`sim_refuse`) ; `reserve` et `release` utilisent `R_write_bit` et `free_write` ;
`is_used_refines` utilise `test_bit_spec` et `word_at` (elle ne change pas d'état, le
gabarit n'y sert pas). Vérifié : les types complètement élaborés (`set_option pp.all
true`) des 25 théorèmes de R1, de `R` et de `bitOf` sont identiques à ceux de R1
(`bitOf` reste une définition de `Bitmap.lean`, la même que `kcore.word64.proof.bitOf`).
Les cinq lemmes de masques de R1 sont gardés avec leurs preuves, et trois lemmes
d'`alloc` sous leurs noms, pour que les 88 lignes de `AXIOMS.txt` de R1 y restent, avec
les mêmes axiomes (23 s'ajoutent, 111 en tout) ; les preuves ne s'en servent plus.

Longueur, mesurée par `scripts/aeneas/proof_size.py` (lignes de code, sans lignes vides,
commentaires ni docstrings ; `--rev 524db6f` mesure R1 de la même façon) :

| Fonction | R1 : théorème et lemmes qu'il est seul à utiliser | Maintenant, lemmes de `Word64.lean` compris | Fermeture, R1 → maintenant |
|---|---|---|---|
| `is_used` | 44 | 19 | 62 → 41 |
| `reserve` | 54 | 25 | 130 → 133 |
| `release` | 62 | 30 | 138 → 138 |
| `alloc` | 240 | 240 | 376 → 379 |
| `new`, `free_count` | 12, 4 | 12, 4 | 23, 9 (inchangés) |

La fermeture d'un théorème est tout ce qu'il utilise, lemmes partagés et autres
`*_refines` appelés compris : elle ne baisse pas quand on déplace ou partage un lemme.
`reserve` et `release` raccourcissent parce que l'écriture et le compteur sont
maintenant des lemmes communs ; la fermeture de chacune reste celle de R1, mais les
trois fonctions ensemble utilisent 163 lignes au lieu de 192 (`--group
is_used,reserve,release`), et les six 425 au lieu de 454. `alloc` garde sa longueur : sa
preuve est seulement passée à `Sim`. Les trois fichiers comptent 557 lignes de code
contre 454 en R1 ; les 132 de plus ne servent à aucun théorème de raffinement (lemmes de
R1 gardés pour `AXIOMS.txt`, 55 ; lemmes `trailingZeros`, 54 ; `implements_frames` et
les énoncés génériques qu'il utilise, 23). La version précédente de cette section
annonçait 16 → 11, 50 → 25 et 58 → 34 en ne comptant pas les lemmes déplacés dans
`Word64.lean` ; mesurée par ce script, elle donnait 44, 66 et 75, et 257 lignes pour
les trois fonctions ensemble.

**`trailing_zeros`.** La bibliothèque d'Aeneas modélise `leading_zeros`
(`BitVec.leadingZeros`), pas `trailing_zeros` ni `count_zeros`. Ce lot n'y change rien :
une fonction Rust qui les appelle ne se traduit toujours pas sans axiome. Ce qui est
prouvé : `trailingZeros`, le sens de `u64::trailing_zeros` écrit à la main (indice du
plus bas bit à 1, 64 pour 0), est égal à `BitVec.ctz` de la bibliothèque de Lean, une
définition indépendante (`trailingZeros_eq_ctz`) ; `trailingZeros_not_eq_clz` prouve que
la réécriture d'`alloc`, `63 - (!x & (x + 1)).leading_zeros()`, vaut
`(!x).trailing_zeros()` pour tout mot `x ≠ u64::MAX` (le test hôte
`alloc_matches_trailing_zeros` le vérifie sur des échantillons). Aucun théorème de
raffinement n'utilise ces lemmes, et aucun ne porte sur le code de `core`.

**Pour le palier 5 % (quatre fonctions de plus)**, ce lot ne lève aucun des obstacles de
traduction :

- `alloc_from` appelle encore `(!word).trailing_zeros()` et `find` avec une fermeture :
  la réécrire en Rust (boucle `while` et `leading_zeros`, comme `alloc`), avec un test
  hôte qui compare, puis passer la porte de performance ;
- `alloc_contiguous` : itérateurs `Range` et `RangeInclusive`, à réécrire avec `while` ;
- `scan_free` : itérateur et `u64::count_zeros`, non modélisé, sans lemme dans
  `Word64.lean` ;
- `default` : non traduit ;
- la porte de performance `frame_alloc_free` (`scripts/bench/perf_gate.sh`, KVM) n'a
  toujours pas été passée sur la réécriture d'`alloc` du lot R1 : QEMU manque aussi sur
  la machine de ce lot.

**Ce qui n'est pas mesuré** : le critère de l'étape 2 du plan d'industrialisation,
« une fonction de plus coûte nettement moins d'itérations d'agent ». Le gabarit n'a
servi qu'à des fonctions déjà prouvées ; aucune fonction nouvelle n'a été prouvée avec.
La mesure reste à faire sur la prochaine (`alloc_from` après réécriture, ou une fonction
de R2). Le code Rust et `Kcore.lean` n'ont pas changé (`translate_kcore.sh --check`),
`coverage.py` donne toujours 6/194 (3,09 %), et quatre mutations sur des copies de la
traduction (`reserve` avec `&&&` au lieu de `|||`, `reserve` sans décrément du compteur,
`release` avec `|||` au lieu de `&&&`, `is_used` avec `==` au lieu de `!=`) font échouer
les preuves réexprimées.

## 4 ter. Vérification déterministe (étape 3 de l'industrialisation)

`make verify` (`scripts/verify.sh`) lance tout ce qui se vérifie par machine, du moins cher au
plus cher, et s'arrête au premier échec : tests des outils de contrôle, dette de preuve,
`lake build --wfail` de `specs/lean4`, les deux `translate_*.sh --check`, `lake build --wfail` de
`specs/aeneas`, les cas d'essai du vérificateur N3, l'audit, `check_axioms.sh --check`, la
couverture (`coverage.py --strict --check`). C'est l'étape que la CI et les agents appellent ;
59 s à chaud sur la machine de ce lot.

**Ce qui compte pour N3.** Le verdict vient de Lean : `scripts/aeneas/audit.py` importe chaque
module que Lake construit (les `lean_lib` de `lakefile.lean`) et `KcoreAudit.lean` examine
l'énoncé élaboré de chaque théorème `<fn>_refines`. Il est crédité si sa preuve n'utilise que les
trois axiomes standard ; si tout l'énoncé est `f args ⦃ r => post ⦄` (ou `Initial`, `Observes`,
`Refines` de `Refinement.lean`) avec `f` la fonction traduite `kcore.<module>.….<fn>`, pas une
boucle d'Aeneas, avec un état ; si la relation `R` a ses deux certificats, `Functional` (un état
concret représente au plus un état modèle) et `Distinguishes` (deux états concrets représentent
deux états modèles différents) — ici `R_functional` et `R_distinguishes` ; si une méthode a
l'hypothèse `R ps self a` et que la postcondition mentionne `a`, contraint le résultat et relie
le nouvel état par le même `R` (un constructeur relie son résultat par `R`) ; si l'étape du
modèle utilise une définition de `RunuxSpec` ; et si rien n'est trivial (`simp`, `tauto` sans
hypothèses ne prouvent pas la postcondition ni les relations de résultat ; `contradiction`,
`simp_all`, `omega`, `decide` ne tirent pas `False` des hypothèses). Les 6 théorèmes de
`bitmap.rs` passent ; 19 faux théorèmes de `specs/aeneas/tests/N3Fixtures.lean`, dont les cinq
de la revue du 2026-12-23, sont refusés. La liste des fonctions N3 est figée dans
`scripts/aeneas/n3_baseline.json`. Ces règles restent nécessaires, pas suffisantes.

**Test de mutation** (`scripts/aeneas/mutation_test.py`, `make mutation`). Un changement de
comportement de `bitmap.rs`, dans une copie, doit faire échouer le théorème de raffinement de la
fonction : une erreur doit tomber dans une déclaration que ce théorème utilise (sa clôture,
donnée par l'audit) ; une erreur ailleurs ne compte pas. Mesuré le 2026-12-23, avant cette règle,
12 mutants sur 12 tués :

| Mutant | Fonction | Changement | Preuve qui échoue |
|---|---|---|---|
| `new-counts-a-free-frame` | `new` | `free: 0` devient `free: 1` | `new_refines` |
| `is-used-bound` | `is_used` | `i >= BITS` devient `i > BITS` | `is_used_refines` |
| `is-used-inverted` | `is_used` | `!= 0` devient `== 0` | `is_used_refines` |
| `reserve-clears-the-others` | `reserve` | `\|=` devient `&=` | `reserve_refines` |
| `reserve-no-decrement` | `reserve` | `free -= 1` devient `free -= 0` | `reserve_refines` |
| `reserve-takes-a-used-frame` | `reserve` | test `is_used` inversé | `reserve_refines`, `alloc_loop_spec`, `implements_frames` |
| `release-sets-the-bit` | `release` | `&= !m` devient `\|= !m` | `release_refines` |
| `release-counts-twice` | `release` | `free += 1` devient `free += 2` | `release_refines` |
| `release-allows-double-free` | `release` | sans le test `!is_used` | `release_refines` |
| `free-count-off-by-one` | `free_count` | `free` devient `free + 1` | `free_count_refines` |
| `alloc-skips-a-word` | `alloc` | `w += 1` devient `w += 2` | `alloc_loop_spec` (boucle d'`alloc_refines`) |
| `alloc-wrong-bit` | `alloc` | `63 - …` devient `62 - …` | `alloc_loop_spec` |

Avec la règle de clôture, `--quick` (un mutant par fonction) : 6 sur 6 tués, chacun attribué au
théorème de sa fonction (`alloc-skips-a-word` à `alloc_loop_spec`, de la clôture
d'`alloc_refines`), 5 min 30 s. Les mutations faites à la main en R1 sur des copies de la
traduction (section 4 bis) sont ainsi reprises par un script qui retraduit depuis le Rust, sans
rien écrire dans le source. Toute fonction de `n3_baseline.json` doit avoir un mutant rapide
(test unitaire, et l'exécution échoue sinon) : une fonction N3 de plus arrive avec le changement
qui met son théorème à l'épreuve. Limite : seul `bitmap.rs` est muté, et un survivant n'est pas
forcément un théorème trop faible (mutant équivalent possible). Hors de `make verify` ; la CI le
lance en entier sur `main` et à la demande, et en `--quick` sur une demande de fusion qui touche
N3 (base, fichier qui contient un `*_refines`, module Rust d'une fonction N3, outils de contrôle).

## 5. Ordre de travail proposé

| Lot | Contenu | Résultat attendu |
|---|---|---|
| R1 | `bitmap.rs` : relation `words ↔ List Bool`, `is_used`, `reserve`, `release`, `new`, `free_count`, `alloc` raffinent `Frames` | **fait pour 6 fonctions** (6/194, soit 3,09 % N3) ; reste `alloc_from`, `alloc_contiguous`, `scan_free`, `default` |
| gabarit | `Word64.lean` et `Refinement.lean`, `reserve`, `release`, `alloc` (et les lemmes d'`is_used`) réexprimés | fait (section 4 bis) ; gain en itérations d'agent non mesuré ; `alloc_from`, `scan_free` toujours bloqués par `trailing_zeros` et `count_zeros` |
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

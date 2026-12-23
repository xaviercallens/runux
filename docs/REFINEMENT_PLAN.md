<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Relier les preuves au noyau : plan par raffinement (N3)

2026-12-23. État mesuré aujourd'hui, méthode reprise de CertiKOS et de Hyperkernel,
ce qui manque, et un ordre de travail. **Le lot R1 est fait en partie : cinq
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
| `kcore`, modules critiques (liste `CRITICAL` du script) | 194 | 40, soit 20,6 % | **5/194, soit 2,57 %** |
| `kcore` + crate noyau | 1093 | n/d | **5/1093, soit 0,45 %** |

Avant le lot R1 : 35 fonctions (18,0 %) en N2 ou mieux, 0 en N3. Les cinq fonctions
N3 sont `bitmap::{new, is_used, reserve, release, free_count}`. Le script imprime la
fraction et arrondit le pourcentage à la baisse (il affiche « 5/194 (2.5%, rounded down) ») ; les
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
2 % = 4, 3 % = 6, 5 % = 10. Atteints : 1 % et 2 % (5 fonctions). Le palier 3 % demande
une fonction de plus (`alloc`, section 4) ; 5 % demande les 10 fonctions de
`bitmap.rs`, ou d'autres modules (lots R2 et R3).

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
release, reserve, free_count}` en Lean sans axiome. Obstacles trouvés :

- `Bitmap::alloc` appelle `u64::trailing_zeros`, que la bibliothèque Lean d'Aeneas ne
  modélise pas : la traduction contient un `axiom`, ce que la CI interdit. Choix :
  ajouter un lemme de modèle prouvé pour `trailing_zeros`, ou reformuler en boucle sur
  les bits (au risque du coût mesuré par la porte de performance de `frame_alloc_free`).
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

Quinze théorèmes en tout (avec les lemmes sur les masques de bits, prouvés bit à bit,
sans `bv_decide`), axiomes standard seulement (`AXIOMS.txt`, 78 théorèmes),
`lake build --wfail` vert, traduction sans `axiom`.

Choix faits, à connaître :

- **Le modèle est une copie vérifiée.** `specs/aeneas/KcoreProofs/FramesModel.lean`
  reprend mot pour mot, sans import, les six définitions utiles de
  `specs/lean4/RunuxSpec/Frames.lean` ; `scripts/aeneas/check_model_copy.py` (CI,
  job `aeneas`) échoue si une définition diffère, manque au modèle, ou si la copie
  contient autre chose. Raison : deux chaînes d'outils (Lean 4.29.1 pour
  `specs/lean4`, 4.36.0 pour Aeneas), et `Frames.lean` ne compile pas sous 4.36.0
  (mesuré : `lowest_free`, erreur de type). Limite : les théorèmes du modèle
  (`double_release`, `reserve_release`, …) atteignent le code par identité
  textuelle, pas par une preuve Lean. Unifier les chaînes d'outils avant R5.
- **Ajout au modèle** : `init` (`List.replicate n true`, l'état de `Bitmap::new`),
  avec `init_all_used` et `freeCount_init`. Aucune définition existante du modèle
  n'a changé.
- **Hypothèse `W * 64 ≤ Usize.max`** : `BITS` ne déborde pas. Rust l'évalue à la
  compilation : elle vaut pour toute instanciation qui compile (noyau : `W = 4096`).

Hors de R1 : `alloc`, `alloc_from`, `alloc_contiguous`, `scan_free` et l'impl
`Default` (non traduits) ; la concurrence (une mise à jour perdue, sans verrou, casse
la partie `free` de `R`) ; l'enveloppe du noyau (`kernel/x86_64/src/frames.rs` :
verrou à tickets, `with_state`, `Shares`) ; `unsafe`, assembleur, compilateur.

Suite prévue pour `alloc`, sans axiome : remplacer `(!word).trailing_zeros()` par
`63 - (!word & (word + 1)).leading_zeros()` ; `leading_zeros` est modélisé par la
bibliothèque d'Aeneas (`BitVec.leadingZeros`), `trailing_zeros` ne l'est pas ;
`word + 1` ne déborde pas car `word != u64::MAX`. À accompagner d'un test hôte contre
`trailing_zeros` (les 64 mots à un seul zéro et des mots aléatoires) et de la porte de
performance de `frame_alloc_free`. Preuve : `!w & (w + 1) = 2^r` où `r` est le plus
bas bit nul, et `Nat.log 2 (2^r) = r`.

## 5. Ordre de travail proposé

| Lot | Contenu | Résultat attendu |
|---|---|---|
| R1 | `bitmap.rs` : relation `words ↔ List Bool`, `is_used`, `reserve`, `release`, `new`, `free_count` raffinent `Frames` ; `alloc` après le choix sur `trailing_zeros` | **fait pour 5 fonctions** (5/194, soit 2,57 % N3) ; reste `alloc`, puis `alloc_from`, `alloc_contiguous`, `scan_free`, `default` |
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

<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Relier les preuves au noyau : plan par raffinement (N3)

2026-12-23. État mesuré aujourd'hui, méthode reprise de CertiKOS et de Hyperkernel,
ce qui manque, et un ordre de travail. **Aucune preuve de raffinement n'existe
encore** : ce document ne prétend pas le contraire.

## 1. Mesure (script `scripts/aeneas/coverage.py`, reproductible)

Niveaux : N0 rien ; N2 traduit par Aeneas et nommé par un théorème (propriété de la
fonction Rust elle-même) ; N3 théorème de **raffinement** reliant la fonction Rust
traduite à un modèle Lean (nom contenant `_refines`).

| Ensemble | Fonctions | N2 ou mieux | N3 |
|---|---|---|---|
| `kcore`, modules critiques (liste `CRITICAL` du script) | 194 | 18,0 % | **0 %** |
| `kcore` + crate noyau | 1093 | n/d | **0 %** |

Limites de la mesure : unité = fonction (ni lignes, ni risque) ; correspondance par
nom (peut surévaluer N2) ; la liste « critique » est un choix humain, à valider ;
les 750 fonctions du crate noyau (assembleur, `unsafe`, matériel) sont hors de portée
d'Aeneas aujourd'hui et comptent dans le dénominateur « noyau entier ».

**Cible demandée : au moins 20 % des fonctions les plus importantes en N3.** Sur le
périmètre critique actuel, 20 % de 194 = 39 fonctions. Si le périmètre est resserré
(par exemple mémoire et isolation seulement), le chiffre change : **la définition du
dénominateur est une décision du propriétaire**, pas un détail ; la changer pour
atteindre la cible serait de la comptabilité, pas de la vérification.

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

Pas encore prouvé : aucun théorème `_refines`. Le travail de ce premier lot est
l'objet de l'étape suivante.

## 5. Ordre de travail proposé

| Lot | Contenu | Résultat attendu |
|---|---|---|
| R1 | `bitmap.rs` : relation `words ↔ List Bool`, `is_used`, `reserve`, `release`, `new`, `free_count` raffinent `Frames` ; `alloc` après le choix sur `trailing_zeros` | premiers N3 (5 à 9 fonctions) |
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

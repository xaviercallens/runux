# Chantier 1 : Xavuntu (Ubuntu + modules Rust), RunuX en compagnon certifié

2026-12-20. Plan seulement. Remplace les phases P1, P2 et la suite « produit »
de `XAVUNTU_PLAN.md`.

## Périmètre

- Xavuntu = Ubuntu 26.04 avec **son noyau Linux**, plus des modules Rust.
- RunuX = compagnon : une micro-VM sur la même machine ou en périphérie, qui
  exécute **un** calcul et renvoie le résultat.
- Cible d'application : [rusty-SUNDIALS](https://github.com/xaviercallens/rusty-SUNDIALS).

## Ce que « certifié Lean 4 » voudra dire

| Niveau | Affirmation permise | Comment |
|---|---|---|
| N0 build | « ce binaire vient de ce commit » | build reproductible, empreinte SHA-256 |
| N1 spécification | « le modèle a la propriété P » | théorèmes Lean, 0 `sorry`, 0 `admit`, axiomes standard |
| N2 code | « cette fonction Rust a la propriété P » | [Aeneas](https://github.com/AeneasVerif/aeneas) traduit la fonction en Lean, preuve sur la traduction |
| N3 attestation | « cette image embarque ces preuves » | manifeste signé : empreinte, commit, versions, rapport `lake build` |

**Jamais affirmé :** que `rustc`/LLVM sont prouvés, que le noyau entier ou le code
`unsafe` sont vérifiés, ou que le solveur converge sur tout problème. Aeneas ne
traite pas `unsafe` ni la concurrence.

## État de départ

- RunuX : spécifications Lean dans `specs/lean4`, construites en CI avec
  `--wfail`. Elles décrivent des modèles (N1), sans lien mécanique avec le Rust.
- rusty-SUNDIALS : 36 `sorry` et 40 occurrences d'`axiom` dans `proofs/` et
  `formal_proofs/`. Son README dit « formally verified » : à corriger d'abord.

## Étapes

| # | Livrable | Vérification |
|---|---|---|
| X0 | Inventaire des preuves des deux dépôts ; README ramenés au vrai niveau | script qui compte `sorry`/axiomes, en CI, ne peut que baisser |
| X1 | N0 sur RunuX | deux builds depuis deux clones : mêmes empreintes |
| X2 | Essai Aeneas sur une fonction de `kcore` sans `unsafe` (`udp::checksum`) | traduction générée en CI, un théorème prouvé |
| X3 | N2 sur 3 modules `kcore` (ABI, ELF, UDP) | `lake build --wfail`, `#print axioms` publié |
| X4 | Module Rust « hello » puis module partageant du code `kcore`, en VM | 100 chargements sans message dans `dmesg` |
| X5 | Paquet DKMS | reconstruction après mise à jour du noyau |
| X6 | N1/N2 sur une brique de rusty-SUNDIALS : opérations `nvector` série ou contrôle de pas | 0 `sorry` dans le périmètre ; les flottants sont à évaluer en essai |
| X7 | Xavuntu lance la micro-VM RunuX, lui envoie un problème ODE, reçoit la solution | même résultat que sur Linux, à la tolérance fixée |
| X8 | N3 : manifeste d'attestation vérifié avant de lancer la micro-VM | une image altérée d'un octet est refusée |

X2 est le point de décision : si Aeneas ne traduit pas le code utile, on reste en
N1 avec des tests différentiels, et on le dit.

Ordre : X0, X1, X2, puis X4 en parallèle de X3.

## Hors périmètre

Bureau, `systemd` sur RunuX, pilotes GPU, certification réglementaire.

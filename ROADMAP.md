# Feuille de route

Mise à jour : 2026-12-22. Trois chantiers. Une étape est faite quand sa
vérification passe ; les détails et les sources sont dans `docs/CHANTIER_*.md`.
Les tâches à prendre sont dans [`TODO.md`](TODO.md).

| Chantier | But | Plan |
|---|---|---|
| 1. Xavuntu | Ubuntu, son noyau Linux et des modules Rust ; RunuX en compagnon certifié Lean 4 pour rusty-SUNDIALS | [`docs/CHANTIER_XAVUNTU.md`](docs/CHANTIER_XAVUNTU.md) |
| 2. RunuX HPC et edge | noyau de recherche en VM pour calcul distribué, pas un OS | [`docs/CHANTIER_RUNUX_HPC.md`](docs/CHANTIER_RUNUX_HPC.md) |
| 3. GPU, TPU, noyaux IA | calcul IA dans RunuX, déport vers GPU/TPU par l'hôte | [`docs/CHANTIER_GPU_TPU.md`](docs/CHANTIER_GPU_TPU.md) |

Règles de réutilisation de code : [`docs/REUSE.md`](docs/REUSE.md).

## État au 2026-12-22

Cases cochées = fusionnées dans `main`, avec la PR (détail et limites dans
[`TODO.md`](TODO.md), chiffres dans [`docs/STATUS_2026-12.md`](docs/STATUS_2026-12.md)).

- [ ] Vague 1 : X0 en partie (#8, SUNDIALS#98 script sans CI, SUNDIALS#99 README), X1 (#9), G0 rapport (#15), L0 en partie (#7, #13). Non faits : couverture des appels de L0, `heap_8alloc_8free` au-dessus du seuil, latences écrites en dur de G0.
- [x] Vague 2 : H0, H1 (#6), G1 (#12, #14), X2 (#10), X4 (#11).
- [ ] Vague 3 : faits H2 (#16), X3 (#17), G2 et G3 (#18). Non fait : valeurs de sortie d'`attention_i8` prouvées.
- [ ] Vague 4 : faits H3 (#22), H4 (#23), X7 et X8 (#23), X5 paquet (#24), G4 vers un serveur CPU (#23) ; X9 (démonstration) prête dans la branche, pas encore fusionnée. Non faits : build DKMS, G4 vers un GPU. G4 vers une TPU : fait ensuite (#27 à #32, v0.7.0 à v0.7.3), voir ci-dessous.
- [ ] Vague 5 : faits H5 (#23, #24), H6a (#25), G5 (#24), G6a (#25), X6 en partie (SUNDIALS#100). Non faits : ordonnanceur multi-CPU, démonstration edge (H6), preuves sur les flottants, isolation IOMMU (G6).

Limites : flottants opaques dans Aeneas ; build DKMS non testé ; pas d'ordonnanceur
SMP ; aucun calcul GPU.

- [x] G4 vers une TPU (#27 à #32, 2026-12-22/23) : cinq sessions payantes d'une VM spot v6e-1, résultats bit à bit égaux à une référence indépendante ; chaîne résidente de 8 couches (K=4096) 38,2 ms contre 204,5 ms avec notre serveur CPU simple (x5,4), 16 couches (K=8192) 143,8 ms contre 2883 ms (x20). Limites : base CPU non optimisée, modèle synthétique, invité sous TCG, coût estimé et non lu sur la facture. Détail : [`docs/TPU_SESSION.md`](docs/TPU_SESSION.md).

## Point de départ mesuré (2026-12-20, avant les vagues 3 à 5)

- Ubuntu `busybox-static` non modifié : 3 commandes sur 3 sur RunuX.
- Même serveur UDP sur RunuX et Linux : 6 réponses identiques sur 6.
- Appel système : 3,1 fois Linux ; `mmap` de fichier : 3,7 fois.
- Couverture de code de la branche `feat/ubuntu-busybox` : 94,1 % (seuil 95 %).
- Contrôle de performance du tas : instable autour de +5 %.

## Vagues

Chaque vague commence quand la précédente a passé ses vérifications.

```mermaid
flowchart LR
  subgraph V1["Vague 1 : assainir"]
    X0[X0 preuves honnêtes] --> X1[X1 build reproductible]
    G0[G0 inventaire GPU] 
    L0[L0 boucle verte]
  end
  subgraph V2["Vague 2 : premiers calculs"]
    H0[H0 Robertson sur RunuX] --> H1[H1 appels manquants]
    G1[G1 llama2.c sur RunuX]
    X2[X2 essai Aeneas]
    X4[X4 module Rust Ubuntu]
  end
  subgraph V3["Vague 3 : décisions"]
    H2[H2 OSTD ou Hermit]
    X3[X3 preuves kcore]
    G2[G2 noyaux IA Rust] --> G3[G3 preuves des noyaux]
  end
  subgraph V4["Vague 4 : assembler"]
    H3[H3 balayage distribué] --> H4[H4 pannes]
    X7[X7 compagnon ODE] --> X8[X8 attestation]
    G4[G4 déport GPU puis TPU]
    X5[X5 DKMS]
  end
  subgraph V5["Vague 5 : étendre"]
    H5[H5 SMP] --> H6[H6 edge]
    X6[X6 brique SUNDIALS prouvée]
    G5[G5 virtio-gpu] --> G6[G6 IOMMU]
  end
  V1 --> V2 --> V3 --> V4 --> V5
```

## Points de décision

| Après | Question | Si non |
|---|---|---|
| X2 | Aeneas traduit-il le code utile de `kcore` ? | rester au niveau N1 avec tests différentiels, et l'écrire |
| H2 | `OSTD` ou Hermit valent-ils mieux que RunuX pour le calcul ? | continuer sur RunuX |
| G0 | L'auteur accepte-t-il de publier un composant repris ? | le garder hors de ce dépôt, en dépendance optionnelle |
| G4 | Le déport coûte-t-il moins que le gain du GPU, pour quelle taille de calcul ? | publier le seuil, garder le CPU en dessous |

## Hors périmètre

`systemd` et bureau sur RunuX, pilotes NVIDIA ou TPU dans RunuX, parité LMbench
comme objectif, certification réglementaire.

## Suivi

À chaque étape terminée : cocher `TODO.md`, mettre le résultat mesuré et la
commande dans le plan du chantier, et ne jamais écrire un chiffre sans la commande
qui le reproduit.

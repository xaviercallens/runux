# Feuille de route

Mise à jour : 2026-12-20. Trois chantiers. Une étape est faite quand sa
vérification passe ; les détails et les sources sont dans `docs/CHANTIER_*.md`.
Les tâches à prendre sont dans [`TODO.md`](TODO.md).

| Chantier | But | Plan |
|---|---|---|
| 1. Xavuntu | Ubuntu, son noyau Linux et des modules Rust ; RunuX en compagnon certifié Lean 4 pour rusty-SUNDIALS | [`docs/CHANTIER_XAVUNTU.md`](docs/CHANTIER_XAVUNTU.md) |
| 2. RunuX HPC et edge | noyau de recherche en VM pour calcul distribué, pas un OS | [`docs/CHANTIER_RUNUX_HPC.md`](docs/CHANTIER_RUNUX_HPC.md) |
| 3. GPU, TPU, noyaux IA | calcul IA dans RunuX, déport vers GPU/TPU par l'hôte | [`docs/CHANTIER_GPU_TPU.md`](docs/CHANTIER_GPU_TPU.md) |

Règles de réutilisation de code : [`docs/REUSE.md`](docs/REUSE.md).

## Point de départ mesuré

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

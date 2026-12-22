# Chantier 3 : RunuX, GPU, TPU et noyaux de calcul IA

2026-12-20. Plan seulement, appuyé sur les dépôts existants listés plus bas.

## Principe

Les GPU NVIDIA et les TPU n'ont pas de documentation publique de leurs registres :
ils restent pilotés par Linux (Xavuntu), avec les pilotes et bibliothèques du
fabricant. RunuX accède à l'accélérateur **à travers** l'hôte, ou à un
périphérique virtio standard. Écrire un pilote NVIDIA ou TPU dans RunuX est exclu.

« Noyau IA » désigne ici des noyaux de calcul (produit matriciel, attention,
quantification), pas un noyau de système.

## Ce qui existe déjà (vos dépôts)

| Dépôt | Licence | Réutilisable dans RunuX (GPL-2.0) ? | Apport |
|---|---|---|---|
| [rust-linux-mini-kernel](https://github.com/xaviercallens/rust-linux-mini-kernel) | dépôt MIT avec citation, mais des crates GPU déclarent GPL-2.0 ou rien | après clarification de licence par l'auteur | preuve `GpuCompute.lean`, anneau et contrôle de partitions ; les crates PCI sont déjà dans RunuX |
| [xLayerStoRm](https://github.com/xaviercallens/xLayerStoRm) | MIT | oui, côté hôte | noyaux CUDA (SM120) et diffusion d'experts MoE par PCIe, mesurés sur RTX 5090/5080 |
| [HiveMind](https://github.com/xaviercallens/HiveMind) | AGPL-3.0 | **non** (copie) ; oui comme service séparé | réseau de GPU, passerelle compatible OpenAI |
| [xavuntu-AIRustLinux](https://github.com/xaviercallens/xavuntu-AIRustLinux) | MIT | non pour les mesures | sa latence TPU de 185 ns est une constante du code : à retirer |

## Composants privés de l'auteur

L'auteur peut apporter des composants non publics. Ils restent hors de ce dépôt :
dépendance optionnelle, construite à part ; la CI publique compile et teste sans
eux. Rien n'en est publié (code, description, mesures) sans son accord.

## Résultat de l'exploration (2026-12-20)

Inventaire mesuré : [PR 87 du mini-kernel](https://github.com/xaviercallens/rust-linux-mini-kernel/pull/87) ; comptes générés par script : [GPU_INVENTORY.md](GPU_INVENTORY.md).

- `iommu_vtd`, `gpu_memory`, `gpu_scheduler`, `gpu_ioctl` sont des modèles en
  mémoire, sans accès au matériel.
- `GpuCompute.lean` se construit sans `sorry` ni axiome, mais n'est pas relié au
  code Rust.
- Défauts à corriger avant toute reprise : `map_page` contrôle l'adresse IOVA et
  non l'adresse physique ; une IOVA peut être projetée deux fois ; la barrière de
  `gpu_ioctl` se dit terminée dès la soumission.

Conséquence : G5 et G6 sont à écrire, pas à reprendre.

## Code externe

| Besoin | Dépôt | Licence |
|---|---|---|
| Inférence CPU minimale, référence | [llama2.c](https://github.com/karpathy/llama2.c) | MIT |
| virtio-gpu, virtio-vsock | [virtio-drivers](https://github.com/rcore-os/virtio-drivers) | MIT |
| Calcul GPU côté hôte, en Rust | [Burn](https://github.com/tracel-ai/burn), [CubeCL](https://github.com/tracel-ai/cubecl), [Candle](https://github.com/huggingface/candle) | Apache-2.0 / MIT |
| Noyaux CUDA écrits en Rust | [Rust-CUDA](https://github.com/Rust-GPU/rust-cuda) | Apache-2.0 / MIT |
| TPU | [PJRT / OpenXLA](https://github.com/openxla/xla) via JAX, sur l'hôte | Apache-2.0 |
| Messages entre VM et hôte | [postcard](https://github.com/jamesmunns/postcard) | Apache-2.0 / MIT |
| Preuve des noyaux entiers | [Aeneas](https://github.com/AeneasVerif/aeneas) | Apache-2.0 |

## Phases

| Phase | Livrable | Code réutilisé | Vérification |
|---|---|---|---|
| G0 Assainir | inventaire des crates GPU du mini-kernel (lignes, `unsafe`, tests) ; chiffres TPU non mesurés retirés de xavuntu ; revue de ce qui peut être dévoilé avant toute reprise | — | rapport généré par script, en CI |
| G1 Inférence CPU sur RunuX | `llama2.c` compilé en statique, lancé tel quel sur RunuX avec un petit modèle (stories15M) | llama2.c | mêmes jetons que sur Linux (graine fixée) ; jetons/s comparés, 5 répétitions |
| G2 Noyaux IA en Rust `no_std` | produit matriciel INT8 et attention entière (softmax par table), dans `kcore`, avec SIMD AVX2 | réimplémentation à partir des publications | égal bit à bit à une référence ; jetons/s contre G1 |
| G3 Preuves | Aeneas sur le code entier de G2 : bornes, absence de débordement, softmax monotone | Aeneas, Charon | `lake build --wfail`, 0 `sorry`, `#print axioms` publié |
| G4 Déport vers l'hôte | RunuX envoie un calcul par virtio-vsock à un service de Xavuntu qui l'exécute sur GPU (Burn/Candle ou noyaux xLayerStoRm), puis sur TPU (JAX/PJRT) | virtio-drivers, postcard, Burn, PJRT | résultat égal à la référence CPU à la tolérance fixée ; surcoût du déport mesuré |
| G5 virtio-gpu dans RunuX | création de ressource, transfert, barrière (fence), remise à zéro à la libération | virtio-drivers, `gpu_memory` et `GpuCompute.lean` du mini-kernel | barrière atteinte sous QEMU ; une ressource relue après libération est nulle ; test de fuzzing propre |
| G6 Isolation DMA | domaine IOMMU par périphérique dans RunuX (VT-d, d'abord en identité vérifiée) | `iommu_vtd` | preuve Lean : tout DMA accepté reste dans le domaine ; test QEMU avec IOMMU émulé |
| G7 Rust dans le pilote GPU de Linux | suivi de [nova](https://docs.kernel.org/gpu/nova/index.html), le pilote NVIDIA en Rust de Linux (GPL) | — | veille ; essai en VM quand il fera du calcul |

Exclu : pilote NVIDIA ou TPU dans RunuX ; lecture des registres d'une TPU (refusé
dans le plan TPU du mini-kernel) ; passage direct (VFIO) d'un GPU NVIDIA à RunuX.

### G1 avec stories15M (2026-12-20)

`scripts/g1_llama.sh --model stories15M --runs 5` : température 0,8, graine 1,
texte identique octet pour octet sur RunuX et Linux aux 5 répétitions (256
positions, le maximum du modèle).

| jetons/s | médiane | min | max |
| --- | --- | --- | --- |
| RunuX | 25,4 | 24,4 | 28,0 |
| Linux 7.0.0-48 | 21,1 | 10,0 | 24,4 |

Limites :
- machine hôte partagée et chargée (charge à 1 min de 5,9 à 14,0) : ces chiffres
  ne permettent pas de dire que RunuX est plus rapide que Linux ;
- les jetons/s sont ceux de `run.c` (horloge de l'invité, écritures console
  comprises), un seul cœur, sans SIMD demandée au compilateur (`-O3`) ;
- la comparaison porte sur le texte décodé, pas sur les identifiants de jetons ;
- le modèle (60 Mo) est lié dans le binaire et passé en module de démarrage,
  avec 512 Mo pour la machine ; le noyau ne gère que le premier Gio ;
- un démarrage RunuX exécute d'abord toute la suite de tests du noyau et dépasse
  la limite par défaut de 90 s, portée ici à 600 s.

### G4 vers le CPU de l'hôte, par UDP (2026-12-21)

Détails et chiffres : [G4_OFFLOAD.md](G4_OFFLOAD.md). RunuX n'a pas de vsock :
le programme invité (`tools/offload`, module de démarrage, option `offload=PORT`)
envoie des produits INT8 (jusqu'à 64 x 64 x 64) par UDP via le réseau
utilisateur de QEMU à un serveur de l'hôte (`offload-server`), **qui calcule
sur le CPU de l'hôte : ce n'est pas un accélérateur**, ni GPU ni TPU.
Chaque résultat est comparé bit à bit à `kcore::int8::matmul_i8` calculé dans
l'invité. `scripts/g4_offload.sh` : 10 démarrages sur 10 exacts (100 produits
aléatoires chacun), dont 3 avec pertes injectées (relances comptées).
Le déport est plus lent que le calcul local à toutes les tailles (9,5 fois pour
64 x 64 x 64, aller-retour à vide de l'ordre de 1 ms). Noyau : `setsockopt`
`SO_RCVTIMEO` et délai de `recvfrom`. Ce qui changerait pour un vrai GPU :
voir la dernière section de G4_OFFLOAD.md.

### G4b : seuil de rentabilité (2026-12-22)

Détails : [G4_OFFLOAD.md](G4_OFFLOAD.md). Formes jusqu'à 512 x 512 x 512
(envoi par rafales d'une fenêtre bornée), serveur multi-fil sur l'hôte, et
calcul local sur tous les CPU de l'invité (`smp_rows.rs`, option
`g4local=`). `scripts/g4b_crossover.sh` : 24 démarrages sur 24 exacts bit à
bit, empreintes recalculées sur l'hôte. Le déport vers le CPU de l'hôte bat le
`kcore` local sur un CPU à partir de 256 x 256 x 256 (192 : bruit aussi grand
que l'écart), et les quatre CPU de l'invité à partir de 448, à une charge
de l'hôte de 1,8 à 3,5. Sous charge 7 à 16, le transport tombe à 16-17 Mo/s
et le seuil passe vers 512 (256 : 1,55 fois le temps local ; 512 : 0,90,
plus rapide dans 6 démarrages sur 7) : le seuil dépend de la charge de
l'hôte. Le gain vient du
code de l'hôte (AVX2) et de ses cœurs ; le transport UDP (34 à 39 Mo/s,
36-40 µs par datagramme) coûte à lui seul 46 ms pour 512. Un vrai
accélérateur supprime le calcul, pas le transport : le seuil dépend d'abord
d'un transport par mémoire partagée ou vsock.

### G4 TPU : session préparée, non lancée (2026-12-22)

Scripts d'une session payante sur une seule VM TPU v6e-1 spot (plafond de
coût, suppression garantie, chien de garde sur la VM), TorchTPU 0.3.0 avec
torch 2.15.0, démarrage de RunuX sous TCG vérifié avec les paquets
d'Ubuntu 24.04 : [TPU_SESSION.md](TPU_SESSION.md). Aucune VM TPU créée,
aucun chiffre TPU.

### G5, premier pas, et faisabilité (2026-12-21)

RunuX trouve le périphérique virtio-gpu de QEMU par l'énumération PCI, négocie
`VIRTIO_F_VERSION_1`, monte la file de contrôle et envoie deux
`GET_DISPLAY_INFO` avec barrière (fence) ; le script de démarrage exige la
taille d'écran donnée à QEMU (1024 x 768). Transport virtio du noyau, sans
code externe. Bilan de faisabilité GPU/TPU, avec l'état de cette machine et
un verdict par jalon : [G_FEASIBILITY.md](G_FEASIBILITY.md).

### G5, chemin 2D vérifié depuis l'hôte (2026-12-22)

Le noyau remplit un framebuffer 1024 x 768 d'un motif fixe, puis envoie
`RESOURCE_CREATE_2D`, `RESOURCE_ATTACH_BACKING` (trois entrées),
`SET_SCANOUT`, `TRANSFER_TO_HOST_2D` et `RESOURCE_FLUSH`, chacun avec sa
barrière ; un identifiant de ressource inexistant doit être refusé, et le
démontage (scanout coupé, backing détaché, ressource libérée) rend toutes les
pages. `scripts/virtio_gpu_screendump.sh` prend une capture QMP (`screendump`)
de l'écran de QEMU : empreinte de la capture = empreinte imprimée par
l'invité = motif recalculé sur l'hôte, 3 démarrages sur 3. Calcul via
virtio-gpu : côté hôte, QEMU avec les modules OpenGL (dépaquetés sans root)
démarre `venus=on` et annonce le jeu de capacités Venus ; côté invité, il
manque les commandes 3D/blob, une interface DRM dans la couche Linux de RunuX
et le pilote Venus de Mesa. Détails : [G_FEASIBILITY.md](G_FEASIBILITY.md).

## Matériel et coûts

- G1 à G3, G5, G6 : CPU et QEMU, sans coût.
- G4 GPU : la T4 partagée ou les RTX ; réserver la carte avant chaque essai.
- G4 TPU : VM TPU sur GCP, payante, lancée seulement avec votre accord et arrêtée
  après la mesure.

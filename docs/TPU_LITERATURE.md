<!-- SPDX-License-Identifier: GPL-2.0-only -->
# TPU : préparation, littérature et réutilisation

2026-12-22. Revue de littérature faite en lisant les pages citées (une page = une
lecture par l'outil de récupération web, qui renvoie un résumé de la page, pas le
texte brut). Tout ce qui n'a pas pu être lu est marqué « non vérifié ». Rien
n'a été exécuté sur un TPU pour ce document.

Contexte : le plan est que RunuX n'appelle jamais le TPU directement. Un serveur
hôte séparé (Linux, sur une VM TPU) exécute le produit matriciel et RunuX lui
envoie les tenseurs par le réseau (voir `docs/CHANTIER_GPU_TPU.md`).

## 1. TorchTPU

Sources : [S1] dépôt `google-pytorch/torch_tpu`, [S2] son fichier `LICENSE`,
[S3] documentation 0.2.0 (accueil, « Get started on a VM », « Feature set »,
« Numerical precision », FAQ), [S4] page Google Cloud « PyTorch on TPU ».

**Ce que c'est.** Un backend PyTorch pour TPU (noyaux ATen, cache de compilation
XLA, `torch.compile(backend="tpu")`, distribué `tpu_dist`), co-développé avec
l'équipe PyTorch de Meta, qui remplace PyTorch/XLA selon [S4]. Générations
annoncées comme supportées : v5e, v5p, v6e (Trillium), v7x (Ironwood) [S3 FAQ].

**Installation sur une VM TPU v6e** [S3 « Get started on a VM », S4, S1] :

1. Créer la VM avec la version logicielle `v2-alpha-tpuv6e` (page « runtimes »
   de Google Cloud, [S5]).
2. Python 3.12 + venv : `sudo apt install python3.12 python3.12-venv`,
   `python3.12 -m venv env`, `source env/bin/activate`.
3. `pip install torch_tpu` (le README de [S1] ajoute
   `--extra-index-url https://download.pytorch.org/whl/cpu` pour obtenir torch CPU).
4. `torch.device("tpu")`.

Le README annonce Python 3.11 à 3.15 ; la page VM impose 3.12. Aucune version de
torch ni de runtime TPU n'est donnée : non vérifié, à relever à l'installation.

**Licence** [S2]. Le champ GitHub affiche « other » parce que le fichier
`LICENSE` contient deux textes : Apache License 2.0 pour tout le dépôt
(`./*`), et licence MIT pour `examples/mingpt/impl/*` seulement. Apache 2.0 :
licence de copyright et de brevet perpétuelle, mondiale, gratuite, qui permet de
reproduire, modifier, sous-licencier et distribuer ; il faut joindre la licence,
signaler les fichiers modifiés et conserver les mentions (et le fichier NOTICE
s'il existe) ; la licence de brevet se termine si l'on poursuit pour
contrefaçon de brevet à propos de l'oeuvre ; pas de droit sur les marques ; aucune
garantie ; pas de copyleft. Compatibilité avec notre dépôt GPL-2.0-only : on ne
copie ni ne lie TorchTPU dans RunuX (Apache 2.0 est généralement jugé
incompatible avec la GPL version 2 seule pour une combinaison en un seul
programme ; ce point est un avis courant, pas lu ici et pas un conseil
juridique). Un serveur hôte qui tourne comme **processus séparé** et parle à
RunuX par un protocole réseau n'est pas une combinaison : c'est le plan, et il
est cohérent. Nous ne vendorons ni ne lions rien de TorchTPU.

**INT8 / matmul entier.** Les pages [S3] lues ne mentionnent ni int8 ni
`torch._int_mm` ni quantification entière ; la quantification listée est
flottante (FP8/FP4 validés, par canal et par tenseur ; par blocs avec torchao
en perspective). Donc : support de l'int8 par TorchTPU **non documenté**. Il faut
le tester (voir plan de test ci-dessous), et prévoir le repli JAX.

## 2. Produit matriciel entier exact sur TPU

- **JAX/XLA, voie documentée.** L'exemple `matmul_true_int8` de AQT [S6]
  affirme int8 x int8 -> int32 avec
  `jnp.matmul(lhs, rhs, preferred_element_type=jnp.int32)` et dit que
  « this is where we have int8 acceleration on TPUs ». Réserve : AQT est en fin
  de vie (remplacé par Qwix, non lu). La doc `jax.lax.dot` [S7] dit que
  `preferred_element_type` fixe le type de sortie ; elle ne parle pas
  d'entiers : l'exactitude de l'accumulation int32 n'est pas garantie par cette
  page, il faut la vérifier par comparaison avec numpy sur la VM.
- **Matériel.** v6e : 918 TFLOPs bf16 et 1836 TOPs int8 par puce, deux MXU
  256x256 par coeur [S8]. Le rapport 2x indique un chemin int8 natif. Le
  fait que l'accumulation soit en int32 n'est pas dit par [S8] : non vérifié.
- **float32 exact ?** [S3 « Numerical precision »] : le MXU prend des entrées
  bfloat16 ; float32 par défaut = 1 passe (entrées arrondies en bf16,
  accumulation en float32), « high » = 3 passes, « highest » = 6 passes. Notre
  cas : entrées int8 dans [-128, 127]. Tout entier de valeur absolue <= 256 est
  exactement représentable en bf16 (8 bits de mantisse significatifs), donc
  l'arrondi de la passe unique ne perd rien. Les produits (<= 16384) et les
  sommes partielles restent des entiers ; tant que |somme| < 2^24 = 16 777 216,
  l'accumulation float32 est exacte quel que soit l'ordre. Borne : 127*127*512
  = 8 258 048 < 2^24 (marge x2,03) ; 128*128*512 = 8 388 608 = 2^23, aussi
  sous 2^24. Au-delà de K = 1024 avec valeurs extrêmes (128*128*1024 = 2^24)
  l'exactitude n'est plus garantie : il faut couper K en blocs de <= 512 et
  sommer en int32 côté hôte. Ce raisonnement est déduit des textes ci-dessus et
  de l'arithmétique ; il reste à **vérifier par mesure** (égalité bit à bit avec
  numpy int64 sur des matrices aléatoires et sur le pire cas) avec
  `precision=HIGHEST` et avec le défaut.
- **Conclusion.** Trois voies à comparer, par ordre de préférence :
  (a) JAX `int8 -> int32` (rapide, natif, à valider) ; (b) float32 avec entiers
  bf16-exacts et K <= 512 par bloc (exact par l'argument ci-dessus, passe
  unique) ; (c) TorchTPU si `torch._int_mm` ou `torch.matmul` int8 fonctionne
  (non documenté).

## 3. Travaux antérieurs : OS, noyaux et délégation vers accélérateurs

| # | Source | Lue | Ce qu'on en retient |
|---|---|---|---|
| 1 | Hermit, noyau (`hermit-os/kernel`) | oui | Unikernel Rust, Apache-2.0 ou MIT ; x86_64, aarch64, riscv64 ; virtio-net ; le README ne mentionne aucun GPU. |
| 2 | Hermit Rust (`hermit-os/hermit-rs`) | oui | Archivé, développement déplacé vers le noyau ; contient un `netbench`. La pile réseau (smoltcp) n'est pas confirmée par cette page. |
| 3 | Asterinas | oui | Noyau Rust compatible Linux, 240+ appels système, « framekernel » (unsafe confiné à OSTD), MPL-2.0 en majorité ; la v0.19.0 ajoute un sous-système DRM graphique. Voisin le plus proche de RunuX. |
| 4 | LegoOS, OSDI 2018 (Shan et al.) | oui | « Splitkernel » : fonctions de l'OS réparties en moniteurs par composant matériel ; performances proches de Linux, mais sur matériel désagrégé émulé par des serveurs classiques. |
| 5 | Pilotes NVIDIA ouverts (`open-gpu-kernel-modules`) | oui | Couche indépendante de l'OS (`src/`) + couche d'interface noyau (`kernel-open/`) ; nécessite le micrologiciel GSP et les composants utilisateur de la même version ; MIT et GPLv2 (double licence quand lié en module Linux) selon `COPYING`. |
| 6 | VFIO (doc du noyau Linux) | oui | Accès direct du user-space à un périphérique derrière l'IOMMU (groupes, conteneurs, `vfio-pci`, IOMMUFD en remplacement). Modèle de pilote en user-space. |
| 7 | Sous-système `accel` (doc du noyau Linux) | oui | Accélérateurs de calcul exposés en `/dev/accel/accel*`, construit sur DRM ; la page ne liste aucun pilote. |
| 8 | Venus (Mesa) sur virtio-gpu | oui | Sérialise les commandes Vulkan sur virtio-gpu pour que l'invité utilise le Vulkan de l'hôte ; marche surtout avec noyaux invités ~5.16+ ; « not expected to work on all drivers ». |
| 9 | gVisor `nvproxy` | oui | Relais d'ioctl vers le pilote hôte NVIDIA sans émuler le pilote ; ABI propre à chaque version ; liste de GPU et de versions limitée. Montre le coût d'un proxy d'ioctl. |
| 10 | Cricket (`RWTH-ACS/cricket`) | oui | Virtualisation CUDA par RPC ONC, MIT ; transports TCP, InfiniBand, mémoire partagée ; points de reprise ; PyTorch expérimental. Eiling et al., Euro-Par 2020 Workshops (DOI 10.1007/978-3-030-71593-9_13, repris du README, article non lu). |
| 11 | rCUDA (Wikipédia ; `rcuda.net` injoignable) | partielle | CUDA distant client/serveur par sockets ou InfiniBand ; v20.07 gère CUDA 9.0 ; licence non vérifiée. |
| 12 | Demikernel (Microsoft) | oui | LibOS pour E/S en contournement du noyau (DPDK, sockets, raw sockets) ; licence MIT d'après le lien du README ; RDMA nommé mais sans nom de LibOS. |
| 13 | smoltcp | oui | Pile TCP/IP sans allocation, UDP v4/v6, licence 0BSD ; TCP sans SACK ; pas de trames jumbo. |
| 14 | rdma-core | oui | Bibliothèques utilisateur RDMA ; GPL-2.0 plus BSD (fichiers COPYING multiples, répartition par fichier non vérifiée) ; soft-RoCE via `rdma_rxe`. |

Lecture. Aucun de ces travaux ne met un accélérateur propriétaire sous un petit
noyau Rust : les noyaux jouets (Hermit, Asterinas) n'ont pas de pilote
d'accélérateur ; les accélérateurs passent par Linux (VFIO, `accel`, pilotes
NVIDIA) ou par un RPC vers un hôte qui a le pilote (Cricket, rCUDA, nvproxy,
Venus). Notre plan (RPC réseau vers un serveur hôte) est donc dans la lignée
Cricket/rCUDA, avec le transport UDP/RDMA-like déjà en cours dans RunuX. Les
points de comparaison de coût : nvproxy et Venus doivent suivre l'ABI d'un
pilote ; un RPC de haut niveau (tenseurs en entrée, tenseurs en sortie) en est
indépendant.

## 4. Dépôts réutilisables et licences

| Dépôt | Licence (lue) | Usage | Décision |
|---|---|---|---|
| `google-pytorch/torch_tpu` | Apache-2.0 (+ MIT sur un sous-dossier d'exemple) | Backend torch du serveur hôte | **Réutiliser en processus séparé** (pip), ne rien vendorer |
| JAX (`jax-ml/jax`) | Apache-2.0 | `jax[tpu]` : voie int8 -> int32 | **Réutiliser en processus séparé** (repli si TorchTPU n'a pas d'int8) |
| `AI-Hypercomputer/tpu-recipes` | Apache-2.0 | `microbenchmarks/benchmark_matmul.py` (bf16 documenté, int8 non dit) et recette de création de VM v6e | **Référence** : suivre les commandes, écrire notre propre banc int8 |
| `google/aqt` | Apache-2.0 | Exemple int8 -> int32 | **Référence seulement** (fin de vie, remplacé par Qwix, non lu) |
| Cricket | MIT | Architecture RPC + transports | **Référence** pour le protocole ; pas de code (CUDA) |
| rCUDA | non vérifiée | Idem | **Référence** seulement |
| Asterinas | MPL-2.0 majoritaire | Pilotes virtio, DRM | **Référence** : MPL-2.0 est compatible avec la GPL par la clause de licence secondaire, point non lu ici ; relire avant toute copie |
| Hermit kernel | Apache-2.0 ou MIT | Idées virtio-net, réseau | **Référence** (Apache-2.0 seul exclu ; MIT possible fichier par fichier) |
| smoltcp | 0BSD | Pile UDP/IP no_std | **Réutiliser** si on veut remplacer notre pile (0BSD est compatible GPL) ; non nécessaire aujourd'hui |
| Demikernel | MIT (non lu en texte) | Interface E/S sans noyau | **Référence** |
| rdma-core | GPL-2.0 + BSD | Soft-RoCE pour tests entre hôtes | **Outil de test** côté Linux, pas de code dans RunuX |
| NVIDIA open modules | MIT/GPLv2 | Architecture pilote | **Ne pas utiliser** : hors sujet (GPU, pas TPU) |
| gVisor nvproxy, Venus | non lus (licence) | Proxy ioctl / virtio-gpu | **Passer** pour le TPU : le TPU n'a pas d'équivalent public ; pas nécessaire |
| `virtio-drivers` (crate) | non indiquée sur la page lue | Pilotes virtio no_std | **Non vérifié** : lire `Cargo.toml` avant usage |

## 5. Plan de test et coût

VM v6e-1, version `v2-alpha-tpuv6e`, Spot via
`gcloud compute tpus tpu-vm create ... --spot` ou file d'attente
`gcloud compute tpus queued-resources create ... --spot` [S9]. Spot : préemption
possible à tout moment, pas de préavis de 120 s, VM non redémarrable, quota
préemptible nécessaire [S9].

Prix : la page de tarifs [S10] donne Trillium v6e à **2,70 USD par puce-heure
à la demande** (us-east5 et us-east1), 2,97 (europe-west4), 3,24 (Tokyo) ;
aucun prix Spot ni us-central1 n'y figure (non vérifié). Une v6e-1 coûte donc
au plus 2,70 USD/h à la demande : le budget de 5 USD couvre environ 1,8 h à la
demande ; le Spot est annoncé « significativement moins cher » sans chiffre.
Stockage et trafic en plus (non estimés). Recommandation : plafonner à 1 h de
VM, supprimer la VM à la fin, créer une alerte de budget.

Ordre des tests (pour la suite, rien n'est fait) :
1. `jax[tpu]` : int8 x int8 -> int32 contre numpy int64, cas aléatoire et pire
   cas (-128 partout), K = 512 et K = 4096.
2. float32 avec valeurs entières, `HIGHEST` et défaut, K <= 512 puis K plus grand.
3. TorchTPU : `torch.matmul` sur int8, `torch._int_mm`, float32 entier ; noter
   les erreurs exactes.
4. Débit (TOPs) avec `benchmark_matmul.py` adapté à int8 ; comparer à 1836 TOPs.
5. Serveur hôte UDP séparé ; mesurer aller-retour depuis RunuX.

## Sources

- S1 https://github.com/google-pytorch/torch_tpu
- S2 https://raw.githubusercontent.com/google-pytorch/torch_tpu/main/LICENSE
- S3 https://torchtpu.readthedocs.io/en/0.2.0/ (pages `get_started_on_a_vm`, `feature_set`, `numerical_precision`, `faq`)
- S4 https://docs.cloud.google.com/tpu/docs/pytorch-on-tpu
- S5 https://docs.cloud.google.com/tpu/docs/runtimes
- S6 https://github.com/google/aqt
- S7 https://docs.jax.dev/en/latest/_autosummary/jax.lax.dot.html (et `dot_general`, qui ne décrit pas `preferred_element_type`)
- S8 https://docs.cloud.google.com/tpu/docs/v6e
- S9 https://docs.cloud.google.com/tpu/docs/spot
- S10 https://cloud.google.com/tpu/pricing
- https://github.com/AI-Hypercomputer/tpu-recipes (et `/tree/main/microbenchmarks`)
- https://github.com/jax-ml/jax ; https://docs.jax.dev/en/latest/installation.html (`pip install "jax[tpu]"`)
- https://github.com/hermit-os/kernel ; https://github.com/hermit-os/hermit-rs
- https://github.com/asterinas/asterinas
- https://www.usenix.org/conference/osdi18/presentation/shan
- https://github.com/NVIDIA/open-gpu-kernel-modules (et `COPYING`)
- https://docs.kernel.org/driver-api/vfio.html ; https://docs.kernel.org/accel/introduction.html
- https://docs.mesa3d.org/drivers/venus.html ; https://gvisor.dev/docs/user_guide/gpu/
- https://github.com/RWTH-ACS/cricket ; https://en.wikipedia.org/wiki/RCUDA
- https://github.com/microsoft/demikernel ; https://github.com/smoltcp-rs/smoltcp
- https://github.com/linux-rdma/rdma-core ; https://docs.rs/virtio-drivers/latest/virtio_drivers/

Tentatives échouées : `www.rcuda.net` et `rcuda.webs.upv.es` (résolution DNS
impossible), `github.com/google/tpu-recipes` (404).

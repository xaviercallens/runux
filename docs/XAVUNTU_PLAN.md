# Xavuntu : intégrer RunuX et Ubuntu

> Remplacé par `ROADMAP.md` et les fichiers `docs/CHANTIER_*.md` ; gardé pour l'analyse et les sources.

Plan du 2026-12-20. Rien ici n'est implémenté au-delà de la section « Point de départ ».
Une phase est terminée quand ses vérifications passent, pas avant.

## Point de départ (mesuré)

| Résultat | Valeur |
|---|---|
| `busybox-static` d'Ubuntu, non modifié | 3 commandes sur 3 (`echo`, `uname -a`, calcul `sh`) |
| Appels encore refusés (`ENOSYS`), tolérés | `set_robust_list`, `rseq`, `prlimit64`, `getrandom`, `readlinkat`, `prctl`, `getcwd` |
| Même serveur UDP sur RunuX et Linux | 6 réponses identiques sur 6 |
| Autotests communs | 39 sur 39 sur les deux noyaux |
| Appel système (`getppid`) | 682 ns contre 222 ns (3,1 fois Linux) |
| `mmap` de fichier 64 Ko | 3,7 fois Linux |
| Aller-retour UDP depuis l'hôte | 991 µs contre 315 µs, non analysé |
| Contrôle de performance du tas (+5 %) | instable, avec ou sans le travail Ubuntu |
| Couverture de code avec le travail Ubuntu | 94,1 %, sous le seuil de 95 % |

Limites actuelles du code, toutes bloquantes avant un vrai Ubuntu : 8 tâches,
16 descripteurs par processus, 32 fichiers ouverts, fichiers de 64 Ko, tas noyau
de 1 Mo, 16 arguments, 1 Go de mémoire, processus sur un seul CPU, image noyau
sous 4 Mo.

## La décision à prendre d'abord : quel noyau pour Xavuntu ?

| Option | Pour | Contre |
|---|---|---|
| A. RunuX (notre noyau) | petit, entièrement compris, MIT | très loin d'un Ubuntu |
| B. [Asterinas](https://github.com/asterinas/asterinas) (Rust, MPL-2.0) | plus de 210 appels système, distribution [NixOS](https://asterinas.github.io/book/distro/index.html), version 0.19.0 d'octobre 2026 | pas de support Ubuntu trouvé, se dit expérimental |
| C. Noyau Linux d'Ubuntu + modules Rust | matériel et applications fonctionnent déjà | ce n'est pas un noyau nouveau |

**Proposition :** Xavuntu livré = C. RunuX = noyau de recherche, démarrable en VM.
Asterinas = référence de conception, évalué en phase 0 comme base possible.

[ruxis](https://github.com/ozkl/ruxis) (MIT) annonce un Ubuntu 24.04 complet avec
systemd. Dépôt d'un seul contributeur, créé en novembre 2026, 10 étoiles :
affirmation **non vérifiée**, à tester en phase 0.

## Phases, de la plus modeste à la plus ambitieuse

Chaque phase garde les vérifications des précédentes (non-régression).

### P0. Assainir et choisir
- Retirer ou remplacer les chiffres non mesurés de `xavuntu-AIRustLinux`.
- Mettre `scripts/ubuntu_busybox.sh` dans la boucle ; faire couvrir les nouveaux
  appels système ; rendre le contrôle du tas reproductible (plusieurs démarrages,
  médiane, CPU fixé) sans relever le seuil.
- Essayer Asterinas et ruxis en VM avec le même `busybox` et les mêmes autotests.

**Vérification :** boucle verte 3 fois de suite ; un tableau comparatif des trois
noyaux, avec les commandes pour le reproduire ; décision écrite.

### P1. Xavuntu 0.1 : Ubuntu qui sait démarrer RunuX
Image Ubuntu (noyau Linux par défaut) avec RunuX en entrée GRUB de démonstration.
- Réutilise : `ubuntu-base`, `grub-mkrescue`, nos scripts de démarrage.

**Vérification :** en VM, les deux entrées démarrent ; l'entrée Linux reste par
défaut ; la construction de l'image se refait depuis un clone propre.

### P2. Rust dans le noyau d'Ubuntu
Module « hello », puis un module qui partage du code `kcore` avec RunuX, puis un
paquet DKMS.
- Prérequis constaté ici : `CONFIG_RUST=y`, paquet `linux-lib-rust-$(uname -r)`.
- Réutilise : [rust-out-of-tree-module](https://github.com/Rust-for-Linux/rust-out-of-tree-module)
  comme modèle (GPL-2.0 : le module vit dans un dépôt ou dossier sous GPL).
- Risques : versions de `rustc`/`bindgen` liées au noyau ; Secure Boot refuse les
  modules non signés.

**Vérification :** chargement et déchargement 100 fois en VM sans trace dans
`dmesg` ; reconstruction après mise à jour du noyau.

### P3. Tout `busybox` sur RunuX
`ls`, `cat`, `cp`, pipelines, programmes enfants : `clone`/`vfork`, `stat`,
`getdents64`, `getcwd`, `dup2`, `sendfile`, signaux.
- Méthode : `strace` sur Linux pour lister les appels, puis implémenter (la liste
  obtenue ainsi a bien prédit le premier test).
- Réutilise : les structures de l'ABI de
  [linux-raw-sys](https://github.com/sunfishcode/linux-raw-sys) (licence à vérifier).

**Vérification :** un fichier de commandes exécuté sur les deux noyaux, sorties
identiques ; au moins 30 applets.

### P4. Une racine Ubuntu en lecture seule
Disque ext4 virtio, VFS minimal, limites de taille levées.
- Réutilise : [ext4-view-rs](https://github.com/nicholasbishop/ext4-view-rs)
  (Apache-2.0, lecture seule) ;
  [virtio-drivers](https://github.com/rcore-os/virtio-drivers) (MIT) à comparer à
  nos pilotes.

**Vérification :** la somme SHA-256 de chaque fichier de `ubuntu-base` lue par
RunuX est égale à celle lue par Linux.

### P5. Programmes Ubuntu dynamiques
`ld-linux`, `mmap` de fichier avec cache de pages et copie à l'écriture,
puis `/bin/true`, `dash`, les coreutils.
- Réutilise : [goblin](https://github.com/m4b/goblin) (MIT) pour l'ELF si utile ;
  Asterinas pour la conception du cache de pages (MPL-2.0 : un fichier copié reste
  sous MPL).

**Vérification :** 20 coreutils, sorties identiques à Linux ; aucune fuite de
pages après 1000 exécutions.

### P6. Threads et shell interactif
`futex`, `clone` à mémoire partagée, terminal, contrôle de tâches, processus sur
plusieurs CPU.

**Vérification :** tests pthread glibc ; `apt --version` et `python3 -c` passent ;
suite [libc-test](https://wiki.musl-libc.org/libc-test.html) avec le bilan publié.

### P7. Réseau et services
TCP, plusieurs sockets, `poll`/`epoll`, sockets Unix.
- Réutilise : [smoltcp](https://github.com/smoltcp-rs/smoltcp) (0BSD). Il n'a pas
  de contrôle de congestion (noté par l'article Asterinas) : ne pas comparer les
  débits à Linux sans le dire.

**Vérification :** un serveur HTTP répond au client hôte sur les deux noyaux ;
`dual_run.sh` l'interroge en parallèle.

### P8. Écriture disque et paquets
ext4 en écriture, permissions, utilisateurs, `dpkg`.
- Réutilise : [ext4_rs](https://github.com/yuoo655/ext4_rs) (MIT), à éprouver
  avant de lui confier des données ; [pjdfstest](https://github.com/pjd/pjdfstest).

**Vérification :** `dpkg -i` d'un paquet simple ; `e2fsck` propre après arrêt
brutal répété.

### P9. systemd
cgroups, espaces de noms, `netlink`, `/proc`, `/sys`, `udev`.

**Vérification :** `multi-user.target` atteint ; `systemctl is-system-running`
identique à Linux.

### P10. Bureau, matériel réel, GPU
Hors de portée prévisible avec RunuX. Passe par C (noyau Linux) ou par B.

## Vérification commune

| Outil | Rôle | Licence |
|---|---|---|
| Même binaire sur RunuX et Linux (`dual_run.sh`) | comportement identique | nôtre |
| Tests d'appels système de [gVisor](https://github.com/google/gvisor) | conformité, dès P3 | Apache-2.0 |
| [LTP](https://github.com/linux-test-project/ltp) | conformité large, dès P5 | GPL-2.0, exécuté seulement |
| [syzkaller](https://github.com/google/syzkaller) | robustesse, dès P6 | Apache-2.0 |
| Boucle existante | démarrage, couverture 95 %, performance | nôtre |

## Performance : objectif révisé

[Article Asterinas, USENIX ATC 2025](https://www.usenix.org/system/files/atc25-peng-yuke.pdf),
tableau 7, `mitigations=off`, i7-10700 sous QEMU, un cœur :

| LMbench | Linux 5.15 | Asterinas |
|---|---|---|
| `lat_syscall null` | 0,050 µs | 0,066 µs (1,3 fois) |
| `lat_syscall read` | 0,081 µs | 0,088 µs |
| `lat_syscall write` | 0,065 µs | 0,080 µs |
| `lat_mmap 4m` | 19,4 µs | 16,8 µs |

Leur moyenne sur la suite dépasse Linux, mais pas sur les appels système simples.
Pour RunuX : paliers 2,0 puis 1,5 puis 1,3 fois Linux sur `null`. « 10 % mieux que
Linux » sur cet appel n'est pas un objectif réaliste au vu de ces mesures.

## Règles de réutilisation

- RunuX est sous licence MIT avec exigence de citation.
- MIT, Apache-2.0, 0BSD : réutilisables avec leurs notices.
- MPL-2.0 : par fichier ; le fichier reste MPL.
- GPL (Linux, [rukernel](https://github.com/tamnd/rukernel), LTP) : aucun code
  copié dans RunuX.
- Préférer une dépendance Cargo à une copie ; fixer la version ; compter le code
  `unsafe` ajouté.

## Ordre proposé

P0, puis P1 et P2 en parallèle (livrables visibles), puis P3, P4, P5. Revoir la
décision de noyau à la fin de P0 et de P5.

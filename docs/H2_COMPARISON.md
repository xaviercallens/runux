# H2 : Robertson sur RunuX, Asterinas (OSTD) et Hermit

Mesuré le 2026-12-20. Une seule machine (i7-4930MX, 8 CPU logiques, KVM,
QEMU 10.2.1), **chargée par d'autres travaux** (charge 4 à 8) : les écarts de
moins de 30 % ne veulent rien dire ici.

Légende : **M** mesuré ; **D** lu dans la documentation ou le code source (lien) ;
**NT** non essayé.

## Versions

| Élément | Version |
|---|---|
| rusty-SUNDIALS | `122b6e8` (clone ; l'arbre de travail n'a pas été utilisé). `Cargo.lock` n'est pas suivi par git : régénéré |
| RunuX | `e7b5ccf` |
| Asterinas | [`5fecf53`](https://github.com/asterinas/asterinas/tree/5fecf539bc4a31c748806040c4e38908524055e3), OSDK 0.19.0, `nightly-2026-11-16`, [vDSO `8af5717`](https://github.com/asterinas/linux_vdso) |
| Hermit | [kernel `d18d38b`](https://github.com/hermit-os/kernel/tree/d18d38b361d4e1fe32291f66b4097df6170db8ea), `nightly-2026-12-01`, [loader 0.5.8](https://github.com/hermit-os/loader/releases/tag/v0.5.8) (binaire publié), [uhyve](https://github.com/hermit-os/uhyve) 0.10.1 |
| Linux de référence | noyau Ubuntu générique `7.0.0-44` en VM, même binaire statique que RunuX et Asterinas |

« Asterinas » désigne ici **le noyau Asterinas complet**, bâti sur OSTD, qui lance
le binaire Linux tel quel. Une application écrite directement sur OSTD n'a **pas**
été essayée.

## Résultat numérique

| | Linux (VM) | RunuX | Asterinas | Hermit |
|---|---|---|---|---|
| Robertson s'exécute | M oui | M oui | M oui | M oui (QEMU et uhyve) |
| Binaire Linux non modifié | M oui | M oui | M oui | M non : recompilation |
| Sortie (hors temps) comparée au Linux de l'hôte | M identique | M identique (5 sur 5) | M identique | M **différente** à partir de t = 4e6 |
| Pas / évaluations du second membre | M 903 / 2536 | M 903 / 2536 | M 903 / 2536 | M 880 / 2494 |
| Conservation < 1e-12 | M oui | M oui | M oui | M oui |

La différence de Hermit sur `y1` à t = 4e10 est de 4,5e-9 (5,212e-8 contre
5,658e-8), sous `atol = 1e-8`. Le compilateur n'est pas en cause : le même
`nightly-2026-12-01` pour Linux donne 903 pas. La bibliothèque mathématique est
une hypothèse **non vérifiée**.

## Temps de calcul

Variante silencieuse : la même résolution répétée 1000 fois, sans écriture pendant
la mesure. Médiane, horloge de l'invité.

| | Linux (VM) | RunuX | Asterinas | Hermit QEMU | Hermit uhyve |
|---|---|---|---|---|---|
| 1000 résolutions, session 1 (ms) | M 1336 | M 1288 | NT (voir note) | M 3296 | M 3453 |
| 1000 résolutions, session 2 (ms) | M 1504 | NT | M 1327 | NT | NT |
| Répétitions | 5 + 5 | 15 (5 démarrages) | 5 | 5 | 5 |

- Linux, RunuX et Asterinas ne se distinguent pas avec ce bruit.
- Hermit est environ **2,5 fois plus lent** sur ce calcul. Cause non analysée.
- Note : en session 1, Asterinas a été lancé avec SeaBIOS et a paniqué au
  démarrage (défaut de page, 5 sur 5). Il démarre avec OVMF (UEFI).

Le « Wall time » affiché par l'exemple d'origine mesure surtout la **console** :
les lignes du tableau de résultats sont écrites pendant la mesure. Médianes de 5
(M) : Linux VM 45 ms, RunuX 40 ms, Asterinas 41 ms, Hermit QEMU 38 ms, Hermit
uhyve 3 ms (Linux sur l'hôte, sortie dans un fichier : 1 ms, une mesure). Les
43 ms de RunuX notés en H0 ne sont donc pas un retard propre à RunuX.

## Démarrage, mémoire, taille

| | Linux (VM) | RunuX | Asterinas | Hermit QEMU | Hermit uhyve |
|---|---|---|---|---|---|
| Lancement → première ligne du programme | M 2,09 s | NT (la suite de tests passe avant) | M 3,4 s | M 0,51 s | NT |
| Lancement → fin de la VM | M 2,34 s | NT | M 3,7 s | M 0,59 s | M 0,05 s |
| Chemin de démarrage | `-kernel` | GRUB, SeaBIOS | GRUB, OVMF | `-kernel` + loader | direct |
| Plus petite mémoire essayée qui réussit | M 96 Mio | M 128 Mio (défaut ; moins : NT) | M 192 Mio | M 16 Mio (plancher de l'essai) | M 16 Mio (plancher) |
| Image noyau (octets) | M 17 357 192 (`vmlinuz` compressé) | M 757 168 (noyau de test) | M 8 575 464 (ELF) | M 134 792 (loader) + 862 368 (noyau et application) | M 862 368 |

Les démarrages ne sont **pas à armes égales** : micrologiciel et GRUB comptent
pour Asterinas, et le Linux mesuré est un noyau générique, pas un noyau réduit.
Paliers de mémoire : 512, 256, 192, 128, 96, 64, 48, 32, 24, 16 Mio, un essai
chacun.

## Code et fonctions

| | RunuX | Asterinas | Hermit |
|---|---|---|---|
| Lignes changées pour cet essai | M 0 | M 0 | M 9 ajoutées, 1 retirée (3 dans l'exemple, le reste dans `Cargo.toml`) |
| Lignes avec le mot `unsafe` / lignes Rust | M 246 / 15 229 (`kernel/`, `crates/`) | M 1438 / 55 778 (`ostd/`) ; 0 / 213 848 (`kernel/`) | M 848 / 43 768 (`src/`) |
| Licence | MIT avec citation | D [MPL-2.0](https://github.com/asterinas/asterinas) | D [MIT ou Apache-2.0](https://github.com/hermit-os/kernel) |
| Plusieurs CPU | autotest C47 sur 2 CPU ; programme utilisateur : NT | D [meilleure montée en charge mémoire annoncée](https://github.com/asterinas/asterinas) ; NT | D [fonction `smp`](https://github.com/hermit-os/kernel/blob/main/Cargo.toml) ; NT |
| Réseau | UDP (dépôt) | NT | D [exemples virtio-net](https://github.com/hermit-os/kernel) ; NT |
| Architectures | x86_64 | D [x86-64 ; ARM64, RISC-V et autres à des niveaux inférieurs](https://github.com/asterinas/asterinas) | D [x86_64, aarch64, riscv64](https://github.com/hermit-os/kernel) |
| Appels Linux | sous-ensemble | D [plus de 240](https://github.com/asterinas/asterinas) | sans objet (unikernel) |

Le comptage `unsafe` est un `grep` de lignes, commentaires `//` exclus, sur les
dossiers cités : il ne compte ni les dépendances ni le code réellement lié.

## Décision recommandée

**R3 : essayer Hermit comme base des calculs (H3 à H6), sous condition. Ne rien
porter sur OSTD maintenant.** La décision reste à prendre par le propriétaire.

- Ce que le chantier veut démontrer est le démarrage, l'isolement et la petite
  taille. Hermit y est nettement devant (0,05 s avec uhyve, 16 Mio), avec une
  licence compatible.
- **Condition, avant H3** : expliquer le facteur 2,5 sur le calcul et la sortie
  différente. Critère proposé, à fixer avant de mesurer : au plus 1,2 fois le
  temps de Linux, même binaire de calcul comparé sur une machine au repos. Si ce
  n'est pas atteint, rester sur RunuX pour H3 et H4 : le balayage de paramètres
  n'a besoin ni de SMP ni de TCP, et RunuX calcule ici comme Linux.
- RunuX reste le noyau de recherche et de preuve.
- Asterinas lance le binaire sans modification, mais c'est un noyau généraliste :
  le plus lourd à démarrer ici. R2 (services RunuX sur OSTD) reviendrait à
  réécrire avant d'avoir un besoin mesuré ; R1 (copier des morceaux) n'apporte
  rien à cet exemple.
- Prix de R3 : plus de binaire Linux tel quel ; l'application est recompilée et
  liée au noyau, ce qui compte pour X7 et X8 (compagnon et attestation).

## Reproduire

Tout se fait sans `sudo`, dans un dossier hors du dépôt, avec `RUSTUP_HOME` et
`CARGO_HOME` séparés. Chaque QEMU ou uhyve est lancé sous
`flock /mnt/data/xdev-cache/tmp/qemu.lock`, épinglé avec `taskset -c 2`
(RunuX : `-c 2,3`, 2 CPU). Les scripts de mesure sont restés hors du dépôt.

- RunuX : `QEMU_EXTRA_ARGS="-enable-kvm -cpu host" scripts/h0_sundials.sh CLONE`.
  Sans KVM, le délai de 90 s du test de démarrage a expiré avant l'exemple.
- Linux en VM : `-kernel vmlinuz -initrd initramfs.cpio -append
  "console=ttyS0 quiet panic=-1 rdinit=/init"`, `/init` étant le binaire.
  Le noyau vient de `apt-get download`, extrait avec `dpkg-deb -x`.
- Asterinas : `OSDK_LOCAL_DEV=1 cargo install --path osdk`, puis
  `VDSO_LIBRARY_DIR=… cargo osdk build --release --initramfs=initramfs.cpio
  --kcmd-args=console=ttyS0 --kcmd-args=earlycon --kcmd-args=loglevel=error` ;
  lancer l'ISO avec `-machine q35,kernel-irqchip=split -bios OVMF.fd`.
- Hermit : dans `examples/robertson.rs`, ajouter
  `#[cfg(target_os = "hermit")] use hermit as _;` ; dans `examples/Cargo.toml`,
  dépendance `hermit` (chemin `crates/hermit`, `features = ["loader"]`, ou
  `["uhyve", "acpi"]`) pour cette cible et `tokio` pour les autres (`socket2` ne
  compile pas pour Hermit). Puis
  `cargo build -Zbuild-std=std,panic_abort --target x86_64-unknown-hermit
  --release -p examples --example robertson`. Lancer avec
  `-kernel hermit-loader-x86_64-multiboot -initrd robertson -device
  isa-debug-exit,iobase=0xf4,iosize=0x04`, ou `uhyve robertson`.

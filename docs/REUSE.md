# Dépôts réutilisables pour RunuX

Vérifié le 2026-12-20 (licence, dernière activité sur GitHub). RunuX est sous
`GPL-2.0-only`, comme Linux.

## Règles

- Dépendance Cargo à version fixée plutôt que copie ; `cargo-deny` refuse toute
  licence hors liste (voir `deny.toml`).
- Compatibles : GPL-2.0, MIT, BSD, 0BSD, ISC, Zlib, Unicode.
- Double licence « MIT OR Apache-2.0 » : prendre la branche MIT.
- **Incompatibles** : Apache-2.0 seul, GPL-3.0 seul, AGPL-3.0.
- MPL-2.0 (Asterinas) : compatible sauf mention « Incompatible With Secondary
  Licenses » ; les fichiers MPL gardent leur en-tête.
- Code Linux (`GPL-2.0`) : réutilisable ; noter le fichier et le commit d'origine
  et garder les notices de droits d'auteur.
- Chaque ajout : compter le code `unsafe` et vérifier qu'il compile en `no_std`.

## Par besoin

| Besoin | Dépôt | Licence | Remarque |
|---|---|---|---|
| TCP/IP | [smoltcp](https://github.com/smoltcp-rs/smoltcp) | 0BSD | v0.14 ; Reno ou Cubic en option : activer l'un pour comparer à Linux |
| Pilotes virtio | [virtio-drivers](https://github.com/rcore-os/virtio-drivers) | MIT | blk, net, console, rng, socket, 9P : à comparer à nos pilotes avant remplacement |
| Lire ext4 | [ext4-view-rs](https://github.com/nicholasbishop/ext4-view-rs) | Apache-2.0 | lecture seule, `no_std` + `alloc` |
| Écrire ext4 | [ext4_rs](https://github.com/yuoo655/ext4_rs) | MIT | petit projet : tester avant d'y confier des données |
| FAT (échange, EFI) | [rust-fatfs](https://github.com/rafalh/rust-fatfs) | MIT | |
| Initramfs simple | [tar-no-std](https://github.com/phip1611/tar-no-std) | MIT | lire une archive tar en mémoire : programmes et données du calcul HPC |
| Allocateur tas | [talc](https://github.com/SFBdragon/talc) | MIT | à mesurer contre notre contrôle `heap_8alloc_8free` |
| Allocateur pages | [buddy_system_allocator](https://github.com/rcore-os/buddy_system_allocator) | MIT | |
| x86_64 (tables, registres) | [x86_64](https://github.com/rust-osdev/x86_64) | Apache-2.0 | |
| ACPI | [acpi](https://github.com/rust-osdev/acpi) | Apache-2.0 | tables MADT, HPET pour SMP |
| APIC | [x2apic-rs](https://github.com/kwzhao/x2apic-rs) | Apache-2.0 | petit ; `rust-osdev/apic` est abandonné |
| Série | [uart_16550](https://github.com/rust-osdev/uart_16550) | Apache-2.0 | |
| PCI | [pci_types](https://github.com/rust-osdev/pci_types) | Apache-2.0 | |
| ELF | [object](https://github.com/gimli-rs/object), [goblin](https://github.com/m4b/goblin), [xmas-elf](https://github.com/nrc/xmas-elf) | Apache/MIT | `object` le plus actif |
| Constantes ABI Linux | [linux-raw-sys](https://github.com/sunfishcode/linux-raw-sys) | Apache-2.0 / MIT | générées depuis les en-têtes Linux : évite les erreurs de numéros et de structures |
| Sérialisation des tâches HPC | [postcard](https://github.com/jamesmunns/postcard) | Apache-2.0 / MIT | `no_std`, pour le protocole coordinateur–VM |
| Hachage, signature (attestation N3) | [RustCrypto/hashes](https://github.com/RustCrypto/hashes), [curve25519-dalek](https://github.com/dalek-cryptography/curve25519-dalek) | Apache-2.0 / MIT (par crate) | SHA-256, Ed25519 ; pas de cryptographie maison |
| Libc pour programmes | [relibc](https://github.com/redox-os/relibc) | MIT | sinon musl (MIT) pour les binaires statiques |

## Pour s'inspirer de la conception (lecture, pas copie)

| Dépôt | Licence | Pour |
|---|---|---|
| [Asterinas](https://github.com/asterinas/asterinas) | MPL-2.0 | appels système Linux, cache de pages |
| [Theseus](https://github.com/theseus-os/Theseus) | MIT | copiable, mais inactif depuis 2024 |
| [ArceOS](https://github.com/arceos-org/arceos) | Apache-2.0 / GPL-3.0 / Mulan | modules d'unikernel ; prendre la branche Apache-2.0 |
| [Hermit](https://github.com/hermit-os/kernel) et [uhyve](https://github.com/hermit-os/uhyve) | MIT / Apache-2.0 | unikernel HPC, hyperviseur minimal |
| [Firecracker](https://github.com/firecracker-microvm/firecracker) | Apache-2.0 | lancer des micro-VM depuis Xavuntu (chantier 1, X7 ; chantier 2, H3) |
| [gVisor](https://github.com/google/gvisor) | Apache-2.0 | ses tests d'appels système, à exécuter sur les deux noyaux |

## Outils de vérification et de test

| Outil | Licence | Usage |
|---|---|---|
| [Aeneas](https://github.com/AeneasVerif/aeneas) + [Charon](https://github.com/AeneasVerif/charon) | Apache-2.0 | Rust sûr vers Lean 4 (niveau N2) |
| [hax](https://github.com/cryspen/hax) | Apache-2.0 | alternative à Aeneas |
| [Kani](https://github.com/model-checking/kani) | Apache-2.0 | vérification bornée, y compris du code `unsafe` |
| [Miri](https://github.com/rust-lang/miri) | Apache-2.0 / MIT | comportements indéfinis dans les tests de `kcore` |
| [loom](https://github.com/tokio-rs/loom) | MIT | entrelacements des verrous SMP |
| [proptest](https://github.com/proptest-rs/proptest), [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) | Apache-2.0 / MIT | parseurs ELF, UDP, ext4 |
| [cargo-deny](https://github.com/EmbarkStudios/cargo-deny), [cargo-vet](https://github.com/mozilla/cargo-vet) | Apache-2.0 / MIT | licences, audit des dépendances |
| [syzkaller](https://github.com/google/syzkaller) | Apache-2.0 | robustesse des appels système, plus tard |
| LTP | GPL-2.0 | exécuté comme test, jamais copié |

## À éviter

- `spin-rs` : archivé. Utiliser nos verrous ou `spin` côté crates.io après vérification de la maintenance.
- `rust-lang/libm` : archivé, intégré à `compiler-builtins`.
- `rcore-os/rCore` : inactif depuis 2023.

## Premiers essais proposés

1. `cargo-deny` dans la CI (aucun risque, protège les licences).
2. `linux-raw-sys` pour les constantes de `kcore::linux`.
3. `talc` mesuré contre notre allocateur sur le contrôle `heap_8alloc_8free`.
4. `tar-no-std` pour livrer l'exemple rusty-SUNDIALS à RunuX (chantier 2, H0).

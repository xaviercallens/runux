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
- rusty-SUNDIALS (`70c1d1c`, mesuré le 2026-12-20 avec `scripts/proof_debt.py`,
  hors commentaires) : 74 fichiers Lean, 17 `sorry`, 0 `admit`, 33 `axiom`.
  Son README doit dire qu'il n'est pas vérifié formellement.

## Phases et étapes

| Phase | # | Livrable | Code réutilisé | Vérification |
|---|---|---|---|---|
| Φ0 Assainir | X0 | inventaire des preuves des deux dépôts ; README au vrai niveau | — | script qui compte `sorry`/axiomes en CI, ne peut que baisser |
| Φ0 | X1 | N0 sur RunuX | [cargo-deny](https://github.com/EmbarkStudios/cargo-deny), `SOURCE_DATE_EPOCH` | deux builds depuis deux clones : mêmes empreintes |
| Φ1 Preuves du code | X2 | Aeneas sur `udp::checksum` | [Aeneas](https://github.com/AeneasVerif/aeneas), [Charon](https://github.com/AeneasVerif/charon) | traduction générée en CI, un théorème prouvé |
| Φ1 | X3 | N2 sur 3 modules `kcore` (ABI, ELF, UDP) | idem ; [Kani](https://github.com/model-checking/kani) pour le code `unsafe` voisin | `lake build --wfail`, `#print axioms` publié |
| Φ2 Modules Rust Ubuntu | X4 | module « hello », puis module partageant du code `kcore`, en VM | [rust-out-of-tree-module](https://github.com/Rust-for-Linux/rust-out-of-tree-module) (GPL, dossier séparé) ; `linux-lib-rust` | 100 chargements sans message dans `dmesg` |
| Φ2 | X5 | paquet DKMS | `dkms` d'Ubuntu | reconstruction après mise à jour du noyau |
| Φ3 Solveur certifié | X6 | N1/N2 sur une brique de rusty-SUNDIALS (`nvector` série ou contrôle de pas) | Aeneas ; [SocrateAI-Lean-Lib](https://github.com/xaviercallens/SocrateAI-Lean-Lib) si ses théorèmes s'appliquent | 0 `sorry` dans le périmètre ; les flottants sont à évaluer en essai |
| Φ4 Compagnon | X7 | Xavuntu lance la micro-VM RunuX, lui envoie un problème ODE, reçoit la solution | [Firecracker](https://github.com/firecracker-microvm/firecracker) ou QEMU ; virtio-vsock ([virtio-drivers](https://github.com/rcore-os/virtio-drivers)) ; [postcard](https://github.com/jamesmunns/postcard) | même résultat que sur Linux, à la tolérance fixée |
| Φ4 | X8 | N3 : manifeste d'attestation vérifié avant lancement | [RustCrypto](https://github.com/RustCrypto/hashes) SHA-256, [ed25519-dalek](https://github.com/dalek-cryptography/curve25519-dalek) | une image altérée d'un octet est refusée |

X2 est le point de décision : si Aeneas ne traduit pas le code utile, on reste en
N1 avec des tests différentiels, et on le dit.

Ordre : X0, X1, X2, puis X4 en parallèle de X3.

## Hors périmètre

Bureau, `systemd` sur RunuX, pilotes GPU, certification réglementaire.

## X5 : paquet DKMS (`packaging/xavuntu/`)

`packaging/xavuntu/build.sh OUTDIR` construit `runux-xavuntu_0.1.0_all.deb` avec
`dpkg-deb --root-owner-group` (sans root, sans fakeroot). Contenu : `/usr/bin/runux-companion`
(`scripts/xavuntu/companion.py`), les sources du module `modules/ubuntu_hello` et un
`dkms.conf` sous `/usr/src/runux-hello-0.1.0/`. `postinst` lance `dkms add` puis
`dkms autoinstall` ; `prerm` lance `dkms remove`. La liste des fichiers installés est
vérifiée par `packaging/xavuntu/test_package.py` (CI).

**Non testé :** installation dans un vrai noyau, compilation DKMS réelle (ni `dkms`,
ni fakeroot, ni lintian sur cet hôte, noyau sans en-têtes Rust vérifiés), chargement
du module, signature Secure Boot, `dpkg-buildpackage` (arbre `debian/` source non fourni :
paquet binaire construit directement). Seule la structure du paquet est testée.

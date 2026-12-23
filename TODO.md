# À faire

Mise à jour : 2026-12-20. Ordre : vague par vague (voir [`ROADMAP.md`](ROADMAP.md)).
Chaque ligne dit quand elle est faite. Prendre une tâche : ouvrir une issue avec
son identifiant.

## Vague 1 : assainir

### Boucle (L0)
- [x] Ajouter `scripts/ubuntu_busybox.sh` à `scripts/loop/kernel_loop.sh` — fait quand la boucle l'exécute et échoue s'il échoue.
- [ ] Tests démarrés pour `brk`, `mprotect`, `writev`, `uname`, `arch_prctl` et le module de démarrage — fait quand la couverture repasse à 95 % ou plus.
- [x] Contrôle du tas : médiane de 5 démarrages, CPU fixé (`scripts/bench/perf_gate.sh`) — 3 contrôles de suite donnent le même verdict ; seuil de 5 % inchangé.
- [ ] `heap_8alloc_8free` reste au-dessus du seuil (+5,8 %, +6,0 %, +6,0 % sur KVM local) — fait quand le contrôle passe.
- [ ] Essayer [talc](https://github.com/SFBdragon/talc) contre l'allocateur actuel — fait quand le tableau de `perf.py` est publié pour les deux.
- [x] Ajouter `cargo-deny` à la CI avec la liste de licences de `docs/REUSE.md` — fait quand une dépendance GPL fait échouer la CI dans un essai.

### Preuves honnêtes (X0)
- [ ] Script qui compte `sorry`, `admit` et `axiom` dans RunuX et rusty-SUNDIALS — fait quand il tourne en CI et échoue si un compte augmente.
- [ ] README de rusty-SUNDIALS : remplacer « formally verified » par le vrai état (mesuré le 2026-12-20 sur `70c1d1c` : 17 `sorry`, 33 `axiom` dans le code) — fait quand la PR est fusionnée.

### Build reproductible (X1)
- [ ] Deux builds du noyau depuis deux clones — fait quand les empreintes SHA-256 sont égales, vérifié en CI.

### Inventaire GPU (G0)
- [ ] Rapport sur `iommu_vtd`, `gpu_memory`, `gpu_scheduler`, `GpuCompute.lean` du mini-kernel : lignes, `unsafe`, tests, `sorry` — fait quand le rapport est généré par un script.
- [ ] Retirer de xavuntu-AIRustLinux les latences écrites en dur (`xavuntu_getpid_us = 0.085`, TPU 185 ns, parité 1.0) — fait quand la PR est fusionnée.
- [ ] Avant chaque push : relire le diff pour tout élément non public (code, description, mesures, noms de machines) — fait quand la revue est notée dans la PR.

## Vague 2 : premiers calculs

- [x] H0 : compiler l'exemple Robertson en statique musl et le lancer sur RunuX — fait quand la sortie est égale à celle de Linux.
- [x] H1 : corriger les appels inconnus relevés par H0 — fait quand le journal n'en contient aucun.
- [ ] G1 : `llama2.c` statique avec stories15M sur RunuX — fait quand les jetons sont identiques à Linux avec la même graine, jetons/s publiés.
- [ ] X2 : Aeneas sur `kcore::udp::checksum` — fait quand un théorème sur la traduction passe `lake build --wfail` en CI.
- [x] X4 : module Rust « hello » chargé dans une VM avec le noyau Ubuntu 26.04 (initramfs busybox, sans userland Ubuntu) — fait quand 100 chargements ne laissent ni WARNING, ni oops, ni BUG dans `dmesg` (`scripts/x4_module.sh`).

## Vague 3 : décisions

- [ ] H2 : même exemple sur `OSTD` et sur Hermit — fait quand le tableau comparatif et la décision sont écrits.
- [ ] X3 : niveau N2 sur les modules ABI, ELF et UDP de `kcore`.
- [ ] G2 : produit matriciel INT8 et attention entière dans `kcore` — fait quand le résultat est égal bit à bit à la référence.
- [ ] G3 : preuves Aeneas de G2 — fait quand 0 `sorry` et axiomes standard seulement.

## Vague 4 : assembler

- [ ] H3, H4 : balayage distribué, puis reprise après panne.
- [ ] X7, X8 : compagnon ODE lancé par Xavuntu, puis attestation.
- [ ] G4 : déport vsock vers GPU, puis TPU (TPU payante : accord explicite avant chaque lancement). TPU faite par UDP vers un serveur hôte (#27 à #32, voir `docs/TPU_SESSION.md`) ; reste le GPU et le transport vsock.
- [ ] X5 : paquet DKMS.

## Vague 5 : étendre

- [ ] H5, H6 : SMP dans une VM, puis démonstration edge.
- [ ] X6 : une brique de rusty-SUNDIALS prouvée.
- [ ] G5, G6 : virtio-gpu, puis isolation IOMMU prouvée.

## Déjà fait

- [x] Pile UDP et test client sur deux VM (6 sur 6).
- [x] Ubuntu `busybox-static` non modifié sur RunuX (3 sur 3).
- [x] Plans, sources et règles de réutilisation (`docs/`).

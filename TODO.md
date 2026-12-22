# À faire

Mise à jour : 2026-12-22. Ordre : vague par vague (voir [`ROADMAP.md`](ROADMAP.md)).
Chaque case cochée cite la pull request fusionnée dans `main` qui la justifie
(`#N` : ce dépôt ; `SUNDIALS#N` : dépôt rusty-SUNDIALS). Une case sans référence
n'est pas faite. État chiffré par chantier : [`docs/STATUS_2026-12.md`](docs/STATUS_2026-12.md).
Prendre une tâche : ouvrir une issue avec son identifiant.

## Limites connues (état au 2026-12-22)

- Les flottants sont opaques dans Aeneas : aucune norme de vecteur ni fonction de pas de rusty-SUNDIALS n'est prouvable pour l'instant ; seule une brique entière l'est (X6).
- Le paquet `.deb` est construit et ses fichiers testés ; le build DKMS, l'installation dans un vrai noyau et la signature Secure Boot ne sont pas testés (X5).
- Il n'y a pas d'ordonnanceur multi-CPU : les processeurs secondaires démarrent et exécutent un travail confié par le CPU 0, mais seul l'allocateur de frames est verrouillé (H5, H6a, `docs/SMP.md`).
- Aucun calcul GPU ni TPU : le déport INT8 va vers un serveur CPU de l'hôte, et il est plus lent que le calcul local (G4) ; virtio-gpu ne fait que de l'affichage 2D (G5, G6a).
- Pas d'attestation distante, pas de TPM (X8, `docs/XAVUNTU_ATTESTATION.md`).

## Vague 1 : assainir

### Boucle (L0)
- [x] Ajouter `scripts/ubuntu_busybox.sh` à `scripts/loop/kernel_loop.sh` — fait quand la boucle l'exécute et échoue s'il échoue. (#7)
- [ ] Tests démarrés pour `brk`, `mprotect`, `writev`, `uname`, `arch_prctl` et le module de démarrage — fait quand la couverture repasse à 95 % ou plus.
- [x] Contrôle du tas : médiane de 5 démarrages, CPU fixé (`scripts/bench/perf_gate.sh`) — 3 contrôles de suite donnent le même verdict ; seuil de 5 % inchangé. (#7)
- [ ] `heap_8alloc_8free` reste au-dessus du seuil (+5,8 %, +6,0 %, +6,0 % sur KVM local) — fait quand le contrôle passe.
- [x] Essayer [talc](https://github.com/SFBdragon/talc) contre l'allocateur actuel — fait quand le tableau de `perf.py` est publié pour les deux : talc n'est pas adopté (+273 % sur `heap_8alloc_8free`, contre +6,0 %). (#13)
- [x] Ajouter `cargo-deny` à la CI avec la liste de licences de `docs/REUSE.md` — fait quand une dépendance GPL fait échouer la CI dans un essai. (#7)

### Preuves honnêtes (X0)
- [x] Script qui compte `sorry`, `admit` et `axiom` dans RunuX et rusty-SUNDIALS — fait quand il tourne en CI et échoue si un compte augmente. (#8 pour RunuX : 0 `sorry`, 0 `admit`, 0 `axiom` sur 12 fichiers, échec en CI si un compte monte ; SUNDIALS#98 ajoute le script de comptage de rusty-SUNDIALS : 17 `sorry`, 33 `axiom` ; son exécution en CI n'a pas été vérifiée ici)
- [x] README de rusty-SUNDIALS : remplacer « formally verified » par le vrai état (mesuré le 2026-12-20 sur `70c1d1c` : 17 `sorry`, 33 `axiom` dans le code) — fait quand la PR est fusionnée. (SUNDIALS#98, SUNDIALS#99)

### Build reproductible (X1)
- [x] Deux builds du noyau depuis deux clones — fait quand les empreintes SHA-256 sont égales, vérifié en CI. (#9 ; limite : avec le wrapper rustc du script, pas un `cargo build` ordinaire)

### Inventaire GPU (G0)
- [x] Rapport sur `iommu_vtd`, `gpu_memory`, `gpu_scheduler`, `GpuCompute.lean` du mini-kernel : lignes, `unsafe`, tests, `sorry` — fait quand le rapport est généré par un script. (#15 ; les tests sont comptés, pas exécutés)
- [ ] Retirer de xavuntu-AIRustLinux les latences écrites en dur (`xavuntu_getpid_us = 0.085`, TPU 185 ns, parité 1.0) — fait quand la PR est fusionnée.
- [ ] Avant chaque push : relire le diff pour tout élément non public (code, description, mesures, noms de machines) — fait quand la revue est notée dans la PR.

## Vague 2 : premiers calculs

- [x] H0 : compiler l'exemple Robertson en statique musl et le lancer sur RunuX — fait quand la sortie est égale à celle de Linux. (#6)
- [x] H1 : corriger les appels inconnus relevés par H0 — fait quand le journal n'en contient aucun. (#6)
- [x] G1 : `llama2.c` statique avec stories15M sur RunuX — fait quand les jetons sont identiques à Linux avec la même graine, jetons/s publiés. (#12 pour stories260K, #14 pour stories15M ; texte identique sur 5 sur 5 ; les jetons/s publiés ne montrent aucun avantage de RunuX : console série comprise, hôte chargé)
- [x] X2 : Aeneas sur `kcore::udp::checksum` — fait quand un théorème sur la traduction passe `lake build --wfail` en CI. (#10)
- [x] X4 : module Rust « hello » chargé dans une VM avec le noyau Ubuntu 26.04 (initramfs busybox, sans userland Ubuntu) — fait quand 100 chargements ne laissent ni WARNING, ni oops, ni BUG dans `dmesg` (`scripts/x4_module.sh`). (#11 ; module non signé, sans BTF)

## Vague 3 : décisions

- [x] H2 : même exemple sur `OSTD` et sur Hermit — fait quand le tableau comparatif et la décision sont écrits. (#16 ; recommandation : ne pas porter sur OSTD maintenant ; la décision finale reste à l'auteur)
- [x] X3 : niveau N2 sur les modules ABI, ELF et UDP de `kcore`. (#17 : 63 théorèmes, axiomes standard seulement ; non couverts : `build_stack`, `Files<T,N>`, plusieurs méthodes de `SigState`, l'aller-retour `parse(build)`)
- [x] G2 : produit matriciel INT8 et attention entière dans `kcore` — fait quand le résultat est égal bit à bit à la référence. (#18 ; sans SIMD AVX2, sans comparaison de jetons/s avec G1)
- [x] G3 : preuves Aeneas de G2 — fait quand 0 `sorry` et axiomes standard seulement. (#18 : `matmul_i8` correct et sans panique ; `attention_i8` sans panique seulement)
- [ ] G3b : valeurs de sortie d'`attention_i8` prouvées (aujourd'hui vérifiées par des tests hôte seulement).

## Vague 4 : assembler

- [x] H3 : balayage distribué sur 1, 2 et 4 VM, identique bit à bit à Linux. (#22)
- [x] H4 : reprise après panne (VM morte réaffectée, coordinateur relancé sur son point de contrôle). (#23)
- [x] X7 : compagnon ODE lancé par Xavuntu (`scripts/xavuntu/companion.py`). (#23)
- [x] X8 : refus d'une image dont l'empreinte diffère de la liste du build reproductible. (#23 ; ni attestation distante ni TPM)
- [ ] X9 : démonstration reproductible en une commande (`scripts/xavuntu/demo.sh`) — fait quand elle réussit 3 fois sur 3 et échoue sur la moindre différence. Réussie 3 fois sur 3 dans cette branche ; à cocher à la fusion, avec le numéro de PR.
- [x] G4 (déport INT8 par UDP vers un serveur CPU de l'hôte) — fait quand le résultat est bit-exact : 10 sur 10 démarrages. (#23 ; plus lent que le calcul local : 2,7 ms contre 0,28 ms pour 64×64×64)
- [ ] G4b : déport vers un vrai GPU, puis une TPU (TPU payante : accord explicite avant chaque lancement).
- [x] X5 (paquet `.deb` du compagnon et du module, test des fichiers installés en CI). (#24)
- [ ] X5b : build DKMS testé dans un vrai noyau, installation, signature Secure Boot — aucun de ces trois points n'a été testé.

## Vague 5 : étendre

- [x] H5 : processeurs secondaires démarrés dans une VM (MADT, TSS et minuterie APIC propres), puis un calcul INT8 exécuté par un processeur secondaire pour le CPU 0. (#23 pour le démarrage, #24 pour le calcul : 69,4 ms contre 137,3 ms en série sous KVM, ×1,98)
- [ ] H5c : ordonnanceur multi-CPU (aujourd'hui l'ordonnanceur reste sur le CPU 0 ; seul l'allocateur de frames est verrouillé, le tas et les autres globaux de `docs/SMP.md` ne le sont pas).
- [x] H6a : allocateur de frames à verrou à tickets, test de charge sur chaque CPU (10 sur 10 démarrages KVM à `-smp 2` et `-smp 4`). (#25)
- [ ] H6 : démonstration edge.
- [ ] X6 : une brique de rusty-SUNDIALS prouvée. Partiel : `suni_power_i` prouvée par Aeneas (4 théorèmes, 0 `sorry`, axiomes standard). (SUNDIALS#100) Reste : tout ce qui touche aux flottants, bloqué dans Aeneas.
- [x] G5 : découverte d'un virtio-gpu et `GET_DISPLAY_INFO`. (#24)
- [x] G6a : chemin 2D de virtio-gpu vérifié par une capture d'écran côté hôte (3 démarrages, hachages égaux). (#25)
- [ ] G6 : isolation IOMMU prouvée.

## Déjà fait

- [x] Pile UDP et test client sur deux VM (6 sur 6). (#4, #5)
- [x] Ubuntu `busybox-static` non modifié sur RunuX (3 sur 3). (#5)
- [x] Plans, sources et règles de réutilisation (`docs/`). (#5)

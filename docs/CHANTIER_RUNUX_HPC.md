# Chantier 2 : RunuX, noyau de recherche pour calcul distribué (HPC et edge)

2026-12-20. Plan seulement. RunuX n'est pas un OS : une VM, un programme statique,
un réseau simple. Pas d'utilisateurs, pas de disque en écriture, pas de `systemd`.

## Résultat de H0 et H1 (2026-12-20)

`scripts/h0_sundials.sh chemin/rusty-SUNDIALS` : l'exemple Robertson, lié en
statique à 0x400000, donne sur RunuX la même sortie que sur Linux, hors temps
écoulé. Il a fallu un seul appel de plus, un `poll` minimal (sans attente ni
événement). Appels encore refusés et tolérés : `set_robust_list`, `rseq`,
`prlimit64`, `getrandom`, `readlinkat`, `sigaltstack`.

Le temps affiché par le programme est bien plus long sur RunuX (43 ms sous KVM,
99 ms en émulation, contre 1 ms sous Linux sur l'hôte ; une mesure chacun).
Cause non analysée : à comparer à un Linux en VM avant toute conclusion.

## Reprendre Asterinas : ce qui est possible

Le noyau d'[Asterinas](https://github.com/asterinas/asterinas) dépend de son socle
`OSTD`. Copier un sous-système dans RunuX revient à le porter. Trois voies :

| Voie | Coût | Remarque |
|---|---|---|
| R1. Copier des morceaux dans RunuX | élevé par morceau | fichiers sous MPL-2.0 |
| R2. Écrire les services de RunuX sur `OSTD` | moyen, une fois | SMP, mémoire et pilotes de base fournis |
| R3. [Hermit](https://github.com/hermit-os/kernel) (unikernel Rust, MIT/Apache-2.0) pour les calculs | faible à essayer | conçu pour une application liée au noyau |

R3 n'est pas Asterinas, mais correspond mieux à « calcul, pas OS ». Un essai
comparatif (H2) décide, avant tout développement.

## Phases et étapes

| Phase | # | Livrable | Code réutilisé | Vérification |
|---|---|---|---|---|
| Φ0 Calcul seul | H0 | Robertson (rusty-SUNDIALS) en statique musl, lancé tel quel sur RunuX | musl ; `scripts/ubuntu_busybox.sh` comme modèle ; [tar-no-std](https://github.com/phip1611/tar-no-std) pour livrer programme et données | même sortie que sur Linux |
| Φ0 | H1 | appels manquants corrigés un à un | [linux-raw-sys](https://github.com/sunfishcode/linux-raw-sys) pour les constantes | aucun appel inconnu dans le journal |
| Φ1 Choix de base | H2 | essai de 3 jours d'`OSTD` et de Hermit avec le même exemple | [Asterinas OSDK](https://github.com/asterinas/asterinas), [Hermit](https://github.com/hermit-os/kernel), [uhyve](https://github.com/hermit-os/uhyve) | tableau : calcul, démarrage, taille, lignes écrites, `unsafe` |
| Φ2 Distribué | H3 | balayage de paramètres sur N micro-VM, coordinateur sur l'hôte | [postcard](https://github.com/jamesmunns/postcard) ; UDP existant | résultats égaux au calcul local ; accélération pour N = 1, 2, 4 |
| Φ2 | H4 | une VM tuée pendant le balayage | — | tâche redistribuée, résultat complet |
| Φ3 Parallèle | H5 | parallélisme dans une VM (voie retenue en H2) | [acpi](https://github.com/rust-osdev/acpi), [x2apic-rs](https://github.com/kwzhao/x2apic-rs), [loom](https://github.com/tokio-rs/loom) | accélération mesurée sur 4 CPU ; tests loom des verrous |
| Φ3 | H6 | démonstration edge sur une seconde machine KVM | scripts de H3 | H3 reproduit par un seul script |

Le balayage de paramètres vient en premier : les tâches sont indépendantes, il ne
faut ni MPI, ni TCP, ni threads. Le protocole UDP doit réémettre les requêtes
perdues et ne rien exposer hors du réseau local : il n'a pas d'authentification.

## Mesures à publier

Temps de démarrage, mémoire de la VM, temps de résolution comparé à Linux (même
binaire, même CPU fixé, 5 répétitions). Le calcul pur devrait peu dépendre du
noyau (non mesuré) ; l'intérêt à démontrer est le démarrage, l'isolement et la
petite taille.

## Ce qu'on arrête

La course à la parité LMbench, `systemd`, et les phases P4 à P10 de
`XAVUNTU_PLAN.md`.

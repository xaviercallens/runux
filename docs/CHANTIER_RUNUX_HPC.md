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

## Résultat de H3, premier pas (2026-12-20)

`scripts/h3_sweep.sh CLONE-rusty-SUNDIALS` : un coordinateur Python sur l'hôte
(`scripts/h3/coordinator.py`) répartit 256 points (k1, k2, k3 autour des
constantes de Robertson) sur N VM RunuX par UDP. Chaque VM exécute
`scripts/h3/sweep_worker.rs`, construit comme exemple de rusty-SUNDIALS (commit
`122b6e8`, clone) en statique, livré en module de démarrage (ligne de commande
`worker`). Une requête est une ligne ASCII ; les constantes et l'état final à
t = 4e10 passent en motifs binaires f64, sans perte.

Réseau : chaque VM a son propre réseau utilisateur QEMU avec une redirection
UDP, `127.0.0.1:17810+i` sur l'hôte vers `10.0.2.15:7777` dans l'invité. Les
VM ne se parlent pas ; il ne faut ni tap, ni pont, ni root, et l'adresse fixe
de RunuX convient. Rien n'est joignable hors de l'hôte.

Comparaison : **identique au bit près** (les trois composantes et les deux
compteurs) à une exécution du même binaire sous Linux sur l'hôte, pour les 22
balayages. Condition : RunuX active SSE (FXSAVE) mais pas XSAVE/AVX, donc la
libm de glibc y prend ses versions SSE2 de `pow`/`exp` ; sur l'hôte elle prend
les versions FMA. La référence Linux tourne donc avec
`GLIBC_TUNABLES=glibc.cpu.hwcaps=-AVX2,-FMA`. Sans cela, 18 points sur 256
diffèrent (écart absolu au plus 7,3e-9, sous `atol` = 1e-8 ; 12 avec un autre
nombre de pas). Activer XSAVE dans RunuX supprimerait cette condition.

Pertes : chaque VM a au plus une requête en vol ; sans réponse après 1 s
(0,25 s pour l'essai de pertes) la requête est réémise. Essai sur 2 VM avec
pertes injectées par le coordinateur (premier envoi d'un point sur 5 non émis,
première réponse d'un point sur 7 jetée) : 89 réémissions, 52 + 37 injectées,
0 autre, résultat identique. `scripts/h3/test_coordinator.py` vérifie aussi des
pertes réelles (datagramme émis, jamais répondu) contre un faux serveur.

Temps (7 tours, ordre N = 1, 2, 4 dans chaque tour, KVM, chaque VM fixée sur
un CPU logique parmi 0 à 3 de l'hôte, 4 cœurs / 8 fils, coordinateur non fixé) :

| VM | balayage, médiane (min-max) | VM la plus lente prête | lancement → dernier résultat | réémissions | charge hôte (1 min) avant |
|---|---|---|---|---|---|
| 1 | 0,664 s (0,572-0,911) | 34,5 s (33,0-37,3) | 35,2 s | 0 | 5,6-12,9 |
| 2 | 0,358 s (0,318-0,458) | 36,6 s (34,4-38,4) | 36,9 s | 0 | 5,5-11,2 |
| 4 | 0,204 s (0,148-0,300) | 41,0 s (35,8-44,9) | 41,2 s | 0 | 8,0-10,4 |

Référence Linux (un processus, sans réseau) : 256 points en 0,42 s. Les
plages de N = 1, 2 et 4 ne se recouvrent pas ; accélération du balayage par les
médianes 1,85 pour 2 VM et 3,25 pour 4. La machine était chargée (charge
moyenne 5 à 13, dont nos propres VM) : la dispersion (0,57 à 0,91 s pour N = 1)
est du même ordre que l'écart entre N = 2 et N = 4. Le temps total est dominé
par le démarrage, qui exécute toute la batterie de tests de RunuX avant le
programme (environ 35 s) : un démarrage sans tests est la suite logique.
Ces 7 tours ont tourné avant une factorisation sans effet sur le chemin du
programme (`run_program` appelle `run_module`) ; un tour refait après, avec
l'essai de pertes, donne 0,70 / 0,28 / 0,14 s, résultats identiques.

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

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

## Résultat de H4 : reprise après panne (2026-12-21)

Le coordinateur de H3 (`scripts/h3/coordinator.py`) déclare une VM morte quand
une requête reste sans réponse après `--retries` + 1 émissions, soit après
(`retries` + 1) × `timeout` secondes de silence. Son point retourne dans la file
et les VM vivantes le prennent ; le balayage n'échoue que s'il ne reste aucune
VM. Une réponse tardive d'une VM déclarée morte reste acceptée, et comparée à
toute autre réponse au même point. Avec `--checkpoint FICHIER`, chaque résultat
est ajouté au fichier (lignes JSON, vidées après chaque résultat, sans `fsync` :
le fichier résiste à l'arrêt du coordinateur, pas à celui de l'hôte). Un
coordinateur relancé sur le même fichier vérifie qu'il décrit le même balayage
(empreinte SHA-256 des requêtes), garde ses résultats, ignore une dernière ligne
coupée et ne demande que les autres points.

`scripts/h3_sweep.sh CLONE --rounds 0 --recovery 7` : 7 tours de trois
balayages sur 4 VM, dans l'ordre sans panne, VM tuée, coordinateur relancé ; tous
avec `--timeout 0.25 --retries 3` (mort déclarée après 1 s de silence). La VM 1
est arrêtée par SIGTERM envoyé à son seul processus QEMU (identifiant lu dans
le `-pidfile` de QEMU, vérifié comme processus QEMU) après 64 résultats. Le
coordinateur s'arrête lui-même (SIGTERM, sans nettoyage ni `Q` aux VM) après 128
résultats, puis un second coordinateur reprend sur le fichier. Les 21 balayages
sont **identiques au bit près** à la référence Linux de H3 (même condition sur
la libm). Pour chaque VM tuée, la mort est déclarée une fois et 1 point est
réassigné ; chaque reprise trouve 128 points. `scripts/h3/test_coordinator.py`
(CI) vérifie la mort d'un faux serveur, l'échec quand tous meurent, le refus de
tuer un processus qui n'est pas QEMU, et la reprise après arrêt réel d'un
coordinateur lancé en sous-processus.

Temps (KVM, VM fixées sur les CPU 0 à 3, coordinateur non fixé ; hôte 4 cœurs /
8 fils chargé par d'autres travaux) :

| balayage | durée, médiane (min-max) | surcoût par tour, médiane (min-max) | détail | charge hôte (1 min) avant |
|---|---|---|---|---|
| sans panne | 0,163 s (0,145-0,282) | — | — | 7,1-15,6 |
| VM tuée | 1,046 s (1,041-1,065) | 0,883 s (0,783-0,911) | mort déclarée 1,001 s (1,000-1,003) après l'arrêt | 7,5-13,2 |
| coordinateur relancé | 0,401 s (0,373-0,721) | 0,235 s (0,201-0,528) | 128 points repris | 7,5-15,6 |

La durée du coordinateur relancé va du début du premier balayage (VM prêtes) au
dernier résultat du second, arrêt et relance compris. Le surcoût de la VM tuée
est la borne de détection (1 s) : les trois autres VM finissent les 191 points
restants bien avant, puis attendent le dernier point de la VM morte. Il dépend
donc de `--timeout` et `--retries`, pas de la charge ; un délai plus court
risque de déclarer morte une VM seulement retardée, sans fausser le résultat
(son point est recalculé ailleurs). Pour la relance, l'écart (environ 0,2 s :
démarrage de Python et nouvel échange `H`/`READY`) est du même ordre que la
dispersion des balayages sans panne (0,145 à 0,282 s) ; les plages ne se
recouvrent pas. Arrêt par SIGTERM et non SIGKILL : du point de vue de l'invité,
la VM disparaît sans arrêt propre dans les deux cas.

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

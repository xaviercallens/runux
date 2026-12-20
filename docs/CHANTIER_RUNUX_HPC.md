# Chantier 2 : RunuX, noyau de recherche pour calcul distribué (HPC et edge)

2026-12-20. Plan seulement. RunuX n'est pas un OS : une VM, un programme statique,
un réseau simple. Pas d'utilisateurs, pas de disque en écriture, pas de `systemd`.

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

## Étapes

| # | Livrable | Vérification |
|---|---|---|
| H0 | Un exemple rusty-SUNDIALS (Robertson) compilé en statique musl, lancé tel quel sur RunuX comme busybox | même sortie que sur Linux |
| H1 | Liste des appels manquants, corrigés un à un | H0 passe ; aucun appel inconnu dans le journal |
| H2 | Essai de 3 jours d'`OSTD` et de Hermit avec le même exemple | tableau : temps de calcul, démarrage, taille, lignes écrites, code `unsafe` |
| H3 | Balayage de paramètres sur N micro-VM : un coordinateur sur l'hôte, requêtes UDP | résultats égaux au calcul sur une machine ; accélération mesurée pour N = 1, 2, 4 |
| H4 | Pannes : une VM tuée pendant le balayage | la tâche est redistribuée, résultat complet |
| H5 | Parallélisme dans une VM (voie retenue en H2) | accélération mesurée sur 4 CPU |
| H6 | Démonstration edge sur une seconde machine avec KVM | H3 reproduit avec un script |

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

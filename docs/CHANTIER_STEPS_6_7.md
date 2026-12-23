<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Étapes 6 et 7 : plan préparé, **non exécuté**

2026-12-23. Rien de ce document n'a été lancé : aucun appel à la passerelle
HiveMind, aucune session TPU, aucun entraînement. Seul `scripts/review/make_review_bundle.py`
a tourné, en local et sans réseau, pour mesurer la taille de ce qu'on enverrait.
Chaque lancement demande l'accord explicite du propriétaire (la TPU est payante).

## Étape 6 : revue du code noyau par JEPA-X ou GWAYA

**But.** Obtenir une seconde lecture du code Rust du noyau (bugs de logique,
`unsafe` douteux, invariants non écrits) par les modèles du propriétaire, sur la
passerelle HiveMind (compatible OpenAI, `/v1/chat/completions`).

**Ce qui est connu.**
- Spécialistes listés dans les instructions du propriétaire : `hivemind/jepa-rustlm`
  (code Rust), `hivemind/jepa-seclm` (sécurité), `hivemind/jepa-x-swarm`.
- **GWAYA n'est pas dans cette liste.** Son nom de modèle sur la passerelle est à
  confirmer par le propriétaire ; sans lui, l'étape se fait avec JEPA-X seul.
- Taille du code public : `scripts/review/make_review_bundle.py` donne 91 fichiers,
  environ 250 000 jetons (`kcore` 31 fichiers, noyau 50, serveurs de déport), soit
  7 morceaux de 40 000 jetons au plus.

**Plan.**
1. Périmètre : `crates/kcore/src` d'abord (logique pure, déjà prouvée en partie : on
   peut comparer les trouvailles aux preuves), puis `kernel/x86_64/src` (`unsafe`,
   paging, interruptions), puis les serveurs de déport.
2. Une requête par morceau, avec une consigne fixe : lister des défauts **avec
   fichier, ligne et scénario d'échec**, sans réécrire le code ; température 0.
3. **Chaque trouvaille est une hypothèse.** Un test ou un script la reproduit, ou
   elle est classée « non confirmée ». Aucune correction n'est fusionnée sur la
   seule parole d'un modèle (règle de `docs/` : mesures et tests d'abord).
4. Mesure de la valeur de l'étape : taux de trouvailles confirmées, comparé à la
   revue indépendante par un autre modèle (compétence `cross-model-verification`).
   Un taux de faux positifs élevé est un résultat valable.
5. Sortie : un rapport `docs/REVIEW_JEPA.md` (confirmées, infirmées, non testées) et
   des PR séparées pour les corrections confirmées.

**Garde-fous.**
- Public seulement : `runux-ai-runtime` et `rust-linux-mini-kernel` sont refusés par
  le script (liste de chemins interdits) ; le dépôt `runux` est public.
- Le script retient tout fichier qui contient un motif de secret ou d'adresse e-mail.
  Les identifiants de la passerelle restent dans `~/.hivemind/credentials.json` et
  ne sont jamais affichés ni écrits.
- Coût attendu : jetons d'entrée d'environ 250 000 par passage complet, sur la T4
  spot du propriétaire ; à vérifier avec `jepa_x_status` avant, et à plafonner.
- Si le modèle n'a pas été évalué sur de la revue de code, le dire dans le rapport
  (compétence `verified-training` : pas de promotion sans mesure).

**Inconnues.** Longueur de contexte réelle de chaque modèle (le découpage suppose
40 000 jetons) ; qualité de ces modèles sur du Rust `no_std` ; disponibilité de la T4.

## Étape 7 : DiLoCo et évolution pour optimiser TPU et TorchTPU

Deux idées distinctes, à ne pas mélanger.

### 7a. Évolution du noyau de calcul (optimiser le produit INT8 et TorchTPU)

**Point de départ mesuré** (`docs/TPU_SESSION.md`) : JAX INT8 vers INT32 exact,
environ 1072 TOPS à 8192x4096x8192 ; TorchTPU 0.3.0 sans produit INT32 ni
`torch._int_mm`, float32 exact seulement si K <= 512. Je n'ai pas vérifié ici le
pic théorique de la v6e en INT8 : le pourcentage du pic reste à établir avant de
parler de marge.

**Plan** (style AlphaEvolve, compétence `alphaevolve-biomimetic-workflow`) :
1. Espace de recherche borné : tailles de blocs et ordre des boucles d'un noyau
   Pallas, formes de découpage (sharding) sur une puce, options XLA, mise en lots
   des requêtes du serveur résident, `torch.compile(backend="tpu")` pour TorchTPU.
2. **Porte d'exactitude avant toute mesure de vitesse** : le candidat doit donner
   un condensé identique à `tools/tpu_offload/resident_reference.py` sur les formes
   de test, sinon il est rejeté. La vitesse ne compte que pour les candidats exacts.
3. Fitness : débit (TOPS) et latence de la chaîne résidente, médiane de N passes
   après échauffement, avec intervalle ; un gain sous le bruit mesuré n'est pas un gain.
4. Développement **sans payer** : le simulateur JAX CPU (`--device jax-cpu`) valide
   l'exactitude et le code ; seule la mesure de vitesse exige la TPU.
5. Budget : une session de 10 à 13 minutes coûte au plus environ 0,6 dollar au
   prix plafond ; le cumul déjà estimé est d'environ 5 à 6 dollars pour un plafond
   de 8 (maximum absolu 10). Il reste donc de la place pour 3 sessions au plus,
   chacune avec un « oui » explicite.

**Risques.** L'évolution trouve ce qui est mesuré : si la mesure est bruitée sur une
VM spot partagée, elle sélectionne du bruit. Le noyau Pallas peut n'être exact que
pour certaines formes (borne K <= 8192 prouvée dans `OffloadChain.lean`).

### 7b. DiLoCo pour entraîner les modèles (JEPA-X, GWAYA)

DiLoCo (Douillard et al., 2023, « Distributed Low-Communication Training of Language
Models ») : chaque travailleur fait H pas locaux d'AdamW, puis un optimiseur externe
(Nesterov) applique la moyenne des différences de poids. La communication tombe de
un échange par pas à un par H pas, ce qui convient à des machines spot lentement
reliées.

**Lien avec la TPU : indirect.** DiLoCo ne rend pas une TPU plus rapide ; il
permettrait d'entraîner sur plusieurs machines peu connectées (T4 spot du
propriétaire, éventuellement des TPU spot). Avant d'y engager de l'argent :
1. Lire la source et vérifier la variante (non vérifié ici : je cite de mémoire).
2. Mesurer sur CPU avec un petit modèle si H pas locaux dégradent la perte, par
   rapport à l'entraînement synchrone, pour le modèle visé.
3. Respecter la compétence `verified-training` (mesures, vérificateur dans la
   boucle, règles de la T4 partagée) et `jepa_x_train` en `dry_run=True` d'abord.

## Ordre proposé

1. Étape 6 sur `kcore` seul, un morceau, pour calibrer le taux de faux positifs.
2. Si utile : étape 6 complète et rapport.
3. 7a sur simulateur CPU, sans frais ; une session TPU seulement ensuite.
4. 7b : étude et mesure CPU d'abord ; rien sur TPU sans résultat préalable.

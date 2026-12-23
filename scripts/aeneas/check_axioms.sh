#!/usr/bin/env bash
# The axioms of every theorem that `lake build` compiles: the proof libraries of
# specs/aeneas/lakefile.lean (KcoreProofs and its submodules, KcoreInt8Proofs)
# and the model package specs/lean4 (RunuxSpec). Fails unless each one uses only
# Lean's three standard axioms (propext, Classical.choice, Quot.sound).
#
#   scripts/aeneas/check_axioms.sh [--check] [--no-build] [--audit target/aeneas/audit.json]
#
# The theorems and their axioms are read from the elaborated environment
# (scripts/aeneas/audit.py runs specs/aeneas/KcoreAudit.lean; private theorems
# included), not from the text of the files. The `#print axioms` lines are
# written to specs/aeneas/AXIOMS.txt and specs/lean4/AXIOMS.txt (the published
# lists), in library, module and line order; with --check the script does not
# overwrite them and fails if one differs. --no-build skips `lake build`;
# --audit reuses the output of an earlier `audit.py` run (make verify does).
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
exec python3 "$root/scripts/aeneas/audit.py" axioms "$@"

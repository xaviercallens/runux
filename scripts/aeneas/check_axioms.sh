#!/usr/bin/env bash
# Print the axioms of every theorem in specs/aeneas/KcoreProofs*.lean and
# fail unless each one uses only Lean's three standard axioms (propext,
# Classical.choice, Quot.sound).
#
#   scripts/aeneas/check_axioms.sh [--check]
#
# Run after `lake build` in specs/aeneas/. The `#print axioms` output is
# written to specs/aeneas/AXIOMS.txt (the published list); with --check the
# script does not overwrite it and fails if it differs.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
spec="$root/specs/aeneas"
out="$root/target/aeneas"
mkdir -p "$out"
lean_file="$out/KcoreAxioms.lean"

# Every `theorem` of the proof files, with the namespace of its file.
names=()
for f in "$spec/KcoreProofs.lean" "$spec"/KcoreProofs/*.lean; do
  ns=$(sed -n 's/^namespace \([A-Za-z0-9_.]*\)$/\1/p' "$f" | head -n 1)
  while read -r name; do
    names+=("${ns:+$ns.}$name")
  done < <(sed -n "s/^theorem \([A-Za-z0-9_'!]*\).*/\1/p" "$f")
done
[ "${#names[@]}" -gt 0 ] || { echo "no theorem found" >&2; exit 1; }

{
  echo "import KcoreProofs"
  for f in "$spec"/KcoreProofs/*.lean; do
    echo "import KcoreProofs.$(basename "$f" .lean)"
  done
  for name in "${names[@]}"; do
    echo "#print axioms $name"
  done
} > "$lean_file"

result="$out/AXIOMS.txt"
# Lean wraps a long axiom list over several lines: join the continuation
# lines (they start with a space) so there is one line per theorem.
(cd "$spec" && lake env lean "$lean_file") | awk '
  /^ / { line = line $0; next }
  { if (NR > 1) print line; line = $0 }
  END { if (NR > 0) print line }' > "$result"

allowed="propext|Classical\.choice|Quot\.sound"
bad=$(grep -vE "^'[^']+' (does not depend on any axioms|depends on axioms: \[(($allowed)(, )?)+\])$" "$result" || true)
if [ -n "$bad" ]; then
  echo "theorems with a non-standard axiom (or unexpected output):" >&2
  echo "$bad" >&2
  exit 1
fi
lines=$(wc -l < "$result")
if [ "$lines" -ne "${#names[@]}" ]; then
  echo "expected ${#names[@]} lines of #print axioms output, got $lines" >&2
  exit 1
fi

if [ "${1:-}" = "--check" ]; then
  diff -u "$spec/AXIOMS.txt" "$result"
  echo "${#names[@]} theorems, standard axioms only; specs/aeneas/AXIOMS.txt is up to date"
else
  cp "$result" "$spec/AXIOMS.txt"
  echo "${#names[@]} theorems, standard axioms only; wrote specs/aeneas/AXIOMS.txt"
fi

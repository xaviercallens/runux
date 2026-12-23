#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Deterministic verification of the proofs, in one command (`make verify`).
#
#   AENEAS_DIR=<unpacked Aeneas release> scripts/verify.sh [options]
#
# Steps, cheapest first (the run stops at the first failure):
#   tests       the unit tests of the checking tools (proof debt, audit, coverage,
#               mutation), without Lean
#   proof-debt  no more `sorry`, `admit` or `axiom` than scripts/proof_debt_baseline.json
#   lean-model  lake build --wfail in specs/lean4 (the models)
#   translate   Kcore.lean and KcoreInt8.lean are what Charon and Aeneas produce
#               from the Rust source today, with no `axiom` (needs AENEAS_DIR)
#   lean-proofs lake build --wfail in specs/aeneas (the proofs about the translation,
#               and the N3 check KcoreAudit.lean)
#   checker     the N3 check gives the expected verdict on the honest and fake
#               theorems of specs/aeneas/tests/N3Fixtures.lean
#   audit       the N3 check and the axioms of every theorem, on the elaborated
#               proofs of every library that lake builds (target/aeneas/audit.json)
#   axioms      every theorem (proofs and models) uses only propext,
#               Classical.choice, Quot.sound, and specs/aeneas/AXIOMS.txt and
#               specs/lean4/AXIOMS.txt are current
#   coverage    every theorem named *_refines is credited N3, and the set of N3
#               functions is the one of scripts/aeneas/n3_baseline.json
#
# Options:
#   --keep-going      run the remaining steps after a failure
#   --with-mutation   also run scripts/aeneas/mutation_test.py (about 10 minutes)
#   --skip-translate  do not run `translate` (no AENEAS_DIR). The result is then
#                     PARTIAL, not a verification, and the exit status is 3.
#
# Exit status: 0 all steps passed, 1 a step failed, 2 usage or missing tool,
# 3 partial. The output of each step is in target/verify/<step>.log (printed
# on failure). With GITHUB_STEP_SUMMARY set, a table of times is appended to it.
set -uo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
keep_going=0 mutation=0 skip_translate=0
for arg in "$@"; do
  case "$arg" in
    --keep-going) keep_going=1 ;;
    --with-mutation) mutation=1 ;;
    --skip-translate) skip_translate=1 ;;
    -h|--help) sed -n '3,/^set -uo/p' "$0" | sed '$d;s/^# \{0,1\}//'; exit 0 ;;
    *) echo "verify.sh: unknown option $arg" >&2; exit 2 ;;
  esac
done

if ! command -v lake >/dev/null 2>&1 && [ -x "$HOME/.elan/bin/lake" ]; then
  export PATH="$HOME/.elan/bin:$PATH"
fi
for tool in python3 lake git; do
  command -v "$tool" >/dev/null 2>&1 || { echo "verify.sh: $tool not found" >&2; exit 2; }
done
if [ "$skip_translate" = 0 ] || [ "$mutation" = 1 ]; then
  [ -n "${AENEAS_DIR:-}" ] && [ -x "$AENEAS_DIR/charon" ] || {
    echo "verify.sh: set AENEAS_DIR to an unpacked Aeneas release (specs/aeneas/README.md)," >&2
    echo "           or use --skip-translate (the result is then partial, exit status 3)" >&2
    exit 2
  }
fi

logs="$root/target/verify"
mkdir -p "$logs"

audit_json=target/aeneas/audit.json
step_tests() {
  python3 scripts/test_proof_debt.py &&
    python3 scripts/aeneas/test_audit.py &&
    python3 scripts/aeneas/test_coverage.py &&
    python3 scripts/aeneas/test_mutation.py
}
step_proof_debt() { python3 scripts/proof_debt.py --check scripts/proof_debt_baseline.json; }
step_lean_model() { (cd specs/lean4 && lake build --wfail); }
step_translate() {
  scripts/aeneas/translate_kcore.sh --check && scripts/aeneas/translate_int8.sh --check
}
step_lean_proofs() { (cd specs/aeneas && lake build --wfail); }
step_checker() { AUDIT_LEAN_TESTS=1 python3 scripts/aeneas/test_audit.py LeanFixtures; }
step_audit() { python3 scripts/aeneas/audit.py --no-build; }
# The next two read the verdicts of this run's audit, never those of an earlier run.
audit_status="not run"
need_audit() { [ "$audit_status" = ok ] || { echo "no audit in this run ($audit_status)"; return 1; }; }
step_axioms() { need_audit && scripts/aeneas/check_axioms.sh --check --audit "$audit_json"; }
step_coverage() {
  need_audit &&
    python3 scripts/aeneas/coverage.py --quiet --strict --check scripts/aeneas/n3_baseline.json \
      --audit "$audit_json"
}
step_mutation() { python3 scripts/aeneas/mutation_test.py; }

names=() results=() times=() notes=()
failed=0

# The last line of a log that says something (colour codes and progress bars removed).
last_line() {
  sed 's/\x1b\[[0-9;?]*[a-zA-Z]//g' "$1" | tr '\r' '\n' | grep -v '^[[:space:]]*$' | tail -n 1
}

run_step() {
  local name=$1 fn=$2 log="$logs/$1.log" start=$SECONDS status
  if [ "$failed" = 1 ] && [ "$keep_going" = 0 ]; then
    names+=("$name"); results+=("not run"); times+=("-"); notes+=("")
    return
  fi
  printf '== %-11s ' "$name"
  if ("$fn") >"$log" 2>&1; then status=ok; else status=FAILED; failed=1; fi
  names+=("$name"); results+=("$status"); times+=("$((SECONDS - start))s")
  notes+=("$(last_line "$log")")
  echo "$status ($((SECONDS - start))s)"
  if [ "$status" = FAILED ]; then
    echo "-- last lines of $log"
    tail -n 60 "$log"
    echo "--"
  fi
}

run_step tests step_tests
run_step proof-debt step_proof_debt
run_step lean-model step_lean_model
if [ "$skip_translate" = 0 ]; then
  run_step translate step_translate
else
  names+=(translate); results+=(skipped); times+=("-"); notes+=("--skip-translate")
fi
run_step lean-proofs step_lean_proofs
run_step checker step_checker
run_step audit step_audit
audit_status=${results[${#results[@]}-1]}
run_step axioms step_axioms
run_step coverage step_coverage
if [ "$mutation" = 1 ]; then
  run_step mutation step_mutation
fi

echo
printf '%-12s %-9s %6s  %s\n' step result time detail
for i in "${!names[@]}"; do
  printf '%-12s %-9s %6s  %s\n' "${names[$i]}" "${results[$i]}" "${times[$i]}" "${notes[$i]}"
done
if [ -s "$logs/coverage.log" ] && [ "$failed" = 0 ]; then
  echo
  grep -E '^(N3:|critical kcore|refinement theorems)' "$logs/coverage.log" || true
fi

if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  {
    echo "### make verify"
    echo
    echo "| step | result | time | detail |"
    echo "|---|---|---|---|"
    for i in "${!names[@]}"; do
      echo "| ${names[$i]} | ${results[$i]} | ${times[$i]} | ${notes[$i]//|/\\|} |"
    done
  } >>"$GITHUB_STEP_SUMMARY"
fi

echo
if [ "$failed" = 1 ]; then
  echo "verify: FAILED"
  exit 1
elif [ "$skip_translate" = 1 ]; then
  echo "verify: PARTIAL (the translation was not checked: Kcore.lean may not match the Rust source)"
  exit 3
fi
echo "verify: all steps passed"

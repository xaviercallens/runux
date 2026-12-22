#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Tests of the guard rails of run_session.sh with a fake gcloud on PATH: no
# cloud call is made. The fake keeps the zone's TPU nodes in a state file
# and logs every call.
#
#   1. a price over the budget is refused before any gcloud call;
#   2. --dry-run runs no gcloud command and prints the create command with
#      --spot and the watchdog;
#   3. a node of the prefix already present: refused, nothing created;
#   4. the experiment fails on the VM: the VM is deleted, the zone listed
#      after the delete, exit 1, nothing left;
#   5. the create call itself fails after making the node (partial create):
#      still deleted;
#   6. the delete does nothing (leftover): detected, exit 3;
#   7. a SIGTERM to run_session.sh during the experiment: deleted;
#   8. a passing session: results downloaded, deleted, exit 0;
#   9. a bundle whose SHA256SUMS does not hash to --sums-sha256: refused;
#  10. the VM's account lacks tpu.nodes.delete: exit 1 before any scp;
#  11. the delete fails and so does the list after it: exit 3, no
#      "verified" claim;
#  12. testIamPermissions does not answer 200 (delete_perm=unknown): retried,
#      a later "granted" proceeds; never answered: exit 1 with that cause.
#
# Usage: scripts/tpu/test_run_session.sh
# The checks are strings given to eval, single-quoted on purpose.
# shellcheck disable=SC2016,SC2034
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/bin" "$WORK/bundle"
cat > "$WORK/bin/gcloud" <<'FAKE'
#!/usr/bin/env bash
# Fake gcloud: state in $FAKE_STATE (one node name per line), calls in $FAKE_LOG.
echo "gcloud $*" >> "$FAKE_LOG"
touch "$FAKE_STATE"
args=("$@")
name=""
for a in "${args[@]:4}"; do case "$a" in -*) ;; *) name="$a"; break ;; esac; done
case "$1 $2 $3 $4" in
    "compute tpus tpu-vm list")
        # FAKE_LIST_FAIL_AFTER_DELETE: the list fails once a delete was tried.
        if [ "${FAKE_LIST_FAIL_AFTER_DELETE:-0}" = 1 ] && grep -q "tpu-vm delete" "$FAKE_LOG"; then
            echo "ERROR: network" >&2; exit 1
        fi
        cat "$FAKE_STATE" ;;
    "compute tpus tpu-vm create")
        echo "$name" >> "$FAKE_STATE"
        [ "${FAKE_CREATE_FAIL:-0}" = 1 ] && { echo "ERROR: create failed late" >&2; exit 1; }
        exit 0 ;;
    "compute tpus tpu-vm delete")
        [ "${FAKE_DELETE_NOOP:-0}" = 1 ] && exit 0
        [ "${FAKE_DELETE_FAIL:-0}" = 1 ] && { echo "ERROR: delete failed" >&2; exit 1; }
        grep -vFx "$name" "$FAKE_STATE" > "$FAKE_STATE.new"; mv "$FAKE_STATE.new" "$FAKE_STATE" ;;
    "compute tpus tpu-vm ssh")
        cmd=""
        for a in "${args[@]}"; do case "$a" in --command=*) cmd="${a#--command=}" ;; esac; done
        case "$cmd" in
            *"watchdog.sh --check"*) echo "deadline=1 now=0 node=$name"; echo "loop=running"; echo "get_http=200"
                # FAKE_PERM_UNKNOWN=N: the first N checks cannot tell.
                n=$(( $(grep -c "watchdog.sh --check" "$FAKE_LOG") ))
                if [ "${FAKE_NO_DELETE_PERM:-0}" = 1 ]; then echo "perm_http=200"; echo "delete_perm=missing"
                elif [ "$n" -le "${FAKE_PERM_UNKNOWN:-0}" ]; then echo "perm_http=403"; echo "delete_perm=unknown"
                else echo "perm_http=200"; echo "delete_perm=granted"; fi ;;
            *experiment.sh*)
                [ "${FAKE_EXPERIMENT_SLOW:-0}" = 1 ] && sleep 30
                [ "${FAKE_EXPERIMENT_FAIL:-0}" = 1 ] && { echo "experiment failed" >&2; exit 1; }
                exit 0 ;;
        esac ;;
    "compute tpus tpu-vm scp")
        src="${args[4]}"; dst="${args[5]}"
        case "$src" in
            *:runux-results.tar.gz)
                d="$(mktemp -d)"; mkdir -p "$d/runux-results"; echo '{"fake": true}' > "$d/runux-results/results.json"
                tar -czf "$dst" -C "$d" runux-results; rm -rf "$d" ;;
        esac ;;
esac
exit 0
FAKE
chmod +x "$WORK/bin/gcloud"
echo "x" > "$WORK/bundle/file"
(cd "$WORK/bundle" && sha256sum file > SHA256SUMS && tar -czf "$WORK/bundle.tar.gz" .)
SUMS="$(sha256sum "$WORK/bundle/SHA256SUMS" | cut -d' ' -f1)"

PASS=0
FAIL=0
check() {
    if eval "$2"; then PASS=$((PASS + 1)); echo "ok   $1"; else FAIL=$((FAIL + 1)); echo "FAIL $1"; tail -15 "$WORK/out" | sed 's/^/     /'; fi
}
run() {
    : > "$WORK/log"
    PATH="$WORK/bin:$PATH" FAKE_LOG="$WORK/log" FAKE_STATE="$WORK/state" \
        "$HERE/run_session.sh" --project test-project --zone us-east5-b --bundle "$WORK/bundle.tar.gz" \
        --sums-sha256 "$SUMS" --results "$WORK/results" "$@" > "$WORK/out" 2>&1
}
calls() { grep -c "tpu-vm $1" "$WORK/log"; }

: > "$WORK/state"
run --price-per-hour 3.0 --max-hours 2; st=$?
check "1 over budget refused (exit 4)" '[ $st -eq 4 ] && grep -q "exceeds the budget" "$WORK/out"'
check "1 no gcloud call" '[ ! -s "$WORK/log" ]'

run --price-per-hour 1.4 --dry-run; st=$?
check "2 dry run exit 0" '[ $st -eq 0 ]'
check "2 dry run made no gcloud call" '[ ! -s "$WORK/log" ]'
check "2 dry run prints create --spot v6e-1 + watchdog" 'grep -q "tpu-vm create .*--accelerator-type=v6e-1 .*--spot .*startup-script=.*watchdog.sh" "$WORK/out"'
check "2 dry run prints delete and list after" 'grep -A2 "tpu-vm delete" "$WORK/out" | grep -q "tpu-vm list"'

echo "runux-t3-old" > "$WORK/state"
run --price-per-hour 1.4; st=$?
check "3 existing node refused (exit 4)" '[ $st -eq 4 ] && [ "$(calls create)" -eq 0 ]'

: > "$WORK/state"
FAKE_EXPERIMENT_FAIL=1 run --price-per-hour 1.4; st=$?
check "4 failed experiment: exit 1" '[ $st -eq 1 ]'
check "4 failed experiment: deleted, then listed" '[ "$(calls delete)" -ge 1 ] && grep -A1 "tpu-vm delete" "$WORK/log" | tail -1 | grep -q "tpu-vm list"'
check "4 failed experiment: nothing left" '[ ! -s "$WORK/state" ] && grep -q "verified: no node" "$WORK/out"'

: > "$WORK/state"
FAKE_CREATE_FAIL=1 run --price-per-hour 1.4; st=$?
check "5 partial create: deleted, nothing left" '[ $st -ne 0 ] && [ "$(calls delete)" -ge 1 ] && [ ! -s "$WORK/state" ]'

: > "$WORK/state"
FAKE_DELETE_NOOP=1 run --price-per-hour 1.4; st=$?
check "6 leftover detected (exit 3)" '[ $st -eq 3 ] && grep -q "LEFTOVER" "$WORK/out"'

: > "$WORK/state"
: > "$WORK/log"
PATH="$WORK/bin:$PATH" FAKE_LOG="$WORK/log" FAKE_STATE="$WORK/state" FAKE_EXPERIMENT_SLOW=1 bash -c '
    "$0" --project test-project --zone us-east5-b --bundle "$1" --sums-sha256 "$2" --results "$3" --price-per-hour 1.4 > "$4" 2>&1 &
    pid=$!
    for i in $(seq 1 100); do grep -q "experiment.sh" "$FAKE_LOG" && break; sleep 0.1; done
    kill -TERM "$pid"
    wait "$pid"
    echo $? > "$5"
' "$HERE/run_session.sh" "$WORK/bundle.tar.gz" "$SUMS" "$WORK/results" "$WORK/out" "$WORK/st"
st="$(cat "$WORK/st")"
check "7 SIGTERM: deleted, nothing left" '[ "$st" -ne 0 ] && [ "$(calls delete)" -ge 1 ] && [ ! -s "$WORK/state" ]'
check "7 SIGTERM: cleanup at once, not after the 30 s ssh" 'grep -qE "VM lifetime about [0-9] s" "$WORK/out"'

: > "$WORK/state"
rm -rf "$WORK/results"
run --price-per-hour 1.4; st=$?
check "8 passing session: exit 0, results downloaded, nothing left" \
    '[ $st -eq 0 ] && [ -f "$WORK/results/runux-results/results.json" ] && [ -f "$WORK/results/session.json" ] && [ ! -s "$WORK/state" ]'
check "8 create once, with --spot" '[ "$(calls create)" -eq 1 ] && grep -q "tpu-vm create .*--spot" "$WORK/log"'

: > "$WORK/state"
SUMS_SAVED="$SUMS"
SUMS="$(printf '%064d' 0)"
run --price-per-hour 1.4; st=$?
SUMS="$SUMS_SAVED"
check "9 bundle hash mismatch refused (exit 4), nothing created" '[ $st -eq 4 ] && [ "$(calls create)" -eq 0 ]'

: > "$WORK/state"
FAKE_NO_DELETE_PERM=1 run --price-per-hour 1.4; st=$?
check "10 no tpu.nodes.delete: exit 1, no scp, deleted, nothing left" \
    '[ $st -eq 1 ] && [ "$(calls scp)" -eq 0 ] && [ "$(calls delete)" -ge 1 ] && [ ! -s "$WORK/state" ] && grep -q "lacks tpu.nodes.delete" "$WORK/out"'

: > "$WORK/state"
FAKE_DELETE_FAIL=1 FAKE_LIST_FAIL_AFTER_DELETE=1 FAKE_EXPERIMENT_FAIL=1 run --price-per-hour 1.4; st=$?
check "11 delete and list both fail: exit 3, LEFTOVER?, no verified claim" \
    '[ $st -eq 3 ] && [ -s "$WORK/state" ] && grep -q "LEFTOVER?: cannot list" "$WORK/out" && ! grep -q "verified" "$WORK/out"'

: > "$WORK/state"
rm -rf "$WORK/results"
FAKE_PERM_UNKNOWN=1 run --price-per-hour 1.4; st=$?
check "12 delete_perm=unknown once, then granted: retried, exit 0, nothing left" \
    '[ $st -eq 0 ] && [ "$(grep -c "watchdog.sh --check" "$WORK/log")" -eq 2 ] && [ -f "$WORK/results/session.json" ] && [ ! -s "$WORK/state" ]'

: > "$WORK/state"
FAKE_PERM_UNKNOWN=99 run --price-per-hour 1.4; st=$?
check "12 delete_perm=unknown throughout: 9 checks, exit 1, accurate cause, no scp, nothing left" \
    '[ $st -eq 1 ] && [ "$(grep -c "watchdog.sh --check" "$WORK/log")" -eq 9 ] && [ "$(calls scp)" -eq 0 ] && [ ! -s "$WORK/state" ] && grep -q "cannot tell whether" "$WORK/out" && ! grep -q "lacks tpu.nodes.delete" "$WORK/out"'

echo "test_run_session: $PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]

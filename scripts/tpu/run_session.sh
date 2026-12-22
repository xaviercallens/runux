#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Run FROM the build host: one paid session on ONE spot Cloud TPU v6e-1 VM
# (docs/TPU_SESSION.md).
#
#   1. Price check: refuses unless price-per-hour x max-hours + overhead is
#      at most the budget (default 5 USD). The price is the one read on the
#      pricing page by the operator and passed in; nothing is guessed here.
#   2. Refuses if a TPU node of this name prefix already exists in the zone.
#   3. Creates the VM: --spot, v6e-1, a unique name, the cloud-platform scope,
#      and watchdog.sh as startup-script with a deadline in the metadata: the
#      VM deletes itself at the deadline even if this host dies.
#   4. Checks that the watchdog runs, may read its node and holds
#      tpu.nodes.delete (else exit 1, and the trap deletes the VM), copies the
#      bundle (make_bundle.sh), runs bootstrap.sh then experiment.sh, and
#      downloads the results to --results.
#   5. ALWAYS (trap on exit, error, Ctrl-C, TERM) deletes the VM, then lists
#      the zone's TPU nodes and fails if the node, or any other of the prefix,
#      is still there.
#
# --dry-run prints every gcloud command and runs none of them.
#
# Usage: scripts/tpu/run_session.sh --project P --zone Z --price-per-hour USD
#          --bundle TAR --sums-sha256 HEX [--max-hours H] [--budget-usd B]
#          [--overhead-usd O] [--results DIR] [--name-prefix PREFIX]
#          [--version V] [--experiment-args "ARGS"] [--dry-run]
#   --max-hours H     wall time the VM may live, watchdog included (default 1.5)
#   --overhead-usd O  added to the estimate for disk, network and rounding
#                     (default 0.25)
#   --version V       TPU software version (default v2-alpha-tpuv6e, the one
#                     Google lists for v6e)
# Exit status: 0 experiment passed and no VM left; 1 experiment failed;
#   2 bad arguments; 3 a VM is left over (delete it by hand: the message
#   gives the command); 4 refused (budget, existing node, bundle hash).
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ACCELERATOR=v6e-1
PROJECT=""
ZONE=""
PRICE=""
MAX_HOURS=1.5
BUDGET=5
OVERHEAD=0.25
BUNDLE=""
SUMS_SHA=""
RESULTS=""
PREFIX=runux-t3
VERSION=v2-alpha-tpuv6e
EXPERIMENT_ARGS=""
DRY=0
usage() { sed -n '/^# Usage:/,/^# Exit status/p' "$0" | sed 's/^# \{0,1\}//' >&2; exit 2; }
while [ $# -gt 0 ]; do
    case "$1" in
        --project) PROJECT="$2"; shift 2 ;;
        --zone) ZONE="$2"; shift 2 ;;
        --price-per-hour) PRICE="$2"; shift 2 ;;
        --max-hours) MAX_HOURS="$2"; shift 2 ;;
        --budget-usd) BUDGET="$2"; shift 2 ;;
        --overhead-usd) OVERHEAD="$2"; shift 2 ;;
        --bundle) BUNDLE="$2"; shift 2 ;;
        --sums-sha256) SUMS_SHA="$2"; shift 2 ;;
        --results) RESULTS="$2"; shift 2 ;;
        --name-prefix) PREFIX="$2"; shift 2 ;;
        --version) VERSION="$2"; shift 2 ;;
        --experiment-args) EXPERIMENT_ARGS="$2"; shift 2 ;;
        --dry-run) DRY=1; shift ;;
        -h|--help) usage ;;
        *) echo "run_session: unknown argument $1" >&2; usage ;;
    esac
done
die() { echo "run_session: $1" >&2; exit "${2:-2}"; }
[ -n "$PROJECT" ] || die "--project is required"
[ -n "$ZONE" ] || die "--zone is required"
[ -n "$PRICE" ] || die "--price-per-hour is required (USD per hour of one v6e chip, spot, read on the pricing page)"
is_num() { [[ "$1" =~ ^[0-9]+([.][0-9]+)?$ ]]; }
for v in "$PRICE" "$MAX_HOURS" "$BUDGET" "$OVERHEAD"; do is_num "$v" || die "not a non-negative number: $v"; done
[[ "$PREFIX" =~ ^[a-z][a-z0-9-]{0,30}$ ]] || die "--name-prefix: lowercase letters, digits and '-', starting with a letter, at most 31 characters"
[[ "$PROJECT" =~ ^[a-z][a-z0-9-]+$ ]] || die "--project: not a project id: $PROJECT"
[[ "$ZONE" =~ ^[a-z]+-[a-z]+[0-9]+-[a-z]$ ]] || die "--zone: not a zone: $ZONE"

# 1. Price.
read -r COST VERDICT < <(awk -v p="$PRICE" -v h="$MAX_HOURS" -v o="$OVERHEAD" -v b="$BUDGET" \
    'BEGIN { c = p * h + o; printf "%.2f %s\n", c, (p > 0 && h > 0 && c <= b) ? "ok" : "refuse" }')
echo "run_session: estimate ${PRICE} USD/h x ${MAX_HOURS} h + ${OVERHEAD} USD overhead = ${COST} USD (budget ${BUDGET} USD)"
[ "$VERDICT" = ok ] || die "estimated cost ${COST} USD exceeds the budget ${BUDGET} USD (or price/hours is 0): refused, nothing created" 4

MAX_SECONDS="$(awk -v h="$MAX_HOURS" 'BEGIN { printf "%d", h * 3600 }')"
[ "$MAX_SECONDS" -ge 1800 ] || die "--max-hours below 0.5 leaves no time for bootstrap and boots"
NAME="${PREFIX}-$(date -u +%m%d-%H%M%S)-$(od -An -N3 -tx1 /dev/urandom | tr -d ' \n')"
RESULTS="${RESULTS:-$PWD/tpu-results/$NAME}"
COMMON=(--project "$PROJECT" --zone "$ZONE")

# Every gcloud call goes through gc: printed, and run unless --dry-run.
gc() {
    printf '+ gcloud' >&2
    printf ' %q' "$@" >&2
    echo >&2
    [ "$DRY" -eq 0 ] || return 0
    # In the background and waited for: bash runs a trap only once the
    # foreground command ends, but interrupts a wait at once, so Ctrl-C or
    # TERM during a long ssh goes straight to the cleanup (which kills it).
    local st=0
    if [ -n "${GC_TIMEOUT:-}" ]; then timeout "$GC_TIMEOUT" gcloud "$@" & else gcloud "$@" & fi
    CHILD=$!
    wait "$CHILD" || st=$?
    CHILD=""
    return "$st"
}
CHILD=""
# Names of the zone's TPU nodes (last path component), one per line.
list_nodes() {
    gc compute tpus tpu-vm list "${COMMON[@]}" --format='value(name)' | sed 's#.*/##'
}

# 2. The bundle.
if [ -f "$BUNDLE" ]; then
    got="$(tar -xzOf "$BUNDLE" ./SHA256SUMS | sha256sum | cut -d' ' -f1)"
    [ "$got" = "$SUMS_SHA" ] || die "the bundle's SHA256SUMS hashes to $got, not --sums-sha256 $SUMS_SHA: refused" 4
elif [ "$DRY" -eq 1 ]; then
    echo "run_session: (dry run) no bundle at '$BUNDLE'; a real run refuses this" >&2
else
    die "--bundle: no file '$BUNDLE' (build it with scripts/tpu/make_bundle.sh)"
fi
[[ "$SUMS_SHA" =~ ^[0-9a-f]{64}$ ]] || [ "$DRY" -eq 1 ] || die "--sums-sha256: 64 hex digits"

# 3. Nothing of ours may be running already.
EXISTING="$(list_nodes | grep -E "^${PREFIX}-" || true)"
[ -z "$EXISTING" ] || die "TPU node(s) with prefix $PREFIX already in $ZONE: $(echo "$EXISTING" | tr '\n' ' ')- delete them or use another prefix; nothing created" 4

CREATE_ATTEMPTED=0
START="$(date +%s)"
cleanup() {
    local status=$?
    trap - EXIT INT TERM HUP
    set +e
    if [ -n "$CHILD" ]; then kill "$CHILD" 2> /dev/null; wait "$CHILD" 2> /dev/null; CHILD=""; fi
    if [ "$CREATE_ATTEMPTED" -eq 1 ]; then
        echo "run_session: deleting $NAME (exit status so far $status)" >&2
        for attempt in 1 2 3; do
            gc compute tpus tpu-vm delete "$NAME" "${COMMON[@]}" --quiet && break
            echo "run_session: delete attempt $attempt failed" >&2
            [ "$DRY" -eq 1 ] || sleep 20
        done
        local left listed=0
        for attempt in 1 2 3; do
            # pipefail: a failed gcloud list fails list_nodes despite the sed.
            if left="$(list_nodes)"; then listed=1; break; fi
            echo "run_session: list attempt $attempt failed" >&2
            [ "$DRY" -eq 1 ] || sleep 10
        done
        if [ "$DRY" -eq 1 ]; then
            echo "run_session: (dry run) the list above is where a real run checks that $NAME is gone" >&2
        elif [ "$listed" -eq 0 ]; then
            echo "run_session: LEFTOVER?: cannot list TPU nodes, so $NAME may still exist; check by hand: gcloud compute tpus tpu-vm list --project $PROJECT --zone $ZONE" >&2
            status=3
        elif grep -qFx "$NAME" <<< "$left"; then
            echo "run_session: LEFTOVER: $NAME still exists. Delete it: gcloud compute tpus tpu-vm delete $NAME --project $PROJECT --zone $ZONE --quiet" >&2
            status=3
        elif grep -qE "^${PREFIX}-" <<< "$left"; then
            echo "run_session: LEFTOVER: other nodes of prefix $PREFIX: $(grep -E "^${PREFIX}-" <<< "$left" | tr '\n' ' ')" >&2
            status=3
        else
            echo "run_session: verified: no node of prefix $PREFIX left in $ZONE" >&2
        fi
        local secs=$(( $(date +%s) - START ))
        echo "run_session: VM lifetime about ${secs} s; at ${PRICE} USD/h: $(awk -v s="$secs" -v p="$PRICE" 'BEGIN { printf "%.2f", s / 3600 * p }') USD" >&2
    fi
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

# 4. Create, with the watchdog.
DEADLINE=$(( START + MAX_SECONDS - 300 ))
echo "run_session: creating $NAME ($ACCELERATOR, spot, $ZONE); watchdog deletes it at $(date -u -d "@$DEADLINE" +%FT%TZ)"
CREATE_ATTEMPTED=1
gc compute tpus tpu-vm create "$NAME" "${COMMON[@]}" \
    --accelerator-type="$ACCELERATOR" --version="$VERSION" --spot \
    --scopes=https://www.googleapis.com/auth/cloud-platform \
    --labels="runux-session=t3,runux-deadline=$DEADLINE" \
    --metadata="runux-deadline=$DEADLINE,runux-node=$NAME,runux-zone=$ZONE,runux-project=$PROJECT" \
    --metadata-from-file="startup-script=$SCRIPT_DIR/watchdog.sh"

remaining() { echo $(( DEADLINE - $(date +%s) - 300 )); }
ssh_vm() {
    local GC_TIMEOUT="$1"
    shift
    [ "$GC_TIMEOUT" -gt 0 ] || { echo "run_session: out of time before: $*" >&2; return 124; }
    gc compute tpus tpu-vm ssh "$NAME" "${COMMON[@]}" --quiet --strict-host-key-checking=no --command="$*" < /dev/null
}
scp_vm() {
    local GC_TIMEOUT=1800
    gc compute tpus tpu-vm scp "$1" "$2" "${COMMON[@]}" --quiet --strict-host-key-checking=no
}

# SSH comes up some time after creation.
if [ "$DRY" -eq 0 ]; then
    for ((i = 0; ; i++)); do
        ssh_vm 120 true && break
        [ "$i" -lt 20 ] || die "no ssh to $NAME after 20 tries" 1
        sleep 15
    done
    # The startup-script may still be starting.
    for ((i = 0; ; i++)); do
        CHECK="$(ssh_vm 120 "sudo /var/lib/runux/watchdog.sh --check" || true)"
        grep -q "loop=running" <<< "$CHECK" && grep -q "get_http=200" <<< "$CHECK" \
            && grep -q "delete_perm=granted" <<< "$CHECK" && break
        # A definite "missing" (HTTP 200 without it) will not change by
        # waiting: stop now (the trap deletes). "unknown" (any other HTTP
        # status) may be transient: retry it like the rest.
        grep -q "loop=running" <<< "$CHECK" && grep -q "get_http=200" <<< "$CHECK" \
            && grep -q "delete_perm=missing" <<< "$CHECK" \
            && die "the VM's service account lacks tpu.nodes.delete, so the watchdog could not delete it: $(tr '\n' ' ' <<< "$CHECK")" 1
        if [ "$i" -ge 8 ]; then
            grep -q "delete_perm=unknown" <<< "$CHECK" \
                && die "cannot tell whether the VM's service account holds tpu.nodes.delete (testIamPermissions did not answer HTTP 200; is the Cloud Resource Manager API enabled?): $(tr '\n' ' ' <<< "$CHECK")" 1
            die "watchdog not running, cannot read its node, or lacks tpu.nodes.delete: $(tr '\n' ' ' <<< "$CHECK")" 1
        fi
        sleep 15
    done
    echo "run_session: watchdog: $(tr '\n' ' ' <<< "$CHECK")"
else
    ssh_vm 120 true
    ssh_vm 120 "sudo /var/lib/runux/watchdog.sh --check"
fi

scp_vm "$BUNDLE" "$NAME:runux-bundle.tar.gz"
EXP_STATUS=0
ssh_vm "$(remaining)" "set -e; rm -rf runux runux-results; mkdir runux; tar -xzf runux-bundle.tar.gz -C runux; \
bash runux/scripts/tpu/bootstrap.sh --sums-sha256 $SUMS_SHA > runux-bootstrap.log 2>&1 || { tail -40 runux-bootstrap.log; exit 1; }; \
tail -5 runux-bootstrap.log; bash runux/scripts/tpu/experiment.sh --out runux-results $EXPERIMENT_ARGS" || EXP_STATUS=$?
echo "run_session: experiment exit status $EXP_STATUS"

# 5. Results, whatever the status.
ssh_vm 300 "mkdir -p runux-results; cp runux-bootstrap.log runux-results/ 2>/dev/null; tar -czf runux-results.tar.gz runux-results" || true
if [ "$DRY" -eq 1 ]; then
    scp_vm "$NAME:runux-results.tar.gz" "$RESULTS/runux-results.tar.gz"
    echo "run_session: dry run: nothing was created; results would go to $RESULTS"
    exit 0
fi
mkdir -p "$RESULTS"
scp_vm "$NAME:runux-results.tar.gz" "$RESULTS/runux-results.tar.gz" || true
if [ -f "$RESULTS/runux-results.tar.gz" ]; then
    tar -xzf "$RESULTS/runux-results.tar.gz" -C "$RESULTS"
    echo "run_session: results in $RESULTS/runux-results"
else
    echo "run_session: no results downloaded" >&2
    EXP_STATUS=1
fi
cat > "$RESULTS/session.json" <<EOF
{"name": "$NAME", "project": "$PROJECT", "zone": "$ZONE", "accelerator": "$ACCELERATOR", "version": "$VERSION",
 "spot": true, "price_per_hour_usd": $PRICE, "max_hours": $MAX_HOURS, "estimate_usd": $COST, "budget_usd": $BUDGET,
 "start_unix": $START, "deadline_unix": $DEADLINE, "experiment_status": $EXP_STATUS}
EOF
[ "$EXP_STATUS" -eq 0 ] || exit 1

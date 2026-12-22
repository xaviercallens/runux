#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Run ON the TPU VM after bootstrap.sh, from the unpacked session bundle
# (docs/TPU_SESSION.md). Writes everything to --out, ending in results.json.
#
#   1. TorchTPU self-check (tpu_selfcheck.py): TPU present, INT8 products
#      exact on the device, round-trip time of each exact path.
#   2. RunuX default boot, the one CI runs (scripts/x86_64_boot_test.sh with
#      the prebuilt kernel), under TCG; and once more under KVM if /dev/kvm is
#      usable here (nested virtualisation is usually absent on TPU VMs).
#   3. Offload boots, alternated A, B, A, B, ... --boots of each:
#        A  the CPU server of G4 (artifacts/offload-server, every CPU of the
#           VM but the guest's): the baseline on this machine;
#        B  the TPU server tools/tpu_offload/server.py (interface below),
#           skipped, and said so, if the bundle has none.
#      The guest (artifacts/offload-guest, boot module, -smp 1) checks 100
#      random products bit for bit against kcore and times --large shapes,
#      local against offload; the host recomputes each large digest.
#
# The guest reaches the server at 10.0.2.2:PORT, which QEMU's user network
# delivers to 127.0.0.1:PORT here. The guest is the client, so no hostfwd is
# needed (hostfwd forwards host -> guest connections).
#
# Interface of tools/tpu_offload/server.py (written separately; this script
# only calls it):
#   python server.py --listen 127.0.0.1:PORT --device tpu|cpu
#   - speaks the UDP protocol of tools/offload/src/lib.rs (the guest is
#     unchanged), computes c = a b^T on the device, in float32 by default
#     (exact for these shapes, checked by its start-up self-check) or in
#     int32 with --arith int32;
#   - runs its self-check before binding the socket, prints
#     "offload-server: self-check exact (...)" then "... listening on UDP ..."
#     (the guest is only booted once "listening" is printed, at most
#     --listen-timeout s, default 600: on a TPU the self-check compiles
#     several shapes), or exits 3 after "SELF-CHECK FAILED";
#   - runs until SIGTERM;
#   - prints, like offload-server, one line per product:
#     "offload-server: computed shape=MxKxN threads=1 us=T" (T: from the
#     complete request to the encoded result), so the compute time can be
#     separated from the transport.
#
# Usage: experiment.sh --out DIR [--boots N] [--large D:D:...] [--large-samples S]
#          [--requests N] [--port P] [--accel auto|kvm|tcg] [--venv DIR]
#          [--server PATH] [--device tpu|cpu] [--guest-cpus LIST] [--timeout S]
#          [--listen-timeout S]
#          [--skip-selfcheck] [--skip-bench] [--skip-default-boot]
set -uo pipefail
BUNDLE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OUT=""
BOOTS=7
LARGE="64:128:256:512"
LARGE_SAMPLES=5
REQUESTS=100
PORT=17960
ACCEL=auto
VENV="$HOME/runux-venv"
SERVER_PY="$BUNDLE/tools/tpu_offload/server.py"
DEVICE=tpu
GUEST_CPUS=2,3
TIMEOUT=1800
LISTEN_TIMEOUT=600
SELFCHECK=1
BENCH=1
DEFAULT_BOOT=1
while [ $# -gt 0 ]; do
    case "$1" in
        --out) OUT="$2"; shift 2 ;;
        --boots) BOOTS="$2"; shift 2 ;;
        --large) LARGE="$2"; shift 2 ;;
        --large-samples) LARGE_SAMPLES="$2"; shift 2 ;;
        --requests) REQUESTS="$2"; shift 2 ;;
        --port) PORT="$2"; shift 2 ;;
        --accel) ACCEL="$2"; shift 2 ;;
        --venv) VENV="$2"; shift 2 ;;
        --server) SERVER_PY="$2"; shift 2 ;;
        --device) DEVICE="$2"; shift 2 ;;
        --guest-cpus) GUEST_CPUS="$2"; shift 2 ;;
        --timeout) TIMEOUT="$2"; shift 2 ;;
        --listen-timeout) LISTEN_TIMEOUT="$2"; shift 2 ;;
        --skip-selfcheck) SELFCHECK=0; shift ;;
        --skip-bench) BENCH=0; shift ;;
        --skip-default-boot) DEFAULT_BOOT=0; shift ;;
        *) echo "experiment: unknown argument $1" >&2; exit 2 ;;
    esac
done
[ -n "$OUT" ] || { echo "experiment: --out is required" >&2; exit 2; }
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
log() { echo "[experiment $(date -u +%T)] $*" | tee -a "$OUT/experiment.log"; }
[ -x /opt/qemu/bin/qemu-system-x86_64 ] && export PATH="/opt/qemu/bin:$PATH"
KERNEL="$BUNDLE/artifacts/x86_64_qemu_harness"
GUEST="$BUNDLE/artifacts/offload-guest"
CPU_SERVER="$BUNDLE/artifacts/offload-server"
for f in "$KERNEL" "$GUEST" "$CPU_SERVER" "$BUNDLE/scripts/x86_64_boot_test.sh"; do
    [ -f "$f" ] || { echo "experiment: missing $f" >&2; exit 1; }
done
for f in env.json pip-freeze.txt SOURCE.txt SHA256SUMS; do
    [ -f "$BUNDLE/$f" ] && cp "$BUNDLE/$f" "$OUT/"
done
PYTHON="$VENV/bin/python"
[ -x "$PYTHON" ] || PYTHON=python3
TCMALLOC=/usr/lib/x86_64-linux-gnu/libtcmalloc_minimal.so.4
PRELOAD=()
[ -f "$TCMALLOC" ] && PRELOAD=(env "LD_PRELOAD=$TCMALLOC")

# KVM if asked and usable; otherwise TCG.
KVM_OK=0
[ -r /dev/kvm ] && [ -w /dev/kvm ] && KVM_OK=1
case "$ACCEL" in
    auto) if [ "$KVM_OK" -eq 1 ]; then ACCEL=kvm; else ACCEL=tcg; fi ;;
    kvm) [ "$KVM_OK" -eq 1 ] || { echo "experiment: --accel kvm but /dev/kvm is not usable" >&2; exit 1; } ;;
    tcg) ;;
    *) echo "experiment: --accel auto|kvm|tcg" >&2; exit 2 ;;
esac
if [ "$ACCEL" = kvm ]; then ACCEL_ARGS="-accel kvm -cpu host"; else ACCEL_ARGS="-accel tcg"; fi
# RUNUX_QEMU_ARGS: more QEMU arguments for every boot (e.g. -L for a QEMU
# unpacked outside /usr in local tests).
EXTRA="${RUNUX_QEMU_ARGS:-}"
ACCEL_ARGS="$ACCEL_ARGS${EXTRA:+ $EXTRA}"
log "accelerator for the offload boots: $ACCEL (kvm usable: $KVM_OK); qemu: $(qemu-system-x86_64 --version | head -1)"
FAILED=0

# 1. Self-check.
if [ "$SELFCHECK" -eq 1 ]; then
    log "TorchTPU self-check"
    if ! timeout 1200 "${PRELOAD[@]}" "$PYTHON" "$BUNDLE/scripts/tpu/tpu_selfcheck.py" --device "$DEVICE" \
        --out "$OUT/selfcheck.json" > "$OUT/selfcheck.log" 2>&1; then
        log "self-check FAILED (see selfcheck.log); the boots go on, for the record"
        FAILED=1
    fi
    grep "^selfcheck:" "$OUT/selfcheck.log" | tee -a "$OUT/experiment.log"
fi

# 1b. Compute-only crossover (tpu_bench.py, torch_tpu) then JAX int8
# (tpu_bench_jax.py, own venv), one after the other: one process owns the TPU.
if [ "$BENCH" -eq 1 ]; then
    log "compute benchmark (torch_tpu)"
    timeout 1500 "${PRELOAD[@]}" "$PYTHON" "$BUNDLE/scripts/tpu/tpu_bench.py" --device "$DEVICE" \
        --out "$OUT/bench.json" > "$OUT/bench.log" 2>&1 || { log "bench FAILED or inexact (bench.log)"; FAILED=1; }
    tail -2 "$OUT/bench.log" | cut -c1-200 | tee -a "$OUT/experiment.log"
    if [ -x "${VENV}-jax/bin/python" ]; then
        log "compute benchmark (JAX int8)"
        timeout 1500 "${VENV}-jax/bin/python" "$BUNDLE/scripts/tpu/tpu_bench_jax.py" --out "$OUT/bench_jax.json" \
            > "$OUT/bench_jax.log" 2>&1 || log "bench_jax FAILED or inexact (bench_jax.log)"
        tail -2 "$OUT/bench_jax.log" | cut -c1-200 | tee -a "$OUT/experiment.log"
    else
        log "no JAX venv: bench_jax skipped"
    fi
fi

# 2. Default boot(s).
default_boot() {
    local name="$1" extra="$2" start status=0
    start="$(date +%s.%N)"
    RUNUX_KERNEL="$KERNEL" QEMU_EXTRA_ARGS="$extra" QEMU_PIN="$GUEST_CPUS" SERIAL_OUT="$OUT/$name.serial" \
        CARGO_TARGET_DIR="$OUT/target" TMPDIR="$OUT" \
        timeout "$TIMEOUT" "$BUNDLE/scripts/x86_64_boot_test.sh" --timeout "$TIMEOUT" > "$OUT/$name.log" 2>&1 || status=$?
    python3 -c 'import sys; print(f"{float(sys.argv[2]) - float(sys.argv[1]):.1f}")' "$start" "$(date +%s.%N)" > "$OUT/$name.seconds"
    echo "$status" > "$OUT/$name.status"
    log "$name: exit $status in $(cat "$OUT/$name.seconds") s; $(grep -a '^\[SUMMARY\]' "$OUT/$name.log" | head -1)"
    [ "$status" -eq 0 ] || FAILED=1
}
if [ "$DEFAULT_BOOT" -eq 1 ]; then
    default_boot default_tcg "$EXTRA"
    [ "$KVM_OK" -eq 0 ] || default_boot default_kvm "-accel kvm -cpu host${EXTRA:+ $EXTRA}"
fi

# 3. Offload boots.
SERVER_CPUS="$(python3 -c '
import os, sys
used = set()
for part in sys.argv[1].split(","):
    lo, _, hi = part.partition("-")
    used.update(range(int(lo), int(hi or lo) + 1))
print(",".join(str(c) for c in sorted(os.sched_getaffinity(0) - used)))' "$GUEST_CPUS")"
NLARGE="$(tr ':' '\n' <<< "$LARGE" | wc -l)"
offload_boot() {
    local name="$1" seed="$2" status=0 spid
    shift 2
    taskset -c "$SERVER_CPUS" "$@" > "$OUT/$name.server" 2>&1 &
    spid=$!
    # The server self-checks before it binds: boot the guest only once it listens.
    local waited=0
    until grep -aq listening "$OUT/$name.server"; do
        if ! kill -0 "$spid" 2> /dev/null; then
            wait "$spid" 2> /dev/null
            log "$name: FAIL (server exited before listening): $(tail -3 "$OUT/$name.server" | tr '\n' ' ')"
            echo "FAIL (server exited before listening)" > "$OUT/$name.verdict"
            FAILED=1
            return
        fi
        if [ "$waited" -ge $((LISTEN_TIMEOUT * 2)) ]; then
            kill "$spid" 2> /dev/null; wait "$spid" 2> /dev/null
            log "$name: FAIL (server not listening after $LISTEN_TIMEOUT s): $(tail -3 "$OUT/$name.server" | tr '\n' ' ')"
            echo "FAIL (server not listening after $LISTEN_TIMEOUT s)" > "$OUT/$name.verdict"
            FAILED=1
            return
        fi
        sleep 0.5
        waited=$((waited + 1))
    done
    log "$name: server up after ~$((waited / 2)) s: $(grep -a -m1 'self-check' "$OUT/$name.server" || echo 'no self-check line') | $(grep -a -m1 listening "$OUT/$name.server")"
    cut -d' ' -f1-3 /proc/loadavg > "$OUT/$name.load"
    RUNUX_KERNEL="$KERNEL" RUNUX_SMP=1 RUNUX_MODULE="$GUEST" SERIAL_OUT="$OUT/$name.serial" \
        RUNUX_CMDLINE="offload=$PORT,--seed,$seed,--window,32,--requests,$REQUESTS,--samples,3,--large,$LARGE,--large-samples,$LARGE_SAMPLES" \
        QEMU_EXTRA_ARGS="$ACCEL_ARGS -m 512" QEMU_PIN="$GUEST_CPUS" CARGO_TARGET_DIR="$OUT/target" TMPDIR="$OUT" \
        timeout "$TIMEOUT" "$BUNDLE/scripts/x86_64_boot_test.sh" --timeout "$TIMEOUT" > "$OUT/$name.log" 2>&1 || status=$?
    cut -d' ' -f1-3 /proc/loadavg >> "$OUT/$name.load"
    sleep 1.5
    kill "$spid" 2> /dev/null
    wait "$spid" 2> /dev/null
    "$GUEST" --digests "$seed" "$LARGE" > "$OUT/$name.digests"
    local verdict=exact
    if [ "$status" -ne 0 ] || ! grep -aq "G4 DONE exact=$REQUESTS/$REQUESTS large_exact=$NLARGE/$NLARGE" "$OUT/$name.log"; then
        verdict="FAIL (exit $status)"
    fi
    while read -r _ _ shape _ digest; do
        grep -aq "G4B CHECK $shape .* exact=true $digest offload_$digest" "$OUT/$name.log" || verdict="FAIL (digest $shape)"
    done < "$OUT/$name.digests"
    echo "$verdict" > "$OUT/$name.verdict"
    log "$name: $verdict; $(grep -a 'G4 DONE' "$OUT/$name.log" | head -1)"
    [ "$verdict" = exact ] || FAILED=1
}
HAVE_TPU_SERVER=0
[ -f "$SERVER_PY" ] && HAVE_TPU_SERVER=1
[ "$HAVE_TPU_SERVER" -eq 1 ] || log "no TPU server at $SERVER_PY: boots B skipped, CPU baseline only"
for ((i = 1; i <= BOOTS; i++)); do
    offload_boot "cpu$i" $((0x7B00000 + i * 7919)) "$CPU_SERVER" --listen "127.0.0.1:$PORT" --threads 0
    if [ "$HAVE_TPU_SERVER" -eq 1 ]; then
        offload_boot "tpu$i" $((0x7C00000 + i * 7919)) "${PRELOAD[@]}" "$PYTHON" "$SERVER_PY" --listen "127.0.0.1:$PORT" --device "$DEVICE"
    fi
done

python3 "$BUNDLE/scripts/tpu/summarize.py" --out "$OUT" --boots "$BOOTS" --accel "$ACCEL" --large "$LARGE" \
    --tpu-server "$HAVE_TPU_SERVER" --failed "$FAILED" | tee -a "$OUT/experiment.log"
log "results: $OUT/results.json (failed=$FAILED)"
exit "$FAILED"

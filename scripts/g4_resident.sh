#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Resident-model offload (docs/G4_OFFLOAD.md, "Resident model"), end to end:
# a RunuX guest under QEMU/KVM loads a model of L int8 matrices K x K on a
# server on the host (the weights are generated there from a seed, never
# sent), then sends inputs M x K and gets back the digest of each chain's
# final matrix. Every digest is checked against an independent host
# recomputation (tools/tpu_offload/resident_reference.py, numpy float64),
# and the guest also checks small chains itself (kcore) and compares the
# resident chain with the same chain run layer by layer as ordinary product
# requests (--naive).
#
# No accelerator is used: the servers compute on the host CPU. This script
# checks the protocol and the arithmetic, not a speed-up. "jax-cpu" runs the
# TPU server's JAX code on JAX's CPU backend (the "JAX CPU simulator").
#
# Usage: scripts/g4_resident.sh [--boots N] [--loss-boots N] [--shape L:K:M]
#                               [--naive L:K:M] [--chains N]
#                               [--server python|jax-cpu|rust] [--python PY]
#                               [--cpu C] [--server-cpu C]
#   --boots N       boots without injected losses (default 1)
#   --loss-boots N  boots with injected losses: the server drops every 13th
#                   datagram received and every 17th sent (default 1)
#   --shape         the resident chain (default 4:512:32)
#   --naive         the shape of the layer-by-layer comparison (default
#                   2:512:32; K and M at most 512; "none" to skip)
#   --chains N      chains per boot (default 3)
#   --server        python (default: tools/tpu_offload/server.py --resident,
#                   numpy engine), jax-cpu (server.py --resident --device
#                   jax-cpu: the TPU code path on JAX's CPU backend; --python
#                   must import jax) or rust (offload-server)
#   --python PY     interpreter of the Python server and of the reference
#                   (default python3; needs numpy)
# Environment: G4_PORT (default 17950), QEMU_LOCK (a file: each boot holds an
#   flock on it), QEMU_DATA_DIR as for the boot scripts.
set -euo pipefail
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BOOTS=1
LOSS_BOOTS=1
SHAPE=4:512:32
NAIVE=2:512:32
CHAINS=3
SERVER_KIND=python
PYTHON=python3
CPU=2
SERVER_CPU=3
MODEL_SEED=1592590337
while [ $# -gt 0 ]; do
    case "$1" in
        --boots) BOOTS="$2"; shift 2 ;;
        --loss-boots) LOSS_BOOTS="$2"; shift 2 ;;
        --shape) SHAPE="$2"; shift 2 ;;
        --naive) NAIVE="$2"; shift 2 ;;
        --chains) CHAINS="$2"; shift 2 ;;
        --server) SERVER_KIND="$2"; shift 2 ;;
        --python) PYTHON="$2"; shift 2 ;;
        --cpu) CPU="$2"; shift 2 ;;
        --server-cpu) SERVER_CPU="$2"; shift 2 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
[ -w /dev/kvm ] || { echo "ERROR: /dev/kvm is not writable" >&2; exit 1; }
IFS=: read -r LAYERS K M <<< "$SHAPE"
PORT="${G4_PORT:-17950}"
TARGET="${CARGO_TARGET_DIR:-$REPO/target}"
export CARGO_TARGET_DIR="$TARGET"
mkdir -p "$TARGET/g4"
OUT="$(mktemp -d "$TARGET/g4/resident-XXXXXX")"
REF="$REPO/tools/tpu_offload/resident_reference.py"

(cd "$REPO" && cargo build --release -q -p runux-offload --bin offload-server)
case "$SERVER_KIND" in
    rust) SERVER=("$TARGET/release/offload-server" --threads 2) ;;
    python) SERVER=("$PYTHON" "$REPO/tools/tpu_offload/server.py" --resident) ;;
    jax-cpu) SERVER=("$PYTHON" "$REPO/tools/tpu_offload/server.py" --resident --device jax-cpu) ;;
    *) echo "unknown server: $SERVER_KIND" >&2; exit 2 ;;
esac
# The Python servers' start-up self-check; this fails early.
[ "$SERVER_KIND" = rust ] || "${SERVER[@]}" --self-check-only
(cd "$REPO" && RUSTFLAGS="-C target-feature=+crt-static -C relocation-model=static -C link-arg=-Wl,--image-base=0x400000" \
    CARGO_TARGET_DIR="$TARGET/g4/guest" cargo build --release -q -p runux-offload --bin offload-guest \
    --target x86_64-unknown-linux-gnu)
GUEST="$TARGET/g4/guest/x86_64-unknown-linux-gnu/release/offload-guest"
echo "guest sha256: $(sha256sum "$GUEST" | cut -d' ' -f1); server: ${SERVER[*]}" | tee "$OUT/SOURCE.txt"

# One boot: $1 names it, $2 is the input seed, further arguments go to the server.
boot() {
    local name="$1" seed="$2" status=0 spec
    shift 2
    spec="$PORT,--resident,$SHAPE,--chains,$CHAINS,--seed,$seed,--model-seed,$MODEL_SEED"
    [ "$NAIVE" = none ] || spec="$spec,--naive,$NAIVE"
    taskset -c "$SERVER_CPU" "${SERVER[@]}" --listen "127.0.0.1:$PORT" "$@" > "$OUT/$name.server" 2>&1 &
    local spid=$!
    local lock=()
    if [ -n "${QEMU_LOCK:-}" ]; then lock=(flock "$QEMU_LOCK"); fi
    for _ in $(seq 1200); do
        grep -q "listening" "$OUT/$name.server" 2>/dev/null && break
        kill -0 "$spid" 2>/dev/null || { cat "$OUT/$name.server" >&2; exit 1; }
        sleep 0.1
    done
    RUNUX_CMDLINE="offload=$spec" RUNUX_MODULE="$GUEST" SERIAL_OUT="$OUT/$name.serial" \
        QEMU_EXTRA_ARGS="-enable-kvm -cpu host -m 512" QEMU_PIN="$CPU" TMPDIR="$OUT" \
        "${lock[@]}" "$REPO/scripts/x86_64_boot_test.sh" --timeout 600 > "$OUT/$name.log" 2>&1 || status=$?
    sleep 1.5
    kill "$spid"
    wait "$spid" 2>/dev/null || true
    local ok=1
    if [ "$status" -ne 0 ] || ! grep -aq "G4R DONE ok=true chains=$CHAINS/$CHAINS" "$OUT/$name.log"; then ok=0; fi
    # The digests against the host's own recomputation.
    "$PYTHON" "$REF" --layers "$LAYERS" --k "$K" --m "$M" --model-seed "$MODEL_SEED" --seed "$seed" \
        --chains "$CHAINS" --check "$OUT/$name.log" > "$OUT/$name.ref" 2>&1 || ok=0
    if [ "$ok" -ne 1 ]; then
        echo "G4R FAIL: boot $name (exit $status), see $OUT/$name.log and $OUT/$name.ref" >&2
        grep -a "G4R \|\[G4\]" "$OUT/$name.log" >&2 || tail -30 "$OUT/$name.log" >&2
        cat "$OUT/$name.ref" >&2
        exit 1
    fi
    grep -a "G4R LOAD\|G4R BENCH\|G4R NAIVE\|G4R DONE" "$OUT/$name.log" | sed "s/^.*G4R/$name: G4R/"
    grep "REFCHECK" "$OUT/$name.ref" | sed "s/^/$name: /"
}

n=0
FIRST=""
for ((i = 1; i <= LOSS_BOOTS; i++)); do
    n=$((n + 1)); boot "loss$i" $((0x7D00000 + n)) --drop-in 13 --drop-out 17
    FIRST="${FIRST:-loss$i:$((0x7D00000 + n))}"
done
for ((i = 1; i <= BOOTS; i++)); do
    n=$((n + 1)); boot "clean$i" $((0x7D00000 + n))
    FIRST="${FIRST:-clean$i:$((0x7D00000 + n))}"
done
[ -n "$FIRST" ] || { echo "no boot requested" >&2; exit 2; }

# The check can fail: one digest of the first boot's log changed by one bit
# must be refused by the reference.
"$PYTHON" - "$OUT/${FIRST%%:*}.log" "$OUT/corrupted.log" <<'PY'
import re, sys
text = open(sys.argv[1], errors="replace").read()
m = re.search(r"(G4R CHAIN index=0 .*? digest=0x)([0-9a-f]{16})", text)
open(sys.argv[2], "w").write(text.replace(m.group(0), m.group(1) + f"{int(m.group(2), 16) ^ 1:016x}", 1))
PY
if "$PYTHON" "$REF" --layers "$LAYERS" --k "$K" --m "$M" --model-seed "$MODEL_SEED" --seed "${FIRST#*:}" \
    --chains "$CHAINS" --check "$OUT/corrupted.log" > "$OUT/corrupted.ref" 2>&1; then
    echo "G4R FAIL: a corrupted digest was not caught ($OUT/corrupted.ref)" >&2
    exit 1
fi
echo "corrupted digest caught: $(grep -m1 problem "$OUT/corrupted.ref")"
echo "G4R PASS: $((LOSS_BOOTS + BOOTS)) boots ($SERVER_KIND server), every chain digest equal to the host reference; logs in $OUT"

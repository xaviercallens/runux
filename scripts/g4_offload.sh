#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Step G4 (docs/CHANTIER_GPU_TPU.md, docs/G4_OFFLOAD.md): a RunuX guest sends
# INT8 matrix products to a server on the host and checks every result bit
# for bit against kcore::int8::matmul_i8, computed in the guest.
#
# Network: QEMU user networking (slirp). The guest sends to 10.0.2.2:PORT,
# which slirp delivers to 127.0.0.1:PORT on the host: no port forward, no
# tap device, no root, nothing reachable from outside the host.
#
# The server computes on the host CPU. It is not an accelerator; the timing
# shows the cost of the round trip, not a speed-up.
#
# Usage: scripts/g4_offload.sh [--loss-boots N] [--boots N] [--requests R]
#                               [--samples S] [--cpu C] [--server-cpu C]
#   --loss-boots N  boots with injected losses (server drops every 13th
#                   datagram received and every 17th sent; default 3)
#   --boots N       boots without injected losses, for timing (default 7)
#   --requests R    random products checked per boot (default 100)
#   --samples S     timing samples per shape and boot (default 31)
#   --cpu C         host CPU for the VM (default 2); --server-cpu (default 3)
# Environment: G4_PORT (default 17940), QEMU_DATA_DIR as for the boot scripts,
#   QEMU_LOCK (a file: each boot holds an flock on it, on a shared machine).
# Needs /dev/kvm, qemu-system-x86_64, grub-mkrescue and a static glibc for
# the x86_64-unknown-linux-gnu target.
set -euo pipefail
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LOSS_BOOTS=3
BOOTS=7
REQUESTS=100
SAMPLES=31
CPU=2
SERVER_CPU=3
while [ $# -gt 0 ]; do
    case "$1" in
        --loss-boots) LOSS_BOOTS="$2"; shift 2 ;;
        --boots) BOOTS="$2"; shift 2 ;;
        --requests) REQUESTS="$2"; shift 2 ;;
        --samples) SAMPLES="$2"; shift 2 ;;
        --cpu) CPU="$2"; shift 2 ;;
        --server-cpu) SERVER_CPU="$2"; shift 2 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
[ -w /dev/kvm ] || { echo "ERROR: /dev/kvm is not writable" >&2; exit 1; }
PORT="${G4_PORT:-17940}"
TARGET="${CARGO_TARGET_DIR:-$REPO/target}"
export CARGO_TARGET_DIR="$TARGET"
mkdir -p "$TARGET/g4"
OUT="$(mktemp -d "$TARGET/g4/run-XXXXXX")"

# 1. The server (host) and the guest program (static, linked where RunuX
# loads programs, as H3's worker). The guest is built for plain x86-64: RunuX
# enables SSE but not AVX.
(cd "$REPO" && cargo build --release -q -p runux-offload --bin offload-server --bin offload-guest)
SERVER="$TARGET/release/offload-server"
(cd "$REPO" && RUSTFLAGS="-C target-feature=+crt-static -C relocation-model=static -C link-arg=-Wl,--image-base=0x400000" \
    CARGO_TARGET_DIR="$TARGET/g4/guest" cargo build --release -q -p runux-offload --bin offload-guest \
    --target x86_64-unknown-linux-gnu)
GUEST="$TARGET/g4/guest/x86_64-unknown-linux-gnu/release/offload-guest"
echo "guest sha256: $(sha256sum "$GUEST" | cut -d' ' -f1)" | tee "$OUT/SOURCE.txt"
echo "source: $(git -C "$REPO" rev-parse --short HEAD), $(git -C "$REPO" status --short | wc -l) changed files" | tee -a "$OUT/SOURCE.txt"

# One boot: $1 names it, further arguments go to the server.
boot() {
    local name="$1"
    shift
    taskset -c "$SERVER_CPU" "$SERVER" --listen "127.0.0.1:$PORT" "$@" > "$OUT/$name.server" 2>&1 &
    local spid=$! status=0
    local lock=()
    if [ -n "${QEMU_LOCK:-}" ]; then lock=(flock "$QEMU_LOCK"); fi
    cut -d' ' -f1 /proc/loadavg > "$OUT/$name.load"
    # The kernel runs its whole test suite first, then the guest program.
    RUNUX_CMDLINE="offload=$PORT" RUNUX_MODULE="$GUEST" SERIAL_OUT="$OUT/$name.serial" \
        QEMU_EXTRA_ARGS="-enable-kvm -cpu host -m 512" QEMU_PIN="$CPU" TMPDIR="$OUT" \
        "${lock[@]}" "$REPO/scripts/x86_64_boot_test.sh" --timeout 600 > "$OUT/$name.log" 2>&1 || status=$?
    sleep 1.5 # the server prints its counters at most once a second
    kill "$spid"
    wait "$spid" 2>/dev/null || true
    if [ "$status" -ne 0 ] || ! grep -aq "G4 DONE exact=$REQUESTS/$REQUESTS" "$OUT/$name.log"; then
        echo "G4 FAIL: boot $name, see $OUT/$name.log" >&2
        grep -a "G4 \|\[G4\]" "$OUT/$name.log" >&2 || tail -30 "$OUT/$name.log" >&2
        exit 1
    fi
    grep -a "G4 CHECK" "$OUT/$name.log" | sed "s/^/$name: /"
    tail -1 "$OUT/$name.server" | sed "s/^/$name: /"
}

for ((i = 1; i <= LOSS_BOOTS; i++)); do
    boot "loss$i" --drop-in 13 --drop-out 17
done
for ((i = 1; i <= BOOTS; i++)); do
    boot "clean$i"
done

python3 - "$OUT" "$LOSS_BOOTS" "$BOOTS" <<'PY' | tee "$OUT/G4_RESULT.md"
import re, statistics, sys
out, nloss, nclean = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
def fields(line):
    return dict(re.findall(r"(\w+)=([^\s]+)", line))
def lines(name, tag):
    text = open(f"{out}/{name}.log", errors="replace").read()
    return [fields(l) for l in text.splitlines() if l.startswith(tag)]
print("| boot | injected losses | exact | guest polls | request chunks resent | server: injected drops in/out | host load (1 min) |")
print("|---|---|---|---|---|---|---|")
names = [f"loss{i}" for i in range(1, nloss + 1)] + [f"clean{i}" for i in range(1, nclean + 1)]
for name in names:
    c = lines(name, "G4 CHECK")[0]
    s = open(f"{out}/{name}.server").read()
    drops = re.findall(r"injected-drops in (\d+) out (\d+)", s)
    din, dout = drops[-1] if drops else ("?", "?")
    load = open(f"{out}/{name}.load").read().strip()
    print(f"| {name} | {'yes' if name.startswith('loss') else 'no'} | {c['exact']}/{c['requests']} | {c['polls']} "
          f"| {c['request_chunks_resent']} | {din}/{dout} | {load} |")
print()
if nclean:
    print("Timing, boots without injected losses: median over boots of the per-boot medians, (range of the per-boot medians).")
    print()
    print("| shape | local kcore µs | offload µs | local GMAC/s | offload GMAC/s | offload / local |")
    print("|---|---|---|---|---|---|")
    clean = [f"clean{i}" for i in range(1, nclean + 1)]
    shapes = [b["shape"] for b in lines(clean[0], "G4 BENCH")]
    for shape in shapes:
        rows = [next(b for b in lines(n, "G4 BENCH") if b["shape"] == shape) for n in clean]
        loc = [float(r["local_us_median"]) for r in rows]
        off = [float(r["offload_us_median"]) for r in rows]
        lg = [float(r["local_gmacs"]) for r in rows]
        og = [float(r["offload_gmacs"]) for r in rows]
        ratio = [o / l for o, l in zip(off, loc)]
        print(f"| {shape} | {statistics.median(loc):.2f} ({min(loc):.2f}-{max(loc):.2f}) "
              f"| {statistics.median(off):.1f} ({min(off):.1f}-{max(off):.1f}) "
              f"| {statistics.median(lg):.3f} | {statistics.median(og):.3f} "
              f"| {statistics.median(ratio):.2f} ({min(ratio):.2f}-{max(ratio):.2f}) |")
    pings = [float(lines(n, "G4 PING")[0]["rtt_us_median"]) for n in clean]
    print()
    print(f"Empty round trip (Hello/Welcome): median {statistics.median(pings):.1f} µs, "
          f"per-boot medians {min(pings):.1f}-{max(pings):.1f} µs.")
PY
echo "G4 PASS: $((LOSS_BOOTS + BOOTS)) boots, every result bit-exact; logs in $OUT"

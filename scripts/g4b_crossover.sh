#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Step G4b (docs/G4_OFFLOAD.md): is there a product size where offloading an
# INT8 matrix product from a RunuX guest to the host beats computing it in
# the guest? Extends G4 (scripts/g4_offload.sh) to shapes up to 512x512x512,
# sent in bursts of a bounded window, a multi-threaded host server, and local
# compute on every CPU of the guest (APs, smp_rows.rs).
#
# The server computes on the host CPU. It is not an accelerator.
#
# Boots, all under KVM, each holding the QEMU lock if QEMU_LOCK is set:
#   1. --loss-boots (3): guest -smp 1, multi-threaded server dropping every
#      13th datagram received and every 17th sent; every shape of --large
#      checked once. Correctness only.
#   2. --boots (7) pairs, alternated: guest -smp 1 against the single-threaded
#      server (A), then against the multi-threaded server (B), A, B, ...
#      --large-samples (7) samples per shape and boot, local and offload
#      alternating inside the boot.
#   3. --boots (7) boots of the kernel's g4local= mode at -smp --ap-smp (4):
#      the same products on CPU 0 alone and on every CPU, alternated.
# Every product is compared bit for bit with kcore in the guest; the digest
# of every large product is also recomputed here on the host from the seed.
#
# Usage: scripts/g4b_crossover.sh [--loss-boots N] [--boots N] [--large D:D:...]
#          [--large-samples S] [--window W] [--cpu C] [--server-cpu C]
#          [--ap-smp N] [--ap-cpus LIST] [--mt-threads T] [--no-ap]
#   --cpu C          host CPU list for the -smp 1 guest: its vCPU and QEMU's
#                    I/O thread (default 4,5)
#   --server-cpu C   host CPU of the single-threaded server (default 6)
#   --mt-threads T   threads of the multi-threaded server (default: one per
#                    host CPU it runs on); it runs on every host CPU but
#                    those of --cpu, so that it does not take QEMU's
#   --ap-cpus LIST   host CPUs for the -smp N guest: vCPU n on the n-th, QEMU's
#                    other threads on the next (default 3-7)
#   --no-ap          skip the boots of step 3
# Environment: G4_PORT (default 17950), QEMU_DATA_DIR as for the boot
#   scripts, QEMU_LOCK (a file: each boot holds an flock on it).
set -euo pipefail
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LOSS_BOOTS=3
BOOTS=7
LARGE="64:96:128:192:256:384:512"
LARGE_SAMPLES=7
WINDOW=32
CPU=4,5
SERVER_CPU=6
AP_SMP=4
AP_CPUS=3-7
MT_THREADS=""
AP=1
while [ $# -gt 0 ]; do
    case "$1" in
        --loss-boots) LOSS_BOOTS="$2"; shift 2 ;;
        --boots) BOOTS="$2"; shift 2 ;;
        --large) LARGE="$2"; shift 2 ;;
        --large-samples) LARGE_SAMPLES="$2"; shift 2 ;;
        --window) WINDOW="$2"; shift 2 ;;
        --cpu) CPU="$2"; shift 2 ;;
        --server-cpu) SERVER_CPU="$2"; shift 2 ;;
        --ap-smp) AP_SMP="$2"; shift 2 ;;
        --ap-cpus) AP_CPUS="$2"; shift 2 ;;
        --mt-threads) MT_THREADS="$2"; shift 2 ;;
        --no-ap) AP=0; shift ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
[ -w /dev/kvm ] || { echo "ERROR: /dev/kvm is not writable" >&2; exit 1; }
PORT="${G4_PORT:-17950}"
# Host CPUs of the multi-threaded server: all but the guest's.
MT_CPUS="$(python3 -c '
import os, sys
used = set()
for part in sys.argv[1].split(","):
    lo, _, hi = part.partition("-")
    used.update(range(int(lo), int(hi or lo) + 1))
print(",".join(str(c) for c in sorted(os.sched_getaffinity(0) - used)))' "$CPU")"
[ -n "$MT_CPUS" ] || { echo "ERROR: no host CPU left for the server" >&2; exit 1; }
MT_THREADS="${MT_THREADS:-$(tr ',' '\n' <<< "$MT_CPUS" | wc -l)}"
TARGET="${CARGO_TARGET_DIR:-$REPO/target}"
export CARGO_TARGET_DIR="$TARGET"
mkdir -p "$TARGET/g4b"
OUT="$(mktemp -d "$TARGET/g4b/run-XXXXXX")"

# The server is a host program: built for this host's CPU (AVX2 where there
# is one), as a real service would be. The guest is built for plain x86-64:
# RunuX enables SSE but not AVX.
(cd "$REPO" && RUSTFLAGS="-C target-cpu=native" CARGO_TARGET_DIR="$TARGET/g4b/host" \
    cargo build --release -q -p runux-offload --bin offload-server --bin offload-guest)
SERVER="$TARGET/g4b/host/release/offload-server"
HOSTTOOL="$TARGET/g4b/host/release/offload-guest"
(cd "$REPO" && RUSTFLAGS="-C target-feature=+crt-static -C relocation-model=static -C link-arg=-Wl,--image-base=0x400000" \
    CARGO_TARGET_DIR="$TARGET/g4/guest" cargo build --release -q -p runux-offload --bin offload-guest \
    --target x86_64-unknown-linux-gnu)
GUEST="$TARGET/g4/guest/x86_64-unknown-linux-gnu/release/offload-guest"
{
    echo "guest sha256: $(sha256sum "$GUEST" | cut -d' ' -f1)"
    echo "source: $(git -C "$REPO" rev-parse --short HEAD), $(git -C "$REPO" status --short | wc -l) changed files"
    echo "host: $(nproc) CPUs, $(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2-)"
    echo "guest -smp 1 on host CPUs $CPU; server ST on $SERVER_CPU; server MT on $MT_CPUS, $MT_THREADS threads; window $WINDOW"
} | tee "$OUT/SOURCE.txt"

LOCK=()
if [ -n "${QEMU_LOCK:-}" ]; then LOCK=(flock "$QEMU_LOCK"); fi

# Expand a CPU list ("4,5" or "3-7") to one CPU per word.
cpus_of() {
    python3 -c '
import sys
out = []
for part in sys.argv[1].split(","):
    lo, _, hi = part.partition("-")
    out += range(int(lo), int(hi or lo) + 1)
print(" ".join(map(str, out)))' "$1"
}

# Pin the threads of the QEMU started for boot directory $1 (its ISO lies
# there): vCPU n ("CPU n/KVM") on the n-th CPU of $2, every other thread on
# the CPU after the last vCPU's (if $2 has one more), and log it to $3. QEMU's
# own pinning (QEMU_PIN) gives the whole process the list; without this,
# the spinning vCPU and the I/O thread that runs the user network can land on
# the same CPU, which made the transport two to five times slower in some
# boots and not in others.
pin_qemu() {
    local dir="$1" nvcpu="$2" log="$3" pid="" t tid comm n
    local cpus
    read -r -a cpus <<< "$(cpus_of "$4")"
    # QEMU starts once the boot script has built the ISO and got the lock.
    for ((t = 0; t < 12000; t++)); do
        pid="$(pgrep -f "^qemu-system-x86_64 .*$dir" | head -1 || true)"
        if [ -n "$pid" ] && [ "$(grep -l '^CPU [0-9]*/KVM$' /proc/"$pid"/task/*/comm 2>/dev/null | wc -l)" -ge "$nvcpu" ]; then
            break
        fi
        pid=""
        sleep 0.1
    done
    [ -n "$pid" ] || { echo "no QEMU found to pin" > "$log"; return; }
    for tid in /proc/"$pid"/task/*; do
        comm="$(cat "$tid/comm" 2>/dev/null || true)"
        if [[ "$comm" =~ ^CPU\ ([0-9]+)/KVM$ ]]; then
            n="${BASH_REMATCH[1]}"
            taskset -pc "${cpus[$((n % ${#cpus[@]}))]}" "${tid##*/}" > /dev/null 2>&1 || true
        elif [ "${#cpus[@]}" -gt "$nvcpu" ]; then
            taskset -pc "${cpus[$nvcpu]}" "${tid##*/}" > /dev/null 2>&1 || true
        fi
    done
    for tid in /proc/"$pid"/task/*; do
        echo "$(cat "$tid/comm" 2>/dev/null) $(taskset -pc "${tid##*/}" 2>/dev/null | sed 's/.*: //')"
    done > "$log"
}

# One offload boot. $1 names it, $2 is the seed, $3 the guest's extra
# arguments (comma-separated), the rest goes to the server, run under
# taskset $SPIN.
offload_boot() {
    local name="$1" seed="$2" extra="$3"
    shift 3
    "${SPIN[@]}" "$SERVER" --listen "127.0.0.1:$PORT" "$@" > "$OUT/$name.server" 2>&1 &
    local spid=$! status=0
    cut -d' ' -f1-3 /proc/loadavg > "$OUT/$name.load"
    mkdir -p "$OUT/$name.tmp"
    pin_qemu "$OUT/$name.tmp" 1 "$OUT/$name.pin" "$CPU" &
    local pinner=$!
    RUNUX_SMP=1 RUNUX_CMDLINE="offload=$PORT,--seed,$seed,--window,$WINDOW,--large,$LARGE,$extra" \
        RUNUX_MODULE="$GUEST" SERIAL_OUT="$OUT/$name.serial" \
        QEMU_EXTRA_ARGS="-enable-kvm -cpu host -m 512 -name g4b,debug-threads=on" QEMU_PIN="$CPU" TMPDIR="$OUT/$name.tmp" \
        "${LOCK[@]}" "$REPO/scripts/x86_64_boot_test.sh" --timeout 900 > "$OUT/$name.log" 2>&1 || status=$?
    kill "$pinner" 2>/dev/null || true
    wait "$pinner" 2>/dev/null || true
    cut -d' ' -f1-3 /proc/loadavg >> "$OUT/$name.load"
    sleep 1.5 # the server prints its counters at most once a second
    kill "$spid"
    wait "$spid" 2>/dev/null || true
    "$HOSTTOOL" --digests "$seed" "$LARGE" > "$OUT/$name.digests"
    local nlarge
    nlarge="$(tr ':' '\n' <<< "$LARGE" | wc -l)"
    if [ "$status" -ne 0 ] || ! grep -aq "G4 DONE exact=100/100 large_exact=$nlarge/$nlarge" "$OUT/$name.log"; then
        echo "G4B FAIL: boot $name, see $OUT/$name.log" >&2
        grep -a "G4 \|G4B \|\[G4\]" "$OUT/$name.log" >&2 || tail -30 "$OUT/$name.log" >&2
        exit 1
    fi
    # The guest's digests must be the host's, shape by shape.
    while read -r _ _ shape _ digest; do
        if ! grep -aq "G4B CHECK $shape .* exact=true $digest offload_$digest" "$OUT/$name.log"; then
            echo "G4B FAIL: boot $name, $shape: host $digest differs from the guest's" >&2
            grep -a "G4B CHECK $shape" "$OUT/$name.log" >&2
            exit 1
        fi
    done < "$OUT/$name.digests"
    echo "$name: exact, $(grep -a 'G4 DONE' "$OUT/$name.log"), host digests equal; load $(tr '\n' ' ' < "$OUT/$name.load"); threads: $(sort "$OUT/$name.pin" 2>/dev/null | uniq -c | tr -s ' \n' ' ')"
}

seed_of() { echo $((0x6B40000 + $1 * 7919 + RANDOM)); }

SPIN=(taskset -c "$SERVER_CPU")
for ((i = 1; i <= LOSS_BOOTS; i++)); do
    SPIN=(taskset -c "$MT_CPUS")
    offload_boot "loss$i" "$(seed_of "$i")" "--large-samples,1" --threads "$MT_THREADS" --drop-in 13 --drop-out 17
done
for ((i = 1; i <= BOOTS; i++)); do
    SPIN=(taskset -c "$SERVER_CPU")
    offload_boot "st$i" "$(seed_of $((100 + i)))" "--large-samples,$LARGE_SAMPLES" --threads 1
    SPIN=(taskset -c "$MT_CPUS")
    offload_boot "mt$i" "$(seed_of $((200 + i)))" "--large-samples,$LARGE_SAMPLES" --threads "$MT_THREADS"
done

# Local compute on every CPU of the guest: the kernel's g4local= mode.
"$HOSTTOOL" --job-digests "$LARGE" > "$OUT/job.digests"
for ((i = 1; i <= BOOTS * AP; i++)); do
    name="ap$i"
    cut -d' ' -f1-3 /proc/loadavg > "$OUT/$name.load"
    status=0
    mkdir -p "$OUT/$name.tmp"
    pin_qemu "$OUT/$name.tmp" "$AP_SMP" "$OUT/$name.pin" "$AP_CPUS" &
    pinner=$!
    RUNUX_SMP="$AP_SMP" RUNUX_CMDLINE="g4local=$LARGE" SERIAL_OUT="$OUT/$name.serial" \
        QEMU_EXTRA_ARGS="-enable-kvm -cpu host -m 512 -name g4b,debug-threads=on" QEMU_PIN="$AP_CPUS" TMPDIR="$OUT/$name.tmp" \
        "${LOCK[@]}" "$REPO/scripts/x86_64_boot_test.sh" --timeout 900 > "$OUT/$name.log" 2>&1 || status=$?
    kill "$pinner" 2>/dev/null || true
    wait "$pinner" 2>/dev/null || true
    cut -d' ' -f1-3 /proc/loadavg >> "$OUT/$name.load"
    nlarge="$(tr ':' '\n' <<< "$LARGE" | wc -l)"
    if [ "$status" -ne 0 ] || [ "$(grep -ac '^\[G4B\] local .* equal=true$' "$OUT/$name.log")" -ne "$nlarge" ]; then
        echo "G4B FAIL: boot $name, see $OUT/$name.log" >&2
        grep -a "G4B" "$OUT/$name.log" >&2 || tail -30 "$OUT/$name.log" >&2
        exit 1
    fi
    while read -r _ _ shape digest; do
        if ! grep -aq "^\[G4B\] local $shape cpus=$AP_SMP .* $digest equal=true" "$OUT/$name.log"; then
            echo "G4B FAIL: boot $name, $shape: host $digest differs from the guest's" >&2
            exit 1
        fi
    done < "$OUT/job.digests"
    echo "$name: $nlarge shapes exact on $AP_SMP CPUs, host digests equal; load $(tr '\n' ' ' < "$OUT/$name.load"); threads: $(sort "$OUT/$name.pin" 2>/dev/null | uniq -c | tr -s ' \n' ' ')"
done

python3 - "$OUT" "$LOSS_BOOTS" "$BOOTS" "$AP" <<'PY' | tee "$OUT/G4B_RESULT.md"
import re, statistics, sys
out, nloss, nboots, with_ap = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4] == "1"
def fields(line):
    return dict(re.findall(r"(\w+)=([^\s]+)", line))
def lines(name, tag, ext="log"):
    text = open(f"{out}/{name}.{ext}", errors="replace").read()
    return [fields(l) for l in text.splitlines() if l.startswith(tag)]
def med(v):
    return statistics.median(v)
def fmt(v, d=1):
    return f"{med(v):.{d}f} ({min(v):.{d}f}-{max(v):.{d}f})"
def load(name):
    vals = [float(l.split()[0]) for l in open(f"{out}/{name}.load")]
    return vals
st = [f"st{i}" for i in range(1, nboots + 1)]
mt = [f"mt{i}" for i in range(1, nboots + 1)]
ap = [f"ap{i}" for i in range(1, nboots + 1)]
print("Correctness: every boot below had 100/100 small products and every large shape bit-exact in the guest, "
      "and the guest's digests equal to the host's.")
print()
print("| boot | large shapes exact | guest polls (large) | request chunks resent (large) | host load before/after (1 min) |")
print("|---|---|---|---|---|")
for name in [f"loss{i}" for i in range(1, nloss + 1)] + st + mt:
    rows = lines(name, "G4B BENCH")
    done = lines(name, "G4 DONE")[0]
    l = load(name)
    print(f"| {name} | {done['large_exact']} | {sum(int(r['polls']) for r in rows)} "
          f"| {sum(int(r['request_chunks_resent']) for r in rows)} | {l[0]:.2f}/{l[-1]:.2f} |")
if not nboots:
    sys.exit(0)
print()
print("Timing: median over boots of the per-boot medians, (range of the per-boot medians), microseconds.")
print("Local = kcore in the guest, one vCPU, SSE2. ST/MT = offload to the single-/multi-threaded host server.")
print()
print("| shape | local | offload ST | offload MT | server compute ST | server compute MT | MT / local | crossover? |")
print("|---|---|---|---|---|---|---|---|")
shapes = [b["shape"] for b in lines(st[0], "G4B BENCH")]
def per_boot(names, shape, key):
    return [float(next(b for b in lines(n, "G4B BENCH") if b["shape"] == shape)[key]) for n in names]
def server_compute(names, shape):
    v = []
    for n in names:
        t = [float(c["us"]) for c in lines(n, "offload-server: computed", "server") if c["shape"] == shape]
        if t:
            v.append(med(t))
    return v
summary = {}
for shape in shapes:
    loc = per_boot(st + mt, shape, "local_us_median")
    ost = per_boot(st, shape, "offload_us_median")
    omt = per_boot(mt, shape, "offload_us_median")
    cst, cmt = server_compute(st, shape), server_compute(mt, shape)
    ratio = [o / l for o, l in zip(omt, per_boot(mt, shape, "local_us_median"))]
    wins = sum(r < 1 for r in ratio)
    verdict = "yes" if max(ratio) < 1 else ("no" if min(ratio) >= 1 else f"mixed ({wins}/{len(ratio)} boots)")
    summary[shape] = (loc, ost, omt, cst, cmt)
    print(f"| {shape} | {fmt(loc)} | {fmt(ost)} | {fmt(omt)} | {fmt(cst)} | {fmt(cmt)} | {fmt(ratio, 2)} | {verdict} |")
print()
print("Transport: offload time minus the server's compute time, per datagram sent or received by the guest (MT boots).")
print()
print("| shape | bytes | datagrams sent / received per product | transport µs | µs per datagram | MB/s |")
print("|---|---|---|---|---|---|")
for shape in shapes:
    loc, ost, omt, cst, cmt = summary[shape]
    sent = med(per_boot(mt, shape, "datagrams_sent"))
    recv = med(per_boot(mt, shape, "datagrams_received"))
    nbytes = int(lines(mt[0], "G4B BENCH")[shapes.index(shape)]["bytes"])
    trans = [o - c for o, c in zip(omt, cmt)]
    print(f"| {shape} | {nbytes} | {sent:.0f} / {recv:.0f} | {fmt(trans)} | {med(trans) / (sent + recv):.1f} "
          f"| {nbytes / med(trans):.2f} |")
if not with_ap:
    sys.exit(0)
print()
print("Local compute on every guest CPU (kernel g4local=, kcore built for the kernel target: no SSE):")
print()
print("| shape | CPUs | one CPU µs | all CPUs µs | speedup | host load (1 min) |")
print("|---|---|---|---|---|---|")
for shape in shapes:
    rows = [next(r for r in lines(n, "[G4B] local") if r["shape"] == shape) for n in ap]
    text = [open(f"{out}/{n}.log", errors="replace").read() for n in ap]
    found = [re.search(rf"\[G4B\] local shape={shape} .*one_cpu_us med=(\d+) .*all_cpus_us med=(\d+)", t) for t in text]
    one = [float(f.group(1)) for f in found]
    alls = [float(f.group(2)) for f in found]
    sp = [o / a for o, a in zip(one, alls)]
    loads = [load(n)[0] for n in ap]
    print(f"| {shape} | {rows[0]['cpus']} | {fmt(one, 0)} | {fmt(alls, 0)} | {fmt(sp, 2)} | {min(loads):.1f}-{max(loads):.1f} |")
PY
echo "G4B PASS: $((LOSS_BOOTS + (2 + AP) * BOOTS)) boots, every result bit-exact; logs in $OUT"

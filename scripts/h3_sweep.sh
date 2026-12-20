#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Step H3 (docs/CHANTIER_RUNUX_HPC.md): a parameter sweep of the Robertson
# problem distributed over N RunuX VMs by a coordinator on the host, compared
# bit for bit with the same worker run on Linux.
#
# Network: each VM has its own QEMU user network (slirp) with one UDP port
# forward, 127.0.0.1:(BASE+i) on the host -> 10.0.2.15:7777 in the guest.
# The VMs never talk to each other, only to the coordinator, so no bridge,
# tap device or root is needed, and every guest keeps the address RunuX has
# built in. Nothing is reachable from outside the host.
#
# Usage: scripts/h3_sweep.sh PATH/TO/rusty-SUNDIALS-clone [options]
#   --vms "1 2 4"     VM counts, run in this order in every round
#   --rounds R        rounds (default 7)
#   --points P        sweep points (default 256, at most 256)
#   --cpus "0 1 2 3"  host CPUs, one per VM (taskset); the coordinator is not pinned
#   --loss-run        also run one sweep on 2 VMs with injected losses
# The script adds one example (h3_worker) to the clone's examples/Cargo.toml,
# and creates Cargo.lock offline if the clone has none: give it a clone, not a
# working tree. Needs /dev/kvm, qemu-system-x86_64 and grub-mkrescue.
set -euo pipefail
REPO="$(cd "$(dirname "$0")/.." && pwd)"
SRC="${1:?usage: $0 path/to/rusty-SUNDIALS-clone [options]}"
shift
VMS="1 2 4"
ROUNDS=7
POINTS=256
CPUS="0 1 2 3"
LOSS=0
while [ $# -gt 0 ]; do
    case "$1" in
        --vms) VMS="$2"; shift 2 ;;
        --rounds) ROUNDS="$2"; shift 2 ;;
        --points) POINTS="$2"; shift 2 ;;
        --cpus) CPUS="$2"; shift 2 ;;
        --loss-run) LOSS=1; shift ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
read -r -a CPU <<< "$CPUS"
[ -w /dev/kvm ] || { echo "ERROR: /dev/kvm is not writable" >&2; exit 1; }
TARGET="${CARGO_TARGET_DIR:-$REPO/target}"
mkdir -p "$TARGET/h3"
OUT="$(mktemp -d "$TARGET/h3/run-XXXXXX")"
COORD="$REPO/scripts/h3/coordinator.py"
BASE_PORT="${H3_PORT:-17810}"

# 1. The worker: a static program linked where RunuX loads programs (as H0).
cp "$REPO/scripts/h3/sweep_worker.rs" "$SRC/examples/h3_worker.rs"
if ! grep -q '^name = "h3_worker"' "$SRC/examples/Cargo.toml"; then
    printf '\n[[example]]\nname = "h3_worker"\npath = "h3_worker.rs"\n' >> "$SRC/examples/Cargo.toml"
fi
[ -f "$SRC/Cargo.lock" ] || (cd "$SRC" && cargo generate-lockfile --offline)
(cd "$SRC" && RUSTFLAGS="-C target-feature=+crt-static -C relocation-model=static -C link-arg=-Wl,--image-base=0x400000" \
    CARGO_TARGET_DIR="$TARGET/h3/build" cargo build --release --locked --offline --example h3_worker \
    --target x86_64-unknown-linux-gnu)
WORKER="$TARGET/h3/build/x86_64-unknown-linux-gnu/release/examples/h3_worker"
echo "rusty-SUNDIALS: $(git -C "$SRC" rev-parse --short HEAD) $(git -C "$SRC" status --short | wc -l) changed files (the example added here)" \
    | tee "$OUT/SOURCE.txt"

# 2. The Linux reference: the same binary, on the host, without network.
# RunuX enables SSE (FXSAVE) but not XSAVE/AVX, so glibc's libm runs its SSE2
# versions of pow and exp there; on a host with AVX2 and FMA it picks the FMA
# versions, whose last bits differ. The reference turns those off to run the
# same code; the run with them is compared too, for information.
GLIBC_TUNABLES=glibc.cpu.hwcaps=-AVX2,-FMA \
    python3 "$COORD" local "$WORKER" --points "$POINTS" --out "$OUT/linux.json"
python3 "$COORD" local "$WORKER" --points "$POINTS" --out "$OUT/linux-fma.json"
python3 "$COORD" compare "$OUT/linux.json" "$OUT/linux-fma.json" | sed 's/^/Linux, FMA libm vs SSE2 libm (information): /' || true

# 3. The kernel and an ISO that runs the worker after the boot tests.
(cd "$REPO/kernel/x86_64" && CARGO_TARGET_DIR="$TARGET" cargo build --release)
mkdir -p "$OUT/iso/boot/grub"
cp "$TARGET/x86_64-unknown-none/release/x86_64_qemu_harness" "$OUT/iso/boot/runux.elf"
cp "$WORKER" "$OUT/iso/boot/worker"
printf 'set timeout=0\nset default=0\nmenuentry "RunuX" {\n multiboot2 /boot/runux.elf worker\n module2 /boot/worker\n boot\n}\n' \
    > "$OUT/iso/boot/grub/grub.cfg"
grub-mkrescue -o "$OUT/runux.iso" "$OUT/iso" > "$OUT/grub.log" 2>&1
python3 - "$OUT/disk.img" <<'PY'
import sys
disk = bytearray(2048 * 512)
disk[:8] = b"RUNUXDSK"
disk[7 * 512:8 * 512] = bytes((7 * i + 13) % 256 for i in range(512))
open(sys.argv[1], "wb").write(disk)
PY
DATA=()
if [ -n "${QEMU_DATA_DIR:-}" ]; then DATA=(-L "$QEMU_DATA_DIR"); fi

# One sweep on $1 VMs; $2 names the run; further arguments go to the coordinator.
sweep() {
    local n="$1" name="$2"
    shift 2
    local pids=() workers=() i status=0
    for ((i = 0; i < n; i++)); do
        local port=$((BASE_PORT + i)) cpu="${CPU[$((i % ${#CPU[@]}))]}"
        cp "$OUT/disk.img" "$OUT/disk-$i.img"
        timeout 900 taskset -c "$cpu" qemu-system-x86_64 "${DATA[@]}" \
            -enable-kvm -cpu host -smp 2 -m 512 -nographic -vga none -nic none -no-reboot \
            -netdev "user,id=net0,hostfwd=udp:127.0.0.1:$port-:7777" -device virtio-net-pci,netdev=net0,romfile= \
            -drive file="$OUT/disk-$i.img",format=raw,if=none,id=data -device virtio-blk-pci,drive=data \
            -device isa-debug-exit,iobase=0xf4,iosize=0x04 -cdrom "$OUT/runux.iso" \
            < /dev/null > "$OUT/$name-vm$i.log" 2>&1 &
        pids+=($!)
        workers+=("127.0.0.1:$port")
    done
    python3 "$COORD" sweep "${workers[@]}" --points "$POINTS" --out "$OUT/$name.json" "$@" \
        > "$OUT/$name.txt" || status=1
    for ((i = 0; i < n; i++)); do
        local vm=0
        wait "${pids[$i]}" || vm=$?
        # isa-debug-exit turns the kernel's success code into QEMU status 1.
        if [ "$vm" -ne 1 ]; then
            echo "FAIL: $name VM $i exited $vm: $OUT/$name-vm$i.log" >&2
            status=1
        fi
    done
    [ "$status" -eq 0 ] || exit 1
    python3 "$COORD" compare "$OUT/linux.json" "$OUT/$name.json" | sed "s/^/$name: /"
}

for ((r = 1; r <= ROUNDS; r++)); do
    for n in $VMS; do
        sweep "$n" "n$n-r$r"
    done
done
if [ "$LOSS" -eq 1 ]; then
    sweep 2 loss --drop-requests 5 --drop-replies 7 --timeout 0.25
fi

python3 - "$OUT" "$VMS" "$ROUNDS" <<'PY' | tee "$OUT/H3_RESULT.md"
import json, statistics, sys
out, vms, rounds = sys.argv[1], sys.argv[2].split(), int(sys.argv[3])
ref = json.load(open(f"{out}/linux.json"))
print(f"Linux reference (same binary, host, no network): {ref['points']} points in {ref['sweep_seconds']:.3f} s")
print()
print("| VMs | sweep s, median (min-max) | slowest VM ready s, median (min-max) | launch to last result s, median | retries | host load before (1 min) |")
print("|---|---|---|---|---|---|")
for n in vms:
    runs = [json.load(open(f"{out}/n{n}-r{r}.json")) for r in range(1, rounds + 1)]
    sweep = [x["sweep_seconds"] for x in runs]
    ready = [max(x["ready_seconds"]) for x in runs]
    total = [a + b for a, b in zip(sweep, ready)]
    retries = sum(x["retries"] for x in runs)
    loads = [float(x["loadavg_before"].split()[0]) for x in runs]
    print(f"| {n} | {statistics.median(sweep):.3f} ({min(sweep):.3f}-{max(sweep):.3f}) "
          f"| {statistics.median(ready):.2f} ({min(ready):.2f}-{max(ready):.2f}) | {statistics.median(total):.2f} "
          f"| {retries} | {min(loads):.2f}-{max(loads):.2f} |")
print()
print(f"Host: {__import__('os').cpu_count()} logical CPUs; each VM pinned to one of them.")
try:
    loss = json.load(open(f"{out}/loss.json"))
    print()
    print("Loss run (2 VMs): " + ", ".join(f"{k}={loss[k]}" for k in (
        "transmissions", "retries", "injected_request_drops", "injected_reply_drops",
        "retries_beyond_injected", "duplicates")) + f", sweep {loss['sweep_seconds']:.3f} s")
except FileNotFoundError:
    pass
PY
echo "H3 PASS: every sweep equal to the Linux reference; results in $OUT"

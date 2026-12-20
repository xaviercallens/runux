#!/usr/bin/env bash
# Boot RunuX and a distribution Linux kernel in two KVM VMs at the same time,
# run the same static binaries in both, and compare results and timings. The
# host drives both; there is no network connection to either guest.
#
# Usage: scripts/bench/dual_run.sh [--runs N] [--cpus A,B]
# Needs /dev/kvm, grub-mkrescue, qemu-system-x86_64, apt-get and dpkg.
# --cpus must name two different physical cores (see `lscpu -e=CPU,CORE`).
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
RUNS=5
CPUS=2,3
while [ $# -gt 0 ]; do
    case "$1" in
        --runs) RUNS="$2"; shift 2 ;;
        --cpus) CPUS="$2"; shift 2 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
IFS=, read -r CPU_A CPU_B <<< "$CPUS"
[ -w /dev/kvm ] || { echo "ERROR: /dev/kvm is not writable" >&2; exit 1; }
PKG="${LINUX_PKG:-linux-image-7.0.0-48-generic}"
CACHE="${CACHE:-$REPO/target/linux-cache}"
mkdir -p "$CACHE/$PKG" "$REPO/target/dual"
OUT="$(mktemp -d "$REPO/target/dual/run-XXXXXX")"

VMLINUZ="$(find "$CACHE/$PKG" -name 'vmlinuz-*' | head -1)"
if [ -z "$VMLINUZ" ]; then
    (cd "$CACHE" && apt-get download "$PKG")
    dpkg -x "$(find "$CACHE" -maxdepth 1 -name "${PKG}_*.deb" | head -1)" "$CACHE/$PKG"
    VMLINUZ="$(find "$CACHE/$PKG" -name 'vmlinuz-*' | head -1)"
fi

KERNEL="$REPO/target/x86_64-unknown-none/release/x86_64_qemu_harness"
(cd "$REPO/kernel/x86_64" && CARGO_TARGET_DIR="$REPO/target" \
    cargo build --release --message-format=json > "$OUT/cargo.json")
ELF_DIR="$(python3 - "$OUT/cargo.json" <<'PY'
import json, sys
for line in open(sys.argv[1]):
    m = json.loads(line)
    if m.get("reason") == "build-script-executed" and "x86_64_qemu_harness" in m["package_id"]:
        print(m["out_dir"])
PY
)"

mkdir -p "$OUT/iso/boot/grub"
cp "$KERNEL" "$OUT/iso/boot/runux.elf"
printf 'set timeout=0\nset default=0\nmenuentry "RunuX" {\n multiboot2 /boot/runux.elf lmbench\n boot\n}\n' \
    > "$OUT/iso/boot/grub/grub.cfg"
grub-mkrescue -o "$OUT/runux.iso" "$OUT/iso" > "$OUT/grub.log" 2>&1

# One Linux initramfs per program, with the program as /init.
for prog in lmbench_lite kselftest_lite udp_server; do
    python3 - "$ELF_DIR/$prog.elf" "$OUT/$prog.cpio" <<'PY'
import sys
out = bytearray()
def entry(ino, name, mode, data=b"", major=0, minor=0):
    fields = [ino, mode, 0, 0, 1, 0, len(data), 0, 0, major, minor, len(name) + 1, 0]
    out.extend(b"070701" + b"".join(b"%08X" % f for f in fields) + name.encode() + b"\0")
    out.extend(b"\0" * (-len(out) % 4))
    out.extend(data)
    out.extend(b"\0" * (-len(out) % 4))
entry(1, "dev", 0o040755)
entry(2, "tmp", 0o041777)
entry(3, "dev/console", 0o020600, major=5, minor=1)
entry(4, "dev/null", 0o020666, major=1, minor=3)
entry(5, "dev/zero", 0o020666, major=1, minor=5)
entry(6, "init", 0o100755, open(sys.argv[1], "rb").read())
entry(0, "TRAILER!!!", 0)
open(sys.argv[2], "wb").write(out)
PY
done

python3 - "$OUT/disk.img" <<'PY'
import sys
disk = bytearray(2048 * 512)
disk[:8] = b"RUNUXDSK"
disk[7 * 512:8 * 512] = bytes((7 * i + 13) % 256 for i in range(512))
open(sys.argv[1], "wb").write(disk)
PY
DATA=()
if [ -n "${QEMU_DATA_DIR:-}" ]; then
    DATA=(-L "$QEMU_DATA_DIR" -L "$QEMU_DATA_DIR/../qemu")
fi
vm() { # cpu, log, boot options...
    local cpu="$1" log="$2"
    shift 2
    timeout 600 taskset -c "$cpu" qemu-system-x86_64 "${DATA[@]}" \
        -enable-kvm -cpu host -smp 2 -m 512 -nographic -vga none -nic none \
        -no-reboot "$@" < /dev/null > "$log" 2>&1
}
runux() { # cpu, log
    cp "$OUT/disk.img" "$OUT/disk.run"
    vm "$1" "$2" -netdev user,id=net0 -device virtio-net-pci,netdev=net0,romfile= \
        -drive file="$OUT/disk.run",format=raw,if=none,id=data -device virtio-blk-pci,drive=data \
        -device isa-debug-exit,iobase=0xf4,iosize=0x04 -cdrom "$OUT/runux.iso"
}
linux() { # cpu, log, program
    vm "$1" "$2" -kernel "$VMLINUZ" -initrd "$OUT/$3.cpio" \
        -append "console=ttyS0 loglevel=0 panic=-1 isolcpus=1 mitigations=off rdinit=/init"
}

# A client on the host drives the same server program in both VMs at once.
printf 'set timeout=0\nset default=0\nmenuentry "RunuX" {\n multiboot2 /boot/runux.elf netsrv\n boot\n}\n' \
    > "$OUT/iso/boot/grub/grub.cfg"
grub-mkrescue -o "$OUT/runux-net.iso" "$OUT/iso" >> "$OUT/grub.log" 2>&1
PORT_R="${PORT_R:-17771}"
PORT_L="${PORT_L:-17772}"
net() { # port: a virtio card whose UDP port 7777 is reachable on the host
    echo "-netdev user,id=net0,hostfwd=udp:127.0.0.1:$1-:7777 -device virtio-net-pci,netdev=net0,romfile="
}
cp "$OUT/disk.img" "$OUT/disk.net"
# shellcheck disable=SC2046
vm "$CPU_A" "$OUT/runux-net.log" $(net "$PORT_R") \
    -drive file="$OUT/disk.net",format=raw,if=none,id=data -device virtio-blk-pci,drive=data \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 -cdrom "$OUT/runux-net.iso" & pid_r=$!
# shellcheck disable=SC2046
vm "$CPU_B" "$OUT/linux-net.log" $(net "$PORT_L") -kernel "$VMLINUZ" -initrd "$OUT/udp_server.cpio" \
    -append "console=ttyS0 loglevel=0 panic=-1 net.ifnames=0 mitigations=off rdinit=/init" & pid_l=$!
net_status=0
python3 "$REPO/scripts/bench/dual_client.py" "$PORT_R" "$PORT_L" | tee "$OUT/NET_RUN.txt" || net_status=1
[ "$net_status" -eq 0 ] || kill "$pid_r" "$pid_l" 2>/dev/null || true
wait "$pid_r" || true
wait "$pid_l" || true

linux "$CPU_A" "$OUT/linux-selftest.log" kselftest_lite || true
for i in $(seq 1 "$RUNS"); do
    # Swap cores every run so that neither kernel keeps the better one.
    if [ $((i % 2)) -eq 1 ]; then a="$CPU_A" b="$CPU_B"; else a="$CPU_B" b="$CPU_A"; fi
    status=0
    runux "$a" "$OUT/runux-$i.log" & pid_r=$!
    linux "$b" "$OUT/linux-$i.log" lmbench_lite & pid_l=$!
    wait "$pid_r" || status=$?
    wait "$pid_l" || true
    # isa-debug-exit turns the kernel's success code into QEMU status 1.
    [ "$status" -eq 1 ] || { echo "FAIL: RunuX run $i (QEMU exit $status): $OUT/runux-$i.log" >&2; exit 1; }
    echo "run $i done"
done
python3 "$REPO/scripts/bench/dual_report.py" "$OUT" --md "$OUT/DUAL_RUN.md"
exit "$net_status"

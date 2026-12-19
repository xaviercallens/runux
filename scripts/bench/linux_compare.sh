#!/usr/bin/env bash
# Runs bench/user/lmbench_lite.c (the same bytes) on RunuX and on a distribution
# Linux kernel under identical QEMU/KVM settings, pinned to one host CPU, and
# writes docs/LINUX_COMPARISON.md.
#
# Usage: scripts/bench/linux_compare.sh [--runs N] [--cpu C]
# Environment: LINUX_PKG (default linux-image-7.0.0-48-generic), CACHE,
#   QEMU_DATA_DIR (as for the boot scripts). Needs /dev/kvm, grub-mkrescue and
#   qemu-system-x86_64 on PATH. Downloads only with `apt-get download`.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
RUNS=5
CPU=2
while [ $# -gt 0 ]; do
    case "$1" in
        --runs) RUNS="$2"; shift 2 ;;
        --cpu) CPU="$2"; shift 2 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
PKG="${LINUX_PKG:-linux-image-7.0.0-48-generic}"
CACHE="${CACHE:-/mnt/data/xdev-cache/tmp/runux_linux}"
[ -w /dev/kvm ] || { echo "ERROR: /dev/kvm is not writable" >&2; exit 1; }
mkdir -p "$CACHE" "$REPO/target/linux-compare"
OUT="$(mktemp -d "$REPO/target/linux-compare/run-XXXXXX")"

# 1. The distribution kernel, unpacked without installing it.
VMLINUZ="$(find "$CACHE/$PKG" -name 'vmlinuz-*' 2>/dev/null | head -1 || true)"
if [ -z "$VMLINUZ" ]; then
    mkdir -p "$CACHE/$PKG"
    (cd "$CACHE" && apt-get download "$PKG")
    dpkg -x "$(find "$CACHE" -maxdepth 1 -name "${PKG}_*.deb" | head -1)" "$CACHE/$PKG"
    VMLINUZ="$(find "$CACHE/$PKG" -name 'vmlinuz-*' | head -1)"
fi

# 2. Build the kernel; take the benchmark ELF it embedded.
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
cp "$ELF_DIR/lmbench_lite.elf" "$OUT/lmbench_lite.elf"
SHA="$(sha256sum "$OUT/lmbench_lite.elf" | cut -d' ' -f1)"
echo "benchmark binary sha256: $SHA"

# 3. RunuX boot ISO with the `lmbench` command line.
mkdir -p "$OUT/iso/boot/grub"
cp "$KERNEL" "$OUT/iso/boot/runux.elf"
printf 'set timeout=0\nset default=0\nmenuentry "RunuX" {\n multiboot2 /boot/runux.elf lmbench\n boot\n}\n' \
    > "$OUT/iso/boot/grub/grub.cfg"
grub-mkrescue -o "$OUT/runux.iso" "$OUT/iso" > "$OUT/grub.log" 2>&1

# 4. Linux initramfs: the binary as /init, the device nodes it opens, /tmp.
python3 - "$OUT/lmbench_lite.elf" "$OUT/initramfs.cpio" <<'PY'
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

# 5. Boot each configuration RUNS times, interleaved so host drift hits all.
python3 - "$OUT/disk.img" <<'PY'
import sys
disk = bytearray(2048 * 512)
disk[:8] = b"RUNUXDSK"
disk[7 * 512:8 * 512] = bytes((7 * i + 13) % 256 for i in range(512))
open(sys.argv[1], "wb").write(disk)
PY
DATA=()
if [ -n "${QEMU_DATA_DIR:-}" ]; then
    # -kernel also needs the option ROMs, unpacked next to the SeaBIOS files.
    DATA=(-L "$QEMU_DATA_DIR" -L "$QEMU_DATA_DIR/../qemu")
fi
boot() { # log, expected QEMU exit status, boot options...
    local log="$1" want="$2" status=0
    shift 2
    cp "$OUT/disk.img" "$OUT/disk.run"
    timeout 600 taskset -c "$CPU" qemu-system-x86_64 "${DATA[@]}" \
        -enable-kvm -cpu host -smp 2 -m 512 -nographic -vga none -nic none \
        -netdev user,id=net0 -device virtio-net-pci,netdev=net0,romfile= \
        -drive file="$OUT/disk.run",format=raw,if=none,id=data -device virtio-blk-pci,drive=data \
        -device isa-debug-exit,iobase=0xf4,iosize=0x04 -no-reboot "$@" \
        < /dev/null > "$log" 2>&1 || status=$?
    if [ "$status" -ne "$want" ] || ! grep -q 'LMB done 0' "$log" || ! grep -q 'LMB exit 0' "$log"; then
        echo "FAIL: $log (QEMU exit $status)" >&2
        tail -30 "$log" >&2
        exit 1
    fi
    echo "ok: $log"
}
# isolcpus=1 keeps every process on CPU 0, as RunuX does, with -smp unchanged.
APPEND="console=ttyS0 loglevel=7 panic=-1 isolcpus=1 rdinit=/init"
for i in $(seq 1 "$RUNS"); do
    boot "$OUT/runux-$i.log" 1 -cdrom "$OUT/runux.iso"
    boot "$OUT/linux-$i.log" 0 -kernel "$VMLINUZ" -initrd "$OUT/initramfs.cpio" -append "$APPEND"
    boot "$OUT/linuxoff-$i.log" 0 -kernel "$VMLINUZ" -initrd "$OUT/initramfs.cpio" \
        -append "$APPEND mitigations=off"
done

python3 "$REPO/scripts/bench/compare.py" "$OUT" --elf "$OUT/lmbench_lite.elf" \
    --linux-package "$PKG" --cpu "$CPU" --common-tsc --md "$REPO/docs/LINUX_COMPARISON.md"

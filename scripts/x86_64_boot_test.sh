#!/usr/bin/env bash
# Builds kernel/x86_64 (the RunuX x86_64 harness), packages it into a bootable
# Multiboot2 ISO with GRUB, and boots it under qemu-system-x86_64.
#
# This is a real boot, not the older examples/demo_kernel trick: the CPU
# starts in 32-bit protected mode per the Multiboot spec (GRUB loads an
# ELF64 kernel directly), our hand-written entry code builds identity-
# mapped page tables, enables PAE + EFER.LME + CR0.PG, far-jumps into a
# 64-bit code segment, and only then calls genuine 64-bit Rust that
# exercises a real workspace type (kernel_types::SafePageFrame) before
# shutting QEMU down via the isa-debug-exit device (0x00 = success ->
# exit code 1, 0x11 = panic -> exit code 35).
#
# Requires: qemu-system-x86 (qemu-system-x86_64), grub-pc-bin,
# grub-common, xorriso, mtools.
#
# Usage: scripts/x86_64_boot_test.sh [--timeout SECONDS]
# RUNUX_SMP: number of virtual CPUs (default 2; the kernel handles 1 to 4).
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TIMEOUT=90
if [ "${1:-}" = "--timeout" ]; then TIMEOUT="$2"; fi
SMP="${RUNUX_SMP:-2}"
case "$SMP" in
    1|2|3|4) ;;
    *) echo "ERROR: RUNUX_SMP must be 1 to 4 (the kernel's MAX_CPUS), not '$SMP'" >&2; exit 1 ;;
esac
TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
KERNEL="$TARGET_DIR/x86_64-unknown-none/release/x86_64_qemu_harness"
ISO_ROOT="$(mktemp -d)"
ISO_PATH="$(mktemp --suffix=.iso)"
LOG="$(mktemp)"

for tool in qemu-system-x86_64 grub-mkrescue; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "ERROR: $tool not found on PATH." >&2
        echo "  Debian/Ubuntu: sudo apt-get install qemu-system-x86 grub-pc-bin grub-common xorriso mtools" >&2
        exit 1
    fi
done

# RUNUX_KERNEL: a prebuilt kernel image to boot instead of building one (a TPU
# VM has no Rust toolchain; scripts/tpu/ ships the image with its SHA-256).
if [ -n "${RUNUX_KERNEL:-}" ]; then
    echo "[1/3] Using the prebuilt kernel $RUNUX_KERNEL"
    KERNEL="$RUNUX_KERNEL"
    [ -f "$KERNEL" ] || { echo "ERROR: RUNUX_KERNEL=$KERNEL is not a file" >&2; exit 1; }
else
    echo "[1/3] Building kernel/x86_64 (release, x86_64-unknown-none)..."
    (cd "$REPO_ROOT/kernel/x86_64" && CARGO_TARGET_DIR="$TARGET_DIR" cargo build --release)
fi

echo "[2/3] Building Multiboot2 GRUB ISO..."
mkdir -p "$ISO_ROOT/boot/grub"
cp "$KERNEL" "$ISO_ROOT/boot/x86_64_qemu_harness"
# RUNUX_MODULE: a file the kernel receives as a boot module (never committed).
MODULE_LINE=""
if [ -n "${RUNUX_MODULE:-}" ]; then
    cp "$RUNUX_MODULE" "$ISO_ROOT/boot/module"
    MODULE_LINE="module2 /boot/module"
fi
cat > "$ISO_ROOT/boot/grub/grub.cfg" <<EOF
set timeout=0
set default=0

menuentry "RunuX x86_64" {
    multiboot2 /boot/x86_64_qemu_harness ${RUNUX_CMDLINE:-}
    $MODULE_LINE
    boot
}
EOF
if ! grub-mkrescue -o "$ISO_PATH" "$ISO_ROOT"; then
    echo "ERROR: grub-mkrescue failed (is mtools installed? needs mformat)" >&2
    exit 1
fi

echo "[3/3] Booting under QEMU (GRUB -> Multiboot2 -> long mode -> RunuX), -smp $SMP, timeout ${TIMEOUT}s..."
QEMU_L_ARGS=()
if [ -n "${QEMU_DATA_DIR:-}" ]; then QEMU_L_ARGS=(-L "$QEMU_DATA_DIR"); fi
# Test disks for C48, rewritten on every run (the kernel writes to them): one
# each for virtio-blk, modern virtio-scsi and legacy-only virtio-scsi.
mkdir -p "$TARGET_DIR"
DATA_DISK="$TARGET_DIR/virtio-test-bios.img"
python3 - "$DATA_DISK" "$DATA_DISK.scsi" "$DATA_DISK.legacy" <<'PY'
import sys
disk = bytearray(2048 * 512)
disk[:8] = b"RUNUXDSK"
disk[7 * 512:8 * 512] = bytes((7 * i + 13) % 256 for i in range(512))
for path in sys.argv[1:]:
    open(path, "wb").write(disk)
PY
set +e
read -r -a QEMU_EXTRA <<< "${QEMU_EXTRA_ARGS:-}"
# QEMU_PIN: host CPU list for the guest (timing runs), e.g. "2".
read -r -a PIN <<< "${QEMU_PIN:+taskset -c $QEMU_PIN}"
timeout "$TIMEOUT" "${PIN[@]}" qemu-system-x86_64 "${QEMU_L_ARGS[@]}" "${QEMU_EXTRA[@]}" \
    -smp "$SMP" -cdrom "$ISO_PATH" -nographic -vga none -nic none \
    -netdev user,id=net0 -device virtio-net-pci,netdev=net0,romfile= \
    -netdev user,id=net1 -device virtio-net-pci,netdev=net1,romfile=,disable-modern=on \
    -drive file="$DATA_DISK",format=raw,if=none,id=data -device virtio-blk-pci,drive=data \
    -device virtio-scsi-pci,id=scsi0 \
    -drive file="$DATA_DISK.scsi",format=raw,if=none,id=data1 -device scsi-hd,bus=scsi0.0,drive=data1 \
    -device virtio-scsi-pci,id=scsi1,disable-modern=on \
    -drive file="$DATA_DISK.legacy",format=raw,if=none,id=data2 -device scsi-hd,bus=scsi1.0,scsi-id=1,drive=data2 \
    -device virtio-gpu-pci,xres=1024,yres=768 \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 -no-reboot \
    > "$LOG" 2>&1
EXIT_CODE=$?
set -e

cat "$LOG"

FAIL=0
for needle in \
    "RunuX x86_64 kernel: long mode" \
    "[SUMMARY] total=" \
    "[NET] PASS net_arp_icmp" \
    "[GPU] PASS virtio_gpu_display_info" \
    "[GPU] PASS virtio_gpu_2d" \
    "[RANDOM] passed=3 of 3" \
    "[SUCCESS] RunuX x86_64 kernel finished its test run"
do
    if ! grep -qF "$needle" "$LOG"; then
        echo "MISSING output line: $needle" >&2
        FAIL=1
    fi
done

# The display size is the one given to QEMU above, so it came from the device.
if ! grep -qF "[GPU] virtio-gpu: scanouts=1 enabled=1 scanout0=1024x768+0+0 enabled=true fences=2 idle=true frames_returned=true" "$LOG"; then
    echo "MISSING output line: virtio-gpu display info for 1024x768" >&2
    FAIL=1
fi
# G6a: every 2D command answered OK_NODATA with its fence, bad resource ids
# refused by the device, the guest pattern hashes to the value computed
# independently on the host (scripts/virtio_gpu_screendump.sh checks the
# pixels the device shows), and the teardown gave every frame back.
for needle in \
    "[GPU] virtio-gpu 2d: resource=1 1024x768 format=B8G8R8X8 backing_entries=3 create=ok attach=ok scanout=ok transfer=ok flush=ok bad_flush=refused frame_fnv1a=0x14f1ba2d1ec2ee38" \
    "flush of the dropped resource refused): ok=true idle=true frames_returned=true"
do
    if ! grep -qF "$needle" "$LOG"; then
        echo "MISSING output line: $needle" >&2
        FAIL=1
    fi
done

# Each transport must have been exercised, not just whichever device worked.
for needle in "virtio-blk: capacity=2048" "[KLOG] PASS" "virtio-net: modern" "virtio-net: legacy"; do
    if ! grep -qF "$needle" "$LOG"; then
        echo "MISSING output line: $needle" >&2
        FAIL=1
    fi
done
if [ "$(grep -cF "virtio-scsi: write test" "$LOG")" -ne 2 ]; then
    echo "FAIL: expected the write test on both virtio-scsi disks" >&2
    FAIL=1
fi

# Every CPU QEMU was given is online, and every AP counts its own timer ticks.
for needle in "[SMP] madt cpus=$SMP " "[SMP] cpus online=$SMP"; do
    if ! grep -qF "$needle" "$LOG"; then
        echo "MISSING output line: $needle" >&2
        FAIL=1
    fi
done
TICKING="$(grep -cE '^\[SMP\] cpu=[1-9][0-9]* apic=[0-9]+ timer=lapic .* ticks=[1-9][0-9]* advancing=true ok' "$LOG" || true)"
if [ "$TICKING" -ne "$((SMP - 1))" ]; then
    echo "FAIL: $TICKING application processors report ticking from their own timer, expected $((SMP - 1))" >&2
    FAIL=1
fi
# Every AP ran a compute job and returned CPU 0's result bit for bit (H5b).
JOBS="$(grep -cE '^\[SMP\] job cpu=[1-9][0-9]* matmul_i8 .* equal=true$' "$LOG" || true)"
if [ "$JOBS" -ne "$((SMP - 1))" ]; then
    echo "FAIL: $JOBS application processors returned a job result equal to CPU 0's, expected $((SMP - 1))" >&2
    FAIL=1
fi
# Every CPU allocated and freed frames at once; no frame was handed out twice
# or lost (H6a, ticket lock on the frame allocator).
STRESS="$(grep -E "^\[SMP\] frame-stress cpus=$SMP .* double=0 torn=0 unowned=0 exhausted=0 held_after=0 free=[0-9]+/[0-9]+/[0-9]+ ok$" "$LOG" || true)"
FREE="${STRESS##*free=}"
FREE="${FREE% ok}"
IFS=/ read -r BEFORE COUNTED SCANNED <<< "$FREE"
if [ -z "$STRESS" ] || [ "$BEFORE" != "$COUNTED" ] || [ "$BEFORE" != "$SCANNED" ]; then
    echo "FAIL: no passing frame-stress line for $SMP CPUs" >&2
    FAIL=1
fi
# The same with blocks of the kernel heap through the global allocator: no
# two live blocks overlapped, no contents changed, free bytes back to the
# count before (H6b, ticket lock on the heap).
HSTRESS="$(grep -E "^\[SMP\] heap-stress cpus=$SMP .* double=0 torn=0 stray=0 exhausted=0 held_after=0 free_bytes=[0-9]+/[0-9]+ ok$" "$LOG" || true)"
HFREE="${HSTRESS##*free_bytes=}"
HFREE="${HFREE% ok}"
IFS=/ read -r HBEFORE HAFTER <<< "$HFREE"
if [ -z "$HSTRESS" ] || [ "$HBEFORE" != "$HAFTER" ]; then
    echo "FAIL: no passing heap-stress line for $SMP CPUs" >&2
    FAIL=1
fi

# A failed capability does not stop the kernel, so look for it here.
if grep -E "\[CAP\] C[0-9]+ (FAIL|TODO)" "$LOG" >&2; then
    echo "FAIL: a kernel capability did not pass" >&2
    FAIL=1
fi

# QEMU provides every device, so nothing may be skipped here.
if grep -qF "[ERRORS] SKIP" "$LOG"; then
    echo "FAIL: a test was skipped under QEMU" >&2
    FAIL=1
fi

if [ -n "${SERIAL_OUT:-}" ]; then cp "$LOG" "$SERIAL_OUT"; fi

if [ "$EXIT_CODE" -ne 1 ]; then
    echo "FAIL: QEMU exited $EXIT_CODE (expected 1 -- the isa-debug-exit success sentinel)" >&2
    FAIL=1
fi

rm -f "$LOG" "$ISO_PATH"
rm -rf "$ISO_ROOT"

if [ "$FAIL" -ne 0 ]; then
    echo "FAIL: x86_64 boot test did not pass" >&2
    exit 1
fi

echo "PASS: RunuX boots under qemu-system-x86_64 via GRUB Multiboot2 (exit 1, full banner sequence, real kernel_types logic exercised)"

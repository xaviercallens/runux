#!/usr/bin/env bash
# Builds a bootable UEFI GPT disk image (disk.raw) containing the RunuX
# x86_64 kernel, for import as a Google Compute Engine custom image.
#
# Layout: GPT, one EFI System Partition (FAT32) holding
#   /EFI/BOOT/BOOTX64.EFI   standalone GRUB (x86_64-efi), config embedded
#   /runux.elf              the Multiboot2 kernel ELF
#
# Needs no root: sgdisk, mkfs.vfat, mtools (mcopy), grub-mkstandalone, python3.
#
# Usage: scripts/gce/build_uefi_disk.sh <output-dir>
# Environment: KERNEL (ELF to package), KERNEL_ARGS (command line, e.g. lmbench)
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OUT_DIR="${1:?usage: build_uefi_disk.sh <output-dir>}"
KERNEL="${KERNEL:-$REPO_ROOT/target/x86_64-unknown-none/release/x86_64_qemu_harness}"
DISK_MIB=64
ESP_MIB=58

for tool in sgdisk mkfs.vfat mcopy grub-mkstandalone python3 fallocate; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "ERROR: required tool '$tool' not found" >&2
        exit 1
    fi
done
if [ ! -f "$KERNEL" ]; then
    echo "ERROR: kernel not built: $KERNEL (run cargo build --release in kernel/x86_64 first)" >&2
    exit 1
fi

mkdir -p "$OUT_DIR"
WORK="$OUT_DIR/work"
mkdir -p "$WORK"

# 1. GRUB EFI loader with an embedded config that finds the kernel on the ESP.
KERNEL_ARGS="${KERNEL_ARGS:-}"
if [[ ! "$KERNEL_ARGS" =~ ^[A-Za-z0-9_=\ -]*$ ]]; then
    echo "ERROR: unsupported characters in KERNEL_ARGS" >&2
    exit 1
fi
cat > "$WORK/grub.cfg" <<EOF
set timeout=0
set default=0
search --no-floppy --file --set=root /runux.elf
multiboot2 /runux.elf $KERNEL_ARGS
boot
EOF
grub-mkstandalone -O x86_64-efi -o "$WORK/BOOTX64.EFI" \
    --modules="part_gpt fat search search_fs_file multiboot2 normal configfile" \
    "boot/grub/grub.cfg=$WORK/grub.cfg"

# 2. FAT32 ESP image with the loader and the kernel.
ESP="$WORK/esp.img"
rm -f "$ESP"
mkfs.vfat -C "$ESP" $((ESP_MIB * 1024)) >/dev/null
if ! command -v mmd >/dev/null 2>&1; then
    echo "ERROR: mmd (mtools) not found" >&2
    exit 1
fi
mmd -i "$ESP" ::/EFI ::/EFI/BOOT
mcopy -i "$ESP" -o "$WORK/BOOTX64.EFI" ::/EFI/BOOT/BOOTX64.EFI
mcopy -i "$ESP" -o "$KERNEL" ::/runux.elf

# 3. GPT disk: ESP starts at 1 MiB (sector 2048).
DISK="$WORK/disk.raw"
rm -f "$DISK"
fallocate -l "${DISK_MIB}M" "$DISK"
sgdisk -o -n 1:2048:+${ESP_MIB}M -t 1:EF00 -c 1:ESP "$DISK" >/dev/null

# 4. Splice the ESP into partition 1.
python3 - "$DISK" "$ESP" <<'EOF'
import sys
disk, esp = sys.argv[1], sys.argv[2]
offset = 2048 * 512
with open(esp, "rb") as src, open(disk, "r+b") as dst:
    data = src.read()
    dst.seek(offset)
    dst.write(data)
print(f"spliced ESP ({len(data)} bytes) at offset {offset}")
EOF

# 5. Package for GCE: image must be disk.raw inside a gzip'd tar.
TAR="$OUT_DIR/runux-disk.tar.gz"
rm -f "$TAR"
(cd "$WORK" && tar --format=gnu -czf "$TAR" disk.raw)
echo "Built $TAR ($(stat -c %s "$TAR") bytes; raw disk ${DISK_MIB} MiB)"
echo "Kernel SHA256: $(sha256sum "$KERNEL" | cut -d' ' -f1)"

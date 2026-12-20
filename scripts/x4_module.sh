#!/usr/bin/env bash
# TODO X4: build modules/ubuntu_hello against an Ubuntu kernel and load and
# unload it repeatedly inside a QEMU guest running that kernel's image. Nothing
# is installed and no module is ever loaded on the host.
#
# Usage: scripts/x4_module.sh [--cycles N] [--inject-warning]
#   --inject-warning  negative control: the module raises a WARN, so the run
#                     must fail.
# Environment: KVER (default: uname -r), X4_CACHE (packages and extraction).
# Needs apt-get, dpkg, gcc (the kernel's version), make, python3, qemu.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CYCLES=100
INJECT=0
while [ $# -gt 0 ]; do
    case "$1" in
        --cycles) CYCLES="$2"; shift 2 ;;
        --inject-warning) INJECT=1; shift ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
KVER="${KVER:-$(uname -r)}"
ABI="${KVER%-*}"
CACHE="${X4_CACHE:-$REPO/target/x4-cache}/$KVER"
ROOT="$CACHE/root"
mkdir -p "$CACHE/debs" "$ROOT" "$REPO/target/x4"
OUT="$(mktemp -d "$REPO/target/x4/run-XXXXXX")"

# 1. Fetch and extract (no root needed). The extraction marker avoids redoing it.
PKGS=("linux-headers-$ABI" "linux-headers-$KVER" "linux-lib-rust-$KVER" "linux-image-$KVER"
    rustc-1.93 libstd-rust-1.93 libstd-rust-1.93-dev rust-1.93-src bindgen
    libclang-common-21-dev pahole libdwarves1 busybox-static)
for p in "${PKGS[@]}"; do
    compgen -G "$CACHE/debs/${p}_*.deb" > /dev/null ||
        (cd "$CACHE/debs" && apt-get download "$p")
    if [ ! -e "$ROOT/.extracted-$p" ]; then
        dpkg -x "$(compgen -G "$CACHE/debs/${p}_*.deb" | head -1)" "$ROOT"
        touch "$ROOT/.extracted-$p"
    fi
done

KDIR="$ROOT/usr/src/linux-headers-$KVER"
RUSTC="$ROOT/usr/lib/rust-1.93/bin/rustc"
BINDGEN="$ROOT/usr/bin/bindgen"
PAHOLE="$ROOT/usr/bin/pahole"
export LD_LIBRARY_PATH="$ROOT/usr/lib/x86_64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"

# 2. The Rust metadata of the kernel only loads in the compiler that built it.
config() { sed -n "s/^$1=\"\(.*\)\"\$/\1/p" "$KDIR/.config"; }
check() { # name, version the kernel was built with, version found
    echo "$1: kernel built with '$2', using '$3'"
    [ "$2" = "$3" ] || { echo "BLOCKED: $1 '$2' is needed, found '$3'" >&2; exit 1; }
}
check rustc "$(config CONFIG_RUSTC_VERSION_TEXT)" "$("$RUSTC" --version)"
check bindgen "$(config CONFIG_BINDGEN_VERSION_TEXT)" "$("$BINDGEN" --version)"
check gcc "$(config CONFIG_CC_VERSION_TEXT)" "$(x86_64-linux-gnu-gcc --version | head -1)"

# 3. Build out of the source tree.
mkdir "$OUT/module"
cp "$REPO"/modules/ubuntu_hello/{ubuntu_hello.rs,Kbuild} "$OUT/module/"
make -C "$KDIR" M="$OUT/module" CC=x86_64-linux-gnu-gcc HOSTCC=x86_64-linux-gnu-gcc \
    RUSTC="$RUSTC" HOSTRUSTC="$RUSTC" BINDGEN="$BINDGEN" PAHOLE="$PAHOLE" \
    RUST_LIB_SRC="$ROOT/usr/src/rustc-1.93.1/library" modules 2>&1 | tee "$OUT/build.log"
KO="$OUT/module/ubuntu_hello.ko"

# 4. Initramfs: a static busybox, the module and the test as /init.
cat > "$OUT/init" <<INIT
#!/bin/busybox sh
b=/bin/busybox
\$b mount -t proc proc /proc
\$b mount -t devtmpfs dev /dev
echo "X4 kernel \$(\$b uname -r)"
\$b dmesg -r > /before
ok=0
i=0
while [ \$i -lt $CYCLES ]; do
    \$b insmod /ubuntu_hello.ko inject_warning=$INJECT || break
    \$b grep -q '^ubuntu_hello ' /proc/modules || break
    \$b rmmod ubuntu_hello || break
    \$b grep -q '^ubuntu_hello ' /proc/modules && break
    ok=\$((ok + 1))
    i=\$((i + 1))
done
echo "X4 cycles \$ok"
echo "X4 tainted \$(\$b cat /proc/sys/kernel/tainted)"
echo "X4 DMESG BEGIN"
\$b dmesg -r
echo "X4 DMESG END"
echo "X4 BEFORE \$(\$b wc -l < /before)"
\$b poweroff -f
INIT
python3 -I - "$OUT/init" "$ROOT/usr/bin/busybox" "$KO" "$OUT/initramfs.cpio" <<'PY'
import sys
out = bytearray()
def entry(ino, name, mode, data=b"", major=0, minor=0):
    fields = [ino, mode, 0, 0, 1, 0, len(data), 0, 0, major, minor, len(name) + 1, 0]
    out.extend(b"070701" + b"".join(b"%08X" % f for f in fields) + name.encode() + b"\0")
    out.extend(b"\0" * (-len(out) % 4))
    out.extend(data)
    out.extend(b"\0" * (-len(out) % 4))
for ino, name in enumerate(("bin", "dev", "proc"), 1):
    entry(ino, name, 0o040755)
entry(4, "dev/console", 0o020600, major=5, minor=1)
entry(5, "init", 0o100755, open(sys.argv[1], "rb").read())
entry(6, "bin/busybox", 0o100755, open(sys.argv[2], "rb").read())
entry(7, "ubuntu_hello.ko", 0o100644, open(sys.argv[3], "rb").read())
entry(0, "TRAILER!!!", 0)
open(sys.argv[4], "wb").write(out)
PY

# 5. Boot the Ubuntu kernel image.
DATA=()
if [ -n "${QEMU_DATA_DIR:-}" ]; then
    DATA=(-L "$QEMU_DATA_DIR" -L "$QEMU_DATA_DIR/../qemu")
fi
ACCEL=(-cpu max)
[ -w /dev/kvm ] && ACCEL=(-enable-kvm -cpu host)
timeout 600 qemu-system-x86_64 "${DATA[@]}" "${ACCEL[@]}" -smp 2 -m 1024 \
    -nographic -vga none -nic none -no-reboot \
    -kernel "$ROOT/boot/vmlinuz-$KVER" -initrd "$OUT/initramfs.cpio" \
    -append "console=ttyS0 loglevel=4 log_buf_len=4M panic=-1 rdinit=/init" \
    < /dev/null > "$OUT/serial.log" 2>&1 || { echo "FAIL: QEMU: $OUT/serial.log" >&2; exit 1; }

# 6. Verdict from the guest's whole dmesg.
python3 -I - "$OUT/serial.log" "$KVER" "$CYCLES" <<'PY'
import re, sys
log = open(sys.argv[1], errors="replace").read().replace("\r", "")
kver, cycles = sys.argv[2], int(sys.argv[3])
def one(pattern):
    m = re.search(pattern, log, re.M)
    if not m:
        sys.exit(f"FAIL: '{pattern}' missing from {sys.argv[1]}")
    return m.group(1)
booted = one(r"X4 kernel (\S+)$")
done = int(one(r"^X4 cycles (\d+)$"))
tainted = int(one(r"^X4 tainted (\d+)$"))
dmesg = one(r"^X4 DMESG BEGIN\n((?:.*\n)*?)X4 DMESG END$").splitlines()
during = dmesg[int(one(r"^X4 BEFORE (\d+)$")):]
loaded = sum("ubuntu_hello: loaded" in l for l in dmesg)
unloaded = sum("ubuntu_hello: unloaded" in l for l in dmesg)
splat = re.compile(r"WARNING:|\bBUG\b|Oops|Call Trace|cut here|general protection|"
                   r"Kernel panic|UBSAN|KASAN|refcount_t")
splats = [l for l in dmesg if splat.search(l)]
def level(line):
    m = re.match(r"<(\d+)>", line)
    return int(m.group(1)) & 7 if m else 7
# Loading any out-of-tree module prints this one warning-level notice, once.
taint_notice = "loading out-of-tree module taints kernel"
loud = [l for l in during if level(l) <= 4]
unexpected = [l for l in loud if taint_notice not in l]
print(f"guest kernel {booted}; cycles {done}/{cycles}; loaded {loaded}; unloaded {unloaded}")
print(f"tainted {tainted} (4096 out-of-tree, 8192 unsigned); dmesg lines {len(dmesg)}, "
      f"{len(during)} during the cycles")
print(f"splat lines {len(splats)}; warning-or-worse lines during the cycles {len(loud)}")
for l in loud + splats[:20]:
    print("  " + l)
# Any taint other than out-of-tree and unsigned (W, D, ...) is a failure.
ok = (booted == kver and done == loaded == unloaded == cycles and not splats
      and not unexpected and len(loud) <= 1 and tainted & ~(4096 | 8192) == 0)
print(("SUCCESS" if ok else "FAIL") + f": {sys.argv[1]}")
sys.exit(0 if ok else 1)
PY

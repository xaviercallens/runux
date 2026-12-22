#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# G6a host-side check of the virtio-gpu 2D path: boot RunuX with `gpu_hold`
# (the kernel fills a framebuffer with a fixed pattern, creates a resource,
# attaches the framebuffer, sets scanout 0, transfers and flushes, then halts),
# take a QMP screendump of the display QEMU shows, and require
#   hash(screendump pixels) == hash the guest printed == hash of the pattern
#   recomputed here,
# all FNV-1a 64 over the R, G, B bytes of the P6 PPM body, plus an exact
# pixel-by-pixel comparison with the recomputed pattern.
#
# Usage: scripts/virtio_gpu_screendump.sh [--boots N] [--timeout SECONDS]
# Honours QEMU_DATA_DIR (firmware directory, as the boot test) and
# QEMU_MODULE_DIR (where QEMU finds hw-display-virtio-gpu-pci.so).
# GPU_DEVICE replaces the device model (default virtio-gpu-pci; e.g.
# virtio-gpu-gl-pci with GPU_QEMU_ARGS="-display egl-headless" to run the same
# 2D path through virglrenderer). The features the device offers are printed
# from QMP x-query-virtio-status.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BOOTS=3
TIMEOUT=60
while [ $# -gt 0 ]; do
    case "$1" in
        --boots) BOOTS="$2"; shift 2 ;;
        --timeout) TIMEOUT="$2"; shift 2 ;;
        *) echo "usage: $0 [--boots N] [--timeout SECONDS]" >&2; exit 2 ;;
    esac
done
WIDTH=1024
HEIGHT=768
TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
KERNEL="$TARGET_DIR/x86_64-unknown-none/release/x86_64_qemu_harness"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

echo "[1/3] Building kernel/x86_64 (release)..."
(cd "$REPO_ROOT/kernel/x86_64" && CARGO_TARGET_DIR="$TARGET_DIR" cargo build --release)

echo "[2/3] Building the GRUB ISO with 'gpu_hold' on the command line..."
mkdir -p "$WORK/iso/boot/grub"
cp "$KERNEL" "$WORK/iso/boot/x86_64_qemu_harness"
cat > "$WORK/iso/boot/grub/grub.cfg" <<EOF
set timeout=0
set default=0
menuentry "RunuX x86_64 (virtio-gpu screendump)" {
    multiboot2 /boot/x86_64_qemu_harness gpu_hold
    boot
}
EOF
grub-mkrescue -o "$WORK/runux.iso" "$WORK/iso" 2>/dev/null

QEMU_L_ARGS=()
if [ -n "${QEMU_DATA_DIR:-}" ]; then QEMU_L_ARGS=(-L "$QEMU_DATA_DIR"); fi

PASSED=0
for i in $(seq 1 "$BOOTS"); do
    echo "[3/3] Boot $i of $BOOTS"
    SERIAL="$WORK/serial-$i.log"
    SOCK="$WORK/qmp-$i.sock"
    PPM="$WORK/screen-$i.ppm"
    read -r -a EXTRA <<< "${GPU_QEMU_ARGS:--display none}"
    timeout "$TIMEOUT" qemu-system-x86_64 "${QEMU_L_ARGS[@]}" "${EXTRA[@]}" -smp 2 -m 256 \
        -cdrom "$WORK/runux.iso" -vga none -nic none \
        -device "${GPU_DEVICE:-virtio-gpu-pci},xres=$WIDTH,yres=$HEIGHT" \
        -serial "file:$SERIAL" -monitor none -qmp "unix:$SOCK,server=on,wait=off" \
        -device isa-debug-exit,iobase=0xf4,iosize=0x04 -no-reboot &
    QEMU_PID=$!
    set +e
    python3 -I - "$SERIAL" "$SOCK" "$PPM" "$TIMEOUT" "$WIDTH" "$HEIGHT" <<'PY'
import json, re, socket, sys, time

serial, sock_path, ppm, timeout, width, height = sys.argv[1:]
timeout, width, height = float(timeout), int(width), int(height)
deadline = time.monotonic() + timeout

def wait_for(pred, what):
    while time.monotonic() < deadline:
        r = pred()
        if r:
            return r
        time.sleep(0.2)
    sys.exit(f"FAIL: timed out waiting for {what}")

def serial_text():
    try:
        return open(serial, "rb").read().decode("latin-1")
    except FileNotFoundError:
        return ""

def connect():
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    try:
        s.connect(sock_path)
        return s
    except OSError:
        s.close()
        return None
s = wait_for(connect, "the QMP socket")
f = s.makefile("rw")
def call(cmd, **args):
    f.write(json.dumps({"execute": cmd, "arguments": args} if args else {"execute": cmd}) + "\n")
    f.flush()
    while True:
        r = json.loads(f.readline())
        if "return" in r or "error" in r:
            return r
json.loads(f.readline())  # greeting
call("qmp_capabilities")
for dev in call("x-query-virtio").get("return", []):
    if dev.get("name") == "virtio-gpu":
        st = call("x-query-virtio-status", path=dev["path"]).get("return", {})
        feats = st.get("host-features", {})
        print("device features offered:", ", ".join(feats.get("dev-features", [])) or "none")
text = wait_for(lambda: (t := serial_text()) and ("[GPU] hold:" in t or "[GPU] FAIL" in t) and t,
                "the guest's hold line")
if "[GPU] FAIL" in text:
    sys.exit("FAIL: the guest reported: " + text[text.index("[GPU] FAIL"):].splitlines()[0])
m = re.search(r"\[GPU\] virtio-gpu 2d: resource=1 (\d+)x(\d+) .* frame_fnv1a=0x([0-9a-f]{16})", text)
if not m or (int(m[1]), int(m[2])) != (width, height):
    sys.exit("FAIL: no 2D line for %dx%d in the guest output" % (width, height))
guest = int(m[3], 16)

r = call("screendump", filename=ppm)
if "error" in r:
    sys.exit(f"FAIL: screendump: {r['error']}")
call("quit")

data = open(ppm, "rb").read()
hdr = re.match(rb"P6\s+(\d+)\s+(\d+)\s+255\s", data)
if not hdr:
    sys.exit("FAIL: the screendump is not a P6 PPM with maxval 255")
w, h = int(hdr[1]), int(hdr[2])
body = data[hdr.end():]
if (w, h) != (width, height) or len(body) != w * h * 3:
    sys.exit(f"FAIL: screendump is {w}x{h} with {len(body)} bytes of pixels")

def fnv1a(bs):
    x = 0xCBF29CE484222325
    for b in bs:
        x = ((x ^ b) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return x

# The pattern of kcore::virtio_gpu::pattern, written again here.
want = bytearray(w * h * 3)
for y in range(h):
    for x in range(w):
        i = (y * w + x) & 0xFFFFFFFF
        k = 3 * (y * w + x)
        want[k] = ((x * 3) ^ y) & 0xFF
        want[k + 1] = (y * 5 + (x >> 2)) & 0xFF
        want[k + 2] = ((i * 0x9E3779B1) & 0xFFFFFFFF) >> 24
screen, host = fnv1a(body), fnv1a(want)
diff = sum(1 for k in range(0, len(body), 3) if body[k:k + 3] != want[k:k + 3])
print(f"guest_fnv1a={guest:#018x} screendump_fnv1a={screen:#018x} pattern_fnv1a={host:#018x} "
      f"size={w}x{h} differing_pixels={diff}")
sys.exit(0 if guest == screen == host and diff == 0 else "FAIL: hashes or pixels differ")
PY
    RC=$?
    set -e
    kill "$QEMU_PID" 2>/dev/null || true
    wait "$QEMU_PID" 2>/dev/null || true
    if [ "$RC" -eq 0 ]; then
        PASSED=$((PASSED + 1))
    else
        echo "--- guest serial output, boot $i ---" >&2
        cat "$SERIAL" >&2 || true
    fi
done

echo "screendump matches: $PASSED of $BOOTS boots"
[ "$PASSED" -eq "$BOOTS" ]

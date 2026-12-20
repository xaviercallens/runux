#!/usr/bin/env bash
# Step G1 (TODO.md): run llama2.c (MIT, github.com/karpathy/llama2.c) with the
# stories260K model, statically linked at 0x400000, on RunuX and on a
# distribution Linux kernel under identical QEMU/KVM settings. The generated
# text must be identical; tokens/s is printed for both.
# Usage: scripts/g1_llama.sh [--runs N] [--cpu C] [--model stories260K|stories15M]
# stories260K (default) is decoded greedily; stories15M (60 MB, downloaded, never
# committed) is sampled at temperature 0.8 with seed 1, over its 256 positions.
# Environment: LLAMA_DIR (download cache; holds llama2.c/ and the models,
#   never committed), LINUX_PKG, CACHE, QEMU_DATA_DIR (as for the
#   boot scripts), G1_BUFFERED=1 (hold the per-token flushes back, so that
#   tok/s leaves the console out). Needs /dev/kvm, gcc with static glibc, git, curl,
#   grub-mkrescue and qemu-system-x86_64.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RUNS=5
CPU=2
MODEL=stories260K
while [ $# -gt 0 ]; do
    case "$1" in
        --runs) RUNS="$2"; shift 2 ;;
        --cpu) CPU="$2"; shift 2 ;;
        --model) MODEL="$2"; shift 2 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
TARGET="${CARGO_TARGET_DIR:-$REPO/target}"
export CARGO_TARGET_DIR="$TARGET"
SRC="${LLAMA_DIR:-$TARGET/g1/src}"
PKG="${LINUX_PKG:-linux-image-7.0.0-48-generic}"
CACHE="${CACHE:-$TARGET/linux-cache}"
[ -w /dev/kvm ] || { echo "ERROR: /dev/kvm is not writable" >&2; exit 1; }
mkdir -p "$SRC" "$CACHE" "$TARGET/g1"
OUT="$(mktemp -d "$TARGET/g1/run-XXXXXX")"

# 1. Sources and model, pinned by commit and SHA-256.
COMMIT=350e04fe35433e6d2941dce5a1f53308f87058eb
if [ ! -d "$SRC/llama2.c" ]; then
    git clone -q https://github.com/karpathy/llama2.c "$SRC/llama2.c"
    git -C "$SRC/llama2.c" checkout -q "$COMMIT"
fi
HF=https://huggingface.co/karpathy/tinyllamas/resolve/main
case "$MODEL" in
    stories260K)
        TOKENIZER="$SRC/tok512.bin"
        TEMPERATURE=0.0
        [ -f "$SRC/stories260K.bin" ] || curl -sfL -o "$SRC/stories260K.bin" "$HF/stories260K/stories260K.bin"
        [ -f "$TOKENIZER" ] || curl -sfL -o "$TOKENIZER" "$HF/stories260K/tok512.bin"
        MODEL_SHA=b0a507e7ad0f626624f17112325e66691f9076d622e1d3274d103d00299f2696
        TOKENIZER_SHA=037cb335abb25d1fa9e8ecae30ed2a3a8ace9302862ebcdc05d51a6bbb10c312 ;;
    stories15M)
        TOKENIZER="$SRC/llama2.c/tokenizer.bin" # part of the pinned checkout
        TEMPERATURE=0.8
        # Via a temporary name: an interrupted download must not look complete.
        if [ ! -f "$SRC/stories15M.bin" ]; then
            curl -sfL -o "$SRC/stories15M.bin.part" "$HF/stories15M.bin"
            mv "$SRC/stories15M.bin.part" "$SRC/stories15M.bin"
        fi
        MODEL_SHA=cd590644d963867a2b6e5a1107f51fad663c41d79c149fbecbbb1f95fa81f49a
        TOKENIZER_SHA=50a52ef822ee9e83de5ce9d0be0a025a773d019437f58b5ff9dcafb063ece361 ;;
    *) echo "unknown model: $MODEL" >&2; exit 2 ;;
esac
sha256sum -c --quiet <<SUMS
9c4f2d5c6ae01b71726d1cc37530d71e60bff0ec7cc012565f16a43c1ca658bd  $SRC/llama2.c/run.c
$MODEL_SHA  $SRC/$MODEL.bin
$TOKENIZER_SHA  $TOKENIZER
SUMS

# 2. One static binary for both systems, loaded at 0x400000.
cp "$SRC/$MODEL.bin" "$OUT/model.bin"
cp "$TOKENIZER" "$OUT/tok.bin"
cat > "$OUT/data.S" <<'ASM'
    .section .rodata
    .balign 4096
    .globl g1_model, g1_model_end, g1_tok, g1_tok_end
g1_model:
    .incbin "model.bin"
g1_model_end:
    .balign 8
g1_tok:
    .incbin "tok.bin"
g1_tok_end:
    .section .note.GNU-stack,"",@progbits
ASM
gcc -O3 -fno-pie -Dmain=llama_main -c "$SRC/llama2.c/run.c" -o "$OUT/run.o"
(cd "$OUT" && gcc -c data.S -o data.o)
gcc -O2 -Wall -static -no-pie -Wl,-Ttext-segment=0x400000 \
    -Wl,--wrap=fopen,--wrap=open,--wrap=close,--wrap=mmap,--wrap=munmap,--wrap=fflush \
    ${G1_BUFFERED:+-DG1_BUFFERED} -DG1_TEMPERATURE="\"$TEMPERATURE\"" \
    "$REPO/bench/user/g1_shim.c" "$OUT/run.o" "$OUT/data.o" -lm -o "$OUT/llama"
echo "binary sha256: $(sha256sum "$OUT/llama" | cut -d' ' -f1)"

# 3. Linux: the distribution kernel, the binary as /init.
VMLINUZ="$(find "$CACHE/$PKG" -name 'vmlinuz-*' 2>/dev/null | head -1 || true)"
if [ -z "$VMLINUZ" ]; then
    mkdir -p "$CACHE/$PKG"
    (cd "$CACHE" && apt-get download "$PKG")
    dpkg -x "$(find "$CACHE" -maxdepth 1 -name "${PKG}_*.deb" | head -1)" "$CACHE/$PKG"
    VMLINUZ="$(find "$CACHE/$PKG" -name 'vmlinuz-*' | head -1)"
fi
python3 - "$OUT/llama" "$OUT/initramfs.cpio" <<'PY'
import sys
out = bytearray()
def entry(ino, name, mode, data=b"", major=0, minor=0):
    fields = [ino, mode, 0, 0, 1, 0, len(data), 0, 0, major, minor, len(name) + 1, 0]
    out.extend(b"070701" + b"".join(b"%08X" % f for f in fields) + name.encode() + b"\0")
    out.extend(b"\0" * (-len(out) % 4))
    out.extend(data)
    out.extend(b"\0" * (-len(out) % 4))
entry(1, "dev", 0o040755)
entry(2, "dev/console", 0o020600, major=5, minor=1)
entry(3, "init", 0o100755, open(sys.argv[1], "rb").read())
entry(0, "TRAILER!!!", 0)
open(sys.argv[2], "wb").write(out)
PY

# 4. Boot both RUNS times, interleaved, same CPU, same -cpu, memory and vCPUs.
(cd "$REPO/kernel/x86_64" && cargo build --release -q)
DATA=()
if [ -n "${QEMU_DATA_DIR:-}" ]; then
    DATA=(-L "$QEMU_DATA_DIR" -L "$QEMU_DATA_DIR/../qemu")
fi
text() { # serial log -> the program's output, without the timing line
    sed 's/\r$//' "$1" | awk '/G1 BEGIN$/{f=1;next} /^G1 END$/{exit} f' \
        | sed 's/achieved tok\/s: [0-9.]*//' | sed '/^$/d'
}
rate() { sed -n 's/.*achieved tok\/s: \([0-9.]*\).*/\1/p' "$1" | head -1; }
: > "$OUT/runux.rates"
: > "$OUT/linux.rates"
for i in $(seq 1 "$RUNS"); do
    # The kernel runs the boot module three times; the first run is measured.
    # One boot holds the whole kernel test suite and three generations, hence
    # the long timeout. TMPDIR keeps the ISO, as large as the model, in $OUT.
    RUNUX_CMDLINE=busybox RUNUX_MODULE="$OUT/llama" SERIAL_OUT="$OUT/runux-$i.log" \
        QEMU_EXTRA_ARGS="-enable-kvm -cpu host -m 512" \
        TMPDIR="$OUT" taskset -c "$CPU" "$REPO/scripts/x86_64_boot_test.sh" --timeout 600 \
        > "$OUT/boot-$i.log" 2>&1 \
        || { echo "FAIL: RunuX boot, see $OUT/boot-$i.log" >&2; tail -30 "$OUT/boot-$i.log" >&2; exit 1; }
    timeout 300 taskset -c "$CPU" qemu-system-x86_64 "${DATA[@]}" \
        -enable-kvm -cpu host -smp 2 -m 512 -nographic -vga none -nic none -no-reboot \
        -kernel "$VMLINUZ" -initrd "$OUT/initramfs.cpio" \
        -append "console=ttyS0 quiet loglevel=0 panic=-1 isolcpus=1 rdinit=/init" \
        < /dev/null > "$OUT/linux-$i.log" 2>&1 \
        || { echo "FAIL: Linux boot, see $OUT/linux-$i.log" >&2; exit 1; }
    for os in runux linux; do
        text "$OUT/$os-$i.log" > "$OUT/$os-$i.txt"
        r="$(rate "$OUT/$os-$i.log")"
        [ -s "$OUT/$os-$i.txt" ] && [ -n "$r" ] \
            || { echo "FAIL: no output in $OUT/$os-$i.log" >&2; exit 1; }
        echo "$r" >> "$OUT/$os.rates"
    done
    cmp "$OUT/linux-1.txt" "$OUT/linux-$i.txt" && cmp "$OUT/linux-1.txt" "$OUT/runux-$i.txt" \
        || { echo "G1 FAIL: text differs in run $i ($OUT)" >&2; exit 1; }
    grep -ah "G1 CLOCK" "$OUT/runux-$i.log" | head -1 | sed 's/\r$//;s/^/  RunuX /'
    grep -ah "G1 CLOCK" "$OUT/linux-$i.log" | head -1 | sed 's/\r$//;s/^/  Linux /'
    echo "run $i: identical; tok/s RunuX $(tail -1 "$OUT/runux.rates") Linux $(tail -1 "$OUT/linux.rates"); host load $(cut -d' ' -f1 /proc/loadavg)"
done
echo "--- generated text ($MODEL, temperature $TEMPERATURE, seed 1)"
cat "$OUT/linux-1.txt"
echo "---"
for os in runux linux; do
    sort -n "$OUT/$os.rates" | awk -v os="$os" '{a[NR]=$1}
        END{m=NR%2?a[(NR+1)/2]:(a[NR/2]+a[NR/2+1])/2
            printf "%s tok/s: median %.1f, min %.1f, max %.1f (%d runs)\n", os, m, a[1], a[NR], NR}'
done
if grep -h "unknown system call" "$OUT"/runux-*.log | sort | uniq -c; then :; fi
echo "G1 PASS: identical text on RunuX and Linux ($RUNS runs); logs in $OUT"

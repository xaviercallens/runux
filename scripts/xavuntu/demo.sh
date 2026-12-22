#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# X9 (docs/CHANTIER_XAVUNTU.md): one-command reproducible demo of the Xavuntu
# companion. Exits 0 only if every row of the summary table passes.
#
#   1. builds the .deb (packaging/xavuntu/build.sh) and unpacks it; the companion
#      tool used below is the one installed by that package;
#   2. builds the RunuX kernel twice (scripts/reproducible_build.sh) and writes
#      the hash list; builds the Robertson worker (the H3 example) and adds its
#      hash to the list;
#   3. checks both images against the list, and checks that a one-byte change
#      in the worker is refused (exit 3, no VM started);
#   4. starts the RunuX companion VM through the tool, solves Robertson over UDP;
#   5. runs the same worker on the host (Linux reference, SSE2 libm) and
#      compares the two answers bit for bit, step counts included.
#
# Usage: scripts/xavuntu/demo.sh PATH/TO/rusty-SUNDIALS [--cpu N]
#   The path is cloned (git clone --local) first; the working tree is never touched.
# Environment:
#   DEMO_WORK=DIR      working directory (default: a new directory under TMPDIR)
#   DEMO_TARGET=DIR    cargo target directory for the worker (default: DEMO_WORK/target)
#   QEMU_LOCK=FILE     lock taken around QEMU with flock (default: none)
#   QEMU_DATA_DIR      passed to QEMU (-L)
# Needs /dev/kvm, qemu-system-x86_64, grub-mkrescue, dpkg-deb, cargo, python3.
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SRC="${1:?usage: $0 path/to/rusty-SUNDIALS [--cpu N]}"
shift
CPU=""
while [ $# -gt 0 ]; do
    case "$1" in
        --cpu) CPU="$2"; shift 2 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
for tool in git cargo dpkg-deb sha256sum python3 grub-mkrescue qemu-system-x86_64; do
    command -v "$tool" >/dev/null 2>&1 || { echo "ERROR: $tool not found on PATH" >&2; exit 2; }
done
[ -w /dev/kvm ] || { echo "ERROR: /dev/kvm is not writable" >&2; exit 2; }

WORK="${DEMO_WORK:-$(mktemp -d "${TMPDIR:-/tmp}/xavuntu-demo.XXXXXX")}"
mkdir -p "$WORK"
TARGET="${DEMO_TARGET:-$WORK/target}"

ROWS=()
FAILED=0
row() { # name, status (PASS/FAIL), detail
    ROWS+=("$(printf '%-34s %-5s %s' "$1" "$2" "$3")")
    [ "$2" = PASS ] || FAILED=1
}
summary() {
    echo
    echo "Xavuntu demo summary"
    printf '%-34s %-5s %s\n' "step" "state" "detail"
    printf '%-34s %-5s %s\n' "----" "-----" "------"
    local r
    for r in "${ROWS[@]}"; do echo "$r"; done
    echo
    if [ "$FAILED" -eq 0 ]; then echo "RESULT: PASS"; else echo "RESULT: FAIL"; fi
    [ "$FAILED" -eq 0 ]
}
die() { row "$1" FAIL "$2"; summary; exit 1; }

# 1. The package.
DEB_OUT="$WORK/deb"
if ! DEB="$("$REPO/packaging/xavuntu/build.sh" "$DEB_OUT" 2>"$WORK/deb.log")"; then
    tail -n 20 "$WORK/deb.log" >&2
    die "build .deb" "packaging/xavuntu/build.sh failed"
fi
NFILES=$(dpkg-deb -c "$DEB" | grep -c -v '/$')
mkdir -p "$WORK/root"
dpkg-deb -x "$DEB" "$WORK/root"
COMPANION="$WORK/root/usr/bin/runux-companion"
[ -x "$COMPANION" ] || die "build .deb" "runux-companion missing from the package"
row "build .deb" PASS "$(basename "$DEB"), $NFILES files, sha256 $(sha256sum "$DEB" | cut -c1-16)"

# 2a. The kernel: two builds from two exports of HEAD, identical or no list.
HASHES="$WORK/HASHES"
KERNEL="$WORK/runux.elf"
if ! REPRO_WORK="$WORK/repro" REPRO_MANIFEST="$HASHES" REPRO_KERNEL_OUT="$KERNEL" \
    "$REPO/scripts/reproducible_build.sh" >"$WORK/repro.log" 2>&1; then
    tail -n 20 "$WORK/repro.log" >&2
    die "reproducible kernel build" "two builds differ or failed"
fi
KHASH=$(sha256sum "$KERNEL" | cut -d' ' -f1)
row "reproducible kernel build" PASS "2 builds, sha256 ${KHASH:0:16}"

# 2b. The worker: the H3 example, static, linked where RunuX loads programs.
CLONE="$WORK/rusty-sundials"
rm -rf "$CLONE"
git clone -q --local "$SRC" "$CLONE" || die "build worker" "cannot clone $SRC"
cp "$REPO/scripts/h3/sweep_worker.rs" "$CLONE/examples/h3_worker.rs"
printf '\n[[example]]\nname = "h3_worker"\npath = "h3_worker.rs"\n' >> "$CLONE/examples/Cargo.toml"
[ -f "$CLONE/Cargo.lock" ] || (cd "$CLONE" && cargo generate-lockfile --offline >/dev/null 2>&1)
if ! (cd "$CLONE" && RUSTFLAGS="-C target-feature=+crt-static -C relocation-model=static -C link-arg=-Wl,--image-base=0x400000" \
    CARGO_TARGET_DIR="$TARGET" cargo build --release --locked --offline --example h3_worker \
    --target x86_64-unknown-linux-gnu) >"$WORK/worker.log" 2>&1; then
    tail -n 20 "$WORK/worker.log" >&2
    die "build worker" "cargo build failed"
fi
WORKER="$WORK/worker"
cp "$TARGET/x86_64-unknown-linux-gnu/release/examples/h3_worker" "$WORKER"
chmod 755 "$WORKER"
SUNDIALS_REV="$(git -C "$SRC" rev-parse --short HEAD)"
(cd "$WORK" && sha256sum worker >> "$HASHES")
row "build worker" PASS "rusty-SUNDIALS $SUNDIALS_REV, sha256 $(sha256sum "$WORKER" | cut -c1-16)"

# 3. Hash check, and a refusal of a changed worker.
if "$COMPANION" --kernel "$KERNEL" --module "$WORKER" --manifest "$HASHES" --verify-only >"$WORK/verify.log" 2>&1; then
    row "hash list: kernel and worker" PASS "both images match the list"
else
    cat "$WORK/verify.log" >&2
    die "hash list: kernel and worker" "images do not match the list"
fi
mkdir -p "$WORK/tamper"
cp "$WORKER" "$WORK/tamper/worker"
python3 -c 'import sys; f = open(sys.argv[1], "r+b"); f.seek(4096); b = f.read(1); f.seek(4096); f.write(bytes([b[0] ^ 1]))' "$WORK/tamper/worker"
"$COMPANION" --kernel "$KERNEL" --module "$WORK/tamper/worker" --manifest "$HASHES" >"$WORK/tamper.log" 2>&1
TAMPER_RC=$?
if [ "$TAMPER_RC" -eq 3 ] && grep -q "REFUSED: worker" "$WORK/tamper.log" && ! grep -q "VM started" "$WORK/tamper.log"; then
    row "changed worker is refused" PASS "exit 3, no VM started"
else
    row "changed worker is refused" FAIL "exit $TAMPER_RC"
fi

# 4. Start the companion VM and solve Robertson over UDP; the tool also runs
# the Linux reference and exits non-zero on any difference.
K1=0.04; K2=3e7; K3=1e4
ARGS=(--kernel "$KERNEL" --module "$WORKER" --manifest "$HASHES" --k1 $K1 --k2 $K2 --k3 $K3 --reference)
[ -n "$CPU" ] && ARGS+=(--cpu "$CPU")
[ -n "${QEMU_LOCK:-}" ] && ARGS+=(--qemu-prefix "flock $QEMU_LOCK")
START=$(date +%s.%N)
"$COMPANION" "${ARGS[@]}" >"$WORK/companion.log" 2>&1
RC=$?
END=$(date +%s.%N)
ANSWER=$(sed -n 's/^answer: //p' "$WORK/companion.log")
if [ "$RC" -ne 0 ] || [ -z "$ANSWER" ]; then
    tail -n 20 "$WORK/companion.log" >&2
    die "companion VM solves Robertson" "tool exit $RC"
fi
row "companion VM solves Robertson" PASS "UDP answer in $(awk -v a="$START" -v b="$END" 'BEGIN{printf "%.1f", b-a}') s incl. boot"

# 5. Independent bit-for-bit comparison, not relying on the tool's own verdict.
REF=$(python3 - "$WORKER" "$K1" "$K2" "$K3" <<'PY'
import os, struct, subprocess, sys
w, *k = sys.argv[1:]
h = lambda v: "%016x" % struct.unpack("<Q", struct.pack("<d", float(v)))[0]
req = "P 1 %s %s %s\nQ\n" % tuple(h(v) for v in k)
env = dict(os.environ, GLIBC_TUNABLES="glibc.cpu.hwcaps=-AVX2,-FMA")
print(subprocess.run([w, "local"], input=req.encode(), capture_output=True, check=True, env=env).stdout.decode().strip())
PY
)
if [ "$REF" = "$ANSWER" ] && [ "${ANSWER%% *}" = "R" ]; then
    row "RunuX vs Linux, bit for bit" PASS "$ANSWER"
else
    row "RunuX vs Linux, bit for bit" FAIL "RunuX '$ANSWER' Linux '$REF'"
fi
summary

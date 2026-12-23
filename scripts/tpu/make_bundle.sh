#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Builds, on this host, everything a TPU VM session needs that a TPU VM cannot
# build (it has no Rust toolchain), and packs it into one tarball with a
# SHA-256 of every file (docs/TPU_SESSION.md):
#
#   artifacts/x86_64_qemu_harness  RunuX kernel image (Multiboot2 ELF)
#   artifacts/offload-guest        G4 client, static, the guest's boot module;
#                                  also the host-side digest tool (--digests)
#   artifacts/offload-server       G4 CPU server, static: the CPU baseline
#   scripts/x86_64_boot_test.sh    the boot script CI runs (RUNUX_KERNEL=...)
#   scripts/tpu/*                  VM-side scripts
#   tools/tpu_offload/             the TPU server, if present in this tree, with
#                                  its resident-model mode (g4_resident.py, run
#                                  by the JAX venv bootstrap.sh makes) and the
#                                  host reference resident_reference.py
#   SOURCE.txt, SHA256SUMS
#
# Usage: scripts/tpu/make_bundle.sh OUT_DIR
# Prints the tarball path and the SHA-256 of its SHA256SUMS on the last two
# lines; run_session.sh checks both.
set -euo pipefail
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OUT="${1:?usage: make_bundle.sh OUT_DIR}"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
TARGET="${CARGO_TARGET_DIR:-$REPO/target}"
STAGE="$(mktemp -d "$OUT/stage-XXXXXX")"
trap 'rm -rf "$STAGE"' EXIT

echo "[bundle] kernel"
(cd "$REPO/kernel/x86_64" && CARGO_TARGET_DIR="$TARGET" cargo build --release -q)
echo "[bundle] offload client and CPU server (static, plain x86-64)"
# Same flags as scripts/g4b_crossover.sh for the guest. The server is built for
# plain x86-64 too: the TPU VM's CPU model is not known here.
(cd "$REPO" && RUSTFLAGS="-C target-feature=+crt-static -C relocation-model=static -C link-arg=-Wl,--image-base=0x400000" \
    CARGO_TARGET_DIR="$TARGET/tpu-bundle" cargo build --release -q -p runux-offload \
    --bin offload-guest --bin offload-server --target x86_64-unknown-linux-gnu)

mkdir -p "$STAGE/artifacts" "$STAGE/scripts/tpu"
cp "$TARGET/x86_64-unknown-none/release/x86_64_qemu_harness" "$STAGE/artifacts/"
cp "$TARGET/tpu-bundle/x86_64-unknown-linux-gnu/release/offload-guest" "$STAGE/artifacts/"
cp "$TARGET/tpu-bundle/x86_64-unknown-linux-gnu/release/offload-server" "$STAGE/artifacts/"
cp "$REPO/scripts/x86_64_boot_test.sh" "$STAGE/scripts/"
for f in bootstrap.sh experiment.sh watchdog.sh tpu_selfcheck.py summarize.py build_qemu.sh tpu_bench.py tpu_bench_jax.py \
    resident_summary.py; do
    cp "$REPO/scripts/tpu/$f" "$STAGE/scripts/tpu/"
done
if [ -f "$REPO/tools/tpu_offload/server.py" ]; then
    mkdir -p "$STAGE/tools"
    cp -R "$REPO/tools/tpu_offload" "$STAGE/tools/"
    find "$STAGE/tools" -name __pycache__ -prune -exec rm -rf {} +
else
    echo "[bundle] WARNING: tools/tpu_offload/server.py is absent; the session will run the CPU baseline only" >&2
fi
{
    echo "source: $(git -C "$REPO" rev-parse HEAD 2>/dev/null || echo unknown), $(git -C "$REPO" status --short 2>/dev/null | wc -l) changed files"
    echo "built: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "rustc: $(rustc --version)"
} > "$STAGE/SOURCE.txt"
(cd "$STAGE" && find . -type f -printf '%P\n' | LC_ALL=C sort | xargs -d '\n' sha256sum > "$OUT/.SHA256SUMS.tmp")
mv "$OUT/.SHA256SUMS.tmp" "$STAGE/SHA256SUMS"
SUMS_SHA="$(sha256sum "$STAGE/SHA256SUMS" | cut -d' ' -f1)"
TAR="$OUT/runux-tpu-bundle-${SUMS_SHA:0:12}.tar.gz"
tar -C "$STAGE" -czf "$TAR" .
echo "[bundle] $(wc -l < "$STAGE/SHA256SUMS") files"
echo "BUNDLE=$TAR"
echo "SUMS_SHA256=$SUMS_SHA"

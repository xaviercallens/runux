#!/usr/bin/env bash
# Reproducible build check for the RunuX x86_64 kernel.
#
# Exports the committed tree (git archive HEAD) into two separate directories
# with different path lengths, builds kernel/x86_64 in release mode in each,
# and compares the SHA-256 of the resulting ELF. Exits 0 only if the hashes
# are identical; exits 1 otherwise.
#
# Path-dependent output is neutralised with --remap-path-prefix (the copy
# roots, the cargo home and the sysroot are mapped to fixed names), and
# SOURCE_DATE_EPOCH is pinned to the timestamp of HEAD.
#
# Usage: scripts/reproducible_build.sh
# Environment:
#   REPRO_WORK=DIR      working directory (default: a new mktemp directory)
#   REPRO_KEEP=1        keep the working directory afterwards
#   REPRO_PERTURB=1     self-test: make the second build differ (must exit 1)
#   REPRO_MANIFEST=FILE on success, write the hash list of the reproduced kernel
#                       (`sha256sum` format, name runux.elf) for scripts/xavuntu/
#   REPRO_KERNEL_OUT=FILE  on success, also copy the reproduced kernel there
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
KERNEL_REL="kernel/x86_64"
BIN_NAME="x86_64_qemu_harness"
TARGET_TRIPLE="x86_64-unknown-none"

for tool in git cargo sha256sum tar; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "ERROR: $tool not found on PATH." >&2
        exit 2
    fi
done

WORK="${REPRO_WORK:-$(mktemp -d "${TMPDIR:-/tmp}/runux-repro.XXXXXX")}"
mkdir -p "$WORK"
cleanup() {
    if [ "${REPRO_KEEP:-0}" != "1" ]; then
        # Only the scratch tree created above; never the repository itself.
        find "$WORK" -mindepth 1 -delete 2>/dev/null || true
        rmdir "$WORK" 2>/dev/null || true
    fi
}
trap cleanup EXIT

# Pin the timestamp to the committed HEAD so that any tool reading it agrees.
SOURCE_DATE_EPOCH="$(git -C "$REPO_ROOT" log -1 --format=%ct HEAD)"
export SOURCE_DATE_EPOCH

# Two copies of the committed tree, in directories of different lengths.
COPY_A="$WORK/a/runux"
COPY_B="$WORK/second-copy-with-a-longer-path/runux"

export_tree() {
    local dest="$1"
    mkdir -p "$dest"
    git -C "$REPO_ROOT" archive --format=tar HEAD | tar -x -C "$dest"
}

build_copy() {
    local copy="$1" label="$2" extra="${3:-}"
    local cargo_home="${CARGO_HOME:-$HOME/.cargo}"
    # Extra rustflags are appended to the target list in .cargo/config.toml,
    # which cargo merges with the remap flags given on the command line.
    local flags=(
        "--remap-path-prefix=$copy=/runux"
        "--remap-path-prefix=$cargo_home=/cargo"
    )
    if [ -n "$extra" ]; then
        flags+=("$extra")
    fi
    local toml="" f
    for f in "${flags[@]}"; do
        toml="$toml${toml:+, }\"$f\""
    done
    echo "[$label] building $KERNEL_REL from $copy"
    (
        cd "$copy/$KERNEL_REL"
        CARGO_TARGET_DIR="$copy/target" cargo build --release --locked \
            --config "target.$TARGET_TRIPLE.rustflags=[$toml]"
    ) >"$WORK/$label.log" 2>&1 || {
        echo "[$label] build failed, see $WORK/$label.log" >&2
        tail -n 40 "$WORK/$label.log" >&2
        exit 1
    }
}

# Cargo hashes the absolute path of path dependencies outside the workspace
# (crates/kcore) into the crate metadata, and that hash ends up in symbol
# names. The wrapper replaces it with a hash of the crate name alone, so the
# symbols do not depend on the directory the copy lives in.
RUSTC_WRAPPER_PATH="$WORK/rustc-wrapper.sh"
cat >"$RUSTC_WRAPPER_PATH" <<'WRAPPER'
#!/usr/bin/env bash
# Invoked by cargo as: rustc-wrapper <rustc> <args...>
args=("$@")
crate=""
for ((i = 0; i < ${#args[@]}; i++)); do
    if [ "${args[i]}" = "--crate-name" ]; then crate="${args[i+1]}"; fi
done
if [ -n "$crate" ]; then
    for ((i = 0; i < ${#args[@]}; i++)); do
        case "${args[i]}" in
            metadata=*) args[i]="metadata=$crate-runux" ;;
        esac
    done
fi
exec "${args[@]}"
WRAPPER
chmod +x "$RUSTC_WRAPPER_PATH"
export RUSTC_WRAPPER="$RUSTC_WRAPPER_PATH"

export_tree "$COPY_A"
export_tree "$COPY_B"

build_copy "$COPY_A" first
if [ "${REPRO_PERTURB:-0}" = "1" ]; then
    build_copy "$COPY_B" second "-Cdebuginfo=1"
else
    build_copy "$COPY_B" second
fi

BIN_A="$COPY_A/target/$TARGET_TRIPLE/release/$BIN_NAME"
BIN_B="$COPY_B/target/$TARGET_TRIPLE/release/$BIN_NAME"
for bin in "$BIN_A" "$BIN_B"; do
    if [ ! -f "$bin" ]; then
        echo "ERROR: missing build output $bin" >&2
        exit 1
    fi
done

HASH_A="$(sha256sum "$BIN_A" | cut -d' ' -f1)"
HASH_B="$(sha256sum "$BIN_B" | cut -d' ' -f1)"
echo "first  SHA-256: $HASH_A"
echo "second SHA-256: $HASH_B"

if [ "$HASH_A" = "$HASH_B" ]; then
    echo "REPRODUCIBLE: the two builds are identical."
    if [ -n "${REPRO_MANIFEST:-}" ]; then
        printf '%s  runux.elf\n' "$HASH_A" > "$REPRO_MANIFEST"
        echo "hash list written to $REPRO_MANIFEST"
    fi
    if [ -n "${REPRO_KERNEL_OUT:-}" ]; then
        cp "$BIN_A" "$REPRO_KERNEL_OUT"
    fi
    exit 0
fi
echo "NOT REPRODUCIBLE: the two builds differ." >&2
exit 1

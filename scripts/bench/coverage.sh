#!/usr/bin/env bash
# Line coverage of the first-party Rust the kernel runs (see docs/COVERAGE.md).
# Usage: scripts/bench/coverage.sh [--reuse] [--md docs/COVERAGE.md]
# Needs what scripts/loop/kernel_loop.sh needs, plus:
#   rustup component add llvm-tools-preview
# and binutils (objdump, addr2line). OVMF_CODE and QEMU_DATA_DIR are honoured.
set -euo pipefail
exec python3 "$(dirname "${BASH_SOURCE[0]}")/coverage.py" "$@"

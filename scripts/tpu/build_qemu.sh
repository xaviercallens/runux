#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Builds QEMU 10.2.1 (x86_64-softmmu only) from the upstream tarball into a
# prefix. The first TPU session ran under the QEMU 6.2 of Ubuntu 22.04 and the
# guest failed the "faults" test there; the development host uses QEMU 10.
# The tarball's SHA-256 was computed on 2026-12-22 from the file served by
# download.qemu.org (not checked against the project's signature).
# Usage: build_qemu.sh PREFIX [JOBS] [PYTHON]
set -euo pipefail
PREFIX="${1:?usage: build_qemu.sh PREFIX [JOBS] [PYTHON]}"
JOBS="${2:-$(nproc)}"
PY="${3:-python3}"
VER=10.2.1
SHA=a3717477d8e2c84d630bfffbc20f6cd3293eb45aa1e6dac6d0cc27689991c9e1
WORK="${QEMU_BUILD_DIR:-$(mktemp -d)}"
mkdir -p "$WORK"
cd "$WORK"
[ -f "qemu-$VER.tar.xz" ] || curl -sSfLO "https://download.qemu.org/qemu-$VER.tar.xz"
echo "$SHA  qemu-$VER.tar.xz" | sha256sum -c -
[ -d "qemu-$VER" ] || tar xf "qemu-$VER.tar.xz"
mkdir -p build && cd build
"../qemu-$VER/configure" --prefix="$PREFIX" --target-list=x86_64-softmmu --python="$PY" \
    --disable-docs --disable-tools --disable-guest-agent --disable-user --disable-gtk --disable-sdl \
    --disable-opengl --disable-vnc --disable-curses --disable-werror > configure.log 2>&1 || { tail -30 configure.log; exit 1; }
make -j"$JOBS" > make.log 2>&1 || { tail -30 make.log; exit 1; }
make install > install.log 2>&1 || { tail -20 install.log; exit 1; }
"$PREFIX/bin/qemu-system-x86_64" --version | head -1

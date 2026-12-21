#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# Build runux-xavuntu_<ver>_all.deb without root (dpkg-deb --root-owner-group).
# Usage: build.sh OUTDIR
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
OUT=${1:?usage: build.sh OUTDIR}
VERSION=${XAVUNTU_VERSION:-0.1.0}
STAGE=$(mktemp -d "$OUT.stage.XXXXXX" 2>/dev/null || mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$OUT" "$STAGE/DEBIAN" "$STAGE/usr/bin" "$STAGE/usr/src/runux-hello-$VERSION" \
    "$STAGE/usr/share/doc/runux-xavuntu"
sed "s/@VERSION@/$VERSION/g" "$HERE/control" > "$STAGE/DEBIAN/control"
for s in postinst prerm; do
    sed "s/@VERSION@/$VERSION/g" "$HERE/$s" > "$STAGE/DEBIAN/$s"; chmod 755 "$STAGE/DEBIAN/$s"
done
install -m 755 "$ROOT/scripts/xavuntu/companion.py" "$STAGE/usr/bin/runux-companion"
M="$STAGE/usr/src/runux-hello-$VERSION"
sed "s/@VERSION@/$VERSION/g" "$HERE/dkms.conf" > "$M/dkms.conf"
for f in Kbuild Makefile ubuntu_hello.rs LICENSE; do install -m 644 "$ROOT/modules/ubuntu_hello/$f" "$M/$f"; done
install -m 644 "$ROOT/LICENSE" "$STAGE/usr/share/doc/runux-xavuntu/copyright" 2>/dev/null || \
    install -m 644 "$ROOT/modules/ubuntu_hello/LICENSE" "$STAGE/usr/share/doc/runux-xavuntu/copyright"
find "$STAGE" -type d -exec chmod 755 {} +
dpkg-deb --root-owner-group --build "$STAGE" "$OUT/runux-xavuntu_${VERSION}_all.deb" >&2
echo "$OUT/runux-xavuntu_${VERSION}_all.deb"

#!/usr/bin/env bash
# Former entry point, kept for existing instructions: specs/aeneas/Kcore.lean
# now holds the translation of every function listed in translate_kcore.sh
# (kcore::udp::checksum among them), so this runs that script.
#
#   AENEAS_DIR=<unpacked aeneas-linux-x86_64.tar.gz> scripts/aeneas/translate_checksum.sh [--check]
set -euo pipefail
exec "$(dirname "$0")/translate_kcore.sh" "$@"

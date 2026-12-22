#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Run ON the TPU VM (run_session.sh does it over ssh), from the unpacked
# session bundle (make_bundle.sh). Prepares the VM for experiment.sh:
#
#   1. checks the bundle: the SHA-256 of SHA256SUMS must be the one given on
#      the command line (it came from the host that built the bundle), then
#      every file against SHA256SUMS;
#   2. installs the Ubuntu packages QEMU needs to boot RunuX
#      (qemu-system-x86, grub-pc-bin, grub-common, xorriso, mtools; ovmf only
#      with --uefi) and google-perftools for tcmalloc;
#   3. creates a Python venv (Python 3.11 or later, which torch_tpu requires)
#      and installs TorchTPU at pinned versions (below);
#   4. writes env.json: OS, kernel, CPU, KVM, QEMU and package versions.
#
# Usage: bootstrap.sh --sums-sha256 HEX [--venv DIR] [--uefi] [--skip-pip] [--verify-only]
#   --verify-only  step 1 only (no package, no sudo)
#
# Versions. torch_tpu 0.3.0 (PyPI, 2026-11-13) ships glue for torch 2.11 to
# 2.15 only: with torch 2.16.0, `import torch` fails (undefined symbol
# c10d::Work::getCompletionKey in libpywrap_2_15_0_common.so), checked on
# 2026-12-22 by installing the three wheels on an x86-64 host. Hence torch is
# pinned to 2.15.0 (CPU wheel: the TPU is driven by libtpu, not CUDA).
set -euo pipefail
TORCH_TPU_VERSION=0.3.0
TORCH_VERSION=2.15.0
LIBTPU_VERSION=0.0.55
BUNDLE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SUMS_SHA=""
VENV="$HOME/runux-venv"
UEFI=0
PIP=1
VERIFY_ONLY=0
while [ $# -gt 0 ]; do
    case "$1" in
        --sums-sha256) SUMS_SHA="$2"; shift 2 ;;
        --venv) VENV="$2"; shift 2 ;;
        --uefi) UEFI=1; shift ;;
        --skip-pip) PIP=0; shift ;;
        --verify-only) VERIFY_ONLY=1; shift ;;
        *) echo "bootstrap: unknown argument $1" >&2; exit 2 ;;
    esac
done
log() { echo "[bootstrap $(date -u +%T)] $*"; }

# 1. The bundle.
[ -n "$SUMS_SHA" ] || { echo "bootstrap: --sums-sha256 is required" >&2; exit 2; }
got="$(sha256sum "$BUNDLE/SHA256SUMS" | cut -d' ' -f1)"
if [ "$got" != "$SUMS_SHA" ]; then
    echo "bootstrap: SHA256SUMS has hash $got, expected $SUMS_SHA: refusing the bundle" >&2
    exit 1
fi
(cd "$BUNDLE" && sha256sum --quiet -c SHA256SUMS) || { echo "bootstrap: a bundle file does not match SHA256SUMS" >&2; exit 1; }
log "bundle verified: $(wc -l < "$BUNDLE/SHA256SUMS") files"
[ "$VERIFY_ONLY" -eq 0 ] || exit 0

# 2. Packages. The image may be running unattended-upgrades at first boot:
# wait for the dpkg lock rather than fail.
SUDO=()
[ "$(id -u)" -eq 0 ] || SUDO=(sudo -n)
APT=("${SUDO[@]}" env DEBIAN_FRONTEND=noninteractive apt-get -o DPkg::Lock::Timeout=900)
PKGS=(qemu-system-x86 grub-pc-bin grub-common xorriso mtools google-perftools python3-venv)
[ "$UEFI" -eq 0 ] || PKGS+=(ovmf grub-efi-amd64-bin)
log "apt-get install ${PKGS[*]}"
"${APT[@]}" update -q
"${APT[@]}" install -y -q --no-install-recommends "${PKGS[@]}"

# 2b. A recent QEMU. Ubuntu 22.04 ships QEMU 6.2, under which the guest's
# "faults" test failed in the first TPU session. Build QEMU 10.2.1 into
# /opt/qemu; if that fails, go on with the distribution's QEMU and say so
# (experiment.sh puts /opt/qemu/bin first in PATH when it exists).
if [ "${NO_QEMU_BUILD:-0}" != 1 ]; then
    log "building QEMU 10.2.1 (falls back to the distribution QEMU on failure)"
    if "${APT[@]}" install -y -q --no-install-recommends build-essential ninja-build pkg-config \
        libglib2.0-dev libpixman-1-dev libslirp-dev python3-tomli flex bison curl ca-certificates xz-utils \
        && "${SUDO[@]}" env QEMU_BUILD_DIR=/var/tmp/qemu-build "$BUNDLE/scripts/tpu/build_qemu.sh" /opt/qemu "$(nproc)" python3 \
            > "$HOME/qemu-build.log" 2>&1; then
        log "QEMU built: $(/opt/qemu/bin/qemu-system-x86_64 --version | head -1)"
    else
        log "QEMU build FAILED, using the distribution QEMU (see qemu-build.log)"
        tail -40 "$HOME/qemu-build.log" 2>/dev/null || true
    fi
fi

# 3. Python 3.11 or later.
PY=""
for cand in python3.13 python3.12 python3.11 python3; do
    if command -v "$cand" > /dev/null && "$cand" -c 'import sys; sys.exit(sys.version_info < (3, 11))'; then
        PY="$(command -v "$cand")"
        break
    fi
done
if [ -z "$PY" ]; then
    # Ubuntu 22.04 ships 3.10; its universe has python3.11.
    log "no Python >= 3.11; installing python3.11"
    "${APT[@]}" install -y -q --no-install-recommends python3.11 python3.11-venv
    PY="$(command -v python3.11)"
fi
log "python: $PY ($("$PY" --version 2>&1))"
if [ "$PIP" -eq 1 ]; then
    [ -x "$VENV/bin/python" ] || "$PY" -m venv "$VENV"
    "$VENV/bin/python" -m pip install -q --upgrade pip
    "$VENV/bin/python" -m pip install -q \
        "torch_tpu==$TORCH_TPU_VERSION" "torch==$TORCH_VERSION" "libtpu==$LIBTPU_VERSION" numpy \
        --extra-index-url https://download.pytorch.org/whl/cpu
    "$VENV/bin/python" -m pip freeze > "$BUNDLE/pip-freeze.txt"
    # A second venv with JAX for tpu_bench_jax.py (one process owns the TPU at
    # a time, so the two stacks are never used together). Best effort.
    JVENV="${VENV}-jax"
    if [ ! -x "$JVENV/bin/python" ]; then "$PY" -m venv "$JVENV" || true; fi
    if "$JVENV/bin/python" -m pip install -q --upgrade pip && "$JVENV/bin/python" -m pip install -q "jax[tpu]" numpy \
        -f https://storage.googleapis.com/jax-releases/libtpu_releases.html; then
        "$JVENV/bin/python" -m pip freeze > "$BUNDLE/pip-freeze-jax.txt"
        log "JAX venv ready: $JVENV"
    else
        log "JAX venv FAILED (bench_jax will be skipped)"
    fi
fi

# 4. What this VM is.
TCMALLOC="$(ls /usr/lib/x86_64-linux-gnu/libtcmalloc_minimal.so.4 2>/dev/null || true)"
python3 - "$BUNDLE/env.json" "$VENV" "$TCMALLOC" <<'PY'
import json, os, platform, subprocess, sys
out, venv, tcmalloc = sys.argv[1:4]
def run(*cmd):
    try:
        return subprocess.run(cmd, capture_output=True, text=True, timeout=60).stdout.strip()
    except (OSError, subprocess.SubprocessError) as e:
        return f"unavailable: {e}"
def pkg(name):
    return run("dpkg-query", "-W", "-f=${Version}", name) or "not installed"
osr = {}
if os.path.exists("/etc/os-release"):
    for line in open("/etc/os-release"):
        k, _, v = line.strip().partition("=")
        osr[k] = v.strip('"')
cpu = next((l.split(":", 1)[1].strip() for l in open("/proc/cpuinfo") if l.startswith("model name")), "unknown")
flags = next((l.split(":", 1)[1].split() for l in open("/proc/cpuinfo") if l.startswith("flags")), [])
env = {
    "os": osr.get("PRETTY_NAME", "unknown"),
    "kernel": platform.release(),
    "cpu_model": cpu,
    "cpus": os.cpu_count(),
    "cpu_has_vmx_or_svm": "vmx" in flags or "svm" in flags,
    "cpu_has_avx2": "avx2" in flags,
    "kvm_device": os.path.exists("/dev/kvm"),
    "kvm_usable": os.access("/dev/kvm", os.R_OK | os.W_OK),
    "qemu_version": run("qemu-system-x86_64", "--version").splitlines()[0] if run("qemu-system-x86_64", "--version") else "absent",
    "packages": {p: pkg(p) for p in ["qemu-system-x86", "grub-pc-bin", "xorriso", "mtools", "ovmf", "google-perftools"]},
    "python": run(os.path.join(venv, "bin", "python"), "--version"),
    "tcmalloc": tcmalloc or None,
    "mem_total_kb": next((int(l.split()[1]) for l in open("/proc/meminfo") if l.startswith("MemTotal")), 0),
}
json.dump(env, open(out, "w"), indent=2)
print(json.dumps(env, indent=2))
PY
log "done"

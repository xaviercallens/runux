#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""X7/X8 (docs/CHANTIER_XAVUNTU.md): run RunuX as a companion kernel from an
Ubuntu host.

  companion.py --kernel runux.elf --module worker --manifest HASHES \
      [--k1 0.04 --k2 3e7 --k3 1e4] [--reference]

1. Hashes the kernel image and the boot module (SHA-256) and prints them.
2. Checks both against the manifest (`sha256sum` format, one `HASH  NAME` line
   per file, NAME being the file's base name). A file that is missing from the
   manifest or whose hash differs is refused: nothing is launched.
3. Copies the two verified files into a private directory, hashes the copies
   again, and builds the boot ISO from the copies only, so a file replaced
   after the check is not the one that boots.
4. Starts the RunuX worker VM under QEMU/KVM (H3 worker mode, one UDP port
   forwarded on 127.0.0.1), waits for READY, sends one Robertson request,
   prints the answer and stops the VM by the process id it started.
5. With --reference, runs the same module on the host (`module local`) and
   requires the answer to be bit-identical.

Limits: see docs/XAVUNTU_ATTESTATION.md (no remote attestation, no TPM).
"""
import argparse
import hashlib
import os
import shlex
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time

KERNEL_ARGS = "worker"


class Refused(Exception):
    """An image does not match the hash list."""


def sha256_file(path: str) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def parse_manifest(text: str) -> dict[str, str]:
    """`HASH  NAME` lines (sha256sum format); blank lines and # comments are
    ignored. Raises Refused on a malformed line or a repeated name."""
    entries: dict[str, str] = {}
    for n, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split(None, 1)
        if len(parts) != 2:
            raise Refused(f"hash list line {n}: expected 'HASH  NAME'")
        digest, name = parts[0].lower(), parts[1].lstrip("*").strip()
        if len(digest) != 64 or any(c not in "0123456789abcdef" for c in digest):
            raise Refused(f"hash list line {n}: not a SHA-256 digest")
        if name in entries:
            raise Refused(f"hash list line {n}: {name} listed twice")
        entries[name] = digest
    return entries


def verify(files: dict[str, str], manifest: dict[str, str]) -> dict[str, str]:
    """files: base name -> path. Returns base name -> digest when every file is
    listed with the same digest; raises Refused otherwise."""
    digests = {}
    for name, path in files.items():
        digests[name] = sha256_file(path)
        want = manifest.get(name)
        if want is None:
            raise Refused(f"{name}: not in the hash list")
        if want != digests[name]:
            raise Refused(f"{name}: SHA-256 {digests[name]} differs from the hash list ({want})")
    return digests


def hexf(value: float) -> str:
    return "%016x" % struct.unpack("<Q", struct.pack("<d", value))[0]


def request(pid: int, k: tuple[float, float, float]) -> bytes:
    return ("P %d %s %s %s" % (pid, *map(hexf, k))).encode()


def reference(module: str, req: bytes) -> str:
    """The module's answer on the host, the same SSE2 libm RunuX runs."""
    env = dict(os.environ, GLIBC_TUNABLES="glibc.cpu.hwcaps=-AVX2,-FMA")
    out = subprocess.run([module, "local"], input=req + b"\nQ\n", capture_output=True,
                         check=True, env=env).stdout
    return out.decode().strip()


def exchange(port: int, req: bytes, ready_timeout: float, reply_timeout: float) -> str:
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.settimeout(0.25)
    try:
        deadline = time.monotonic() + ready_timeout
        while True:
            if time.monotonic() > deadline:
                raise TimeoutError(f"no READY from the VM after {ready_timeout} s")
            sock.sendto(b"H", ("127.0.0.1", port))
            try:
                if sock.recvfrom(2048)[0] == b"READY":
                    break
            except (socket.timeout, ConnectionRefusedError):
                pass
        deadline = time.monotonic() + reply_timeout
        sock.settimeout(1.0)
        while time.monotonic() < deadline:
            sock.sendto(req, ("127.0.0.1", port))
            try:
                data = sock.recvfrom(2048)[0].decode()
            except (socket.timeout, ConnectionRefusedError):
                continue
            words = data.split()
            if len(words) >= 2 and words[0] in ("R", "E") and words[1] == req.decode().split()[1]:
                return data
        raise TimeoutError("no answer to the request")
    finally:
        sock.close()


def _group_alive(pgid: int) -> bool:
    try:
        os.killpg(pgid, 0)
        return True
    except ProcessLookupError:
        return False


def stop(proc: subprocess.Popen) -> None:
    """Stop the VM: the process group this tool started (wrapper, taskset and
    QEMU), never anything else. SIGTERM first, SIGKILL after a timeout."""
    pgid = proc.pid  # start_new_session=True makes the child its own group leader
    try:
        os.killpg(pgid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    deadline = time.time() + 10
    while time.time() < deadline:
        proc.poll()  # reap the leader so the group can empty
        if not _group_alive(pgid):
            return
        time.sleep(0.1)
    try:
        os.killpg(pgid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    proc.wait()


def build_iso(work: str, kernel: str, module: str) -> str:
    iso_dir = os.path.join(work, "iso")
    os.makedirs(os.path.join(iso_dir, "boot", "grub"))
    shutil.copy(kernel, os.path.join(iso_dir, "boot", "runux.elf"))
    shutil.copy(module, os.path.join(iso_dir, "boot", "worker"))
    with open(os.path.join(iso_dir, "boot", "grub", "grub.cfg"), "w") as f:
        f.write('set timeout=0\nset default=0\nmenuentry "RunuX" {\n'
                f" multiboot2 /boot/runux.elf {KERNEL_ARGS}\n module2 /boot/worker\n boot\n}}\n")
    iso = os.path.join(work, "runux.iso")
    subprocess.run(["grub-mkrescue", "-o", iso, iso_dir], check=True,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return iso


def free_port() -> int:
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--kernel", required=True, help="RunuX kernel image (ELF)")
    ap.add_argument("--module", required=True, help="boot module: the H3 worker program")
    ap.add_argument("--manifest", required=True, help="hash list of the reproducible build")
    ap.add_argument("--k1", type=float, default=0.04)
    ap.add_argument("--k2", type=float, default=3e7)
    ap.add_argument("--k3", type=float, default=1e4)
    ap.add_argument("--reference", action="store_true", help="also run the module on the host and compare bit for bit")
    ap.add_argument("--qemu", default="qemu-system-x86_64")
    ap.add_argument("--qemu-prefix", default="", help="command put before QEMU (for example 'flock FILE')")
    ap.add_argument("--cpu", default="", help="pin the VM to this host CPU (taskset)")
    ap.add_argument("--ready-timeout", type=float, default=120.0)
    ap.add_argument("--verify-only", action="store_true", help="print and check the hashes, launch nothing")
    args = ap.parse_args()

    if os.path.basename(args.kernel) == os.path.basename(args.module):
        print("REFUSED: kernel and module have the same base name; rename one", file=sys.stderr)
        return 3
    files = {os.path.basename(args.kernel): args.kernel, os.path.basename(args.module): args.module}
    for name, path in files.items():
        print(f"{sha256_file(path)}  {name}")
    try:
        with open(args.manifest) as f:
            manifest = parse_manifest(f.read())
        verify(files, manifest)
    except (Refused, OSError) as e:
        print(f"REFUSED: {e}", file=sys.stderr)
        return 3
    print("hash list: both images match")
    if args.verify_only:
        return 0

    with tempfile.TemporaryDirectory(prefix="xavuntu-") as work:
        kernel = os.path.join(work, os.path.basename(args.kernel))
        module = os.path.join(work, os.path.basename(args.module))
        shutil.copy(args.kernel, kernel)
        shutil.copy(args.module, module)
        os.chmod(module, 0o755)
        try:  # the copies are what boots: check them, not the originals
            verify({os.path.basename(kernel): kernel, os.path.basename(module): module}, manifest)
        except Refused as e:
            print(f"REFUSED: {e}", file=sys.stderr)
            return 3
        iso = build_iso(work, kernel, module)
        port = free_port()
        cmd = shlex.split(args.qemu_prefix)
        if args.cpu:
            cmd += ["taskset", "-c", args.cpu]
        cmd += [args.qemu, "-enable-kvm", "-cpu", "host", "-smp", "2", "-m", "512", "-nographic",
                "-vga", "none", "-no-reboot", "-cdrom", iso,
                "-netdev", f"user,id=net0,hostfwd=udp:127.0.0.1:{port}-:7777",
                "-device", "virtio-net-pci,netdev=net0,romfile=",
                "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]
        qdata = os.environ.get("QEMU_DATA_DIR")
        if qdata:
            cmd += ["-L", qdata]
        log = open(os.path.join(work, "vm.log"), "wb")
        proc = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT,
                                start_new_session=True)
        print(f"VM started, pid {proc.pid}, UDP 127.0.0.1:{port}")
        status = 0
        try:
            req = request(1, (args.k1, args.k2, args.k3))
            answer = exchange(port, req, args.ready_timeout, 60.0)
            print(f"answer: {answer}")
            if args.reference:
                ref = reference(module, req)
                if ref == answer:
                    print("reference: identical to the host run, every f64 bit pattern and step count")
                else:
                    print(f"FAIL: host reference {ref!r} differs", file=sys.stderr)
                    status = 1
            if answer.startswith("E"):
                status = 1
        except (TimeoutError, OSError) as e:
            print(f"FAIL: {e}", file=sys.stderr)
            if proc.poll() is not None:
                print(open(os.path.join(work, "vm.log"), errors="replace").read()[-2000:], file=sys.stderr)
            status = 1
        finally:
            stop(proc)
            log.close()
            print(f"VM stopped, pid {proc.pid}")
        return status


if __name__ == "__main__":
    sys.exit(main())

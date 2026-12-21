#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""CI test of scripts/xavuntu/companion.py: the hash check, without KVM."""
import hashlib
import os
import subprocess
import sys
import tempfile
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import companion  # noqa: E402

TOOL = os.path.join(HERE, "companion.py")


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


class HashCheck(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = self.tmp.name
        self.kernel = self.put("runux.elf", b"\x7fELF kernel image")
        self.module = self.put("worker", b"worker program")
        self.manifest = self.put("HASHES", (
            "# comment\n%s  runux.elf\n%s *worker\n" % (sha(b"\x7fELF kernel image"), sha(b"worker program"))).encode())

    def tearDown(self):
        self.tmp.cleanup()

    def put(self, name, data):
        path = os.path.join(self.dir, name)
        with open(path, "wb") as f:
            f.write(data)
        return path

    def run_tool(self, *extra):
        marker = os.path.join(self.dir, "qemu-was-run")
        fake = self.put("fakeqemu", ("#!/bin/sh\ntouch %s\n" % marker).encode())
        os.chmod(fake, 0o755)
        p = subprocess.run([sys.executable, TOOL, "--kernel", self.kernel, "--module", self.module,
                            "--manifest", self.manifest, "--qemu", fake, *extra],
                           capture_output=True, text=True)
        return p, os.path.exists(marker)

    def test_parse(self):
        m = companion.parse_manifest(open(self.manifest).read())
        self.assertEqual(m["worker"], sha(b"worker program"))
        for bad in ("zz  a\n", "%s\n" % ("a" * 64), "%s  a\n%s  a\n" % ("a" * 64, "b" * 64)):
            with self.assertRaises(companion.Refused):
                companion.parse_manifest(bad)

    def test_matching_images_pass(self):
        p, ran = self.run_tool("--verify-only")
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertIn(sha(b"worker program") + "  worker", p.stdout)
        self.assertFalse(ran)

    def test_one_byte_in_kernel_refused(self):
        self.put("runux.elf", b"\x7fELF kernel imagf")
        p, ran = self.run_tool()
        self.assertEqual(p.returncode, 3)
        self.assertIn("REFUSED: runux.elf", p.stderr)
        self.assertFalse(ran, "QEMU must not start")

    def test_one_byte_in_module_refused(self):
        self.put("worker", b"worker prograM")
        p, ran = self.run_tool()
        self.assertEqual(p.returncode, 3)
        self.assertIn("REFUSED: worker", p.stderr)
        self.assertFalse(ran)

    def test_unlisted_file_refused(self):
        with open(self.manifest, "w") as f:
            f.write("%s  runux.elf\n" % sha(b"\x7fELF kernel image"))
        p, ran = self.run_tool()
        self.assertEqual(p.returncode, 3)
        self.assertIn("not in the hash list", p.stderr)
        self.assertFalse(ran)

    def test_missing_manifest_refused(self):
        os.remove(self.manifest)
        p, ran = self.run_tool()
        self.assertEqual(p.returncode, 3)
        self.assertFalse(ran)

    def test_same_base_name_refused(self):
        d2 = os.path.join(self.dir, "sub")
        os.mkdir(d2)
        other = os.path.join(d2, "worker")
        with open(other, "wb") as f:
            f.write(b"x")
        p = subprocess.run([sys.executable, TOOL, "--kernel", other, "--module", self.module,
                            "--manifest", self.manifest], capture_output=True, text=True)
        self.assertEqual(p.returncode, 3)
        self.assertIn("same base name", p.stderr)

    def test_wrapper_prefix_leaves_no_qemu(self):
        """With a wrapper prefix the real QEMU (here a fake that sleeps) must die too."""
        pidfile = os.path.join(self.dir, "qemu.pid")
        fake = self.put("fakeqemu", ("#!/bin/sh\necho $$ > %s\nexec sleep 60\n" % pidfile).encode())
        wrapper = self.put("wrap", b"#!/bin/sh\nexec_cmd=\"$@\"\n\"$@\"\n")  # forks, does not exec
        grub = self.put("grub-mkrescue", b"#!/bin/sh\n: > \"$2\"\n")
        for f in (fake, wrapper, grub):
            os.chmod(f, 0o755)
        env = dict(os.environ, PATH=self.dir + os.pathsep + os.environ["PATH"])
        p = subprocess.run([sys.executable, TOOL, "--kernel", self.kernel, "--module", self.module,
                            "--manifest", self.manifest, "--qemu", fake, "--qemu-prefix", wrapper,
                            "--ready-timeout", "2"], capture_output=True, text=True, env=env)
        self.assertIn("VM stopped", p.stdout, p.stderr)
        pid = int(open(pidfile).read())
        time.sleep(0.2)
        try:
            os.kill(pid, 0)
            alive = os.path.exists("/proc/%d" % pid) and "Z" not in open("/proc/%d/stat" % pid).read().split(")")[-1][:3]
        except ProcessLookupError:
            alive = False
        if alive:
            os.kill(pid, 9)
        self.assertFalse(alive, "fake QEMU survived the tool")

    def test_request_encoding(self):
        self.assertEqual(companion.request(1, (0.04, 3e7, 1e4)),
                         b"P 1 3fa47ae147ae147b 417c9c3800000000 40c3880000000000")


if __name__ == "__main__":
    unittest.main()

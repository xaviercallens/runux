#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""CI test of packaging/xavuntu: builds the .deb without root and asserts the
installed file list, metadata and maintainer scripts. Skips if dpkg-deb is absent."""
import os
import shutil
import subprocess
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
V = "0.1.0"
EXPECTED = {
    "usr/bin/runux-companion",
    "usr/share/doc/runux-xavuntu/copyright",
    "usr/src/runux-hello-%s/Kbuild" % V,
    "usr/src/runux-hello-%s/LICENSE" % V,
    "usr/src/runux-hello-%s/Makefile" % V,
    "usr/src/runux-hello-%s/dkms.conf" % V,
    "usr/src/runux-hello-%s/ubuntu_hello.rs" % V,
}


@unittest.skipUnless(shutil.which("dpkg-deb"), "dpkg-deb missing")
class Package(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        out = subprocess.run([os.path.join(HERE, "build.sh"), cls.tmp.name + "/out"],
                             check=True, capture_output=True, text=True).stdout.strip()
        cls.deb = out

    def dpkg(self, *a):
        return subprocess.run(["dpkg-deb", *a, self.deb], check=True, capture_output=True, text=True).stdout

    def test_file_list(self):
        files = set()
        for line in self.dpkg("-c").splitlines():
            name = line.split()[-1].lstrip("./")
            if name and not line.startswith("d"):
                files.add(name)
        self.assertEqual(files, EXPECTED)

    def test_owner_root(self):
        for line in self.dpkg("-c").splitlines():
            self.assertIn("root/root", line)

    def test_metadata(self):
        info = self.dpkg("-f")
        self.assertIn("Package: runux-xavuntu", info)
        self.assertIn("Version: " + V, info)
        self.assertIn("Architecture: all", info)
        self.assertNotIn("@VERSION@", info)

    def test_dkms_conf_and_scripts(self):
        d = tempfile.mkdtemp(dir=self.tmp.name)
        subprocess.run(["dpkg-deb", "-R", self.deb, d], check=True)
        conf = open(d + "/usr/src/runux-hello-%s/dkms.conf" % V).read()
        self.assertIn('PACKAGE_VERSION="%s"' % V, conf)
        self.assertIn('BUILT_MODULE_NAME[0]="ubuntu_hello"', conf)
        self.assertNotIn("@VERSION@", conf)
        for s in ("postinst", "prerm"):
            p = d + "/DEBIAN/" + s
            self.assertTrue(os.access(p, os.X_OK))
            self.assertNotIn("@VERSION@", open(p).read())
            subprocess.run(["sh", "-n", p], check=True)
        self.assertTrue(os.access(d + "/usr/bin/runux-companion", os.X_OK))
        with open(d + "/usr/bin/runux-companion") as f:
            self.assertTrue(f.readline().startswith("#!"))


if __name__ == "__main__":
    unittest.main()

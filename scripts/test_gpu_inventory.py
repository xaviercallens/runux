#!/usr/bin/env python3
"""Show that gpu_inventory.py counts code, not comments or literals."""
from __future__ import annotations

import unittest

import gpu_inventory


class CountTest(unittest.TestCase):
    def test_comments_and_literals_are_ignored(self) -> None:
        source = (
            "// unsafe #[test]\n"
            "/* unsafe /* #[test] */ unsafe */\n"
            'const A: &str = "unsafe // /*";\n'
            'const B: &str = r#"say "unsafe" #[test]"#;\n'
            "const C: char = '\"';\n"
            "fn f<'a>(x: &'a u8) -> &'a u8 { unsafe { x } }\n"
            "\n"
        )
        counts = gpu_inventory.count_crate([source])
        self.assertEqual((counts["unsafe"], counts["tests"]), (1, 0))
        self.assertEqual((counts["lines"], counts["code"]), (7, 4))

    def test_test_attributes(self) -> None:
        source = (
            "#[cfg(test)]\nmod t {\n #[test]\n fn a() {}\n"
            " #[tokio::test(flavor = \"x\")]\n fn b() {}\n"
            " #[kani::proof]\n fn c() {}\n}\n"
        )
        self.assertEqual(gpu_inventory.count_crate([source])["tests"], 3)


if __name__ == "__main__":
    unittest.main()

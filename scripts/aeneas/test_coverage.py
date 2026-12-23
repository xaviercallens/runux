#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests of scripts/aeneas/coverage.py: what a verdict of the audit credits.

The N3 verdicts come from Lean (specs/aeneas/KcoreAudit.lean, tested on honest
and fake theorems by test_audit.py). Nothing here runs Lean: the audit results
below are written by hand. The point is which Rust function a credited theorem
counts for (module, `impl` type, name), what N2 reads (only the files that
`lake build` compiles), and the baseline and --strict checks.

    python3 scripts/aeneas/test_coverage.py
"""
from __future__ import annotations

import contextlib
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
import coverage as cov  # noqa: E402

BITMAP_RS = """\
pub struct Bitmap<const WORDS: usize> { words: [u64; WORDS], free: usize }

impl<const WORDS: usize> Default for Bitmap<WORDS> {
    fn default() -> Self { Self::new() }
}

impl<const WORDS: usize> Bitmap<WORDS> {
    /// A brace in a comment: {
    pub const fn new() -> Self {
        Self { words: [u64::MAX; WORDS], free: 0 }
    }
    pub fn reserve(&mut self, i: usize) -> bool {
        let s = "}{ not code";
        let c = '}';
        if i > 0 { return false; }
        /* } */
        true
    }
}

pub fn helper() -> u32 { 1 }

#[cfg(test)]
mod tests {
    fn not_counted() {}
}
"""
LINUX_RS = """\
pub fn err_ret(e: u64) -> u64 { e }
impl FdTable {
    pub fn len(&self) -> usize { 0 }
}
impl Pipe {
    pub fn len(&self) -> usize { self.len }
}
impl Default for Pipe {
    fn default() -> Self { Pipe { len: 0 } }
}
"""
TRANSLATE = """\
items=(
  kcore::bitmap::Bitmap::new
  kcore::bitmap::Bitmap::reserve
  kcore::linux::err_ret
  kcore::linux::Pipe::len
  kcore::linux::Pipe::default
)
"""
LAKEFILE = """\
lean_lib «Kcore» {}
lean_lib «KcoreProofs» {
  globs := #[.andSubmodules `KcoreProofs]
}
lean_lib «KcoreAudit» {}
"""


def verdict(theorem: str, function: str, reason: str = "") -> dict:
    return {"kind": "refines", "theorem": theorem, "module": "KcoreProofs.Bitmap", "line": 1,
            "function": function if not reason else "", "ok": not reason, "reason": reason,
            "deps": [theorem] if not reason else []}


def make_tree(root: Path) -> None:
    files = {
        "crates/kcore/src/bitmap.rs": BITMAP_RS,
        "crates/kcore/src/linux.rs": LINUX_RS,
        "scripts/aeneas/translate_kcore.sh": TRANSLATE,
        "specs/aeneas/lakefile.lean": LAKEFILE,
        "specs/aeneas/Kcore.lean": "",
        "specs/aeneas/KcoreProofs.lean": "-- reserve new err_ret\n",
        "specs/aeneas/KcoreProofs/Linux.lean": "-- len\n",
        # not built: its mention of `default` must not give N2
        "specs/aeneas/Notes/Draft.lean": "theorem default_refines : (1 : Nat) = 2 := rfl\n",
        "specs/lean4/lakefile.lean": "lean_lib «RunuxSpec»\n",
        "specs/lean4/RunuxSpec.lean": "",
    }
    for rel, text in files.items():
        (root / rel).parent.mkdir(parents=True, exist_ok=True)
        (root / rel).write_text(text, encoding="utf-8")


class RustFunctions(unittest.TestCase):
    def test_functions_and_their_impl_type(self) -> None:
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "bitmap.rs"
            p.write_text(BITMAP_RS)
            self.assertEqual(cov.functions(p), [("Bitmap", "default"), ("Bitmap", "new"),
                                                ("Bitmap", "reserve"), (None, "helper")])

    def test_impl_headers(self) -> None:
        for header, want in [(" FdTable ", "FdTable"),
                             ("<T: Copy, const N: usize> Files<T, N> ", "Files"),
                             ("<const WORDS: usize> Default for Bitmap<WORDS> ", "Bitmap"),
                             (" core::fmt::Debug for crate::linux::Pipe ", "Pipe"),
                             ("<T> From<Vec<T>> for Queue<T> ", "Queue")]:
            with self.subTest(header=header):
                self.assertEqual(cov.impl_type(header), want)

    def test_comments_and_literals_are_not_code(self) -> None:
        text = cov.strip_rust('a // { fn x\nb /* } \n fn y */ c "}\\"{" d \'{\' e \'a f')
        self.assertNotIn("{", text)
        self.assertNotIn("}", text)
        self.assertEqual(text.count("\n"), 2)
        self.assertIn("'a f", text)  # a lifetime is not a character literal

    def test_lean_names_to_rust_functions(self) -> None:
        self.assertEqual(cov.lean_target("kcore.bitmap.Bitmap.reserve"), ("bitmap", "Bitmap", "reserve"))
        self.assertEqual(cov.lean_target("kcore.linux.Pipe.impl.len"), ("linux", "Pipe", "len"))
        self.assertEqual(cov.lean_target("kcore.elf.Segment.Insts.CoreDefaultDefault.default"),
                         ("elf", "Segment", "default"))
        self.assertEqual(cov.lean_target("kcore.linux.err_ret"), ("linux", None, "err_ret"))

    def test_the_real_crate(self) -> None:
        """The counting unit has not moved: 343 functions, 194 in the critical modules, and no
        two functions of a module share a type and a name."""
        fns = cov.rust_functions(ROOT)
        self.assertEqual(len(fns), 343)
        self.assertEqual(sum(f.module in cov.CRITICAL for f in fns), 194)
        keys = [f.key for f in fns]
        self.assertEqual(len(keys), len(set(keys)))
        self.assertIn("linux::Pipe::len", keys)
        self.assertIn("bitmap::Bitmap::reserve", keys)


class Credit(unittest.TestCase):
    def report(self, refines: list[dict]) -> tuple[dict[str, str], dict[str, str]]:
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            make_tree(root)
            rows, verdicts, _ = cov.report(root, {"refines": refines})
        return {f.key: lvl for f, lvl in rows}, {v.theorem: v.reason for v in verdicts}

    def test_an_accepted_verdict_credits_its_function_only(self) -> None:
        levels, reasons = self.report([verdict("p.reserve_refines", "kcore.bitmap.Bitmap.reserve"),
                                       verdict("p.len_refines", "kcore.linux.Pipe.impl.len")])
        self.assertEqual(reasons, {"p.reserve_refines": "", "p.len_refines": ""})
        self.assertEqual(levels["bitmap::Bitmap::reserve"], "N3")
        self.assertEqual(levels["bitmap::Bitmap::new"], "N2")
        self.assertEqual(levels["linux::Pipe::len"], "N3")
        self.assertEqual(levels["linux::FdTable::len"], "N2")  # same name, other type: not credited

    def test_a_refused_verdict_credits_nothing(self) -> None:
        levels, reasons = self.report([verdict("p.reserve_refines", "", "the postcondition holds")])
        self.assertEqual(levels["bitmap::Bitmap::reserve"], "N2")
        self.assertEqual(reasons["p.reserve_refines"], "the postcondition holds")

    def test_no_rust_function_or_not_translated_is_refused(self) -> None:
        levels, reasons = self.report([
            verdict("p.alloc_refines", "kcore.bitmap.Bitmap.alloc"),
            verdict("p.helper_refines", "kcore.bitmap.helper"),
            verdict("p.len2_refines", "kcore.linux.Files.len")])
        self.assertIn("no `fn alloc` in `impl … Bitmap`", reasons["p.alloc_refines"])
        self.assertIn("not translated", reasons["p.helper_refines"])
        self.assertIn("no `fn len` in `impl … Files`", reasons["p.len2_refines"])
        self.assertNotIn("N3", levels.values())

    def test_n2_reads_only_the_built_proof_files(self) -> None:
        levels, _ = self.report([])
        self.assertEqual(levels["linux::Pipe::len"], "N2")       # KcoreProofs/Linux.lean
        self.assertEqual(levels["linux::err_ret"], "N2")         # KcoreProofs.lean
        self.assertEqual(levels["linux::Pipe::default"], "N0")   # only Notes/Draft.lean names it
        self.assertEqual(levels["bitmap::helper"], "N0")         # not translated


class Cli(unittest.TestCase):
    def run_main(self, refines: list[dict], *args: str) -> tuple[int, str, str]:
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            make_tree(root)
            (root / "audit.json").write_text(json.dumps({"refines": refines}))
            with contextlib.redirect_stdout(io.StringIO()) as out, \
                    contextlib.redirect_stderr(io.StringIO()) as err:
                code = cov.main(["--root", d, "--audit", str(root / "audit.json"), "--quiet", *args])
        return code, out.getvalue(), err.getvalue()

    def test_report_lines(self) -> None:
        code, out, _ = self.run_main([verdict("p.reserve_refines", "kcore.bitmap.Bitmap.reserve")],
                                     "--explain")
        self.assertEqual(code, 0)
        self.assertIn("N3: ['bitmap::Bitmap::reserve']", out)
        self.assertIn("critical kcore functions: 8; N2 or better 62.5%; N3 (refinement) 1/8", out)
        self.assertIn("ACCEPT p.reserve_refines (KcoreProofs.Bitmap:1) -> kcore.bitmap.Bitmap.reserve", out)

    def test_strict_fails_on_a_refused_theorem(self) -> None:
        refused = [verdict("p.reserve_refines", "", "vacuous")]
        self.assertEqual(self.run_main(refused)[0], 0)
        code, _, err = self.run_main(refused, "--strict")
        self.assertEqual(code, 1)
        self.assertIn("rejected: p.reserve_refines", err)

    def test_baseline_written_then_checked(self) -> None:
        ok = [verdict("p.reserve_refines", "kcore.bitmap.Bitmap.reserve")]
        with tempfile.TemporaryDirectory() as d:
            base = Path(d) / "b.json"
            self.assertEqual(self.run_main(ok, "--write-baseline", str(base))[0], 0)
            self.assertEqual(json.loads(base.read_text())["n3"], ["bitmap::Bitmap::reserve"])
            self.assertEqual(self.run_main(ok, "--check", str(base))[0], 0)
            code, _, err = self.run_main([], "--check", str(base))
            self.assertEqual(code, 1)
            self.assertIn("N3 lost for ['bitmap::Bitmap::reserve']", err)
            more = ok + [verdict("p.len_refines", "kcore.linux.Pipe.impl.len")]
            code, _, err = self.run_main(more, "--check", str(base))
            self.assertEqual(code, 1)
            self.assertIn("N3 gained for ['linux::Pipe::len']", err)
            self.assertIn("add a mutant", err)

    def test_a_missing_audit_is_an_error(self) -> None:
        with tempfile.TemporaryDirectory() as d, contextlib.redirect_stderr(io.StringIO()) as err:
            self.assertEqual(cov.main(["--root", d, "--audit", str(Path(d) / "none.json")]), 2)
        self.assertIn("coverage:", err.getvalue())

    def test_the_baseline_names_functions_of_the_crate(self) -> None:
        keys = {f.key for f in cov.rust_functions(ROOT)}
        n3 = json.loads((HERE / "n3_baseline.json").read_text(encoding="utf-8"))["n3"]
        self.assertTrue(n3)
        self.assertEqual(sorted(set(n3) - keys), [])


if __name__ == "__main__":
    unittest.main()

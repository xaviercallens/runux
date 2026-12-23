#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests of scripts/aeneas/mutation_test.py that need neither Aeneas nor Lean.

They check that the mutants still apply to the source, that every function
credited at level N3 has a mutant, and how a build log is classified.

    python3 scripts/aeneas/test_mutation.py
"""
from __future__ import annotations

import contextlib
import hashlib
import importlib.util
import io
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
_spec = importlib.util.spec_from_file_location("mutation_test", HERE / "mutation_test.py")
mt = importlib.util.module_from_spec(_spec)
sys.modules[_spec.name] = mt
_spec.loader.exec_module(mt)

# The shape of what `lake build` prints for a theorem that no longer proves.
FAILED = """\
✖ [3620/3621] Building KcoreProofs.Bitmap (12s)
trace: .> LEAN_PATH=... lean KcoreProofs/Bitmap.lean
error: KcoreProofs/Bitmap.lean:6:12: omega could not prove the goal:
a possible counterexample may satisfy the constraints
Some required targets logged failures:
- KcoreProofs.Bitmap
error: build failed
"""
PROOFS = """\
theorem helper : True := trivial

/-- doc -/
theorem reserve_refines (b : Nat) :
    b = b := by
  omega
"""


class MutantsApplyToTheSource(unittest.TestCase):
    def test_every_mutant_applies_exactly_once(self) -> None:
        for m in mt.MUTANTS:
            with self.subTest(mutant=m.name):
                text = (ROOT / m.source).read_text(encoding="utf-8")
                self.assertEqual(text.count(m.old), 1)
                self.assertNotEqual(mt.apply_mutation(text, m), text)

    def test_names_are_unique(self) -> None:
        names = [m.name for m in mt.MUTANTS]
        self.assertEqual(len(names), len(set(names)))

    def test_a_mutation_that_changes_nothing_or_is_ambiguous_is_refused(self) -> None:
        m = mt.Mutant("x", "f", "a", "a", "")
        with self.assertRaises(ValueError):
            mt.apply_mutation("a", m)
        m = mt.Mutant("x", "f", "a", "b", "")
        with self.assertRaises(ValueError):
            mt.apply_mutation("a a", m)
        with self.assertRaises(ValueError):
            mt.apply_mutation("c", m)
        self.assertEqual(mt.apply_mutation("c a c", m), "c b c")

    def test_every_n3_function_has_a_mutant(self) -> None:
        """N3 without a mutant would be a theorem nobody tried to break."""
        n3 = json.loads((HERE / "n3_baseline.json").read_text(encoding="utf-8"))["n3"]
        have = {f"{m.module}::{m.function}" for m in mt.MUTANTS}
        self.assertEqual(sorted(set(n3) - have), [], "add a mutant for each of these N3 functions")

    def test_the_quick_subset_has_one_mutant_per_function(self) -> None:
        quick = [m.function for m in mt.MUTANTS if m.quick]
        self.assertEqual(sorted(quick), sorted({m.function for m in mt.MUTANTS}))

    def test_every_module_has_a_proof_file(self) -> None:
        for m in mt.MUTANTS:
            self.assertTrue((ROOT / "specs/aeneas" / m.proof_file).is_file(), m.proof_file)


class Classification(unittest.TestCase):
    def test_error_in_the_proof_file_kills(self) -> None:
        status, detail = mt.classify(1, FAILED, "KcoreProofs/Bitmap.lean", PROOFS)
        self.assertEqual(status, "killed")
        self.assertIn("reserve_refines", detail)

    def test_a_passing_build_survives(self) -> None:
        self.assertEqual(mt.classify(0, "Build completed successfully", "KcoreProofs/Bitmap.lean", PROOFS)[0],
                         "survived")

    def test_error_elsewhere_or_without_lean_error_is_invalid(self) -> None:
        elsewhere = FAILED.replace("KcoreProofs/Bitmap.lean:6:12", "Kcore.lean:40:2")
        self.assertEqual(mt.classify(1, elsewhere, "KcoreProofs/Bitmap.lean", PROOFS)[0], "invalid")
        self.assertEqual(mt.classify(1, "lake: command not found", "KcoreProofs/Bitmap.lean", PROOFS)[0],
                         "invalid")
        self.assertEqual(mt.classify(124, "timeout after 5s", "KcoreProofs/Bitmap.lean", PROOFS)[0], "invalid")

    def test_enclosing_declaration(self) -> None:
        self.assertEqual(mt.enclosing_decl(PROOFS, 6), "reserve_refines")
        self.assertEqual(mt.enclosing_decl(PROOFS, 1), "helper")
        self.assertEqual(mt.enclosing_decl("", 3), "?")
        # a line of the doc comment of a theorem belongs to that theorem, not to the one before
        self.assertEqual(mt.enclosing_decl("theorem a : True := trivial\n\n/-- doc\nmore -/\ntheorem b : True := trivial\n", 3), "b")


class Scratch(unittest.TestCase):
    def test_sync_copies_the_working_tree_and_skips_ignored_files(self) -> None:
        with tempfile.TemporaryDirectory() as a, tempfile.TemporaryDirectory() as b:
            root, scratch = Path(a), Path(b)
            subprocess.run(["git", "init", "-q"], cwd=root, check=True)
            (root / ".gitignore").write_text("target/\n")
            (root / "src").mkdir()
            (root / "src/a.rs").write_text("tracked")
            (root / "src/new.rs").write_text("untracked, not ignored")
            (root / "target").mkdir()
            (root / "target/out").write_text("ignored")
            subprocess.run(["git", "add", ".gitignore", "src/a.rs"], cwd=root, check=True)
            mt.sync_tree(root, scratch)
            self.assertEqual((scratch / "src/a.rs").read_text(), "tracked")
            self.assertEqual((scratch / "src/new.rs").read_text(), "untracked, not ignored")
            self.assertFalse((scratch / "target").exists())
            (root / "src/a.rs").write_text("changed")
            mt.sync_tree(root, scratch)
            self.assertEqual((scratch / "src/a.rs").read_text(), "changed")


class Cli(unittest.TestCase):
    def test_dry_run_and_list_do_not_touch_the_source(self) -> None:
        source = ROOT / "crates/kcore/src/bitmap.rs"
        before = hashlib.sha256(source.read_bytes()).hexdigest()
        with contextlib.redirect_stdout(io.StringIO()) as out:
            self.assertEqual(mt.main(["--dry-run"]), 0)
            self.assertEqual(mt.main(["--list", "--quick"]), 0)
        self.assertIn("mutants apply", out.getvalue())
        self.assertEqual(hashlib.sha256(source.read_bytes()).hexdigest(), before)

    def test_unknown_mutant_is_an_error(self) -> None:
        with self.assertRaises(SystemExit):
            mt.main(["--only", "no-such-mutant", "--dry-run"])

    def test_missing_aeneas_is_reported(self) -> None:
        import os
        saved = os.environ.pop("AENEAS_DIR", None)
        try:
            with contextlib.redirect_stderr(io.StringIO()) as err:
                self.assertEqual(mt.main(["--only", "reserve-no-decrement"]), 2)
            self.assertIn("AENEAS_DIR", err.getvalue())
        finally:
            if saved is not None:
                os.environ["AENEAS_DIR"] = saved


if __name__ == "__main__":
    unittest.main()

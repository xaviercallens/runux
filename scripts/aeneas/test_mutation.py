#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests of scripts/aeneas/mutation_test.py that need neither Aeneas nor Lean.

They check that the mutants still apply to the source, that every function
credited at level N3 has a quick mutant, how a build log is classified (a kill
counts only in a declaration that a refinement theorem of the function uses),
and which changes need the mutation test in CI.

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
# The declarations of the proof modules and their lines, as the audit gives them.
DECLS = [
    {"name": "kcore.bitmap.proof.helper", "module": "KcoreProofs.Bitmap", "line": 1, "end_line": 1},
    {"name": "kcore.bitmap.proof.reserve_refines", "module": "KcoreProofs.Bitmap", "line": 3,
     "end_line": 7},
    {"name": "kcore.bitmap.proof.unrelated_spec", "module": "KcoreProofs.Bitmap", "line": 9,
     "end_line": 12},
    {"name": "kcore.common.lemma", "module": "KcoreProofs.Common", "line": 4, "end_line": 8},
]
MODULES = ["KcoreProofs", "KcoreProofs.Bitmap", "KcoreProofs.Common"]
CLOSURE = {"kcore.bitmap.proof.reserve_refines", "kcore.common.lemma"}


def classify(code: int, output: str) -> tuple[str, str]:
    return mt.classify(code, output, CLOSURE, DECLS, MODULES)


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

    def test_every_n3_function_has_a_quick_mutant(self) -> None:
        """N3 without a mutant would be a theorem nobody tried to break. A change that raises N3
        updates n3_baseline.json (coverage.py --check fails otherwise), so it must add mutants."""
        n3 = json.loads((HERE / "n3_baseline.json").read_text(encoding="utf-8"))["n3"]
        self.assertEqual(mt.uncovered(n3), [], "add a quick mutant for each of these N3 functions")

    def test_uncovered_names_the_functions_without_a_quick_mutant(self) -> None:
        self.assertEqual(mt.uncovered(["bitmap::Bitmap::reserve", "linux::Pipe::len"]),
                         ["linux::Pipe::len"])
        slow_only = [mt.Mutant("x", "len", "a", "b", "", quick=False, module="linux", type="Pipe")]
        self.assertEqual(mt.uncovered(["linux::Pipe::len"], slow_only), ["linux::Pipe::len"])

    def test_keys_name_the_impl_type(self) -> None:
        self.assertEqual(mt.Mutant("x", "reserve", "a", "b", "").key, "bitmap::Bitmap::reserve")
        self.assertEqual(mt.Mutant("x", "err_ret", "a", "b", "", module="linux", type=None).key,
                         "linux::err_ret")

    def test_the_quick_subset_has_one_mutant_per_function(self) -> None:
        quick = [m.key for m in mt.MUTANTS if m.quick]
        self.assertEqual(sorted(quick), sorted({m.key for m in mt.MUTANTS}))

    def test_selection_by_function(self) -> None:
        self.assertEqual({m.function for m in mt.select(None, False, "reserve,alloc")},
                         {"reserve", "alloc"})
        self.assertEqual([m.name for m in mt.select(None, True, "bitmap::Bitmap::release")],
                         ["release-counts-twice"])
        with self.assertRaises(SystemExit):
            mt.select(None, False, "no_such_function")


class Classification(unittest.TestCase):
    def test_error_in_the_refinement_theorem_kills(self) -> None:
        status, detail = classify(1, FAILED)
        self.assertEqual(status, "killed")
        self.assertIn("reserve_refines", detail)

    def test_error_in_a_lemma_that_the_theorem_uses_kills(self) -> None:
        """Lean keeps going after an error: the theorem that uses a broken lemma still builds,
        so the error is only seen in the lemma."""
        out = FAILED.replace("KcoreProofs/Bitmap.lean:6:12", "./KcoreProofs/Common.lean:5:2")
        status, detail = classify(1, out)
        self.assertEqual(status, "killed")
        self.assertIn("kcore.common.lemma", detail)

    def test_error_only_in_a_declaration_outside_the_closure_survives(self) -> None:
        """A panic-freedom lemma that breaks says nothing about the refinement theorem."""
        out = FAILED.replace("KcoreProofs/Bitmap.lean:6:12", "KcoreProofs/Bitmap.lean:10:4")
        status, detail = classify(1, out)
        self.assertEqual(status, "survived")
        self.assertIn("unrelated_spec", detail)

    def test_a_passing_build_survives(self) -> None:
        self.assertEqual(classify(0, "Build completed successfully")[0], "survived")

    def test_error_elsewhere_or_without_lean_error_is_invalid(self) -> None:
        elsewhere = FAILED.replace("KcoreProofs/Bitmap.lean:6:12", "Kcore.lean:40:2")
        self.assertEqual(classify(1, elsewhere)[0], "invalid")
        self.assertEqual(classify(1, "lake: command not found")[0], "invalid")
        self.assertEqual(classify(124, "timeout after 5s")[0], "invalid")

    def test_module_of_a_file(self) -> None:
        self.assertEqual(mt.module_of_file("KcoreProofs/Bitmap.lean", MODULES), "KcoreProofs.Bitmap")
        self.assertEqual(mt.module_of_file("././KcoreProofs.lean", MODULES), "KcoreProofs")
        self.assertIsNone(mt.module_of_file("Kcore.lean", MODULES))
        self.assertIsNone(mt.module_of_file("XKcoreProofs.lean", MODULES))

    def test_enclosing_declaration(self) -> None:
        self.assertEqual(mt.enclosing_decl(DECLS, "KcoreProofs.Bitmap", 6),
                         "kcore.bitmap.proof.reserve_refines")
        self.assertEqual(mt.enclosing_decl(DECLS, "KcoreProofs.Bitmap", 1), "kcore.bitmap.proof.helper")
        self.assertIsNone(mt.enclosing_decl(DECLS, "KcoreProofs.Bitmap", 8))


class RelevantChange(unittest.TestCase):
    """Which pull requests run the quick mutation test (CI)."""

    def repo(self, d: str) -> Path:
        root = Path(d)
        git = ["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid"]
        subprocess.run(["git", "init", "-q"], cwd=root, check=True)
        (root / "scripts/aeneas").mkdir(parents=True)
        (root / "scripts/aeneas/n3_baseline.json").write_text('{"n3": ["bitmap::Bitmap::new"]}\n')
        (root / "specs/aeneas/KcoreProofs").mkdir(parents=True)
        (root / "specs/aeneas/KcoreProofs/Bitmap.lean").write_text("theorem new_refines : True := trivial\n")
        (root / "specs/aeneas/KcoreProofs/Udp.lean").write_text("theorem parse_spec : True := trivial\n")
        (root / "crates/kcore/src").mkdir(parents=True)
        (root / "crates/kcore/src/bitmap.rs").write_text("fn new() {}\n")
        (root / "crates/kcore/src/udp.rs").write_text("fn parse() {}\n")
        (root / "README.md").write_text("x\n")
        subprocess.run(["git", "add", "."], cwd=root, check=True)
        subprocess.run([*git, "commit", "-qm", "base"], cwd=root, check=True)
        subprocess.run(["git", "tag", "base"], cwd=root, check=True)
        self.git = git
        return root

    def change(self, root: Path, path: str, text: str) -> list[str]:
        subprocess.run(["git", "checkout", "-q", "base"], cwd=root, check=True)
        subprocess.run(["git", "checkout", "-qB", f"pr{abs(hash(path + text))}"], cwd=root, check=True)
        (root / path).parent.mkdir(parents=True, exist_ok=True)
        (root / path).write_text(text)
        subprocess.run(["git", "add", path], cwd=root, check=True)
        subprocess.run([*self.git, "commit", "-qm", "pr"], cwd=root, check=True)
        return mt.relevant_change(root, "base")

    def test_which_changes_need_the_mutation_test(self) -> None:
        with tempfile.TemporaryDirectory() as d:
            root = self.repo(d)
            self.assertEqual(self.change(root, "README.md", "y\n"), [])
            self.assertEqual(self.change(root, "crates/kcore/src/udp.rs", "fn parse() { }\n"), [])
            self.assertEqual(self.change(root, "specs/aeneas/KcoreProofs/Udp.lean",
                                         "theorem parse_spec : 1 = 1 := rfl\n"), [])
            self.assertTrue(self.change(root, "scripts/aeneas/n3_baseline.json", '{"n3": []}\n'))
            self.assertTrue(self.change(root, "crates/kcore/src/bitmap.rs", "fn new() { }\n"))
            # the relation or a lemma of a file that holds a refinement theorem
            self.assertTrue(self.change(root, "specs/aeneas/KcoreProofs/Bitmap.lean",
                                        "theorem new_refines : 1 = 1 := rfl\n"))
            # a new refinement theorem in another file
            self.assertTrue(self.change(root, "specs/aeneas/KcoreProofs/Udp.lean",
                                        "theorem parse_refines : True := trivial\n"))
            self.assertTrue(self.change(root, "specs/aeneas/KcoreAudit.lean", "-- x\n"))

    def test_cli_prints_the_decision(self) -> None:
        with tempfile.TemporaryDirectory() as d:
            root = self.repo(d)
            self.change(root, "README.md", "y\n")
            with contextlib.redirect_stdout(io.StringIO()) as out:
                self.assertEqual(mt.main(["--root", str(root), "--relevant-change", "base"]), 0)
            self.assertEqual(out.getvalue().strip(), "run=false")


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

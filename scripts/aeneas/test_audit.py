#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests of scripts/aeneas/audit.py and of the N3 check of specs/aeneas/KcoreAudit.lean.

Without Lean (`make verify`, step tests): which modules the audit reads (the
`lean_lib`s of the lakefile, as Lake selects them), the Lean file it generates,
how its output is read, and the AXIOMS.txt lists.

With Lean (step checker, after `lake build`): the verdicts of KcoreAudit.lean
on specs/aeneas/tests/N3Fixtures.lean, honest statements and fakes.

    python3 scripts/aeneas/test_audit.py
    AUDIT_LEAN_TESTS=1 python3 scripts/aeneas/test_audit.py LeanFixtures
"""
from __future__ import annotations

import contextlib
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
import audit  # noqa: E402


def write(root: Path, files: dict[str, str]) -> None:
    for rel, text in files.items():
        (root / rel).parent.mkdir(parents=True, exist_ok=True)
        (root / rel).write_text(text, encoding="utf-8")


PROOF_LAKEFILE = """\
import Lake
open Lake DSL
package «P»
lean_lib «Kcore» {}
@[default_target]
lean_lib «KcoreProofs» {
  -- every file under KcoreProofs/
  globs := #[.andSubmodules `KcoreProofs]
}
lean_lib «KcoreInt8» {}
lean_lib «KcoreInt8Proofs» {}
lean_lib «KcoreAudit» {}
"""
MODEL_LAKEFILE = "import Lake\nopen Lake DSL\npackage «M»\n@[default_target]\nlean_lib «RunuxSpec»\n"


def tree(root: Path, extra: dict[str, str] | None = None) -> None:
    write(root, {
        "specs/aeneas/lakefile.lean": PROOF_LAKEFILE,
        "specs/aeneas/Kcore.lean": "",
        "specs/aeneas/KcoreProofs.lean": "import KcoreProofs.Bitmap\n",
        "specs/aeneas/KcoreProofs/Bitmap.lean": "theorem reserve_refines : True := trivial\n",
        "specs/aeneas/KcoreProofs/Deep/Inner.lean": "",
        "specs/aeneas/KcoreInt8Proofs.lean": "",
        "specs/aeneas/KcoreAudit.lean": "",
        # outside every lean_lib: Lake never builds it, so it must never count
        "specs/aeneas/Notes/Draft.lean": "theorem write_refines : (1 : Nat) = 2 := rfl\n",
        "specs/aeneas/tests/N3Fixtures.lean": "",
        "specs/lean4/lakefile.lean": MODEL_LAKEFILE,
        "specs/lean4/RunuxSpec.lean": "",
        **(extra or {}),
    })


class Lakefile(unittest.TestCase):
    def test_libraries_roots_and_globs(self) -> None:
        libs = {lib.name: lib for lib in audit.parse_lakefile(PROOF_LAKEFILE)}
        self.assertEqual(list(libs), ["Kcore", "KcoreProofs", "KcoreInt8", "KcoreInt8Proofs", "KcoreAudit"])
        self.assertEqual(libs["KcoreProofs"].globs, [("andSubmodules", "KcoreProofs")])
        self.assertEqual(libs["KcoreInt8Proofs"].globs, [("one", "KcoreInt8Proofs")])
        model = audit.parse_lakefile(MODEL_LAKEFILE)
        self.assertEqual([(lib.name, lib.roots) for lib in model], [("RunuxSpec", ["RunuxSpec"])])

    def test_the_real_lakefiles(self) -> None:
        lay = audit.layout(ROOT)
        self.assertEqual([lib.name for lib in lay.proof_libs], ["KcoreProofs", "KcoreInt8Proofs"])
        self.assertIn("KcoreProofs.Bitmap", lay.proof_modules)
        self.assertIn("KcoreInt8Proofs", lay.proof_modules)
        self.assertNotIn("KcoreAudit", lay.proof_modules)
        self.assertFalse(any(m.startswith(("Kcore.", "tests.")) or m == "Kcore" for m in lay.proof_modules))
        self.assertEqual(lay.model_roots, ["RunuxSpec"])

    def test_a_file_outside_the_libraries_is_never_read(self) -> None:
        """The review's repro: Notes/Draft.lean, not built by Lake, held an ill-typed `*_refines`."""
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            tree(root)
            lay = audit.layout(root)
            self.assertEqual(lay.proof_modules,
                             ["KcoreProofs", "KcoreProofs.Bitmap", "KcoreProofs.Deep.Inner", "KcoreInt8Proofs"])
            files = [p.relative_to(root).as_posix() for p in audit.proof_files(root)]
            self.assertNotIn("specs/aeneas/Notes/Draft.lean", files)
            self.assertNotIn("specs/aeneas/tests/N3Fixtures.lean", files)
            text = audit.driver(lay)
            self.assertNotIn("Notes", text)
            self.assertIn("import KcoreProofs.Deep.Inner\n", text)
            self.assertIn("import RunuxSpec\n", text)
            self.assertTrue(text.startswith("import KcoreAudit\n"))
            self.assertIn("#eval KcoreAudit.main #[`Kcore, `KcoreInt8] #[`KcoreProofs, `KcoreInt8Proofs] "
                          "#[`RunuxSpec]", text)

    def test_submodules_only_and_where_syntax(self) -> None:
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            tree(root, {"specs/aeneas/lakefile.lean":
                        "lean_lib A where\n  globs := #[.submodules `A]\nlean_lib B where\n  roots := #[`B, `C]\n",
                        "specs/aeneas/A.lean": "", "specs/aeneas/A/X.lean": "",
                        "specs/aeneas/B.lean": "", "specs/aeneas/C.lean": ""})
            self.assertEqual(audit.layout(root).proof_modules, ["A.X", "B", "C"])

    def test_an_unknown_setting_or_a_missing_root_is_an_error(self) -> None:
        with self.assertRaises(audit.AuditError):
            audit.parse_lakefile("lean_lib A {\n  srcDir := \"src\"\n}\n")
        with self.assertRaises(audit.AuditError):
            audit.parse_lakefile("lean_lib A {\n  globs := #[Glob.custom]\n}\n")
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            tree(root, {"specs/aeneas/lakefile.lean": "lean_lib Missing {}\n"})
            with self.assertRaises(audit.AuditError):
                audit.layout(root)


THEOREMS = [
    {"kind": "theorem", "name": "kcore.int8.proof.b", "module": "KcoreInt8Proofs", "line": 3,
     "axioms": ["propext"], "print": "'kcore.int8.proof.b' depends on axioms: [propext]"},
    {"kind": "theorem", "name": "kcore.bitmap.proof.y", "module": "KcoreProofs.Bitmap", "line": 9,
     "axioms": [], "print": "'kcore.bitmap.proof.y' does not depend on any axioms"},
    {"kind": "theorem", "name": "kcore.bitmap.proof.x", "module": "KcoreProofs.Bitmap", "line": 2,
     "axioms": [], "print": "'kcore.bitmap.proof.x' does not depend on any axioms"},
    {"kind": "theorem", "name": "kcore.abi.proof.z", "module": "KcoreProofs.Abi", "line": 50,
     "axioms": [], "print": "'kcore.abi.proof.z' does not depend on any axioms"},
    {"kind": "theorem", "name": "RunuxSpec.Frames.t", "module": "RunuxSpec.Frames", "line": 1,
     "axioms": ["propext", "Quot.sound"], "print": "'RunuxSpec.Frames.t' depends on axioms: [propext, Quot.sound]"},
]
RESULT = {"proof_roots": ["KcoreProofs", "KcoreInt8Proofs"], "model_roots": ["RunuxSpec"],
          "theorems": THEOREMS, "decls": [], "refines": []}


class Axioms(unittest.TestCase):
    def test_order_is_library_then_module_then_line(self) -> None:
        lists = audit.axioms_lists(RESULT)
        self.assertEqual([line.split("'")[1] for line in lists["specs/aeneas/AXIOMS.txt"]],
                         ["kcore.abi.proof.z", "kcore.bitmap.proof.x", "kcore.bitmap.proof.y",
                          "kcore.int8.proof.b"])
        self.assertEqual(lists["specs/lean4/AXIOMS.txt"],
                         ["'RunuxSpec.Frames.t' depends on axioms: [propext, Quot.sound]"])

    def test_write_then_check(self) -> None:
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            (root / "specs/aeneas").mkdir(parents=True)
            (root / "specs/lean4").mkdir(parents=True)
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(audit.axioms_main(root, RESULT, check=False), 0)
                self.assertEqual(audit.axioms_main(root, RESULT, check=True), 0)
            self.assertEqual(len((root / "specs/aeneas/AXIOMS.txt").read_text().splitlines()), 4)
            (root / "specs/lean4/AXIOMS.txt").write_text("stale\n")
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()) as err:
                self.assertEqual(audit.axioms_main(root, RESULT, check=True), 1)
            self.assertIn("specs/lean4/AXIOMS.txt is out of date", err.getvalue())

    def test_a_non_standard_axiom_fails_in_any_built_module(self) -> None:
        bad = dict(RESULT, theorems=THEOREMS + [
            {"kind": "theorem", "name": "kcore.int8.proof.c", "module": "KcoreInt8Proofs", "line": 9,
             "axioms": ["kcore.int8.proof.cheat"], "print": "'kcore.int8.proof.c' depends on axioms: "
                                                            "[kcore.int8.proof.cheat]"}])
        with tempfile.TemporaryDirectory() as d, contextlib.redirect_stderr(io.StringIO()) as err:
            self.assertEqual(audit.axioms_main(Path(d), bad, check=False), 1)
        self.assertIn("kcore.int8.proof.c", err.getvalue())


class Output(unittest.TestCase):
    def test_marked_lines_are_read_and_the_rest_ignored(self) -> None:
        rows = audit.parse_output('noise\nAUDIT {"kind": "decl", "name": "a"}\ninfo: x\n'
                                  'Target.lean:3:0: AUDIT {"kind": "theorem", "name": "b"}\n')
        self.assertEqual([r["name"] for r in rows], ["a", "b"])

    def test_a_lean_error_fails_the_audit(self) -> None:
        for line in ["Audit.lean:1:0: error: unknown module prefix 'KcoreAudit'",
                     "error: KcoreProofs/Bitmap.lean:3:2: type mismatch",
                     "Audit.lean:4:0: error(lean.unknownIdentifier): Unknown identifier `x`"]:
            with self.subTest(line=line), self.assertRaises(audit.AuditError):
                audit.parse_output(line + '\nAUDIT {"kind": "decl"}\n')


class Cli(unittest.TestCase):
    def test_axioms_from_a_saved_audit(self) -> None:
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            (root / "specs/aeneas").mkdir(parents=True)
            (root / "specs/lean4").mkdir(parents=True)
            saved = root / "audit.json"
            saved.write_text(json.dumps(RESULT))
            with contextlib.redirect_stdout(io.StringIO()) as out:
                self.assertEqual(audit.main(["axioms", "--root", d, "--audit", str(saved)]), 0)
            self.assertIn("4 theorems, standard axioms only", out.getvalue())


# ----------------------------------------------------------------------------
# With Lean: the verdicts on the fixtures

FIXTURES = "specs/aeneas/tests/N3Fixtures.lean"
# theorem (after `N3Fixture.`) -> "" when it must be credited, else a part of the reason
EXPECTED = {
    "Honest.reserve_refines": "",
    "Honest.is_used_refines": "",
    "Honest.new_refines": "",
    "Honest.alloc_refines": "",
    "Form.reserve_refines": "",
    "Form.alloc_refines": "",
    # the five fakes of the review
    "FalseHyp.reserve_refines": "hypotheses contradict each other",
    "Included.release_refines": "hypotheses contradict each other",
    "OrTrue.is_used_refines": "neither `f args ⦃ r => post ⦄` nor",
    "Triv.free_count_refines": "relation `N3Fixture.Triv` has no `Functional` certificate",
    "TrivialResult.free_count_refines": "holds for every value",
    # other fakes
    "TrivialRefusal.reserve_refines": "the refusal predicate `fun x => True` holds for every value",
    "OtherRelation.reserve_refines": "the same relation is needed on both sides",
    "TruePost.reserve_refines": "the postcondition holds for every result",
    "SelfEq.reserve_refines": "does not constrain the returned value",
    "NoModel.free_count_refines": "the postcondition uses no definition of the model",
    "NotTheModel.free_count_refines": "the model step uses no definition of the model",
    "WrongFunction.reserve_refines": "not about a function named `reserve`",
    "Wrapper.myReserve_refines": "is not a function of the translation",
    "NoState.err_ret_refines": "has no state",
    "OtherState.free_count_refines": "no hypothesis `R b a`",
    "ExcludedMiddle.free_count_refines": "holds for every value",
    "Loop.alloc_loop_refines": "a loop that Aeneas generated",
    "Arith.free_count_refines": "hypotheses contradict each other",
    "ExtraAssumption.free_count_refines": "the proof depends on [N3Fixture.extraAssumption]",
}
# function -> (credited shape, kind) or (None, part of the reason)
SHAPES = {
    "kcore.linux.Pipe.impl.len": ("linux", "obs"),
    "kcore.elf.Image.impl.segments": ("elf", "obs"),
    "kcore.elf.Segment.Insts.CoreDefaultDefault.default": ("elf", "init"),
    "kcore.bitmap.Bitmap.reserve": ("bitmap", "mut"),
    "kcore.bitmap.Bitmap.new": ("bitmap", "init"),
    "kcore.bitmap.Bitmap.alloc_loop": (None, "a loop that Aeneas generated"),
    "kcore.linux.err_ret": (None, "has no state"),
}


@unittest.skipUnless(os.environ.get("AUDIT_LEAN_TESTS") == "1",
                     "needs Lean and a built specs/aeneas (AUDIT_LEAN_TESTS=1, after lake build)")
class LeanFixtures(unittest.TestCase):
    rows: list[dict] = []

    @classmethod
    def setUpClass(cls) -> None:
        env = audit.tool_env()
        p = subprocess.run(["lake", "env", "lean", str(ROOT / FIXTURES)], cwd=ROOT / "specs/aeneas",
                           env=env, capture_output=True, text=True)
        out = p.stdout + p.stderr
        if p.returncode != 0:
            raise AssertionError(f"lean {FIXTURES} failed:\n{out[-4000:]}")
        cls.rows = audit.parse_output(out)

    def test_every_fixture_has_the_expected_verdict(self) -> None:
        got = {r["theorem"].removeprefix("N3Fixture."): r for r in self.rows if r["kind"] == "refines"}
        self.assertEqual(sorted(got), sorted(EXPECTED), "a fixture was added or lost: update EXPECTED")
        for name, want in EXPECTED.items():
            with self.subTest(theorem=name):
                r = got[name]
                if want:
                    self.assertFalse(r["ok"], f"{name} must be refused")
                    self.assertIn(want, r["reason"])
                else:
                    self.assertTrue(r["ok"], f"{name} must be credited: {r['reason']}")
                    self.assertTrue(r["function"].startswith("kcore.bitmap.Bitmap."))
                    self.assertIn("kcore.bitmap.proof.R", r["relation"])

    def test_names_with_impl_and_insts_are_read(self) -> None:
        got = {r["function"]: r for r in self.rows if r["kind"] == "shape"}
        self.assertEqual(sorted(got), sorted(SHAPES))
        for f, (mod, what) in SHAPES.items():
            with self.subTest(function=f):
                if mod is None:
                    self.assertFalse(got[f]["ok"])
                    self.assertIn(what, got[f]["reason"])
                else:
                    self.assertTrue(got[f]["ok"], got[f].get("reason"))
                    self.assertEqual((got[f]["rust_module"], got[f]["fn_kind"]), (mod, what))
                    self.assertEqual(got[f]["rust_fn"], f.split(".")[-1])


if __name__ == "__main__":
    unittest.main()

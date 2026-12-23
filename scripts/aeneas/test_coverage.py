#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests of scripts/aeneas/coverage.py: N3 is credited from the statement, not from the name.

The theorems below are text: nothing here runs Lean. The point is the verdict of
the statement check on honest theorems (they count) and on fake ones (they must
not), plus one run on the real repository.

    python3 scripts/aeneas/test_coverage.py
"""
from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
_spec = importlib.util.spec_from_file_location("n3_coverage", HERE / "coverage.py")
cov = importlib.util.module_from_spec(_spec)
sys.modules[_spec.name] = cov  # dataclasses look the module up
_spec.loader.exec_module(cov)

KCORE = """
namespace kcore
structure bitmap.Bitmap (WORDS : Std.Usize) where
  words : Array Std.U64 WORDS
  free : Std.Usize

def bitmap.Bitmap.new (WORDS : Std.Usize) : Result (bitmap.Bitmap WORDS) := do
  ok { words := a, free := 0#usize }

def bitmap.Bitmap.is_used
  {WORDS : Std.Usize} (self : bitmap.Bitmap WORDS) (i : Std.Usize) :
  Result Bool
  := do
  ok true

def bitmap.Bitmap.reserve
  {WORDS : Std.Usize} (self : bitmap.Bitmap WORDS) (i : Std.Usize) :
  Result (Bool × (bitmap.Bitmap WORDS))
  := do
  ok (false, self)

def bitmap.Bitmap.clear
  {WORDS : Std.Usize} (self : bitmap.Bitmap WORDS) : Result (bitmap.Bitmap WORDS)
  := do
  ok self

def linux.err_ret (e : Std.U64) : Result Std.U64 := do
  ok e
end kcore
"""

GOOD_R = """
/-- The relation. -/
structure R {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) : Prop where
  len : m.length = 64 * W.val
  free : b.free.val = Frames.freeCount m
"""

RESERVE = """
theorem reserve_refines {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m)
    (i : Usize) :
    kcore.bitmap.Bitmap.reserve b i ⦃ r =>
      match Frames.reserve m i.val with
      | some m' => r.1 = true ∧ R r.2 m'
      | none => r.1 = false ∧ r.2 = b ⦄ := by
  simp
"""


def verdicts(theorems: str, relation: str = GOOD_R, namespace: str = "kcore.bitmap.proof",
             kcore: str = KCORE) -> list:
    """The verdicts for the `*_refines` theorems of a proof file made of `relation` and `theorems`."""
    text = f"import Kcore\nnamespace {namespace}\n{relation}\n{theorems}\nend {namespace}\n"
    kdefs = cov.parse_kcore(kcore)
    return cov.verdicts_of("Proofs.lean", text, kdefs, cov.parse_relations([text]))


def reason(theorems: str, **kw) -> str:
    """The reason the only `*_refines` theorem of `theorems` is refused ('' if accepted)."""
    out = verdicts(theorems, **kw)
    assert len(out) == 1, out
    return out[0].reason


class AcceptedShapes(unittest.TestCase):
    """Honest statements of each kind of function count."""

    def test_method_that_returns_a_result_and_the_state(self) -> None:
        self.assertEqual(reason(RESERVE), "")

    def test_observer(self) -> None:
        self.assertEqual(reason("""
theorem is_used_refines {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m)
    (i : Usize) :
    kcore.bitmap.Bitmap.is_used b i ⦃ r => r = Frames.isUsed m i.val ⦄ := by
  simp
"""), "")

    def test_constructor(self) -> None:
        self.assertEqual(reason("""
theorem new_refines (W : Usize) :
    kcore.bitmap.Bitmap.new W ⦃ b => R b (Frames.init (64 * W.val)) ⦄ := by
  simp
"""), "")

    def test_method_that_returns_only_the_state(self) -> None:
        self.assertEqual(reason("""
theorem clear_refines {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) :
    kcore.bitmap.Bitmap.clear b ⦃ r => R r (Frames.clear m) ⦄ := by
  simp
"""), "")

    def test_tuple_pattern(self) -> None:
        self.assertEqual(reason("""
theorem reserve_refines {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m)
    (i : Usize) :
    kcore.bitmap.Bitmap.reserve b i ⦃ ⟨ok, b'⟩ =>
      ok = true ∧ ∃ m', Frames.reserve m i.val = some m' ∧ R b' m' ⦄ := by
  simp
"""), "")

    def test_generic_statements(self) -> None:
        for name, stmt in {
            "reserve": "∀ i : Usize, Refines (@R W) (fun u _ => u = true) (· = false) "
                       "(kcore.bitmap.Bitmap.reserve · i) (fun m => accepts (Frames.reserve m i.val))",
            "is_used": "∀ i : Usize, Observes (@R W) (· = ·) (kcore.bitmap.Bitmap.is_used · i) "
                       "(Frames.isUsed · i.val)",
            "new": "Initial (@R W) (kcore.bitmap.Bitmap.new W) (Frames.init (64 * W.val))",
        }.items():
            with self.subTest(name=name):
                self.assertEqual(reason(f"theorem {name}_refines {{W : Usize}} :\n    {stmt} := by\n  simp"), "")

    def test_relation_as_a_def(self) -> None:
        rel = "def R {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) : Prop :=\n  b.free.val = Frames.freeCount m ∧ m.length = 64 * W.val\n"
        self.assertEqual(reason(RESERVE, relation=rel), "")

    def test_qualified_names_and_comments_in_the_statement(self) -> None:
        text = RESERVE.replace("(i : Usize) :", "(i : Usize) : -- the call\n").replace(
            "R r.2 m'", "kcore.bitmap.proof.R r.2 m'")
        self.assertEqual(reason(text), "")


class RefusedShapes(unittest.TestCase):
    """A theorem named `*_refines` that does not say refinement does not count."""

    def refused(self, theorems: str, needle: str, **kw) -> None:
        got = reason(theorems, **kw)
        self.assertNotEqual(got, "", "a fake theorem was credited")
        self.assertIn(needle, got)

    def test_true_postcondition(self) -> None:
        self.refused("""
theorem reserve_refines {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m)
    (i : Usize) : kcore.bitmap.Bitmap.reserve b i ⦃ r => True ⦄ := by
  simp
""", "True")

    def test_postcondition_is_a_tautology(self) -> None:
        self.refused(RESERVE.replace("r.1 = true ∧ R r.2 m'", "r.1 = r.1 ∧ R r.2 m'"), "r.1 = r.1")

    def test_statement_is_not_the_specification_form(self) -> None:
        self.refused("""
theorem reserve_refines (b : kcore.bitmap.Bitmap W) (i : Usize) :
    kcore.bitmap.Bitmap.reserve b i = ok (true, b) := by
  simp
""", "neither")

    def test_trivial_statement_with_no_function(self) -> None:
        self.refused("theorem reserve_refines : True := trivial\n", "neither")

    def test_statement_about_another_function(self) -> None:
        self.refused(RESERVE.replace("Bitmap.reserve b i", "Bitmap.is_used b i"), "is not about")

    def test_function_that_kcore_does_not_define(self) -> None:
        self.refused(RESERVE.replace("Bitmap.reserve b i", "Bitmap.reserve_fast b i").replace(
            "theorem reserve_refines", "theorem reserve_fast_refines"), "not a translated function")

    def test_function_of_another_module(self) -> None:
        text = RESERVE.replace("kcore.bitmap.Bitmap.reserve", "kcore.linux.err_ret")
        self.refused(text, "is not about")
        self.refused(RESERVE, "is not about", namespace="kcore.linux.proof")

    def test_namespace_is_not_a_kcore_module(self) -> None:
        self.refused(RESERVE, "namespace", namespace="Other.proof")

    def test_no_hypothesis_on_a_relation(self) -> None:
        self.refused(RESERVE.replace(" (hR : R b m)", ""), "no hypothesis")

    def test_hypothesis_is_about_another_state(self) -> None:
        self.refused(RESERVE.replace("(hR : R b m)", "(c : kcore.bitmap.Bitmap W) (hR : R c m)"),
                     "no hypothesis")

    def test_relation_is_not_declared(self) -> None:
        self.refused(RESERVE.replace("(hR : R b m)", "(hR : S b m)").replace("R r.2", "S r.2"), "no hypothesis")

    def test_relation_is_true(self) -> None:
        rel = "def R {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) : Prop := True\n"
        self.refused(RESERVE, "trivial", relation=rel)

    def test_relation_ignores_the_model(self) -> None:
        rel = ("structure R {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) : Prop where\n"
               "  free : b.free.val ≤ Usize.max\n")
        self.refused(RESERVE, "does not mention `m`", relation=rel)

    def test_relation_ignores_the_state(self) -> None:
        rel = ("structure R {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) : Prop where\n"
               "  len : m.length = 64 * W.val\n")
        self.refused(RESERVE, "does not mention `b`", relation=rel)

    def test_relation_with_one_parameter(self) -> None:
        rel = "def R (m : Frames.Map) : Prop := m.length = 3\n"
        self.refused(RESERVE, "fewer than two", relation=rel)

    def test_result_not_mentioned(self) -> None:
        self.refused(RESERVE.replace("r.1 = true ∧ ", "").replace("r.1 = false ∧ ", ""), "result")

    def test_post_state_not_mentioned(self) -> None:
        self.refused("""
theorem reserve_refines {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m)
    (i : Usize) :
    kcore.bitmap.Bitmap.reserve b i ⦃ r =>
      match Frames.reserve m i.val with
      | some _ => r.1 = true
      | none => r.1 = false ⦄ := by
  simp
""", "post-state")

    def test_relation_not_applied_to_the_post_state(self) -> None:
        self.refused(RESERVE.replace("R r.2 m'", "R b m'"), "post-state")

    def test_model_state_not_mentioned(self) -> None:
        self.refused("""
theorem reserve_refines {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m)
    (i : Usize) :
    kcore.bitmap.Bitmap.reserve b i ⦃ r => r.1 = true ∨ r.1 = false ∧ r.2 = b ⦄ := by
  simp
""", "model state")

    def test_observer_not_tied_to_the_model(self) -> None:
        self.refused("""
theorem is_used_refines {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m)
    (i : Usize) :
    kcore.bitmap.Bitmap.is_used b i ⦃ r => r = true ∨ r = false ⦄ := by
  simp
""", "model state")

    def test_constructor_without_the_relation(self) -> None:
        self.refused("""
theorem new_refines (W : Usize) :
    kcore.bitmap.Bitmap.new W ⦃ b => b.free.val = 0 ⦄ := by
  simp
""", "relation")

    def test_function_without_state(self) -> None:
        self.refused("""
theorem err_ret_refines (e : Std.U64) (m : Frames.Map) :
    kcore.linux.err_ret e ⦃ r => r.val = e.val ⦄ := by
  simp
""", "no state", namespace="kcore.linux.proof")

    def test_generic_statement_with_a_trivial_result_relation(self) -> None:
        self.refused("""
theorem reserve_refines {W : Usize} :
    ∀ i : Usize, Refines (@R W) (fun _ _ => True) (· = false)
      (kcore.bitmap.Bitmap.reserve · i) (fun m => accepts (Frames.reserve m i.val)) := by
  simp
""", "trivial")

    def test_generic_statement_on_an_undeclared_relation(self) -> None:
        self.refused("""
theorem new_refines {W : Usize} :
    Initial (@S W) (kcore.bitmap.Bitmap.new W) (Frames.init (64 * W.val)) := by
  simp
""", "not a relation")

    def test_generic_statement_on_another_function(self) -> None:
        self.refused("""
theorem new_refines {W : Usize} :
    Initial (@R W) (kcore.bitmap.Bitmap.clear) (Frames.init (64 * W.val)) := by
  simp
""", "not about")

    def test_proof_with_sorry_or_forbidden_tactics(self) -> None:
        for word in ("sorry", "admit", "native_decide", "bv_decide"):
            with self.subTest(word=word):
                self.refused(RESERVE.replace("simp", word), word)

    def test_statement_without_a_proof(self) -> None:
        self.refused(RESERVE[:RESERVE.index(":= by")], "no proof")

    def test_commented_out_theorem_is_not_seen(self) -> None:
        self.assertEqual(verdicts(f"/-\n{RESERVE}\n-/\n"), [])
        self.assertEqual(verdicts("-- " + RESERVE.strip().replace("\n", "\n-- ") + "\n"), [])
        self.assertEqual(verdicts(f"/-- doc\n{RESERVE}\n-/\n"), [])

    def test_indented_or_private_theorem_is_not_seen(self) -> None:
        self.assertEqual(verdicts("private " + RESERVE.strip() + "\n"), [])
        self.assertEqual(verdicts(RESERVE.replace("theorem", "  theorem", 1)), [])
        self.assertEqual(verdicts(RESERVE.replace("reserve_refines", "reserve_spec")), [])


class Reports(unittest.TestCase):
    """The report credits N3 only for accepted theorems; run on a small repository."""

    def make_repo(self, root: Path, theorems: str) -> None:
        files = {
            "crates/kcore/src/bitmap.rs": "pub struct B;\nimpl B {\n pub fn reserve(&mut self) {}\n"
                                          " pub fn is_used(&self) {}\n}\n",
            "scripts/aeneas/translate_kcore.sh": "  kcore::bitmap::Bitmap::reserve\n  kcore::bitmap::Bitmap::is_used\n",
            "specs/aeneas/Kcore.lean": KCORE,
            "specs/aeneas/KcoreProofs/Bitmap.lean":
                f"import Kcore\nnamespace kcore.bitmap.proof\n{GOOD_R}\n{theorems}\nend kcore.bitmap.proof\n",
        }
        for name, text in files.items():
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")

    def run_cov(self, theorems: str, *flags: str) -> tuple[int, str, str]:
        with tempfile.TemporaryDirectory() as tmp:
            self.make_repo(Path(tmp), theorems)
            out, err = io.StringIO(), io.StringIO()
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                status = cov.main(["--root", tmp, "--quiet", *flags])
            return status, out.getvalue(), err.getvalue()

    def test_honest_theorem_counts(self) -> None:
        status, out, _ = self.run_cov(RESERVE, "--strict")
        self.assertEqual(status, 0)
        self.assertIn("N3: ['bitmap::reserve']", out)

    def test_fake_theorem_is_named_but_does_not_count(self) -> None:
        fake = """
theorem reserve_refines (b : kcore.bitmap.Bitmap W) : kcore.bitmap.Bitmap.reserve b 0#usize ⦃ r => True ⦄ := by
  simp
"""
        status, out, err = self.run_cov(fake)
        self.assertEqual(status, 0)
        self.assertIn("N3: []", out)
        self.assertIn("rejected: kcore.bitmap.proof.reserve_refines", err)
        status, _, _ = self.run_cov(fake, "--strict")
        self.assertEqual(status, 1)

    def test_baseline_must_match(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            self.make_repo(Path(tmp), RESERVE)
            base = Path(tmp) / "base.json"

            def run(*flags: str) -> int:
                with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                    return cov.main(["--root", tmp, "--quiet", *flags])

            self.assertEqual(run("--write-baseline", str(base)), 0)
            self.assertEqual(json.loads(base.read_text()), {"n3": ["bitmap::reserve"]})
            self.assertEqual(run("--check", str(base)), 0)
            base.write_text(json.dumps({"n3": ["bitmap::reserve", "bitmap::is_used"]}))
            self.assertEqual(run("--check", str(base)), 1, "an N3 function was lost")
            base.write_text(json.dumps({"n3": []}))
            self.assertEqual(run("--check", str(base)), 1, "an N3 function is not recorded")


class RealRepository(unittest.TestCase):
    def test_every_refines_theorem_of_the_repository_is_accepted(self) -> None:
        found = cov.analyse(ROOT)
        self.assertEqual([(v.theorem, v.reason) for v in found if not v.ok], [])
        names = {v.function for v in found if v.module == "bitmap"}
        self.assertTrue({"new", "is_used", "reserve", "release", "free_count", "alloc"} <= names)

    def test_the_real_relation_is_usable(self) -> None:
        text = (ROOT / "specs/aeneas/KcoreProofs/Bitmap.lean").read_text(encoding="utf-8")
        self.assertEqual(cov.parse_relations([text]).get("R"), [])

    def test_kinds_of_the_translated_bitmap_functions(self) -> None:
        kdefs = cov.parse_kcore((ROOT / "specs/aeneas/Kcore.lean").read_text(encoding="utf-8"))
        kinds = {n.rsplit(".", 1)[1]: kdefs[n].kind for n in kdefs if n.startswith("kcore.bitmap.Bitmap.")}
        self.assertEqual(kinds["new"], "init")
        self.assertEqual(kinds["is_used"], "obs")
        self.assertEqual(kinds["free_count"], "obs")
        self.assertEqual(kinds["reserve"], "mut")
        self.assertTrue(kdefs["kcore.bitmap.Bitmap.alloc"].has_result)


class TextHelpers(unittest.TestCase):
    def test_atoms(self) -> None:
        self.assertEqual(cov.atoms("r.2 (m.set i.val v) ⟨a, b⟩.1 m' ∧ x"),
                         ["r.2", "(m.set i.val v)", "⟨a, b⟩.1", "m'"])

    def test_unwrap_only_removes_wrapping_parentheses(self) -> None:
        self.assertEqual(cov.unwrap("((f x))"), "f x")
        self.assertEqual(cov.unwrap("(f x) (g y)"), "(f x) (g y)")

    def test_colon_is_not_assignment(self) -> None:
        self.assertEqual(cov.find_colon("(x : Nat) : T := 1"), 10)
        self.assertEqual(cov.find_colon("x := 1"), -1)


if __name__ == "__main__":
    unittest.main()

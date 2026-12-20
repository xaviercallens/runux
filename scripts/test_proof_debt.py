#!/usr/bin/env python3
"""Show that proof_debt.py ignores comments and fails when a count rises."""
from __future__ import annotations

import shutil
import tempfile
import unittest
from pathlib import Path

import proof_debt

ROOT = Path(__file__).resolve().parent.parent
BASELINE = ROOT / "scripts" / "proof_debt_baseline.json"


class CountTest(unittest.TestCase):
    def test_comments_and_strings_are_ignored(self) -> None:
        source = (
            "-- sorry\n/- admit /- axiom -/ sorry -/\n/-- axiom -/\n"
            'def s := "sorry -- /-"\ndef c := \'"\'\ndef r := r#"admit "quoted""#\n'
            "#print axioms s\ndef sorry' := admit_x\n"
        )
        self.assertEqual(proof_debt.count_source(source), {"sorry": 0, "admit": 0, "axiom": 0})

    def test_code_is_counted(self) -> None:
        source = (
            'def c := \'"\'\ntheorem t : True := by sorry\nexample : True := by admit\n'
            'axiom a : False\ndef m := s!"{(sorry : Nat)}"\n'
        )
        self.assertEqual(proof_debt.count_source(source), {"sorry": 2, "admit": 1, "axiom": 1})


class GateTest(unittest.TestCase):
    def test_each_injected_word_fails_the_check(self) -> None:
        for injected in ("theorem x : True := by sorry", "example : True := by admit",
                         "axiom x : False"):
            with self.subTest(injected=injected), tempfile.TemporaryDirectory() as tmp:
                copy = Path(tmp) / "lean4"
                shutil.copytree(ROOT / "specs" / "lean4", copy,
                                ignore=shutil.ignore_patterns(".lake"))
                args = ["--root", tmp, "--check", str(BASELINE)]
                self.assertEqual(proof_debt.main(args), 0)
                with next(copy.rglob("Smp.lean")).open("a", encoding="utf-8") as spec:
                    spec.write(f"\n{injected}\n")
                self.assertEqual(proof_debt.main(args), 1)

    def test_empty_tree_is_an_error(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            self.assertEqual(proof_debt.main(["--root", tmp]), 2)


if __name__ == "__main__":
    unittest.main()

#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Show that check_model_copy.py accepts the committed copy of the frame model
and refuses a copy that changes, adds or hides a definition."""
from __future__ import annotations

import unittest
from pathlib import Path

import check_model_copy

ROOT = Path(__file__).resolve().parents[2]
COPY = ROOT / "specs/aeneas/KcoreProofs/FramesModel.lean"
MODEL = ROOT / "specs/lean4/RunuxSpec/Frames.lean"

ORIGINAL = """/-! doc -/
namespace M

abbrev Map := List Bool

/-- doc -/
def isUsed (m : Map) (i : Nat) : Bool := m.getD i true

def twoLines (m : Map) : Nat :=

  m.length

theorem t : True := trivial

end M
"""


class CheckTest(unittest.TestCase):
    def errors(self, copy: str, original: str = ORIGINAL) -> list[str]:
        return check_model_copy.check(copy, original)[0]

    def test_committed_copy_matches_the_model(self) -> None:
        errors, names = check_model_copy.check(COPY.read_text(encoding="utf-8"),
                                               MODEL.read_text(encoding="utf-8"))
        self.assertEqual(errors, [])
        self.assertEqual(names, ["Map", "isUsed", "release", "reserve", "lowest", "alloc",
                                 "freeCount", "init"])
        self.assertEqual(check_model_copy.main(["x", str(COPY), str(MODEL)]), 0)

    def test_same_text_with_other_comments_and_spacing_passes(self) -> None:
        copy = ("namespace M\nabbrev  Map := List Bool -- a comment\n"
                "def isUsed (m : Map)\n    (i : Nat) : Bool := m.getD i true\nend M\n")
        self.assertEqual(self.errors(copy), [])

    def test_a_changed_body_fails(self) -> None:
        copy = "namespace M\ndef isUsed (m : Map) (i : Nat) : Bool := m.getD i false\nend M\n"
        self.assertTrue(self.errors(copy))

    def test_a_change_after_a_blank_line_inside_a_body_fails(self) -> None:
        good = "namespace M\ndef twoLines (m : Map) : Nat :=\n\n  m.length\nend M\n"
        self.assertEqual(self.errors(good), [])
        bad = "namespace M\ndef twoLines (m : Map) : Nat :=\n\n  m.length + 1\nend M\n"
        self.assertTrue(self.errors(bad))

    def test_a_definition_missing_from_the_model_fails(self) -> None:
        copy = "namespace M\ndef init (n : Nat) : Map := List.replicate n true\nend M\n"
        self.assertTrue(self.errors(copy))

    def test_other_commands_are_refused(self) -> None:
        for extra in ("@[simp] def isUsed (m : Map) (i : Nat) : Bool := m.getD i true",
                      "open List", "instance : Inhabited Map := ⟨[]⟩", "import Kcore",
                      "theorem t : True := trivial"):
            with self.subTest(extra=extra):
                self.assertTrue(self.errors(f"namespace M\nabbrev Map := List Bool\n{extra}\nend M\n"))

    def test_another_namespace_or_none_fails(self) -> None:
        self.assertTrue(self.errors("namespace N\nabbrev Map := List Bool\nend N\n"))
        self.assertTrue(self.errors("abbrev Map := List Bool\n"))

    def test_definitions_are_matched_within_their_namespace(self) -> None:
        original = ("namespace M\nsection\ndef f : Nat := 1\nend\nend M\n"
                    "namespace N\ndef f : Nat := 2\nend N\n")
        self.assertEqual(self.errors("namespace M\ndef f : Nat := 1\nend M\n", original), [])
        self.assertEqual(self.errors("namespace N\ndef f : Nat := 2\nend N\n", original), [])
        self.assertTrue(self.errors("namespace M\ndef f : Nat := 2\nend M\n", original))
        self.assertTrue(self.errors("namespace M\nnamespace N\ndef f : Nat := 2\nend N\nend M\n",
                                    original))

    def test_an_empty_copy_fails(self) -> None:
        self.assertTrue(self.errors("namespace M\nend M\n"))


if __name__ == "__main__":
    unittest.main()

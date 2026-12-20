#!/usr/bin/env python3
"""Count `sorry`, `admit` and `axiom` in Lean files and refuse any increase.

Comments, string literals and the directories .lake, .git and target are not
counted. Interpolated strings (s!"...") are counted: they can hold code.

    python3 scripts/proof_debt.py                      # counts for this repository
    python3 scripts/proof_debt.py --root DIR --files   # another tree, per file
    python3 scripts/proof_debt.py --check scripts/proof_debt_baseline.json
"""
from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

WORDS = ("sorry", "admit", "axiom")
SKIPPED_DIRS = {".lake", ".git", "target"}
TOKEN = {
    "sorry": re.compile(r"(?<![\w'])(?:sorry|sorryAx)(?![\w'])"),
    "admit": re.compile(r"(?<![\w'])admit(?![\w'])"),
    "axiom": re.compile(r"(?<![\w'])axiom(?![\w'])"),
}
RAW_STRING = re.compile(r'r(#*)"')
CHAR_LITERAL = re.compile(r"'(?:\\x[0-9a-fA-F]{2}|\\u[0-9a-fA-F]{4}|\\.|[^\\'\n])'")


def strip_comments(source: str) -> str:
    """Return `source` with comments and plain string literals blanked."""
    out: list[str] = []
    i, depth, n = 0, 0, len(source)
    while i < n:
        pair = source[i : i + 2]
        if pair == "/-":
            depth += 1
            i += 2
        elif depth:
            if pair == "-/":
                depth -= 1
                i += 2
                out.append(" ")
            else:
                i += 1
        elif pair == "--":
            end = source.find("\n", i)
            i = n if end < 0 else end
        else:
            prev = source[i - 1] if i else " "
            in_word = prev.isalnum() or prev in "_'"
            raw = None if in_word else RAW_STRING.match(source, i)
            char = None if in_word else CHAR_LITERAL.match(source, i)
            if raw:
                closing = '"' + raw.group(1)
                end = source.find(closing, raw.end())
                i = n if end < 0 else end + len(closing)
                out.append(" ")
            elif char:
                i = char.end()
                out.append(" ")
            elif source[i] == '"':
                end = i + 1
                while end < n and source[end] != '"':
                    end += 2 if source[end] == "\\" else 1
                out.append(source[i : end + 1] if prev == "!" else " ")
                i = end + 1
            else:
                out.append(source[i])
                i += 1
    return "".join(out)


def count_source(source: str) -> dict[str, int]:
    code = strip_comments(source)
    return {word: len(TOKEN[word].findall(code)) for word in WORDS}


def count_tree(root: Path) -> dict[str, dict[str, int]]:
    """Counts for every Lean file under `root`, keyed by relative path."""
    counts: dict[str, dict[str, int]] = {}
    for path in sorted(root.rglob("*.lean")):
        relative = path.relative_to(root)
        if SKIPPED_DIRS.intersection(relative.parts[:-1]) or not path.is_file():
            continue
        counts[relative.as_posix()] = count_source(path.read_text(encoding="utf-8"))
    return counts


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    parser.add_argument("--files", action="store_true", help="list files with a non-zero count")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--check", type=Path, metavar="BASELINE", help="fail if a count rises")
    group.add_argument("--write", type=Path, metavar="BASELINE", help="record the counts")
    args = parser.parse_args(argv)

    files = count_tree(args.root)
    if not files:
        print(f"proof_debt: no Lean file under {args.root}", file=sys.stderr)
        return 2
    totals = {word: sum(c[word] for c in files.values()) for word in WORDS}
    print(f"{len(files)} Lean files: " + ", ".join(f"{w}={totals[w]}" for w in WORDS))
    if args.files:
        for name, c in files.items():
            if any(c.values()):
                print(f"  {name}: " + ", ".join(f"{w}={c[w]}" for w in WORDS if c[w]))

    if args.write:
        args.write.write_text(json.dumps(totals, indent=2) + "\n", encoding="utf-8")
    if args.check:
        baseline = json.loads(args.check.read_text(encoding="utf-8"))
        risen = [w for w in WORDS if totals[w] > baseline[w]]
        for word in risen:
            print(f"proof_debt: {word} rose from {baseline[word]} to {totals[word]}", file=sys.stderr)
        if risen:
            return 1
        if any(totals[w] < baseline[w] for w in WORDS):
            print("proof_debt: counts fell; lower the baseline with --write")
    return 0


if __name__ == "__main__":
    sys.exit(main())

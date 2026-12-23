#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Fail unless a Lean model copy says exactly what the model it copies says.

    python3 scripts/aeneas/check_model_copy.py COPY ORIGINAL

specs/aeneas (Lean v4.36.0, Aeneas library) does not import specs/lean4 (Lean
v4.29.1): the proofs there restate the model definitions they need, for
example specs/aeneas/KcoreProofs/FramesModel.lean for
specs/lean4/RunuxSpec/Frames.lean. The check fails unless:

- the copy holds only comments, blank lines, `namespace` and `end` lines,
  and `def` or `abbrev` declarations. Anything else (an `open`, an
  attribute, an `instance`, an `import`) could change what the copied text
  means, so it is refused;
- every `def` and `abbrev` of the copy is declared in the original, in the
  same namespace, with the same text, whitespace and comments aside;
- the copy declares at least one definition.

A declaration runs from its keyword to the next line that starts in column 0,
so a blank line inside a body does not end the comparison.
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

DECL = re.compile(r"(?:def|abbrev)\s+([^\s:({\[]+)")
NAMESPACE = re.compile(r"namespace\s+(\S+)\s*$")
SECTION = re.compile(r"section(?:\s+\S+)?\s*$")
END = re.compile(r"end(?:\s+(\S+))?\s*$")


def strip_comments(source: str) -> str:
    """`source` without `--` and (nested) `/- -/` comments; newlines and string
    literals are kept as they are."""
    out: list[str] = []
    i, depth, n = 0, 0, len(source)
    while i < n:
        pair = source[i : i + 2]
        if depth:
            if pair == "/-":
                depth, i = depth + 1, i + 2
            elif pair == "-/":
                depth, i = depth - 1, i + 2
            else:
                if source[i] == "\n":
                    out.append("\n")
                i += 1
        elif pair == "/-":
            depth, i = 1, i + 2
        elif pair == "--":
            end = source.find("\n", i)
            i = n if end < 0 else end
        elif source[i] == '"':
            end = i + 1
            while end < n and source[end] != '"':
                end += 2 if source[end] == "\\" else 1
            out.append(source[i : end + 1])
            i = end + 1
        else:
            out.append(source[i])
            i += 1
    return "".join(out)


def blocks(source: str) -> list[tuple[int, str]]:
    """Top-level commands: (line number, text of the command and of its
    indented continuation lines, whitespace collapsed)."""
    found: list[tuple[int, list[str]]] = []
    for number, line in enumerate(strip_comments(source).splitlines(), 1):
        if not line.strip():
            continue
        if line[0].isspace():
            if found:
                found[-1][1].append(line)
            else:
                found.append((number, [line]))
        else:
            found.append((number, [line]))
    return [(number, " ".join(" ".join(lines).split())) for number, lines in found]


def scoped(source: str) -> list[tuple[int, str, str]]:
    """Top-level commands with the namespace they are in: (line, namespace, text)."""
    stack: list[str | None] = []  # a namespace name, or None for a section
    out: list[tuple[int, str, str]] = []
    for number, text in blocks(source):
        ns, end = NAMESPACE.match(text), END.match(text)
        out.append((number, ".".join(n for n in stack if n), text))
        if ns:
            stack.append(ns.group(1))
        elif SECTION.match(text):
            stack.append(None)
        elif end and stack:
            stack.pop()
    return out


def declarations(source: str) -> dict[tuple[str, str], str]:
    """`def` and `abbrev` commands that start in column 0, by (namespace, name)."""
    decls: dict[tuple[str, str], str] = {}
    for _, ns, text in scoped(source):
        m = DECL.match(text)
        if m:
            decls[(ns, m.group(1))] = text
    return decls


def check(copy: str, original: str) -> tuple[list[str], list[str]]:
    """(errors, names of the declarations found identical)."""
    errors: list[str] = []
    orig_decls = declarations(original)
    names: list[str] = []
    for number, ns, text in scoped(copy):
        decl = DECL.match(text)
        if NAMESPACE.match(text) or END.match(text):
            continue
        if not decl:
            errors.append(f"line {number}: only def, abbrev, namespace and end are allowed: {text[:60]}")
            continue
        key = (ns, decl.group(1))
        full = ".".join(p for p in key if p)
        if key not in orig_decls:
            errors.append(f"line {number}: `{full}` is not declared by the model")
        elif orig_decls[key] != text:
            errors.append(f"line {number}: `{full}` differs from the model:\n"
                          f"  copy:  {text}\n  model: {orig_decls[key]}")
        else:
            names.append(decl.group(1))
    if not names and not errors:
        errors.append("no declaration found in the copy")
    return errors, names


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    copy_path, orig_path = Path(argv[1]), Path(argv[2])
    errors, names = check(copy_path.read_text(encoding="utf-8"),
                          orig_path.read_text(encoding="utf-8"))
    if errors:
        print(f"{copy_path} is not a copy of {orig_path}:", file=sys.stderr)
        for e in errors:
            print(e, file=sys.stderr)
        return 1
    print(f"{len(names)} declarations of {copy_path} identical to {orig_path}: {', '.join(names)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))

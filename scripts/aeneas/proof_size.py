#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Size of the refinement proofs of one proof file, function by function.

    python3 scripts/aeneas/proof_size.py [--rev REV] [--group F1,F2,...] [FILE]

FILE defaults to specs/aeneas/KcoreProofs/Bitmap.lean. With --rev, FILE and
the KcoreProofs files it imports are read from git at REV instead of the
working tree, so that two versions are measured the same way.

Unit: a line that holds code. Blank lines, comments and docstrings do not
count. Each declaration that starts in column 0 (theorem, def, structure,
macro, ...) is counted on its own. A theorem `<fn>_refines` is the proof of
function `<fn>`: it is charged with its own lines and with the lines of the
declarations that no other `*_refines` theorem uses, directly or through other
declarations (one `*_refines` theorem calling another, as `reserve` calls
`is_used`, is not followed), in FILE ("+ file") and in the KcoreProofs files
that FILE imports ("+ library"), so that moving a lemma out of FILE does not
hide it. The column "closure" is everything the theorem uses, directly or not,
shared declarations and the other `*_refines` theorems it calls included: it
does not change when a lemma is moved or shared. Declarations that two or more
`*_refines` theorems use are "shared"; those that none uses are listed apart.
`--group is_used,reserve,release` also prints the closure of those functions
together (each declaration counted once).

Name resolution is textual (current namespace, `open` lines), not Lean's: a
local variable that has the name of a declaration counts as a use. The tool
measures; it proves nothing.
"""
import argparse
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
SPEC = "specs/aeneas"
DECL = re.compile(r"(?:@\[[^\]]*\]\s*)*(?:(?:private|protected|noncomputable|partial|unsafe|nonrec)\s+)*"
                  r"(theorem|lemma|def|abbrev|structure|class|inductive|instance|macro|syntax|elab|opaque|axiom)\b"
                  r"\s*(?:\"([^\"\s]+)|([^\s({\[:]+))?")
TOKEN = re.compile(r"[^\W\d][\w'!?.]*")


def read(rel, rev):
    if rev is None:
        return (ROOT / rel).read_text(encoding="utf-8")
    return subprocess.run(["git", "-C", str(ROOT), "show", f"{rev}:{rel}"], check=True,
                          capture_output=True, text=True).stdout


def code_mask(text):
    """For each character: True when it is code (not in a comment or a docstring)."""
    mask = [True] * len(text)
    i, depth, n = 0, 0, len(text)
    while i < n:
        if depth == 0 and text.startswith('"', i):  # string literal: code
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            i = j + 1
        elif text.startswith("/-", i):
            depth += 1
            mask[i] = mask[i + 1] = False
            i += 2
        elif depth and text.startswith("-/", i):
            depth -= 1
            mask[i] = mask[i + 1] = False
            i += 2
        elif depth:
            mask[i] = False
            i += 1
        elif text.startswith("--", i):
            while i < n and text[i] != "\n":
                mask[i] = False
                i += 1
        else:
            i += 1
    return mask


def parse(rel, rev):
    """Declarations of one file: name -> {file, ns, lines, code, opens}."""
    text = read(rel, rev)
    mask = code_mask(text)
    lines, pos = [], 0
    for raw in text.split("\n"):
        code = "".join(c if mask[pos + k] else " " for k, c in enumerate(raw))
        lines.append(code)
        pos += len(raw) + 1
    decls, ns, opens, cur, pending = {}, [], [], None, None
    for code in lines:
        if code[:1].strip():  # a command starts in column 0
            cur = None
            words = code.split()
            if words[0] == "namespace":
                ns.append(words[1])
            elif words[0] == "end" and len(words) > 1 and ns and ns[-1] == words[1]:
                ns.pop()
            elif words[0] == "open":
                body = code.split("open", 1)[1]
                explicit = re.match(r"\s*([\w.]+)\s*\(([^)]*)\)", body)
                if explicit:
                    opens.append((explicit.group(1), set(explicit.group(2).split())))
                else:
                    opens += [(w, None) for w in body.split() if w != "in"]
            m = DECL.match(code)
            if re.fullmatch(r"\s*@\[[^\]]*\]\s*", code):
                pending = code
            elif m:
                name = m.group(2) or m.group(3)
                full = ".".join(ns + [name])
                cur = decls[full] = {"file": rel, "ns": ".".join(ns), "lines": 0,
                                     "code": "", "opens": list(opens), "short": name}
                if pending:
                    cur["lines"] += 1
                pending = None
            else:
                pending = None
        if cur is not None and code.strip():
            cur["lines"] += 1
            cur["code"] += code + "\n"
    imports = re.findall(r"^import\s+(KcoreProofs\.\w+)", text, re.M)
    return decls, imports


def resolve(token, decl, table):
    parts = token.rstrip(".").split(".")
    for k in range(len(parts), 0, -1):  # `foo.mp`, `R.mk`: also try the prefixes
        t = ".".join(parts[:k])
        cands = []
        scope = decl["ns"].split(".") if decl["ns"] else []
        for j in range(len(scope), -1, -1):
            cands.append(".".join(scope[:j] + [t]))
        for o, names in decl["opens"]:
            if names is None or parts[0] in names:
                cands.append(f"{o}.{t}")
        for c in cands:
            if c in table:
                return c
    return None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--rev")
    ap.add_argument("--group", help="comma-separated function names: print their joint closure")
    ap.add_argument("file", nargs="?", default=f"{SPEC}/KcoreProofs/Bitmap.lean")
    args = ap.parse_args()
    main_decls, imports = parse(args.file, args.rev)
    table = dict(main_decls)
    lib_files = []
    for imp in imports:
        rel = f"{SPEC}/{imp.replace('.', '/')}.lean"
        lib, _ = parse(rel, args.rev)
        table.update(lib)
        lib_files.append(rel)
    uses = {}
    for name, d in table.items():
        refs = {resolve(t, d, table) for t in TOKEN.findall(d["code"])}
        uses[name] = {r for r in refs if r and r != name}
    roots = [n for n in main_decls if main_decls[n]["short"].endswith("_refines")]
    users = {n: set() for n in table}
    for root in roots:
        seen, todo = set(), list(uses[root])
        while todo:
            n = todo.pop()
            if n in seen or n in roots:
                continue
            seen.add(n)
            users[n].add(root)
            todo += uses[n]
    short = lambda n: table[n]["short"]
    size = lambda names: sum(table[n]["lines"] for n in names)
    names = lambda ns: ", ".join(f"{short(n)} ({table[n]['lines']})" for n in ns) or "none"
    in_file = lambda n: table[n]["file"] == args.file
    where = f"at {args.rev}" if args.rev else "working tree"
    print(f"{args.file} ({where}); library: "
          + (", ".join(f"{rel} ({size([n for n in table if table[n]['file'] == rel])})"
                       for rel in lib_files) or "none"))
    def closure(root):
        seen, todo = {root}, list(uses[root])
        while todo:
            n = todo.pop()
            if n not in seen:
                seen.add(n)
                todo += uses[n]
        return seen

    print(f"{'function':<12}{'theorem':>8}{'+ file':>8}{'+ library':>10}{'= total':>9}{'closure':>9}"
          "  declarations used by this theorem only")
    for root in roots:
        mine = [n for n in table if users[n] == {root}]
        f_only = [n for n in mine if in_file(n)]
        l_only = [n for n in mine if not in_file(n)]
        own = table[root]["lines"]
        fn = short(root)[: -len("_refines")]
        print(f"{fn:<12}{own:>8}{size(f_only):>8}{size(l_only):>10}"
              f"{own + size(f_only) + size(l_only):>9}{size(closure(root)):>9}  {names(mine)}")
    shared = [n for n in table if len(users[n]) >= 2]
    print(f"shared by two or more of these theorems: {size(shared)} "
          f"(file {size([n for n in shared if in_file(n)])}): {names(shared)}")
    used = [n for n in table if users[n] or n in roots]
    print(f"everything these theorems use, themselves included: {size(used)} "
          f"(file {size([n for n in used if in_file(n)])})")
    if args.group:
        wanted = args.group.split(",")
        chosen = [r for r in roots if short(r)[: -len("_refines")] in wanted]
        missing = sorted(set(wanted) - {short(r)[: -len("_refines")] for r in chosen})
        if missing:
            print(f"no *_refines theorem for: {', '.join(missing)}", file=sys.stderr)
            return 2
        joint = set().union(*(closure(r) for r in chosen))
        print(f"closure of {args.group} together: {size(joint)} "
              f"(file {size([n for n in joint if in_file(n)])})")
    unused = [n for n in table if not users[n] and n not in roots]
    print(f"used by none of them, file: {size([n for n in unused if in_file(n)])}: "
          f"{names([n for n in unused if in_file(n)])}")
    print(f"used by none of them, library: {size([n for n in unused if not in_file(n)])}: "
          f"{names([n for n in unused if not in_file(n)])}")
    return 0


sys.exit(main())

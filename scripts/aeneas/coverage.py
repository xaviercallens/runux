#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""How much of the kernel's code is linked to a proof, by level.

Levels (a function counts at the highest level it reaches):
  N0  nothing
  N2  translated by Aeneas (scripts/aeneas/translate_kcore.sh) and named in a
      proof file that `lake build` compiles (a module of a `lean_lib` of
      specs/aeneas/lakefile.lean; a file outside them never counts)
  N3  a refinement theorem links the translated function to the Lean model, and
      Lean says so: the verdict comes from specs/aeneas/KcoreAudit.lean, run on
      the elaborated theorems by scripts/aeneas/audit.py, never from the text of
      the proof files.

The N3 rules, checked by KcoreAudit.lean on the statement Lean elaborated (so a
hypothesis added by `variable … include` is seen):
  1. the theorem is named `<fn>_refines` and its proof uses only propext,
     Classical.choice and Quot.sound;
  2. it is `f args ⦃ r => post ⦄` (Aeneas specification form) or one of the
     statements `Initial`, `Observes`, `Refines` of KcoreProofs/Refinement.lean,
     as the whole statement; `f` is a function of the translation (Kcore.lean,
     KcoreInt8.lean) whose last name component is `<fn>`, not a loop that Aeneas
     generated, and that has a state (`self`, or builds a translated type);
  3. the relation `R` has two certificates, theorems of the proof modules:
     `Functional (R ps)` for all its parameters (a concrete state represents at
     most one model state) and `Distinguishes (R ts)` for one instance (two
     states represent two different model states). `True`, `s = s ∧ n = n` and
     any relation that ignores the model state fail the first or the second;
  4. a method has a hypothesis `R ps self a` with `a` a bound variable; the
     postcondition mentions `a`, constrains the result, and relates the new
     state by the same `R`; a constructor relates its result by `R`;
  5. the model step uses a definition of the model package (RunuxSpec);
  6. nothing is trivial: `simp` (and `tauto`) do not prove the postcondition or
     the result relation without hypotheses, and `contradiction`, `simp_all`,
     `omega`, `decide` do not prove `False` from the hypotheses.

These rules refuse the fakes of specs/aeneas/tests/N3Fixtures.lean, but they
are necessary, not sufficient: scripts/aeneas/mutation_test.py is the semantic
check, and a reader still has to agree that the model says the right thing.

A credited theorem counts for one Rust function: the `fn <fn>` of
crates/kcore/src/<module>.rs inside `impl … <Type>` when the Lean name is
`kcore.<module>.<Type>.….<fn>`, or the free function when it is
`kcore.<module>.<fn>`. Counting unit: `fn` items of the listed crates, tests
excluded by a crude rule (anything after the first `#[cfg(test)]` of a file is
ignored). The result is a count of functions, not of lines or of risk; the
`critical` set is a human choice written in CRITICAL below. Percentages are
rounded down, and the N3 fractions are printed as well.

    python3 scripts/aeneas/coverage.py                  # runs the audit (lake build first)
    python3 scripts/aeneas/coverage.py --audit target/aeneas/audit.json --explain
    python3 scripts/aeneas/coverage.py --strict --check scripts/aeneas/n3_baseline.json
    python3 scripts/aeneas/coverage.py --write-baseline scripts/aeneas/n3_baseline.json
"""
from __future__ import annotations

import argparse
import json
import pathlib
import re
import sys
from dataclasses import dataclass

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
import audit  # noqa: E402

CRITICAL = {"bitmap", "heap", "cow", "usermem", "elf", "linux", "signal", "ticket",
            "ramfs", "seccomp", "udp", "queue", "timer", "workq", "smp", "funnel"}
# An `impl` header, a `fn` item (the counting unit), or a brace, in source order.
TOKEN = re.compile(r"(?P<impl>^[ \t]*(?:unsafe\s+)?impl\b[^{;]*)"
                   r"|(?P<fn>^[ \t]*(?:pub(?:\([a-z]+\))?\s+)?(?:const\s+)?(?:unsafe\s+)?fn\s+(?P<name>\w+))"
                   r"|(?P<open>\{)|(?P<close>\})", re.M)


# ----------------------------------------------------------------------------
# The Rust functions

@dataclass(frozen=True)
class RustFn:
    module: str
    type: str | None  # the type of the enclosing `impl` block, None for a free function
    name: str

    @property
    def key(self) -> str:
        return "::".join(x for x in (self.module, self.type, self.name) if x)


def strip_rust(text: str) -> str:
    """`text` with comments removed and string and character literals emptied (lines kept)."""
    out, i, n = [], 0, len(text)
    while i < n:
        if text.startswith("//", i):
            j = text.find("\n", i)
            i = n if j < 0 else j
        elif text.startswith("/*", i):
            j = text.find("*/", i + 2)
            j = n if j < 0 else j + 2
            out.append("\n" * text.count("\n", i, j))
            i = j
        elif text[i] == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            out.append('""' + "\n" * text.count("\n", i, j))
            i = j + 1
        elif text[i] == "'" and (lit := re.match(r"'(?:\\.|[^\\'])'", text[i:i + 4])):
            out.append("' '")
            i += len(lit.group(0))
        else:
            out.append(text[i])
            i += 1
    return "".join(out)


def impl_type(header: str) -> str | None:
    """The type that an `impl` header (what follows the word `impl`) is for."""
    h = header.strip()
    if h.startswith("<"):  # the generic parameters
        depth = 0
        for k, c in enumerate(h):
            depth += {"<": 1, ">": -1}.get(c, 0)
            if depth == 0:
                h = h[k + 1:].strip()
                break
    if re.search(r"\bfor\b", h):
        h = re.split(r"\bfor\b", h, maxsplit=1)[1].strip()
    m = re.match(r"(?:[\w]+::)*(\w+)", h)
    return m.group(1) if m else None


def functions(path: pathlib.Path) -> list[tuple[str | None, str]]:
    """(type of the enclosing `impl`, name) of each `fn` of a Rust file, tests excluded."""
    text = path.read_text(encoding="utf-8", errors="replace")
    cut = text.find("#[cfg(test)]")
    if cut >= 0:
        text = text[:cut]
    text = strip_rust(text)
    out: list[tuple[str | None, str]] = []
    depth, stack, pending = 0, [], None  # stack: (depth of the impl block, type)
    for m in TOKEN.finditer(text):
        if m.group("impl") is not None:
            pending = impl_type(m.group("impl")[m.group("impl").index("impl") + 4:])
        elif m.group("fn") is not None:
            out.append((stack[-1][1] if stack else None, m.group("name")))
        elif m.group("open"):
            depth += 1
            if pending is not None:
                stack.append((depth, pending))
                pending = None
        elif m.group("close"):
            if stack and stack[-1][0] == depth:
                stack.pop()
            depth -= 1
    return out


def rust_functions(root: pathlib.Path) -> list[RustFn]:
    return [RustFn(p.stem, ty, name) for p in sorted((root / "crates/kcore/src").glob("*.rs"))
            for ty, name in functions(p)]


def lean_target(function: str) -> tuple[str, str | None, str]:
    """(module, type, function) of the Rust function that a Lean name stands for:
    `kcore.linux.Pipe.impl.len` is `len` of `impl … Pipe` in linux.rs."""
    parts = function.split(".")
    return parts[1], (parts[2] if len(parts) > 3 else None), parts[-1]


# ----------------------------------------------------------------------------
# The report

def pct(k: int, n: int) -> str:  # rounded down to 0.1 %, never up (exact integer division)
    return f"{k * 1000 // n / 10:.1f}%" if n else "n/a"


@dataclass
class Verdict:
    theorem: str
    module: str  # the Lean module of the theorem
    line: int
    function: str  # the Lean function, "" when the check stopped before
    reason: str  # "" = credited

    @property
    def ok(self) -> bool:
        return not self.reason


def report(root: pathlib.Path, result: dict) -> tuple[list[tuple[RustFn, str]], list[Verdict], dict]:
    """The level of every Rust function, and the verdict on every `*_refines` theorem."""
    translated = set(re.findall(r"kcore::(\w+)::(?:\w+::)?(\w+)\n?",
                                (root / "scripts/aeneas/translate_kcore.sh").read_text()))
    proof_text = "".join(p.read_text(encoding="utf-8", errors="replace") for p in audit.proof_files(root))
    fns = rust_functions(root)
    by_target = {(f.module, f.type, f.name) for f in fns}
    verdicts = []
    for r in result["refines"]:
        v = Verdict(r["theorem"], r["module"], r["line"], r.get("function", ""), r["reason"])
        if v.ok:
            mod, ty, fn = lean_target(v.function)
            where = f"`fn {fn}`" + (f" in `impl … {ty}`" if ty else " (free function)")
            if (mod, ty, fn) not in by_target:
                v.reason = f"no {where} in crates/kcore/src/{mod}.rs (tests excluded)"
            elif (mod, fn) not in translated:
                v.reason = f"`kcore::{mod}::…::{fn}` is not translated by translate_kcore.sh"
        verdicts.append(v)
    refines = {lean_target(v.function) for v in verdicts if v.ok}
    rows = []
    for f in fns:
        if (f.module, f.name) in translated and re.search(rf"\b{f.name}\b", proof_text):
            lvl = "N3" if (f.module, f.type, f.name) in refines else "N2"
        else:
            lvl = "N0"
        rows.append((f, lvl))
    kernel_dir = root / "kernel/x86_64/src"
    kernel_fns = sum(len(functions(p)) for p in kernel_dir.rglob("*.rs")) if kernel_dir.exists() else 0

    def share(sel: list[tuple[RustFn, str]]) -> tuple[int, dict[str, int]]:
        return len(sel), {l: sum(1 for _, lv in sel if lv == l) for l in ("N0", "N2", "N3")}

    crit = [r for r in rows if r[0].module in CRITICAL]
    out = {"kcore_all": share(rows), "kcore_critical": share(crit), "kernel_crate_fns_N0": kernel_fns}
    return rows, verdicts, out


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--root", type=pathlib.Path, default=ROOT, help="repository root (for tests)")
    ap.add_argument("--audit", type=pathlib.Path, metavar="JSON",
                    help="verdicts written by audit.py (default: run the audit, lake build first)")
    ap.add_argument("--explain", action="store_true", help="one line per *_refines theorem")
    ap.add_argument("--strict", action="store_true",
                    help="fail when a theorem named *_refines is not credited")
    ap.add_argument("--quiet", action="store_true", help="print only the summary lines")
    g = ap.add_mutually_exclusive_group()
    g.add_argument("--check", type=pathlib.Path, metavar="BASELINE",
                   help="fail unless the set of N3 functions is exactly the baseline's")
    g.add_argument("--write-baseline", type=pathlib.Path, metavar="BASELINE")
    args = ap.parse_args(argv)

    try:
        result = audit.load_or_run(args.root, args.audit, build=True)
    except (audit.AuditError, OSError, ValueError) as e:
        print(f"coverage: {e}", file=sys.stderr)
        return 2
    rows, verdicts, out = report(args.root, result)
    t, c = out["kcore_critical"]
    if not args.quiet:
        print(json.dumps(out, indent=1))
    n3_all = sorted(f.key for f, lvl in rows if lvl == "N3")
    print("N3:", n3_all)
    n3, n2 = c["N3"], c["N2"] + c["N3"]
    print(f"critical kcore functions: {t}; N2 or better {pct(n2, t)}; "
          f"N3 (refinement) {n3}/{t} ({pct(n3, t)}, rounded down)")
    t_all = out["kcore_all"][0] + out["kernel_crate_fns_N0"]
    n3_kcore = out["kcore_all"][1]["N3"]
    print(f"all functions (kcore + kernel crate): {t_all}; "
          f"N3 share {n3_kcore}/{t_all} ({pct(n3_kcore, t_all)}, rounded down)")
    rejected = [v for v in verdicts if not v.ok]
    print(f"refinement theorems: {len(verdicts) - len(rejected)} accepted, {len(rejected)} rejected")
    if args.explain:
        for v in verdicts:
            print(f"  {'ACCEPT' if v.ok else 'REJECT'} {v.theorem} ({v.module}:{v.line})"
                  + (f": {v.reason}" if v.reason else f" -> {v.function}"))
    for v in rejected:
        print(f"rejected: {v.theorem} ({v.module}:{v.line}): {v.reason}", file=sys.stderr)

    status = 0
    if args.strict and rejected:
        print("coverage: a theorem named *_refines is not credited (fix the statement or rename "
              "the theorem)", file=sys.stderr)
        status = 1
    if args.write_baseline:
        args.write_baseline.write_text(json.dumps({"n3": n3_all}, indent=2) + "\n", encoding="utf-8")
        print(f"wrote {args.write_baseline}")
    if args.check:
        want = json.loads(args.check.read_text(encoding="utf-8"))["n3"]
        lost, gained = sorted(set(want) - set(n3_all)), sorted(set(n3_all) - set(want))
        if lost:
            print(f"coverage: N3 lost for {lost} (baseline {args.check.name})", file=sys.stderr)
        if gained:
            print(f"coverage: N3 gained for {gained}: record it with --write-baseline "
                  f"{args.check.name} (and add a mutant of each to mutation_test.py)", file=sys.stderr)
        if lost or gained:
            status = 1
    return status


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""How much of the kernel's code is linked to a proof, by level.

Levels (a function counts at the highest level it reaches):
  N0  nothing
  N2  translated by Aeneas and named by a theorem (panic-free and/or functional
      statement about the Rust function itself)
  N3  a refinement theorem links the translated function to a Lean model. The
      theorem is named `<fn>_refines` (column 0), sits in a proof file under
      specs/aeneas whose first `namespace` is `kcore.<module>...`, and has the
      required shape (below). It counts for the function `<fn>` of `<module>.rs`
      only (so `new_refines` in the bitmap proofs does not credit the three
      `fn new` of linux.rs). Inside one module the match is by function name;
      bitmap.rs has a single type, so it is exact there.

The shape is read from the theorem statement, not from its name. A `*_refines`
theorem is credited only when all of these hold (the checks are textual, on the
statement with comments removed; see check_wp and check_generic):

  1. the statement is `f args ⦃ r => post ⦄` (the Aeneas specification form) and
     `f` is the translated function itself, a `def` of specs/aeneas/Kcore.lean
     named `kcore.<module>[.<Type>].<fn>`; or it is one of the generic
     statements of KcoreProofs/Refinement.lean (`Initial`, `Observes`,
     `Refines`) applied to that function;
  2. a relation `R` is used: a hypothesis `R c a` whose first argument is the
     state `c` passed to `f` (a method that takes `self`), or `R` applied to the
     result (a constructor). `R` is a `structure` or `def` with value `Prop`
     whose definition mentions both of its explicit parameters and is not `True`;
  3. the postcondition mentions the result `r` and, for a method that returns the
     new state (`Result (T × State)` in Kcore.lean), also the post-state: `r.1`
     and `r.2`, with `R` applied to `r.2`; it mentions the model state `a`;
  4. no `sorry`, `admit`, `native_decide` or `bv_decide` in the theorem, and the
     postcondition is not `True` and not `x = x`.

A theorem named `*_refines` that fails these checks does not count and is
listed on stderr with the reason; `--strict` turns that into an error. These
checks are necessary, not sufficient (a relation can still be too weak in a way
no syntax test sees): scripts/aeneas/mutation_test.py is the semantic check.

Counting unit: `fn` items in the listed crates (tests excluded by a crude rule:
anything after the first `#[cfg(test)]` in a file is ignored). The result is a
count of functions, not of lines or of risk; the `critical` set is a human choice
written in CRITICAL below, and the report prints both numbers. Percentages are
rounded down, and the N3 fractions are printed as well.

    python3 scripts/aeneas/coverage.py                  # the report
    python3 scripts/aeneas/coverage.py --explain        # one line per *_refines theorem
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
sys.path.insert(0, str(ROOT / "scripts"))
from proof_debt import strip_comments  # noqa: E402  (comments and string literals blanked)

CRITICAL = {"bitmap", "heap", "cow", "usermem", "elf", "linux", "signal", "ticket",
            "ramfs", "seccomp", "udp", "queue", "timer", "workq", "smp", "funnel"}
FN = re.compile(r"^\s*(?:pub(?:\([a-z]+\))?\s+)?(?:const\s+)?(?:unsafe\s+)?fn\s+(\w+)", re.M)
SKIPPED_PROOF_FILES = ("Kcore.lean", "KcoreInt8.lean", "lakefile.lean")

# ----------------------------------------------------------------------------
# Lean text helpers (balanced brackets, atoms, declarations)

CLOSERS = {"(": ")", "[": "]", "{": "}", "⟨": "⟩", "⦃": "⦄"}
CLOSING = set(CLOSERS.values())
IDENT_ATOM = re.compile(r"@?[\w'.!?·]+")


def find0(s: str, token: str, start: int = 0) -> int:
    """Index of `token` in `s` outside any bracket, or -1."""
    depth = 0
    for i in range(start, len(s)):
        if depth == 0 and s.startswith(token, i):
            return i
        if s[i] in CLOSERS:
            depth += 1
        elif s[i] in CLOSING and depth:
            depth -= 1
    return -1


def find_colon(s: str) -> int:
    """Index of the `:` that ends the binders (not `:=` or `::`), or -1."""
    depth = 0
    for i, c in enumerate(s):
        if c in CLOSERS:
            depth += 1
        elif c in CLOSING and depth:
            depth -= 1
        elif c == ":" and depth == 0:
            nxt = s[i + 1] if i + 1 < len(s) else ""
            prev = s[i - 1] if i else ""
            if nxt not in "=:" and prev != ":":
                return i
    return -1


def match_close(s: str, i: int) -> int:
    """Index of the bracket that closes the one at `s[i]`, or -1."""
    depth = 0
    for j in range(i, len(s)):
        if s[j] in CLOSERS:
            depth += 1
        elif s[j] in CLOSING:
            depth -= 1
            if depth == 0:
                return j
    return -1


def unwrap(s: str) -> str:
    """Remove the parentheses that wrap all of `s`, repeatedly."""
    s = s.strip()
    while s.startswith("(") and match_close(s, 0) == len(s) - 1:
        s = s[1:-1].strip()
    return s


def atoms(s: str, limit: int | None = None) -> list[str]:
    """Split `s` into application arguments: names (with projections) and bracket groups."""
    out: list[str] = []
    i, n = 0, len(s)
    while i < n and (limit is None or len(out) < limit):
        if s[i].isspace():
            i += 1
            continue
        if s[i] in CLOSERS:
            j = match_close(s, i)
            if j < 0:
                break
            j += 1
            tail = re.match(r"\.[\w'!?]+(?:\.[\w'!?]+)*", s[j:])  # `(f x).1`
            if tail:
                j += tail.end()
        else:
            m = IDENT_ATOM.match(s, i)
            if not m:
                break
            j = m.end()
        out.append(s[i:j])
        i = j
    return out


def has_word(text: str, name: str) -> bool:
    """`name` occurs in `text` as a whole name (`r` in `r.1`, not in `xr` or `m.r`)."""
    return re.search(rf"(?<![\w.'])(?:{re.escape(name)})(?![\w'])", text) is not None


def has_true(text: str) -> bool:
    return re.search(r"(?<![\w'])True(?![\w'])", text) is not None


COMMAND = re.compile(
    r"^(?:@\[|(?:private|protected|noncomputable|unsafe|partial|nonrec)\b|"
    r"(?:theorem|lemma|def|abbrev|structure|inductive|class|instance|example|axiom|opaque|"
    r"namespace|end|section|open|variable|universe|set_option|attribute|macro|macro_rules|"
    r"syntax|notation|infix|infixl|infixr|prefix|postfix|elab|import|initialize|mutual|"
    r"deriving|export|local|scoped|run_cmd|#\w+)\b)", re.M)
DECL_HEAD = re.compile(
    r"(?:@\[[^\]]*\]\s*)?(?:(?:private|protected|noncomputable|unsafe|partial|nonrec)\s+)*"
    r"(theorem|lemma|def|abbrev|structure|inductive|class|instance|example|axiom|opaque)\b\s*"
    r"([^\s:({\[⟨]*)")


@dataclass
class Decl:
    kind: str
    name: str
    text: str  # the whole command, comments removed
    sig: str   # what follows the name


def declarations(text: str) -> list[Decl]:
    """The commands of a Lean file (comments already removed), one per top-level declaration."""
    starts = [m.start() for m in COMMAND.finditer(text)] + [len(text)]
    out = []
    for a, b in zip(starts, starts[1:]):
        chunk = text[a:b]
        m = DECL_HEAD.match(chunk)
        if m and (m.group(2) or m.group(1) in ("example", "instance")):
            out.append(Decl(m.group(1), m.group(2), chunk, chunk[m.end():]))
    return out


@dataclass
class Signature:
    binders: list[tuple[str, list[str], str]]  # (bracket, names, type)
    type: str                                  # after the colon that ends the binders
    body: str                                  # after `:=` (or `where`)


def parse_binders(text: str) -> list[tuple[str, list[str], str]]:
    out = []
    i, n = 0, len(text)
    while i < n:
        c = text[i]
        if c in "({[⦃":
            j = match_close(text, i)
            if j < 0:
                break
            inner = text[i + 1:j]
            k = find_colon(inner)
            names, ty = (inner[:k], inner[k + 1:]) if k >= 0 else (inner, "")
            out.append((c, names.split(), ty.strip()))
            i = j + 1
        else:
            i += 1
    return out


def signature(sig: str) -> Signature:
    assign = find0(sig, ":=")
    where = re.search(r"\bwhere\b", sig)
    ends = [k for k in (assign, where.start() if where else -1) if k >= 0]
    end = min(ends) if ends else len(sig)
    header, body = sig[:end], sig[end:]
    body = body[2:] if body.startswith(":=") else body[5:] if body.startswith("where") else body
    k = find_colon(header)
    if k < 0:
        return Signature(parse_binders(header), "", body)
    return Signature(parse_binders(header[:k]), header[k + 1:].strip(), body)


# ----------------------------------------------------------------------------
# Relations (`structure R ... : Prop`) and the translated functions (Kcore.lean)

def parse_relations(texts: list[str]) -> dict[str, list[str]]:
    """Prop-valued `structure`/`def` of the proof files: short name -> problems (empty = usable)."""
    rels: dict[str, list[str]] = {}
    for text in texts:
        for d in declarations(strip_comments(text)):
            if d.kind not in ("structure", "def", "abbrev"):
                continue
            sg = signature(d.sig)
            if sg.type != "Prop":
                continue
            params = [n for br, names, _ in sg.binders if br == "(" for n in names]
            problems = []
            if len(params) < 2:
                problems.append("fewer than two explicit parameters")
            if not sg.body.strip():
                problems.append("no field or body")
            if has_true(sg.body):
                problems.append("mentions True")
            problems += [f"does not mention `{p}`" for p in params if not has_word(sg.body, p)]
            rels.setdefault(d.name.split(".")[-1], []).extend(problems)
    return rels


@dataclass
class KDef:
    """A translated function of Kcore.lean."""
    explicit: list[str]  # names of the explicit parameters, in call order
    kind: str            # "mut" (returns the new state), "obs" (`&self`), "init" (builds a state), "pure"
    self_index: int | None
    has_result: bool     # a `mut` function that also returns a value (`Result (T × State)`)


def parse_kcore(text: str) -> dict[str, KDef]:
    """Name as the proofs write it (`kcore.<module>...`) -> shape of the translated function."""
    decls = declarations(strip_comments(text))
    structs = {d.name for d in decls if d.kind in ("structure", "inductive")}
    defs: dict[str, KDef] = {}
    for d in decls:
        if d.kind != "def":
            continue
        sg = signature(d.sig)
        explicit = [(n, ty) for br, names, ty in sg.binders if br == "(" for n in names]
        self_index = next((i for i, (n, _) in enumerate(explicit) if n == "self"), None)
        kind, has_result = "pure", False
        if re.match(r"Result\b", sg.type):
            inner = unwrap(sg.type[len("Result"):])
            if self_index is not None:
                state = explicit[self_index][1].split()[0].lstrip("(")
                kind = "mut" if has_word(inner, state) else "obs"
                has_result = kind == "mut" and find0(inner, "×") >= 0
            elif any(has_word(inner, s) for s in structs):
                kind = "init"
        defs[f"kcore.{d.name}"] = KDef([n for n, _ in explicit], kind, self_index, has_result)
    return defs


# ----------------------------------------------------------------------------
# The shape checks

FORBIDDEN = re.compile(r"(?<![\w'])(sorry|sorryAx|admit|native_decide|bv_decide|axiom)(?![\w'])")


def rel_apps(text: str, rels: dict[str, list[str]]) -> list[tuple[str, str, str]]:
    """Applications `R c a` of a known relation in `text`: (name, c, a)."""
    out = []
    for m in re.finditer(r"(?<![\w.'])(@?)((?:kcore\.[\w.]*\.)?[\w']+)(?![\w'.])", text):
        name = m.group(2).split(".")[-1]
        if name not in rels:
            continue
        need = 3 if m.group(1) else 2  # `@R W b m` also passes the implicit argument
        args = atoms(text[m.end():], need)
        if len(args) == need:
            out.append((name, args[-2], args[-1]))
    return out


def trivial_post(post: str) -> str | None:
    if has_true(post):
        return "the postcondition mentions True"
    same = re.search(r"(?<![\w.'])([\w.']+)\s*=\s*\1(?![\w.'(])", post)
    if same:
        return f"the postcondition contains `{same.group(1)} = {same.group(1)}`"
    return None


def pattern_names(pat: str) -> tuple[list[str], bool]:
    names = [n for n in re.findall(r"[A-Za-z_][\w']*", pat) if n != "_"]
    return names, pat.strip()[:1] in ("(", "⟨")


def check_wp(sg: Signature, mod: str, fn: str, kdefs: dict[str, KDef],
             rels: dict[str, list[str]]) -> str | None:
    """None when the statement `f args ⦃ r => post ⦄` has the required shape, else why not."""
    ty = unwrap(sg.type)
    p = find0(ty, "⦃")
    if p < 0 or match_close(ty, p) != len(ty) - 1:
        return "the statement is not of the form `f args ⦃ r => post ⦄`"
    call, inner = unwrap(ty[:p]), ty[p + 1:-1]
    arrow = find0(inner, "=>")
    if arrow < 0:
        return "no `=>` inside ⦃ ⦄"
    pat, post = inner[:arrow].strip(), inner[arrow + 2:].strip()
    parts = atoms(call)
    if not parts:
        return "no function call before ⦃"
    head, args = parts[0], parts[1:]
    if not re.fullmatch(rf"kcore\.{re.escape(mod)}\.(?:[\w']+\.)?{re.escape(fn)}", head):
        return f"the statement is not about `kcore.{mod}.….{fn}` (it calls `{head}`)"
    kd = kdefs.get(head)
    if kd is None:
        return f"`{head}` is not a translated function of Kcore.lean"
    if kd.kind == "pure":
        return "the function has no state (no `self`, no state returned): nothing to relate by R"
    names, tuple_pat = pattern_names(pat)
    if not names:
        return "the result of ⦃ _ => … ⦄ is not named"
    why = trivial_post(post)
    if why:
        return why
    if not any(has_word(post, n) for n in names):
        return f"the postcondition does not mention the result `{pat}`"
    if kd.kind == "init":
        apps = [x for x in rel_apps(post, rels) if any(has_word(x[1], n) for n in names)]
        if not apps:
            return "the postcondition does not apply a relation R to the result state"
        return None if any(not rels[r] for r, _, _ in apps) else trivial(apps[0][0], rels)
    # A method: a hypothesis `R self a` ties the state `c` passed to `f` to a model state `a`.
    if kd.self_index is None or kd.self_index >= len(args):
        return "the call does not pass the state (`self`)"
    state = unwrap(args[kd.self_index])
    hyps = [(name, a) for br, _, ty_h in sg.binders if br == "(" for name, c, a in rel_apps(ty_h, rels)
            if unwrap(c) == state]
    if not hyps:
        return f"no hypothesis `R {state} a` (a relation between the state and a model state)"
    rel, a = next(((r, a) for r, a in hyps if not rels[r]), hyps[0])
    if rels[rel]:
        return trivial(rel, rels)
    if not re.fullmatch(r"[\w']+", a):
        return f"the model state `{a}` of the hypothesis is not a variable"
    if not has_word(post, a):
        return f"the postcondition does not mention the model state `{a}`"
    if kd.kind == "obs":
        return None
    # `mut`: the post-state, and the result when the function returns one.
    if tuple_pat:
        if len(names) < 2:
            return "the pattern names fewer than two components"
        res, st = [names[0]], [names[1]]
    else:
        n = names[0]
        res = [f"{n}.1", f"{n}.fst"] if kd.has_result else []
        st = [f"{n}.2", f"{n}.snd"] if kd.has_result else [n]
    if kd.has_result and not any(has_word(post, w) for w in res):
        return f"the postcondition does not mention the result ({res[0]})"
    if not any(has_word(post, w) for w in st):
        return f"the postcondition does not mention the post-state ({st[0]})"
    on_state = [x for x in rel_apps(post, rels) if any(has_word(x[1], w) for w in st)]
    if not on_state:
        return f"the postcondition does not apply a relation R to the post-state ({st[0]})"
    return None if any(not rels[r] for r, _, _ in on_state) else trivial(on_state[0][0], rels)


def trivial(rel: str, rels: dict[str, list[str]]) -> str:
    return f"relation `{rel}` is trivial: " + "; ".join(rels[rel])


GENERIC_ARITY = {"Initial": 3, "Observes": 4, "Refines": 5}
GENERIC_F = {"Initial": 1, "Observes": 2, "Refines": 3}  # position of the function in the arguments


def check_generic(sg: Signature, mod: str, fn: str, kdefs: dict[str, KDef],
                  rels: dict[str, list[str]]) -> str | None:
    """None when the statement is `Initial|Observes|Refines R … f …` on the function, else why not."""
    ty = unwrap(sg.type)
    if ty.startswith("∀"):
        k = find0(ty, ",")
        ty = ty[k + 1:].strip() if k >= 0 else ty
    m = re.match(r"(?:kcore\.refinement\.)?(Initial|Observes|Refines)\b", ty)
    if not m:
        return "the statement is neither `f args ⦃ r => post ⦄` nor `Initial`, `Observes` or `Refines`"
    shape = m.group(1)
    parts = atoms(ty[m.end():], GENERIC_ARITY[shape])
    if len(parts) != GENERIC_ARITY[shape]:
        return f"`{shape}` needs {GENERIC_ARITY[shape]} arguments"
    rel = re.match(r"[\w']+", unwrap(parts[0]).lstrip("@"))
    name = rel.group(0) if rel else ""
    if name not in rels:
        return f"`{parts[0]}` is not a relation declared in the proof files"
    if rels[name]:
        return trivial(name, rels)
    call = re.search(rf"kcore\.{re.escape(mod)}\.(?:[\w']+\.)?{re.escape(fn)}(?![\w'])",
                     parts[GENERIC_F[shape]])
    if not call or call.group(0) not in kdefs:
        return f"the statement is not about the translated `kcore.{mod}.….{fn}`"
    if kdefs[call.group(0)].kind == "pure":
        return "the function has no state: nothing to relate by R"
    for q in parts[1:GENERIC_F[shape]]:  # the relations on the result
        if has_true(q) or not ("·" in q or re.match(r"\(?fun\b", q)):
            return f"the result relation `{q}` is trivial or unreadable (write `·` or `fun`)"
    return None


@dataclass
class Verdict:
    theorem: str
    file: str
    module: str
    function: str
    reason: str = ""  # empty = credited

    @property
    def ok(self) -> bool:
        return not self.reason


def check_theorem(d: Decl, mod: str, kdefs: dict[str, KDef], rels: dict[str, list[str]]) -> str:
    """Why the theorem `d`, named `<fn>_refines`, does not count; "" when it does."""
    fn = d.name.split(".")[-1][: -len("_refines")]
    bad = FORBIDDEN.search(d.text)
    if bad:
        return f"the theorem uses `{bad.group(1)}`"
    sg = signature(d.sig)
    if not sg.body.strip():
        return "no proof (`:=`) after the statement"
    wp = find0(unwrap(sg.type), "⦃") >= 0
    return (check_wp if wp else check_generic)(sg, mod, fn, kdefs, rels) or ""


def verdicts_of(path: str, text: str, kdefs: dict[str, KDef],
                rels: dict[str, list[str]]) -> list[Verdict]:
    """A verdict for each column-0 `theorem <fn>_refines` of a proof file."""
    text = strip_comments(text)
    ns = re.search(r"^namespace\s+(\S+)", text, re.M)  # as check_axioms.sh does
    namespace = ns.group(1) if ns else ""
    modm = re.match(r"kcore\.(\w+)", namespace)
    out = []
    for d in declarations(text):
        if d.kind != "theorem" or not d.text.startswith("theorem") \
                or not re.fullmatch(r"[\w'.]+_refines", d.name):
            continue
        fn = d.name.split(".")[-1][: -len("_refines")]
        if not modm:
            out.append(Verdict(d.name, path, "", fn, "the file's first namespace is not `kcore.<module>`"))
        else:
            out.append(Verdict(f"{namespace}.{d.name}", path, modm.group(1), fn,
                               check_theorem(d, modm.group(1), kdefs, rels)))
    return out


def proof_files(root: pathlib.Path) -> list[pathlib.Path]:
    return sorted(p for p in (root / "specs/aeneas").rglob("*.lean")
                  if p.name not in SKIPPED_PROOF_FILES and ".lake" not in p.parts)


def analyse(root: pathlib.Path) -> list[Verdict]:
    """A verdict for every `*_refines` theorem of the proof files under `root`."""
    kcore_lean = root / "specs/aeneas/Kcore.lean"
    kdefs = parse_kcore(kcore_lean.read_text(encoding="utf-8")) if kcore_lean.exists() else {}
    texts = {p: p.read_text(encoding="utf-8", errors="replace") for p in proof_files(root)}
    rels = parse_relations(list(texts.values()))
    return [v for p, text in texts.items()
            for v in verdicts_of(p.relative_to(root).as_posix(), text, kdefs, rels)]


# ----------------------------------------------------------------------------
# The report

def functions(path: pathlib.Path) -> list[str]:
    text = path.read_text(encoding="utf-8", errors="replace")
    cut = text.find("#[cfg(test)]")
    if cut >= 0:
        text = text[:cut]
    return FN.findall(text)


def pct(k: int, n: int) -> str:  # rounded down to 0.1 %, never up (exact integer division)
    return f"{k * 1000 // n / 10:.1f}%" if n else "n/a"


def report(root: pathlib.Path) -> tuple[list[tuple[str, str, str]], list[Verdict], dict]:
    translated = set(re.findall(r"kcore::(\w+)::(?:\w+::)?(\w+)\n?",
                                (root / "scripts/aeneas/translate_kcore.sh").read_text()))
    proof_text = "".join(p.read_text(encoding="utf-8", errors="replace") for p in proof_files(root))
    verdicts = analyse(root)
    for v in verdicts:
        if v.ok and (v.module, v.function) not in translated:
            v.reason = f"`kcore::{v.module}::…::{v.function}` is not translated by translate_kcore.sh"
    refines = {(v.module, v.function) for v in verdicts if v.ok}
    rows = []
    for p in sorted((root / "crates/kcore/src").glob("*.rs")):
        mod = p.stem
        for fn in functions(p):
            if (mod, fn) in translated and re.search(rf"\b{fn}\b", proof_text):
                lvl = "N3" if (mod, fn) in refines else "N2"
            else:
                lvl = "N0"
            rows.append((mod, fn, lvl))
    kernel_dir = root / "kernel/x86_64/src"
    kernel_fns = sum(len(functions(p)) for p in kernel_dir.rglob("*.rs")) if kernel_dir.exists() else 0

    def share(sel):
        return len(sel), {l: sum(1 for r in sel if r[2] == l) for l in ("N0", "N2", "N3")}

    crit = [r for r in rows if r[0] in CRITICAL]
    out = {"kcore_all": share(rows), "kcore_critical": share(crit), "kernel_crate_fns_N0": kernel_fns}
    return rows, verdicts, out


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--root", type=pathlib.Path, default=ROOT, help="repository root (for tests)")
    ap.add_argument("--explain", action="store_true", help="one line per *_refines theorem")
    ap.add_argument("--strict", action="store_true",
                    help="fail when a theorem named *_refines does not have the required shape")
    ap.add_argument("--quiet", action="store_true", help="print only the summary lines")
    g = ap.add_mutually_exclusive_group()
    g.add_argument("--check", type=pathlib.Path, metavar="BASELINE",
                   help="fail unless the set of N3 functions is exactly the baseline's")
    g.add_argument("--write-baseline", type=pathlib.Path, metavar="BASELINE")
    args = ap.parse_args(argv)

    rows, verdicts, out = report(args.root)
    t, c = out["kcore_critical"]
    if not args.quiet:
        print(json.dumps(out, indent=1))
    n3_all = sorted(f"{m}::{f}" for m, f, lvl in rows if lvl == "N3")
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
            print(f"  {'ACCEPT' if v.ok else 'REJECT'} {v.theorem} ({v.file})"
                  + (f": {v.reason}" if v.reason else ""))
    for v in rejected:
        print(f"rejected: {v.theorem} ({v.file}): {v.reason}", file=sys.stderr)

    status = 0
    if args.strict and rejected:
        print("coverage: a theorem named *_refines does not have the shape that N3 requires "
              "(fix the statement or rename the theorem)", file=sys.stderr)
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
                  f"{args.check.name}", file=sys.stderr)
        if lost or gained:
            status = 1
    return status


if __name__ == "__main__":
    sys.exit(main())

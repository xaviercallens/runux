#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Mutation test of the refinement proofs: a changed behaviour must break a proof.

A refinement theorem that is too weak is accepted by Lean and by the N3 check of
KcoreAudit.lean. What it cannot do is notice a changed behaviour. So this script
changes the behaviour, in a scratch copy, and requires the refinement proof to fail:

  1. copy the working tree (tracked files and untracked files that are not
     ignored) into a scratch directory; `.lake/packages` is shared by a link,
     the `.lake/build` directories are copied once;
  2. control: build everything and run the audit (scripts/aeneas/audit.py) in
     the scratch copy. It must pass; it gives the accepted `*_refines` theorems,
     the declarations each one uses (its closure in the proof modules) and the
     lines of every declaration;
  3. for each mutant in MUTANTS: apply one small change to a scratch copy of
     crates/kcore/src/<module>.rs, translate it again (translate_kcore.sh, in
     the scratch copy), and build the modules that hold the refinement theorems
     of the mutated function. The mutant is KILLED when an error lies in a
     declaration that such a theorem uses (itself included): its proof no longer
     holds. It SURVIVES when the build passes, or when the errors are all in
     declarations that no refinement theorem of the function uses (they do not
     constrain that behaviour; or the mutant is equivalent to the original, the
     host tests tell which). A translation that fails, a build that fails
     outside the proof modules, or a function with no accepted refinement
     theorem make the mutant INVALID: it says nothing.

Every function credited N3 needs a quick mutant (`--quick` runs one per
function); a run fails when one has none, so a change that raises N3 also adds
its mutants. The real source is never written: the script checks the hash of
the mutated files before and after. Exit status 0 when every mutant is killed.

    AENEAS_DIR=<unpacked Aeneas release> python3 scripts/aeneas/mutation_test.py
    python3 scripts/aeneas/mutation_test.py --list
    python3 scripts/aeneas/mutation_test.py --dry-run          # mutants apply, no tool needed
    AENEAS_DIR=... python3 scripts/aeneas/mutation_test.py --only reserve-no-decrement
    AENEAS_DIR=... python3 scripts/aeneas/mutation_test.py --quick   # one mutant per function
    AENEAS_DIR=... python3 scripts/aeneas/mutation_test.py --functions reserve,release
    python3 scripts/aeneas/mutation_test.py --relevant-change origin/main   # run=true|false (CI)

The scratch directory is `target/mutation` (ignored by git); it is kept between
runs (`--scratch DIR` to move it). The log of each mutant is `logs/<mutant>.log`
there and the results are in `report.json`. About a minute per mutant: the translation
takes 15 s and the rebuild of `Kcore.lean` and of the proof file the rest.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import time
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LAKE_DIR = "specs/aeneas"
sys.path.insert(0, str(Path(__file__).resolve().parent))
import audit  # noqa: E402
from coverage import lean_target  # noqa: E402


@dataclass(frozen=True)
class Mutant:
    name: str
    function: str  # the function whose theorem must notice
    old: str       # exact text, once in the source of the module
    new: str
    why: str       # the behaviour that changes
    quick: bool = False  # part of the one-per-function subset
    module: str = "bitmap"
    type: str | None = "Bitmap"  # the type of the `impl` block, None for a free function

    @property
    def source(self) -> str:
        return f"crates/kcore/src/{self.module}.rs"

    @property
    def key(self) -> str:
        """The function as coverage.py and n3_baseline.json name it (`bitmap::Bitmap::reserve`)."""
        return "::".join(x for x in (self.module, self.type, self.function) if x)


MUTANTS = [
    Mutant("new-counts-a-free-frame", "new",
           "Self { words: [u64::MAX; WORDS], free: 0 }", "Self { words: [u64::MAX; WORDS], free: 1 }",
           "a new map claims one free frame while every bit says in use", True),
    Mutant("is-used-bound", "is_used",
           "i >= Self::BITS || self.words[i / 64] & (1 << (i % 64)) != 0",
           "i > Self::BITS || self.words[i / 64] & (1 << (i % 64)) != 0",
           "frame BITS reads one word past the array"),
    Mutant("is-used-inverted", "is_used",
           "self.words[i / 64] & (1 << (i % 64)) != 0", "self.words[i / 64] & (1 << (i % 64)) == 0",
           "a used frame is reported free", True),
    Mutant("reserve-clears-the-others", "reserve",
           "self.words[i / 64] |= 1 << (i % 64);", "self.words[i / 64] &= 1 << (i % 64);",
           "reserving a frame clears every other bit of its word"),
    Mutant("reserve-no-decrement", "reserve",
           "self.free -= 1;", "self.free -= 0;",
           "reserving a frame leaves the free counter unchanged", True),
    Mutant("reserve-takes-a-used-frame", "reserve",
           "if self.is_used(i) {\n            return false;", "if !self.is_used(i) {\n            return false;",
           "the used/free test is inverted"),
    Mutant("release-sets-the-bit", "release",
           "self.words[i / 64] &= !(1 << (i % 64));", "self.words[i / 64] |= !(1 << (i % 64));",
           "releasing a frame sets the other bits instead of clearing its own"),
    Mutant("release-counts-twice", "release",
           "self.free += 1;", "self.free += 2;",
           "releasing a frame adds two to the free counter", True),
    Mutant("release-allows-double-free", "release",
           "if i >= Self::BITS || !self.is_used(i) {", "if i >= Self::BITS {",
           "a free frame can be released again"),
    Mutant("free-count-off-by-one", "free_count",
           "pub fn free_count(&self) -> usize {\n        self.free\n    }",
           "pub fn free_count(&self) -> usize {\n        self.free + 1\n    }",
           "the count reported is one too high", True),
    Mutant("alloc-skips-a-word", "alloc",
           "w += 1;", "w += 2;",
           "the scan skips every other word", True),
    Mutant("alloc-wrong-bit", "alloc",
           "63 - (!word & (word + 1)).leading_zeros()", "62 - (!word & (word + 1)).leading_zeros()",
           "the frame returned is one below the lowest free bit"),
]


def apply_mutation(text: str, m: Mutant) -> str:
    """`text` with the mutant applied; the old text must occur exactly once."""
    if m.old == m.new:
        raise ValueError(f"{m.name}: the mutation changes nothing")
    n = text.count(m.old)
    if n != 1:
        raise ValueError(f"{m.name}: the text to change occurs {n} times in {m.source}, expected once "
                         f"(the source changed: update MUTANTS)")
    return text.replace(m.old, m.new)


ERROR = re.compile(r"^error: (\S+\.lean):(\d+):(\d+): ", re.M)


def lean_errors(output: str) -> list[tuple[str, int]]:
    """(file, line) of each `error:` of a `lake build` output."""
    return [(m.group(1), int(m.group(2))) for m in ERROR.finditer(output)]


def module_of_file(path: str, modules: list[str]) -> str | None:
    """The module among `modules` whose file is `path` (as lake prints it)."""
    path = path.replace("\\", "/")
    for mod in modules:
        rel = mod.replace(".", "/") + ".lean"
        if path == rel or path.endswith("/" + rel):
            return mod
    return None


def enclosing_decl(decls: list[dict], module: str, line: int) -> str | None:
    """The declaration of `module` whose source holds line `line` (from the audit)."""
    for d in decls:
        if d["module"] == module and d["line"] <= line <= d["end_line"]:
            return d["name"]
    return None


def classify(returncode: int, output: str, closure: set[str], decls: list[dict],
             modules: list[str]) -> tuple[str, str]:
    """('killed' | 'survived' | 'invalid', detail) for the build of one mutant.

    `closure`: the declarations that the refinement theorems of the mutated function use
    (themselves included); `decls`: the declarations of the proof modules `modules`, with lines."""
    if returncode == 0:
        return "survived", "the proofs still build"
    errors = lean_errors(output)
    if not errors:
        return "invalid", "the build failed without a Lean error (tool, timeout or environment)"
    located = [(module_of_file(f, modules), f, ln) for f, ln in errors]
    in_proofs = [(m, ln) for m, _, ln in located if m is not None]
    if not in_proofs:
        return "invalid", "the build failed outside the proof modules: " + \
            ", ".join(sorted({f for _, f, _ in located}))
    names = [(enclosing_decl(decls, m, ln), m, ln) for m, ln in in_proofs]
    hits = sorted({n for n, _, _ in names if n in closure})
    if hits:
        first = next((m, ln) for n, m, ln in names if n in closure)
        return "killed", f"the proof of {', '.join(hits)} fails (first error {first[0]}:{first[1]})"
    others = sorted({n or f"{m}:{ln}" for n, m, ln in names})
    return "survived", "only declarations that no refinement theorem of the function uses fail: " + \
        ", ".join(others)


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def tracked_files(root: Path) -> list[str]:
    """Tracked files and untracked files that git does not ignore, as in the working tree."""
    out = subprocess.run(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
                         cwd=root, check=True, capture_output=True).stdout
    return [p for p in out.decode().split("\0") if p]


def sync_tree(root: Path, scratch: Path) -> None:
    """Make `scratch` hold the same files as the working tree of `root` (no deletion)."""
    for rel in tracked_files(root):
        src, dst = root / rel, scratch / rel
        if src.is_symlink():
            if not dst.exists() and not dst.is_symlink():
                dst.parent.mkdir(parents=True, exist_ok=True)
                dst.symlink_to(os.readlink(src))
            continue
        if not src.is_file():
            continue
        if dst.is_file() and dst.read_bytes() == src.read_bytes():
            continue
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst)


def prepare(root: Path, scratch: Path) -> None:
    sync_tree(root, scratch)
    packages = root / LAKE_DIR / ".lake/packages"
    link = scratch / LAKE_DIR / ".lake/packages"
    link.parent.mkdir(parents=True, exist_ok=True)
    if packages.is_dir() and not link.exists() and not link.is_symlink():
        link.symlink_to(packages.resolve())
    for sub in (f"{LAKE_DIR}/.lake/build", f"{LAKE_DIR}/.lake/config",
                "specs/lean4/.lake/build", "specs/lean4/.lake/config"):
        if (root / sub).is_dir() and not (scratch / sub).exists():
            shutil.copytree(root / sub, scratch / sub, symlinks=True)


def run(cmd: list[str], cwd: Path, env: dict[str, str], timeout: int) -> tuple[int, str]:
    try:
        p = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, timeout=timeout)
    except subprocess.TimeoutExpired as e:
        return 124, f"timeout after {timeout}s\n{e.stdout or ''}"
    return p.returncode, (p.stdout or "") + (p.stderr or "")


def tool_env() -> dict[str, str]:
    env = dict(os.environ)
    elan = Path.home() / ".elan/bin"
    if elan.is_dir():
        env["PATH"] = f"{elan}{os.pathsep}{env.get('PATH', '')}"
    return env


def select(only: str | None, quick: bool, functions: str | None = None) -> list[Mutant]:
    chosen = MUTANTS
    if only:
        names = [n for n in only.split(",") if n]
        unknown = sorted(set(names) - {m.name for m in MUTANTS})
        if unknown:
            raise SystemExit(f"unknown mutant: {', '.join(unknown)} (see --list)")
        chosen = [m for m in chosen if m.name in names]
    if functions:
        wanted = [f for f in functions.split(",") if f]
        unknown = sorted(f for f in wanted if not any(f in (m.function, m.key) for m in MUTANTS))
        if unknown:
            raise SystemExit(f"no mutant of {', '.join(unknown)} (see --list)")
        chosen = [m for m in chosen if m.function in wanted or m.key in wanted]
    if quick:
        chosen = [m for m in chosen if m.quick]
    return chosen


def uncovered(n3: list[str], mutants: list[Mutant] = MUTANTS) -> list[str]:
    """The N3 functions (`bitmap::Bitmap::reserve`) with no quick mutant."""
    have = {m.key for m in mutants if m.quick}
    return sorted(set(n3) - have)


# Files whose change can change what the mutants say (beyond the proof files that hold a
# `*_refines` theorem and the Rust modules with an N3 function, found from the baseline).
RELEVANT = ("scripts/aeneas/n3_baseline.json", "scripts/aeneas/mutation_test.py",
            "scripts/aeneas/audit.py", "scripts/aeneas/coverage.py",
            "scripts/aeneas/translate_kcore.sh", "specs/aeneas/KcoreAudit.lean",
            "specs/aeneas/lakefile.lean", "specs/aeneas/lake-manifest.json",
            "specs/aeneas/KcoreProofs/Refinement.lean")


def git(root: Path, *args: str) -> str:
    return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True, text=True).stdout


def relevant_change(root: Path, ref: str) -> list[str]:
    """Why the change from `ref` (merge base) to HEAD needs the mutation test; empty if it does not.

    It does when it touches the baseline or the checking tools, a Rust module that has an N3
    function, a proof file that holds a `*_refines` theorem (its relation may have changed),
    or adds or removes a line that mentions `_refines`."""
    changed = [p for p in git(root, "diff", "--name-only", f"{ref}...HEAD").splitlines() if p]
    baseline = json.loads((root / "scripts/aeneas/n3_baseline.json").read_text(encoding="utf-8"))
    n3_sources = {f"crates/kcore/src/{k.split('::')[0]}.rs" for k in baseline["n3"]}
    why = []
    for path in changed:
        if path in RELEVANT or path in n3_sources:
            why.append(path)
        elif path.endswith(".lean") and path.startswith("specs/"):
            now = root / path
            if now.is_file() and "_refines" in now.read_text(encoding="utf-8", errors="replace"):
                why.append(f"{path} (holds a *_refines theorem)")
            elif any(line[:1] in "+-" and "_refines" in line
                     for line in git(root, "diff", f"{ref}...HEAD", "--", path).splitlines()):
                why.append(f"{path} (a line with _refines changed)")
    return why


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--root", type=Path, default=ROOT, help="repository root (for tests)")
    ap.add_argument("--scratch", type=Path, help="scratch directory (default: <root>/target/mutation)")
    ap.add_argument("--only", help="comma-separated mutant names")
    ap.add_argument("--functions", help="comma-separated functions (`reserve` or `bitmap::Bitmap::reserve`)")
    ap.add_argument("--quick", action="store_true", help="one mutant per function")
    ap.add_argument("--list", action="store_true", help="list the mutants and exit")
    ap.add_argument("--dry-run", action="store_true",
                    help="check that every mutant applies to the source, without translating or building")
    ap.add_argument("--relevant-change", metavar="REF",
                    help="print run=true or run=false: does the change since REF need this test (CI)")
    ap.add_argument("--timeout", type=int, default=1800, help="seconds for one build (default 1800)")
    args = ap.parse_args(argv)
    root = args.root.resolve()

    if args.relevant_change:
        why = relevant_change(root, args.relevant_change)
        for w in why:
            print(f"mutation test needed: {w}", file=sys.stderr)
        print(f"run={'true' if why else 'false'}")
        return 0

    mutants = select(args.only, args.quick, args.functions)
    if args.list:
        for m in mutants:
            print(f"{m.name:28} {m.key:28} {'quick ' if m.quick else '      '}{m.why}")
        return 0

    sources = {m.source: (root / m.source).read_text(encoding="utf-8") for m in mutants}
    for m in mutants:
        apply_mutation(sources[m.source], m)
    if args.dry_run:
        print(f"{len(mutants)} mutants apply to {', '.join(sorted(sources))}")
        return 0

    aeneas = os.environ.get("AENEAS_DIR")
    if not aeneas or not (Path(aeneas) / "charon").exists():
        print("mutation_test: set AENEAS_DIR to an unpacked Aeneas release (see specs/aeneas/README.md)",
              file=sys.stderr)
        return 2
    env = tool_env()
    if shutil.which("lake", path=env["PATH"]) is None:
        print("mutation_test: `lake` not found (install elan)", file=sys.stderr)
        return 2

    scratch = (args.scratch or root / "target/mutation").resolve()
    if scratch == root or root in scratch.parents and scratch.relative_to(root).parts[:1] != ("target",):
        print("mutation_test: the scratch directory must be outside the tree or under target/",
              file=sys.stderr)
        return 2
    before = {s: sha256(root / s) for s in sources}
    prepare(root, scratch)
    work_kcore = scratch / LAKE_DIR / "Kcore.lean"
    pristine_kcore = (root / LAKE_DIR / "Kcore.lean").read_text(encoding="utf-8")

    def restore() -> None:
        for s, text in sources.items():
            (scratch / s).write_text(text, encoding="utf-8")
        work_kcore.write_text(pristine_kcore, encoding="utf-8")

    print(f"mutation test: {len(mutants)} mutants of {', '.join(sorted(sources))}, scratch {scratch}",
          flush=True)
    restore()
    t0 = time.monotonic()
    try:
        control = audit.run_audit(scratch, build=True)
    except audit.AuditError as e:
        print(str(e)[-4000:], file=sys.stderr)
        print("mutation_test: the proofs do not build (or the audit fails) without a mutation; "
              "nothing to conclude", file=sys.stderr)
        return 2
    accepted = [r for r in control["refines"] if r["ok"]]
    print(f"control   unmutated proofs build, audit passes: {len(accepted)} refinement theorems "
          f"accepted ({time.monotonic() - t0:.0f}s)", flush=True)
    n3 = sorted({"::".join(x for x in lean_target(r["function"]) if x) for r in accepted})
    missing = uncovered(n3)
    if missing:
        print(f"mutation_test: no quick mutant for the N3 function(s) {', '.join(missing)}: "
              f"add one to MUTANTS", file=sys.stderr)

    results = []
    for m in mutants:
        t0 = time.monotonic()
        theorems = [r for r in accepted
                    if "::".join(x for x in lean_target(r["function"]) if x) == m.key]
        out = ""
        if not theorems:
            status, detail = "invalid", f"no accepted *_refines theorem for {m.key}"
        else:
            (scratch / m.source).write_text(apply_mutation(sources[m.source], m), encoding="utf-8")
            code, out = run(["scripts/aeneas/translate_kcore.sh"], scratch, env, args.timeout)
            if code != 0:
                status, detail = "invalid", "the mutant does not translate: " + \
                    (out.strip().splitlines() or [""])[-1][:200]
            else:
                targets = sorted({r["module"] for r in theorems})
                code, out = run(["lake", "build", "--wfail", *targets], scratch / LAKE_DIR, env,
                                args.timeout)
                closure = {d for r in theorems for d in r["deps"]}
                status, detail = classify(code, out, closure, control["decls"],
                                          control["proof_modules"])
            restore()
        secs = time.monotonic() - t0
        (scratch / "logs").mkdir(exist_ok=True)
        (scratch / "logs" / f"{m.name}.log").write_text(out, encoding="utf-8")
        results.append({"mutant": m.name, "function": m.key, "status": status, "detail": detail,
                        "seconds": round(secs)})
        print(f"{status:9} {m.name:28} {m.function:11} {detail} ({secs:.0f}s)", flush=True)
        if status == "survived":
            print(f"          the proofs accept: {m.why}", flush=True)
    restore()

    if {s: sha256(root / s) for s in sources} != before:
        print("mutation_test: the real source changed during the run (this is a bug)", file=sys.stderr)
        return 2
    (scratch / "report.json").write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
    killed = sum(r["status"] == "killed" for r in results)
    print(f"{killed}/{len(results)} mutants killed")
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as f:
            f.write(f"### Mutation test: {killed}/{len(results)} killed\n\n| mutant | function | result |\n|---|---|---|\n")
            f.writelines(f"| {r['mutant']} | {r['function']} | {r['status']} |\n" for r in results)
            if missing:
                f.write(f"\nNo quick mutant for: {', '.join(missing)}\n")
    return 0 if killed == len(results) and not missing else 1


if __name__ == "__main__":
    sys.exit(main())

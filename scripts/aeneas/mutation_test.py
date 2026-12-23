#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Mutation test of the refinement proofs: a changed behaviour must break a proof.

A refinement theorem that is too weak is accepted by Lean and by the statement
checks of coverage.py. What it cannot do is notice a changed behaviour. So this
script changes the behaviour, in a scratch copy, and requires the proofs to fail:

  1. copy the working tree (tracked files and untracked files that are not
     ignored) into a scratch directory; `.lake/packages` is shared by a link,
     the `.lake/build` directories are copied once;
  2. control: `lake build --wfail` of the proofs in the scratch copy must pass;
  3. for each mutant in MUTANTS: apply one small change to a scratch copy of
     crates/kcore/src/bitmap.rs, translate it again (translate_kcore.sh, in the
     scratch copy), and build the proofs. The build must fail with an error in
     the proof file (`KcoreProofs/Bitmap.lean`). A build that passes is a
     SURVIVOR: the theorems do not constrain that behaviour (or the mutant is
     equivalent to the original; the host tests tell which). A translation that
     fails, or a build that fails elsewhere than in the proof file, is INVALID:
     the mutant says nothing.

The real source is never written: the script checks the hash of the mutated
files before and after. Exit status 0 when every mutant is killed.

    AENEAS_DIR=<unpacked Aeneas release> python3 scripts/aeneas/mutation_test.py
    python3 scripts/aeneas/mutation_test.py --list
    python3 scripts/aeneas/mutation_test.py --dry-run          # mutants apply, no tool needed
    AENEAS_DIR=... python3 scripts/aeneas/mutation_test.py --only reserve-no-decrement
    AENEAS_DIR=... python3 scripts/aeneas/mutation_test.py --quick   # one mutant per function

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
# module of crates/kcore/src -> (its proof file under specs/aeneas, the Lake target that builds it)
MODULES = {"bitmap": ("KcoreProofs/Bitmap.lean", "KcoreProofs.Bitmap")}


@dataclass(frozen=True)
class Mutant:
    name: str
    function: str  # the function whose theorem must notice
    old: str       # exact text, once in the source of the module
    new: str
    why: str       # the behaviour that changes
    quick: bool = False  # part of the one-per-function subset
    module: str = "bitmap"

    @property
    def source(self) -> str:
        return f"crates/kcore/src/{self.module}.rs"

    @property
    def proof_file(self) -> str:
        return MODULES[self.module][0]

    @property
    def target(self) -> str:
        return MODULES[self.module][1]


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
DECL = re.compile(r"^(?:private\s+)?(?:theorem|lemma|def|structure)\s+([^\s:({\[]+)", re.M)


def lean_errors(output: str) -> list[tuple[str, int]]:
    """(file, line) of each `error:` of a `lake build` output."""
    return [(m.group(1), int(m.group(2))) for m in ERROR.finditer(output)]


def enclosing_decl(text: str, line: int) -> str:
    """The name of the declaration that holds line `line` (1-based) of a Lean file.

    A line inside a doc comment belongs to the declaration that follows it."""
    lines = text.splitlines()
    head = "\n".join(lines[:line])
    depth = head.count("/-") - head.count("-/")
    if depth > 0:  # inside a comment: the next declaration
        found = DECL.search("\n".join(lines[line:]))
        return found.group(1) if found else "?"
    found = DECL.findall(head)
    return found[-1] if found else "?"


def classify(returncode: int, output: str, proof_file: str, proof_text: str) -> tuple[str, str]:
    """('killed' | 'survived' | 'invalid', detail) for the build of one mutant."""
    if returncode == 0:
        return "survived", "the proofs still build"
    errors = lean_errors(output)
    if not errors:
        return "invalid", "the build failed without a Lean error (tool, timeout or environment)"
    in_proofs = [(f, ln) for f, ln in errors if f.endswith(proof_file)]
    if not in_proofs:
        return "invalid", f"the build failed outside {proof_file}: " + ", ".join(sorted({f for f, _ in errors}))
    names = sorted({enclosing_decl(proof_text, ln) for _, ln in in_proofs})
    return "killed", f"proof fails in {', '.join(names)} (first error {proof_file}:{in_proofs[0][1]})"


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


def select(only: str | None, quick: bool) -> list[Mutant]:
    chosen = MUTANTS
    if only:
        names = [n for n in only.split(",") if n]
        unknown = sorted(set(names) - {m.name for m in MUTANTS})
        if unknown:
            raise SystemExit(f"unknown mutant: {', '.join(unknown)} (see --list)")
        chosen = [m for m in MUTANTS if m.name in names]
    if quick:
        chosen = [m for m in chosen if m.quick]
    return chosen


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--root", type=Path, default=ROOT, help="repository root (for tests)")
    ap.add_argument("--scratch", type=Path, help="scratch directory (default: <root>/target/mutation)")
    ap.add_argument("--only", help="comma-separated mutant names")
    ap.add_argument("--quick", action="store_true", help="one mutant per function")
    ap.add_argument("--list", action="store_true", help="list the mutants and exit")
    ap.add_argument("--dry-run", action="store_true",
                    help="check that every mutant applies to the source, without translating or building")
    ap.add_argument("--timeout", type=int, default=1800, help="seconds for one build (default 1800)")
    args = ap.parse_args(argv)
    root = args.root.resolve()
    mutants = select(args.only, args.quick)

    if args.list:
        for m in mutants:
            print(f"{m.name:28} {m.function:11} {m.why}")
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
    proofs = {m.module: (root / LAKE_DIR / m.proof_file).read_text(encoding="utf-8") for m in mutants}
    targets = sorted({m.target for m in mutants})

    def lake(target: list[str]) -> tuple[int, str]:
        return run(["lake", "build", "--wfail", *target], scratch / LAKE_DIR, env, args.timeout)

    def restore() -> None:
        for s, text in sources.items():
            (scratch / s).write_text(text, encoding="utf-8")
        work_kcore.write_text(pristine_kcore, encoding="utf-8")

    print(f"mutation test: {len(mutants)} mutants of {', '.join(sorted(sources))}, scratch {scratch}",
          flush=True)
    restore()
    t0 = time.monotonic()
    code, out = lake(targets)
    print(f"control   unmutated proofs build: {'ok' if code == 0 else 'FAILED'} "
          f"({time.monotonic() - t0:.0f}s)", flush=True)
    if code != 0:
        print(out[-4000:], file=sys.stderr)
        print("mutation_test: the proofs do not build without a mutation; nothing to conclude",
              file=sys.stderr)
        return 2

    results = []
    for m in mutants:
        t0 = time.monotonic()
        (scratch / m.source).write_text(apply_mutation(sources[m.source], m), encoding="utf-8")
        code, out = run(["scripts/aeneas/translate_kcore.sh"], scratch, env, args.timeout)
        if code != 0:
            status, detail = "invalid", "the mutant does not translate: " + out.strip().splitlines()[-1][:200]
        else:
            code, out = lake([m.target])
            status, detail = classify(code, out, m.proof_file, proofs[m.module])
        secs = time.monotonic() - t0
        (scratch / "logs").mkdir(exist_ok=True)
        (scratch / "logs" / f"{m.name}.log").write_text(out, encoding="utf-8")
        results.append({"mutant": m.name, "function": m.function, "status": status, "detail": detail,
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
    return 0 if killed == len(results) else 1


if __name__ == "__main__":
    sys.exit(main())

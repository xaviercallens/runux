#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Run the checks of specs/aeneas/KcoreAudit.lean on the elaborated proofs.

The modules are those that `lake build` builds: every `lean_lib` of
specs/aeneas/lakefile.lean except the translation (`Kcore`, `KcoreInt8`) and
the checker itself (`KcoreAudit`), with Lake's glob rules (`.one`,
`.andSubmodules`, `.submodules`), and the libraries of the model package
(specs/lean4/lakefile.lean). A file outside them (for example
specs/aeneas/Notes/Draft.lean) is never built, so it is never read.

The script writes target/aeneas/Audit.lean (imports of all those modules and a
call of `KcoreAudit.main`), runs it with `lake env lean` and keeps what it
prints, in target/aeneas/audit.json:

  theorems  every theorem written in a proof or model module, with its axioms
  decls     every declaration of the proof modules, with its first and last line
  refines   the N3 verdict on every theorem named `*_refines` (coverage.py)

    python3 scripts/aeneas/audit.py                     # build, then audit
    python3 scripts/aeneas/audit.py --no-build          # after `lake build` (make verify)
    python3 scripts/aeneas/audit.py axioms [--check]    # check_axioms.sh: write or check AXIOMS.txt
"""
from __future__ import annotations

import argparse
import difflib
import json
import os
import re
import shutil
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PROOF_DIR = "specs/aeneas"
MODEL_DIR = "specs/lean4"
GENERATED = ("Kcore", "KcoreInt8")  # written by translate_kcore.sh and translate_int8.sh
AUDIT_LIB = "KcoreAudit"
STANDARD_AXIOMS = {"propext", "Classical.choice", "Quot.sound"}
MARKER = "AUDIT "


class AuditError(Exception):
    """The audit could not run, or Lean reported an error."""


@dataclass
class Lib:
    name: str
    roots: list[str] = field(default_factory=list)
    globs: list[tuple[str, str]] = field(default_factory=list)  # (one | andSubmodules | submodules, module)


LIB = re.compile(r"^\s*lean_lib\s+(?:«([^»]+)»|([\w.]+))\s*(\{(?:[^{}]|\{[^{}]*\})*\}|where\b[^\n]*(?:\n[ \t]+[^\n]*)*)?",
                 re.M)
GLOB = re.compile(r"\.(one|andSubmodules|submodules)\s+`([\w.]+)")


def parse_lakefile(text: str) -> list[Lib]:
    """The `lean_lib` declarations of a lakefile.lean, with their roots and globs.

    Only `roots` and `globs` are understood; any other field is an error, so that a new kind of
    configuration cannot make the audit skip modules without saying so."""
    text = re.sub(r"--[^\n]*", "", text)
    libs = []
    for m in LIB.finditer(text):
        name = m.group(1) or m.group(2)
        body = (m.group(3) or "").strip()
        body = body[1:-1] if body.startswith("{") else body[len("where"):] if body.startswith("where") else body
        lib = Lib(name)
        for key, value in re.findall(r"(\w+)\s*:=\s*(#\[[^\]]*\]|[^\n,]+)", body):
            if key == "roots":
                lib.roots = re.findall(r"`([\w.]+)", value)
            elif key == "globs":
                lib.globs = GLOB.findall(value)
                if not lib.globs and value.strip() != "#[]":
                    raise AuditError(f"lakefile: cannot read the globs of lean_lib {name}: {value}")
            else:
                raise AuditError(f"lakefile: lean_lib {name} sets `{key}`, which audit.py does not "
                                 f"understand (it reads `roots` and `globs` only)")
        if not lib.roots:
            lib.roots = [name]
        if not lib.globs:
            lib.globs = [("one", r) for r in lib.roots]
        libs.append(lib)
    return libs


def lib_roots(lib: Lib) -> list[str]:
    """The module names a library owns: its roots and the modules its globs name, with their
    submodules (`KcoreProofs` owns `KcoreProofs.Bitmap`)."""
    return list(dict.fromkeys(lib.roots + [m for _, m in lib.globs]))


def module_path(base: Path, module: str) -> Path:
    return base / (module.replace(".", "/") + ".lean")


def lib_modules(base: Path, lib: Lib) -> list[str]:
    """The modules that the globs of `lib` select under `base`, as Lake reads them."""
    out: list[str] = []
    for kind, mod in lib.globs:
        if kind in ("one", "andSubmodules") and module_path(base, mod).is_file():
            out.append(mod)
        elif kind == "one":
            raise AuditError(f"lean_lib {lib.name}: no file for module {mod}")
        if kind in ("andSubmodules", "submodules"):
            sub = base / mod.replace(".", "/")
            if sub.is_dir():
                out += sorted(".".join(p.relative_to(base).with_suffix("").parts)
                              for p in sub.rglob("*.lean"))
    return list(dict.fromkeys(out))


@dataclass
class Layout:
    """The libraries of the proof project and of the model package."""
    proof_libs: list[Lib]
    model_libs: list[Lib]
    proof_modules: list[str]
    model_modules: list[str]

    @property
    def proof_roots(self) -> list[str]:
        return list(dict.fromkeys(r for lib in self.proof_libs for r in lib_roots(lib)))

    @property
    def model_roots(self) -> list[str]:
        return list(dict.fromkeys(r for lib in self.model_libs for r in lib_roots(lib)))



def layout(root: Path = ROOT) -> Layout:
    proof_dir, model_dir = root / PROOF_DIR, root / MODEL_DIR
    libs = parse_lakefile((proof_dir / "lakefile.lean").read_text(encoding="utf-8"))
    proof_libs = [lib for lib in libs if lib.name not in GENERATED and lib.name != AUDIT_LIB]
    model_libs = parse_lakefile((model_dir / "lakefile.lean").read_text(encoding="utf-8"))
    return Layout(proof_libs, model_libs,
                  [m for lib in proof_libs for m in lib_modules(proof_dir, lib)],
                  [m for lib in model_libs for m in lib_modules(model_dir, lib)])


def proof_files(root: Path = ROOT) -> list[Path]:
    """The Lean files of the proof libraries (the ones `lake build` compiles)."""
    lay = layout(root)
    return [module_path(root / PROOF_DIR, m) for m in lay.proof_modules]


def lean_names(names: list[str]) -> str:
    return "#[" + ", ".join(f"`{n}" for n in names) + "]"


def driver(lay: Layout, entry: str = "main") -> str:
    imports = [AUDIT_LIB] + lay.proof_modules + lay.model_modules
    return ("".join(f"import {m}\n" for m in dict.fromkeys(imports)) +
            f"\n#eval KcoreAudit.{entry} {lean_names(list(GENERATED))} "
            f"{lean_names(lay.proof_roots)} {lean_names(lay.model_roots)}\n")


def tool_env() -> dict[str, str]:
    env = dict(os.environ)
    elan = Path.home() / ".elan/bin"
    if elan.is_dir() and shutil.which("lake", path=env.get("PATH")) is None:
        env["PATH"] = f"{elan}{os.pathsep}{env.get('PATH', '')}"
    return env


def run(cmd: list[str], cwd: Path, env: dict[str, str]) -> tuple[int, str]:
    p = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True)
    return p.returncode, (p.stdout or "") + (p.stderr or "")


def parse_output(output: str) -> list[dict]:
    """The JSON objects printed after the marker; an error if Lean reported one."""
    errors = [line for line in output.splitlines() if re.search(r"(^|: )error(\([\w.]+\))?: ", line)]
    if errors:
        raise AuditError("Lean reported errors:\n" + "\n".join(errors[:20]))
    return [json.loads(line[line.index(MARKER) + len(MARKER):])
            for line in output.splitlines() if MARKER + "{" in line]


def run_lean(root: Path, lean_file: Path, build: bool, targets: list[str]) -> list[dict]:
    env = tool_env()
    if shutil.which("lake", path=env.get("PATH")) is None:
        raise AuditError("`lake` not found (install elan)")
    cwd = root / PROOF_DIR
    if build:
        code, out = run(["lake", "build", "--wfail", *targets], cwd, env)
        if code != 0:
            raise AuditError("lake build failed:\n" + out[-4000:])
    code, out = run(["lake", "env", "lean", str(lean_file)], cwd, env)
    if code != 0:
        raise AuditError(f"lean {lean_file.name} failed:\n" + out[-4000:])
    return parse_output(out)


def build_targets(lay: Layout) -> list[str]:
    return [AUDIT_LIB] + [lib.name for lib in lay.proof_libs] + [lib.name for lib in lay.model_libs]


def run_audit(root: Path = ROOT, build: bool = True) -> dict:
    """Audit the proofs under `root`; the result is also written to target/aeneas/audit.json."""
    lay = layout(root)
    out_dir = root / "target/aeneas"
    out_dir.mkdir(parents=True, exist_ok=True)
    lean_file = out_dir / "Audit.lean"
    lean_file.write_text(driver(lay), encoding="utf-8")
    rows = run_lean(root, lean_file, build, build_targets(lay))
    result = {
        "proof_libs": [lib.name for lib in lay.proof_libs],
        "proof_roots": lay.proof_roots,
        "model_roots": lay.model_roots,
        "proof_modules": lay.proof_modules,
        "theorems": [r for r in rows if r["kind"] == "theorem"],
        "decls": [r for r in rows if r["kind"] == "decl"],
        "refines": [r for r in rows if r["kind"] == "refines"],
    }
    if not result["theorems"]:
        raise AuditError("the audit printed no theorem")
    (out_dir / "audit.json").write_text(json.dumps(result, indent=1) + "\n", encoding="utf-8")
    return result


def load_or_run(root: Path, audit: Path | None, build: bool) -> dict:
    if audit is not None:
        return json.loads(audit.read_text(encoding="utf-8"))
    return run_audit(root, build)


# ----------------------------------------------------------------------------
# AXIOMS.txt

def under(module: str, roots: list[str]) -> bool:
    return any(module == r or module.startswith(r + ".") for r in roots)


def axioms_lists(result: dict) -> dict[str, list[str]]:
    """The `#print axioms` lines of each published list, in library, module and line order."""
    order = {r: i for i, r in enumerate(result["proof_roots"])}

    def lib_of(module: str) -> int:
        return min(i for r, i in order.items() if module == r or module.startswith(r + "."))

    proofs = [t for t in result["theorems"] if under(t["module"], result["proof_roots"])]
    models = [t for t in result["theorems"] if under(t["module"], result["model_roots"])]
    return {
        f"{PROOF_DIR}/AXIOMS.txt":
            [t["print"] for t in sorted(proofs, key=lambda t: (lib_of(t["module"]), t["module"], t["line"]))],
        f"{MODEL_DIR}/AXIOMS.txt":
            [t["print"] for t in sorted(models, key=lambda t: (t["module"], t["line"]))],
    }


def axioms_main(root: Path, result: dict, check: bool) -> int:
    bad = [t for t in result["theorems"] if set(t["axioms"]) - STANDARD_AXIOMS]
    if bad:
        print("theorems with an axiom other than propext, Classical.choice, Quot.sound:", file=sys.stderr)
        for t in bad:
            print(f"  {t['print']} ({t['module']}:{t['line']})", file=sys.stderr)
        return 1
    status = 0
    for rel, lines in axioms_lists(result).items():
        path = root / rel
        text = "".join(line + "\n" for line in lines)
        if check:
            old = path.read_text(encoding="utf-8") if path.exists() else ""
            if old != text:
                sys.stdout.writelines(difflib.unified_diff(old.splitlines(True), text.splitlines(True),
                                                           f"{rel} (committed)", f"{rel} (from Lean)"))
                print(f"{rel} is out of date: run scripts/aeneas/check_axioms.sh", file=sys.stderr)
                status = 1
            else:
                print(f"{len(lines)} theorems, standard axioms only; {rel} is up to date")
        else:
            path.write_text(text, encoding="utf-8")
            print(f"{len(lines)} theorems, standard axioms only; wrote {rel}")
    return status


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("command", nargs="?", choices=["run", "axioms"], default="run")
    ap.add_argument("--root", type=Path, default=ROOT)
    ap.add_argument("--no-build", action="store_true", help="do not run `lake build` first")
    ap.add_argument("--audit", type=Path, help="use this audit.json instead of running Lean")
    ap.add_argument("--check", action="store_true", help="axioms: compare, do not write")
    args = ap.parse_args(argv)
    try:
        result = load_or_run(args.root, args.audit, not args.no_build)
    except AuditError as e:
        print(f"audit: {e}", file=sys.stderr)
        return 2
    if args.command == "axioms":
        return axioms_main(args.root, result, args.check)
    ok = sum(r["ok"] for r in result["refines"])
    print(f"{len(result['theorems'])} theorems, {len(result['decls'])} declarations, "
          f"{len(result['refines'])} *_refines theorems ({ok} accepted); wrote target/aeneas/audit.json")
    return 0


if __name__ == "__main__":
    sys.exit(main())

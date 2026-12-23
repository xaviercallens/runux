#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""How much of the kernel's code is linked to a proof, by level.

Levels (a function counts at the highest level it reaches):
  N0  nothing
  N2  translated by Aeneas and named by a theorem (panic-free and/or functional
      statement about the Rust function itself)
  N3  a refinement theorem links the translated function to a Lean model: a
      column-0 `theorem <fn>_refines` in a proof file under specs/aeneas whose
      first `namespace` is `kcore.<module>...`. It counts for the function
      `<fn>` of `<module>.rs` only (so `new_refines` in the bitmap proofs does not
      credit the three `fn new` of linux.rs). Inside one module the match is by
      function name; bitmap.rs has a single type, so it is exact there.
Counting unit: `fn` items in the listed crates (tests excluded by a crude rule:
anything after the first `#[cfg(test)]` in a file is ignored). The result is a
count of functions, not of lines or of risk; the `critical` set is a human choice
written in CRITICAL below, and the report prints both numbers. Percentages are
rounded down, and the N3 fractions are printed as well.
"""
import json, pathlib, re, sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
CRITICAL = {"bitmap", "heap", "cow", "usermem", "elf", "linux", "signal", "ticket",
            "ramfs", "seccomp", "udp", "queue", "timer", "workq", "smp", "funnel"}
FN = re.compile(r"^\s*(?:pub(?:\([a-z]+\))?\s+)?(?:const\s+)?(?:unsafe\s+)?fn\s+(\w+)", re.M)


def functions(path):
    text = path.read_text(encoding="utf-8", errors="replace")
    cut = text.find("#[cfg(test)]")
    if cut >= 0:
        text = text[:cut]
    return FN.findall(text)


def main():
    kcore = ROOT / "crates/kcore/src"
    translated = set(re.findall(r"kcore::(\w+)::(?:\w+::)?(\w+)\n?",
                                (ROOT / "scripts/aeneas/translate_kcore.sh").read_text()))
    proof_text = "".join(p.read_text(encoding="utf-8", errors="replace")
                         for p in (ROOT / "specs/aeneas").rglob("*.lean")
                         if p.name not in ("Kcore.lean", "KcoreInt8.lean", "lakefile.lean")
                         and ".lake" not in p.parts)
    # N3 is keyed by (module, function), the module being the one named by the
    # first `namespace` line of the file that holds the theorem.
    refines = set()
    for p in (ROOT / "specs/aeneas").rglob("*.lean"):
        if p.name in ("Kcore.lean", "KcoreInt8.lean", "lakefile.lean") or ".lake" in p.parts:
            continue
        text = p.read_text(encoding="utf-8", errors="replace")
        ns = re.search(r"^namespace\s+(\S+)", text, re.M)  # as check_axioms.sh does
        mod = re.match(r"kcore\.(\w+)", ns.group(1)) if ns else None
        if mod:
            refines |= {(mod.group(1), f) for f in
                        re.findall(r"^theorem\s+(?:[\w.]*\.)?(\w+)_refines\b", text, re.M)}
    rows = []
    for p in sorted(kcore.glob("*.rs")):
        mod = p.stem
        for fn in functions(p):
            if (mod, fn) in {(m, f) for m, f in translated} and re.search(rf"\b{fn}\b", proof_text):
                lvl = "N3" if (mod, fn) in refines else "N2"
            else:
                lvl = "N0"
            rows.append((mod, fn, lvl))
    kernel_fns = sum(len(functions(p)) for p in (ROOT / "kernel/x86_64/src").rglob("*.rs"))
    def share(sel):
        tot = len(sel)
        return tot, {l: sum(1 for r in sel if r[2] == l) for l in ("N0", "N2", "N3")}
    crit = [r for r in rows if r[0] in CRITICAL]
    out = {"kcore_all": share(rows), "kcore_critical": share(crit), "kernel_crate_fns_N0": kernel_fns}
    t, c = out["kcore_critical"]
    print(json.dumps(out, indent=1))
    def pct(k, n):  # rounded down to 0.1 %, never up (exact integer division)
        return f"{k * 1000 // n / 10:.1f}%" if n else "n/a"
    n3, n2 = c["N3"], c["N2"] + c["N3"]
    print("N3:", sorted(f"{m}::{f}" for m, f, l in rows if l == "N3"))
    print(f"critical kcore functions: {t}; N2 or better {pct(n2, t)}; "
          f"N3 (refinement) {n3}/{t} ({pct(n3, t)}, rounded down)")
    t_all = out["kcore_all"][0] + kernel_fns
    n3_all = out["kcore_all"][1]["N3"]
    print(f"all functions (kcore + kernel crate): {t_all}; "
          f"N3 share {n3_all}/{t_all} ({pct(n3_all, t_all)}, rounded down)")
    return 0


sys.exit(main())

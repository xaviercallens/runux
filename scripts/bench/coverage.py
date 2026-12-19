#!/usr/bin/env python3
"""LINE coverage of the first-party Rust in the RunuX x86_64 kernel.

Host side: `cargo test --workspace` built with -Cinstrument-coverage.
Kernel side: the release kernel built with debuginfo, booted under QEMU TCG
(BIOS and UEFI, 2 CPUs) with one instruction per translation block and
`-d in_asm`, so an instruction is logged only when a CPU reaches it. Executed
addresses are mapped to source lines with `addr2line -i` (inline chains).

Denominator: every first-party (file, line) that has an instruction in the
kernel image, either directly or as the call site of inlined code.
"""
import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
KERNEL_DIR = ROOT / "kernel" / "x86_64"
OUT = Path(os.environ.get("COVERAGE_DIR", ROOT / "target" / "coverage")).resolve()
KTARGET = OUT / "kernel"
KERNEL = KTARGET / "x86_64-unknown-none" / "release" / "x86_64_qemu_harness"
BOOTS = ("bios", "uefi")
TRACE_ARGS = "-accel tcg,one-insn-per-tb=on -d in_asm -D {}"

# Functions whose behaviour is known from the source and the serial output; the
# tool fails if the measurement disagrees. (file, function, runs in the kernel)
CHECKS = [
    ("kernel/x86_64/src/main.rs", "kmain", True),
    ("kernel/x86_64/src/main.rs", "panic", False),  # a panic exits QEMU with 35
    ("kernel/x86_64/src/idt.rs", "fatal", False),  # an unexpected exception exits QEMU
    ("kernel/x86_64/src/testing.rs", "run_all", True),
    ("kernel/x86_64/src/smp.rs", "ap_main", True),  # runs on the second CPU only
]


def run(cmd, **kw):
    return subprocess.run([str(c) for c in cmd], check=True, **kw)


def output(cmd, **kw):
    return run(cmd, stdout=subprocess.PIPE, text=True, **kw).stdout


def crate_dirs():
    """Source directories of the kernel and of the path crates it links."""
    seen, todo = [], [KERNEL_DIR]
    while todo:
        crate = todo.pop()
        if crate in seen:
            continue
        seen.append(crate)
        manifest = tomllib.loads((crate / "Cargo.toml").read_text())
        for dep in manifest.get("dependencies", {}).values():
            if isinstance(dep, dict) and "path" in dep:
                todo.append((crate / dep["path"]).resolve())
    return [c / "src" for c in seen]


def first_party_sources():
    return sorted(str(p.relative_to(ROOT)) for d in crate_dirs() for p in d.rglob("*.rs"))


# ---------------------------------------------------------------- host tests

def llvm_tool(name):
    sysroot = output(["rustc", "--print", "sysroot"]).strip()
    host = re.search(r"^host: (.*)$", output(["rustc", "-vV"]), re.M)[1]
    tool = Path(sysroot) / "lib" / "rustlib" / host / "bin" / name
    if not tool.exists():
        sys.exit(f"{tool} missing: rustup component add llvm-tools-preview")
    return tool


def run_host():
    OUT.mkdir(parents=True, exist_ok=True)
    profiles = Path(tempfile.mkdtemp(prefix="profraw-", dir=OUT))  # no stale data
    env = dict(os.environ, RUSTFLAGS="-Cinstrument-coverage", CARGO_TARGET_DIR=str(OUT / "host"),
               LLVM_PROFILE_FILE=str(profiles / "%p-%m.profraw"))
    print("host: cargo test --workspace (instrumented)", flush=True)
    with open(OUT / "host-tests.log", "w") as log:
        run(["cargo", "test", "--workspace"], cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT)
    built = output(["cargo", "test", "--workspace", "--no-run", "--message-format=json"],
                   cwd=ROOT, env=env, stderr=subprocess.DEVNULL)
    objects = [m["executable"] for m in map(json.loads, built.splitlines()) if m.get("executable")]
    data = OUT / "host.profdata"
    run([llvm_tool("llvm-profdata"), "merge", "-sparse", *profiles.glob("*.profraw"), "-o", data])
    args = [objects[0]] + [a for o in objects[1:] for a in ("-object", o)]
    lcov = output([llvm_tool("llvm-cov"), "export", "--format=lcov", f"--instr-profile={data}", *args])
    (OUT / "host.lcov").write_text(lcov)


def host_lines():
    hit, name = {}, None
    for line in (OUT / "host.lcov").read_text().splitlines():
        if line.startswith("SF:"):
            name = relative(line[3:])
        elif line.startswith("DA:") and name:
            number, count = line[3:].split(",")[:2]
            if int(count):
                hit.setdefault(name, set()).add(int(number))
    return hit


# ---------------------------------------------------------------- booted kernel

def run_boots():
    OUT.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, CARGO_PROFILE_RELEASE_DEBUG="2", CARGO_TARGET_DIR=str(KTARGET))
    print("kernel: build with debuginfo", flush=True)
    with open(OUT / "build.log", "w") as log:
        run(["cargo", "build", "--release"], cwd=KERNEL_DIR, env=env, stdout=log, stderr=subprocess.STDOUT)
        run(["bash", ROOT / "scripts/gce/build_uefi_disk.sh", OUT / "uefi-disk"],
            env=dict(env, KERNEL=str(KERNEL)), stdout=log, stderr=subprocess.STDOUT)
    commands = {
        "bios": ["bash", ROOT / "scripts/x86_64_boot_test.sh", "--timeout", "1800"],
        "uefi": ["bash", ROOT / "scripts/gce/uefi_boot_test.sh", OUT / "uefi-disk/work/disk.raw",
                 "--timeout", "1800"],
    }
    print("kernel: BIOS and UEFI boots under TCG tracing (several minutes)", flush=True)
    running = {}
    for name, cmd in commands.items():
        boot_env = dict(env, QEMU_EXTRA_ARGS=TRACE_ARGS.format(OUT / f"{name}.asm"),
                        SERIAL_OUT=str(OUT / f"{name}.serial"))
        with open(OUT / f"{name}.out", "w") as log:
            running[name] = subprocess.Popen([str(c) for c in cmd], env=boot_env,
                                             stdout=log, stderr=subprocess.STDOUT)
    failed = [name for name, proc in running.items() if proc.wait() != 0]
    if failed:
        sys.exit(f"boot failed: {failed} (see {OUT}/<boot>.out)")


class Image:
    """The bytes and instruction addresses of the kernel's .text section."""

    def __init__(self, path):
        sections = output(["readelf", "-SW", path])
        m = re.search(r" \.text\s+PROGBITS\s+([0-9a-f]+) ([0-9a-f]+) ([0-9a-f]+)", sections)
        self.base, offset, size = (int(g, 16) for g in m.groups())
        with open(path, "rb") as f:
            f.seek(offset)
            self.text = f.read(size)
        self.entry = int(re.search(r"Entry point address:\s+0x([0-9a-f]+)",
                                   output(["readelf", "-h", path]))[1], 16)
        dis = output(["objdump", "-d", "-w", "-j", ".text", path])
        self.instructions = [int(a, 16) for a in re.findall(r"^\s+([0-9a-f]+):\t", dis, re.M)]

    def holds(self, address, code):
        start = address - self.base
        return start >= 0 and self.text[start:start + len(code)] == code


def executed_addresses(trace, image):
    """Kernel addresses in a QEMU in_asm log. Firmware and GRUB reuse the same
    physical range, so nothing before the kernel's entry is counted, and every
    logged instruction must have the same bytes as the image (which also drops
    user programs)."""
    records = []
    for line in trace.open():
        if line.startswith("0x"):
            records.append([int(line.split(":")[0], 16), ""])
        elif line.startswith("OBJD-T:"):
            records[-1][1] += line.split()[1]
    records = [(a, bytes.fromhex(h)) for a, h in records]
    for i, (address, code) in enumerate(records[:-1]):
        following = records[i + 1]
        if (address == image.entry and image.holds(address, code)
                and following[0] == address + len(code) and image.holds(*following)):
            return {a for a, c in records[i:] if image.holds(a, c)}
    sys.exit(f"{trace}: kernel entry {image.entry:#x} never executed")


def relative(path):
    path = os.path.realpath(path)
    return str(Path(path).relative_to(ROOT)) if path.startswith(str(ROOT) + os.sep) else None


def source_lines(image):
    """address -> {(file, line)} for every first-party frame of its inline chain."""
    text = output(["addr2line", "-e", KERNEL, "-a", "-i", "-f"],
                  input="".join(f"{a:#x}\n" for a in image.instructions))
    wanted, names, lines, current, function = set(first_party_sources()), {}, {}, None, True
    for row in text.splitlines():
        if row.startswith("0x"):
            current, function = lines.setdefault(int(row, 16), set()), True
            continue
        if not function:
            file, _, number = row.split(" (discriminator")[0].rpartition(":")
            if file not in names:
                names[file] = relative(file) if file.startswith("/") else None
            if names[file] in wanted and number.isdigit() and int(number):
                current.add((names[file], int(number)))
        function = not function
    return lines


def function_lines(file, name):
    """Line range of the first `fn name` in file, by brace matching."""
    text = (ROOT / file).read_text()
    start = re.search(rf"\bfn {name}\b", text).start()
    depth = 0
    for m in re.compile(r"[{}]").finditer(text, start):
        depth += 1 if m[0] == "{" else -1
        if depth == 0:
            return range(text.count("\n", 0, start) + 1, text.count("\n", 0, m.start()) + 2)
    sys.exit(f"{file}: no body for fn {name}")


def validate(code, booted):
    failures, rows = 0, []
    for file, name, expected in CHECKS:
        span = function_lines(file, name)
        emitted = {n for n in code.get(file, ()) if n in span}
        hit = {n for n in booted.get(file, ()) if n in span}
        ok = bool(emitted) and bool(hit) == expected
        failures += not ok
        rows.append(f"| `{file}` `{name}` | {'run' if expected else 'not run'} "
                    f"| {len(hit)}/{len(emitted)} | {'ok' if ok else 'WRONG'} |")
    return failures, rows


# ---------------------------------------------------------------- report

def percent(part, whole):
    return f"{100 * part / whole:.1f}%" if whole else "-"


def report():
    image = Image(KERNEL)
    lines = source_lines(image)
    code, booted, per_boot = {}, {}, {}
    for address in image.instructions:
        for file, number in lines.get(address, ()):
            code.setdefault(file, set()).add(number)
    for name in BOOTS:
        executed = executed_addresses(OUT / f"{name}.asm", image)
        mine = {pair for a in executed for pair in lines.get(a, ())}
        per_boot[name] = len(mine)
        for file, number in mine:
            booted.setdefault(file, set()).add(number)
    host = host_lines()
    rows, totals, not_run = [], {}, []
    for file in sorted(code):
        k = booted.get(file, set())
        h = host.get(file, set()) & code[file]
        counts = (len(code[file]), len(k), len(h), len(k | h))
        group = "test and benchmark code" if re.search(r"/(tests\w*|testing|bench)\.rs$", file) else "other"
        for key in ("all", group):
            totals[key] = [a + b for a, b in zip(totals.get(key, [0] * 4), counts)]
        rows.append(f"| `{file}` | {counts[0]} | {counts[1]} | {counts[2]} | {counts[3]} "
                    f"| {percent(counts[3], counts[0])} |")
        missed = sorted(code[file] - k - h)
        if missed:
            not_run.append(f"- `{file}`: {ranges(missed, code[file])}")
    head = "| {} | lines with code | booted | host tests | combined | combined % |\n|---|--:|--:|--:|--:|--:|"
    summary = [f"| {key} | " + " | ".join(map(str, t)) + f" | {percent(t[3], t[0])} |"
               for key, t in totals.items()]
    none = [f"| `{f}` | {len((ROOT / f).read_text().splitlines())} | {len(host.get(f, ()))} |"
            for f in first_party_sources() if f not in code]
    failures, checks = validate(code, booted)
    commit = output(["git", "rev-parse", "--short", "HEAD"], cwd=ROOT).strip()
    md = "\n".join([
        f"Measured at commit {commit} (plus any uncommitted changes). Lines reached per boot: "
        + ", ".join(f"{n.upper()} {c}" for n, c in per_boot.items()) + ".",
        "", "### Totals", "", head.format("group"), *summary,
        "", "### Per file", "", head.format("file"), *rows,
        "", "### Source files with no code in the kernel image (not in the totals)", "",
        "| file | source lines | lines run by host tests |", "|---|--:|--:|", *none,
        "", "### Tool checks", "", "| function | expected | booted lines | result |", "|---|---|--:|---|", *checks,
        "", "### Lines never run", "", *not_run, ""])
    (OUT / "report.md").write_text(md)
    (OUT / "coverage.json").write_text(json.dumps({
        f: {"code": sorted(code[f]), "booted": sorted(booted.get(f, ())),
            "host": sorted(host.get(f, set()) & code[f])} for f in sorted(code)}))
    return md, totals["all"], failures


def ranges(missed, code):
    """Compress line numbers; a range spans lines that have no code at all."""
    order = {n: i for i, n in enumerate(sorted(code))}
    out, start, end = [], missed[0], missed[0]
    for n in missed[1:] + [None]:
        if n is not None and order[n] == order[end] + 1:
            end = n
            continue
        out.append(str(start) if start == end else f"{start}-{end}")
        start = end = n
    return ", ".join(out)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--reuse", action="store_true", help="only re-analyse the last run's traces")
    ap.add_argument("--md", type=Path, help="replace the generated section of this file")
    ap.add_argument("--min", type=float, default=0.0, help="fail if combined line coverage is below this percent")
    args = ap.parse_args()
    if not args.reuse:
        run_host()
        run_boots()
    md, total, failures = report()
    if args.md:
        begin, end = "<!-- coverage:begin -->", "<!-- coverage:end -->"
        text = args.md.read_text()
        head, rest = text.split(begin)
        args.md.write_text(f"{head}{begin}\n{md}{end}{rest.split(end)[1]}")
    print(f"line coverage: {total[3]}/{total[0]} = {percent(total[3], total[0])} "
          f"(booted {total[1]}, host {total[2]}); report: {OUT / 'report.md'}")
    if failures:
        sys.exit(f"{failures} tool check(s) failed; the numbers are not trustworthy")
    if 100 * total[3] < args.min * total[0]:
        sys.exit(f"line coverage is below the {args.min:g}% gate")


if __name__ == "__main__":
    main()

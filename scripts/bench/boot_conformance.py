#!/usr/bin/env python3
"""Boot-conformance checks over RunuX serial logs.

This is a RunuX-defined suite, not an industry standard. Each log is one boot
(BIOS, UEFI, KVM or GCE). Every check must pass; a missing line is a failure.

Usage:
  boot_conformance.py LOG [LOG ...]
Exit 0 only if every check passes on every log.
"""

import re
import sys
from pathlib import Path

HANDOFF = "long mode, Multiboot2 handoff"
FINISH = "[SUCCESS] RunuX x86_64 kernel finished its test run"


def cap_passed(text: str, cap: str) -> bool:
    return re.search(rf"\[CAP\] {cap} PASS\b", text) is not None


def checks(text: str) -> dict[str, bool]:
    handoff = text.find(HANDOFF)
    first_cap = text.find("[CAP]")
    return {
        "BC01 multiboot2_handoff_message": handoff >= 0,
        "BC02 handoff_before_tests": 0 <= handoff < first_cap,
        "BC03 multiboot2_info_valid": cap_passed(text, "C01"),
        "BC04 bootloader_identity": cap_passed(text, "C18"),
        "BC05 cpu_long_mode": cap_passed(text, "C03"),
        "BC06 firmware_memory_map": cap_passed(text, "C04"),
        "BC07 segments": cap_passed(text, "C08"),
        "BC08 timer_interrupts": cap_passed(text, "C11"),
        "BC09 pci_enumeration": cap_passed(text, "C15"),
        "BC10 acpi_tables": cap_passed(text, "C50"),
        "BC11 secondary_cpu": cap_passed(text, "C47"),
        "BC12 no_panic": "[PANIC]" not in text,
        "BC13 single_summary": text.count("[SUMMARY]") == 1,
        "BC14 clean_finish": text.count(FINISH) == 1,
    }


def main(argv: list[str]) -> int:
    if not argv:
        print(__doc__, file=sys.stderr)
        return 2
    ok = True
    for name in argv:
        path = Path(name)
        if not path.is_file():
            print(f"{name}: FAIL (log missing)")
            ok = False
            continue
        result = checks(path.read_text(errors="replace"))
        failed = [k for k, v in result.items() if not v]
        print(f"{name}: {len(result) - len(failed)}/{len(result)}")
        for key in failed:
            print(f"  FAIL {key}")
        ok = ok and not failed
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

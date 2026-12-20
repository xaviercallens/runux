#!/usr/bin/env python3
"""Check the lmbench-style rows of a RunuX boot with the `lmbench` command line.

This checks that every operation ran and verified its own result. It says
nothing about speed (see compare.py), and lmbench_lite is not lmbench.

Usage: lmbench_check.py LOG
"""

import re
import sys
from pathlib import Path

EXPECTED = (
    "lat_syscall_null lat_syscall_read lat_syscall_write lat_pipe lat_ctx_pipe_overhead "
    "lat_ctx_2p_0k lat_ctx_6p_0k lat_proc_fork_exit_wait lat_sig_install lat_sig_catch "
    "lat_mmap_file_64k lat_mmap_file_64k_touch lat_mmap_anon_1m_touch "
    "bw_mem_rd_32k bw_mem_wr_32k bw_mem_cp_32k bw_mem_rd_16m bw_mem_wr_16m bw_mem_cp_16m"
).split()


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    text = Path(sys.argv[1]).read_text(errors="replace")
    rows = dict(re.findall(r"LMB r (\w+) .* (ok|BAD)\s*$", text, re.M))
    passed = [n for n in EXPECTED if rows.get(n) == "ok"]
    for name in EXPECTED:
        if name not in passed:
            print(f"  FAIL {name}: {rows.get(name, 'missing')}")
    done = re.search(r"LMB done 0\s*$", text, re.M) is not None
    print(f"lmbench-style rows: {len(passed)}/{len(EXPECTED)} ok, done={done}")
    return 0 if done and len(passed) == len(EXPECTED) else 1


if __name__ == "__main__":
    sys.exit(main())

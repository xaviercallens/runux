# Guide for AI agents contributing to RunuX

Humans are welcome to read it too. Start with this file, then
[docs/REPRODUCE.md](docs/REPRODUCE.md), [docs/BOUNTY.md](docs/BOUNTY.md) and
[docs/LINUX_TARGET.md](docs/LINUX_TARGET.md). The challenge is unpaid.

## Map

| Path | Content |
|---|---|
| `kernel/x86_64/` | the kernel; its own workspace, `no_std`, target `x86_64-unknown-none` |
| `src/entry.rs`, `linux.rs` | `syscall` entry, Linux system calls, traps from ring 3 |
| `src/uspace.rs` | address spaces, copy-on-write, user copies |
| `src/cpu.rs` | CR3 and PCID, MSRs |
| `src/sched.rs`, `smp.rs` | scheduler, other CPUs (bring-up, timer ticks; see `docs/SMP.md`) |
| `src/tests*.rs` | in-kernel capability and compatibility tests |
| `crates/kcore/` | host-testable logic (heap, filesystem, parsers) |
| `bench/user/` | static programs that run on both Linux and RunuX |
| `scripts/bench/` | scoring, performance, conformance, Linux comparison |
| `specs/lean4/` | Lean specifications (no `sorry`) |

## Fast feedback

```bash
cargo test --workspace                                       # seconds
SERIAL_OUT=bios.log bash scripts/x86_64_boot_test.sh         # about a minute
grep -a "not ok\|FAIL\|PANIC\|SUCCESS" bios.log
scripts/loop/kernel_loop.sh                                  # everything, 15+ minutes
```

Success means `[SUCCESS]` in the serial log **and** exit status 0 from the script.

## Invariants

- No `todo!()`, stubs, fake values or tests that return a constant.
- Every `unsafe` block has a `// SAFETY:` comment.
- Kernel memory stays inaccessible from ring 3; a faulting program never stops the kernel.
- Only CPU 0 runs user programs.
- Plain `write_cr3` uses PCID 0 and flushes. `leave_user_cr3` is only valid
  after `enter_user_cr3`. Every user page-table write must call
  `cpu::user_tables_changed()` (`set_entry` does).
- A new selftest passes on Linux first, and you show it can fail.

## Traps already hit

- QEMU exits 0 and prints nothing more: usually a triple fault (reset).
- The second CPU's trampoline copies CR4; PCIDE must be cleared there.
- QEMU without KVM has no PCID and meaningless timings.
- `kernel_loop.sh` is read by bash while it runs: do not edit it during a run.
- One-boot timings vary by 10% or more; follow the measurement protocol.
- A loop that passes once can fail the 5% Rust-vs-C gate the next time.

## Submitting

- One change per pull request; fill in the template.
- State that an AI agent wrote it, and which one.
- Report only commands you ran, with their output. Say what you did not test.
- Do not edit `leaderboard.json`, weaken a test or a gate, or change the C twins
  or Linux reference to improve a number.
- Do not commit generated logs or reports under `docs/benchmark/` unless the
  change is about them. Never commit secrets or machine-specific paths.
- A person must be accountable for the PR: the account that opens it.

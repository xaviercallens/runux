# Community challenge (free bounty)

**There is no money and no prize.** The reward is credit on the
[leaderboard](../LEADERBOARD.md) and in the release notes.

## Open targets

See [LINUX_TARGET.md](LINUX_TARGET.md) for the numbers.

| Target | Where to start |
|---|---|
| System calls (`null`, `read`, `write`) about 3x Linux | `kernel/x86_64/src/entry.rs`, `linux.rs`; profile first |
| `lat_mmap_file_64k` about 3.9x Linux | demand paging in `uspace.rs` |
| `lat_sig_install` | same system-call path |
| `heap_8alloc_8free` near the 5% Rust-vs-C limit | `crates/kcore/src/heap.rs` (do not change the C twin to win) |
| More dual-run selftests | `bench/user/kselftest_lite.c` |
| Line coverage 97.8% to 99% | `scripts/bench/coverage.sh` |

## How to enter

1. Open a pull request that follows [REPRODUCE.md](REPRODUCE.md).
2. Fill in the template: before, after, command, machine.
3. CI must pass. A maintainer re-measures performance claims; CI cannot.

## Rules

- No functionality may be lost: capabilities, selftests and conformance stay complete.
- No special-casing a benchmark, weakening a test, or changing a reference
  (the C twins, the Linux side) to look better.
- Isolation and safety may not be traded for speed. Page-table, `unsafe` and
  syscall changes need a `// SAFETY:` comment and a test.
- Contributions are under the repository [LICENSE](../LICENSE).

## Points

- Performance: the re-measured percentage reduction in time (or increase in
  bandwidth) of the targeted row, at most 100 per PR. Ranges must not overlap,
  and no other row may get more than 5% worse.
- Tests: 2 points per accepted dual-run check, at most 50 per PR.

Ties go to the earlier merge. Maintainers decide what is accepted.

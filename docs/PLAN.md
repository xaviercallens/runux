# Improvement plan

Each step is kept only if capabilities, selftests and conformance stay complete.

| # | Goal | Measure of success | State |
|---|---|---|---|
| 1 | Insert-only hash table with bounded worst case | host tests; `hashbench` | built, not used by the kernel |
| 2 | Dual-VM run against Linux | `scripts/bench/dual_run.sh`: selftests match | done: 39/39, 10 of 19 rows won |
| 3 | System calls from about 3x Linux to 1.5x | dual run, `lat_syscall_*` | profile first |
| 4 | Demand paging for file `mmap` (3.7x Linux) | `lat_mmap_file_64k` at most 1.0x | page cache instead: 0.98x, within noise (see LINUX_GAP.md) |
| 5 | Client calls into a running guest | a request loop over serial or virtio | open: RunuX has no TCP/UDP |
| 6 | More dual-run selftests; coverage 99% | checks pass on both | open |

## Step 1: funnel hashing (`crates/kcore/src/funnel.rs`)

From [arXiv 2501.02305](https://arxiv.org/abs/2501.02305). With the table
`1 - d` full: funnel hashing is greedy with worst-case expected probes
O(log² 1/d); elastic hashing is not greedy, with O(1) amortized and O(log 1/d)
worst-case expected. Neither supports deletion. Summaries that give (log x)² to
elastic hashing mix the two up.

`cargo run --release -p kcore --example hashbench`, one run on an i7-4930MX,
1,048,576 slots. Probes count slots inspected.

| Load | Table | Hit probes mean/max | Miss probes mean/max | Hit ns | Miss ns |
|---|---|---|---|---|---|
| 87.5% | funnel | 17.4 / 62 | 56.4 / 63 | 988 | 2673 |
| 87.5% | linear | 4.6 / 819 | 33.1 / 860 | 225 | 490 |
| 98.4% | funnel | 40.9 / 208 | 201.7 / 209 | 1114 | 3769 |
| 98.4% | linear | 31.3 / 16458 | 1776.4 / 18076 | 333 | 7395 |

**Conclusion.** Linear probing is faster on a hit at every load tested. Funnel
hashing bounds the worst case (209 probes against 18,076) and is faster on a
miss only at very high load. Use it only for a fixed, insert-only table where
the worst case matters more than the average. The kernel has no hash table
today, so nothing was replaced. Elastic hashing is not implemented.

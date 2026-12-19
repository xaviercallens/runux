# RunuX and Linux on Compute Engine

One run of `scripts/gce/linux_compare_gce.sh --runs 5` on 2026-12-19, using
`e2-micro` VMs in `us-central1-a` and the same benchmark binary as
[LINUX_COMPARISON.md](LINUX_COMPARISON.md), where its method and what RunuX
leaves out are described. It is lmbench-style, not lmbench.

- RunuX: **one boot**. Linux: Debian 12, kernel 6.1.0-58-cloud-amd64, five runs
  pinned to CPU 0, with that distribution's default mitigations.
- The two ran on separate VMs, which may be on different physical hosts, and
  `e2-micro` is a shared-core machine. Treat small differences as noise.
- A lower time does not make RunuX the better kernel: it does far less per
  operation and applies no speculative-execution mitigation.
- Times are not converted to a common clock. The guests' TSC calibrations
  differ by about 0.24%.
- Raw rows: [benchmark/logs/lmbench-gce](benchmark/logs/lmbench-gce).

| Operation | unit | RunuX (1 runs) | Linux (5 runs) | RunuX vs Linux |
|---|---|---|---|---|
| lat_syscall_null | ns | 525.0 [525.0..525.0] iqr 1.2 | 823.6 [816.9..861.9] iqr 6.0 | 0.64x the time |
| lat_syscall_read | ns | 675.4 [675.4..675.4] iqr 5.6 | 942.1 [932.4..1,036] iqr 7.5 | 0.72x the time |
| lat_syscall_write | ns | 613.0 [613.0..613.0] iqr 5.0 | 894.3 [887.5..1,004] iqr 21.7 | 0.69x the time |
| lat_pipe | ns | 3,239 [3,239..3,239] iqr 16.6 | 7,453 [7,437..8,852] iqr 225.1 | 0.43x the time |
| lat_ctx_pipe_overhead | ns | 1,391 [1,391..1,391] iqr 15.0 | 2,065 [2,052..2,078] iqr 14.7 | 0.67x the time |
| lat_ctx_2p_0k | ns | 220.5 [220.5..220.5] iqr 6.5 | 1,648 [1,628..1,655] iqr 219.1 | 0.13x the time |
| lat_ctx_6p_0k | ns | 191.3 [191.3..191.3] iqr 2.9 | 3,369 [3,327..3,394] iqr 78.4 | 0.06x the time |
| lat_proc_fork_exit_wait | ns | 15,880 [15,880..15,880] iqr 96.8 | 51,978 [51,579..52,818] iqr 1,457 | 0.31x the time |
| lat_sig_install | ns | 647.6 [647.6..647.6] iqr 11.4 | 873.4 [855.8..14,203] iqr 8.8 | 0.74x the time |
| lat_sig_catch | ns | 1,557 [1,557..1,557] iqr 8.8 | 2,942 [2,924..2,997] iqr 24.6 | 0.53x the time |
| lat_mmap_file_64k | ns | 10,326 [10,326..10,326] iqr 233.9 | 4,146 [4,057..6,090] iqr 174.1 | 2.49x the time |
| lat_mmap_file_64k_touch | ns | 14,513 [14,513..14,513] iqr 144.0 | 13,340 [12,669..15,540] iqr 287.4 | 1.09x the time (ranges overlap) |
| lat_mmap_anon_1m_touch | ns | 142,986 [142,986..142,986] iqr 691.7 | 547,616 [544,922..7,403,799] iqr 6,166 | 0.26x the time |
| bw_mem_rd_32k | MB/s | 41,844 [41,844..41,844] iqr 607 | 41,902 [40,809..42,199] iqr 365 | 1.00x the bandwidth (ranges overlap) |
| bw_mem_wr_32k | MB/s | 38,280 [38,280..38,280] iqr 430 | 38,549 [2,305..40,238] iqr 344 | 0.99x the bandwidth (ranges overlap) |
| bw_mem_cp_32k | MB/s | 26,842 [26,842..26,842] iqr 203 | 26,682 [26,593..26,747] iqr 325 | 1.01x the bandwidth |
| bw_mem_rd_16m | MB/s | 16,051 [16,051..16,051] iqr 3,771 | 21,230 [19,439..22,214] iqr 1,709 | 0.76x the bandwidth |
| bw_mem_wr_16m | MB/s | 12,232 [12,232..12,232] iqr 1,633 | 18,320 [12,660..20,377] iqr 2,751 | 0.67x the bandwidth |
| bw_mem_cp_16m | MB/s | 6,214 [6,214..6,214] iqr 311 | 6,471 [5,879..7,172] iqr 443 | 0.96x the bandwidth (ranges overlap) |
sha256 586d27bf594f2b5112dc0bb4fb3165fee4da6e8b0b9b4bbe1ff9f77ed837a884: identical in all 6 runs

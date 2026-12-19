# Rust vs C, like for like (gce)

Median cycles per operation, 31 samples; brackets give the ~95% interval of the median.
Positive difference means Rust is slower.

| Operation | C (gcc -O2) | RunuX Rust | Difference | Within limit |
|---|---|---|---|---|
| frame_alloc_free | 1722.6 [1717.2, 1733.5] | 1083.2 [1080.6, 1086.2] | -37.1% | yes |
| heap_8alloc_8free | 146.2 [146.2, 146.4] | 149.2 [149.2, 149.4] | +2.0% | yes |
| queue_2push_2pop | 18.8 [18.8, 18.8] | 20.6 [20.6, 20.6] | +9.6% | yes |
| page_map_unmap | 820.4 [818.9, 824.1] | 812.8 [809.7, 816.8] | -0.9% | yes |
| mem_read_64k | 8625.2 [8617.3, 8736.4] | 7078.8 [7048.7, 7148.8] | -17.9% | yes |
| spinlock_lock_unlock | 35.1 [35.1, 35.1] | 35.1 [35.1, 35.1] | -0.1% | yes |

Geometric mean: -8.9%. Worst: +9.6%. Limit: +20% per operation. **PASS**

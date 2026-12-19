# Rust vs C, like for like (kvm)

Median cycles per operation, 31 samples; brackets give the ~95% interval of the median.
Positive difference means Rust is slower.

| Operation | C (gcc -O2) | RunuX Rust | Difference | Within limit |
|---|---|---|---|---|
| frame_alloc_free | 2682.3 [2670.6, 2692.9] | 2031.3 [2018.9, 2036.7] | -24.3% | yes |
| heap_8alloc_8free | 376.6 [339.0, 377.3] | 383.1 [382.0, 384.2] | +1.7% | yes |
| queue_2push_2pop | 65.7 [65.6, 65.7] | 64.9 [64.8, 65.0] | -1.2% | yes |
| page_map_unmap | 2277.0 [2240.0, 2283.6] | 2274.5 [2271.3, 2279.5] | -0.1% | yes |
| mem_read_64k | 26391.4 [26249.9, 26571.6] | 20433.3 [20345.8, 20628.2] | -22.6% | yes |
| spinlock_lock_unlock | 119.4 [81.5, 119.8] | 119.0 [81.4, 119.4] | -0.3% | yes |

Geometric mean: -8.5%. Worst: +1.7%. Limit: +20% per operation. **PASS**

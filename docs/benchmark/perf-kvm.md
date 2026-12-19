# Rust vs C, like for like (kvm)

Median cycles per operation, 31 samples; brackets give the ~95% interval of the median.
Positive difference means Rust is slower.

| Operation | C (gcc -O2) | RunuX Rust | Difference | Within limit |
|---|---|---|---|---|
| frame_alloc_free | 2625.1 [2624.1, 2628.3] | 1975.3 [1973.0, 2011.4] | -24.8% | yes |
| heap_8alloc_8free | 339.4 [339.0, 377.4] | 383.7 [382.5, 385.1] | +13.1% | yes |
| queue_2push_2pop | 65.7 [65.7, 65.8] | 65.0 [64.9, 65.0] | -1.2% | yes |
| page_map_unmap | 2271.9 [2236.6, 2278.0] | 2154.2 [2152.6, 2155.5] | -5.2% | yes |
| mem_read_64k | 26279.1 [26261.1, 26403.1] | 20375.1 [20357.7, 20485.0] | -22.5% | yes |
| spinlock_lock_unlock | 119.5 [82.2, 119.9] | 119.2 [81.5, 119.5] | -0.3% | yes |

Geometric mean: -7.7%. Worst: +13.1%. Limit: +20% per operation. **PASS**

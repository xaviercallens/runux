# Rust vs C, like for like (kvm)

Median cycles per operation, 201 short samples; brackets give the ~95% interval of the median.
Positive difference means Rust is slower.

| Operation | C (gcc -O2) | RunuX Rust | Difference | Within limit |
|---|---|---|---|---|
| frame_alloc_free | 1086.0 [1083.0, 1087.0] | 831.0 [830.0, 833.0] | -23.5% | yes |
| heap_8alloc_8free | 148.6 [148.2, 149.0] | 156.3 [154.4, 157.6] | +5.2% | **NO** |
| queue_2push_2pop | 27.6 [27.5, 27.6] | 27.0 [26.9, 27.0] | -2.0% | yes |
| page_map_unmap | 957.0 [955.0, 959.0] | 979.0 [977.0, 982.0] | +2.3% | yes |
| mem_read_64k | 15620.0 [15560.0, 15648.0] | 10404.0 [10340.0, 10636.0] | -33.4% | yes |
| spinlock_lock_unlock | 49.2 [49.1, 49.3] | 48.3 [48.2, 48.4] | -1.9% | yes |

Geometric mean: -10.1%. Worst: +5.2%. Limit: +5% per operation. **FAIL**

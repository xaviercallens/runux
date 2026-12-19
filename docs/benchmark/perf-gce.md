# Rust vs C, like for like (gce)

Median cycles per operation, 31 samples; brackets give the ~95% interval of the median.
Positive difference means Rust is slower.

| Operation | C (gcc -O2) | RunuX Rust | Difference | Within limit |
|---|---|---|---|---|
| frame_alloc_free | 1724.5 [1716.3, 1737.5] | 1082.6 [1080.6, 1085.0] | -37.2% | yes |
| heap_8alloc_8free | 145.9 [145.9, 147.9] | 149.2 [149.2, 151.3] | +2.2% | yes |
| queue_2push_2pop | 18.8 [18.8, 18.8] | 22.0 [22.0, 22.1] | +17.4% | yes |
| page_map_unmap | 828.7 [827.4, 833.3] | 781.5 [780.7, 783.3] | -5.7% | yes |
| mem_read_64k | 8620.9 [8612.1, 8726.7] | 7018.8 [6999.7, 7063.7] | -18.6% | yes |
| spinlock_lock_unlock | 35.1 [35.1, 35.1] | 35.1 [35.1, 35.1] | -0.1% | yes |

Geometric mean: -8.7%. Worst: +17.4%. Limit: +20% per operation. **PASS**

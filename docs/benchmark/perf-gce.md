# Rust vs C, like for like (gce)

Median cycles per operation, 201 short samples; brackets give the ~95% interval of the median.
Positive difference means Rust is slower.

| Operation | C (gcc -O2) | RunuX Rust | Difference | Within limit |
|---|---|---|---|---|
| frame_alloc_free | 1718.0 [1718.0, 1718.0] | 1087.5 [1087.0, 1091.5] | -36.7% | yes |
| heap_8alloc_8free | 147.8 [147.7, 147.8] | 151.9 [151.0, 151.9] | +2.8% | yes |
| queue_2push_2pop | 19.0 [19.0, 19.1] | 19.8 [19.8, 19.8] | +4.2% | yes |
| page_map_unmap | 768.0 [764.5, 768.0] | 772.5 [772.5, 773.0] | +0.6% | yes |
| mem_read_64k | 8654.0 [8646.0, 8662.0] | 7074.0 [7066.0, 7086.0] | -18.3% | yes |
| spinlock_lock_unlock | 35.5 [35.5, 35.5] | 35.6 [35.6, 35.6] | +0.3% | yes |

Geometric mean: -9.2%. Worst: +4.2%. Limit: +10% per operation. **PASS**

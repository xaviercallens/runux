# Rust vs C, like for like (kvm)

Median cycles per operation, 201 short samples; brackets give the ~95% interval of the median.
Positive difference means Rust is slower.

| Operation | C (gcc -O2) | RunuX Rust | Difference | Within limit |
|---|---|---|---|---|
| frame_alloc_free | 1083.0 [1083.0, 1083.0] | 826.0 [826.0, 826.0] | -23.7% | yes |
| heap_8alloc_8free | 200.5 [156.8, 206.7] | 204.6 [164.6, 211.8] | +2.1% | yes |
| queue_2push_2pop | 32.1 [31.7, 32.5] | 32.8 [32.2, 33.3] | +2.2% | yes |
| page_map_unmap | 890.0 [890.0, 890.0] | 911.0 [911.0, 911.0] | +2.4% | yes |
| mem_read_64k | 10736.0 [10712.0, 10760.0] | 8456.0 [8448.0, 8460.0] | -21.2% | yes |
| spinlock_lock_unlock | 43.8 [43.5, 44.0] | 43.4 [43.4, 43.4] | -0.9% | yes |

Geometric mean: -7.3%. Worst: +2.4%. Limit: +5% per operation. **PASS**

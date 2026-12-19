# Rust vs C, like for like (gce)

Median cycles per operation, 31 samples; brackets give the ~95% interval of the median.
Positive difference means Rust is slower.

| Operation | C (gcc -O2) | RunuX Rust | Difference | Within limit |
|---|---|---|---|---|
| frame_alloc_free | 1185.2 [1181.1, 1190.0] | 893.7 [893.4, 897.0] | -24.6% | yes |
| heap_8alloc_8free | 157.5 [156.8, 159.3] | 173.6 [171.8, 174.4] | +10.2% | yes |
| queue_2push_2pop | 25.7 [24.8, 26.8] | 29.2 [29.1, 29.3] | +13.6% | yes |
| page_map_unmap | 672.0 [668.0, 673.1] | 662.4 [656.8, 663.6] | -1.4% | yes |
| mem_read_64k | 13110.5 [12956.1, 13129.8] | 8996.0 [8995.5, 9103.4] | -31.4% | yes |
| spinlock_lock_unlock | 46.8 [46.8, 46.8] | 46.2 [46.2, 46.2] | -1.2% | yes |

Geometric mean: -7.4%. Worst: +13.6%. Limit: +20% per operation. **PASS**

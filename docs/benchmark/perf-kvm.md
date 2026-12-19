# Rust vs C, like for like (kvm)

Median cycles per operation, 31 samples; brackets give the ~95% interval of the median.
Positive difference means Rust is slower.

| Operation | C (gcc -O2) | RunuX Rust | Difference | Within limit |
|---|---|---|---|---|
| frame_alloc_free | 2756.5 [2690.5, 2869.0] | 2040.3 [2029.0, 2490.0] | -26.0% | yes |
| heap_8alloc_8free | 378.1 [350.4, 381.6] | 388.7 [388.2, 397.9] | +2.8% | yes |
| queue_2push_2pop | 65.8 [65.8, 65.9] | 65.1 [65.0, 69.5] | -1.1% | yes |
| page_map_unmap | 2157.9 [2102.6, 2345.7] | 2158.9 [2151.2, 2333.8] | +0.0% | yes |
| mem_read_64k | 28643.9 [27063.0, 30180.8] | 20596.6 [20406.0, 21733.9] | -28.1% | yes |
| spinlock_lock_unlock | 119.4 [83.2, 119.9] | 116.7 [82.7, 119.6] | -2.3% | yes |

Geometric mean: -10.1%. Worst: +2.8%. Limit: +20% per operation. **PASS**

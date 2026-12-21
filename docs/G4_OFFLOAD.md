# G4: offload from a RunuX guest to the host

Step G4 of [CHANTIER_GPU_TPU.md](CHANTIER_GPU_TPU.md). A program in a RunuX
guest sends INT8 matrix products to a server on the host and checks every
result, bit for bit, against `kcore::int8::matmul_i8` computed in the guest.

**The server computes on the host CPU. It is not an accelerator.** No GPU and
no TPU is used. What is measured is the cost of the round trip through the
guest's network path; the figures below say nothing about how fast a GPU
would be, only how much a GPU would have to win to pay for the trip.

## What runs

| Part | Where | File |
|---|---|---|
| Protocol, server logic, client logic, unit tests | host and guest | `tools/offload/src/lib.rs` |
| Server (`offload-server`) | host, one CPU | `tools/offload/src/bin/offload_server.rs` |
| Client (`offload-guest`) | RunuX boot module, static, linked at 0x400000 | `tools/offload/src/bin/offload_guest.rs` |
| Boot mode `offload=PORT` | kernel | `kernel/x86_64/src/main.rs`, `tests_linux.rs::offload_client` |
| `SO_RCVTIMEO` (`setsockopt`) and the receive timeout | kernel | `kernel/x86_64/src/linux.rs` |
| Driver | host | `scripts/g4_offload.sh` |

Transport: UDP through QEMU user networking (slirp). RunuX has UDP but no
virtio-vsock. The guest sends to 10.0.2.2:PORT, which slirp delivers to
127.0.0.1:PORT on the host; no port forward, tap device or root is needed.

Protocol (`lib.rs` has the byte layout): a request is `a` (`m x k`, `i8`)
then `b` (`n x k`, `i8`, the layout of `kcore::int8::matmul_i8`), cut into
1400-byte chunks behind a 16-byte header; the result `c` (`m x n`, `i32`) is
cut the same way. Shapes up to 64 x 64 x 64: 6 request datagrams and 12 result
datagrams. Losses are repaired by the client: after 20 ms without a datagram
it sends `Poll` with the bitmap of result chunks it holds; the server sends
the missing result chunks, or, if it has not got the whole request, `Missing`
with the bitmap of request chunks it holds, and the client sends those again.
No authentication: local network only.

The server's product (`server_matmul`) is written separately from `kcore`
(right-hand side transposed first, the inner loop over a row of the output),
so the comparison checks two implementations. With `|a|, |b| <= 128` and
`k <= 64` no sum overflows `i32`, so the order of the additions cannot change a
result: bit-exact is the only acceptable outcome.

### Kernel change

Rust's `UdpSocket::set_read_timeout` calls `setsockopt(SOL_SOCKET,
SO_RCVTIMEO)`, which RunuX refused (unknown system call 54), and `recvfrom`
waited for ever, so a lost datagram could not be retried. `setsockopt` now
accepts `SO_RCVTIMEO` (per open-file description; 0 waits for ever, a negative
time does not wait, `tv_usec` out of range gives `EDOM`, a short value
`EINVAL`, any other option `ENOPROTOOPT`, as Linux), and `recvfrom` returns
`EAGAIN` when the time has passed. Five checks in `bench/user/kselftest_lite.c`
cover it; they pass on Linux too.

## Tests

- `cargo test -p runux-offload` (part of `cargo test --workspace`, so CI):
  `server_matmul` equals `kcore` on 300 random shapes and on the extreme
  values; header and chunk reassembly reject malformed input; the server
  recovers from lost request and result chunks (driven without sockets); the
  server forgets the oldest of `SERVER_MEMORY` requests; and a loopback test
  with real UDP sockets loses every 5th datagram received by the server and
  every 7th it sends, and still gets 60 bit-exact products, with polls and
  resent chunks counted.
- `scripts/g4_offload.sh`: boots RunuX under QEMU/KVM with the client as boot
  module. Three boots with injected losses (the server drops every 13th
  datagram received and every 17th sent), then seven boots without, for
  timing. Each boot checks 100 random products (the first 64 x 64 x 64,
  the others of random shape up to that) and fails unless all are exact.

## Results

`scripts/g4_offload.sh --cpu 5 --server-cpu 6` on 2026-12-21: VM pinned to one
host CPU, server to another, KVM, `-cpu host`, 512 MB. The host is a shared,
loaded machine (1-minute load 2.8 to 7.5 during the run).

**Correctness: 10 of 10 boots bit-exact, 100 of 100 random products each**
(a different seed per boot, printed in the log; the first product of each
boot is 64 x 64 x 64), and the timing samples were checked too.

| boots | injected losses | exact | guest polls (per boot) | request chunks resent | datagrams dropped by the server, in/out |
|---|---|---|---|---|---|
| 3 | every 13th received, every 17th sent | 100/100 each | 43-47 | 19-20 | 53-55 / 59-60 |
| 7 | none | 100/100 each | 0 | 0 | 0 / 0 |

No datagram was lost without injection, so the retries were exercised only
by the injected losses (and by the loopback unit test).

**Timing** (7 boots without losses, 31 samples per shape and boot, local and
offload alternating within a boot; median over boots of the per-boot medians,
range of the per-boot medians in brackets). "Local" is
`kcore::int8::matmul_i8` in the RunuX guest, one core, plain x86-64 code (no
AVX: RunuX does not enable it). "Offload" is one request in flight, from the
first datagram sent to the last result chunk received.

| shape | local µs | offload µs | local GMAC/s | offload GMAC/s | offload / local |
|---|---|---|---|---|---|
| 8x8x8 | 1.90 (1.89-1.91) | 1016.7 (1012.0-1020.1) | 0.270 | 0.001 | 535 |
| 16x16x16 | 9.54 (9.53-9.55) | 372.6 (368.0-400.6) | 0.429 | 0.011 | 39 |
| 32x32x32 | 45.86 (45.82-45.91) | 1304.6 (639.7-1579.1) | 0.715 | 0.025 | 28 (14-34) |
| 64x64x64 | 284.94 (284.37-284.96) | 2712.0 (2694.0-2735.9) | 0.920 | 0.097 | 9.5 |

Empty round trip (`Hello`/`Welcome`): median 979 µs (per-boot medians
976-1513 µs; single samples from 203 µs).

What these numbers say and do not say:

- Offloading to the host CPU is slower than computing in the guest at every
  shape measured, 9.5 to 535 times. Expected: the server is the same kind of
  CPU, and the transport costs far more than a 64 x 64 x 64 product.
- The round trip is bimodal: samples fall near 0.2-0.4 ms or near 1 ms and
  above, and which mode dominates changes with the shape (8x8x8 is slower than
  16x16x16) and, for 32x32x32, from boot to boot (the 640-1579 µs range). The
  cause was not found; QEMU's user-network event loop and RunuX's polled
  receive path are candidates. For 32x32x32 this noise is as large as the
  differences between shapes. The local timings are stable (ranges under 1%).
- The same client run as a Linux process against the same server over the
  host loopback (one informal run, not pinned, not repeated) gave a 41 µs
  median empty round trip and 543 µs for 64x64x64: most of the guest's
  round trip is the VM's network path, not the protocol.
- Throughput here is one request in flight. Several requests in flight would
  hide part of the latency; not measured.

## How this maps to a real GPU path

Unchanged on the guest side: the request and result format, the retry
protocol and the bit-for-bit check against `kcore` (an INT8 product with
`i32` accumulation is exact on a GPU too: the tensor-core IMMA instructions
of a T4 or an RTX accumulate in `i32`).

What would change:

1. **Server compute.** `server_matmul` is replaced by a GPU kernel: CUDA
   `cublasGemmEx` with `CUDA_R_8I` inputs and `CUDA_R_32I` output, or a
   Burn/CubeCL or Candle kernel from Rust, on the T4 or an RTX card reserved
   for the run. The server would batch requests: a 64 x 64 x 64 product is
   262 144 multiply-adds, far too small to fill a GPU, and the launch and
   PCIe copies cost several microseconds each; batches of thousands of such
   products, or much larger shapes, are what a GPU is for. The bit-exact check
   stays.
2. **Transport.** UDP through slirp copies every datagram through QEMU's
   user-space network stack. A real path would use virtio-vsock (needs a
   vsock driver in RunuX; `virtio-drivers` has one) or a shared-memory ring
   (ivshmem, or a virtio device of its own), so that `a`, `b` and `c` cross
   the VM boundary without a network stack. With shared memory the host could
   copy straight from guest memory to the GPU (pinned pages, DMA), and the
   chunking and retries of this protocol would go: a ring does not lose
   messages.
3. **Accelerator inside the guest.** Passing the GPU itself to RunuX (VFIO)
   is out of scope (CHANTIER_GPU_TPU.md): the host keeps the vendor driver.
   virtio-gpu (G5) is the standard device for the other direction.
4. **TPU.** Same protocol, server on a TPU VM through JAX/PJRT. Paid: not run.
5. **Security.** This server trusts the guest and the local network; a real
   service would bound memory per client (the server here remembers at most
   1024 requests) and authenticate the channel.

The ROADMAP question for G4 is the break-even size: offload pays when the
accelerator saves more than the round trip. The round trip measured here
gives the guest-side part of that threshold; the GPU side is not measured.

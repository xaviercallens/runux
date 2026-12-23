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
| Server (`offload-server`) | host, one CPU or several (`--threads`, G4b) | `tools/offload/src/bin/offload_server.rs` |
| Client (`offload-guest`) | RunuX boot module, static, linked at 0x400000 | `tools/offload/src/bin/offload_guest.rs` |
| Boot mode `offload=PORT[,ARG...]` | kernel | `kernel/x86_64/src/main.rs`, `tests_linux.rs::offload_client` |
| `SO_RCVTIMEO` (`setsockopt`) and the receive timeout | kernel | `kernel/x86_64/src/linux.rs` |
| Product split over the guest's CPUs, boot mode `g4local=D:D:...` (G4b) | kernel | `kernel/x86_64/src/smp_rows.rs` |
| Drivers | host | `scripts/g4_offload.sh` (G4), `scripts/g4b_crossover.sh` (G4b) |

Transport: UDP through QEMU user networking (slirp). RunuX has UDP but no
virtio-vsock. The guest sends to 10.0.2.2:PORT, which slirp delivers to
127.0.0.1:PORT on the host; no port forward, tap device or root is needed.

Protocol (`lib.rs` has the byte layout): a request is `a` (`m x k`, `i8`)
then `b` (`n x k`, `i8`, the layout of `kcore::int8::matmul_i8`), cut into
1400-byte chunks behind a 20-byte header; the result `c` (`m x n`, `i32`) is
cut the same way. Shapes up to 512 x 512 x 512 since G4b: 375 request
datagrams and 749 result datagrams (64 x 64 x 64: 6 and 12). Both directions
go in bursts of at most `window` chunks (chosen by the client, 32 by default,
carried in every header); the last datagram of a burst is flagged, and the
receiver answers it with the bitmap of the chunks it holds (`Missing` from the
server, `Poll` from the client), after which the sender sends the next burst:
the chunks still missing first, then new ones. At most one burst is in
flight. Losses are repaired the same way: after 20 ms without a datagram the
client sends `Poll` with the bitmap of result chunks it holds; the server
sends the next burst of missing result chunks, or, if it has not got the
whole request, `Missing` with the bitmap of request chunks it holds. Polls
sent while the server was computing arrive together; the server answers the
first and ignores repeats holding no more than it within 5 ms, and the client
answers a burst only if it brought something new, so duplicate bursts do not
multiply. No authentication: local network only. (G4, measured below with
the protocol of that day, had a 16-byte header, no window and 64 x 64 x 64 at
most; its tables were not re-measured.)

The server's product (`server_matmul_threads`) is written separately from
`kcore` (right-hand side transposed first, four rows of the output at a time,
products in `i16`, sums in `i32`, rows split into one block per thread), so the
comparison checks two implementations. With `|a|, |b| <= 128` and
`k <= 512` no sum overflows `i32` (at most `2^23`), so neither the order of the
additions nor the split can change a result: bit-exact is the only acceptable
outcome.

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
4. **TPU.** Same protocol, server on a TPU VM. Prepared but not run: a
   Python server with the same protocol computing with torch, CPU or
   TorchTPU ([below](#tpu-preparation-a-python-server-with-the-same-protocol)).
5. **Security.** This server trusts the guest and the local network; a real
   service would bound memory per client (the server here remembers at most
   1024 requests) and authenticate the channel.

The ROADMAP question for G4 is the break-even size: offload pays when the
accelerator saves more than the round trip. The round trip measured here
gives the guest-side part of that threshold; the GPU side is not measured.

## G4b: larger shapes, a multi-threaded server, and the guest's other CPUs

2026-12-22. Question: can offloading to the host beat computing in the
guest at all, and from which size? G4 said no up to 64 x 64 x 64. G4b
extends the shapes to 512 x 512 x 512, adds a server that uses several host
CPUs, and measures local compute on every CPU of the guest.

**Answer: yes, from 256 x 256 x 256 (between 192 and 256) at host load
1.8-3.5, against the guest computing on one CPU with `kcore`; on a loaded
host (load 7-16) the crossover moves to about 512 x 512 x 512, so where it
lies depends on the host's load (see *Loaded host* below). Against the guest using its four CPUs,
the crossover moves to 448 x 448 x 448 (384 is a tie). Both crossovers come
from the host's faster code and its extra cores, not from a cheap transport:
the transport alone of a 192-cube takes 86% of the time of its whole local
product, and with a local product as fast as the host's there would be no
crossover up to 512.** The
server is still the host CPU, not an accelerator.

### What was added

- Protocol: 16-bit chunk indices and counts, variable-length bitmaps,
  bursts of a bounded window (above), shapes up to 512, server memory bounded
  by bytes too (64 MiB) as well as by entries (1024).
- Server: `--threads T` splits the rows of `c` into blocks, one per thread
  (`std::thread::scope`); a product smaller than 2^18 multiply-adds per
  thread uses fewer. It prints the compute time of every product, so the
  offload time can be split into compute and transport.
  `scripts/g4b_crossover.sh` builds the server with `-C target-cpu=native`
  (AVX2 on this host): it is a host program, as a GPU service would be. The
  guest is built for plain x86-64 (RunuX enables SSE, not AVX).
- Guest: `--large D:D:...` times square products: inputs drawn from the seed
  and the shape (`bench_inputs`), local and offload alternating, which goes
  first alternating too; every result, local and offloaded, compared with the
  first local one, and the FNV-1a digest of that result printed. The host
  recomputes each digest from the seed with `kcore`
  (`offload-guest --digests`), and the script fails if one differs.
- Kernel: `offload=PORT,ARG,...` passes further words to the client.
  `smp_rows.rs` splits one product by rows over CPU 0 and the APs: a second
  per-CPU slot beside H5b's (whose jobs take no input data) carries the
  addresses of a block of rows of `a`, `b` and `c`, with the slot protocol of
  `kcore::job::step` as the ownership rule (the AP alone writes its rows of
  `c` from `POSTED` until CPU 0 takes `DONE` back; a job not yet started is
  withdrawn and computed by CPU 0; a running one is waited for without limit).
  Buffers are identity-mapped frames. Boot mode `g4local=D:D:...` times each
  shape on CPU 0 alone and on every CPU, alternated, 7 trials; every result
  is compared with the one-CPU result, and its digest is recomputed on the
  host (`offload-guest --job-digests`). The C47 boot test runs it on 16 and 37
  (ragged blocks) in every boot. With two or more CPUs it also posts a row
  block to AP 1 while that AP is still busy with an earlier job, so CPU 0
  takes the block back (`POSTED -> EMPTY`) and computes it; the product must
  equal the one-CPU product (`[SMP] rows withdrawn ... equal=true`). Shapes
  0 and 513 must be refused.

### How it was measured

`scripts/g4b_crossover.sh --loss-boots 3 --boots 7 --large
64:96:128:192:256:320:384:448:512 --large-samples 7` on 2026-12-22, KVM,
`-cpu host`, 512 MB, on the shared 8-CPU host (i7-4930MX, 4 cores with 2
threads each; 1-minute load 1.8 to 3.5 during the run). Every boot holds the
shared QEMU lock.

- Guest at `-smp 1`: its vCPU thread pinned to host CPU 4, QEMU's other
  threads (the I/O thread that runs the user network) to CPU 5.
- Server A, single-threaded (ST): pinned to CPU 6. Server B, multi-threaded
  (MT): 6 threads on CPUs 0-3, 6, 7, every host CPU but the guest's two.
- Boots alternated ST, MT, ST, MT, ... 7 of each; in each boot, 7 samples
  per shape, local and offload alternating. Then 7 boots at `-smp 4` (vCPU
  `n` pinned to host CPU `3 + n`, the other threads to CPU 7) in `g4local=`
  mode.
- First, 3 boots with injected losses (the MT server drops every 13th
  datagram received and every 17th sent), one sample per shape.

The pinning matters. In trial runs with QEMU allowed on two host CPUs as a
whole (as G4 did with one), the transport of the same product changed by a
factor of 2 to 5 from boot to boot and within a boot (for 512 x 512 x 512
from about 80 to 300 ms), and the empty round trip sat near 1 ms; with the
vCPU and the I/O thread on separate CPUs the spread went down to the ranges
below and the empty round trip to 120 µs (per-boot medians 84-162 µs). The
vCPU spins in `recvfrom`, so when the I/O thread shares its CPU it runs only
when the scheduler preempts the vCPU. The G4 figures above were taken that
way and were not re-measured; they overstate the round trip.

### Correctness

**24 of 24 boots bit-exact.** Every boot: 100 random products up to
64 x 64 x 64 exact, and all 9 large shapes exact in the guest with the
guest's digest equal to the host's. The 3 boots with injected losses (17-21
polls, 101-103 request chunks resent per boot over the large shapes) are the
3-of-3 check over the extended shapes; the 14 timing boots checked 7 samples
of each shape each, and the 7 `-smp 4` boots 15 products of each shape
(one-CPU and all-CPU, against the first). The ST boots polled 15-16 times
each (the server was still computing after 20 ms), the MT boots 0-1 times.

After this run the kernel's splitting of `offload=PORT,ARG,...` was moved
into a function that every boot checks (`[LINUX] PASS offload_arguments`);
nothing else changed. Three more boots with injected losses on that final
code, all 9 large shapes: 3 of 3 bit-exact, digests equal to the host's
(16-29 polls, 101-103 request chunks resent per boot).

### Timing, guest at -smp 1

Median over the 7 boots of the per-boot medians (range of the per-boot
medians), µs. Local: `kcore::int8::matmul_i8` in the guest, one vCPU, SSE2.
ST and MT: offload, one request in flight. Server compute: from the complete
request to the encoded result, measured by the server. Ratio: offload MT /
local per boot.

| shape | local | offload ST | offload MT | server compute ST | server compute MT | MT / local | MT beats local |
|---|---|---|---|---|---|---|---|
| 64x64x64 | 284.6 (283.8-290.6) | 932.3 (767.4-1014.4) | 985.5 (866.2-1098.8) | 91.1 (86.4-114.3) | 112.6 (86.0-132.2) | 3.46 (3.04-3.85) | no |
| 96x96x96 | 930.8 (906.7-932.5) | 1944.0 (1625.9-2193.6) | 2080.7 (1960.0-2309.7) | 290.9 (245.3-293.2) | 372.2 (371.1-411.2) | 2.25 (2.11-2.54) | no |
| 128x128x128 | 2118.0 (2089.7-2161.9) | 3161.8 (3053.2-3374.4) | 3338.0 (3165.3-4073.6) | 538.3 (534.8-619.9) | 593.7 (541.5-657.0) | 1.55 (1.49-1.90) | no |
| 192x192x192 | 6921.7 (6884.7-6975.1) | 7434.4 (6998.7-8864.6) | 7120.4 (6354.0-8537.1) | 1649.7 (1565.0-2016.6) | 1072.5 (1034.9-1358.9) | 1.02 (0.91-1.23) | in 2 of 7 boots |
| 256x256x256 | 16162.0 (16108.7-16297.9) | 14508.6 (13053.3-15780.8) | 12414.8 (11651.8-12925.8) | 3860.5 (3700.7-4601.3) | 2171.9 (2134.3-2252.4) | 0.76 (0.72-0.80) | yes, 7 of 7 |
| 320x320x320 | 32292.9 (32105.4-32533.7) | 24892.2 (22850.3-26352.5) | 20526.9 (19224.9-24081.1) | 7426.2 (7346.1-8984.5) | 3729.1 (3653.9-5706.6) | 0.64 (0.59-0.74) | yes |
| 384x384x384 | 55680.3 (55439.1-55951.4) | 39598.0 (38811.4-43734.7) | 30999.0 (30366.2-32960.6) | 14891.7 (12394.8-15259.1) | 5617.9 (5237.2-7004.5) | 0.56 (0.54-0.59) | yes |
| 448x448x448 | 87405.4 (87192.1-87671.8) | 53887.9 (47580.4-55747.2) | 43865.1 (41388.7-46172.6) | 19122.5 (18805.0-23008.9) | 8926.1 (8519.0-12285.2) | 0.50 (0.47-0.53) | yes |
| 512x512x512 | 129466.9 (128949.9-129943.5) | 94740.8 (73461.2-98123.0) | 58682.2 (56225.5-60699.6) | 50290.0 (29866.5-50918.0) | 12394.0 (11997.6-12552.4) | 0.45 (0.43-0.47) | yes |

- **Crossover at host load 1.8-3.5, MT server: 256 x 256 x 256** (offload faster in all 7 boots,
  0.72-0.80 of local). At 192 the noise is as large as the effect: offload
  won in 2 boots and lost in 5, ratio 0.91 to 1.23. Below, local wins.
- **Crossover, ST server: also 256** (ST / local per boot 0.81 to 0.98; at
  192, 1.02 to 1.28, local wins in all 7). One host thread already wins at
  256, because the server's code computes 512 x 512 x 512 in 30 to 50 ms where
  the guest's `kcore` takes 129 ms: AVX2 against SSE2, `i16` products, four
  output rows per pass. The ST compute at 512 is bimodal (29.9 or about
  50 ms): CPU 6 shares a core with CPU 2, which other users load.
- Local timings are stable (ranges within 1%, 2% at 64); the offload ones vary
  by 10 to 25% between boots.

### Loaded host: the crossover moves

A verification rerun on 2026-12-22, `scripts/g4b_crossover.sh --loss-boots 1
--boots 7 --large 192:256:512 --large-samples 7 --no-ap`, ST and MT boots
alternated as above, at host load 7 to 16 instead of 1.8 to 3.5. All 15 boots
were bit-exact, with the host's digests equal. MT offload / local, median of
the 7 per-boot ratios (range):

| shape | MT / local, load 1.8-3.5 | MT / local, load 7-16 | MT beats local, load 7-16 |
|---|---|---|---|
| 192x192x192 | 1.02 (0.91-1.23) | 2.07 (1.42-2.91) | no, slower in all 7 boots |
| 256x256x256 | 0.76 (0.72-0.80) | 1.55 (1.07-1.82) | no, slower in all 7 boots |
| 512x512x512 | 0.45 (0.43-0.47) | 0.90 (0.82-1.14) | yes in 6 of 7 boots |

The transport fell to 16-17 MB/s (about 80 µs per datagram) from 34-39 MB/s.
Under that load the crossover is about 512 x 512 x 512, and at 512 the noise
(0.82 to 1.14) is nearly as large as the effect. The crossover point is
therefore not a property of the path alone: it depends on the host's load,
which slows the transport (QEMU's network thread and the server) much more
than the pinned guest's local compute.

### Transport (MT boots, host load 1.8-3.5)

Offload time minus the server's compute time, per product; the datagrams
are those sent and received by the guest.

| shape | bytes | datagrams sent / received | transport µs | µs per datagram | MB/s |
|---|---|---|---|---|---|
| 64x64x64 | 24576 | 6 / 12 | 872.9 (775.4-986.0) | 48.5 | 28.15 |
| 96x96x96 | 55296 | 14 / 27 | 1708.8 (1586.6-1932.4) | 41.7 | 32.36 |
| 128x128x128 | 98304 | 25 / 47 | 2721.9 (2590.5-3476.4) | 37.8 | 36.12 |
| 192x192x192 | 221184 | 56 / 107 | 5967.9 (5296.2-7464.6) | 36.6 | 37.06 |
| 256x256x256 | 393216 | 99 / 190 | 10162.4 (9485.7-10687.1) | 35.2 | 38.69 |
| 320x320x320 | 614400 | 156 / 297 | 16760.6 (15495.8-18940.3) | 37.0 | 36.66 |
| 384x384x384 | 884736 | 224 / 428 | 25305.7 (24847.5-27204.8) | 38.8 | 34.96 |
| 448x448x448 | 1204224 | 304 / 582 | 34222.1 (32435.4-37246.5) | 38.6 | 35.19 |
| 512x512x512 | 1572864 | 398 / 760 | 46238.9 (43673.1-48581.6) | 39.9 | 34.02 |

The UDP path carries 34 to 39 MB/s, about 36-40 µs per datagram of 1.4 KB in
the guest (each one is a system call, a copy, and, in RunuX's virtio-net
driver, a synchronous transmit that waits for QEMU, or a receive from a ring
of only 4 buffers that is refilled and kicked one buffer at a time), plus a
round trip of about 120 µs per burst of 32. The transport alone of a
192-cube (6.0 ms) is 86% of its local product (6.9 ms), and the transport
alone of a 512-cube (46 ms) is 36%: the transport grows as `d^2`, the product
as `d^3`, so the crossover exists only because the host computes much faster
than the guest. For comparison (one informal run, host load 8, not pinned
like the guest): the same client as a Linux process over the host loopback
needed about 20 ms of transport for 512 x 512 x 512 and had a 41 µs empty
round trip.

### Timing, guest using its APs (-smp 4)

`g4local=`: the same products in the kernel on CPU 0 alone and split over
CPU 0 and 3 APs, alternated inside each boot. The kernel is built for
`x86_64-unknown-none`, without SSE, so one CPU here is about 2.2 times slower
than the guest program's SSE2 build above (281 against 129 ms at 512).

| shape | one CPU µs | four CPUs µs | speedup |
|---|---|---|---|
| 64x64x64 | 617 (611-640) | 280 (277-312) | 2.21 (2.05-2.24) |
| 96x96x96 | 1996 (1969-2025) | 635 (608-637) | 3.14 (3.14-3.28) |
| 128x128x128 | 4636 (4570-4691) | 1288 (1251-1301) | 3.59 (3.56-3.71) |
| 192x192x192 | 15223 (15045-15283) | 3969 (3925-3987) | 3.83 (3.82-3.85) |
| 256x256x256 | 35675 (35127-35731) | 9130 (8986-9175) | 3.91 (3.88-3.92) |
| 320x320x320 | 69044 (68710-69449) | 17712 (17561-18243) | 3.90 (3.78-3.95) |
| 384x384x384 | 119060 (117342-119167) | 30142 (29812-30559) | 3.94 (3.89-3.96) |
| 448x448x448 | 188873 (187594-189194) | 48036 (47868-76670) | 3.92 (2.46-3.94) |
| 512x512x512 | 281075 (280050-282068) | 71279 (71155-111923) | 3.94 (2.50-3.95) |

(One boot, the 7th, was slower at 448 and 512, when the host's load rose
from 1.7 to 8.5 during it.) Against MT offload (separate boots, not
alternated with these): four guest CPUs win up to 320 x 320 x 320 (17.7
against 20.5 ms), tie at 384 (30.1 against 31.0 ms, ranges overlapping), and
lose from 448 (48.0 against 43.9 ms; 512: 71.3 against 58.7 ms). An estimate,
not measured: the same four CPUs running the SSE2 code of the guest program
would take about 71.3 / 2.2 = 33 ms at 512, and then offload would not win at
any shape up to 512.

### Verdict

- At host load 1.8-3.5, offload to the host CPU over this UDP path beats the
  guest's own single-CPU `kcore` from 256 x 256 x 256 up, by up to 2.2 times
  at 512; it beats the guest's four CPUs (kernel build, no SSE) from 448 up.
- At host load 7-16 the transport halves (16-17 MB/s), offload is slower at
  256 (MT / local 1.55, range 1.07-1.82) and wins only around 512 (0.90,
  0.82-1.14, faster in 6 of 7 boots). The crossover depends on host load.
- It does so because the host runs better code on more cores, not because
  the path is cheap: 36-40 µs and 1.4 KB per datagram, 34-39 MB/s. A local
  product as fast as the host's single-threaded one (30 ms at 512) would
  beat offload at every shape measured, since the transport alone of a
  512-cube costs 46 ms.
- Most of the transport is the VM's network path, not the protocol: in the
  informal loopback run the same protocol moved the same bytes in less than
  half the time.

### What a real accelerator changes

With a GPU or TPU behind the server, the server's compute becomes negligible
(a T4 does about 65 TMAC/s INT8; a 512-cube is 134 M multiply-adds, about
2 µs, plus PCIe copies of 1.5 MB, about 0.1 ms), so offload time is the
transport. On this path that is roughly `120 µs * bursts + 36 µs * datagrams`,
with about `6 d^2 / 1400` datagrams for a `d`-cube. Measured transport
against measured local time:

| local compute in the guest | time at 256 / 512 | transport at 256 / 512 | infinitely fast accelerator wins from |
|---|---|---|---|
| `kcore`, one vCPU, SSE2 (measured) | 16.2 / 129 ms | 10.2 / 46 ms | between 128 (transport 2.7 ms, local 2.1 ms) and 192 (6.0 against 6.9 ms, within the noise) |
| four vCPUs, kernel build (measured) | 9.1 / 71 ms | 10.2 / 46 ms | between 256 and 320 (transport 16.8 ms, local 17.7 ms) |
| a local product as fast as the host's ST one (30 ms at 512, extrapolated as `d^3`) | 3.8 / 30 ms | 10.2 / 46 ms | above 512: about 790, if transport stays at `d^2` |

So on this path even an infinitely fast accelerator wins only for products
whose arithmetic per byte moved (`d / 6` multiply-adds per byte for a
`d`-cube) is large, and the threshold rises with every improvement of the
local code. What would move it:

1. **The transport.** A shared-memory ring (ivshmem or a virtio device of
   its own) or virtio-vsock instead of UDP through slirp: no per-datagram
   system call, copy or synchronous transmit, and no 1.4 KB cut. At memory
   bandwidth (GB/s instead of 35 MB/s) the transport of a 512-cube falls from
   46 ms to well under 1 ms and the threshold to small shapes. Second best on
   the present path: a larger receive ring and an asynchronous transmit in
   RunuX's virtio-net driver (the 4-buffer ring and the wait per sent frame
   are visible in the per-datagram cost).
2. **Batching.** Many products per request amortise the round trips; the
   bytes per multiply-add do not change.
3. **Less result traffic.** The `i32` result is two thirds of the bytes; a
   service that returns requantised `i8` (as an inference layer does) moves
   half as much, but that is a different operation and its check against
   `kcore` would have to change with it.
4. **The real device.** Unchanged: the protocol, the chunking and the
   bit-exact check (INT8 products with `i32` sums are exact on GPU tensor
   cores too). A TPU through JAX/PJRT on a TPU VM adds a network hop, so it
   needs larger products still. No GPU, TPU or paid resource was used here.

## TPU preparation: a Python server with the same protocol

2026-12-22. `tools/tpu_offload/server.py` answers the guest exactly as
`offload-server` does, and computes the product with torch: on the host CPU
by default, on a Cloud TPU through TorchTPU (`--device tpu`) when that is
installed. RunuX and `offload-guest` do not change. **The TPU path has not
run**: no TPU, no cloud resource and no paid service was used; everything
below was measured with CPU torch on this host.

| Part | File |
|---|---|
| Protocol and server logic, a port of `lib.rs` (no third-party package) | `tools/tpu_offload/g4_protocol.py` |
| The product with torch, the exactness proof, the start-up self-check | `tools/tpu_offload/g4_compute.py` |
| The server (`--device cpu\|tpu`, `--arith float32\|int32`, same flags and output lines as `offload-server`) | `tools/tpu_offload/server.py` |
| Tests | `tools/tpu_offload/test_server.py` |
| Driver: `scripts/g4_offload.sh --server python --python PY` (`--guest-args --large,512,...` for G4b shapes) | `scripts/g4_offload.sh` |

### Exactness

The default arithmetic is `float32`: `a.float() @ b.float().T`, then
`int32`. It is exact for int8 inputs and `k <= 512`, whatever the order or
blocking of the additions: inputs in [-128, 127] are exact in float32 and in
bfloat16; every product is at most 2^14 in magnitude; every partial sum is an
integer of magnitude at most `512 * 2^14 = 2^23 < 2^24`, so no float32
addition rounds (full proof in `g4_compute.py`). It needs float32 (or wider)
accumulation and output; bfloat16 inputs are fine, a bfloat16 output is not.
The bound is real: a test shows a wrong float32 sum at `k = 1026` (`2^24 + 1`).
The protocol refuses `k > 512` and the product checks it again. `--arith
int32` computes in integers (on this CPU about 5 times slower at 512 in one
informal timing, 58 against 12 ms).

The server will not serve until a start-up self-check passes: products that
reach the bound (`8 x 512 x 8` of all -128 times all -128, `2^23` in every
entry; mixed extremes; random `64 x 512 x 64`, `37 x 511 x 19`, `130 x 77 x
257`, `1 x 1 x 1`) computed on the chosen device and arithmetic are compared
with an `int64` product on the CPU, which is itself compared with the plain
Python loop of `kcore::int8::matmul_i8`. One differing value and the server
exits with status 3. A test shows the check catches a device that returns a
bfloat16 output.

### Tests

`python3 tools/tpu_offload/test_server.py` (in CI, without torch: the
protocol tests run, the torch tests are skipped). With torch, and with
`OFFLOAD_SERVER` and `OFFLOAD_GUEST` pointing to the Rust binaries, all 27
ran and passed:

- the Rust unit tests of the server, ported with the same expected counts
  (windows, lost request and result chunks, evictions by count and by bytes,
  the entry kept over the byte bound, refusals, junk), plus the 5 ms repeat
  rule and a reused id with another shape;
- loopback over real UDP sockets with every 5th datagram lost on the way in
  and every 7th on the way out, a Python port of the Rust client, up to
  512 x 512 x 512 with torch;
- the same scripted datagrams (with losses; more than 50 replies) sent to the Rust server
  and to the Python one: every reply equal byte for byte;
- the Rust `offload-guest` on Linux against the Python server with every
  13th datagram lost in and every 17th out: 30 random products and one
  512-cube exact, and the 512 digest equal to the one recomputed on the host.

End to end in RunuX (`scripts/g4_offload.sh --server python --loss-boots 3
--boots 0 --guest-args --large,128:512,--large-samples,1`, KVM, Python
server with CPU torch dropping every 13th datagram in and 17th out): 3 of 3
boots, 100/100 random products and 2/2 large products (128 and 512 cubes)
bit-exact against `kcore` in the guest in each, host load 5.7-7.4. An earlier
attempt of the same run passed its first boot and failed its second on the
kernel's own capability test `C25 software_timers` (tick-exact timer order,
host load 7.0) while that boot's offload results were all exact
(`G4 DONE exact=100/100 large_exact=2/2`); the run above was the retry.

### Python server against Rust server, CPU

14 boots under KVM, alternated Rust, Python, Rust, ... (7 each), one
`scripts/g4_offload.sh --server rust|python --loss-boots 0 --boots 1
--guest-args --large,512,--large-samples,7` per boot, guest on host CPU 2,
server on host CPU 3, one thread each (Rust: `server_matmul_threads` with 1
thread; Python: torch 2.16.0+cpu, `float32`, 1 thread). Host load 5.1-8.2
(one Python boot at 19.2). The machine was shared: other agents' QEMU runs,
some pinned to CPUs 2-3, ran between and possibly during these boots.
Medians over boots of the per-boot medians (31 samples at 64, 7 at 512),
range of the per-boot medians in brackets.

| | Rust server | Python server |
|---|---|---|
| server compute, 64 x 64 x 64 (request complete to result encoded) | 214 µs (183-283) | 360 µs (317-602) |
| server compute, 512 x 512 x 512 | 75.2 ms (69.1-216.8) | 13.5 ms (13.1-15.5) |
| guest offload round trip, 64 x 64 x 64 | 3.70 ms (3.57-8.07) | 4.12 ms (3.63-5.49) |
| guest offload round trip, 512 x 512 x 512 | 307 ms (297-768) | 292 ms (267-305) |
| guest local `kcore`, 512 x 512 x 512 (same in both, control) | 138 ms (134-263) | 141 ms (136-142) |
| empty round trip (Hello) | 1.96 ms (1.21-3.66) | 1.95 ms (1.79-1.99) |

- At 512 the Python server computes 5.6 times faster than the Rust one:
  torch's float32 matrix product (an optimised BLAS kernel) against the
  Rust server's portable integer loop, here 75 ms on a loaded CPU (30 ms in
  the G4b runs above). Ranges do not overlap.
- At 64 it is slower (+146 µs median): per-datagram Python and torch call
  overhead dominate a product of 262 144 multiply-adds.
- Neither shows in the guest's round trip beyond the noise: at 64 the
  difference (+0.4 ms) is smaller than the spread of either side, at 512
  (-15 ms, 5 %) the ranges overlap. The round trip is the transport: the
  512-cube took about 280 ms over UDP in these boots, against 46 ms in the
  G4b runs at host load 1.8-3.5, so on this loaded host the transport was
  six times slower and the server's compute a small part of it.

### What was not tested

- **Any TPU.** `--device tpu` has never run. It imports `torch_tpu` if
  present (the package name is not verified: the public announcements show
  `torch.device("tpu")` but not the import line), then needs
  `torch.device("tpu")` to work, and fails otherwise (tested: without
  TorchTPU it fails before serving). Whether TorchTPU's float32 matrix
  product accumulates in float32 on the TPU's matrix units is not known
  here; the start-up self-check is what would show it, on the TPU, before
  the first request. If it fails, `--arith int32` is the fallback, at unknown
  speed on a TPU.
- Transfers between host and TPU, compilation (each new shape may compile
  once), batching, and the network hop from this host to a TPU VM: not
  measured. A TPU VM is in a cloud region, not on this host, so the guest's
  UDP would have to cross the internet or a tunnel; this protocol has no
  authentication and must not be exposed. The likely layout is the RunuX VM
  and this server on the same TPU VM, the server bound to 127.0.0.1.
- Python 3.12 without torch (CI's interpreter) runs the protocol tests;
  torch was tested with Python 3.14 and torch 2.16.0+cpu only.

## Resident model

2026-12-22. The TPU sessions measured (docs/TPU_SESSION.md, fourth session)
that a JAX int8 x int8 -> int32 product on a v6e is exact and fast (about
1 POPS at 8192 x 4096 x 8192) when the data is already on the device, that
moving operands in and the result out per product makes the TPU slower than
the host CPU, and that the guest's UDP path carries about 5 MB/s. The
resident-model mode is the use those numbers allow: the server keeps a stack
of weight matrices on its device, and one request runs a whole chain of
layers on one input, so only the input travels and a few hundred bytes come
back.

**What it is not.** The weights are not uploaded and not a trained model:
both ends generate them from a seed with the generator below, standing for
"load a model from storage". Only the input batch is sent by the guest, and
only a digest of the final matrix, its first row and the server's timings
come back. Nothing here has run on a TPU: the TPU path was run on JAX's CPU
backend only (the JAX CPU simulator, below).

### The chain

A model is `L` matrices `W_0 .. W_{L-1}`, each `K x K` int8, and a shift `s`
(1 to 30). For an input `x_0` (`M x K` int8):

    acc     = x_l * W_l                    (int32: acc[i][j] = sum_p x_l[i][p] * W_l[p][j])
    x_{l+1} = clamp((acc + 2^(s-1)) >> s, -128, 127)    (arithmetic shift on int32)

The rounding is to nearest with ties towards plus infinity (`-2^(s-1)`
rounds to 0). Exactness: every product is at most `2^14` in magnitude and
`K <= 8192`, so `|acc| <= 2^27`; int32 holds it (and `2^27 + 2^29 < 2^31`, so
adding the rounding term cannot overflow), and so does float64 (an integer
below `2^53` at every partial sum, whatever the order of the additions).
float32 does not (`2^27 > 2^24`). The default shift is
`(13 + ceil(log2 K)) / 2`, about `log2(74 sqrt K)` (74 is the standard
deviation of a uniform int8), so a layer neither saturates nor shrinks its
input much: 10 at K = 256, 11 at 512, 12 at 4096, 13 at 8192.

Implementations, compared with each other in the tests: `chain_threads`
(Rust server: the G4 product generic over the weight type, rows split over
threads) and `chain_reference` (Rust, `kcore::int8::matmul_i8` on the
transposed weights, rounding in i64; the guest uses it to check small
chains itself); `py_chain` (Python integers, g4_protocol.py); `NumpyEngine`
(float64 BLAS) and `JaxEngine` (`lax.dot_general` int8 x int8 with
`preferred_element_type=int32` inside one `jax.jit` of a `lax.scan` over the
stacked weights) in g4_resident.py; and `resident_reference.py`, written
without importing any of them.

### Generator and digests

SplitMix64, as in `lib.rs` and `g4_protocol.py`, all arithmetic mod 2^64:

    state = state + 0x9e3779b97f4a7c15
    z = state
    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9
    z = (z ^ (z >> 27)) * 0x94d049bb133111eb
    out = z ^ (z >> 31)

and an int8 value is the top byte of an output (`out >> 56`, as a signed
byte). Output number `e` (from 0) of the stream seeded with `S` is the mix of
the state `S + (e + 1) * 0x9e3779b97f4a7c15`, so any block of the stream can
be generated on its own (the servers generate in parallel; numpy
vectorises it). Neither numpy's nor torch's generators are used.

- weights: `W_l[p][j]` is value number `l*K*K + p*K + j` of the stream of
  the model seed;
- inputs: chain number `i` of a run with input seed `X` uses the first
  `M*K` values (row-major) of the stream of `X + i`;
- digest of a matrix with rows of `C` bytes: FNV-1a 64 (offset basis
  `0xcbf29ce484222325`, prime `0x100000001b3`) of each row, then FNV-1a 64 of
  the row hashes written as 8 little-endian bytes each. The chain digest is
  that of `x_L` (int8 bytes, `C = K`), two-level so a server can hash rows in
  parallel;
- model digest: the same over the `L x K` matrix of the column sums
  `sum_p W_l[p][j]` as int32 little-endian (`C = 4K`).

Pinned values shared by the Rust and the Python tests: model seed 1, `L = 2`,
`K = 8` gives model digest `0x1623bc712021a12f`; input `chain_input(2, 0)`
with `M = 3`, shift 8, gives chain digest `0x213a10117ed075ad`.

### Protocol

Four kinds after the seven of G4; no existing message changes (the 20-byte
header, `Request`, `Result`, `Poll`, `Missing`, `Refused` keep their layout and
meaning; a G4 client and server behave as before):

| kind | direction | header shape (`m`, `k`, `n`) | data |
|---|---|---|---|
| 8 `LoadModel` | client to server | `L`, `K`, model id | seed u64, shift u32, `warm_m` u32 (16 bytes) |
| 9 `ModelReady` | server to client | as the request | model digest u64, load time us u64, then the 16 request bytes echoed |
| 10 `ChainRequest` | client to server | `M`, `K`, model id | the input `M x K` int8 in 1400-byte chunks |
| 11 `ChainResult` | server to client | as the request | digest u64, compute us u64, total us u64, model digest u64, `L` u32, row length u32, then the first `min(K, 1024)` bytes of `x_L`'s first row (one chunk) |

All little-endian. `LoadModel` is idempotent: the same id with the same
`L`, `K`, seed and shift is answered from the resident model without
regenerating it (the client resends every 500 ms while the server is busy
generating, uploading or compiling); the same id with other parameters
replaces it; a server keeps at most 2 models (`MODEL_SLOTS`), the oldest
dropped. Limits: `L <= 64`, `K <= 8192`, `L*K*K <= 2^31` bytes, `M <= 4096`,
`M*K <= 4 MiB` (2997 chunks, a 375-byte bitmap). Invalid parameters, an
unknown model, or a `K` that is not the model's: `Refused`. `warm_m` is an
`M` the JAX server compiles and runs once at load time (0: none).

`ChainRequest` travels exactly as `Request`: bursts of `window` chunks, the
flagged last one answered by `Missing`, the client's `Poll` after a silent
retry period, the 5 ms repeat rule, the same per-(client, id) memory and
eviction, a late or reused-id datagram of the other kind ignored. A retried
chain whose entry was evicted is recomputed (the result is deterministic).

Timings in `ChainResult`: compute is the `L` layers with the input already in
place until the result is ready (JAX: from after the input's upload to
`block_until_ready`); total is from the complete request to the encoded
result (the definition of G4's `computed` line), so it adds the conversion,
the upload and read-back on a device, and the digest.

### What runs

| Part | File |
|---|---|
| Messages, chain, generator, digests, server and client, unit tests | `tools/offload/src/lib.rs` |
| `offload-server`: `loaded` and `chain` lines | `tools/offload/src/bin/offload_server.rs` |
| `offload-guest --resident L:K:M [--chains N] [--seed X] [--model-seed S] [--shift S] [--naive L:K:M] [--naive-chains N] [--verify-macs N]` | `tools/offload/src/bin/offload_guest.rs` |
| Python port of the messages and server, `py_chain`, `PyChainEngine` | `tools/tpu_offload/g4_protocol.py` |
| numpy and JAX engines, start-up self-check | `tools/tpu_offload/g4_resident.py` |
| `server.py --resident [--device cpu\|tpu\|jax-cpu] [--engine numpy\|jax]` | `tools/tpu_offload/server.py` |
| Independent host recomputation and log check | `tools/tpu_offload/resident_reference.py` |
| Tests | `tools/tpu_offload/test_resident.py`, `cargo test -p runux-offload` |
| Boots under QEMU, digests checked against the reference | `scripts/g4_resident.sh` |
| TPU session stage | `scripts/tpu/experiment.sh` (resident stage), `scripts/tpu/resident_summary.py` |

The guest prints, per run: `G4R LOAD` (model digest, load time, round trip,
and `local_model=match` when it could regenerate the model itself, up to
`2^24` weights), one `G4R CHAIN` per chain (`M`, `K`, `L`, digest, first 16
bytes of the first row, server compute and total us, round trip us, and
`local=match` when the chain has at most `--verify-macs` (`2^26`)
multiply-adds and the guest recomputed it with `kcore`), `G4R BENCH`
(medians), with `--naive` one `G4R NAIVE` line, and `G4R DONE ok=...`; exit
status 0 only if every check passed. `--naive L:K:M` (`K, M <= 512`) loads a
second model of that shape and runs the same chain twice per input: as `L`
ordinary G4 product requests (the guest generates the weights, sends `x` and
`W_l` transposed, gets the int32 product back and requantises) and as one
resident chain; both digests and the guest's `chain_reference` must agree,
and the line gives both round trips and the bytes each moves per chain
(`L * (MK + K^2 + 4MK)` against `MK + 40 + min(K, 1024)`).

The server in Python: `--resident` never imports torch (one process owns a
TPU: the torch_tpu path of the server is not used in this mode). `--device
cpu` uses the numpy engine (float64 BLAS; weights kept as float64 up to
2 GiB, else int8 widened layer by layer at each chain); `--device tpu` the
JAX engine, which refuses to start if JAX finds no TPU; the server must then
be run by the JAX venv's python (`$VENV-jax`, made by bootstrap.sh). Before it
listens, it compares its engine with independent references and exits with
status 3 on any difference: a chain `L = 2`, `K = 256`, `M = 8` (two inputs)
and its model digest against the plain-Python chain; a product at
`K = 8192` whose sums are odd and above `2^24` (`(K-1) * 2^14 + 1`), which a
float32 accumulation gets wrong, against an int64 product; and four G4
products against the Python loop of `kcore`. The tests show that it refuses
an engine summing in float32, an engine rounding ties down, and a JAX engine
whose result is one value off.

### JAX CPU simulator

`server.py --resident --device jax-cpu` runs the TPU server's JAX code on
JAX's CPU backend: the same `JaxEngine` class and the same jitted functions
(`lax.dot_general` int8 x int8 -> int32, the shift and clamp, `lax.scan` over
the weights kept as JAX device arrays, the warm-up at load, the self-check),
with `JAX_PLATFORMS=cpu` forced before JAX is imported. One code path
parameterised by the platform, so the simulator cannot drift from the TPU
path. Anyone can run it without a TPU (`pip install jax numpy`; CI does, job
`resident-jax-cpu`).

What it proves: the integer arithmetic of the JAX program and the protocol
around it are those of the CPU servers and of the independent reference,
digest for digest, with losses; since `dot_general` with an int32 result is
an exact integer operation by definition, a TPU that honours its specified
semantics gives the same digests, and the TPU server's start-up self-check
(the same as the simulator's) is what verifies that on the device before the
first request. What it does not prove: any timing (CPU timings say nothing
about the TPU's), TPU-specific compilation, tiling or memory layout, the HBM
size limits for large models, host-to-device transfer costs, or that a given
libtpu really computes int8 products exactly (the fourth TPU session measured
that it did for `K` up to 4096).

### Checked on the build host (2026-12-22)

No TPU, GPU or cloud resource was used.

- `cargo test -p runux-offload`: the earlier tests plus the resident ones
  (known answers, rounding, the generator's block independence, server chain
  against `kcore` chain on 10 shapes and 3 thread counts, `K = 8192` extremes
  without overflow, message round trips and rejections, idempotent loads and
  eviction, a chain driven through `Server::handle` with lost input chunks
  and a lost result, refusals, loopback UDP with losses both ways and the
  `LoadModel` itself lost, a load timing out against a silent server).
- `python3 tools/tpu_offload/test_resident.py`: with the JAX CPU venv and
  `OFFLOAD_SERVER`/`OFFLOAD_GUEST` set, all tests ran and passed, including
  the Rust and Python servers giving the same model and chain digests, the
  Rust guest on Linux against the Python numpy server and against the JAX CPU
  simulator with every 13th datagram in and 17th out lost (digests equal to
  `resident_reference.py`), and a server returning a self-consistent but wrong
  chain caught by both the guest and the reference. Without numpy (CI's
  `specs` job) the protocol tests run and the others are skipped.
- Rust server on Linux at `8:4096:128` (2 chains, 4 threads, loaded host):
  digests equal to `resident_reference.py`; 5.0 s compute per chain here.
- `scripts/g4_resident.sh` (RunuX under QEMU/KVM, guest as boot module,
  shape `4:512:32`, 3 chains per boot, `--naive 2:512:32`): with the Python
  numpy server (one boot with every 13th datagram in and 17th out lost, one
  without), with the JAX CPU simulator (the same two) and with the Rust
  server (one boot with losses): **5 of 5 boots passed**, every chain's
  digest, first row and model digest equal to `resident_reference.py`, the
  guest's own `kcore` check `local=3/3` and `naive=match` in each, and the
  three servers gave the same digests for the same seeds. Each run also
  changed one bit of a digest in a copy of a log and checked that the
  reference refuses it. Indicative only (one boot each, loaded shared host,
  CPU servers): the 2-layer naive chain moved 688 128 bytes per chain against
  16 936 for the resident one, and its round trip was 4 to 35 times longer
  (138-322 ms against 7-39 ms).
- `experiment.sh` from a bundle made by `make_bundle.sh`, run on this host
  (`--device cpu --accel kvm --skip-selfcheck --skip-bench
  --skip-default-boot --boots 0 --resident-shapes 2:512:32,3:1024:16
  --resident-boots 1`, the JAX boots therefore on the JAX CPU simulator): 4
  of 4 resident boots exact against the reference, `resident.json` and
  `resident.md` written, failure status 0. The default shapes
  (`8:4096:128,16:8192:256`) were not booted here; the Rust server on Linux
  matched the reference at `8:4096:128`.

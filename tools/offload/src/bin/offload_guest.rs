// SPDX-License-Identifier: GPL-2.0-only
//! The guest side of G4 and G4b, run by RunuX as its boot module
//! (`offload=PORT[,ARG...]` on the kernel command line; scripts/g4_offload.sh,
//! scripts/g4b_crossover.sh). It also runs on Linux.
//!
//! 1. `Hello` to the server until it answers (the first datagram also makes
//!    RunuX resolve the gateway's MAC address).
//! 2. Correctness: `--requests` (100) products of random shapes up to
//!    64 x 64 x 64 (the first one exactly that) with random INT8 data, each
//!    sent to the server and compared bit for bit with
//!    `kcore::int8::matmul_i8` computed here.
//! 3. Timing (G4): for square shapes 8 to 64, `--samples` (31) samples
//!    alternating local compute (`kcore`) and offload (one request in flight).
//! 4. Timing (G4b, only with `--large`): for each square shape `D x D x D`
//!    listed, inputs drawn from the seed and the shape (`bench_inputs`),
//!    `--large-samples` (7) samples alternating local and offload, which goes
//!    first alternating too. Every offload result and every local result is
//!    compared with the first local result, and the FNV-1a digest of that
//!    result is printed, so the host can recompute it (`--digests`).
//!
//! Usage: offload-guest HOST PORT [--requests N] [--samples S] [--seed X]
//!                     [--window W] [--large D:D:...] [--large-samples S]
//!        offload-guest --digests SEED D:D:...   (host side, no network)
//!        offload-guest --job-digests D:D:...    (host side: the kernel's
//!                                                `g4local=` products)
//! The seed defaults to the time-stamp counter and is printed. `--window` is
//! the burst size in chunks (default 32; 0 for no bound).
//! Exit status 0 only if every result was bit-exact.

use runux_offload::{bench_inputs, digest, reference, Client, ClientStats, Shape, SplitMix64, SMALL_DIM};
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

/// Retry period: a read timeout this long ends in a `Poll`.
const RETRY: Duration = Duration::from_millis(20);
const BENCH_SHAPES: [usize; 4] = [8, 16, 32, 64];

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

fn range(v: &[f64]) -> (f64, f64) {
    (v.iter().copied().fold(f64::MAX, f64::min), v.iter().copied().fold(0.0, f64::max))
}

fn dims(list: &str) -> Vec<usize> {
    list.split(':')
        .map(|d| match d.parse() {
            Ok(d) if (1..=runux_offload::MAX_DIM).contains(&d) => d,
            _ => {
                eprintln!("offload-guest: bad dimension {d}");
                std::process::exit(2);
            }
        })
        .collect()
}

/// `kcore::int8::matmul_i8` into `c`, timed, in microseconds.
fn local(a: &[i8], b: &[i8], c: &mut [i32], shape: Shape, inner: usize) -> f64 {
    let t = Instant::now();
    for _ in 0..inner {
        assert!(kcore::int8::matmul_i8(
            std::hint::black_box(a),
            std::hint::black_box(b),
            c,
            shape.m,
            shape.k,
            shape.n
        ));
        std::hint::black_box(&c);
    }
    t.elapsed().as_secs_f64() * 1e6 / inner as f64
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 4 && args[1] == "--digests" {
        let seed: u64 = args[2].parse().expect("seed");
        for d in dims(&args[3]) {
            let shape = Shape::cube(d);
            let (a, b) = bench_inputs(seed, shape);
            println!("G4B DIGEST shape={d}x{d}x{d} seed={seed} digest={:#018x}", digest(&reference(&a, &b, shape)));
        }
        return;
    }
    if args.len() == 3 && args[1] == "--job-digests" {
        // The inputs of the kernel's `g4local=` mode (smp_rows.rs).
        for d in dims(&args[2]) {
            let shape = Shape::cube(d);
            let seed = 0x6A4B_0000 + d as u64;
            let (mut a, mut b) = (vec![0i8; d * d], vec![0i8; d * d]);
            kcore::job::fill(seed, &mut a);
            kcore::job::fill(seed ^ 0xB5AD_4ECE_DA1C_E2A9, &mut b);
            println!("G4B JOB-DIGEST shape={d}x{d}x{d} digest={:#018x}", digest(&reference(&a, &b, shape)));
        }
        return;
    }
    if args.len() < 3 {
        eprintln!("usage: offload-guest HOST PORT [--requests N] [--samples S] [--seed X] [--window W] [--large D:D:...] [--large-samples S]");
        std::process::exit(2);
    }
    let server: SocketAddr = format!("{}:{}", args[1], args[2]).parse().unwrap_or_else(|e| {
        eprintln!("offload-guest: bad address: {e}");
        std::process::exit(2);
    });
    // A different seed in every boot unless one is given; it is printed, so
    // a run can be repeated.
    // SAFETY: RDTSC has no side effect; every x86-64 CPU has it.
    let (mut requests, mut samples, mut seed) = (100usize, 31usize, unsafe { core::arch::x86_64::_rdtsc() });
    let (mut window, mut large, mut large_samples) = (32usize, Vec::new(), 7usize);
    let mut i = 3;
    while i + 1 < args.len() {
        let v = &args[i + 1];
        match args[i].as_str() {
            "--requests" => requests = v.parse().expect("--requests"),
            "--samples" => samples = v.parse().expect("--samples"),
            "--seed" => seed = v.parse().expect("--seed"),
            "--window" => window = v.parse().expect("--window"),
            "--large" => large = dims(v),
            "--large-samples" => large_samples = v.parse::<usize>().expect("--large-samples").max(1),
            other => {
                eprintln!("offload-guest: unknown argument {other}");
                std::process::exit(2);
            }
        }
        i += 2;
    }
    let socket = UdpSocket::bind("0.0.0.0:7777").expect("bind");
    socket.set_read_timeout(Some(RETRY)).expect("SO_RCVTIMEO");
    let mut client = Client { socket: &socket, server, max_polls: 500, next_id: (seed as u32) << 16, window };

    let rtt = client.hello().expect("hello");
    println!("G4 HELLO server={server} seed={seed} window={window} rtt_us={:.1}", rtt.as_secs_f64() * 1e6);
    let mut hellos: Vec<f64> = (0..samples).map(|_| client.hello().expect("hello").as_secs_f64() * 1e6).collect();
    let (hmin, hmax) = range(&hellos);
    println!("G4 PING samples={samples} rtt_us_median={:.1} min={hmin:.1} max={hmax:.1}", median(&mut hellos));

    // 2. Correctness.
    let mut rng = SplitMix64(seed);
    let (mut exact, mut macs) = (0usize, 0usize);
    let mut total = ClientStats::default();
    let start = Instant::now();
    for r in 0..requests {
        let shape = if r == 0 {
            Shape::cube(SMALL_DIM)
        } else {
            Shape { m: rng.dim(SMALL_DIM), k: rng.dim(SMALL_DIM), n: rng.dim(SMALL_DIM) }
        };
        let a = rng.i8s(shape.m * shape.k);
        let b = rng.i8s(shape.n * shape.k);
        let want = reference(&a, &b, shape);
        match client.matmul(&a, &b, shape) {
            Ok((got, stats)) => {
                total.add(stats);
                if got == want {
                    exact += 1;
                } else {
                    let at = got.iter().zip(&want).position(|(x, y)| x != y);
                    println!("G4 MISMATCH request={r} shape={}x{}x{} first_index={at:?}", shape.m, shape.k, shape.n);
                }
            }
            Err(e) => println!("G4 ERROR request={r} shape={}x{}x{}: {e}", shape.m, shape.k, shape.n),
        }
        macs += shape.macs();
    }
    println!(
        "G4 CHECK requests={requests} exact={exact} macs={macs} seconds={:.3} polls={} request_chunks_resent={} stale={}",
        start.elapsed().as_secs_f64(),
        total.polls,
        total.request_chunks_resent,
        total.stale
    );

    // 3. Timing, local and offload alternating.
    for d in BENCH_SHAPES {
        let shape = Shape::cube(d);
        let a = rng.i8s(d * d);
        let b = rng.i8s(d * d);
        let want = reference(&a, &b, shape);
        // Enough local products per sample for about a quarter of a million
        // multiply-adds, so the clock's own cost is small.
        let inner = (262_144 / shape.macs()).max(1);
        let (mut loc, mut remote) = (Vec::new(), Vec::new());
        let mut c = vec![0i32; d * d];
        let mut polls = 0;
        for _ in 0..samples {
            loc.push(local(&a, &b, &mut c, shape, inner));
            let t = Instant::now();
            let (got, stats) = client.matmul(&a, &b, shape).expect("offload");
            remote.push(t.elapsed().as_secs_f64() * 1e6);
            polls += stats.polls;
            assert!(got == want && c == want, "benchmark result differs");
        }
        let ((lmin, lmax), (rmin, rmax)) = (range(&loc), range(&remote));
        let (lmed, rmed) = (median(&mut loc), median(&mut remote));
        let gmacs = |us: f64| shape.macs() as f64 / us / 1e3;
        println!(
            "G4 BENCH shape={d}x{d}x{d} samples={samples} local_us_median={lmed:.2} min={lmin:.2} max={lmax:.2} \
             offload_us_median={rmed:.1} min={rmin:.1} max={rmax:.1} local_gmacs={:.3} offload_gmacs={:.3} polls={polls}",
            gmacs(lmed),
            gmacs(rmed)
        );
    }

    // 4. G4b: large shapes, each result checked in full and its digest printed.
    let (mut large_exact, mut large_checked) = (0usize, 0usize);
    for &d in &large {
        let shape = Shape::cube(d);
        let (a, b) = bench_inputs(seed, shape);
        let mut want = vec![0i32; d * d];
        local(&a, &b, &mut want, shape, 1);
        let want_digest = digest(&want);
        let mut c = vec![0i32; d * d];
        let inner = (262_144 / shape.macs()).max(1);
        let (mut loc, mut remote) = (Vec::new(), Vec::new());
        let mut total = ClientStats::default();
        let mut exact_here = true;
        let mut offload_digest = 0;
        for s in 0..large_samples {
            for which in [s % 2, 1 - s % 2] {
                if which == 0 {
                    c.fill(0);
                    loc.push(local(&a, &b, &mut c, shape, inner));
                    exact_here &= c == want;
                } else {
                    let t = Instant::now();
                    match client.matmul(&a, &b, shape) {
                        Ok((got, stats)) => {
                            remote.push(t.elapsed().as_secs_f64() * 1e6);
                            total.add(stats);
                            offload_digest = digest(&got);
                            exact_here &= got == want;
                        }
                        Err(e) => {
                            println!("G4B ERROR shape={d}x{d}x{d}: {e}");
                            exact_here = false;
                        }
                    }
                }
            }
        }
        large_checked += 1;
        large_exact += usize::from(exact_here);
        println!(
            "G4B CHECK shape={d}x{d}x{d} samples={large_samples} exact={exact_here} digest={want_digest:#018x} offload_digest={offload_digest:#018x}"
        );
        if remote.is_empty() {
            continue;
        }
        let n = remote.len() as f64;
        let ((lmin, lmax), (rmin, rmax)) = (range(&loc), range(&remote));
        let (lmed, rmed) = (median(&mut loc), median(&mut remote));
        let gmacs = |us: f64| shape.macs() as f64 / us / 1e3;
        let bytes = shape.request_bytes() + shape.result_bytes();
        println!(
            "G4B BENCH shape={d}x{d}x{d} samples={large_samples} window={window} local_us_median={lmed:.1} min={lmin:.1} max={lmax:.1} \
             offload_us_median={rmed:.1} min={rmin:.1} max={rmax:.1} local_gmacs={:.3} offload_gmacs={:.3} \
             bytes={bytes} offload_mbytes_per_s={:.2} datagrams_sent={:.1} datagrams_received={:.1} polls={} request_chunks_resent={} stale={}",
            gmacs(lmed),
            gmacs(rmed),
            bytes as f64 / rmed,
            total.sent as f64 / n,
            total.received as f64 / n,
            total.polls,
            total.request_chunks_resent,
            total.stale
        );
    }
    println!("G4 DONE exact={exact}/{requests} large_exact={large_exact}/{large_checked}");
    std::process::exit(if exact == requests && large_exact == large_checked { 0 } else { 1 });
}

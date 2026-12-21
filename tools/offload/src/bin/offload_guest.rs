// SPDX-License-Identifier: GPL-2.0-only
//! The guest side of G4, run by RunuX as its boot module (`offload=PORT` on
//! the kernel command line; scripts/g4_offload.sh). It also runs on Linux.
//!
//! 1. `Hello` to the server until it answers (the first datagram also makes
//!    RunuX resolve the gateway's MAC address).
//! 2. Correctness: `--requests` (100) products of random shapes up to
//!    64 x 64 x 64 (the first one exactly that) with random INT8 data, each
//!    sent to the server and compared bit for bit with
//!    `kcore::int8::matmul_i8` computed here.
//! 3. Timing: for a few square shapes, `--samples` (31) samples alternating
//!    local compute (`kcore`) and offload (one request in flight).
//!
//! Usage: offload-guest HOST PORT [--requests N] [--samples S] [--seed X]
//! The seed defaults to the time-stamp counter and is printed.
//! Exit status 0 only if every result was bit-exact.

use runux_offload::{reference, Client, ClientStats, Shape, SplitMix64, MAX_DIM};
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

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: offload-guest HOST PORT [--requests N] [--samples S] [--seed X]");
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
    let mut i = 3;
    while i + 1 < args.len() {
        let v = &args[i + 1];
        match args[i].as_str() {
            "--requests" => requests = v.parse().expect("--requests"),
            "--samples" => samples = v.parse().expect("--samples"),
            "--seed" => seed = v.parse().expect("--seed"),
            other => {
                eprintln!("offload-guest: unknown argument {other}");
                std::process::exit(2);
            }
        }
        i += 2;
    }
    let socket = UdpSocket::bind("0.0.0.0:7777").expect("bind");
    socket.set_read_timeout(Some(RETRY)).expect("SO_RCVTIMEO");
    let mut client = Client { socket: &socket, server, max_polls: 500, next_id: (seed as u32) << 16 };

    let rtt = client.hello().expect("hello");
    println!("G4 HELLO server={server} seed={seed} rtt_us={:.1}", rtt.as_secs_f64() * 1e6);
    let mut hellos: Vec<f64> = (0..samples).map(|_| client.hello().expect("hello").as_secs_f64() * 1e6).collect();
    let (hmin, hmax) = (hellos.iter().copied().fold(f64::MAX, f64::min), hellos.iter().copied().fold(0.0, f64::max));
    println!("G4 PING samples={samples} rtt_us_median={:.1} min={hmin:.1} max={hmax:.1}", median(&mut hellos));

    // 2. Correctness.
    let mut rng = SplitMix64(seed);
    let (mut exact, mut macs) = (0usize, 0usize);
    let mut total = ClientStats::default();
    let start = Instant::now();
    for r in 0..requests {
        let shape = if r == 0 {
            Shape { m: MAX_DIM, k: MAX_DIM, n: MAX_DIM }
        } else {
            Shape { m: rng.dim(MAX_DIM), k: rng.dim(MAX_DIM), n: rng.dim(MAX_DIM) }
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
        let shape = Shape { m: d, k: d, n: d };
        let a = rng.i8s(d * d);
        let b = rng.i8s(d * d);
        let want = reference(&a, &b, shape);
        // Enough local products per sample for about a quarter of a million
        // multiply-adds, so the clock's own cost is small.
        let inner = (262_144 / shape.macs()).max(1);
        let (mut local, mut remote) = (Vec::new(), Vec::new());
        let mut c = vec![0i32; d * d];
        let mut polls = 0;
        for _ in 0..samples {
            let t = Instant::now();
            for _ in 0..inner {
                assert!(kcore::int8::matmul_i8(
                    std::hint::black_box(&a),
                    std::hint::black_box(&b),
                    &mut c,
                    d,
                    d,
                    d
                ));
                std::hint::black_box(&c);
            }
            local.push(t.elapsed().as_secs_f64() * 1e6 / inner as f64);
            let t = Instant::now();
            let (got, stats) = client.matmul(&a, &b, shape).expect("offload");
            remote.push(t.elapsed().as_secs_f64() * 1e6);
            polls += stats.polls;
            assert!(got == want && c == want, "benchmark result differs");
        }
        let range = |v: &[f64]| (v.iter().copied().fold(f64::MAX, f64::min), v.iter().copied().fold(0.0, f64::max));
        let ((lmin, lmax), (rmin, rmax)) = (range(&local), range(&remote));
        let (lmed, rmed) = (median(&mut local), median(&mut remote));
        let gmacs = |us: f64| shape.macs() as f64 / us / 1e3;
        println!(
            "G4 BENCH shape={d}x{d}x{d} samples={samples} local_us_median={lmed:.2} min={lmin:.2} max={lmax:.2} \
             offload_us_median={rmed:.1} min={rmin:.1} max={rmax:.1} local_gmacs={:.3} offload_gmacs={:.3} polls={polls}",
            gmacs(lmed),
            gmacs(rmed)
        );
    }
    println!("G4 DONE exact={exact}/{requests}");
    std::process::exit(if exact == requests { 0 } else { 1 });
}

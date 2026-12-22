// SPDX-License-Identifier: GPL-2.0-only
//! The host side of G4 and G4b: answers INT8 matrix products on UDP, computed
//! on the host CPU (`runux_offload::server_matmul_threads`), with one thread or
//! several. No GPU and no TPU are used.
//!
//! Usage: offload-server [--listen 127.0.0.1:PORT] [--threads T] [--drop-in N] [--drop-out M]
//!   --threads T   threads per product (default 1; 0: every CPU the process
//!                 may run on); small products use fewer (`threads_for`)
//!   --drop-in N   lose every N-th datagram received (tests of the retries)
//!   --drop-out M  lose every M-th datagram sent
//! It prints its counters at most once a second, when they change, and one
//! `computed` line per product (shape, threads, microseconds from the
//! complete request to the encoded result). It runs until it is killed.
//! Resident mode (docs/G4_OFFLOAD.md): one `loaded` line per `LoadModel`
//! (model, shape, seed, shift, digest, microseconds to generate the weights;
//! `fresh=false` when it was resident already) and one `chain` line per
//! chain (model, M x K x L, threads, compute and total microseconds, digest).

use runux_offload::{serve, Dropper, Server, ServerStats};
use std::net::UdpSocket;
use std::time::{Duration, Instant};

fn main() -> std::io::Result<()> {
    let mut listen = String::from("127.0.0.1:17940");
    let (mut drop_in, mut drop_out, mut threads) = (0u64, 0u64, 1usize);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| usage(&format!("{a} needs a value")));
        match a.as_str() {
            "--listen" => listen = value(),
            "--threads" => threads = value().parse().unwrap_or_else(|_| usage("--threads: a number")),
            "--drop-in" => drop_in = value().parse().unwrap_or_else(|_| usage("--drop-in: a number")),
            "--drop-out" => drop_out = value().parse().unwrap_or_else(|_| usage("--drop-out: a number")),
            _ => usage(&format!("unknown argument {a}")),
        }
    }
    if threads == 0 {
        threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    }
    let socket = UdpSocket::bind(&listen)?;
    socket.set_read_timeout(Some(Duration::from_millis(200)))?;
    println!(
        "offload-server: listening on UDP {} (host CPU, no accelerator); threads {threads} drop-in {drop_in} drop-out {drop_out}",
        socket.local_addr()?
    );
    let (mut din, mut dout) = (Dropper::new(drop_in), Dropper::new(drop_out));
    let mut server = Server::with_threads(threads);
    let mut last = ServerStats::default();
    let mut last_print = Instant::now();
    serve(&socket, &mut din, &mut dout, &mut server, |s, din, dout| {
        for l in s.loaded.drain(..) {
            let r = l.ready;
            println!(
                "offload-server: loaded model={} layers={} k={} seed={} shift={} digest={:#018x} us={} fresh={}",
                r.spec.id, r.spec.layers, r.spec.k, r.spec.seed, r.spec.shift, r.digest, r.load_us, l.fresh
            );
        }
        for c in s.chained.drain(..) {
            println!(
                "offload-server: chain model={} shape={}x{}x{} threads={} compute_us={:.1} total_us={:.1} digest={:#018x}",
                c.model,
                c.m,
                c.k,
                c.layers,
                c.threads,
                c.compute.as_secs_f64() * 1e6,
                c.total.as_secs_f64() * 1e6,
                c.digest
            );
        }
        for c in s.computed.drain(..) {
            println!(
                "offload-server: computed shape={}x{}x{} threads={} us={:.1}",
                c.shape.m,
                c.shape.k,
                c.shape.n,
                c.threads,
                c.time.as_secs_f64() * 1e6
            );
        }
        if s.stats != last && last_print.elapsed() >= Duration::from_secs(1) {
            let t = s.stats;
            println!(
                "offload-server: received {} computed {} polls {} missing {} result-chunks {} resent {} refused {} ignored {} hellos {} injected-drops in {} out {}",
                t.received, t.computed, t.polls, t.missing_sent, t.result_chunks_sent, t.result_chunks_resent, t.refused, t.ignored, t.hellos,
                din.dropped, dout.dropped
            );
            last = t;
            last_print = Instant::now();
        }
        false
    })
}

fn usage(msg: &str) -> ! {
    eprintln!(
        "offload-server: {msg}\nusage: offload-server [--listen ADDR:PORT] [--threads T] [--drop-in N] [--drop-out M]"
    );
    std::process::exit(2);
}

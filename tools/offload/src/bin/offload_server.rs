// SPDX-License-Identifier: GPL-2.0-only
//! The host side of G4: answers INT8 matrix products on UDP, computed on the
//! host CPU (`runux_offload::server_matmul`). No GPU and no TPU are used.
//!
//! Usage: offload-server [--listen 127.0.0.1:PORT] [--drop-in N] [--drop-out M]
//!   --drop-in N   lose every N-th datagram received (tests of the retries)
//!   --drop-out M  lose every M-th datagram sent
//! It prints its counters at most once a second, when they change, and runs
//! until it is killed (SIGTERM).

use runux_offload::{serve, Dropper, Server, ServerStats};
use std::net::UdpSocket;
use std::time::{Duration, Instant};

fn main() -> std::io::Result<()> {
    let mut listen = String::from("127.0.0.1:17940");
    let (mut drop_in, mut drop_out) = (0u64, 0u64);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| usage(&format!("{a} needs a value")));
        match a.as_str() {
            "--listen" => listen = value(),
            "--drop-in" => drop_in = value().parse().unwrap_or_else(|_| usage("--drop-in: a number")),
            "--drop-out" => drop_out = value().parse().unwrap_or_else(|_| usage("--drop-out: a number")),
            _ => usage(&format!("unknown argument {a}")),
        }
    }
    let socket = UdpSocket::bind(&listen)?;
    socket.set_read_timeout(Some(Duration::from_millis(200)))?;
    println!("offload-server: listening on UDP {} (host CPU, no accelerator); drop-in {drop_in} drop-out {drop_out}", socket.local_addr()?);
    let (mut din, mut dout) = (Dropper::new(drop_in), Dropper::new(drop_out));
    let mut server = Server::new();
    let mut last = ServerStats::default();
    let mut last_print = Instant::now();
    serve(&socket, &mut din, &mut dout, &mut server, |s, din, dout| {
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
    eprintln!("offload-server: {msg}\nusage: offload-server [--listen ADDR:PORT] [--drop-in N] [--drop-out M]");
    std::process::exit(2);
}

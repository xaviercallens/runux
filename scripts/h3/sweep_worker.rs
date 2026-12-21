// SPDX-License-Identifier: GPL-2.0-only
//! Step H3 (docs/CHANTIER_RUNUX_HPC.md): one worker of a parameter sweep of
//! the Robertson problem. scripts/h3_sweep.sh copies this file into a clone of
//! rusty-SUNDIALS as an example and builds it like H0's `robertson`.
//!
//! The solver set-up is the one of rusty-SUNDIALS' examples/robertson.rs; only
//! the three rate constants change, and the state at t = 4e10 is returned.
//!
//! Protocol, one ASCII line per UDP datagram (no authentication: local
//! network only). Numbers that must round-trip exactly are f64 bit patterns
//! in hexadecimal.
//!   H                     -> READY
//!   P id k1 k2 k3         -> R id y1 y2 y3 steps rhs_evals   (or E id message)
//!   Q                     -> BYE, then the program exits with status 0
//!
//! Usage: h3_worker serve PORT    answer datagrams on UDP PORT
//!        h3_worker local         read requests on stdin, answer on stdout
//!                                (the Linux reference run, no network)

use cvode::{Cvode, Method, Task};
use nvector::SerialVector;
use std::io::{BufRead, Write};
use std::net::UdpSocket;

const TIMES: [f64; 12] = [0.4, 4.0, 40.0, 400.0, 4000.0, 40000.0, 4e5, 4e6, 4e7, 4e8, 4e9, 4e10];

/// Solve the Robertson problem with rate constants `k` and return the state
/// at the last output time with the step and right-hand-side counts.
fn solve(k: [f64; 3]) -> Result<([f64; 3], usize, usize), String> {
    let [k1, k2, k3] = k;
    let rhs = move |_t: f64, y: &[f64], ydot: &mut [f64]| -> Result<(), String> {
        ydot[0] = -k1 * y[0] + k3 * y[1] * y[2];
        ydot[1] = k1 * y[0] - k3 * y[1] * y[2] - k2 * y[1] * y[1];
        ydot[2] = k2 * y[1] * y[1];
        Ok(())
    };
    let y0 = SerialVector::from_slice(&[1.0, 0.0, 0.0]);
    let mut solver = Cvode::builder(Method::Bdf)
        .rtol(1e-4)
        .atol(1e-8)
        .max_order(5)
        .init_step(1e-4)
        .max_steps(50000)
        .jacobian(move |_t, y, j| {
            j.cols[0][0] = -k1;
            j.cols[0][1] = k1;
            j.cols[0][2] = 0.0;
            j.cols[1][0] = k3 * y[2];
            j.cols[1][1] = -k3 * y[2] - 2.0 * k2 * y[1];
            j.cols[1][2] = 2.0 * k2 * y[1];
            j.cols[2][0] = k3 * y[1];
            j.cols[2][1] = -k3 * y[1];
            j.cols[2][2] = 0.0;
            Ok(())
        })
        .build(rhs, 0.0, y0)
        .map_err(|e| format!("{e:?}"))?;
    let mut last = [0.0; 3];
    for &tout in &TIMES {
        let (_, y) = solver.solve(tout, Task::Normal).map_err(|e| format!("{e:?}"))?;
        last = [y[0], y[1], y[2]];
    }
    Ok((last, solver.num_steps(), solver.num_rhs_evals()))
}

fn hex_f64(word: &str) -> Option<f64> {
    u64::from_str_radix(word, 16).ok().map(f64::from_bits)
}

/// The answer to one request line; `None` for `Q`.
fn answer(line: &str) -> Option<String> {
    let words: Vec<&str> = line.split_whitespace().collect();
    match words.as_slice() {
        ["H"] => Some("READY".into()),
        ["Q"] => None,
        ["P", id, k1, k2, k3] => {
            let k = [hex_f64(k1), hex_f64(k2), hex_f64(k3)];
            let reply = match k {
                [Some(k1), Some(k2), Some(k3)] => match solve([k1, k2, k3]) {
                    Ok((y, steps, rhs)) => format!(
                        "R {id} {:016x} {:016x} {:016x} {steps} {rhs}",
                        y[0].to_bits(),
                        y[1].to_bits(),
                        y[2].to_bits()
                    ),
                    Err(e) => format!("E {id} {e}"),
                },
                _ => format!("E {id} bad number"),
            };
            Some(reply)
        }
        _ => Some(format!("E ? bad request")),
    }
}

fn serve(port: u16) -> std::io::Result<()> {
    let socket = UdpSocket::bind(("0.0.0.0", port))?;
    println!("h3 worker: listening on UDP {port}");
    let mut buf = [0u8; 1472];
    loop {
        let (n, from) = socket.recv_from(&mut buf)?;
        let line = String::from_utf8_lossy(&buf[..n]).into_owned();
        match answer(&line) {
            Some(reply) => {
                socket.send_to(reply.as_bytes(), from)?;
            }
            None => {
                socket.send_to(b"BYE", from)?;
                println!("h3 worker: quit");
                return Ok(());
            }
        }
    }
}

fn local() -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        match answer(&line?) {
            Some(reply) => writeln!(out, "{reply}")?,
            None => break,
        }
    }
    Ok(())
}

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("serve") => serve(args.get(2).and_then(|p| p.parse().ok()).unwrap_or(7777)),
        Some("local") => local(),
        _ => {
            eprintln!("usage: h3_worker serve PORT | h3_worker local");
            std::process::exit(2);
        }
    }
}

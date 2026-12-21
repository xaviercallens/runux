// SPDX-License-Identifier: GPL-2.0-only
//! Pure-compute jobs that CPU 0 hands to an application processor (step H5b
//! of docs/CHANTIER_RUNUX_HPC.md, see docs/SMP.md), and the protocol of the
//! per-CPU slot that carries them.
//!
//! A job is described by plain numbers (`seed`, `rounds`): the CPU that runs
//! it builds its inputs on its own stack, so nothing but the slot's atomics is
//! shared, and no memory is allocated. The work is [`matmul_job`], a chain of
//! INT8 matrix products ([`crate::int8::matmul_i8`]).

use crate::int8::matmul_i8;

/// Side of the square matrices of [`matmul_job`].
pub const DIM: usize = 16;
/// Elements of one matrix.
pub const CELLS: usize = DIM * DIM;
/// Upper bound on `rounds`, so a job cannot hold a CPU indefinitely.
pub const MAX_ROUNDS: u32 = 1 << 20;

/// Slot states. The slot of CPU `i` moves around the cycle
/// `EMPTY -> POSTED -> RUNNING -> DONE -> EMPTY`; CPU 0 takes the first and
/// last step, the AP the two middle ones. CPU 0 may also withdraw a job the
/// AP has not started (`POSTED -> EMPTY`); since both sides leave `POSTED` by
/// compare-and-swap, exactly one of them wins. Whoever takes a step owns the
/// slot's data until the next state is published.
pub const EMPTY: u8 = 0;
pub const POSTED: u8 = 1;
pub const RUNNING: u8 = 2;
pub const DONE: u8 = 3;

/// Which side may take a step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    /// CPU 0, which posts and collects.
    Boot,
    /// The application processor that owns the slot.
    Ap,
}

/// True when `side` may move a slot from `from` to `to`.
pub fn step(side: Side, from: u8, to: u8) -> bool {
    matches!(
        (side, from, to),
        (Side::Boot, EMPTY, POSTED)
            | (Side::Boot, POSTED, EMPTY)
            | (Side::Ap, POSTED, RUNNING)
            | (Side::Ap, RUNNING, DONE)
            | (Side::Boot, DONE, EMPTY)
    )
}

/// The side that writes the slot's data while it is in `state`: CPU 0 fills
/// the request before `POSTED` and reads the result in `DONE`, the AP writes
/// the result in `RUNNING`. In `POSTED` the request belongs to neither for
/// writing.
pub fn writer(state: u8) -> Option<Side> {
    match state {
        EMPTY | DONE => Some(Side::Boot),
        RUNNING => Some(Side::Ap),
        _ => None,
    }
}

/// xorshift64* step; a zero state is replaced so the sequence never sticks.
fn next(state: &mut u64) -> u64 {
    if *state == 0 {
        *state = 0x9E37_79B9_7F4A_7C15;
    }
    *state ^= *state >> 12;
    *state ^= *state << 25;
    *state ^= *state >> 27;
    state.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

/// Fill `out` with bytes drawn from `seed`.
pub fn fill(seed: u64, out: &mut [i8]) {
    let mut s = seed;
    for v in out.iter_mut() {
        *v = (next(&mut s) >> 56) as i8;
    }
}

/// FNV-1a over the little-endian bytes of `words`, to print a result compactly.
pub fn digest(words: &[i32]) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for w in words {
        for b in w.to_le_bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3);
        }
    }
    h
}

/// `rounds` chained INT8 products of `DIM x DIM` matrices drawn from `seed`:
/// `c = a * b^T`, then `a` takes bits 7..15 of each `c` (so every round
/// depends on the previous one and none can be skipped). Leaves the last
/// product in `c`. Returns `false`, leaving `c` unchanged, when
/// `rounds == 0` or `rounds > MAX_ROUNDS`.
pub fn matmul_job(seed: u64, rounds: u32, c: &mut [i32; CELLS]) -> bool {
    if rounds == 0 || rounds > MAX_ROUNDS {
        return false;
    }
    let mut a = [0i8; CELLS];
    let mut b = [0i8; CELLS];
    fill(seed, &mut a);
    fill(seed ^ 0xB5AD_4ECE_DA1C_E2A9, &mut b);
    let mut out = [0i32; CELLS];
    for _ in 0..rounds {
        // The shapes are constants that `matmul_i8` accepts.
        let shapes_ok = matmul_i8(&a, &b, &mut out, DIM, DIM, DIM);
        debug_assert!(shapes_ok);
        for (x, y) in a.iter_mut().zip(out.iter()) {
            *x = (y >> 7) as i8;
        }
    }
    *c = out;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATES: [u8; 5] = [EMPTY, POSTED, RUNNING, DONE, 4];

    #[test]
    fn the_cycle_is_the_only_path() {
        let mut allowed = Vec::new();
        for side in [Side::Boot, Side::Ap] {
            for from in STATES {
                for to in STATES {
                    if step(side, from, to) {
                        allowed.push((side, from, to));
                    }
                }
            }
        }
        assert_eq!(
            allowed,
            [
                (Side::Boot, EMPTY, POSTED),
                (Side::Boot, POSTED, EMPTY),
                (Side::Boot, DONE, EMPTY),
                (Side::Ap, POSTED, RUNNING),
                (Side::Ap, RUNNING, DONE)
            ]
        );
        // Nobody writes the request while it is posted: CPU 0 wrote it before,
        // and only the side that wins the swap out of `POSTED` writes again.
        assert_eq!(writer(EMPTY), Some(Side::Boot));
        assert_eq!(writer(POSTED), None);
        assert_eq!(writer(RUNNING), Some(Side::Ap));
        assert_eq!(writer(DONE), Some(Side::Boot));
        assert_eq!(writer(4), None);
    }

    fn reference(seed: u64, rounds: u32) -> Vec<i32> {
        let mut a = [0i8; CELLS];
        let mut b = [0i8; CELLS];
        fill(seed, &mut a);
        fill(seed ^ 0xB5AD_4ECE_DA1C_E2A9, &mut b);
        let mut c = vec![0i32; CELLS];
        for _ in 0..rounds {
            for i in 0..DIM {
                for j in 0..DIM {
                    c[i * DIM + j] = (0..DIM).map(|p| a[i * DIM + p] as i32 * b[j * DIM + p] as i32).sum();
                }
            }
            for (x, y) in a.iter_mut().zip(&c) {
                *x = (y >> 7) as i8;
            }
        }
        c
    }

    #[test]
    fn matmul_job_matches_a_plain_reference() {
        for (seed, rounds) in [(0, 1), (1, 2), (42, 7), (u64::MAX, 33)] {
            let mut c = [0i32; CELLS];
            assert!(matmul_job(seed, rounds, &mut c));
            assert_eq!(c.to_vec(), reference(seed, rounds), "seed {seed} rounds {rounds}");
        }
    }

    #[test]
    fn seeds_and_rounds_change_the_result() {
        let mut c1 = [0i32; CELLS];
        let mut c2 = [0i32; CELLS];
        let mut c3 = [0i32; CELLS];
        assert!(matmul_job(1, 5, &mut c1));
        assert!(matmul_job(2, 5, &mut c2));
        assert!(matmul_job(1, 6, &mut c3));
        assert_ne!(c1, c2);
        assert_ne!(c1, c3);
        assert_ne!(digest(&c1), digest(&c2));
        // Rounds stay busy: the chain neither dies out nor saturates.
        assert!(c3.iter().filter(|&&v| v != 0).count() > CELLS / 2);
    }

    #[test]
    fn bad_rounds_leave_the_output_alone() {
        let mut c = [7i32; CELLS];
        assert!(!matmul_job(1, 0, &mut c));
        assert!(!matmul_job(1, MAX_ROUNDS + 1, &mut c));
        assert!(c.iter().all(|&v| v == 7));
    }

    #[test]
    fn fill_is_deterministic_and_varied() {
        let mut a = [0i8; 64];
        let mut b = [0i8; 64];
        fill(0, &mut a);
        fill(0, &mut b);
        assert_eq!(a, b);
        assert!(a.iter().any(|&v| v < 0) && a.iter().any(|&v| v > 0));
        assert_eq!(digest(&[]), 0xCBF2_9CE4_8422_2325);
    }
}

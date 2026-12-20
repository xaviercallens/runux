// SPDX-License-Identifier: GPL-2.0-only
//! The kernel random number generator: a ChaCha20 CRNG with fast key erasure,
//! and the argument rules of `getrandom(2)`. Hardware-independent; the kernel
//! seeds it from RDSEED/RDRAND (`kernel/x86_64/src/random.rs`).
//!
//! Behaviour follows Linux `drivers/char/random.c` (GPL-2.0, v6.x): the key is
//! replaced by the first half of a ChaCha20 block before any output leaves
//! (`crng_fast_key_erasure`), output continues with a 64-bit block counter
//! (`get_random_bytes_user`), and `getrandom` checks its flags before its
//! readiness. Written for RunuX, not copied: the rust-linux-mini-kernel
//! counterpart (`crates/driver_char_random`, commit 2813b68) is an empty stub
//! that returns -ENODEV, so nothing was imported from it.
//!
//! Deviation from Linux: RunuX gathers entropy only once, at boot. A generator
//! that was not seeded then never will be, so where Linux would wait (or, for
//! GRND_INSECURE, hand out unseeded output) RunuX refuses with EAGAIN. It never
//! falls back to a time-based seed.

use crate::linux::errno;

/// `getrandom` flags, as in `include/uapi/linux/random.h`.
pub const GRND_NONBLOCK: u64 = 0x1;
pub const GRND_RANDOM: u64 = 0x2;
pub const GRND_INSECURE: u64 = 0x4;
/// The largest single read or write Linux performs (`MAX_RW_COUNT`).
pub const MAX_RW_COUNT: u64 = 0x7fff_f000;

const CONSTANTS: [u32; 4] = [0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574];

#[inline(always)]
fn quarter(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(7);
}

/// The ChaCha20 block function (RFC 8439 §2.3) on a full 16-word state.
pub fn block(state: &[u32; 16]) -> [u8; 64] {
    let mut x = *state;
    for _ in 0..10 {
        quarter(&mut x, 0, 4, 8, 12);
        quarter(&mut x, 1, 5, 9, 13);
        quarter(&mut x, 2, 6, 10, 14);
        quarter(&mut x, 3, 7, 11, 15);
        quarter(&mut x, 0, 5, 10, 15);
        quarter(&mut x, 1, 6, 11, 12);
        quarter(&mut x, 2, 7, 8, 13);
        quarter(&mut x, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for (i, word) in x.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&word.wrapping_add(state[i]).to_le_bytes());
    }
    out
}

fn words(key: &[u8; 32]) -> [u32; 8] {
    let mut w = [0u32; 8];
    for (i, word) in w.iter_mut().enumerate() {
        *word = u32::from_le_bytes([key[4 * i], key[4 * i + 1], key[4 * i + 2], key[4 * i + 3]]);
    }
    w
}

/// RFC 8439 layout: 32-bit block counter, 96-bit nonce.
pub fn ietf_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let mut s = [0u32; 16];
    s[..4].copy_from_slice(&CONSTANTS);
    s[4..12].copy_from_slice(&words(key));
    s[12] = counter;
    for i in 0..3 {
        s[13 + i] = u32::from_le_bytes([nonce[4 * i], nonce[4 * i + 1], nonce[4 * i + 2], nonce[4 * i + 3]]);
    }
    block(&s)
}

/// Overwrite with zeros in a way the optimiser keeps.
fn wipe(bytes: &mut [u8]) {
    for b in bytes.iter_mut() {
        // SAFETY: `b` is a valid, aligned, exclusive reference.
        unsafe { core::ptr::write_volatile(b, 0) };
    }
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}

/// The generator. Holds a key only once seeded with hardware entropy.
pub struct Crng {
    key: [u8; 32],
    seeded: bool,
}

impl Crng {
    pub const fn new() -> Self {
        Self { key: [0; 32], seeded: false }
    }

    pub fn is_seeded(&self) -> bool {
        self.seeded
    }

    /// Mix `material` into the key and erase the previous key. `credit` marks
    /// the generator seeded: pass true only for hardware entropy.
    pub fn mix(&mut self, material: &[u8], credit: bool) {
        for chunk in material.chunks(32) {
            for (k, m) in self.key.iter_mut().zip(chunk) {
                *k ^= m;
            }
            let mut first = Stream::start(&self.key).first;
            self.key.copy_from_slice(&first[..32]);
            wipe(&mut first);
        }
        self.seeded |= credit;
    }

    /// A one-request output stream (`crng_make_state`): the stored key is
    /// replaced by the first half of block 0 before any byte is produced, so
    /// later compromise of the generator does not reveal this output. `None`
    /// until seeded.
    pub fn stream(&mut self) -> Option<Stream> {
        if !self.seeded {
            return None;
        }
        let s = Stream::start(&self.key);
        self.key.copy_from_slice(&s.first[..32]);
        Some(s)
    }

    /// Fill `out` from a fresh stream; false (and `out` untouched) if unseeded.
    pub fn fill(&mut self, out: &mut [u8]) -> bool {
        match self.stream() {
            Some(mut s) => {
                s.fill(out);
                true
            }
            None => false,
        }
    }
}

impl Default for Crng {
    fn default() -> Self {
        Self::new()
    }
}

/// Output for one request: the second half of block 0, then blocks 1, 2, ...
/// under the pre-erasure key with a 64-bit counter and zero nonce.
pub struct Stream {
    state: [u32; 16],
    first: [u8; 64],
    buf: [u8; 64],
    /// Unread bytes at the end of `buf`.
    left: usize,
}

impl Stream {
    fn start(key: &[u8; 32]) -> Self {
        let mut state = [0u32; 16];
        state[..4].copy_from_slice(&CONSTANTS);
        state[4..12].copy_from_slice(&words(key));
        let first = block(&state);
        state[12] = 1;
        let mut buf = [0u8; 64];
        buf[32..].copy_from_slice(&first[32..]);
        Self { state, first, buf, left: 32 }
    }

    pub fn fill(&mut self, out: &mut [u8]) {
        let mut done = 0;
        while done < out.len() {
            if self.left == 0 {
                self.buf = block(&self.state);
                self.left = 64;
                self.state[12] = self.state[12].wrapping_add(1);
                if self.state[12] == 0 {
                    self.state[13] = self.state[13].wrapping_add(1);
                }
            }
            let n = self.left.min(out.len() - done);
            let at = 64 - self.left;
            out[done..done + n].copy_from_slice(&self.buf[at..at + n]);
            wipe(&mut self.buf[at..at + n]);
            self.left -= n;
            done += n;
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        wipe(&mut self.first);
        wipe(&mut self.buf);
        for w in self.state.iter_mut() {
            // SAFETY: valid, aligned, exclusive reference.
            unsafe { core::ptr::write_volatile(w, 0) };
        }
    }
}

/// `getrandom` argument rules, in Linux's order: unknown flags, then
/// GRND_INSECURE with GRND_RANDOM, then readiness (EAGAIN; see module notes).
pub fn getrandom_check(flags: u64, seeded: bool) -> Result<(), u64> {
    if flags & !(GRND_NONBLOCK | GRND_RANDOM | GRND_INSECURE) != 0 {
        return Err(errno::EINVAL);
    }
    if flags & (GRND_INSECURE | GRND_RANDOM) == GRND_INSECURE | GRND_RANDOM {
        return Err(errno::EINVAL);
    }
    if !seeded {
        return Err(errno::EAGAIN);
    }
    Ok(())
}

/// Plausibility of hardware RNG words, after Linux
/// `arch/x86/kernel/cpu/rdrand.c` (`x86_init_rdrand`, SAMPLES 8, MIN_CHANGE 5):
/// a source whose consecutive words rarely change is stuck (as some AMD parts
/// returned all ones after resume) and is not used.
pub fn samples_plausible(samples: &[u64]) -> bool {
    const MIN_CHANGE: usize = 5;
    samples.len() >= 8 && samples.windows(2).filter(|w| w[0] != w[1]).count() >= MIN_CHANGE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> std::vec::Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    fn seq_key() -> [u8; 32] {
        core::array::from_fn(|i| i as u8)
    }

    #[test]
    fn rfc8439_quarter_round_2_1_1() {
        let mut s = [0u32; 16];
        s[0] = 0x1111_1111;
        s[1] = 0x0102_0304;
        s[2] = 0x9b8d_6f43;
        s[3] = 0x0123_4567;
        quarter(&mut s, 0, 1, 2, 3);
        assert_eq!(&s[..4], &[0xea2a_92f4, 0xcb1c_f8ce, 0x4581_472e, 0x5881_c4bb]);
    }

    #[test]
    fn rfc8439_block_2_3_2() {
        let nonce: [u8; 12] = hex("000000090000004a00000000").try_into().unwrap();
        let out = ietf_block(&seq_key(), 1, &nonce);
        let want = hex(
            "10f1e7e4d13b5915500fdd1fa32071c4c7d1f4c733c068030422aa9ac3d46c4e\
             d2826446079faa0914c2d705d98b02a2b5129cd1de164eb9cbd083e8a2503c4e",
        );
        assert_eq!(&out[..], &want[..]);
    }

    #[test]
    fn rfc8439_appendix_a1_vectors_1_and_2() {
        let one = hex(
            "76b8e0ada0f13d90405d6ae55386bd28bdd219b8a08ded1aa836efcc8b770dc7\
             da41597c5157488d7724e03fb8d84a376a43b8f41518a11cc387b669b2ee6586",
        );
        let two = hex(
            "9f07e7be5551387a98ba977c732d080dcb0f29a048e3656912c6533e32ee7aed\
             29b721769ce64e43d57133b074d839d531ed1f28510afb45ace10a1f4b794d6f",
        );
        assert_eq!(&ietf_block(&[0; 32], 0, &[0; 12])[..], &one[..]);
        assert_eq!(&ietf_block(&[0; 32], 1, &[0; 12])[..], &two[..]);
    }

    #[test]
    fn rfc8439_encryption_2_4_2() {
        let pt = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let nonce: [u8; 12] = hex("000000000000004a00000000").try_into().unwrap();
        let mut ct = std::vec::Vec::new();
        for (i, chunk) in pt.chunks(64).enumerate() {
            let ks = ietf_block(&seq_key(), 1 + i as u32, &nonce);
            ct.extend(chunk.iter().zip(ks.iter()).map(|(p, k)| p ^ k));
        }
        let want = hex(
            "6e2e359a2568f98041ba0728dd0d6981e97e7aec1d4360c20a27afccfd9fae0b\
             f91b65c5524733ab8f593dabcd62b3571639d624e65152ab8f530c359f0861d8\
             07ca0dbf500d6a6156a38e088a22b65e52bc514d16ccf806818ce91ab7793736\
             5af90bbf74a35be6b40b8eedf2785e42874d",
        );
        assert_eq!(ct, want);
    }

    #[test]
    fn unseeded_produces_nothing() {
        let mut c = Crng::new();
        let mut out = [0xaau8; 16];
        assert!(!c.fill(&mut out));
        assert_eq!(out, [0xaa; 16]);
        assert!(c.stream().is_none());
        // Uncredited input (a write to /dev/urandom) does not seed it.
        c.mix(b"time-of-day is not entropy", false);
        assert!(!c.is_seeded());
        assert!(!c.fill(&mut out));
    }

    #[test]
    fn stream_layout_and_key_erasure() {
        // Seed so that the key is exactly K, then check the stream against
        // ChaCha20 blocks computed independently with the same key.
        let mut c = Crng::new();
        c.key = seq_key();
        c.seeded = true;
        let mut out = [0u8; 32 + 64 * 3 + 5];
        assert!(c.fill(&mut out));
        let mut state = [0u32; 16];
        state[..4].copy_from_slice(&CONSTANTS);
        state[4..12].copy_from_slice(&words(&seq_key()));
        let b0 = block(&state);
        assert_eq!(&out[..32], &b0[32..]);
        for i in 1..=4u32 {
            state[12] = i;
            let b = block(&state);
            let at = 32 + 64 * (i as usize - 1);
            let n = (out.len() - at).min(64);
            assert_eq!(&out[at..at + n], &b[..n]);
        }
        // The stored key is now the first half of block 0, not the old key.
        assert_eq!(&c.key[..], &b0[..32]);
        // A second request continues from the new key and differs.
        let mut again = [0u8; 32];
        assert!(c.fill(&mut again));
        assert_ne!(&again[..], &out[..32]);
    }

    #[test]
    fn split_reads_equal_one_read() {
        let mut a = Crng::new();
        a.mix(&[7u8; 32], true);
        let mut b = Crng::new();
        b.mix(&[7u8; 32], true);
        let mut whole = [0u8; 1000];
        a.stream().unwrap().fill(&mut whole);
        let mut s = b.stream().unwrap();
        let mut parts = [0u8; 1000];
        let mut at = 0;
        for n in [1, 31, 33, 64, 100, 7, 500, 264] {
            s.fill(&mut parts[at..at + n]);
            at += n;
        }
        assert_eq!(at, 1000);
        assert_eq!(whole, parts);
    }

    #[test]
    fn counter_carries_into_high_word() {
        let mut s = Stream::start(&seq_key());
        s.state[12] = u32::MAX;
        let mut out = [0u8; 32 + 128];
        s.fill(&mut out);
        assert_eq!((s.state[12], s.state[13]), (1, 1));
    }

    #[test]
    fn mixing_changes_output_and_is_deterministic() {
        let mut a = Crng::new();
        let mut b = Crng::new();
        a.mix(&[1u8; 40], true);
        b.mix(&[1u8; 40], true);
        let (mut x, mut y) = ([0u8; 48], [0u8; 48]);
        a.fill(&mut x);
        b.fill(&mut y);
        assert_eq!(x, y);
        b.mix(b"extra", false);
        a.fill(&mut x);
        b.fill(&mut y);
        assert_ne!(x, y);
    }

    #[test]
    fn getrandom_flag_rules() {
        assert_eq!(getrandom_check(0, true), Ok(()));
        assert_eq!(getrandom_check(GRND_NONBLOCK | GRND_RANDOM, true), Ok(()));
        assert_eq!(getrandom_check(GRND_INSECURE, true), Ok(()));
        assert_eq!(getrandom_check(8, true), Err(errno::EINVAL));
        assert_eq!(getrandom_check(GRND_INSECURE | GRND_RANDOM, true), Err(errno::EINVAL));
        // Flags are checked before readiness, as in Linux.
        assert_eq!(getrandom_check(8, false), Err(errno::EINVAL));
        for f in [0, GRND_NONBLOCK, GRND_RANDOM, GRND_INSECURE] {
            assert_eq!(getrandom_check(f, false), Err(errno::EAGAIN));
        }
    }

    #[test]
    fn hardware_sample_plausibility() {
        assert!(!samples_plausible(&[u64::MAX; 8]));
        assert!(!samples_plausible(&[0, 0, 0, 0, 1, 1, 1, 1]));
        assert!(!samples_plausible(&[1, 2, 3]));
        assert!(samples_plausible(&[1, 2, 3, 4, 5, 6, 7, 8]));
        assert!(samples_plausible(&[1, 2, 2, 3, 4, 5, 6, 7]));
    }
}

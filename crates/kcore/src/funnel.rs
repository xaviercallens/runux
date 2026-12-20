//! Funnel hashing: an insert-only, fixed-capacity, open-addressed map that
//! never moves an entry. Farach-Colton, Krapivin and Kuszmaul, "Optimal Bounds
//! for Open Addressing Without Reordering", arXiv 2501.02305 (2025), Theorem 2.
//!
//! The table is filled to `1 - 2^-k`. There is no removal: the paper does not
//! cover it, and lookups stop at the first empty slot.

use alloc::vec::Vec;

/// Level `i` is `buckets` buckets of `beta` slots from slot `start`.
#[derive(Clone, Copy)]
struct Level {
    start: usize,
    buckets: usize,
}

pub struct FunnelMap<V> {
    slots: Vec<Option<(u64, V)>>,
    levels: Vec<Level>,
    beta: usize,
    /// Special array: `[b_start, c_start)` is probed uniformly, the rest is
    /// buckets of `2 * loglog` slots chosen by the emptier of two.
    b_start: usize,
    c_start: usize,
    loglog: usize,
    len: usize,
    capacity: usize,
}

/// SplitMix64 of the key and a per-use seed.
fn hash(key: u64, seed: u64) -> u64 {
    let mut z = key.wrapping_add(seed.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

enum Found {
    Key(usize),
    Empty(usize),
    Neither,
}

impl<V: Copy> FunnelMap<V> {
    /// A table of `n` slots that accepts `n - n / 2^k` keys. `k` is 3 to 16 and
    /// `n` at least 1024. None if the arguments or the allocation fail.
    pub fn new(n: usize, k: u32) -> Option<Self> {
        if n < 1024 || !(3..=16).contains(&k) {
            return None;
        }
        let beta = 2 * k as usize;
        let alpha = 4 * k as usize + 10;
        let special_min = (n >> k).div_ceil(2);
        let main = (n - special_min) / beta * beta;
        let special = n - main;
        let buckets = main / beta;
        // Bucket counts shrink by 3/4 per level; level 0 takes the remainder.
        let mut weights = Vec::new();
        weights.try_reserve_exact(alpha).ok()?;
        let mut w: u64 = 1 << 32;
        for _ in 0..alpha {
            weights.push(w);
            w = w * 3 / 4;
        }
        let total: u64 = weights.iter().sum();
        let mut counts = Vec::new();
        counts.try_reserve_exact(alpha).ok()?;
        for w in &weights {
            counts.push((buckets as u128 * *w as u128 / total as u128) as usize);
        }
        counts[0] += buckets - counts.iter().sum::<usize>();
        let mut levels = Vec::new();
        levels.try_reserve_exact(alpha).ok()?;
        let mut start = 0;
        for &c in counts.iter().filter(|&&c| c > 0) {
            levels.push(Level { start, buckets: c });
            start += c * beta;
        }
        let mut slots = Vec::new();
        slots.try_reserve_exact(n).ok()?;
        slots.resize(n, None);
        let loglog = (usize::BITS - (usize::BITS - n.leading_zeros()).leading_zeros()) as usize;
        Some(Self {
            slots,
            levels,
            beta,
            b_start: main,
            c_start: main + special / 2,
            loglog,
            len: 0,
            capacity: n - (n >> k),
        })
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Scan `len` slots from `from`, counting inspections in `probes`.
    fn scan(&self, from: usize, len: usize, key: u64, probes: &mut usize) -> Found {
        for at in from..from + len {
            *probes += 1;
            match self.slots[at] {
                None => return Found::Empty(at),
                Some((k, _)) if k == key => return Found::Key(at),
                Some(_) => {}
            }
        }
        Found::Neither
    }

    /// Where `key` is, or where it would be inserted.
    fn find(&self, key: u64, probes: &mut usize) -> Found {
        for (i, level) in self.levels.iter().enumerate() {
            let j = (hash(key, i as u64) % level.buckets as u64) as usize;
            match self.scan(level.start + j * self.beta, self.beta, key, probes) {
                Found::Neither => {}
                found => return found,
            }
        }
        let b_len = (self.c_start - self.b_start) as u64;
        for t in 0..self.loglog {
            let at = self.b_start + (hash(key, 1000 + t as u64) % b_len.max(1)) as usize;
            match self.scan(at, 1, key, probes) {
                Found::Neither => {}
                found => return found,
            }
        }
        let size = 2 * self.loglog;
        let count = (self.slots.len() - self.c_start) / size;
        if count == 0 {
            return Found::Neither;
        }
        // Two choices: the key may be in either; insert into the emptier.
        let mut best: Option<(usize, usize)> = None;
        for seed in [2000, 2001] {
            let start = self.c_start + (hash(key, seed) % count as u64) as usize * size;
            match self.scan(start, size, key, probes) {
                Found::Key(at) => return Found::Key(at),
                Found::Empty(at) => {
                    let used = at - start;
                    if best.is_none_or(|(u, _)| used < u) {
                        best = Some((used, at));
                    }
                }
                Found::Neither => {}
            }
        }
        best.map_or(Found::Neither, |(_, at)| Found::Empty(at))
    }

    /// Insert or replace. Err if the table is at capacity or the key's probe
    /// sequence is exhausted (possible with small probability).
    pub fn insert(&mut self, key: u64, value: V) -> Result<Option<V>, V> {
        match self.find(key, &mut 0) {
            Found::Key(at) => Ok(self.slots[at].replace((key, value)).map(|e| e.1)),
            Found::Empty(at) if self.len < self.capacity => {
                self.slots[at] = Some((key, value));
                self.len += 1;
                Ok(None)
            }
            _ => Err(value),
        }
    }

    pub fn get(&self, key: u64) -> Option<V> {
        match self.find(key, &mut 0) {
            Found::Key(at) => self.slots[at].map(|e| e.1),
            _ => None,
        }
    }

    /// Slots a lookup of `key` inspects.
    pub fn probes(&self, key: u64) -> usize {
        let mut n = 0;
        self.find(key, &mut n);
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_to_capacity_and_finds_every_key() {
        for k in [3, 4, 5] {
            let mut m = FunnelMap::new(1 << 14, k).unwrap();
            let n = m.capacity() as u64;
            for key in 0..n {
                assert_eq!(m.insert(key * 7919, key), Ok(None), "k={k} key={key}");
            }
            assert_eq!(m.len() as u64, n);
            for key in 0..n {
                assert_eq!(m.get(key * 7919), Some(key));
            }
            for key in n..n + 1000 {
                assert_eq!(m.get(key * 7919), None);
            }
            assert_eq!(m.insert(u64::MAX, 0), Err(0), "full table must refuse");
            assert_eq!(m.insert(0, 5), Ok(Some(0)), "replace still works when full");
        }
    }

    #[test]
    fn rejects_bad_arguments() {
        assert!(FunnelMap::<u8>::new(100, 3).is_none());
        assert!(FunnelMap::<u8>::new(1 << 14, 2).is_none());
    }
}

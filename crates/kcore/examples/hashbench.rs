//! Funnel hashing against linear probing at equal load: slots inspected and
//! host time per lookup. `cargo run --release -p kcore --example hashbench`
use kcore::funnel::FunnelMap;
use std::hint::black_box;
use std::time::Instant;

struct Linear(Vec<Option<(u64, u64)>>);

impl Linear {
    fn at(&self, key: u64) -> usize {
        let mut z = key.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        z ^= z >> 32;
        z = z.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        ((z ^ (z >> 29)) as usize) & (self.0.len() - 1)
    }
    /// (slot holding the key or first empty one, slots inspected)
    fn find(&self, key: u64) -> (usize, usize) {
        let (mut at, mut probes) = (self.at(key), 1);
        while matches!(self.0[at], Some((k, _)) if k != key) {
            at = (at + 1) & (self.0.len() - 1);
            probes += 1;
        }
        (at, probes)
    }
}

fn key(i: u64) -> u64 {
    i.wrapping_mul(0x2545_F491_4F6C_DD1D) ^ 0x5555
}

fn main() {
    println!("| slots | load | table | hit probes mean/max | miss probes mean/max | hit ns | miss ns |");
    println!("|---|---|---|---|---|---|---|");
    for bits in [12u32, 20] {
        for k in [3u32, 4, 5, 6] {
            let n = 1usize << bits;
            let count = (n - (n >> k)) as u64;
            let mut funnel = FunnelMap::new(n, k).unwrap();
            let mut linear = Linear(vec![None; n]);
            let mut inserted = 0;
            for i in 0..count {
                if funnel.insert(key(i), i).is_ok() {
                    inserted += 1;
                }
                let at = linear.find(key(i)).0;
                linear.0[at] = Some((key(i), i));
            }
            assert_eq!(inserted, count, "funnel overflow at bits={bits} k={k}");
            let load = 100.0 * (1.0 - 1.0 / f64::from(1u32 << k));
            let stats = |f: &dyn Fn(u64) -> usize, from: u64| {
                let (mut sum, mut max) = (0, 0);
                for i in from..from + count {
                    let p = f(key(i));
                    sum += p;
                    max = max.max(p);
                }
                format!("{:.1} / {max}", sum as f64 / count as f64)
            };
            let time = |f: &dyn Fn(u64) -> bool, from: u64| {
                let rounds = (4_000_000 / count).max(1);
                let t = Instant::now();
                for _ in 0..rounds {
                    for i in from..from + count {
                        // A stride, so that lookups are not in insertion order.
                        black_box(f(key(from + (i - from) * 7919 % count)));
                    }
                }
                t.elapsed().as_nanos() as f64 / (rounds * count) as f64
            };
            println!(
                "| {n} | {load:.1}% | funnel | {} | {} | {:.1} | {:.1} |",
                stats(&|x| funnel.probes(x), 0),
                stats(&|x| funnel.probes(x), count),
                time(&|x| funnel.get(x).is_some(), 0),
                time(&|x| funnel.get(x).is_some(), count),
            );
            println!(
                "| {n} | {load:.1}% | linear | {} | {} | {:.1} | {:.1} |",
                stats(&|x| linear.find(x).1, 0),
                stats(&|x| linear.find(x).1, count),
                time(&|x| linear.0[linear.find(x).0].is_some(), 0),
                time(&|x| linear.0[linear.find(x).0].is_some(), count),
            );
        }
    }
}

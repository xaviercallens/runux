//! Bounded FIFO used by kernel message channels.

pub struct Queue<const N: usize> {
    items: [u64; N],
    head: usize,
    len: usize,
}

impl<const N: usize> Default for Queue<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Queue<N> {
    pub const fn new() -> Self {
        Self { items: [0; N], head: 0, len: 0 }
    }

    /// Returns false when full.
    pub fn push(&mut self, v: u64) -> bool {
        if self.len == N {
            return false;
        }
        self.items[(self.head + self.len) % N] = v;
        self.len += 1;
        true
    }

    pub fn pop(&mut self) -> Option<u64> {
        if self.len == 0 {
            return None;
        }
        // `head` is always below N; the `%` lets the compiler see that.
        let v = self.items[self.head % N];
        self.head = (self.head + 1) % N;
        self.len -= 1;
        Some(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifo_order_full_and_empty() {
        let mut q: Queue<3> = Queue::new();
        assert_eq!(q.pop(), None);
        assert!(q.push(1) && q.push(2) && q.push(3));
        assert!(!q.push(4));
        assert_eq!(q.pop(), Some(1));
        assert!(q.push(4));
        assert_eq!([q.pop(), q.pop(), q.pop(), q.pop()], [Some(2), Some(3), Some(4), None]);
    }
}

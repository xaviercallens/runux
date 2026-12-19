//! A bounded FIFO of pending work, without duplicates. Mirrors `enqueue` in
//! `specs/lean4/RunuxSpec/Deferred.lean`.

pub struct WorkQueue<T: Copy + PartialEq, const N: usize> {
    items: [Option<T>; N],
    head: usize,
    len: usize,
}

impl<T: Copy + PartialEq, const N: usize> Default for WorkQueue<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy + PartialEq, const N: usize> WorkQueue<T, N> {
    pub const fn new() -> Self {
        Self { items: [None; N], head: 0, len: 0 }
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns false if `item` is already pending or the queue is full.
    pub fn push(&mut self, item: T) -> bool {
        let pending = (0..self.len).any(|k| self.items[(self.head + k) % N] == Some(item));
        if pending || self.len == N {
            return false;
        }
        self.items[(self.head + self.len) % N] = Some(item);
        self.len += 1;
        true
    }

    pub fn pop(&mut self) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        let item = self.items[self.head].take();
        self.head = (self.head + 1) % N;
        self.len -= 1;
        item
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifo_without_duplicates() {
        let mut q: WorkQueue<u32, 3> = WorkQueue::new();
        assert!(q.push(1) && q.push(2));
        assert!(!q.push(1));
        assert!(q.push(3));
        assert!(!q.push(4), "full");
        assert_eq!(q.pop(), Some(1));
        assert!(q.push(1), "may be queued again once taken");
        assert_eq!([q.pop(), q.pop(), q.pop(), q.pop()], [Some(2), Some(3), Some(1), None]);
        assert!(q.is_empty());
    }
}

//! Fixed-size byte ring holding the most recent console output.

pub struct LogRing<const N: usize> {
    buf: [u8; N],
    written: usize,
}

impl<const N: usize> Default for LogRing<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> LogRing<N> {
    pub const fn new() -> Self {
        Self { buf: [0; N], written: 0 }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.buf[self.written % N] = b;
            self.written = self.written.wrapping_add(1);
        }
    }

    /// True if `needle` occurs in the retained text.
    pub fn contains(&self, needle: &[u8]) -> bool {
        let len = self.written.min(N);
        if needle.is_empty() || needle.len() > len {
            return needle.is_empty();
        }
        let start = self.written - len;
        (0..=len - needle.len())
            .any(|i| needle.iter().enumerate().all(|(k, &c)| self.buf[(start + i + k) % N] == c))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_text_across_wraparound() {
        let mut r: LogRing<8> = LogRing::new();
        r.push(b"abcdef");
        r.push(b"ghij");
        assert!(r.contains(b"ghij"));
        assert!(r.contains(b"cdefghij"));
        assert!(!r.contains(b"ab"), "overwritten text must be gone");
    }

    #[test]
    fn needle_longer_than_content() {
        let mut r: LogRing<8> = LogRing::new();
        r.push(b"ab");
        assert!(!r.contains(b"abc"));
        assert!(r.contains(b""));
    }
}

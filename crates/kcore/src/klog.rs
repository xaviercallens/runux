// SPDX-License-Identifier: GPL-2.0-only
//! The kernel log: a bounded ring of leveled, timestamped records, and the
//! text formats of `syslog(2)` and `/dev/kmsg`.
//!
//! Written for RunuX; the behaviour follows Linux `kernel/printk/printk.c`.
//! Nothing is imported from `xaviercallens/rust-linux-mini-kernel`: its
//! `crates/printk/src/lib.rs` (commit 2813b68) only writes bytes to COM1 and
//! has no buffer, level, timestamp or `syslog`.
//!
//! Records are numbered from 0. The ring keeps the latest `N`; a reader that
//! falls behind resumes at the oldest one kept.

/// Text bytes of one record; a longer line is cut.
pub const TEXT_MAX: usize = 120;
/// Longest record in the `syslog` format.
pub const SYSLOG_MAX: usize = TEXT_MAX + 48;
/// Longest record in the `/dev/kmsg` format, where one byte may become four.
pub const KMSG_MAX: usize = 4 * TEXT_MAX + 64;

pub const EMERG: u32 = 0;
pub const WARNING: u32 = 4;
pub const INFO: u32 = 6;
/// The facility of records written by programs.
pub const USER: u32 = 1;

#[derive(Clone, Copy)]
pub struct Record {
    /// Facility times 8 plus level.
    pub prio: u32,
    /// Clock reading at the start of the line, in the caller's unit.
    pub stamp: u64,
    len: u8,
    text: [u8; TEXT_MAX],
}

impl Record {
    const EMPTY: Self = Self { prio: 0, stamp: 0, len: 0, text: [0; TEXT_MAX] };

    pub fn text(&self) -> &[u8] {
        &self.text[..usize::from(self.len)]
    }

    fn append(&mut self, byte: u8) {
        if let Some(slot) = self.text.get_mut(usize::from(self.len)) {
            *slot = byte;
            self.len += 1;
        }
    }
}

pub struct KernelLog<const N: usize> {
    records: [Record; N],
    next: u64,
    /// A line that has not had its newline yet.
    line: Record,
    open: bool,
}

impl<const N: usize> Default for KernelLog<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> KernelLog<N> {
    pub const fn new() -> Self {
        Self { records: [Record::EMPTY; N], next: 0, line: Record::EMPTY, open: false }
    }

    /// Add console text. Each newline ends a record; empty lines are dropped.
    /// The level and time are those of the first piece of a line.
    pub fn write(&mut self, prio: u32, stamp: u64, bytes: &[u8]) {
        for &b in bytes {
            if b == b'\n' {
                self.flush();
                continue;
            }
            if !self.open {
                self.line = Record { prio, stamp, ..Record::EMPTY };
                self.open = true;
            }
            self.line.append(b);
        }
    }

    /// Add `text` as records of its own, one per line, leaving an unfinished
    /// line as it is.
    pub fn push(&mut self, prio: u32, stamp: u64, text: &[u8]) {
        for part in text.split(|&b| b == b'\n').filter(|part| !part.is_empty()) {
            let mut record = Record { prio, stamp, ..Record::EMPTY };
            part.iter().for_each(|&b| record.append(b));
            self.store(record);
        }
    }

    fn store(&mut self, record: Record) {
        self.records[(self.next % N as u64) as usize] = record;
        self.next += 1;
    }

    /// End the unfinished line, if there is one.
    pub fn flush(&mut self) {
        if core::mem::take(&mut self.open) {
            self.store(self.line);
        }
    }

    /// The number the next record will have.
    pub fn next_seq(&self) -> u64 {
        self.next
    }

    /// The oldest record kept.
    pub fn first_seq(&self) -> u64 {
        self.next.saturating_sub(N as u64)
    }

    pub fn get(&self, seq: u64) -> Option<&Record> {
        (self.first_seq()..self.next).contains(&seq).then(|| &self.records[(seq % N as u64) as usize])
    }
}

/// A cursor over `out`; what does not fit is dropped.
struct Out<'a> {
    out: &'a mut [u8],
    len: usize,
}

impl Out<'_> {
    fn push(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if let Some(slot) = self.out.get_mut(self.len) {
                *slot = b;
                self.len += 1;
            }
        }
    }
}

impl core::fmt::Write for Out<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.push(s.as_bytes());
        Ok(())
    }
}

/// `<prio>[seconds.micros] text\n`, as `syslog(2)` returns it.
pub fn format_syslog(r: &Record, micros: u64, out: &mut [u8]) -> usize {
    let mut o = Out { out, len: 0 };
    let (s, us) = (micros / 1_000_000, micros % 1_000_000);
    // `Out` never fails.
    let _ = core::fmt::Write::write_fmt(&mut o, format_args!("<{}>[{s:5}.{us:06}] ", r.prio));
    o.push(r.text());
    o.push(b"\n");
    o.len
}

/// `prio,seq,micros,-;text\n`, as `/dev/kmsg` returns it, with unprintable
/// bytes and backslashes as `\xNN`.
pub fn format_kmsg(seq: u64, r: &Record, micros: u64, out: &mut [u8]) -> usize {
    let mut o = Out { out, len: 0 };
    let _ = core::fmt::Write::write_fmt(&mut o, format_args!("{},{seq},{micros},-;", r.prio));
    for &b in r.text() {
        if (b' '..0x7f).contains(&b) && b != b'\\' {
            o.push(&[b]);
        } else {
            let _ = core::fmt::Write::write_fmt(&mut o, format_args!("\\x{b:02x}"));
        }
    }
    o.push(b"\n");
    o.len
}

/// Split the optional `<N>` of a `/dev/kmsg` write from its text. The result
/// never claims to come from the kernel (facility 0).
pub fn parse_prefix(bytes: &[u8]) -> (u32, &[u8]) {
    let mut prio = WARNING;
    let mut text = bytes;
    if let Some(rest) = bytes.strip_prefix(b"<") {
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        if (1..=4).contains(&digits) && rest.get(digits) == Some(&b'>') {
            prio = rest[..digits].iter().fold(0, |v, &d| v * 10 + u32::from(d - b'0'));
            text = &rest[digits + 1..];
        }
    }
    if prio >> 3 == 0 {
        prio |= USER << 3;
    }
    (prio, text)
}

/// The reading positions of `syslog(2)`, one set for the whole system.
#[derive(Default)]
pub struct Syslog {
    /// Next record of action 2, and how much of it was already returned.
    read_seq: u64,
    read_off: usize,
    /// Records before this one were cleared (actions 4 and 5).
    pub clear_seq: u64,
}

impl Syslog {
    pub const fn new() -> Self {
        Self { read_seq: 0, read_off: 0, clear_seq: 0 }
    }

    /// Action 2: fill `out` with unread text, consuming it. A record that does
    /// not fit is continued by the next call. Zero means nothing is unread.
    pub fn read<const N: usize>(
        &mut self,
        log: &KernelLog<N>,
        micros: impl Fn(u64) -> u64,
        out: &mut [u8],
    ) -> usize {
        let mut done = 0;
        while done < out.len() {
            if self.read_seq < log.first_seq() {
                (self.read_seq, self.read_off) = (log.first_seq(), 0);
            }
            let Some(r) = log.get(self.read_seq) else { break };
            let mut line = [0; SYSLOG_MAX];
            let len = format_syslog(r, micros(r.stamp), &mut line);
            let n = (len - self.read_off).min(out.len() - done);
            out[done..done + n].copy_from_slice(&line[self.read_off..self.read_off + n]);
            done += n;
            self.read_off += n;
            if self.read_off == len {
                (self.read_seq, self.read_off) = (self.read_seq + 1, 0);
            }
        }
        done
    }

    /// Actions 3 and 4: the first record to return so that the latest whole
    /// records since the last clear fit in `room` bytes.
    pub fn read_all_start<const N: usize>(
        &self,
        log: &KernelLog<N>,
        micros: impl Fn(u64) -> u64,
        room: usize,
    ) -> u64 {
        let oldest = self.clear_seq.max(log.first_seq());
        let mut start = log.next_seq();
        let mut used = 0;
        let mut line = [0; SYSLOG_MAX];
        while start > oldest {
            let Some(r) = log.get(start - 1) else { break };
            used += format_syslog(r, micros(r.stamp), &mut line);
            if used > room {
                break;
            }
            start -= 1;
        }
        start
    }

    /// Action 9: bytes that action 2 would still return.
    pub fn unread<const N: usize>(&self, log: &KernelLog<N>, micros: impl Fn(u64) -> u64) -> usize {
        let from = self.read_seq.max(log.first_seq());
        let mut line = [0; SYSLOG_MAX];
        let total: usize = (from..log.next_seq())
            .filter_map(|seq| log.get(seq))
            .map(|r| format_syslog(r, micros(r.stamp), &mut line))
            .sum();
        total - if from == self.read_seq { self.read_off.min(total) } else { 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn us(stamp: u64) -> u64 {
        stamp
    }

    fn text<const N: usize>(log: &KernelLog<N>, seq: u64) -> &[u8] {
        log.get(seq).map_or(b"", Record::text)
    }

    fn line<const N: usize>(log: &mut KernelLog<N>, i: u64) {
        log.write(INFO, i, format!("m{i}\n").as_bytes());
    }

    #[test]
    fn lines_are_assembled_from_pieces() {
        let mut log: KernelLog<4> = KernelLog::new();
        log.write(WARNING, 5, b"ab");
        assert_eq!(log.next_seq(), 0, "an unfinished line is not a record");
        log.write(INFO, 9, b"c\n\nd\n");
        assert_eq!(log.next_seq(), 2, "the empty line is dropped");
        let first = log.get(0).unwrap();
        assert_eq!((first.text(), first.prio, first.stamp), (&b"abc"[..], WARNING, 5));
        assert_eq!(text(&log, 1), b"d");
    }

    #[test]
    fn push_does_not_join_an_unfinished_line() {
        let mut log: KernelLog<4> = KernelLog::new();
        log.write(INFO, 0, b"kernel ");
        log.push(12, 1, b"one\n\ntwo\n");
        log.write(INFO, 2, b"line\n");
        assert_eq!([text(&log, 0), text(&log, 1), text(&log, 2)], [&b"one"[..], b"two", b"kernel line"]);
    }

    #[test]
    fn long_line_is_cut_and_the_next_is_whole() {
        let mut log: KernelLog<2> = KernelLog::new();
        log.write(INFO, 0, &[b'x'; 300]);
        log.write(INFO, 0, b"\nok\n");
        assert_eq!(text(&log, 0), &[b'x'; TEXT_MAX]);
        assert_eq!(text(&log, 1), b"ok");
    }

    #[test]
    fn wrap_around_keeps_the_latest_records() {
        let mut log: KernelLog<4> = KernelLog::new();
        (0..11).for_each(|i| line(&mut log, i));
        assert_eq!((log.first_seq(), log.next_seq()), (7, 11));
        assert!(log.get(6).is_none() && log.get(11).is_none());
        for i in 7..11 {
            assert_eq!(text(&log, i), format!("m{i}").as_bytes());
        }
    }

    #[test]
    fn formats() {
        let mut log: KernelLog<2> = KernelLog::new();
        log.write(14, 12_000_034, b"a\\b\x01\n");
        let r = log.get(0).unwrap();
        let mut out = [0; KMSG_MAX];
        let n = format_syslog(r, r.stamp, &mut out);
        assert_eq!(&out[..n], b"<14>[   12.000034] a\\b\x01\n");
        let n = format_kmsg(0, r, r.stamp, &mut out);
        assert_eq!(&out[..n], b"14,0,12000034,-;a\\x5cb\\x01\n");
    }

    #[test]
    fn longest_records_fit_their_buffers() {
        let mut log: KernelLog<1> = KernelLog::new();
        log.write(u32::MAX, u64::MAX, &[1; TEXT_MAX]);
        log.flush();
        let r = log.get(0).unwrap();
        let mut out = [0; KMSG_MAX];
        assert_eq!(out[format_syslog(r, u64::MAX, &mut out[..SYSLOG_MAX]) - 1], b'\n');
        assert_eq!(out[format_kmsg(u64::MAX, r, u64::MAX, &mut out) - 1], b'\n');
    }

    #[test]
    fn user_prefix_cannot_claim_to_be_the_kernel() {
        assert_eq!(parse_prefix(b"hi"), (12, &b"hi"[..]));
        assert_eq!(parse_prefix(b"<3>hi"), (11, &b"hi"[..]));
        assert_eq!(parse_prefix(b"<30>hi"), (30, &b"hi"[..]));
        assert_eq!(parse_prefix(b"<>hi"), (12, &b"<>hi"[..]));
        assert_eq!(parse_prefix(b"<12345>x"), (12, &b"<12345>x"[..]));
    }

    #[test]
    fn read_consumes_across_calls_and_survives_overwrite() {
        let mut log: KernelLog<4> = KernelLog::new();
        let mut state = Syslog::new();
        line(&mut log, 0);
        let whole = state.unread(&log, us);
        let mut head = [0; 3];
        assert_eq!(state.read(&log, us, &mut head), 3);
        assert_eq!(&head, b"<6>");
        assert_eq!(state.unread(&log, us), whole - 3);
        let mut rest = [0; 64];
        let n = state.read(&log, us, &mut rest);
        assert_eq!(&rest[..n], b"[    0.000000] m0\n");
        assert_eq!(state.read(&log, us, &mut rest), 0);
        // Half a record is read, then it is overwritten.
        line(&mut log, 1);
        state.read(&log, us, &mut head);
        (2..12).for_each(|i| line(&mut log, i));
        let n = state.read(&log, us, &mut rest);
        assert!(rest[..n].starts_with(b"<6>[    0.000008] m8\n"), "resumes at the oldest, from its start");
    }

    #[test]
    fn read_all_takes_the_latest_that_fit_and_honours_clear() {
        let mut log: KernelLog<4> = KernelLog::new();
        let mut state = Syslog::new();
        (0..9).for_each(|i| line(&mut log, i));
        let each = "<6>[    0.000000] m0\n".len();
        assert_eq!(state.read_all_start(&log, us, 1000), 5);
        assert_eq!(state.read_all_start(&log, us, 2 * each), 7);
        assert_eq!(state.read_all_start(&log, us, 2 * each - 1), 8);
        assert_eq!(state.read_all_start(&log, us, 0), 9);
        state.clear_seq = 8;
        assert_eq!(state.read_all_start(&log, us, 1000), 8);
    }
}

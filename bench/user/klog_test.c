// SPDX-License-Identifier: GPL-2.0-only
// A static, freestanding Linux x86_64 program that checks syslog(2) and
// /dev/kmsg. It runs on RunuX and, as root (or as /init of a test VM booted
// with printk.devkmsg=on), on Linux. Exit status = number of failed checks.
typedef unsigned long u64;
typedef long i64;

static i64 sys4(i64 nr, i64 a, i64 b, i64 c, i64 d) {
    register i64 r10 __asm__("r10") = d;
    i64 ret;
    __asm__ volatile("syscall" : "=a"(ret) : "0"(nr), "D"(a), "S"(b), "d"(c), "r"(r10)
                     : "rcx", "r11", "memory");
    return ret;
}
#define sys0(n) sys4(n, 0, 0, 0, 0)
#define sys1(n, a) sys4(n, (i64)(a), 0, 0, 0)
#define sys2(n, a, b) sys4(n, (i64)(a), (i64)(b), 0, 0)
#define sys3(n, a, b, c) sys4(n, (i64)(a), (i64)(b), (i64)(c), 0)

enum { READ = 0, WRITE = 1, OPEN = 2, CLOSE = 3, POLL = 7, LSEEK = 8, YIELD = 24, FORK = 57, WAIT4 = 61,
       FCNTL = 72, MKDIR = 83, SYSLOG = 103, MKNOD = 133, CLOCK_GETTIME = 228, EXIT_GROUP = 231 };
enum { EBADF = 9, EAGAIN = 11, EFAULT = 14, EINVAL = 22, ESPIPE = 29, EPIPE = 32 };
enum { O_RDONLY = 0, O_WRONLY = 1, O_NONBLOCK = 04000 };
enum { F_GETFL = 3, F_SETFL = 4, POLLIN = 1 };

static unsigned checks, failures;
static char big[2 << 20];

// Every message ends in a newline: without one, Linux keeps the record open
// for a continuation and readers do not see it yet.
static u64 length(const char *s) { u64 n = 0; while (s[n]) n++; return n; }
static void print(const char *s) { sys3(WRITE, 1, s, length(s)); }
static void number(u64 v) {
    char buf[24], *p = buf + 23;
    *p = 0;
    do *--p = '0' + v % 10; while (v /= 10);
    print(p);
}
static void check(int ok, const char *name) {
    checks++;
    if (!ok) {
        failures++;
        print("not ok klog ");
        print(name);
        print("\n");
    }
}
// Offset of `needle` in the first `n` bytes of `text`, or -1.
static i64 find(const char *text, i64 n, const char *needle) {
    i64 m = length(needle);
    for (i64 i = 0; i + m <= n; i++) {
        i64 k = 0;
        while (k < m && text[i + k] == needle[k]) k++;
        if (k == m) return i;
    }
    return -1;
}
static u64 parse(const char **p) {
    u64 v = 0;
    while (**p >= '0' && **p <= '9') v = v * 10 + *(*p)++ - '0';
    return v;
}
static i64 klog(int action, void *buf, i64 len) { return sys3(SYSLOG, action, buf, len); }
static i64 kmsg(int flags) { return sys3(OPEN, "/dev/kmsg", flags, 0); }
static i64 say(i64 fd, const char *s) { return sys3(WRITE, fd, s, length(s)); }
static i64 now(void) {
    i64 t[2] = {0, 0};
    sys2(CLOCK_GETTIME, 1, t);
    return t[0] * 1000000000 + t[1];
}

// Read records until `tag`, the end or an error; fills `prio`, `seq`, `us`.
static int next_record(i64 fd, const char *tag, u64 *prio, u64 *seq, u64 *us) {
    static char rec[8192];
    for (;;) {
        i64 n = sys3(READ, fd, rec, sizeof rec);
        if (n == -EPIPE) continue;
        if (n <= 0) return 0;
        if (find(rec, n, tag) < 0) continue;
        const char *p = rec;
        *prio = parse(&p), p++;
        *seq = parse(&p), p++;
        *us = parse(&p);
        return rec[n - 1] == '\n' && find(rec, n, ",-;") > 0;
    }
}

static void kmsg_records(i64 w) {
    u64 prio = 0, seq = 0, us = 0, prio2 = 0, seq2 = 0, us2 = 0;
    check(say(w, "<3>klogtest alpha\n") == 18, "write returns the length");
    check(say(w, "klogtest beta\n") == 14, "write without a level");
    check(say(w, "<6>klogtest back\\slash\n") > 0, "write a backslash");
    i64 r = kmsg(O_RDONLY | O_NONBLOCK);
    check(r >= 0, "open for reading");
    check(next_record(r, "klogtest alpha", &prio, &seq, &us) && prio == 11, "record: level 3, facility user");
    check(next_record(r, "klogtest beta", &prio2, &seq2, &us2) && prio2 == 12, "record: default level 4");
    check(seq2 > seq && us2 >= us, "sequence and time increase");
    check(next_record(r, "klogtest back\\x5cslash", &prio, &seq, &us), "backslash is escaped");
    check(sys3(LSEEK, r, 0, 2) == 0, "seek to the end");
    check(!next_record(r, "klogtest", &prio, &seq, &us), "nothing after the end");
    char one[4];
    check(sys3(READ, r, one, sizeof one) == -EAGAIN, "empty read does not block");
    check(sys3(LSEEK, r, 0, 0) == 0 && sys3(READ, r, one, sizeof one) == -EINVAL, "buffer too small");
    check(sys3(LSEEK, r, 1, 0) == -ESPIPE, "seek with an offset");
    check(sys3(LSEEK, r, 0, 1) == -EINVAL, "seek from the current position");
    check(say(r, "x") == -EBADF, "write to a reader");
    check(sys3(READ, w, one, sizeof one) == -EBADF, "read from a writer");
    check(sys3(WRITE, w, big, 4000) == -EINVAL, "oversized write");
    sys1(CLOSE, r);
}

static void syslog_reads(i64 w) {
    i64 size = klog(10, 0, 0);
    check(size > 4096 && size <= (i64)sizeof big, "buffer size");
    check(klog(99, 0, 0) == -EINVAL, "unknown action");
    check(klog(3, 0, 16) == -EINVAL, "null buffer");
    check(klog(3, big, -1) == -EINVAL, "negative length");
    check(klog(3, big, 0) == 0, "zero length");
    check(klog(3, (void *)0xffff800000000000UL, 16) == -EFAULT, "kernel buffer");

    i64 n = klog(3, big, sizeof big);
    check(n > 0 && big[0] == '<' && big[n - 1] == '\n', "read all");
    check(find(big, n, "<11>[") >= 0 && find(big, n, "] klogtest alpha\n") >= 0, "read all has the message");
    // Kernel records have facility 0, so a single digit.
    check(find(big, n, "\n<4>[") >= 0 || find(big, n, "\n<5>[") >= 0 || find(big, n, "\n<6>[") >= 0,
          "read all has kernel records");
    say(w, "<6>klogtest newest\n");
    n = klog(3, big, 96);
    check(n > 0 && n <= 96 && big[0] == '<' && find(big, n, "klogtest newest\n") >= 0,
          "a short buffer gets the latest whole records");

    check(klog(9, 0, 0) > 0, "unread size");
    char head[5];
    check(klog(2, head, sizeof head) == 5 && head[0] == '<', "consume a few bytes");
    i64 total = 0;
    while (klog(9, 0, 0) > 0 && total < (i64)sizeof big - 4096) {
        i64 got = klog(2, big + total, 4096);
        if (got <= 0) break;
        total += got;
    }
    check(find(big, total, "klogtest alpha\n") >= 0 && find(big, total, "klogtest newest\n") >= 0,
          "consumed every record");
    check(klog(9, 0, 0) == 0, "nothing left unread");
    say(w, "<6>klogtest after-drain\n");
    n = klog(2, big, sizeof big);
    check(n > 0 && find(big, n, "klogtest after-drain\n") >= 0 && find(big, n, "klogtest alpha") < 0,
          "consumed text is not returned again");
}

// fcntl(F_SETFL) changes O_NONBLOCK on /dev/kmsg, and poll sees records.
static void status_flags(i64 w) {
    char rec[8192];
    i64 r = kmsg(O_RDONLY);
    check(r >= 0 && sys3(LSEEK, r, 0, 2) == 0, "open a blocking reader at the end");
    check((sys2(FCNTL, r, F_GETFL) & O_NONBLOCK) == 0, "F_GETFL: blocking");
    check(sys3(FCNTL, r, F_SETFL, O_NONBLOCK) == 0, "F_SETFL O_NONBLOCK");
    check((sys2(FCNTL, r, F_GETFL) & O_NONBLOCK) != 0, "F_GETFL: non-blocking");
    check(sys3(READ, r, rec, sizeof rec) == -EAGAIN, "F_SETFL O_NONBLOCK: an empty read does not block");
    struct { int fd; short events, revents; } p = { (int)r, POLLIN, -1 };
    check(sys3(POLL, &p, 1, 0) == 0 && p.revents == 0, "poll: nothing to read at the end");
    say(w, "<6>klogtest polled\n");
    p.revents = -1;
    check(sys3(POLL, &p, 1, 0) == 1 && (p.revents & POLLIN), "poll: a new record is readable");
    u64 prio, seq, us;
    check(next_record(r, "klogtest polled", &prio, &seq, &us), "the polled record is read");
    sys1(CLOSE, r);
}

// Readers that wait must be woken by a new record. With `cleared`, the reader
// is opened non-blocking and made blocking with fcntl(F_SETFL).
static void blocking(i64 w, int use_syslog, int cleared) {
    static char rec[8192];
    while (klog(9, 0, 0) > 0 && klog(2, rec, sizeof rec) > 0) {}
    i64 r = kmsg(cleared ? O_RDONLY | O_NONBLOCK : O_RDONLY);
    if (cleared)
        check(sys3(FCNTL, r, F_SETFL, 0) == 0 && (sys2(FCNTL, r, F_GETFL) & O_NONBLOCK) == 0,
              "F_SETFL clears O_NONBLOCK");
    sys3(LSEEK, r, 0, 2);
    i64 child = sys0(FORK);
    if (child == 0) {
        for (;;) {
            i64 n = use_syslog ? klog(2, rec, sizeof rec) : sys3(READ, r, rec, sizeof rec);
            if (n <= 0) sys1(EXIT_GROUP, 1);
            if (find(rec, n, "klogtest wake") >= 0) sys1(EXIT_GROUP, 0);
        }
    }
    for (i64 end = now() + 100000000; now() < end;) sys0(YIELD);
    int status = -1;
    check(sys4(WAIT4, child, (i64)&status, 1 /* WNOHANG */, 0) == 0, "the reader waits");
    say(w, "<6>klogtest wake\n");
    check(sys4(WAIT4, child, (i64)&status, 0, 0) == child && status == 0,
          use_syslog ? "syslog read wakes" : cleared ? "kmsg read made blocking wakes" : "kmsg read wakes");
    sys1(CLOSE, r);
}

static void clearing(i64 w) {
    say(w, "<6>klogtest before-clear\n");
    i64 n = klog(4, big, sizeof big);
    check(n > 0 && find(big, n, "klogtest before-clear\n") >= 0, "read and clear returns the text");
    say(w, "<6>klogtest after-clear\n");
    n = klog(3, big, sizeof big);
    check(find(big, n, "klogtest after-clear\n") >= 0 && find(big, n, "klogtest before-clear") < 0,
          "cleared records are not read again");
    i64 r = kmsg(O_RDONLY | O_NONBLOCK);
    u64 prio, seq, us;
    check(sys3(LSEEK, r, 0, 3) == 0 && !next_record(r, "klogtest before-clear", &prio, &seq, &us),
          "SEEK_DATA starts at the clear");
    sys1(CLOSE, r);
    check(klog(5, 0, 0) == 0, "clear");
    n = klog(3, big, sizeof big);
    check(n >= 0 && find(big, n, "klogtest") < 0, "empty after clear");
}

// Overflow the ring: a reader that was passed gets EPIPE, then the oldest kept.
static void wrap_around(i64 w) {
    i64 r = kmsg(O_RDONLY | O_NONBLOCK);
    static const char line[] = "<7>klogtest flood ........................................................\n";
    for (int i = 0; i < 30000; i++) say(w, line);
    say(w, "<7>klogtest last\n");
    static char rec[8192];
    check(sys3(READ, r, rec, sizeof rec) == -EPIPE, "an overtaken reader is told");
    u64 prio, seq, us;
    check(next_record(r, "klogtest flood", &prio, &seq, &us) && seq > 256, "then reads the oldest kept");
    check(next_record(r, "klogtest last", &prio, &seq, &us), "and reaches the newest");
    i64 n = klog(3, big, sizeof big);
    check(n > 0 && big[0] == '<' && find(big, n, "klogtest last\n") == n - 14 && find(big, n, "klogtest alpha") < 0,
          "the ring keeps the latest records");
    sys1(CLOSE, r);
}

__attribute__((force_align_arg_pointer, noreturn)) void _start(void) {
    i64 w = kmsg(O_WRONLY);
    if (w < 0) {
        // /init of a bare initramfs has no device node yet.
        sys2(MKDIR, "/dev", 0755);
        sys3(MKNOD, "/dev/kmsg", 020644, 1 << 8 | 11);
        w = kmsg(O_WRONLY);
    }
    check(w >= 0, "open for writing");
    kmsg_records(w);
    syslog_reads(w);
    status_flags(w);
    blocking(w, 0, 0);
    blocking(w, 1, 0);
    blocking(w, 0, 1);
    clearing(w);
    wrap_around(w);
    print("klog: checks ");
    number(checks);
    print(", failed ");
    number(failures);
    print("\n");
    sys1(EXIT_GROUP, failures);
    __builtin_unreachable();
}

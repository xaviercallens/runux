// lmbench-style microbenchmarks as one freestanding, static x86_64 Linux
// program. This is NOT lmbench: it follows lmbench's methods (lat_syscall,
// lat_pipe, lat_ctx, lat_proc, lat_sig, lat_mmap, bw_mem) using only the
// system calls RunuX implements, so one binary runs on both kernels.
//
// Every row is REPS timed repetitions (after calibrating the iteration count to
// at least MIN_MS). Latencies are in picoseconds per operation, bandwidths in
// MB/s (10^6 bytes). Every operation's result is checked; a row whose checks
// fail is marked BAD and counts towards the exit status.
//
// Output (parsed by scripts/bench/compare.py):
//   LMB sha256 <digest of this executable, read from argv[0]>
//   LMB tsc_hz <rdtsc ticks per second, calibrated against CLOCK_MONOTONIC>
//   LMB r <name> <ps|MBps> <median> <p25> <p75> <min> <max> <iterations> <ok|BAD>
//   LMB done <failed rows>
typedef unsigned long u64;
typedef unsigned int u32;
typedef long i64;

static i64 sys6(i64 nr, i64 a, i64 b, i64 c, i64 d, i64 e, i64 f) {
    register i64 r10 __asm__("r10") = d;
    register i64 r8 __asm__("r8") = e;
    register i64 r9 __asm__("r9") = f;
    i64 ret;
    __asm__ volatile("syscall" : "=a"(ret)
                     : "0"(nr), "D"(a), "S"(b), "d"(c), "r"(r10), "r"(r8), "r"(r9)
                     : "rcx", "r11", "memory");
    return ret;
}
#define sys0(n) sys6(n, 0, 0, 0, 0, 0, 0)
#define sys1(n, a) sys6(n, (i64)(a), 0, 0, 0, 0, 0)
#define sys2(n, a, b) sys6(n, (i64)(a), (i64)(b), 0, 0, 0, 0)
#define sys3(n, a, b, c) sys6(n, (i64)(a), (i64)(b), (i64)(c), 0, 0, 0)
#define sys4(n, a, b, c, d) sys6(n, (i64)(a), (i64)(b), (i64)(c), (i64)(d), 0, 0)

enum {
    READ = 0, WRITE = 1, OPEN = 2, CLOSE = 3, LSEEK = 8, MMAP = 9, MUNMAP = 11, SIGACTION = 13,
    PIPE = 22, GETPID = 39, FORK = 57, WAIT4 = 61, KILL = 62, GETPPID = 110, CLOCK_GETTIME = 228,
    EXIT_GROUP = 231,
};
enum { O_RDONLY = 0, O_WRONLY = 1, O_RDWR = 2, O_CREAT = 0100, O_TRUNC = 01000 };
enum { SIGUSR1 = 10 };
#define SA_RESTORER 0x04000000UL

#define REPS 11
#define MIN_MS 10
#define PAGE 4096UL
#define FILE_BYTES (64UL << 10)
#define ANON_BYTES (1UL << 20)

static __attribute__((noreturn)) void leave(int code) {
    sys1(EXIT_GROUP, code);
    __builtin_unreachable();
}

// ---- output ------------------------------------------------------------

static u64 length(const char *s) { u64 n = 0; while (s[n]) n++; return n; }
static void print(const char *s) { sys3(WRITE, 1, s, length(s)); }
static void number(u64 v) {
    char buf[24], *p = buf + 23;
    *p = 0;
    do *--p = '0' + v % 10; while (v /= 10);
    print(p);
}

// ---- time --------------------------------------------------------------

static inline u64 rdtsc(void) {
    u32 lo, hi;
    __asm__ volatile("lfence; rdtsc; lfence" : "=a"(lo), "=d"(hi) : : "memory");
    return (u64)hi << 32 | lo;
}
static u64 now_ns(void) {
    struct { i64 sec, nsec; } t = {0, 0};
    if (sys2(CLOCK_GETTIME, 1, &t) != 0) leave(100);
    return (u64)t.sec * 1000000000UL + (u64)t.nsec;
}
static u64 tsc_hz;
static void wait_ns(u64 ns) {
    for (u64 end = now_ns() + ns; now_ns() < end;) {}
}
static void calibrate(void) {
    u64 n0 = now_ns(), t0 = rdtsc();
    wait_ns(200000000UL);
    u64 n1 = now_ns(), t1 = rdtsc();
    tsc_hz = (t1 - t0) * 1000000UL / ((n1 - n0) / 1000);
}
static u64 ticks_to_ns(u64 ticks) { return ticks * 1000000UL / (tsc_hz / 1000); }

// ---- the harness -------------------------------------------------------

static unsigned failed_rows;

// Run `op(n)` REPS times; it returns nonzero if all n operations checked out.
// `verify` (may be null) runs untimed after each repetition. With `bytes` set,
// report bandwidth over that many bytes per operation, else time per operation
// minus `overhead_ps`, divided by `per_op`.
static u64 measure(const char *name, int (*op)(u64), int (*verify)(u64), u64 bytes, u64 per_op,
                   u64 overhead_ps) {
    u64 n = 1, value[REPS];
    int ok = 1;
    for (;;) {
        u64 start = rdtsc();
        ok &= op(n);
        if (ticks_to_ns(rdtsc() - start) >= MIN_MS * 1000000UL || n >= (1UL << 30)) break;
        n *= 2;
    }
    for (int r = 0; r < REPS; r++) {
        u64 start = rdtsc();
        ok &= op(n);
        u64 ns = ticks_to_ns(rdtsc() - start);
        if (verify) ok &= verify(n);
        u64 v;
        if (bytes) {
            v = bytes * n * 1000UL / (ns ? ns : 1);
        } else {
            v = ns * 1000UL / n / per_op;
            v = v > overhead_ps ? v - overhead_ps : 0;
        }
        int i = r;
        for (; i > 0 && value[i - 1] > v; i--) value[i] = value[i - 1];
        value[i] = v;
    }
    print("LMB r ");
    print(name);
    print(bytes ? " MBps " : " ps ");
    const int pick[5] = {REPS / 2, REPS / 4, REPS - 1 - REPS / 4, 0, REPS - 1};
    for (int i = 0; i < 5; i++) number(value[pick[i]]), print(" ");
    number(n);
    print(ok ? " ok\n" : " BAD\n");
    failed_rows += !ok;
    wait_ns(20000000UL); // let the console drain before the next timing
    return value[REPS / 2];
}

static void broken(const char *name) {
    print("LMB r ");
    print(name);
    print(" ps 0 0 0 0 0 0 BAD\n");
    failed_rows++;
}

static int wait_for(i64 pid) {
    int status = -1;
    return sys4(WAIT4, pid, &status, 0, 0) == pid ? status : -1;
}

// ---- lat_syscall -------------------------------------------------------

static i64 zero_fd, null_fd, parent_pid;

static int op_null(u64 n) {
    u64 bad = 0;
    while (n--) bad |= sys0(GETPPID) != parent_pid;
    return !bad;
}
static int op_read(u64 n) {
    u64 bad = 0;
    while (n--) {
        volatile char c = 1;
        bad |= sys3(READ, zero_fd, &c, 1) != 1;
        bad |= c != 0;
    }
    return !bad;
}
static int op_write(u64 n) {
    u64 bad = 0;
    char c = 0;
    while (n--) bad |= sys3(WRITE, null_fd, &c, 1) != 1;
    return !bad;
}

// ---- lat_pipe and lat_ctx ----------------------------------------------

#define MAX_RING 6
// The parent is member 0; it writes to `ring_out` and reads from `ring_in`.
static int ring_out, ring_in, ring_size;
static i64 ring_child[MAX_RING];
static unsigned char token;

// Each member adds one to the byte and passes it on, until end of file.
static void relay(int in, int out) {
    unsigned char c;
    while (sys3(READ, in, &c, 1) == 1) {
        c++;
        if (sys3(WRITE, out, &c, 1) != 1) leave(2);
    }
    leave(0);
}

static int ring_start(int size) {
    int p[MAX_RING][2];
    ring_size = size;
    for (int i = 0; i < size; i++)
        if (sys1(PIPE, p[i]) != 0) return 0;
    for (int m = 1; m < size; m++) {
        ring_child[m] = sys0(FORK);
        if (ring_child[m] < 0) return 0;
        if (ring_child[m] == 0) {
            int in = p[m][0], out = p[(m + 1) % size][1];
            for (int i = 0; i < size; i++)
                for (int e = 0; e < 2; e++)
                    if (p[i][e] != in && p[i][e] != out) sys1(CLOSE, p[i][e]);
            relay(in, out);
        }
    }
    ring_out = p[1][1];
    ring_in = p[0][0];
    for (int i = 0; i < size; i++)
        for (int e = 0; e < 2; e++)
            if (p[i][e] != ring_out && p[i][e] != ring_in) sys1(CLOSE, p[i][e]);
    return 1;
}

static int ring_stop(void) {
    int ok = sys1(CLOSE, ring_out) == 0;
    for (int m = 1; m < ring_size; m++) ok &= wait_for(ring_child[m]) == 0;
    ok &= sys1(CLOSE, ring_in) == 0;
    return ok;
}

// One operation is one lap: the token comes back `ring_size - 1` larger.
static int op_ring(u64 n) {
    u64 bad = 0;
    while (n--) {
        unsigned char in = 0, want = token + ring_size - 1;
        bad |= sys3(WRITE, ring_out, &token, 1) != 1;
        bad |= sys3(READ, ring_in, &in, 1) != 1;
        bad |= in != want;
        token = in + 1;
    }
    return !bad;
}

// The pipe cost lat_ctx subtracts: a write and a read with no switch.
static int self_pipe[2];
static int op_self_pipe(u64 n) {
    u64 bad = 0;
    while (n--) {
        unsigned char in = 0;
        token++;
        bad |= sys3(WRITE, self_pipe[1], &token, 1) != 1;
        bad |= sys3(READ, self_pipe[0], &in, 1) != 1;
        bad |= in != token;
    }
    return !bad;
}

static void ring(const char *name, int size, u64 per_op, u64 overhead_ps) {
    if (!ring_start(size)) {
        broken(name);
        return;
    }
    measure(name, op_ring, 0, 0, per_op, overhead_ps);
    if (!ring_stop()) broken(name);
}

// ---- lat_proc ----------------------------------------------------------

static int op_fork(u64 n) {
    u64 bad = 0;
    while (n--) {
        int code = n & 63;
        i64 child = sys0(FORK);
        if (child == 0) leave(code);
        bad |= child < 0 || wait_for(child) != code << 8;
    }
    return !bad;
}

// ---- lat_sig -----------------------------------------------------------

__asm__(".text\nrestorer:\n mov $15, %rax\n syscall\n");
extern void restorer(void);
struct sigaction { u64 handler, flags, restorer, mask; };

static volatile u64 caught;
static void handler(int sig) { caught += sig == SIGUSR1; }

static int install(void) {
    struct sigaction a = {(u64)handler, SA_RESTORER, (u64)restorer, 0};
    return sys4(SIGACTION, SIGUSR1, &a, 0, 8) == 0;
}
static int op_sig_install(u64 n) {
    int ok = 1;
    while (n--) ok &= install();
    return ok;
}
static int verify_install(u64 n) {
    struct sigaction old = {0, 0, 0, 0};
    (void)n;
    return sys4(SIGACTION, SIGUSR1, 0, &old, 8) == 0 && old.handler == (u64)handler;
}
static int op_sig_catch(u64 n) {
    u64 before = caught, bad = 0, me = sys0(GETPID);
    for (u64 i = 0; i < n; i++) bad |= sys2(KILL, me, SIGUSR1) != 0;
    return !bad && caught - before == n;
}

// ---- lat_mmap ----------------------------------------------------------

static i64 file_fd;
static u64 file_sum; // sum of the first byte of every page of the file

static int make_file(void) {
    static unsigned char block[PAGE];
    file_fd = sys3(OPEN, "/tmp/lmb_file", O_CREAT | O_TRUNC | O_RDWR, 0600);
    if (file_fd < 0) return 0;
    for (u64 page = 0; page < FILE_BYTES / PAGE; page++) {
        for (u64 i = 0; i < PAGE; i++) block[i] = page * 7 + i + 1;
        file_sum += block[0];
        if (sys3(WRITE, file_fd, block, PAGE) != PAGE) return 0;
    }
    return 1;
}

static unsigned char *map(u64 len, int prot, int flags, i64 fd) {
    i64 p = sys6(MMAP, 0, len, prot, flags, fd, 0);
    return p > 0 ? (unsigned char *)p : 0;
}

static int op_mmap_file(u64 n) {
    u64 bad = 0;
    while (n--) {
        unsigned char *m = map(FILE_BYTES, 1, 2, file_fd);
        bad |= !m || sys2(MUNMAP, m, FILE_BYTES) != 0;
    }
    return !bad;
}
static int op_mmap_file_touch(u64 n) {
    u64 bad = 0;
    while (n--) {
        volatile unsigned char *m = map(FILE_BYTES, 1, 2, file_fd);
        if (!m) return 0;
        u64 sum = 0;
        for (u64 i = 0; i < FILE_BYTES; i += PAGE) sum += m[i];
        bad |= sum != file_sum || sys2(MUNMAP, m, FILE_BYTES) != 0;
    }
    return !bad;
}
static int op_mmap_anon_touch(u64 n) {
    u64 bad = 0;
    while (n--) {
        volatile u64 *m = (volatile u64 *)map(ANON_BYTES, 3, 0x22, -1);
        if (!m) return 0;
        // Write first, as lmbench does: one fault per page under demand paging.
        for (u64 i = 0; i < ANON_BYTES / 8; i += PAGE / 8) m[i] = i + n;
        // The next word shows that the page was fresh.
        for (u64 i = 0; i < ANON_BYTES / 8; i += PAGE / 8) bad |= m[i] != i + n || m[i + 1] != 0;
        bad |= sys2(MUNMAP, m, ANON_BYTES) != 0;
    }
    return !bad;
}

// ---- bw_mem ------------------------------------------------------------

static u64 *src, *dst;
static u64 words, src_sum, stamp;

#define barrier() __asm__ volatile("" : : : "memory")

static __attribute__((noinline)) u64 sum_words(const u64 *p, u64 n) {
    u64 a = 0, b = 0, c = 0, d = 0;
    for (u64 i = 0; i < n; i += 4) a += p[i], b += p[i + 1], c += p[i + 2], d += p[i + 3];
    return a + b + c + d;
}
static __attribute__((noinline)) void fill_words(u64 *p, u64 n, u64 v) {
    for (u64 i = 0; i < n; i += 4) p[i] = v, p[i + 1] = v, p[i + 2] = v, p[i + 3] = v;
}
static __attribute__((noinline)) void copy_words(u64 *to, const u64 *from, u64 n) {
    for (u64 i = 0; i < n; i += 4) {
        u64 a = from[i], b = from[i + 1], c = from[i + 2], d = from[i + 3];
        to[i] = a, to[i + 1] = b, to[i + 2] = c, to[i + 3] = d;
    }
}

static int op_bw_read(u64 n) {
    u64 bad = 0;
    while (n--) {
        barrier();
        bad |= sum_words(src, words) != src_sum;
    }
    return !bad;
}
static int op_bw_write(u64 n) {
    while (n--) {
        fill_words(dst, words, ++stamp);
        barrier();
    }
    return 1;
}
static int verify_write(u64 n) {
    (void)n;
    return sum_words(dst, words) == stamp * words;
}
static int op_bw_copy(u64 n) {
    while (n--) {
        copy_words(dst, src, words);
        barrier();
    }
    return 1;
}
// Also wipes the destination, so the next repetition has to copy again.
static int verify_copy(u64 n) {
    (void)n;
    int ok = sum_words(dst, words) == src_sum;
    fill_words(dst, words, 0);
    return ok;
}

static void bandwidth(u64 bytes, const char *rd, const char *wr, const char *cp) {
    src = (u64 *)map(bytes, 3, 0x22, -1);
    dst = (u64 *)map(bytes, 3, 0x22, -1);
    if (!src || !dst) {
        broken(rd);
        return;
    }
    words = bytes / 8;
    src_sum = 0;
    for (u64 i = 0; i < words; i++) {
        src[i] = i * 0x9e3779b97f4a7c15UL + 1;
        src_sum += src[i];
        dst[i] = 0; // fault every page in before timing
    }
    measure(rd, op_bw_read, 0, bytes, 1, 0);
    measure(wr, op_bw_write, verify_write, bytes, 1, 0);
    fill_words(dst, words, 0);
    measure(cp, op_bw_copy, verify_copy, bytes, 1, 0);
    if (sys2(MUNMAP, src, bytes) != 0 || sys2(MUNMAP, dst, bytes) != 0) broken(cp);
}

// ---- SHA-256 of this executable ----------------------------------------

static const u32 K[64] = {
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
    0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
    0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
    0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
    0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
    0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
    0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
    0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
    0xc67178f2};

#define ROR(x, n) ((x) >> (n) | (x) << (32 - (n)))

static void sha_block(u32 h[8], const unsigned char *p) {
    u32 w[64], v[8];
    for (int i = 0; i < 16; i++)
        w[i] = (u32)p[4 * i] << 24 | (u32)p[4 * i + 1] << 16 | (u32)p[4 * i + 2] << 8 | p[4 * i + 3];
    for (int i = 16; i < 64; i++) {
        u32 a = w[i - 15], b = w[i - 2];
        w[i] = w[i - 16] + w[i - 7] + (ROR(a, 7) ^ ROR(a, 18) ^ a >> 3) +
               (ROR(b, 17) ^ ROR(b, 19) ^ b >> 10);
    }
    for (int i = 0; i < 8; i++) v[i] = h[i];
    for (int i = 0; i < 64; i++) {
        u32 a = v[0], e = v[4];
        u32 t1 = v[7] + (ROR(e, 6) ^ ROR(e, 11) ^ ROR(e, 25)) + ((e & v[5]) ^ (~e & v[6])) + K[i] + w[i];
        u32 t2 = (ROR(a, 2) ^ ROR(a, 13) ^ ROR(a, 22)) + ((a & v[1]) ^ (a & v[2]) ^ (v[1] & v[2]));
        for (int j = 7; j > 0; j--) v[j] = v[j - 1];
        v[4] += t1;
        v[0] = t1 + t2;
    }
    for (int i = 0; i < 8; i++) h[i] += v[i];
}

static void print_own_sha256(const char *path) {
    static unsigned char data[1 << 16];
    u32 h[8] = {0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19};
    i64 fd = sys2(OPEN, path, O_RDONLY), n;
    u64 size = 0;
    while (fd >= 0 && size < sizeof data && (n = sys3(READ, fd, data + size, sizeof data - size)) > 0)
        size += n;
    // Padding needs up to 72 more bytes.
    if (fd < 0 || size == 0 || size > sizeof data - 72) {
        print("LMB sha256 unreadable\n");
        failed_rows++;
        return;
    }
    sys1(CLOSE, fd);
    u64 end = (size + 9 + 63) & ~63UL;
    data[size] = 0x80;
    for (u64 i = size + 1; i < end; i++) data[i] = 0;
    for (int i = 0; i < 8; i++) data[end - 1 - i] = (size * 8) >> (8 * i);
    for (u64 at = 0; at < end; at += 64) sha_block(h, data + at);
    print("LMB sha256 ");
    for (int i = 0; i < 64; i++) {
        char c[2] = {"0123456789abcdef"[h[i / 8] >> (28 - 4 * (i % 8)) & 15], 0};
        print(c);
    }
    print("\n");
}

// ---- main --------------------------------------------------------------

static int benchmarks(const char *self) {
    print_own_sha256(self);
    calibrate();
    print("LMB tsc_hz ");
    number(tsc_hz);
    print("\n");

    parent_pid = sys0(GETPPID);
    zero_fd = sys2(OPEN, "/dev/zero", O_RDONLY);
    null_fd = sys2(OPEN, "/dev/null", O_WRONLY);
    measure("lat_syscall_null", op_null, 0, 0, 1, 0);
    measure("lat_syscall_read", op_read, 0, 0, 1, 0);
    measure("lat_syscall_write", op_write, 0, 0, 1, 0);
    sys1(CLOSE, zero_fd);
    sys1(CLOSE, null_fd);

    ring("lat_pipe", 2, 1, 0); // round trip
    u64 overhead = 0;
    if (sys1(PIPE, self_pipe) == 0) {
        overhead = measure("lat_ctx_pipe_overhead", op_self_pipe, 0, 0, 1, 0);
        sys1(CLOSE, self_pipe[0]);
        sys1(CLOSE, self_pipe[1]);
    } else {
        broken("lat_ctx_pipe_overhead");
    }
    ring("lat_ctx_2p_0k", 2, 2, overhead); // per switch, overhead removed
    ring("lat_ctx_6p_0k", 6, 6, overhead);

    measure("lat_proc_fork_exit_wait", op_fork, 0, 0, 1, 0);

    if (install()) {
        measure("lat_sig_install", op_sig_install, verify_install, 0, 1, 0);
        measure("lat_sig_catch", op_sig_catch, 0, 0, 1, 0);
    } else {
        broken("lat_sig_install");
    }

    if (make_file()) {
        measure("lat_mmap_file_64k", op_mmap_file, 0, 0, 1, 0);
        measure("lat_mmap_file_64k_touch", op_mmap_file_touch, 0, 0, 1, 0);
        sys1(CLOSE, file_fd);
    } else {
        broken("lat_mmap_file_64k");
    }
    measure("lat_mmap_anon_1m_touch", op_mmap_anon_touch, 0, 0, 1, 0);

    bandwidth(32UL << 10, "bw_mem_rd_32k", "bw_mem_wr_32k", "bw_mem_cp_32k");
    bandwidth(16UL << 20, "bw_mem_rd_16m", "bw_mem_wr_16m", "bw_mem_cp_16m");

    print("LMB done ");
    number(failed_rows);
    print("\n");
    return failed_rows;
}

// The benchmarks run in a child, so that they are never process 1.
int run(int argc, char **argv) {
    (void)argc;
    i64 child = sys0(FORK);
    if (child == 0) leave(benchmarks(argv[0]));
    int status = child > 0 ? wait_for(child) : -1;
    print("LMB exit ");
    number((u32)status);
    print("\n");
    // As init, leaving reboots the machine: let the console drain first.
    if (sys0(GETPID) == 1) {
        calibrate();
        wait_ns(1000000000UL);
    }
    return status != 0;
}

__asm__(".text\n.global _start\n_start:\n"
        " xor %ebp, %ebp\n mov (%rsp), %rdi\n lea 8(%rsp), %rsi\n and $-16, %rsp\n"
        " call run\n mov %eax, %edi\n mov $231, %eax\n syscall\n");

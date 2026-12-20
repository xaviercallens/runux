// SPDX-License-Identifier: GPL-2.0-only
// getrandom(2), /dev/random and /dev/urandom from ring 3. A static,
// freestanding Linux x86_64 program that also runs unmodified on Linux.
//
//   random.elf seeded     the kernel has hardware entropy: requests succeed
//   random.elf unseeded   it has none: requests are refused with EAGAIN
//
// Exit status = number of failed checks. The statistical checks only catch
// gross failures (a constant or stuck stream); they do not prove randomness.
typedef unsigned long u64;
typedef long i64;
typedef unsigned char u8;

static i64 sys3(i64 nr, i64 a, i64 b, i64 c) {
    i64 ret;
    __asm__ volatile("syscall" : "=a"(ret) : "0"(nr), "D"(a), "S"(b), "d"(c) : "rcx", "r11", "memory");
    return ret;
}

enum { READ = 0, WRITE = 1, OPEN = 2, CLOSE = 3, FSTAT = 5, EXIT_GROUP = 231, GETRANDOM = 318 };
enum { EFAULT = 14, EINVAL = 22, EAGAIN = 11 };
enum { GRND_NONBLOCK = 1, GRND_RANDOM = 2, GRND_INSECURE = 4 };
#define KERNEL_ADDRESS 0xffff800000000000UL

struct stat {
    u64 dev, ino, nlink;
    unsigned mode, uid, gid, pad;
    u64 rdev;
    i64 size, blksize, blocks, times[6], unused[3];
};

static unsigned checks, failures;
static u8 big[65536];

static u64 length(const char *s) { u64 n = 0; while (s[n]) n++; return n; }
static void print(const char *s) { sys3(WRITE, 1, (i64)s, length(s)); }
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
        print("FAIL ");
        print(name);
        print("\n");
    }
}
static int same(const char *a, const char *b) {
    while (*a && *a == *b) a++, b++;
    return *a == *b;
}
static int equal(const u8 *a, const u8 *b, u64 n) {
    for (u64 i = 0; i < n; i++)
        if (a[i] != b[i]) return 0;
    return 1;
}
static int filled(const u8 *a, u8 v, u64 n) {
    for (u64 i = 0; i < n; i++)
        if (a[i] != v) return 0;
    return 1;
}
static i64 getrandom(void *buf, u64 len, u64 flags) { return sys3(GETRANDOM, (i64)buf, len, flags); }

static void seeded(void) {
    u8 a[64], b[64], c[16];
    check(getrandom(a, 0, 0) == 0, "zero length");
    check(getrandom(a, 64, 0) == 64 && getrandom(b, 64, 0) == 64, "64 bytes");
    check(!equal(a, b, 64), "two requests differ");
    check(!filled(a, 0, 64), "not all zero");
    check(getrandom(c, 16, GRND_NONBLOCK) == 16, "GRND_NONBLOCK");
    check(getrandom(c, 16, GRND_RANDOM) == 16, "GRND_RANDOM");
    check(getrandom(c, 16, GRND_INSECURE) == 16, "GRND_INSECURE");
    check(getrandom(c, 16, 8) == -EINVAL, "unknown flag");
    check(getrandom(c, 16, GRND_INSECURE | GRND_RANDOM) == -EINVAL, "INSECURE|RANDOM");
    check(getrandom((void *)KERNEL_ADDRESS, 16, 0) == -EFAULT, "kernel buffer");

    // 64 KiB in one call; byte frequencies (chi-square, 255 degrees of
    // freedom: mean 255, sd 22.6; 340 is about 3.8 sd, a false alarm about
    // once in 10^4 runs) and bit balance (expect 262144, sd 362; ~6 sd).
    check(getrandom(big, sizeof big, 0) == (i64)sizeof big, "64 KiB");
    u64 count[256] = {0}, ones = 0;
    for (u64 i = 0; i < sizeof big; i++) {
        count[big[i]]++;
        for (u8 v = big[i]; v; v &= v - 1) ones++;
    }
    i64 chi = 0;  // sum (n - 256)^2 / 256, kept in integers
    for (int i = 0; i < 256; i++) chi += ((i64)count[i] - 256) * ((i64)count[i] - 256);
    chi /= 256;
    check(chi < 340, "byte frequencies");
    check(ones > 262144 - 2200 && ones < 262144 + 2200, "bit balance");
    print("random: chi2 ");
    number(chi);
    print(" ones ");
    number(ones);
    print("\n");

    static const char *devices[2] = {"/dev/urandom", "/dev/random"};
    for (int d = 0; d < 2; d++) {
        i64 fd = sys3(OPEN, (i64)devices[d], 2, 0);
        check(fd >= 0, devices[d]);
        if (fd < 0) continue;
        u8 x[48], y[48];
        check(sys3(READ, fd, (i64)x, 48) == 48 && sys3(READ, fd, (i64)y, 48) == 48, "device read");
        check(!equal(x, y, 48), "device reads differ");
        check(sys3(WRITE, fd, (i64)"uncredited", 10) == 10, "device write");
        struct stat st;
        check(sys3(FSTAT, fd, (i64)&st, 0) == 0 && (st.mode & 0170000) == 0020000, "character device");
        sys3(CLOSE, fd, 0, 0);
    }
}

static void unseeded(void) {
    u8 a[16];
    for (int i = 0; i < 16; i++) a[i] = 0x5a;
    check(getrandom(a, 16, 0) == -EAGAIN, "blocking call refused");
    check(getrandom(a, 16, GRND_NONBLOCK) == -EAGAIN, "GRND_NONBLOCK refused");
    check(getrandom(a, 16, GRND_INSECURE) == -EAGAIN, "GRND_INSECURE refused");
    check(getrandom(a, 16, 8) == -EINVAL, "flags checked first");
    check(filled(a, 0x5a, 16), "buffer untouched");
    i64 fd = sys3(OPEN, (i64)"/dev/urandom", 0, 0);
    check(fd >= 0, "/dev/urandom opens");
    if (fd >= 0) {
        check(sys3(READ, fd, (i64)a, 16) == -EAGAIN, "/dev/urandom read refused");
        sys3(CLOSE, fd, 0, 0);
    }
    check(filled(a, 0x5a, 16), "buffer still untouched");
}

int run(int argc, char **argv) {
    if (argc < 2) {
        print("usage: random seeded|unseeded\n");
        return 100;
    }
    if (same(argv[1], "seeded"))
        seeded();
    else if (same(argv[1], "unseeded"))
        unseeded();
    else
        return 100;
    print("random: checks ");
    number(checks);
    print(", failed ");
    number(failures);
    print("\n");
    return failures;
}

__asm__(".text\n.global _start\n_start:\n"
        " xor %ebp, %ebp\n mov (%rsp), %rdi\n lea 8(%rsp), %rsi\n and $-16, %rsp\n"
        " call run\n mov %eax, %edi\n mov $231, %eax\n syscall\n");

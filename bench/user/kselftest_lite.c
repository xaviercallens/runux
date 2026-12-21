// A small selftest program in the style of Linux kselftest (TAP output). These
// are NOT the upstream kselftests, which need libc: each check is written here
// against the system calls RunuX implements. The same static binary runs on
// Linux, and every check must pass there for it to mean anything on RunuX.
typedef unsigned long u64;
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
    READ = 0, WRITE = 1, OPEN = 2, CLOSE = 3, FSTAT = 5, LSEEK = 8, MMAP = 9, MUNMAP = 11,
    SIGACTION = 13, PIPE = 22, YIELD = 24, GETPID = 39, FORK = 57, WAIT4 = 61, KILL = 62,
    GETPPID = 110, CLOCK_GETTIME = 228, EXIT_GROUP = 231,
    MPROTECT = 10, BRK = 12, IOCTL = 16, WRITEV = 20, POLL = 7, SOCKET = 41, SENDTO = 44, RECVFROM = 45,
    BIND = 49, SETSOCKOPT = 54, UNAME = 63, GETUID = 102, SETUID = 105, ARCH_PRCTL = 158,
};
enum { RDONLY = 0, WRONLY = 1, RDWR = 2, CREAT = 0100, EXCL = 0200, TRUNC = 01000, APPEND = 02000 };
enum { ENOENT = 2, ESRCH = 3, EBADF = 9, ECHILD = 10, EAGAIN = 11, EEXIST = 17, EINVAL = 22, EPIPE = 32,
       EDOM = 33, ENOSYS = 38, ENOPROTOOPT = 92 };
enum { SOL_SOCKET = 1, SO_RCVTIMEO = 20 };

static __attribute__((noreturn)) void leave(int code) {
    sys1(EXIT_GROUP, code);
    __builtin_unreachable();
}

static void print(const char *s) {
    u64 n = 0;
    while (s[n]) n++;
    sys3(WRITE, 1, s, n);
}
static void number(u64 v) {
    char buf[24], *p = buf + 23;
    *p = 0;
    do *--p = '0' + v % 10; while (v /= 10);
    print(p);
}

static u64 total, failed;
static void check(const char *name, int ok) {
    total++;
    failed += !ok;
    print(ok ? "KST ok " : "KST not ok ");
    number(total);
    print(" ");
    print(name);
    print("\n");
}

static int wait_status(i64 pid) {
    int status = -1;
    return sys4(WAIT4, pid, &status, 0, 0) == pid ? status : -1;
}

static void files(void) {
    static const char data[] = "0123456789";
    char back[32];
    i64 fd = sys3(OPEN, "/tmp/kst_file", CREAT | TRUNC | RDWR, 0600);
    check("open_create", fd >= 0);
    check("open_excl_exists", sys3(OPEN, "/tmp/kst_file", CREAT | EXCL | RDWR, 0600) == -EEXIST);
    check("open_missing", sys3(OPEN, "/tmp/kst_missing", RDONLY, 0) == -ENOENT);
    check("write_all", sys3(WRITE, fd, data, 10) == 10);
    check("lseek_start", sys3(LSEEK, fd, 0, 0) == 0);
    int same = sys3(READ, fd, back, sizeof back) == 10;
    for (int i = 0; same && i < 10; i++) same = back[i] == data[i];
    check("read_back", same);
    check("read_at_eof", sys3(READ, fd, back, sizeof back) == 0);
    check("lseek_negative", sys3(LSEEK, fd, -1, 0) == -EINVAL);
    u64 st[18] = {0};
    check("fstat_size", sys2(FSTAT, fd, st) == 0 && st[6] == 10);
    check("close", sys1(CLOSE, fd) == 0);
    check("read_closed", sys3(READ, fd, back, 1) == -EBADF);
    check("close_twice", sys1(CLOSE, fd) == -EBADF);
    fd = sys3(OPEN, "/tmp/kst_file", WRONLY | APPEND, 0);
    int appended = sys3(LSEEK, fd, 0, 0) == 0 && sys3(WRITE, fd, data, 2) == 2 &&
                   sys3(LSEEK, fd, 0, 2) == 12;
    check("append_writes_at_end", appended);
    check("read_write_only", sys3(READ, fd, back, 1) == -EBADF);
    sys1(CLOSE, fd);
}

static void memory(void) {
    i64 p = sys6(MMAP, 0, 8192, 3, 0x22, -1, 0);
    check("mmap_anon", p > 0);
    if (p > 0) {
        volatile unsigned char *m = (volatile unsigned char *)p;
        check("mmap_zeroed", m[0] == 0 && m[8191] == 0);
        m[0] = 0xa5;
        m[8191] = 0x5a;
        check("mmap_writable", m[0] == 0xa5 && m[8191] == 0x5a);
        check("munmap", sys2(MUNMAP, p, 8192) == 0);
    } else {
        check("mmap_zeroed", 0);
        check("mmap_writable", 0);
        check("munmap", 0);
    }
    p = sys6(MMAP, 0, 4096, 3, 0x22, -1, 0);
    i64 child = sys0(FORK);
    if (child == 0) {
        volatile unsigned char *m = (volatile unsigned char *)p;
        m[0] = 1;                    // load the translation
        sys2(MUNMAP, p, 4096);
        m[0] = 2;                    // must fault
        leave(0);
    }
    check("access_after_munmap_faults", p > 0 && child > 0 && (wait_status(child) & 0x7f) == 11);
    volatile unsigned char *m = (volatile unsigned char *)p;
    m[0] = 3;
    sys2(MUNMAP, p, 4096);
    i64 q = sys6(MMAP, 0, 4096, 3, 0x22, -1, 0);
    check("remap_is_fresh", q > 0 && *(volatile unsigned char *)q == 0);
    child = sys0(FORK);
    if (child == 0) leave(*(volatile unsigned char *)q != 0);
    *(volatile unsigned char *)q = 9;  // write after fork must get a private page
    check("cow_parent_write_private", child > 0 && wait_status(child) == 0 && *(volatile unsigned char *)q == 9);
    sys2(MUNMAP, q, 4096);
    check("mmap_zero_length", sys6(MMAP, 0, 0, 3, 0x22, -1, 0) == -EINVAL);
}

__asm__(".text\nrestorer:\n mov $15, %rax\n syscall\n");
extern void restorer(void);
struct ksigaction { u64 handler, flags, restorer, mask; };
static volatile u64 caught;
static void handler(int sig) { caught += sig == 10; }

static void pipes_and_signals(void) {
    int p[2];
    char c = 'x', d = 0;
    int ok = sys1(PIPE, p) == 0;
    check("pipe_create", ok);
    check("pipe_round_trip", ok && sys3(WRITE, p[1], &c, 1) == 1 && sys3(READ, p[0], &d, 1) == 1 && d == 'x');
    sys1(CLOSE, p[1]);
    check("pipe_eof", ok && sys3(READ, p[0], &d, 1) == 0);
    sys1(CLOSE, p[0]);

    struct ksigaction ignore = {1, 0, 0, 0};
    check("sigpipe_ignore", sys4(SIGACTION, 13, &ignore, 0, 8) == 0);
    ok = sys1(PIPE, p) == 0;
    sys1(CLOSE, p[0]);
    check("pipe_no_reader", ok && sys3(WRITE, p[1], &c, 1) == -EPIPE);
    sys1(CLOSE, p[1]);

    struct ksigaction a = {(u64)handler, 0x04000000, (u64)restorer, 0};
    check("sigaction", sys4(SIGACTION, 10, &a, 0, 8) == 0);
    check("signal_delivered", sys2(KILL, sys0(GETPID), 10) == 0 && caught == 1);
    check("kill_no_process", sys2(KILL, 999999, 0) == -ESRCH);
}

static volatile u64 shared_word = 1;

static void processes(void) {
    check("getpid", sys0(GETPID) > 0);
    check("getppid", sys0(GETPPID) > 0);
    i64 child = sys0(FORK);
    if (child == 0) leave(7);
    check("fork_exit_status", child > 0 && wait_status(child) == 7 << 8);
    check("wait_no_child", sys4(WAIT4, -1, 0, 1, 0) == -ECHILD);
    child = sys0(FORK);
    if (child == 0) {
        shared_word = 2;
        leave(shared_word != 2);
    }
    check("fork_copy_on_write", child > 0 && wait_status(child) == 0 && shared_word == 1);
    check("sched_yield", sys0(YIELD) == 0);
}

static void clocks(void) {
    struct { i64 sec, nsec; } a, b;
    int ok = sys2(CLOCK_GETTIME, 1, &a) == 0 && sys2(CLOCK_GETTIME, 1, &b) == 0;
    check("clock_monotonic", ok && (b.sec > a.sec || (b.sec == a.sec && b.nsec >= a.nsec)));
    check("clock_bad_id", sys2(CLOCK_GETTIME, 1000, &a) == -EINVAL);
    check("unknown_syscall", sys0(500) == -ENOSYS);
}

// What a static C library asks for at start.
static void libc_startup(void) {
    char name[6 * 65];
    check("uname", sys1(UNAME, name) == 0 && name[0] == 'L' && name[4 * 65] == 'x');
    i64 old = sys1(BRK, 0);
    int grown = old > 0 && sys1(BRK, old + 8192) == old + 8192;
    if (grown) *(volatile char *)(old + 8191) = 7;
    check("brk_grow", grown);
    check("brk_shrink", grown && sys1(BRK, old) == old);
    i64 page = sys6(MMAP, 0, 4096, 3, 0x22, -1, 0);
    check("mprotect_read_only", page > 0 && sys3(MPROTECT, page, 4096, 1) == 0);
    i64 child = sys0(FORK);
    if (child == 0) {
        *(volatile char *)page = 1;
        leave(0);
    }
    check("mprotect_write_faults", child > 0 && (wait_status(child) & 0x7f) == 11);
    check("mprotect_unaligned", sys3(MPROTECT, page + 1, 4096, 1) == -EINVAL);
    int p[2];
    char back[8] = {0};
    struct { const char *base; u64 len; } v[2] = {{"ab", 2}, {"cd", 2}};
    check("writev", sys1(PIPE, p) == 0 && sys3(WRITEV, p[1], v, 2) == 4 &&
                        sys3(READ, p[0], back, 8) == 4 && back[0] == 'a' && back[3] == 'd');
    check("ioctl_not_a_tty", sys3(IOCTL, p[0], 0x5401, back) == -25);
    struct { int fd; short events, revents; } polled[2] = {{p[0], 0, -1}, {99, 0, -1}};
    check("poll_open_and_closed_fd",
          sys3(POLL, polled, 2, 0) == 1 && polled[0].revents == 0 && polled[1].revents == 0x20);
    sys1(CLOSE, p[0]);
    sys1(CLOSE, p[1]);
    static u64 tls[2];
    tls[0] = 0x1234;
    u64 got = 0, base = 0;
    check("arch_prctl_set_fs", sys2(ARCH_PRCTL, 0x1002, tls) == 0);
    __asm__ volatile("mov %%fs:0, %0" : "=r"(got));
    check("fs_relative_load", got == 0x1234);
    check("arch_prctl_get_fs", sys2(ARCH_PRCTL, 0x1003, &base) == 0 && base == (u64)tls);
    check("root_identity", sys0(GETUID) == 0 && sys1(SETUID, 0) == 0);
}

static void sockets(void) {
    // sockaddr_in for 0.0.0.0:7001, in network byte order.
    unsigned char me[16] = {2, 0, 0x1b, 0x59};
    i64 fd = sys3(SOCKET, 2, 2, 0);
    check("udp_socket", fd >= 0);
    check("socket_bad_family", sys3(SOCKET, 999, 2, 0) < 0);
    check("bind_short_address", sys3(BIND, fd, me, 4) == -EINVAL);
    check("udp_bind", sys3(BIND, fd, me, sizeof me) == 0);
    u64 st[18] = {0};
    check("fstat_socket", sys2(FSTAT, fd, st) == 0 && ((unsigned)st[3] & 0170000) == 0140000);
    // Nobody sends: the receiver waits until it is killed.
    i64 child = sys0(FORK);
    if (child == 0) {
        char data[16];
        sys6(RECVFROM, fd, (i64)data, sizeof data, 0, 0, 0);
        leave(0);
    }
    for (int i = 0; i < 100; i++) sys0(YIELD);
    check("udp_recv_blocks", child > 0 && sys2(KILL, child, 9) == 0 && wait_status(child) == 9);
    // SO_RCVTIMEO, as Rust's UdpSocket::set_read_timeout sets it (G4): a
    // receive with nothing to read gives EAGAIN after the time, not before.
    struct { i64 sec, usec; } tv = {0, 50000};
    check("setsockopt_rcvtimeo", sys6(SETSOCKOPT, fd, SOL_SOCKET, SO_RCVTIMEO, (i64)&tv, sizeof tv, 0) == 0);
    struct { i64 sec, nsec; } t0, t1;
    char data[16];
    sys2(CLOCK_GETTIME, 1, &t0);
    i64 got = sys6(RECVFROM, fd, (i64)data, sizeof data, 0, 0, 0);
    sys2(CLOCK_GETTIME, 1, &t1);
    i64 waited_ms = (t1.sec - t0.sec) * 1000 + (t1.nsec - t0.nsec) / 1000000;
    check("udp_recv_timeout", got == -EAGAIN && waited_ms >= 50 && waited_ms < 5000);
    check("setsockopt_short", sys6(SETSOCKOPT, fd, SOL_SOCKET, SO_RCVTIMEO, (i64)&tv, 8, 0) == -EINVAL);
    tv.usec = 1000000;
    check("setsockopt_bad_usec", sys6(SETSOCKOPT, fd, SOL_SOCKET, SO_RCVTIMEO, (i64)&tv, sizeof tv, 0) == -EDOM);
    check("setsockopt_unknown", sys6(SETSOCKOPT, fd, SOL_SOCKET, 9999, (i64)&tv, sizeof tv, 0) == -ENOPROTOOPT);
    sys1(CLOSE, fd);
    // SOCK_CLOEXEC, as Rust's standard library asks for it (H3).
    fd = sys3(SOCKET, 2, 2 | 02000000, 0);
    check("udp_socket_cloexec", fd >= 0 && sys2(72 /* fcntl */, fd, 1 /* F_GETFD */) == 1);
    sys1(CLOSE, fd);
}

static int selftests(void) {
    print("TAP version 13\n");
    processes();
    files();
    memory();
    pipes_and_signals();
    clocks();
    libc_startup();
    sockets();
    print("KST done total=");
    number(total);
    print(" failed=");
    number(failed);
    print("\n");
    return failed != 0;
}

// The checks run in a child, so that they are never process 1 and have a parent.
int run(void) {
    i64 child = sys0(FORK);
    if (child == 0) leave(selftests());
    int status = child > 0 && wait_status(child) == 0 ? 0 : 1;
    // As Linux init, exiting reboots the machine: let the serial console drain.
    if (sys0(GETPID) == 1) {
        struct { i64 sec, nsec; } from, now;
        sys2(CLOCK_GETTIME, 1, &from);
        do sys2(CLOCK_GETTIME, 1, &now);
        while (now.sec < from.sec + 2);
    }
    return status;
}

__asm__(".text\n.global _start\n_start:\n"
        " xor %ebp, %ebp\n and $-16, %rsp\n"
        " call run\n mov %eax, %edi\n mov $231, %eax\n syscall\n");

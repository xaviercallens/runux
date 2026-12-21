// A static, freestanding Linux x86_64 program: lmbench-style operations and
// checks of their results. It runs unmodified on Linux and on RunuX.
//
//   linux.elf                 all checks; exit status = number of failures
//   linux.elf <mode>          one behaviour whose outcome is its exit status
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
    SIGACTION = 13, SIGRETURN = 15, PIPE = 22, YIELD = 24, GETPID = 39, FORK = 57, EXECVE = 59,
    EXIT = 60, WAIT4 = 61, KILL = 62, GETPPID = 110, CLOCK_GETTIME = 228, EXIT_GROUP = 231,
    OPENAT = 257, PIPE2 = 293, SENDFILE = 40, SIGPROCMASK = 14, TIME = 201, READLINKAT = 267,
    SET_ROBUST_LIST = 273, PRLIMIT64 = 302, RSEQ = 334,
};
enum { EINTR = 4, ENOENT = 2, ESRCH = 3, EBADF = 9, ECHILD = 10, EFAULT = 14, EEXIST = 17,
       EINVAL = 22, ESPIPE = 29, EPIPE = 32, ENOSYS = 38 };
enum { O_RDONLY = 0, O_WRONLY = 1, O_RDWR = 2, O_CREAT = 0100, O_EXCL = 0200, O_TRUNC = 01000,
       O_APPEND = 02000, O_CLOEXEC = 02000000 };
enum { SIGKILL = 9, SIGUSR1 = 10, SIGSEGV = 11, SIGUSR2 = 12, SIGPIPE = 13, SIGTERM = 15,
       SIGCHLD = 17 };
#define SA_SIGINFO 4UL
#define SA_RESTORER 0x04000000UL
#define SA_RESTART 0x10000000UL
#define KERNEL_ADDRESS ((void *)0xffff800000000000UL)

struct sigaction { u64 handler, flags, restorer, mask; };
struct stat {
    u64 dev, ino, nlink;
    unsigned mode, uid, gid, pad;
    u64 rdev;
    i64 size, blksize, blocks, times[6], unused[3];
};
struct timespec { i64 sec, nsec; };

static unsigned checks, failures;

static u64 length(const char *s) { u64 n = 0; while (s[n]) n++; return n; }
static int same(const char *a, const char *b) {
    while (*a && *a == *b) a++, b++;
    return *a == *b;
}
static void print(const char *s) { sys3(WRITE, 1, s, length(s)); }
static void number(u64 v) {
    char buf[24], *p = buf + 23;
    *p = 0;
    do *--p = '0' + v % 10; while (v /= 10);
    print(p);
}
static u64 parse(const char *s) { u64 v = 0; while (*s) v = v * 10 + (*s++ - '0'); return v; }
static void check(int ok, const char *name) {
    checks++;
    if (!ok) {
        failures++;
        print("FAIL ");
        print(name);
        print("\n");
    }
}
static __attribute__((noreturn)) void leave(int code) {
    sys1(EXIT_GROUP, code);
    __builtin_unreachable();
}

__asm__(".text\nrestorer:\n mov $15, %rax\n syscall\n");
extern void restorer(void);

static i64 action(int sig, void (*handler)(int, void *, u64 *), u64 flags) {
    struct sigaction a = {(u64)handler, flags | SA_RESTORER | SA_SIGINFO, (u64)restorer, 0};
    return sys4(SIGACTION, sig, &a, 0, 8);
}
static i64 ignore(int sig) {
    struct sigaction a = {1, 0, 0, 0};
    return sys4(SIGACTION, sig, &a, 0, 8);
}

static i64 fork_(void) { return sys0(FORK); }
static int wait_for(i64 pid) {
    int status = -1;
    return sys4(WAIT4, pid, &status, 0, 0) == pid ? status : -1;
}
static i64 now(void) {
    struct timespec t = {0, 0};
    sys2(CLOCK_GETTIME, 1, &t);
    return t.sec * 1000000000 + t.nsec;
}
static void pause_ms(i64 ms) {
    for (i64 end = now() + ms * 1000000; now() < end;) sys0(YIELD);
}

// ---- registers and the FPU ---------------------------------------------

static void registers_survive(void) {
    u64 ok;
    __asm__ volatile(
        "push %%rbx; push %%rbp; push %%r12; push %%r13; push %%r14; push %%r15\n"
        "mov $0x11, %%rbx; mov $0x22, %%rbp; mov $0x33, %%r12; mov $0x44, %%r13\n"
        "mov $0x55, %%r14; mov $0x66, %%r15; mov $0x77, %%rdi; mov $0x88, %%rsi\n"
        "mov $0x99, %%rdx; mov $0xaa, %%r8; mov $0xbb, %%r9; mov $0xcc, %%r10\n"
        "mov $39, %%rax; syscall\n"
        "xor %%eax, %%eax\n"
        "cmp $0x11, %%rbx; jne 1f; cmp $0x22, %%rbp; jne 1f; cmp $0x33, %%r12; jne 1f\n"
        "cmp $0x44, %%r13; jne 1f; cmp $0x55, %%r14; jne 1f; cmp $0x66, %%r15; jne 1f\n"
        "cmp $0x77, %%rdi; jne 1f; cmp $0x88, %%rsi; jne 1f; cmp $0x99, %%rdx; jne 1f\n"
        "cmp $0xaa, %%r8; jne 1f; cmp $0xbb, %%r9; jne 1f; cmp $0xcc, %%r10; jne 1f\n"
        "mov $1, %%eax\n"
        "1: pop %%r15; pop %%r14; pop %%r13; pop %%r12; pop %%rbp; pop %%rbx\n"
        : "=a"(ok) : : "rcx", "rdx", "rsi", "rdi", "r8", "r9", "r10", "r11", "memory");
    check(ok == 1, "registers across syscall");

    // The instruction does not use the user stack, and DF comes back as it was.
    i64 pid, flags;
    __asm__ volatile("mov %%rsp, %%r12; xor %%esp, %%esp; std; mov $39, %%eax; syscall\n"
                     "mov %%r12, %%rsp; pushf; pop %1; cld"
                     : "=a"(pid), "=r"(flags) : : "rcx", "r11", "r12", "memory");
    check(pid == sys0(GETPID), "syscall with rsp=0");
    check((flags & 0x400) != 0 && (flags & 0x200) != 0, "direction and interrupt flags kept");
}

static u64 xmm_round_trip(u64 value, int fork_first) {
    u64 out;
    i64 pid;
    __asm__ volatile("movq %2, %%xmm7\n mov %3, %%rax\n syscall\n movq %%xmm7, %1"
                     : "=a"(pid), "=r"(out)
                     : "r"(value), "r"((i64)(fork_first ? FORK : GETPID))
                     : "rcx", "r11", "xmm7", "memory");
    if (fork_first) {
        if (pid == 0) {
            __asm__ volatile("movq %0, %%xmm7" : : "r"(~value) : "xmm7");
            leave(out != value);
        }
        check(wait_for(pid) == 0, "child inherits xmm registers");
    }
    return out;
}

// Each of two processes keeps its own xmm7 across `n` sched_yield calls that
// switch to the other: the kernel saves the FPU of a system call that switches.
static u64 xmm_across_yields(u64 value, i64 n) {
    u64 out;
    __asm__ volatile("movq %1, %%xmm7\n"
                     "1: mov $24, %%eax\n syscall\n dec %2\n jnz 1b\n"
                     "movq %%xmm7, %0"
                     : "=r"(out), "+r"(value), "+r"(n)
                     :
                     : "rax", "rcx", "r11", "xmm7", "memory");
    return out;
}

static void xmm_switches(void) {
    i64 child = fork_();
    if (child == 0) leave(xmm_across_yields(0x5555aaaa5555aaaaUL, 50) != 0x5555aaaa5555aaaaUL);
    u64 mine = xmm_across_yields(0x0f0f0f0ff0f0f0f0UL, 50);
    check(wait_for(child) == 0, "child keeps xmm across switches");
    check(mine == 0x0f0f0f0ff0f0f0f0UL, "xmm across switches");
}

// getpid, getppid and the user and group ids, answered without a page-table
// switch, in a parent and in its child.
static void ids(void) {
    i64 me = sys0(GETPID), parent = sys0(GETPPID);
    i64 child = fork_();
    if (child == 0) {
        i64 self = sys0(GETPID);
        int ok = sys0(GETPPID) == me && self != me && sys0(102) == sys0(107) && sys0(104) == sys0(108);
        sys1(EXIT, ok ? 1 + (self & 63) : 0); // the parent compares it with fork's value
    }
    check(wait_for(child) == (1 + (child & 63)) << 8, "process ids in a child");
    check(child != me && sys0(GETPID) == me && sys0(GETPPID) == parent, "process ids in the parent");
}

// ---- errors ------------------------------------------------------------

// The calls a C library makes at start-up, and their errors.
static u64 rseq_area[8] __attribute__((aligned(32)));
static u64 robust_head[3];

static void process_calls(void) {
    i64 t = 0;
    check(sys1(TIME, 0) > 1000000 && sys1(TIME, &t) == t && t > 1000000, "time");
    check(sys1(TIME, KERNEL_ADDRESS) == -EFAULT, "time to kernel pointer");
    u64 old = 7, set = 1UL << (SIGUSR1 - 1);
    check(sys4(SIGPROCMASK, 0, &set, &old, 8) == 0 && old == 0, "block a signal");
    check(sys4(SIGPROCMASK, 2, 0, &old, 8) == 0 && old == set, "read the mask");
    check(sys4(SIGPROCMASK, 1, &set, 0, 8) == 0 && sys4(SIGPROCMASK, 0, 0, &old, 8) == 0 && old == 0,
          "unblock a signal");
    check(sys4(SIGPROCMASK, 3, &set, 0, 8) == -EINVAL, "bad mask operation");
    check(sys4(SIGPROCMASK, 0, &set, 0, 4) == -EINVAL, "bad mask size");
    check(sys4(SIGPROCMASK, 0, KERNEL_ADDRESS, 0, 8) == -EFAULT, "mask from kernel pointer");
    check(sys4(SIGPROCMASK, 2, 0, KERNEL_ADDRESS, 8) == -EFAULT, "mask to kernel pointer");
    u64 lim[2] = {0, 0}, wanted[2];
    check(sys4(PRLIMIT64, 0, 7, 0, lim) == 0 && lim[0] > 0 && lim[0] <= lim[1], "prlimit64 NOFILE");
    wanted[0] = lim[0]; wanted[1] = lim[1];
    check(sys4(PRLIMIT64, 0, 7, wanted, 0) == 0, "prlimit64 sets the same limit");
    wanted[0] = 5; wanted[1] = 3;
    check(sys4(PRLIMIT64, 0, 7, wanted, 0) == -EINVAL, "prlimit64 current above maximum");
    check(sys4(PRLIMIT64, 0, 99, 0, lim) == -EINVAL, "prlimit64 bad resource");
    check(sys4(PRLIMIT64, 999999, 7, 0, lim) == -ESRCH, "prlimit64 missing process");
    check(sys4(PRLIMIT64, 0, 7, KERNEL_ADDRESS, 0) == -EFAULT, "prlimit64 from kernel pointer");
    check(sys4(PRLIMIT64, 0, 7, 0, KERNEL_ADDRESS) == -EFAULT, "prlimit64 to kernel pointer");
    robust_head[0] = (u64)robust_head;
    check(sys2(SET_ROBUST_LIST, robust_head, 24) == 0, "set_robust_list");
    check(sys2(SET_ROBUST_LIST, robust_head, 8) == -EINVAL, "set_robust_list bad size");
    char link[8];
    check(sys4(READLINKAT, -100, "/", link, sizeof link) == -EINVAL, "readlink of a directory");
    check(sys4(READLINKAT, -100, "lx_missing", link, sizeof link) == -ENOENT, "readlink of a missing file");
    check(sys4(READLINKAT, -100, "/", link, 0) == -EINVAL, "readlink with no room");
    check(sys4(SENDFILE, 98, 99, 0, 1) == -EBADF, "sendfile of bad descriptors");
    u64 sig = 0x53053053;
    check(sys4(RSEQ, rseq_area, 32, 0x1000, sig) == -EINVAL, "rseq bad flags");
    check(sys4(RSEQ, (char *)rseq_area + 8, 32, 0, sig) == -EINVAL, "rseq unaligned");
    check(sys4(RSEQ, rseq_area, 32, 0, sig) == 0, "rseq register");
    check(sys4(RSEQ, rseq_area, 32, 0, sig) == -16, "rseq registered twice");
    check(sys4(RSEQ, rseq_area, 32, 1, sig) == 0, "rseq unregister");
    check(sys4(RSEQ, rseq_area, 32, 1, sig) == -EINVAL, "rseq unregister when none");
}

static void errors(void) {
    int p[2];
    char c = 0;
    check(sys0(1000) == -ENOSYS, "unknown call");
    check(sys1(PIPE, p) == 0, "pipe");
    check(sys3(WRITE, p[1], KERNEL_ADDRESS, 1) == -EFAULT, "kernel pointer");
    check(sys3(WRITE, p[1], (void *)0x100000, 1) == -EFAULT, "unmapped pointer");
    check(sys3(WRITE, p[1], &c, -1L) == -EFAULT, "wrapping length");
    check(sys1(PIPE, KERNEL_ADDRESS) == -EFAULT, "pipe to kernel pointer");
    check(sys3(READ, p[1], &c, 1) == -EBADF, "read from write end");
    check(sys3(WRITE, p[0], &c, 1) == -EBADF, "write to read end");
    check(sys3(LSEEK, p[0], 0, 0) == -ESPIPE, "seek on a pipe");
    check(sys1(CLOSE, 99) == -EBADF, "close bad descriptor");
    check(sys1(CLOSE, p[0]) == 0 && sys1(CLOSE, p[1]) == 0, "close pipe");
    check(sys1(CLOSE, p[1]) == -EBADF, "double close");
    check(sys2(OPEN, "lx_missing", O_RDONLY) == -ENOENT, "open missing file");
    check(sys2(OPEN, KERNEL_ADDRESS, O_RDONLY) == -EFAULT, "open kernel path");
    check(sys6(MMAP, 0, 0, 3, 0x22, -1, 0) == -EINVAL, "mmap of nothing");
    check(sys2(MUNMAP, 1, 4096) == -EINVAL, "munmap unaligned");
    check(sys4(WAIT4, -1, 0, 0, 0) == -ECHILD, "wait without children");
    check(sys2(KILL, 999999, 0) == -ESRCH, "kill missing process");
    check(sys2(KILL, sys0(GETPID), 100) == -EINVAL, "kill bad signal");
    check(sys4(SIGACTION, SIGKILL, 0, 0, 8) == 0, "query SIGKILL");
    check(action(SIGKILL, 0, 0) == -EINVAL, "catch SIGKILL");
    check(sys2(CLOCK_GETTIME, 99, &p) == -EINVAL, "bad clock");
    check(sys2(CLOCK_GETTIME, 1, KERNEL_ADDRESS) == -EFAULT, "clock to kernel pointer");
    check(sys3(EXECVE, "lx_missing", 0, 0) == -ENOENT, "execve missing file");
    process_calls();
}

// ---- files -------------------------------------------------------------

static char big[20000];

static void files(void) {
    char buf[16] = {0};
    struct stat st;
    i64 fd = sys4(OPENAT, -100, "lx_file", O_CREAT | O_RDWR | O_TRUNC, 0600);
    check(fd >= 3, "create");
    check(sys3(WRITE, fd, "abcdef", 6) == 6, "file write");
    check(sys3(LSEEK, fd, 0, 0) == 0 && sys3(READ, fd, buf, sizeof buf) == 6 && same(buf, "abcdef"),
          "file read back");
    check(sys3(READ, fd, buf, 1) == 0, "end of file");
    check(sys2(FSTAT, fd, &st) == 0 && st.size == 6 && (st.mode & 0170000) == 0100000, "fstat file");
    check(sys2(FSTAT, fd, KERNEL_ADDRESS) == -EFAULT, "fstat to kernel pointer");
    check(sys3(LSEEK, fd, -2, 2) == 4 && sys3(LSEEK, fd, 1, 1) == 5, "relative seeks");
    check(sys3(LSEEK, fd, -10, 0) == -EINVAL, "negative offset");
    check(sys3(OPEN, "lx_file", O_CREAT | O_EXCL | O_WRONLY, 0600) == -EEXIST, "exclusive create");
    i64 app = sys2(OPEN, "lx_file", O_WRONLY | O_APPEND);
    check(app == fd + 1 && sys3(WRITE, app, "g", 1) == 1, "append");
    check(sys3(LSEEK, fd, 0, 2) == 7, "size after append");
    i64 child = fork_();
    if (child == 0) leave(sys3(LSEEK, fd, 2, 0) != 2);
    check(wait_for(child) == 0 && sys3(LSEEK, fd, 0, 1) == 2, "fork shares the offset");
    check(sys1(CLOSE, fd) == 0 && sys2(OPEN, "lx_file", O_RDONLY) == fd, "lowest descriptor reused");
    check(sys1(CLOSE, fd) == 0 && sys1(CLOSE, app) == 0, "close files");

    i64 zero = sys2(OPEN, "/dev/zero", O_RDONLY), null = sys2(OPEN, "/dev/null", O_WRONLY);
    for (u64 i = 0; i < sizeof big; i++) big[i] = 1;
    check(sys3(READ, zero, big, sizeof big - 1) == sizeof big - 1, "read /dev/zero");
    u64 sum = 0;
    for (u64 i = 0; i < sizeof big - 1; i++) sum += big[i];
    check(sum == 0 && big[sizeof big - 1] == 1, "zeros, and no overrun");
    check(sys3(WRITE, null, big, sizeof big) == sizeof big, "write /dev/null");
    check(sys2(FSTAT, null, &st) == 0 && (st.mode & 0170000) == 0020000, "fstat device");
    sys1(CLOSE, zero);
    sys1(CLOSE, null);
}

// ---- pipes and processes -----------------------------------------------

static volatile u64 shared_value = 5;

static void pipes(void) {
    int down[2], up[2];
    char c = 'x';
    struct stat st;
    check(sys1(PIPE, down) == 0 && sys1(PIPE, up) == 0, "two pipes");
    check(sys2(FSTAT, down[0], &st) == 0 && (st.mode & 0170000) == 0010000, "fstat pipe");
    i64 me = sys0(GETPID), child = fork_();
    if (child == 0) {
        sys1(CLOSE, down[1]);
        sys1(CLOSE, up[0]);
        shared_value = 6;
        while (sys3(READ, down[0], &c, 1) == 1) {
            c++;
            sys3(WRITE, up[1], &c, 1);
        }
        leave(sys0(GETPPID) == me && shared_value == 6 ? 3 : 4);
    }
    sys1(CLOSE, down[0]);
    sys1(CLOSE, up[1]);
    int good = 1;
    i64 start = now();
    for (int i = 0; i < 200; i++) {
        char out = i, in = 0;
        good &= sys3(WRITE, down[1], &out, 1) == 1 && sys3(READ, up[0], &in, 1) == 1;
        good &= in == (char)(out + 1);
    }
    i64 ns = (now() - start) / 200;
    check(good, "pipe ping-pong");
    print("lx: pipe round trip ns ");
    number(ns);
    print("\n");
    sys1(CLOSE, down[1]);
    check(wait_for(child) == 3 << 8, "exit status, getppid, private copy");
    check(shared_value == 5, "copy on write");
    check(sys3(READ, up[0], &c, 1) == 0, "end of pipe");
    sys1(CLOSE, up[0]);

    // The other direction: what the parent writes after fork stays private.
    check(sys1(PIPE, down) == 0, "gate pipe");
    child = fork_();
    if (child == 0) {
        sys1(CLOSE, down[1]);
        sys3(READ, down[0], &c, 1);
        leave(shared_value != 5);
    }
    shared_value = 7;
    sys1(CLOSE, down[1]);
    check(wait_for(child) == 0, "child keeps its copy");
    sys1(CLOSE, down[0]);
    shared_value = 5;

    // More than the pipe holds: the writer has to block.
    check(sys1(PIPE, down) == 0, "bulk pipe");
    for (u64 i = 0; i < sizeof big; i++) big[i] = i * 7;
    child = fork_();
    if (child == 0) {
        sys1(CLOSE, down[0]);
        leave(sys3(WRITE, down[1], big, sizeof big) != sizeof big);
    }
    sys1(CLOSE, down[1]);
    u64 got = 0, wrong = 0;
    char chunk[1000];
    for (i64 n; (n = sys3(READ, down[0], chunk, sizeof chunk)) > 0; got += n)
        for (i64 i = 0; i < n; i++) wrong += chunk[i] != (char)((got + i) * 7);
    check(got == sizeof big && !wrong, "bulk transfer");
    check(wait_for(child) == 0, "bulk writer");
    sys1(CLOSE, down[0]);

    check(sys2(PIPE2, down, 0) == 0 && ignore(SIGPIPE) == 0, "broken pipe set-up");
    sys1(CLOSE, down[0]);
    check(sys3(WRITE, down[1], &c, 1) == -EPIPE, "EPIPE");
    sys1(CLOSE, down[1]);
}

// ---- memory ------------------------------------------------------------

// The terminating signal of a `wait4` status, without the core-dump flag.
static int signal_of(int status) { return status & 0x7f; }

static int child_touches(volatile char *p, int write) {
    i64 child = fork_();
    if (child == 0) {
        if (write) *p = 1;
        else (void)*p;
        leave(0);
    }
    return wait_for(child);
}

static void memory(void) {
    u64 size = 1 << 20;
    char *m = (char *)sys6(MMAP, 0, size, 3, 0x22, -1, 0);
    check((i64)m > 0, "anonymous mmap");
    u64 sum = 0;
    for (u64 i = 0; i < size; i += 4096) sum += m[i], m[i] = i >> 12;
    check(sum == 0 && m[size - 4096] == (char)255, "fresh pages are zero");
    char *other = (char *)sys6(MMAP, 0, 4096, 3, 0x22, -1, 0);
    check(other + 4096 <= m || other >= m + size, "mappings do not overlap");
    check(sys2(MUNMAP, m, size) == 0 && sys2(MUNMAP, other, 4096) == 0, "munmap");
    check(signal_of(child_touches(m, 0)) == SIGSEGV, "unmapped page faults");
    char *ro = (char *)sys6(MMAP, 0, 4096, 1, 0x22, -1, 0);
    check(child_touches(ro, 0) == 0 && signal_of(child_touches(ro, 1)) == SIGSEGV, "read-only mapping");
    check(sys3(OPEN, "lx_map", O_CREAT | O_TRUNC | O_RDWR, 0600) == 3, "mapped file");
    sys3(WRITE, 3, "mapped", 6);
    char *f = (char *)sys6(MMAP, 0, 4096, 3, 2, 3, 0);
    check((i64)f > 0 && same(f, "mapped"), "file mapping");
    f[0] = 'M';
    char c = 0;
    check(sys3(LSEEK, 3, 0, 0) == 0 && sys3(READ, 3, &c, 1) == 1 && c == 'm', "private mapping");
    sys1(CLOSE, 3);
    sys2(MUNMAP, f, 4096);
    sys2(MUNMAP, ro, 4096);
}

// Mappings of one file share its pages until a write: a write through one
// private mapping reaches neither the file, another mapping nor the next one,
// and a write to the file reaches the mappings made after it.
static void file_pages(void) {
    static char data[2 * 4096 + 100];
    for (u64 i = 0; i < sizeof data; i++) data[i] = (char)(i * 7 + 1);
    i64 fd = sys2(OPEN, "lx_map", O_RDWR);
    check(fd >= 0 && sys3(WRITE, fd, data, sizeof data) == sizeof data, "file of three pages");
    u64 size = 3 * 4096;
    char *a = (char *)sys6(MMAP, 0, size, 3, 2, fd, 0), *b = (char *)sys6(MMAP, 0, size, 3, 2, fd, 0);
    check((i64)a > 0 && (i64)b > 0 && a != b, "two mappings of one file");
    int agree = (i64)a > 0 && (i64)b > 0;
    for (u64 i = 0; agree && i < size; i++) {
        char want = i < sizeof data ? data[i] : 0;
        agree &= a[i] == want && b[i] == want;
    }
    check(agree, "both show the file, zero after its end");
    if (!agree) return;
    a[0] = 'X', a[4096] = 'Y', a[size - 1] = 'Z';
    check(a[0] == 'X' && a[4096] == 'Y' && a[size - 1] == 'Z', "private mapping is writable");
    check(b[0] == data[0] && b[4096] == data[4096] && b[size - 1] == 0, "a private write stays private");
    char c = 0;
    check(sys3(LSEEK, fd, 4096, 0) == 4096 && sys3(READ, fd, &c, 1) == 1 && c == data[4096], "the file is unchanged");
    char *d = (char *)sys6(MMAP, 0, 4096, 1, 2, fd, 4096);
    check((i64)d > 0 && d[0] == data[4096] && d[100] == data[4196], "a new mapping shows the file");
    check(child_touches(b + 4097, 1) == 0 && b[4097] == data[4097], "a child's write stays in the child");
    check(sys3(LSEEK, fd, 4096, 0) == 4096 && sys3(WRITE, fd, "new", 3) == 3, "rewrite the file");
    char *e = (char *)sys6(MMAP, 0, 4096, 1, 2, fd, 4096);
    check((i64)e > 0 && e[0] == 'n' && e[1] == 'e' && e[2] == 'w' && e[3] == data[4099],
          "a mapping after a write shows it");
    sys1(CLOSE, fd);
    check(b[1] == data[1] && e[0] == 'n', "mappings outlive the descriptor");
    check(sys2(MUNMAP, a, size) == 0 && sys2(MUNMAP, b, size) == 0, "unmap the file mappings");
    sys2(MUNMAP, d, 4096);
    sys2(MUNMAP, e, 4096);
}

// ---- signals -----------------------------------------------------------

static volatile int handled, depth, max_depth, seen_sig;
static volatile u64 handler_xmm7 = 1;

static void count(int sig, void *info, u64 *context) {
    (void)context;
    u64 x;
    __asm__ volatile("movq %%xmm7, %0" : "=r"(x));
    handler_xmm7 |= x; // a handler starts with a clean FPU
    seen_sig = sig == *(int *)info ? sig : -1;
    if (++depth > max_depth) max_depth = depth;
    if (++handled == 1) sys2(KILL, sys0(GETPID), sig); // blocked until return
    __asm__ volatile("pxor %%xmm7, %%xmm7" : : : "xmm7");
    depth--;
}

static void interrupted(u64 flags, i64 expected, const char *name) {
    int go[2], ready[2];
    char c = 0;
    sys1(PIPE, go);
    sys1(PIPE, ready);
    i64 child = fork_();
    if (child == 0) {
        sys1(CLOSE, go[1]);
        action(SIGUSR1, count, flags);
        sys3(WRITE, ready[1], &c, 1);
        i64 n = sys3(READ, go[0], &c, 1);
        leave(!(n == expected && handled));
    }
    sys3(READ, ready[0], &c, 1);
    pause_ms(30);
    sys2(KILL, child, SIGUSR1);
    pause_ms(30);
    sys3(WRITE, go[1], &c, 1);
    check(wait_for(child) == 0, name);
    for (int i = 0; i < 2; i++) sys1(CLOSE, go[i]), sys1(CLOSE, ready[i]);
}

static void signals(void) {
    struct sigaction old = {0, 0, 0, 0};
    check(action(SIGUSR1, count, 0) == 0, "sigaction");
    check(sys4(SIGACTION, SIGUSR1, 0, &old, 8) == 0 && old.handler == (u64)count &&
              (old.flags & SA_RESTORER),
          "old action");
    u64 kept, xmm;
    i64 rc;
    __asm__ volatile("mov $0x1234567, %%r12; movq %%r12, %%xmm7\n"
                     "mov $62, %%eax; syscall\n mov %%r12, %1; movq %%xmm7, %2"
                     : "=a"(rc), "=r"(kept), "=r"(xmm)
                     : "D"(sys0(GETPID)), "S"((i64)SIGUSR1)
                     : "rcx", "rdx", "r11", "r12", "xmm7", "memory");
    check(rc == 0 && handled == 2 && seen_sig == SIGUSR1, "handler ran, twice");
    check(max_depth == 1, "signal masked in its handler");
    check(kept == 0x1234567 && xmm == 0x1234567, "registers restored by sigreturn");
    check(handler_xmm7 == 1, "handler starts with clean xmm");
    handled = 1;
    interrupted(0, -EINTR, "read interrupted");
    interrupted(SA_RESTART, 1, "read restarted");

    int p[2];
    char c;
    sys1(PIPE, p);
    i64 child = fork_();
    if (child == 0) leave(sys3(READ, p[0], &c, 1));
    int status = -1;
    check(sys4(WAIT4, child, &status, 1, 0) == 0, "WNOHANG");
    check(sys2(KILL, child, SIGKILL) == 0 && wait_for(child) == SIGKILL, "kill a blocked process");
    child = fork_();
    if (child == 0)
        for (;;) __asm__ volatile("pause");
    pause_ms(20);
    check(sys2(KILL, child, SIGTERM) == 0 && wait_for(child) == SIGTERM, "preempt and terminate");
    check(sys2(KILL, sys0(GETPID), SIGCHLD) == 0, "SIGCHLD is ignored by default");
    sys1(CLOSE, p[0]);
    sys1(CLOSE, p[1]);
}

// ---- execve ------------------------------------------------------------

// xmm7 as the program found it at _start.
u64 start_xmm7;

static void exec(const char *self) {
    int p[2], q[2];
    sys2(PIPE2, p, O_CLOEXEC);
    sys1(PIPE, q);
    char closed[4] = {'0' + p[0], 0}, open_[4] = {'0' + q[0], 0};
    i64 child = fork_();
    if (child == 0) {
        const char *argv[] = {self, "exec-child", closed, open_, 0};
        const char *envp[] = {"LX=1", 0};
        // xmm7 set right up to the call: the new program must not see it.
        __asm__ volatile("movq %1, %%xmm7\n mov $59, %%eax\n syscall"
                         :
                         : "D"(self), "r"(0x7777777777777777UL), "S"(argv), "d"(envp)
                         : "rax", "rcx", "r11", "xmm7", "memory");
        leave(1);
    }
    check(wait_for(child) == 42 << 8, "execve");
    for (int i = 0; i < 2; i++) sys1(CLOSE, p[i]), sys1(CLOSE, q[i]);
}

static int exec_child(char **argv, char **envp) {
    struct stat st;
    int ok = envp[0] && same(envp[0], "LX=1") && !envp[1];
    ok &= sys2(FSTAT, parse(argv[2]), &st) == -EBADF; // close-on-exec
    ok &= sys2(FSTAT, parse(argv[3]), &st) == 0;
    ok &= start_xmm7 == 0; // execve resets the FPU
    return ok ? 42 : 2;
}

// ---- limits and error paths ---------------------------------------------
// RunuX's documented limits and refusals. Not all of them hold on Linux, so
// this runs only as the mode "limits".

static i64 mmap_(u64 size, int prot, int flags, i64 fd, u64 offset) {
    return sys6(MMAP, 0, size, prot, flags, fd, offset);
}
static i64 wait_any(int *status) { return sys4(WAIT4, -1, status, 0, 0); }

// A child that waits for a byte (or end of file) on `gate`, then exits.
static i64 sleeper(int *gate) {
    i64 child = fork_();
    if (child == 0) {
        char c;
        sys1(CLOSE, gate[1]);
        sys3(READ, gate[0], &c, 1);
        leave(0);
    }
    return child;
}
// End of file for every sleeper, then reap `n` children.
static int wake(int *gate, int n) {
    int good = 1, status = -1;
    sys1(CLOSE, gate[1]);
    for (int i = 0; i < n; i++) good &= wait_any(&status) > 0 && status == 0;
    sys1(CLOSE, gate[0]);
    return good;
}

static void path_errors(void) {
    static char path[200];
    i64 fd = sys3(OPEN, "lx_limits", O_CREAT | O_RDWR, 0600);
    check(fd == 3, "limits file");
    check(sys4(OPENAT, fd, "x", 0, 0) == -20 /* ENOTDIR */, "openat on a file");
    check(sys4(OPENAT, 99, "x", 0, 0) == -EBADF, "openat bad directory");
    i64 abs = sys4(OPENAT, 99, "/dev/null", O_WRONLY, 0);
    check(abs > 0 && sys1(CLOSE, abs) == 0, "absolute path ignores directory");
    check(sys4(OPENAT, -100, KERNEL_ADDRESS, 0, 0) == -EFAULT, "openat kernel path");
    check(sys2(OPEN, "lx_limits", 3) == -EINVAL, "bad access mode");
    check(sys2(OPEN, "", 0) == -ENOENT, "empty path");
    for (int i = 0; i < 199; i++) path[i] = 'a';
    check(sys2(OPEN, path, 0) == -36 /* ENAMETOOLONG */, "long path");
    check(sys2(OPEN, "lx_limits/x", 0) == -20, "file as directory");
    check(sys2(OPEN, "/tmp", O_WRONLY) == -21 /* EISDIR */, "open directory for writing");
    check(sys2(OPEN, "/", O_RDWR) == -21, "open root for writing");
    check(sys2(OPEN, "/no/file", O_CREAT | O_WRONLY) == -ENOENT, "create in missing directory");
    check(sys2(OPEN, "/bin/\xff", 0) == -ENOENT, "path that is not UTF-8");
    sys1(CLOSE, fd);
}

static void descriptor_errors(void) {
    char c = 0;
    struct stat st;
    int p[2];
    i64 r = sys2(OPEN, "lx_limits", O_RDONLY), w = sys2(OPEN, "lx_limits", O_WRONLY);
    check(sys3(WRITE, r, &c, 1) == -EBADF, "write to read-only file");
    check(sys3(READ, w, &c, 1) == -EBADF, "read from write-only file");
    check(sys3(READ, 99, &c, 1) == -EBADF && sys3(WRITE, -1L, &c, 1) == -EBADF, "bad descriptor");
    check(sys3(READ, r, KERNEL_ADDRESS, 1) == -EFAULT, "file read to kernel pointer");
    check(sys3(WRITE, w, KERNEL_ADDRESS, 1) == -EFAULT, "file write from kernel pointer");
    i64 ro = mmap_(4096, 1, 0x22, -1, 0), zero = sys2(OPEN, "/dev/zero", O_RDWR);
    check(sys3(READ, zero, ro, 1) == -EFAULT, "read into read-only memory");
    check(sys3(WRITE, zero, "x", 1) == 1, "write /dev/zero");
    check(sys3(LSEEK, zero, 5, 0) == 0, "seek a device");
    check(sys3(LSEEK, 1, 0, 0) == -ESPIPE, "seek the console");
    check(sys3(LSEEK, r, 0, 3) == -EINVAL, "bad whence");
    check(sys3(LSEEK, r, 65537, 0) == -EINVAL, "offset past the largest file");
    check(sys3(LSEEK, r, 1, 9223372036854775807L) == -EINVAL, "bad whence, large offset");
    check(sys3(READ, 0, &c, 1) == 0, "console has no input");
    check(sys3(WRITE, 1, &c, 0) == 0, "empty write");
    check(sys2(FSTAT, 1, &st) == 0 && (st.mode & 0170000) == 0020000, "fstat console");
    check(sys2(FSTAT, 99, &st) == -EBADF, "fstat bad descriptor");
    check(sys1(PIPE, p) == 0 && sys3(READ, p[0], &c, 0) == 0, "empty pipe read");
    check(sys2(PIPE2, p, O_APPEND) == -EINVAL, "pipe2 bad flags");
    check(sys3(WRITE, w, big, 0) == 0, "empty file write");
    // The largest file is 64 KiB: writes past it are cut short, then refused.
    check(sys3(LSEEK, w, 65536 - 512, 0) == 65536 - 512, "seek near the limit");
    check(sys3(WRITE, w, big, 1024) == 512, "write cut at the limit");
    check(sys3(WRITE, w, big, 1) == -28 /* ENOSPC */, "file full");
    check(sys2(FSTAT, r, &st) == 0 && st.size == 65536 && st.blocks == 128, "full file size");
    i64 t = sys2(OPEN, "lx_limits", O_RDONLY | O_TRUNC);
    check(sys2(FSTAT, t, &st) == 0 && st.size == 65536, "read-only open does not truncate");
    i64 t2 = sys2(OPEN, "lx_limits", O_WRONLY | O_TRUNC);
    check(t2 > 0 && sys2(FSTAT, t, &st) == 0 && st.size == 0, "truncate");
    for (i64 fd = 3; fd < 16; fd++) sys1(CLOSE, fd);
}

static void call_errors(void) {
    struct sigaction a = {0x400000, 0, 0, 0};
    int status;
    i64 me = sys0(GETPID);
    check(sys4(SIGACTION, 10, 0, 0, 16) == -EINVAL, "sigaction set size");
    check(sys4(SIGACTION, 0, 0, 0, 8) == -EINVAL && sys4(SIGACTION, 65, 0, 0, 8) == -EINVAL,
          "sigaction bad signal");
    check(sys4(SIGACTION, 10, &a, 0, 8) == -EINVAL, "handler without restorer");
    check(sys4(SIGACTION, 10, KERNEL_ADDRESS, 0, 8) == -EFAULT, "sigaction kernel pointer");
    check(sys4(SIGACTION, 10, 0, KERNEL_ADDRESS, 8) == -EFAULT, "old action kernel pointer");

    check(mmap_(4096, 3, 0x21, -1, 0) == -EINVAL, "shared mapping");
    check(mmap_(4096, 3, 0x32, -1, 0) == -EINVAL, "fixed mapping");
    check(mmap_(4096, 3, 0x22, -1, 1) == -EINVAL, "unaligned offset");
    check(mmap_(4096, 8, 0x22, -1, 0) == -EINVAL, "unknown protection");
    check(mmap_(4096, 6, 0x22, -1, 0) == -13 /* EACCES */, "writable and executable");
    check(mmap_(4096, 1, 2, 99, 0) == -EBADF, "map bad descriptor");
    check(mmap_(4096, 1, 2, 1, 0) == -19 /* ENODEV */, "map the console");
    i64 w = sys2(OPEN, "lx_limits", O_WRONLY);
    check(mmap_(4096, 1, 2, w, 0) == -13, "map a write-only file");
    sys1(CLOSE, w);
    check(mmap_((64UL << 20) + 1, 1, 0x22, -1, 0) == -12 /* ENOMEM */, "mapping too large");
    i64 none = mmap_(4096, 0, 0x22, -1, 0);
    check(none > 0 && child_touches((char *)none, 0) % 128 == SIGSEGV, "inaccessible mapping");
    i64 x = mmap_(4096, 5, 0x22, -1, 0);
    check(x > 0 && child_touches((char *)x, 0) == 0, "executable mapping is readable");
    i64 f = sys3(OPEN, "lx_short", O_CREAT | O_RDWR, 0600);
    sys3(WRITE, f, "abc", 3);
    i64 past = mmap_(4096, 1, 2, f, 4096), prot_none = mmap_(4096, 0, 2, f, 0);
    check(past > 0 && *(char *)past == 0, "mapping past the end is zero");
    check(prot_none > 0 && child_touches((char *)prot_none, 0) % 128 == SIGSEGV, "inaccessible file");
    check(sys3(LSEEK, f, 0, 1) == 3, "mapping keeps the offset");
    sys1(CLOSE, f);
    check(sys2(MUNMAP, none, 0) == -EINVAL, "munmap nothing");
    check(sys2(MUNMAP, KERNEL_ADDRESS, 4096) == -EINVAL, "munmap kernel");
    check(sys2(MUNMAP, 0x100000, 4096) == -EINVAL, "munmap below the program");

    check(sys4(WAIT4, -1, 0, 0, &status) == -EINVAL, "rusage is refused");
    check(sys4(WAIT4, -1, 0, 8, 0) == -EINVAL, "unknown wait option");
    check(sys4(WAIT4, -1, KERNEL_ADDRESS, 0, 0) == -EFAULT, "status to kernel pointer");
    check(sys4(WAIT4, me, 0, 0, 0) == -ECHILD, "wait for a non-child");
    check(sys2(KILL, 0, 1) == -EINVAL && sys2(KILL, -1L, 1) == -EINVAL, "no process groups");
    check(sys2(KILL, me, 0) == 0 && sys2(KILL, 7, 0) == -ESRCH, "signal 0");
    check(sys2(KILL, me, 65) == -EINVAL, "signal past the last");
    i64 child = fork_();
    if (child == 0) leave(0);
    pause_ms(30);
    check(sys2(KILL, child, SIGTERM) == 0, "kill a zombie");
    check(sys4(WAIT4, child, 0, 0, 0) == child, "wait without status");

    struct timespec t = {0, 0};
    check(sys2(CLOCK_GETTIME, 0, &t) == 0 && t.sec > 1700000000, "realtime");
    check(sys2(CLOCK_GETTIME, 4, &t) == 0 && t.sec < 100000, "monotonic raw");
    check(sys2(CLOCK_GETTIME, 7, &t) == 0 && t.nsec < 1000000000, "boot time");

    // The 32-bit entry is not provided.
    i64 rc;
    __asm__ volatile("int $0x80" : "=a"(rc) : "a"(39L) : "memory");
    check(rc == -ENOSYS, "int 0x80");
}

static void exec_errors(const char *self) {
    static char long_arg[1100];
    const char *many[18], *huge[] = {long_arg, 0}, *bad[] = {(char *)0x100000, 0};
    for (int i = 0; i < 17; i++) many[i] = "a";
    many[17] = 0;
    for (int i = 0; i < 1099; i++) long_arg[i] = 'a';
    check(sys3(EXECVE, self, many, 0) == -7 /* E2BIG */, "too many arguments");
    check(sys3(EXECVE, self, huge, 0) == -7, "arguments too long");
    check(sys3(EXECVE, self, bad, 0) == -EFAULT, "bad argument string");
    check(sys3(EXECVE, self, KERNEL_ADDRESS, 0) == -EFAULT, "bad argument array");
    check(sys3(EXECVE, self, 0, bad) == -EFAULT, "bad environment");
    check(sys3(EXECVE, KERNEL_ADDRESS, 0, 0) == -EFAULT, "bad program path");
    check(sys3(EXECVE, "/tmp", 0, 0) == -21, "execute a directory");
    i64 f = sys3(OPEN, "lx_text", O_CREAT | O_WRONLY, 0700);
    sys3(WRITE, f, "#!/bin/sh\n", 10);
    sys1(CLOSE, f);
    check(sys3(EXECVE, "lx_text", 0, 0) == -8 /* ENOEXEC */, "not an executable");
    i64 child = fork_();
    if (child == 0) {
        sys3(EXECVE, self, 0, 0); // no arguments at all: argc is 0
        leave(1);
    }
    int status = -1;
    check(sys4(WAIT4, child, &status, 0, 0) == child && status == 0, "execve without arguments");
}

static void table_limits(void) {
    int p[2], gate[2], n;
    i64 fds[16];
    for (n = 0; n < 16 && (fds[n] = sys2(OPEN, "/dev/null", O_WRONLY)) >= 0; n++) {}
    check(n == 13 && fds[n] == -24 /* EMFILE */, "descriptor table full");
    check(sys2(OPEN, "lx_limits", O_RDONLY) == -24, "file refused when full");
    check(sys1(PIPE, p) == -24, "pipe with no descriptor");
    sys1(CLOSE, fds[12]);
    check(sys1(PIPE, p) == -24, "pipe with one descriptor");
    check(sys2(OPEN, "/dev/null", O_WRONLY) == fds[12], "the read end was released");
    for (int i = 0; i < n; i++) sys1(CLOSE, fds[i]);

    for (n = 0; n < 9 && sys1(PIPE, p) == 0; n++) sys1(CLOSE, p[1]);
    check(n == 8 && sys1(PIPE, p) == -23 /* ENFILE */, "out of pipes");
    for (int i = 3; i < 16; i++) sys1(CLOSE, i);
    check(sys1(PIPE, p) == 0, "pipes are reused");
    sys1(CLOSE, p[0]);
    sys1(CLOSE, p[1]);

    // Open-file descriptions are system-wide: several full processes use them up.
    sys1(PIPE, gate);
    int report[2];
    sys1(PIPE, report);
    for (int i = 0; i < 3; i++) {
        if (fork_() == 0) {
            char c;
            sys1(CLOSE, gate[1]);
            i64 last;
            while ((last = sys2(OPEN, "/dev/null", O_WRONLY)) >= 0) {}
            c = -last;
            if (c == 23) c = sys2(OPEN, "lx_limits", O_RDONLY) == -23 && sys1(PIPE, p) == -23 ? 23 : 1;
            sys3(WRITE, report[1], &c, 1);
            sys3(READ, gate[0], &c, 1);
            leave(0);
        }
    }
    int enfile = 0;
    for (int i = 0; i < 3; i++) {
        char c = 0;
        sys3(READ, report[0], &c, 1);
        enfile += c == 23;
    }
    check(enfile >= 1, "out of open files");
    check(wake(gate, 3), "file holders exit");
    sys1(CLOSE, report[0]);
    sys1(CLOSE, report[1]);

    sys1(PIPE, gate);
    for (n = 0; n < 16 && sleeper(gate) > 0; n++) {}
    check(n >= 1 && n < 8, "out of processes");
    check(sleeper(gate) == -11 /* EAGAIN */, "fork refused");
    check(wake(gate, n), "sleepers exit");
}

static void process_corners(void) {
    int p[2], status = -1;
    char c = 0;
    sys1(PIPE, p);
    // A child that leaves a zombie and a running orphan behind.
    i64 child = fork_();
    if (child == 0) {
        if (fork_() == 0) leave(0);
        if (fork_() == 0) {
            for (i64 end = now() + 2000000000; sys0(GETPPID) && now() < end;) sys0(YIELD);
            char ok = sys0(GETPPID) == 0;
            sys3(WRITE, p[1], &ok, 1);
            leave(0);
        }
        pause_ms(20);
        leave(0);
    }
    check(wait_for(child) == 0, "parent of an orphan");
    check(sys3(READ, p[0], &c, 1) == 1 && c == 1, "orphan has no parent");

    // SIGPIPE ends a process that does not handle it. The orphan may still
    // hold the first pipe, so use a new one with no reader before the writer
    // exists.
    sys1(CLOSE, p[0]);
    sys1(CLOSE, p[1]);
    sys1(PIPE, p);
    sys1(CLOSE, p[0]);
    child = fork_();
    if (child == 0) {
        sys3(WRITE, p[1], &c, 1);
        leave(0);
    }
    sys1(CLOSE, p[1]);
    check(wait_for(child) == SIGPIPE, "default SIGPIPE");

    // A writer blocked on a full pipe: interrupted before and after writing.
    int q[2];
    sys1(PIPE, p);
    sys1(PIPE, q);
    check(sys3(WRITE, p[1], big, 4096) == 4096, "fill a pipe");
    child = fork_();
    if (child == 0) {
        action(SIGUSR1, count, 0);
        handled = 1;
        sys3(WRITE, q[1], &c, 1);
        i64 first = sys3(WRITE, p[1], big, 100); // all or nothing: interrupted
        sys3(WRITE, q[1], &c, 1);
        i64 second = sys3(WRITE, p[1], big, 8000); // partly written
        leave(first == -EINTR && second == 4096 ? 0 : 1);
    }
    sys3(READ, q[0], &c, 1);
    pause_ms(30);
    sys2(KILL, child, SIGUSR1);
    sys3(READ, q[0], &c, 1);
    pause_ms(10);
    check(sys3(READ, p[0], big, 4096) == 4096, "drain the pipe");
    pause_ms(30);
    sys2(KILL, child, SIGUSR1);
    status = wait_for(child);
    check(status == 0, "interrupted writer");
    check(sys3(READ, p[0], big, 8192) == 4096, "partial write arrived");

    // The reader leaves while a large write is blocked.
    ignore(SIGPIPE);
    child = fork_();
    if (child == 0) {
        sys1(CLOSE, p[0]);
        i64 n = sys3(WRITE, p[1], big, 8192);
        // 4096 fit; one more if the reader's byte made room in time.
        leave(n == 4096 || n == 4097 ? 0 : 1);
    }
    check(sys3(READ, p[0], &c, 1) == 1, "the writer has started");
    sys1(CLOSE, p[0]);
    check(wait_for(child) == 0, "write cut by a closing reader");
    sys1(CLOSE, p[1]);
    sys1(CLOSE, q[0]);
    sys1(CLOSE, q[1]);

    // SIGKILL reaches a process blocked in wait4.
    sys1(PIPE, p);
    child = fork_();
    if (child == 0) {
        if (fork_() == 0) {
            sys1(CLOSE, p[1]);
            sys3(READ, p[0], &c, 1);
            leave(0);
        }
        wait_any(0);
        leave(1);
    }
    pause_ms(30);
    check(sys2(KILL, child, SIGKILL) == 0 && wait_for(child) == SIGKILL, "kill a waiting parent");
    sys1(CLOSE, p[0]);
    sys1(CLOSE, p[1]);
    pause_ms(20);
}

// ---- descriptor duplication (mode "dup") -------------------------------
// dup(2), dup2(2), dup3(2) and fcntl(2). Runs unchanged on Linux.

enum { POLL = 7, DUP = 32, DUP2 = 33, CLONE = 56, FCNTL = 72, DUP3 = 292 };
enum { POLLIN = 1, POLLOUT = 4, POLLHUP = 0x10 };
#define CLONE_PARENT_SETTID 0x00100000UL
#define CLONE_CHILD_SETTID 0x01000000UL
enum { F_DUPFD = 0, F_GETFD = 1, F_SETFD = 2, F_GETFL = 3, F_SETFL = 4, F_DUPFD_CLOEXEC = 1030,
       FD_CLOEXEC = 1, O_ACCMODE = 3, O_NONBLOCK = 04000, EAGAIN = 11, EMFILE = 24 };

static void decimal(char *out, u64 v) {
    char buf[24], *p = buf + 23;
    *p = 0;
    do *--p = '0' + v % 10; while (v /= 10);
    while ((*out++ = *p++)) {}
}

static int dups(const char *self) {
    char buf[8] = {0};
    // A small descriptor limit, so that filling the table is quick on Linux;
    // RunuX has a fixed table of 16 and refuses the call.
    u64 limit[2] = {64, 64};
    sys4(PRLIMIT64, 0, 7 /* RLIMIT_NOFILE */, limit, 0);

    // One open-file description, two descriptors: the offset is shared.
    i64 fd = sys4(OPENAT, -100, "lx_dup", O_CREAT | O_RDWR | O_TRUNC, 0600);
    i64 d = sys1(DUP, fd);
    check(fd >= 3 && d == fd + 1, "dup takes the lowest free descriptor");
    check(sys3(WRITE, fd, "abcdef", 6) == 6 && sys3(LSEEK, d, 0, 1) == 6, "dup shares the offset");
    check(sys3(LSEEK, d, 2, 0) == 2 && sys3(READ, fd, buf, 2) == 2 && buf[0] == 'c' && buf[1] == 'd',
          "a seek through one is seen by the other");

    // Status flags belong to the description, close-on-exec to the descriptor.
    check((sys2(FCNTL, fd, F_GETFL) & O_ACCMODE) == O_RDWR, "F_GETFL reports the access mode");
    check(sys3(FCNTL, d, F_SETFL, O_APPEND | O_NONBLOCK | O_WRONLY) == 0 &&
              (sys2(FCNTL, fd, F_GETFL) & (O_ACCMODE | O_APPEND | O_NONBLOCK)) ==
                  (O_RDWR | O_APPEND | O_NONBLOCK),
          "F_SETFL is shared and keeps the access mode");
    check(sys3(LSEEK, fd, 0, 0) == 0 && sys3(WRITE, fd, "g", 1) == 1 && sys3(LSEEK, d, 0, 1) == 7,
          "O_APPEND set through a duplicate");
    check(sys3(FCNTL, fd, F_SETFL, 0) == 0 && (sys2(FCNTL, d, F_GETFL) & (O_APPEND | O_NONBLOCK)) == 0,
          "F_SETFL clears");
    check(sys2(FCNTL, fd, F_GETFD) == 0 && sys3(FCNTL, d, F_SETFD, FD_CLOEXEC) == 0 &&
              sys2(FCNTL, d, F_GETFD) == FD_CLOEXEC && sys2(FCNTL, fd, F_GETFD) == 0,
          "close-on-exec per descriptor");

    // dup2 and dup3 onto an open descriptor, and onto themselves.
    check(sys2(DUP2, fd, fd) == fd && sys3(DUP3, fd, fd, 0) == -EINVAL, "same descriptor");
    check(sys3(DUP3, fd, d, O_WRONLY) == -EINVAL, "dup3 accepts only O_CLOEXEC");
    check(sys3(DUP3, fd, d, O_CLOEXEC) == d && sys2(FCNTL, d, F_GETFD) == FD_CLOEXEC, "dup3 O_CLOEXEC");
    check(sys2(DUP2, fd, d) == d && sys2(FCNTL, d, F_GETFD) == 0, "dup2 clears close-on-exec");
    check(sys2(DUP2, d, fd) == fd && sys3(LSEEK, fd, 0, 1) == sys3(LSEEK, d, 0, 1), "dup2 over an open file");

    // EBADF and EINVAL.
    i64 gone = d + 1;
    check(sys1(DUP, gone) == -EBADF && sys2(DUP2, gone, fd) == -EBADF && sys2(DUP2, gone, gone) == -EBADF,
          "dup of a closed descriptor");
    check(sys3(DUP3, gone, fd, 0) == -EBADF && sys3(DUP3, gone, gone, 0) == -EINVAL, "dup3 errors");
    check(sys2(DUP2, fd, -1) == -EBADF && sys2(DUP2, fd, 0x7fffffff) == -EBADF, "dup2 target out of range");
    check(sys2(FCNTL, gone, F_GETFD) == -EBADF && sys2(FCNTL, gone, 9999) == -EBADF, "fcntl of a closed descriptor");
    check(sys2(FCNTL, fd, 9999) == -EINVAL, "unknown fcntl command");
    check(sys3(FCNTL, fd, F_DUPFD, -1) == -EINVAL && sys3(FCNTL, fd, F_DUPFD_CLOEXEC, 0x7fffffff) == -EINVAL,
          "F_DUPFD bound out of range");
    check(sys3(FCNTL, fd, F_DUPFD, 10) == 10 && sys3(FCNTL, fd, F_DUPFD, 10) == 11 && sys1(CLOSE, 10) == 0 &&
              sys1(CLOSE, 11) == 0,
          "F_DUPFD takes the lowest free at or above the bound");

    // A full table: EMFILE, yet dup2 onto an open descriptor still works.
    i64 last = -1, got;
    int n = 0;
    while (n < 4096 && (got = sys1(DUP, fd)) >= 0) last = got, n++;
    check(n > 0 && got == -EMFILE, "dup into a full table");
    check(sys3(FCNTL, fd, F_DUPFD, 0) == -EMFILE && sys3(FCNTL, fd, F_DUPFD_CLOEXEC, last) == -EMFILE,
          "F_DUPFD into a full table");
    check(sys2(DUP2, d, last) == last && sys3(DUP3, fd, last, O_CLOEXEC) == last, "dup2 into a full table");
    for (i64 i = d + 1; i <= last; i++) sys1(CLOSE, i);

    // A pipe written through a dup2'd standard output, then output restored.
    int p[2];
    check(sys1(PIPE, p) == 0, "pipe");
    i64 saved = sys3(FCNTL, 1, F_DUPFD, 10);
    check(saved >= 10 && sys2(DUP2, p[1], 1) == 1, "redirect standard output");
    print("piped\n");
    check(sys2(DUP2, saved, 1) == 1 && sys1(CLOSE, saved) == 0, "restore standard output");
    char line[8] = {0};
    check(sys3(READ, p[0], line, 6) == 6 && same(line, "piped\n"), "read what went through fd 1");
    check((sys2(FCNTL, p[0], F_GETFL) & O_ACCMODE) == O_RDONLY &&
              (sys2(FCNTL, p[1], F_GETFL) & O_ACCMODE) == O_WRONLY,
          "pipe access modes");
    check(sys3(FCNTL, p[0], F_SETFL, O_NONBLOCK) == 0 && sys3(READ, p[0], line, 1) == -EAGAIN,
          "O_NONBLOCK read of an empty pipe");

    // poll: readiness of a pipe's two ends, and a file that is always ready.
    struct { int fd; short events, revents; } polled[3] = {{p[0], POLLIN, -1}, {p[1], POLLOUT, -1}, {fd, POLLIN, -1}};
    check(sys3(POLL, polled, 3, 0) == 2 && polled[0].revents == 0 && polled[1].revents == POLLOUT &&
              polled[2].revents == POLLIN,
          "poll an empty pipe");
    sys3(WRITE, p[1], "z", 1);
    check(sys3(POLL, polled, 1, -1) == 1 && polled[0].revents == POLLIN, "poll a pipe with data");
    sys1(CLOSE, p[1]);
    check(sys3(READ, p[0], line, 1) == 1 && sys3(POLL, polled, 1, 1000) == 1 && polled[0].revents == POLLHUP,
          "poll a pipe without writer");
    sys1(CLOSE, p[0]);

    // A handler that runs during poll ends it with EINTR, even with
    // SA_RESTART: Linux never restarts poll. The signal is sent until the
    // child is gone, so one that lands before poll blocks is not a failure;
    // a restarted poll would wait out its timeout and return 0.
    int ready[2];
    char c = 0;
    sys1(PIPE, p);
    sys1(PIPE, ready);
    i64 poller = fork_();
    if (poller == 0) {
        action(SIGUSR1, count, SA_RESTART);
        handled = 0;
        struct { int fd; short events, revents; } in = {p[0], POLLIN, 0};
        sys3(WRITE, ready[1], &c, 1);
        i64 n = sys3(POLL, &in, 1, 2000);
        leave(!(n == -EINTR && handled));
    }
    sys3(READ, ready[0], &c, 1);
    int poll_status = -1;
    i64 reaped = 0;
    for (int i = 0; i < 100 && (reaped = sys4(WAIT4, poller, &poll_status, 1, 0)) == 0; i++) {
        sys2(KILL, poller, SIGUSR1);
        pause_ms(20);
    }
    if (reaped == 0) reaped = sys4(WAIT4, poller, &poll_status, 0, 0);
    check(reaped == poller && poll_status == 0, "poll interrupted by a handler, not restarted");
    for (int i = 0; i < 2; i++) sys1(CLOSE, p[i]), sys1(CLOSE, ready[i]);

    // fork inherits duplicates; execve drops only the close-on-exec ones.
    i64 drop = sys3(FCNTL, fd, F_DUPFD_CLOEXEC, 0), keep = sys1(DUP, fd);
    check(sys2(FCNTL, drop, F_GETFD) == FD_CLOEXEC && sys2(FCNTL, keep, F_GETFD) == 0, "F_DUPFD_CLOEXEC");
    i64 at = sys3(LSEEK, fd, 0, 2);
    // clone as a C library's fork() calls it.
    int ptid = 0, ctid = 0;
    i64 child = sys4(CLONE, CLONE_PARENT_SETTID | CLONE_CHILD_SETTID | SIGCHLD, 0, &ptid, &ctid);
    if (child == 0) leave(ctid != sys0(GETPID) || sys3(WRITE, keep, "h", 1) != 1);
    check(child > 0 && ptid == child && ctid == 0, "clone sets the thread ids");
    check(wait_for(child) == 0 && sys3(LSEEK, d, 0, 1) == at + 1, "a child writes through an inherited duplicate");
    char closed[24], open_[24];
    decimal(closed, drop);
    decimal(open_, keep);
    child = fork_();
    if (child == 0) {
        const char *argv[] = {self, "exec-child", closed, open_, 0};
        const char *envp[] = {"LX=1", 0};
        sys3(EXECVE, self, argv, envp);
        leave(1);
    }
    check(wait_for(child) == 42 << 8, "execve closes F_DUPFD_CLOEXEC duplicates only");
    for (i64 i = fd; i <= keep; i++) sys1(CLOSE, i);
    check(sys1(CLOSE, fd) == -EBADF, "everything closed");
    print("lx: dup checks ");
    number(checks);
    print(", failed ");
    number(failures);
    print("\n");
    return failures;
}

static int limits(const char *self) {
    path_errors();
    descriptor_errors();
    call_errors();
    exec_errors(self);
    table_limits();
    process_corners();
    print("lx: limit checks ");
    number(checks);
    print(", failed ");
    number(failures);
    print("\n");
    return failures;
}

// The filesystem holds 32 names; they are never removed, so this runs last.
static int fill_names(void) {
    char name[] = "lx_n00";
    int n = 0;
    i64 fd = 0;
    for (; n < 40; n++) {
        name[4] = '0' + n / 10;
        name[5] = '0' + n % 10;
        if ((fd = sys2(OPEN, name, O_CREAT | O_WRONLY)) < 0) break;
        sys1(CLOSE, fd);
    }
    check(n > 0 && n < 32 && fd == -28, "out of names");
    check(sys2(OPEN, "lx_new", O_CREAT | O_WRONLY) == -28, "still full");
    check(sys2(83 /* MKDIR */, "lx_dir", 0755) == -28, "no directory when full");
    check(sys2(83, "lx_n00", 0755) == -EEXIST, "existing name when full");
    check(sys2(83, "lx_n00/x", 0755) == -20 /* ENOTDIR */, "file as parent when full");
    check(sys2(83, "lx_none/x", 0755) == -ENOENT, "missing parent when full");
    fd = sys2(OPEN, "lx_n00", O_CREAT | O_WRONLY);
    check(fd >= 0, "O_CREAT opens an existing file when full");
    sys1(CLOSE, fd);
    return failures;
}

// After a fork the stack is shared too: make the part the calls below use
// private while memory lasts.
static __attribute__((noinline)) void own_the_stack(void) {
    volatile char pad[12288];
    for (u64 i = 0; i < sizeof pad; i += 1024) pad[i] = 0;
}

// Run by the kernel tests with almost no free memory.
static int no_memory(const char *self) {
    static i64 pages[4096];
    int n = 0;
    while (n < 4096 && (pages[n] = mmap_(4096, 3, 0x22, -1, 0)) > 0) n++;
    check(n > 0 && n < 4096 && pages[n] == -12, "mmap runs out of memory");
    check(fork_() == -12, "fork without memory");
    const char *argv[] = {self, "exit", 0};
    check(sys3(EXECVE, self, argv, 0) == -12, "execve without memory");
    check(mmap_(1 << 20, 3, 0x22, -1, 0) == -12, "large mapping refused whole");
    for (int i = 0; i < n; i++) sys2(MUNMAP, pages[i], 4096);
    check(mmap_(4096, 3, 0x22, -1, 0) > 0, "memory came back");
    return failures;
}

// A write to a shared page with no frame left to copy it into.
static int no_memory_for_copy(int by_kernel) {
    char *m = (char *)mmap_(4096, 3, 0x22, -1, 0);
    *m = 1;
    int p[2];
    sys1(PIPE, p);
    i64 child = fork_();
    if (child < 0) return 1;
    if (child == 0) {
        char c;
        sys1(CLOSE, p[1]);
        sys3(READ, p[0], &c, 1);
        leave(0);
    }
    own_the_stack();
    while (mmap_(4096, 3, 0x22, -1, 0) > 0) {}
    int result;
    if (by_kernel) {
        // The kernel cannot make the private copy it has to write into.
        i64 zero = sys2(OPEN, "/dev/zero", O_RDONLY);
        result = sys3(READ, zero, m, 1) == -EFAULT && *m == 1 ? 0 : 2;
    } else {
        *m = 2; // no copy possible: SIGSEGV
        result = 3;
    }
    sys2(KILL, child, SIGKILL);
    wait_for(child);
    return result;
}

// ---- hostile behaviour: each ends in a signal --------------------------

static volatile u64 forged_word, forged_value;

// Overwrite one word of the saved context (index from `uc_flags`).
static void forge(int sig, void *info, u64 *context) {
    (void)sig;
    (void)info;
    context[forged_word] = forged_value;
}

static void raise_forged(u64 word, u64 value) {
    forged_word = word;
    forged_value = value;
    action(SIGUSR1, forge, 0);
    sys2(KILL, sys0(GETPID), SIGUSR1);
}

static void mxcsr(int sig, void *info, u64 *context) {
    (void)sig;
    (void)info;
    *(unsigned *)(context[28] + 24) = 0xffffffff;
}

static int hostile(const char *mode) {
    enum { RIP = 21, EFLAGS = 22 };
    if (same(mode, "exit")) return 0;
    if (same(mode, "div0")) {
        __asm__ volatile("xor %%edx, %%edx; xor %%ecx, %%ecx; div %%ecx" : : : "rax", "rcx", "rdx");
    }
    if (same(mode, "ud2")) __asm__ volatile("ud2");
    if (same(mode, "int3")) __asm__ volatile("int3");
    if (same(mode, "hlt")) __asm__ volatile("hlt");
    if (same(mode, "int81")) __asm__ volatile("int $0x81");
    if (same(mode, "write-code")) *(volatile char *)restorer = 0;
    if (same(mode, "bad-handler")) {
        struct sigaction a = {0x8000000000000000UL, SA_RESTORER, (u64)restorer, 0};
        sys4(SIGACTION, SIGUSR1, &a, 0, 8);
        sys2(KILL, sys0(GETPID), SIGUSR1);
    }
    if (same(mode, "sigreturn-no-stack"))
        __asm__ volatile("xor %esp, %esp; mov $15, %eax; syscall; ud2");
    if (same(mode, "forge-fpstate")) raise_forged(28, 0x100000);
    if (same(mode, "segv")) return *(volatile char *)0;
    if (same(mode, "kernel-read")) return *(volatile char *)0x100000;
    if (same(mode, "forge-rip")) raise_forged(RIP, 0x8000000000000000UL);
    if (same(mode, "forge-kernel-rip")) raise_forged(RIP, 0x100000);
    if (same(mode, "forge-flags")) {
        raise_forged(EFLAGS, 0x3000); // IOPL 3, IF clear: neither is honoured
        __asm__ volatile("cli");
    }
    if (same(mode, "forge-mxcsr")) { // reserved bits: no sigreturn
        action(SIGUSR1, mxcsr, 0);
        sys2(KILL, sys0(GETPID), SIGUSR1);
        return 7;
    }
    if (same(mode, "bad-stack")) {
        action(SIGUSR1, count, 0);
        i64 me = sys0(GETPID);
        __asm__ volatile("xor %%esp, %%esp; mov $62, %%eax; syscall; ud2"
                         : : "D"(me), "S"((i64)SIGUSR1) : "rax", "rcx", "r11");
    }
    return 99;
}

// The kernel heap holds the files: writing stops before it runs out.
static int fill_heap(void) {
    static char data[65536];
    char name[] = "lx_h00";
    i64 fds[13], n = 0, last = 0;
    for (; n < 13; n++) {
        name[4] = '0' + n / 10;
        name[5] = '0' + n % 10;
        fds[n] = sys2(OPEN, name, O_CREAT | O_WRONLY);
        if ((last = sys3(WRITE, fds[n], data, sizeof data)) != sizeof data) break;
    }
    // The last write is cut short or refused; the next one is refused.
    check(n > 2 && n < 12 && (last == -28 || (last > 0 && last < 65536)), "file data is bounded");
    check(sys3(WRITE, fds[n], data, 4096) == -28, "file data stays bounded");
    check(sys2(OPEN, "/dev/null", O_WRONLY) > 0, "the kernel still works");
    for (i64 i = 0; i <= n && i < 13; i++) {
        name[4] = '0' + i / 10;
        name[5] = '0' + i % 10;
        sys1(CLOSE, sys2(OPEN, name, O_WRONLY | O_TRUNC));
    }
    check(sys3(LSEEK, fds[0], 0, 0) == 0 && sys3(WRITE, fds[0], data, sizeof data) == sizeof data,
          "space came back");
    return failures;
}

// ---- directories -------------------------------------------------------
// Mode "dirs": the directory calls, relative to the working directory. On
// Linux, run it with an absolute argv[0] from an empty temporary directory.

enum { STAT = 4, ACCESS = 21, GETCWD = 79, CHDIR = 80, MKDIR = 83, RMDIR = 84, UNLINK = 87,
       UMASK = 95, GETDENTS64 = 217, MKDIRAT = 258, NEWFSTATAT = 262, UNLINKAT = 263,
       UTIMENSAT = 280 };
enum { EPERM = 1, ENODEV = 19, EACCES = 13, EBUSY = 16, ENOTDIR = 20, EISDIR = 21, ERANGE = 34, ENOTEMPTY = 39 };
enum { AT_FDCWD = -100, AT_REMOVEDIR = 0x200, AT_EMPTY_PATH = 0x1000, O_DIRECTORY = 0200000 };
enum { DT_DIR = 4, DT_REG = 8 };
#define LONG_NAME "a_file_name_long_enough_to_need_several_words"

static u64 copy(char *to, const char *from) {
    u64 n = 0;
    while ((to[n] = from[n])) n++;
    return n;
}

static int cwd_is(const char *home, const char *tail) {
    char want[512], got[512];
    u64 n = copy(want, home);
    if (n == 1 && tail[0]) n = 0; // "/" + "/lxd" is "/lxd"
    copy(want + n, tail);
    i64 len = sys2(GETCWD, got, sizeof got);
    return len == (i64)length(want) + 1 && same(got, want);
}

// List directory `fd` from its position with getdents64 calls of `size`
// bytes; checks each record and counts the calls that returned entries.
struct listing { int calls, entries, dot, dotdot, f1, sub, longname, good; };
static struct listing list(i64 fd, u64 size, u64 dir_ino, u64 f1_ino) {
    static char buf[512] __attribute__((aligned(8)));
    struct listing l = {0, 0, 0, 0, 0, 0, 0, 1};
    i64 n;
    while ((n = sys3(GETDENTS64, fd, buf, size)) > 0) {
        l.calls++;
        for (i64 at = 0; at < n;) {
            u64 ino = *(u64 *)(buf + at);
            unsigned short reclen = *(unsigned short *)(buf + at + 16);
            unsigned char type = buf[at + 18];
            const char *name = buf + at + 19;
            l.good &= reclen % 8 == 0 && reclen >= 24 && at + reclen <= n
                      && 19 + length(name) < reclen && ino != 0;
            l.entries++;
            if (same(name, ".")) l.dot++, l.good &= type == DT_DIR && ino == dir_ino;
            else if (same(name, "..")) l.dotdot++, l.good &= type == DT_DIR;
            else if (same(name, "f1")) l.f1++, l.good &= type == DT_REG && ino == f1_ino;
            else if (same(name, "sub")) l.sub++, l.good &= type == DT_DIR;
            else if (same(name, LONG_NAME)) l.longname++, l.good &= type == DT_REG;
            else l.good = 0;
            at += reclen;
        }
    }
    l.good &= n == 0;
    return l;
}
static int complete(struct listing l) {
    return l.good && l.entries == 5 && l.dot == 1 && l.dotdot == 1 && l.f1 == 1 && l.sub == 1
           && l.longname == 1;
}

static int directories(const char *self) {
    char home[512], buf[16] = {0};
    struct stat st, f1st;
    i64 len = sys2(GETCWD, home, sizeof home);
    check(len > 1 && home[0] == '/' && home[len - 1] == 0, "getcwd");
    check(sys2(GETCWD, home, 1) == -ERANGE, "getcwd: buffer too small");
    check(sys2(GETCWD, KERNEL_ADDRESS, 512) == -EFAULT, "getcwd to kernel pointer");
    check(sys4(NEWFSTATAT, AT_FDCWD, "", &st, AT_EMPTY_PATH) == 0 && (st.mode & 0170000) == 0040000,
          "newfstatat of the working directory");
    check(sys4(NEWFSTATAT, AT_FDCWD, ".", &st, 0x4) == -EINVAL, "newfstatat: bad flag");
    check(sys2(STAT, "/dev/null", &st) == 0 && (st.mode & 0170000) == 0020000, "stat a device");
    u64 old = sys1(UMASK, 022);
    check(sys1(UMASK, old) == 022, "umask");

    check(sys2(MKDIR, "lxd", 0755) == 0, "mkdir");
    check(sys2(MKDIR, "lxd", 0755) == -EEXIST, "mkdir: exists");
    check(sys2(MKDIR, "lxd_none/x", 0755) == -ENOENT, "mkdir: no parent");
    check(sys2(MKDIR, "/", 0755) == -EEXIST, "mkdir: root");
    check(sys3(MKDIRAT, AT_FDCWD, "lxd/sub", 0755) == 0, "mkdirat");
    i64 f = sys3(OPEN, "lxd/f1", O_CREAT | O_WRONLY, 0600);
    check(f >= 0 && sys3(WRITE, f, "one", 3) == 3 && sys1(CLOSE, f) == 0, "create in a directory");
    check(sys2(MKDIR, "lxd/f1/x", 0755) == -ENOTDIR, "mkdir: parent is a file");
    f = sys3(OPEN, "lxd/" LONG_NAME, O_CREAT | O_WRONLY, 0600);
    check(f >= 0 && sys1(CLOSE, f) == 0, "create a long name");
    check(sys2(STAT, "lxd/f1", &f1st) == 0 && f1st.size == 3 && (f1st.mode & 0170000) == 0100000,
          "stat a file");
    check(sys2(STAT, "lxd/sub", &st) == 0 && (st.mode & 0170000) == 0040000, "stat a directory");
    check(sys2(STAT, "lxd/none", &st) == -ENOENT, "stat: missing");
    check(sys2(ACCESS, "lxd", 0) == 0 && sys2(ACCESS, "lxd/f1", 6) == 0, "access");
    check(sys2(ACCESS, "lxd/f1", 1) == -EACCES && sys2(ACCESS, "lxd/no", 0) == -ENOENT,
          "access: no execute bit, missing");
    check(sys2(ACCESS, "lxd", 8) == -EINVAL, "access: bad mode");
    check(sys4(UTIMENSAT, AT_FDCWD, "lxd/none", 0, 0) == -ENOENT, "utimensat: missing");
    check(sys4(UTIMENSAT, 99, 0, 0, 0) == -EBADF, "utimensat: bad descriptor");
    // Linux sets the times; RunuX keeps none and refuses.
    i64 t = sys4(UTIMENSAT, AT_FDCWD, "lxd/f1", 0, 0);
    check(t == 0 || t == -EPERM, "utimensat on a file");

    // Listings: several calls with a small buffer, one record, then rewound.
    i64 dfd = sys2(OPEN, "lxd", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    check(dfd >= 0, "open a directory");
    // Before any listing: at the end, Linux's position can be one a read
    // cannot start from (EINVAL on ext4).
    check(sys3(READ, dfd, buf, 1) == -EISDIR, "read a directory");
    check(sys2(FSTAT, dfd, &st) == 0 && (st.mode & 0170000) == 0040000, "fstat a directory");
    check(sys4(NEWFSTATAT, dfd, "", &st, AT_EMPTY_PATH) == 0 && (st.mode & 0170000) == 0040000,
          "newfstatat with an empty path");
    u64 dir_ino = st.ino;
    struct listing l = list(dfd, 80, dir_ino, f1st.ino);
    check(complete(l), "getdents64 lists every entry once");
    check(l.calls >= 3, "getdents64 across calls");
    check(sys3(GETDENTS64, dfd, buf, sizeof buf) == 0, "getdents64 at the end");
    check(sys3(LSEEK, dfd, 0, 0) == 0, "rewind a directory");
    check(sys3(GETDENTS64, dfd, buf, 8) == -EINVAL, "getdents64: buffer too small");
    check(sys3(GETDENTS64, dfd, KERNEL_ADDRESS, 512) == -EFAULT, "getdents64: kernel pointer");
    check(complete(list(dfd, 512, dir_ino, f1st.ino)), "getdents64 after rewinding");
    check(sys2(OPEN, "lxd", O_WRONLY) == -EISDIR, "open a directory for writing");
    check(sys2(OPEN, "lxd/f1", O_RDONLY | O_DIRECTORY) == -ENOTDIR, "O_DIRECTORY on a file");
    f = sys2(OPEN, "lxd/f1", O_RDONLY);
    check(sys3(GETDENTS64, f, buf, sizeof buf) == -ENOTDIR, "getdents64 of a file");
    check(sys3(GETDENTS64, 99, buf, sizeof buf) == -EBADF, "getdents64 of a bad descriptor");
    check(sys3(OPENAT, f, "x", O_RDONLY) == -ENOTDIR && sys3(OPENAT, 99, "x", O_RDONLY) == -EBADF,
          "openat: dirfd not a directory, not open");
    check(sys3(MKDIRAT, f, "x", 0755) == -ENOTDIR, "mkdirat: dirfd not a directory");
    check(sys6(MMAP, 0, 4096, 1, 2, dfd, 0) == -ENODEV, "mmap a directory");
    check(sys3(OPEN, "lxd/new", O_CREAT | O_DIRECTORY | O_RDWR, 0600) == -EINVAL
          && sys2(OPEN, "lxd/new", O_RDONLY) == -ENOENT, "O_CREAT with O_DIRECTORY");
    sys1(CLOSE, f);
    check(sys1(CLOSE, dfd) == 0, "close a directory");

    // Removal: rmdir and unlink refuse each other's kind.
    check(sys1(RMDIR, "lxd") == -ENOTEMPTY, "rmdir: not empty");
    check(sys1(UNLINK, "lxd") == -EISDIR, "unlink a directory");
    check(sys1(RMDIR, "lxd/f1") == -ENOTDIR, "rmdir a file");
    check(sys3(UNLINKAT, AT_FDCWD, "lxd/sub", 0) == -EISDIR, "unlinkat a directory");
    check(sys3(UNLINKAT, AT_FDCWD, "lxd/sub", 1) == -EINVAL, "unlinkat: bad flag");
    check(sys1(RMDIR, "lxd/sub/.") == -EINVAL, "rmdir of .");
    check(sys1(RMDIR, "lxd/sub/..") == -ENOTEMPTY, "rmdir of ..");
    check(sys1(RMDIR, "lxd/none") == -ENOENT && sys1(UNLINK, "lxd/none") == -ENOENT,
          "remove a missing name");
    check(sys1(RMDIR, "/") == -EBUSY, "rmdir of the root");

    // The working directory: relative opens, fork and execve keep it.
    check(sys1(CHDIR, "lxd/f1") == -ENOTDIR && sys1(CHDIR, "lxd/none") == -ENOENT,
          "chdir: not a directory, missing");
    check(sys1(CHDIR, "lxd//sub/../") == 0 && cwd_is(home, "/lxd"), "chdir, getcwd");
    f = sys2(OPEN, "f1", O_RDONLY);
    check(f >= 0 && sys3(READ, f, buf, sizeof buf) == 3 && same(buf, "one"), "relative open");
    sys1(CLOSE, f);
    f = sys3(OPENAT, AT_FDCWD, "./sub/../f1", O_RDONLY);
    check(f >= 0 && sys1(CLOSE, f) == 0, "relative openat with . and ..");
    i64 child = fork_();
    if (child == 0) leave(!cwd_is(home, "/lxd") || sys1(CHDIR, "sub") != 0 || !cwd_is(home, "/lxd/sub"));
    check(wait_for(child) == 0 && cwd_is(home, "/lxd"), "fork copies the working directory");
    char want[512];
    u64 n = copy(want, home);
    copy(want + (n == 1 ? 0 : n), "/lxd");
    child = fork_();
    if (child == 0) {
        const char *argv[] = {self, "cwd-is", want, 0};
        sys3(EXECVE, self, argv, 0);
        leave(1);
    }
    check(wait_for(child) == 42 << 8, "execve keeps the working directory");
    check(sys1(CHDIR, "..") == 0 && cwd_is(home, ""), "chdir ..");

    // Clean up; nothing is left behind.
    check(sys1(UNLINK, "lxd/f1") == 0 && sys3(UNLINKAT, AT_FDCWD, "lxd/" LONG_NAME, 0) == 0, "unlink");
    check(sys3(UNLINKAT, AT_FDCWD, "lxd/sub", AT_REMOVEDIR) == 0, "unlinkat AT_REMOVEDIR");
    check(sys1(RMDIR, "lxd") == 0, "rmdir");
    check(sys2(OPEN, "lxd", O_RDONLY) == -ENOENT, "removed");
    return failures;
}

static int cwd_matches(const char *want) {
    char got[512];
    return sys2(GETCWD, got, sizeof got) > 0 && same(got, want) ? 42 : 2;
}

int run(int argc, char **argv) {
    if (argc == 0) return 0;
    if (argc > 1) {
        if (same(argv[1], "exec-child")) return argc == 4 ? exec_child(argv, argv + argc + 1) : 1;
        if (same(argv[1], "limits")) return limits(argv[0]);
        if (same(argv[1], "dup")) return dups(argv[0]);
        if (same(argv[1], "dirs")) return directories(argv[0]);
        if (same(argv[1], "cwd-is")) return argc == 3 ? cwd_matches(argv[2]) : 1;
        if (same(argv[1], "names")) return fill_names();
        if (same(argv[1], "heap")) return fill_heap();
        if (same(argv[1], "no-memory")) return no_memory(argv[0]);
        if (same(argv[1], "cow-fault")) return no_memory_for_copy(0);
        if (same(argv[1], "cow-kernel")) return no_memory_for_copy(1);
        return hostile(argv[1]);
    }
    registers_survive();
    check(xmm_round_trip(0x0123456789abcdefUL, 0) == 0x0123456789abcdefUL, "xmm across syscall");
    check(xmm_round_trip(0xfedcba9876543210UL, 1) == 0xfedcba9876543210UL, "xmm across fork and wait");
    xmm_switches();
    ids();
    errors();
    files();
    pipes();
    memory();
    file_pages();
    signals();
    exec(argv[0]);
    i64 start = now();
    for (int i = 0; i < 10000; i++) sys0(GETPPID);
    i64 ns = (now() - start) / 10000;
    check(now() >= start && ns >= 0, "monotonic clock");
    print("lx: null syscall ns ");
    number(ns);
    print("\nlx: checks ");
    number(checks);
    print(", failed ");
    number(failures);
    print("\n");
    return failures;
}

__asm__(".text\n.global _start\n_start:\n"
        " movq %xmm7, %rax\n mov %rax, start_xmm7(%rip)\n"
        " xor %ebp, %ebp\n mov (%rsp), %rdi\n lea 8(%rsp), %rsi\n and $-16, %rsp\n"
        " call run\n mov %eax, %edi\n mov $231, %eax\n syscall\n");

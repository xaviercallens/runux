// SPDX-License-Identifier: GPL-2.0-only
// seccomp(2) and prctl(2) checks in the style of Linux kselftest (TAP-like
// "SCK" lines). Written for RunuX against the Linux ABI; the same static binary
// runs on Linux, where every check must pass too.
//
// Each case that installs a mode does so in a child, so the parent stays free
// to judge how the child ended: allowed calls run, refused ones return the
// filter's errno, and killed ones end the process with SIGSYS (filters) or
// SIGKILL (strict mode). It also times a null system call (getpid) with no
// filter, with a one-instruction filter and with a nine-instruction filter.
typedef unsigned long u64;
typedef long i64;
typedef unsigned int u32;
typedef unsigned short u16;
typedef unsigned char u8;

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
#define sys5(n, a, b, c, d, e) sys6(n, (i64)(a), (i64)(b), (i64)(c), (i64)(d), (i64)(e), 0)

enum {
    READ = 0, WRITE = 1, CLOSE = 3, PIPE = 22, GETPID = 39, CLONE = 56, FORK = 57, EXECVE = 59, EXIT = 60,
    WAIT4 = 61, KILL = 62, GETPPID = 110, PRCTL = 157, CLOCK_GETTIME = 228, EXIT_GROUP = 231,
    SECCOMP = 317,
};
enum { EPERM = 1, EFAULT = 14, EACCES = 13, EINVAL = 22 };
enum { PR_GET_SECCOMP = 21, PR_SET_SECCOMP = 22, PR_SET_NO_NEW_PRIVS = 38, PR_GET_NO_NEW_PRIVS = 39 };
enum { SET_MODE_STRICT = 0, SET_MODE_FILTER = 1, GET_ACTION_AVAIL = 2 };
#define RET_KILL_PROCESS 0x80000000U
#define RET_KILL_THREAD 0x00000000U
#define RET_ERRNO 0x00050000U
#define RET_ALLOW 0x7fff0000U
#define ARCH_X86_64 0xc000003eU
#define SIGKILL 9
#define SIGCHLD 17
#define SIGSYS 31
#define CLONE_PARENT_SETTID 0x00100000
#define CLONE_CHILD_CLEARTID 0x00200000
#define CLONE_CHILD_SETTID 0x01000000
/// An errno no system call returns by itself, so it can only be the filter's.
#define FILTER_ERRNO 1234

struct sock_filter { u16 code; u8 jt, jf; u32 k; };
struct sock_fprog { u16 len; struct sock_filter *filter; };
#define STMT(c, k) { (u16)(c), 0, 0, (u32)(k) }
#define JUMP(c, k, t, f) { (u16)(c), (u8)(t), (u8)(f), (u32)(k) }
enum {
    LD_W_ABS = 0x20, LD_IMM = 0x00, LD_MEM = 0x60, ST = 0x02, RET_K = 0x06, RET_A = 0x16,
    JEQ_K = 0x15, JA = 0x05, ALU_MOD_K = 0x94, ALU_DIV_K = 0x34,
};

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
    print(ok ? "SCK ok " : "SCK not ok ");
    number(total);
    print(" ");
    print(name);
    print("\n");
}

static int wait_status(i64 pid) {
    int status = -1;
    return sys4(WAIT4, pid, &status, 0, 0) == pid ? status : -1;
}
static int killed_by(int status, int sig) { return status != -1 && (status & 0x7f) == sig; }
static int exited(int status, int code) { return status != -1 && (status & 0x7f) == 0 && ((status >> 8) & 0xff) == code; }

static i64 install(struct sock_filter *f, u16 len) {
    struct sock_fprog prog = { len, f };
    return sys3(SECCOMP, SET_MODE_FILTER, 0, &prog);
}

/// Kill other ABIs, refuse getppid with FILTER_ERRNO, kill kill(2), allow the rest.
static struct sock_filter policy[] = {
    STMT(LD_W_ABS, 4),
    JUMP(JEQ_K, ARCH_X86_64, 1, 0),
    STMT(RET_K, RET_KILL_PROCESS),
    STMT(LD_W_ABS, 0),
    JUMP(JEQ_K, GETPPID, 0, 1),
    STMT(RET_K, RET_ERRNO | FILTER_ERRNO),
    JUMP(JEQ_K, KILL, 0, 1),
    STMT(RET_K, RET_KILL_PROCESS),
    STMT(RET_K, RET_ALLOW),
};
static struct sock_filter allow_all[] = { STMT(RET_K, RET_ALLOW) };

static void flags(void) {
    i64 child = sys0(FORK);
    if (child == 0) {
        int ok = sys5(PRCTL, PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) == 0 &&
                 sys5(PRCTL, PR_SET_NO_NEW_PRIVS, 2, 0, 0, 0) == -EINVAL &&
                 sys5(PRCTL, PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0 &&
                 sys5(PRCTL, PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) == 1 &&
                 // There is no way back.
                 sys5(PRCTL, PR_SET_NO_NEW_PRIVS, 0, 0, 0, 0) == -EINVAL &&
                 sys5(PRCTL, PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) == 1 &&
                 sys2(PRCTL, PR_GET_SECCOMP, 0) == 0;
        i64 grandchild = sys0(FORK);
        if (grandchild == 0) leave(sys5(PRCTL, PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) == 1 ? 0 : 1);
        ok &= exited(wait_status(grandchild), 0);
        leave(ok ? 0 : 1);
    }
    check("no_new_privs_set_get_inherited", exited(wait_status(child), 0));
}

/// Invalid programs and arguments are refused, and leave the process unfiltered.
static void validation(void) {
    i64 child = sys0(FORK);
    if (child == 0) {
        sys5(PRCTL, PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        struct sock_filter out_of_data[] = { STMT(LD_W_ABS, 64), STMT(RET_K, RET_ALLOW) };
        struct sock_filter unaligned[] = { STMT(LD_W_ABS, 2), STMT(RET_K, RET_ALLOW) };
        struct sock_filter far_jump[] = { JUMP(JEQ_K, 0, 5, 0), STMT(RET_K, RET_ALLOW) };
        struct sock_filter far_ja[] = { STMT(JA, 1), STMT(RET_K, RET_ALLOW) };
        struct sock_filter no_return[] = { STMT(RET_K, RET_ALLOW), STMT(LD_W_ABS, 0) };
        struct sock_filter mod[] = { STMT(ALU_MOD_K, 3), STMT(RET_K, RET_ALLOW) };
        struct sock_filter div0[] = { STMT(ALU_DIV_K, 0), STMT(RET_K, RET_ALLOW) };
        struct sock_filter uninit[] = { STMT(LD_MEM, 0), STMT(RET_A, 0) };
        struct sock_filter bad_mem[] = { STMT(LD_IMM, 1), STMT(ST, 16), STMT(RET_K, RET_ALLOW) };
        int ok = install(allow_all, 0) == -EINVAL;
        ok &= install(out_of_data, 2) == -EINVAL;
        ok &= install(unaligned, 2) == -EINVAL;
        ok &= install(far_jump, 2) == -EINVAL;
        ok &= install(far_ja, 2) == -EINVAL;
        ok &= install(no_return, 2) == -EINVAL;
        ok &= install(mod, 2) == -EINVAL;
        ok &= install(div0, 2) == -EINVAL;
        ok &= install(uninit, 2) == -EINVAL;
        ok &= install(bad_mem, 3) == -EINVAL;
        ok &= install((struct sock_filter *)8, 1) == -EFAULT;
        ok &= sys3(SECCOMP, SET_MODE_FILTER, 0, 8) == -EFAULT;
        ok &= sys3(SECCOMP, 99, 0, 0) == -EINVAL;
        struct sock_fprog p = { 1, allow_all };
        ok &= sys3(SECCOMP, SET_MODE_FILTER, 0x80000000UL, &p) == -EINVAL;
        ok &= sys3(SECCOMP, SET_MODE_STRICT, 1, 0) == -EINVAL;
        ok &= sys5(PRCTL, PR_SET_SECCOMP, 7, 0, 0, 0) == -EINVAL;
        ok &= sys2(PRCTL, PR_GET_SECCOMP, 0) == 0;
        u32 action = RET_ALLOW;
        ok &= sys3(SECCOMP, GET_ACTION_AVAIL, 0, &action) == 0;
        action = RET_ERRNO;
        ok &= sys3(SECCOMP, GET_ACTION_AVAIL, 0, &action) == 0;
        action = RET_KILL_PROCESS;
        ok &= sys3(SECCOMP, GET_ACTION_AVAIL, 0, &action) == 0;
        // Nothing was installed: getppid still works.
        ok &= sys0(GETPPID) > 0;
        leave(ok ? 0 : 1);
    }
    check("invalid_filters_refused", exited(wait_status(child), 0));
}

static const char *self;

/// Allowed calls run, refused ones return the filter's errno, in the child,
/// its own children and after execve.
static void allowed_and_refused(void) {
    i64 child = sys0(FORK);
    if (child == 0) {
        sys5(PRCTL, PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        int ok = install(policy, sizeof policy / sizeof *policy) == 0;
        ok &= sys2(PRCTL, PR_GET_SECCOMP, 0) == 2;
        ok &= sys0(GETPID) > 0;
        ok &= sys0(GETPPID) == -FILTER_ERRNO;
        // A permissive filter on top cannot loosen the chain.
        ok &= install(allow_all, 1) == 0;
        ok &= sys0(GETPPID) == -FILTER_ERRNO;
        // Nor can the process leave filter mode.
        ok &= sys5(PRCTL, PR_SET_SECCOMP, 1, 0, 0, 0) == -EINVAL;
        i64 grandchild = sys0(FORK);
        if (grandchild == 0) leave(sys0(GETPPID) == -FILTER_ERRNO ? 0 : 1);
        ok &= exited(wait_status(grandchild), 0);
        grandchild = sys0(FORK);
        if (grandchild == 0) {
            const char *argv[] = { self, "exec-check", 0 };
            sys3(EXECVE, self, argv, 0);
            leave(2);
        }
        ok &= exited(wait_status(grandchild), 0);
        leave(ok ? 0 : 1);
    }
    check("filter_allows_and_refuses_inherited", exited(wait_status(child), 0));
}

/// Run by execve: the filter and the flag survived it.
static int exec_check(void) {
    return sys0(GETPPID) == -FILTER_ERRNO && sys2(PRCTL, PR_GET_SECCOMP, 0) == 2 &&
           sys5(PRCTL, PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) == 1 ? 0 : 3;
}

static void killed(void) {
    i64 child = sys0(FORK);
    if (child == 0) {
        sys5(PRCTL, PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        install(policy, sizeof policy / sizeof *policy);
        sys2(KILL, 0x7fffffff, 0);
        leave(0);
    }
    check("filter_kill_process_sigsys", killed_by(wait_status(child), SIGSYS));
    child = sys0(FORK);
    if (child == 0) {
        struct sock_filter kill_getpid[] = {
            STMT(LD_W_ABS, 0), JUMP(JEQ_K, GETPID, 0, 1), STMT(RET_K, RET_KILL_THREAD), STMT(RET_K, RET_ALLOW),
        };
        sys5(PRCTL, PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        install(kill_getpid, 4);
        sys0(GETPID);
        leave(0);
    }
    check("filter_kill_thread_sigsys", killed_by(wait_status(child), SIGSYS));
    // A kill inherited by a grandchild through fork.
    child = sys0(FORK);
    if (child == 0) {
        sys5(PRCTL, PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        install(policy, sizeof policy / sizeof *policy);
        i64 grandchild = sys0(FORK);
        if (grandchild == 0) {
            sys2(KILL, 0x7fffffff, 0);
            leave(0);
        }
        leave(killed_by(wait_status(grandchild), SIGSYS) ? 0 : 1);
    }
    check("filter_kill_inherited_by_fork", exited(wait_status(child), 0));
    // The same through clone(2) as a C library's fork() calls it: escaping
    // the filter there would bypass it entirely.
    child = sys0(FORK);
    if (child == 0) {
        sys5(PRCTL, PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        install(policy, sizeof policy / sizeof *policy);
        int tid = 0;
        i64 grandchild = sys5(CLONE, CLONE_CHILD_SETTID | CLONE_CHILD_CLEARTID | SIGCHLD, 0, 0, &tid, 0);
        if (grandchild == 0) {
            int ok = sys0(GETPPID) == -FILTER_ERRNO && sys2(PRCTL, PR_GET_SECCOMP, 0) == 2 &&
                     sys5(PRCTL, PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) == 1;
            leave(ok ? 0 : 1);
        }
        int ok = grandchild > 0 && exited(wait_status(grandchild), 0);
        grandchild = sys5(CLONE, CLONE_PARENT_SETTID | SIGCHLD, 0, &tid, 0, 0);
        if (grandchild == 0) {
            sys2(KILL, 0x7fffffff, 0);
            leave(0);
        }
        ok &= grandchild > 0 && tid == grandchild && killed_by(wait_status(grandchild), SIGSYS);
        leave(ok ? 0 : 1);
    }
    check("filter_inherited_by_clone", exited(wait_status(child), 0));
    // The 32-bit entry is seen with its own arch, which the policy kills.
    child = sys0(FORK);
    if (child == 0) {
        sys5(PRCTL, PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        install(policy, sizeof policy / sizeof *policy);
        i64 r = 20;
        __asm__ volatile("int $0x80" : "+a"(r) : : "memory");
        leave(0);
    }
    check("filter_kills_other_arch_int80", killed_by(wait_status(child), SIGSYS));
    // The prctl(2) spelling of the same install, and errno 0.
    child = sys0(FORK);
    if (child == 0) {
        struct sock_filter zero[] = {
            STMT(LD_W_ABS, 0), JUMP(JEQ_K, GETPID, 0, 1), STMT(RET_K, RET_ERRNO | 0), STMT(RET_K, RET_ALLOW),
        };
        struct sock_fprog p = { 4, zero };
        sys5(PRCTL, PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        int ok = sys5(PRCTL, PR_SET_SECCOMP, 2, &p, 0, 0) == 0 && sys0(GETPID) == 0;
        leave(ok ? 0 : 1);
    }
    check("prctl_filter_errno_zero_skips_call", exited(wait_status(child), 0));
}

static void strict(void) {
    int p[2];
    char c = 0;
    sys1(PIPE, p);
    i64 child = sys0(FORK);
    if (child == 0) {
        sys1(CLOSE, p[0]);
        if (sys3(SECCOMP, SET_MODE_STRICT, 0, 0) != 0) sys1(EXIT, 1);
        sys3(WRITE, p[1], "w", 1);    // allowed
        sys0(GETPID);                 // not allowed: SIGKILL
        sys1(EXIT, 0);
    }
    sys1(CLOSE, p[1]);
    int wrote = sys3(READ, p[0], &c, 1) == 1 && c == 'w';
    sys1(CLOSE, p[0]);
    check("strict_write_allowed_getpid_killed", wrote && killed_by(wait_status(child), SIGKILL));
    child = sys0(FORK);
    if (child == 0) {
        if (sys5(PRCTL, PR_SET_SECCOMP, 1, 0, 0, 0) != 0) sys1(EXIT, 1);
        sys1(EXIT, 7);                // exit (not exit_group) is allowed
    }
    check("strict_exit_allowed", exited(wait_status(child), 7));
    child = sys0(FORK);
    if (child == 0) {
        if (sys3(SECCOMP, SET_MODE_STRICT, 0, 0) != 0) sys1(EXIT, 1);
        leave(0);                     // exit_group is not
    }
    check("strict_exit_group_killed", killed_by(wait_status(child), SIGKILL));
}

static u64 now_ns(void) {
    u64 ts[2];
    sys2(CLOCK_GETTIME, 1, ts);
    return ts[0] * 1000000000UL + ts[1];
}

/// Picoseconds per getpid: the best of five runs of `n` calls, `n` doubled
/// from 1000 until one run lasts 20 ms (emulated CPUs are slow).
static u64 time_getpid(void) {
    u64 n = 1000, best = ~0UL;
    for (;;) {
        u64 t0 = now_ns();
        for (u64 i = 0; i < n; i++) sys0(GETPID);
        if (now_ns() - t0 >= 20000000UL || n >= (1UL << 24)) break;
        n *= 2;
    }
    for (int r = 0; r < 5; r++) {
        u64 t0 = now_ns();
        for (u64 i = 0; i < n; i++) sys0(GETPID);
        u64 ps = (now_ns() - t0) * 1000 / n;
        if (ps < best) best = ps;
    }
    return best;
}

static void report(const char *name, u64 ps) {
    print("SCK info ");
    print(name);
    print(" ps_per_call=");
    number(ps);
    print("\n");
}

/// Timing, in a child so the filters go away with it.
static void timing(void) {
    report("getpid_no_filter", time_getpid());
    int p[2];
    u64 ps[2] = { 0, 0 };
    sys1(PIPE, p);
    i64 child = sys0(FORK);
    if (child == 0) {
        sys5(PRCTL, PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        install(allow_all, 1);
        ps[0] = time_getpid();
        install(policy, sizeof policy / sizeof *policy);
        ps[1] = time_getpid();
        sys3(WRITE, p[1], ps, sizeof ps);
        leave(0);
    }
    int ok = sys3(READ, p[0], ps, sizeof ps) == sizeof ps;
    sys1(CLOSE, p[0]);
    sys1(CLOSE, p[1]);
    ok &= exited(wait_status(child), 0);
    report("getpid_allow_filter_1insn", ps[0]);
    report("getpid_two_filters_10insn", ps[1]);
    check("timing_child", ok && ps[0] > 0 && ps[1] > 0);
}

int run(u64 *sp) {
    int argc = (int)sp[0];
    char **argv = (char **)(sp + 1);
    self = argv[0];
    if (argc > 1 && argv[1][0] == 'e') return exec_check();
    flags();
    validation();
    allowed_and_refused();
    killed();
    strict();
    timing();
    print("SCK done total=");
    number(total);
    print(" failed=");
    number(failed);
    print("\n");
    return failed != 0;
}

__asm__(".text\n.global _start\n_start:\n"
        " xor %ebp, %ebp\n mov %rsp, %rdi\n and $-16, %rsp\n"
        " call run\n mov %eax, %edi\n mov $231, %eax\n syscall\n");

/* RunuX test user program. Built by build.rs into a static ELF64 executable,
 * embedded in the kernel and run in ring 3. rdi selects the behaviour and rsi
 * carries one argument. Results go back to the kernel with SYS_REPORT. */
typedef unsigned long u64;

enum { SYS_GETPID = 1, SYS_TICKS, SYS_EXIT, SYS_WRITE, SYS_YIELD, SYS_REPORT, SYS_INFO,
       SYS_FORK, SYS_WAIT, SYS_SIGACTION, SYS_KILL, SYS_SIGRETURN };
enum { SIGKILL = 9, SIGA = 10, SIGB = 12 };

/* Keep in step with `mode` in src/process.rs. */
enum {
    HELLO, SYSCALLS, BAD_RETURN, POINTERS, PEEK, POKE, NULL_READ, WRITE_TEXT,
    EXEC_DATA, CLI, PORT_OUT, DIVIDE, UNDEFINED, BREAKPOINT, SOFT_IRQ,
    STACK_OVERFLOW, SPIN, FORK_COW, FORK_MANY, SIG_SELF, SIG_ASYNC, SIG_KILL,
    SIG_DEFAULT, SIG_FORGE_RIP, SIG_FORGE_FLAGS,
    SYSCALL_INSN
};

static inline u64 syscall2(u64 nr, u64 a, u64 b)
{
    u64 ret;
    __asm__ volatile("int $0x80" : "=a"(ret) : "a"(nr), "D"(a), "S"(b) : "memory");
    return ret;
}

static void report(u64 v) { syscall2(SYS_REPORT, v, 0); }

/* A system call made while rsp holds `sp`; the old rsp is restored after. */
static u64 syscall_with_rsp(u64 nr, u64 sp)
{
    u64 ret;
    __asm__ volatile("mov %%rsp, %%rbx\n\t"
                     "mov %[sp], %%rsp\n\t"
                     "int $0x80\n\t"
                     "mov %%rbx, %%rsp"
                     : "=a"(ret) : "a"(nr), [sp] "r"(sp) : "rbx", "memory");
    return ret;
}

static volatile u64 zeroed[1024];              /* .bss: memsz > filesz */
static volatile u64 initialised = 0x1234abcd;  /* .data */
static unsigned char code_in_data[16] = { 0xC3 };
static const char greeting[] = "hello from ring 3\n";
extern char _end[];
void _start(u64 mode, u64 arg);

/* Hold known values in six registers across a long loop with the direction
 * flag set; preemption must preserve both. Returns non-zero on corruption. */
static u64 spin_round(u64 seed)
{
    u64 bad;
    __asm__ volatile(
        "mov %[s], %%r8\n\t"   "lea 1(%[s]), %%r9\n\t"  "lea 2(%[s]), %%r10\n\t"
        "lea 3(%[s]), %%r11\n\t" "lea 4(%[s]), %%r12\n\t" "lea 5(%[s]), %%r13\n\t"
        "std\n\t"
        "mov $200000, %%ecx\n"
        "1: dec %%ecx\n\t" "jnz 1b\n\t"
        "pushfq\n\t" "pop %[bad]\n\t" "cld\n\t"
        "not %[bad]\n\t" "and $0x400, %[bad]\n\t"   /* DF must still be set */
        "xor %[s], %%r8\n\t" "or %%r8, %[bad]\n\t"
        "sub %[s], %%r9\n\t"  "xor $1, %%r9\n\t"  "or %%r9, %[bad]\n\t"
        "sub %[s], %%r10\n\t" "xor $2, %%r10\n\t" "or %%r10, %[bad]\n\t"
        "sub %[s], %%r11\n\t" "xor $3, %%r11\n\t" "or %%r11, %[bad]\n\t"
        "sub %[s], %%r12\n\t" "xor $4, %%r12\n\t" "or %%r12, %[bad]\n\t"
        "sub %[s], %%r13\n\t" "xor $5, %%r13\n\t" "or %%r13, %[bad]"
        : [bad] "=&r"(bad) : [s] "r"(seed)
        : "rcx", "r8", "r9", "r10", "r11", "r12", "r13", "cc");
    return bad;
}

static u64 syscall3(u64 nr, u64 a, u64 b, u64 c)
{
    u64 ret;
    __asm__ volatile("int $0x80" : "=a"(ret) : "a"(nr), "D"(a), "S"(b), "d"(c) : "memory");
    return ret;
}

__attribute__((noreturn)) static void quit(u64 code)
{
    syscall2(SYS_EXIT, code, 0);
    for (;;)
        __asm__ volatile("ud2");
}

/* A handler returns here; rsp then points at the saved context. */
void sig_restorer(void);
__asm__(".pushsection .text\n"
        "sig_restorer:\n\t"
        "mov $12, %eax\n\t" /* SYS_SIGRETURN */
        "int $0x80\n\t"
        "ud2\n"
        ".popsection");

static u64 sig_action(u64 sig, void (*handler)(u64))
{
    return syscall3(SYS_SIGACTION, sig, (u64)handler, (u64)sig_restorer);
}

static volatile u64 hits, last_sig, depth, max_depth;

/* Clobbers registers the interrupted code holds values in. */
static void on_signal(u64 sig)
{
    hits++;
    last_sig = sig;
    __asm__ volatile("xor %%r12d, %%r12d\n\txor %%r13d, %%r13d\n\t"
                     "pxor %%xmm0, %%xmm0" : : : "r12", "r13");
}

/* Signals itself once from inside the handler. */
static void on_nested(u64 sig)
{
    if (++depth > max_depth)
        max_depth = depth;
    if (++hits == 1)
        syscall2(SYS_KILL, syscall2(SYS_GETPID, 0, 0), sig);
    depth--;
}

static volatile u64 forked;

/* Forks inside the handler, so parent and child each return from it. */
static void on_fork(u64 sig)
{
    (void)sig;
    forked = syscall2(SYS_FORK, 0, 0);
    __asm__ volatile("pxor %%xmm0, %%xmm0" : : );
}

/* kill(pid, sig) with known values in r12, r13 and xmm0; true if they survive. */
static u64 kill_keeping_registers(u64 pid, u64 sig)
{
    u64 ret, a, b, c;
    __asm__ volatile("mov $0x1111, %%r12\n\t"
                     "mov $0x2222, %%r13\n\t"
                     "mov $0x3333, %%ebx\n\t"
                     "movq %%rbx, %%xmm0\n\t"
                     "int $0x80\n\t"
                     "mov %%r12, %[a]\n\t"
                     "mov %%r13, %[b]\n\t"
                     "movq %%xmm0, %[c]"
                     : "=a"(ret), [a] "=r"(a), [b] "=r"(b), [c] "=r"(c)
                     : "a"((u64)SYS_KILL), "D"(pid), "S"(sig)
                     : "rbx", "r12", "r13", "memory");
    return ret == 0 && a == 0x1111 && b == 0x2222 && c == 0x3333;
}

static volatile u64 flag;
static void set_flag(u64 sig) { flag = sig; }

/* sigreturn with a hand-made frame resuming at `rip` with `rflags`. */
__attribute__((noreturn)) static void forge(u64 rip, u64 rflags)
{
    static volatile u64 frame[18], stack[64];
    frame[15] = rip;
    frame[16] = rflags;
    frame[17] = (u64)&stack[60];
    syscall_with_rsp(SYS_SIGRETURN, (u64)frame);
    quit(99);
}

/* Entered through a forged frame; `cli` must still fault. */
__attribute__((noreturn)) static void forged_target(void)
{
    __asm__ volatile("cli");
    quit(98);
}

static volatile u64 shared = 1;

static void fork_cow(u64 me)
{
    u64 child = syscall2(SYS_FORK, 0, 0);
    if (child == 0) {
        syscall2(SYS_YIELD, 0, 0);            /* let the parent write first */
        u64 ok = shared == 1;                 /* fork-time value */
        ok &= syscall2(SYS_GETPID, 0, 0) != me;
        shared = 2;                           /* copy-on-write fault */
        ok &= shared == 2;
        syscall2(SYS_INFO, (u64)&shared, 0);  /* kernel write */
        ok &= shared == syscall2(SYS_GETPID, 0, 0);
        quit(ok ? 7 : 8);
    }
    shared = 5;
    report(child);
    report(syscall2(SYS_WAIT, child, 0));     /* 7 */
    report(shared);                           /* 5 */
    report(syscall2(SYS_WAIT, child, 0));     /* already reaped */

    /* The child writes nothing: the parent's write still must not reach it,
     * and once the child is gone the parent reuses its frame. */
    child = syscall2(SYS_FORK, 0, 0);
    if (child == 0)
        quit(shared);
    report(syscall2(SYS_WAIT, child, 0));     /* 5 */
    shared = 6;
    /* A kernel write into a page that is still shared. */
    child = syscall2(SYS_FORK, 0, 0);
    if (child == 0) {
        syscall2(SYS_YIELD, 0, 0);
        quit(shared);
    }
    syscall2(SYS_INFO, (u64)&shared, 0);
    report(shared == me);
    report(syscall2(SYS_WAIT, child, 0));     /* 6 */
}

/* Sequential forks, then as many live children as the task table allows. */
static void fork_many(void)
{
    u64 sum = 0, kids[8], n = 0;
    for (u64 i = 1; i <= 20; i++) {
        u64 child = syscall2(SYS_FORK, 0, 0);
        if (child == 0) {
            shared = i;
            quit(shared);
        }
        sum += syscall2(SYS_WAIT, child, 0);
    }
    report(sum);    /* 210 */
    report(shared); /* 1 */
    while (n < 8) {
        u64 child = syscall2(SYS_FORK, 0, 0);
        if (child == 0)
            quit(n);
        if ((long)child < 0) {
            report(child);
            break;
        }
        kids[n++] = child;
    }
    sum = 0;
    for (u64 i = 0; i < n; i++)
        sum += syscall2(SYS_WAIT, kids[i], 0) == i;
    report(n > 0 && sum == n);
}

__attribute__((noreturn)) static void run(u64 mode, u64 arg)
{
    volatile u64 *target = (volatile u64 *)arg;
    u64 code = 0;

    switch (mode) {
    case HELLO: {
        u64 cs, ss, sum = 0;
        __asm__ volatile("mov %%cs, %0" : "=r"(cs));
        __asm__ volatile("mov %%ss, %0" : "=r"(ss));
        for (int i = 0; i < 1024; i++)
            sum |= zeroed[i];
        zeroed[1023] = 7;
        report(cs);
        report(ss);
        report(sum);
        report(initialised);
        report(syscall2(SYS_WRITE, (u64)greeting, sizeof(greeting) - 1));
        code = 42;
        break;
    }
    case SYSCALLS:
        report(syscall2(SYS_GETPID, 0, 0));
        report(syscall2(SYS_TICKS, 0, 0));
        report(syscall2(99, 0, 0));
        report(syscall_with_rsp(SYS_GETPID, 0));
        report(syscall_with_rsp(SYS_GETPID, arg)); /* a kernel address */
        syscall2(SYS_YIELD, 0, 0);
        report(syscall2(SYS_GETPID, 0, 0));
        break;
    case BAD_RETURN:
        syscall_with_rsp(SYS_GETPID, 0x800000000000UL); /* not resumed */
        break;
    case POINTERS: {
        static volatile u64 out;
        u64 last_page_end = ((u64)_end + 4095) & ~4095UL;
        report(syscall2(SYS_WRITE, arg, 8));                       /* kernel */
        report(syscall2(SYS_WRITE, 0xFFFFFFFFFFFFFFF0UL, 0x20));   /* wraps */
        report(syscall2(SYS_WRITE, (u64)greeting, ~0UL));          /* wraps */
        report(syscall2(SYS_WRITE, last_page_end - 4, 8));         /* 2nd page unmapped */
        report(syscall2(SYS_INFO, arg, 0));                        /* kernel */
        report(syscall2(SYS_INFO, (u64)greeting, 0));              /* read-only */
        report(syscall2(SYS_INFO, (u64)&out, 0));                  /* accepted */
        report(out);
        report(syscall2(SYS_WRITE, last_page_end - 8, 8));         /* accepted */
        break;
    }
    case PEEK:
        report(*target);
        break;
    case POKE:
        *target = 0;
        break;
    case NULL_READ:
        report(*(volatile u64 *)0);
        break;
    case WRITE_TEXT:
        *(volatile unsigned char *)(u64)&_start = 0xC3;
        break;
    case EXEC_DATA:
        ((void (*)(void))(u64)code_in_data)();
        break;
    case CLI:
        __asm__ volatile("cli");
        break;
    case PORT_OUT: /* would end the QEMU run if ring 3 could reach the port */
        __asm__ volatile("outb %%al, %%dx" : : "a"(0x11), "d"(0xf4));
        break;
    case DIVIDE:
        __asm__ volatile("xor %%edx, %%edx\n\tmov $1, %%eax\n\txor %%ecx, %%ecx\n\tdiv %%ecx"
                         : : : "rax", "rcx", "rdx");
        break;
    case UNDEFINED:
        __asm__ volatile("ud2");
        break;
    case BREAKPOINT:
        __asm__ volatile("int3");
        break;
    case SOFT_IRQ: /* a hardware vector: its gate has DPL 0 */
        __asm__ volatile("int $32");
        break;
    case STACK_OVERFLOW: {
        volatile unsigned char probe = 0;
        for (volatile unsigned char *p = &probe;; p -= 256)
            *p = 1;
    }
    case SPIN: {
        u64 start = syscall2(SYS_TICKS, 0, 0), bad = 0, rounds = 0;
        do {
            bad |= spin_round(arg + rounds);
            rounds++;
        } while (syscall2(SYS_TICKS, 0, 0) < start + 12);
        report(bad);
        report(rounds);
        code = arg;
        break;
    }
    case FORK_COW:
        fork_cow(syscall2(SYS_GETPID, 0, 0));
        break;
    case FORK_MANY:
        fork_many();
        break;
    case SIG_SELF: {
        u64 me = syscall2(SYS_GETPID, 0, 0);
        report(sig_action(SIGA, on_signal));
        report(kill_keeping_registers(me, SIGA));
        report(hits);
        report(last_sig);
        sig_action(SIGB, on_nested);
        hits = 0;
        syscall2(SYS_KILL, me, SIGB);
        report(hits);      /* 2: the second delivery came after the first */
        report(max_depth); /* 1 */
        report(sig_action(32, on_signal));
        report(syscall2(SYS_KILL, me, 0));
        report(syscall2(SYS_KILL, 7777, SIGA));
        /* The child of a fork made in a handler gets the interrupted FPU
         * state back too. */
        sig_action(SIGA, on_fork);
        u64 ok = kill_keeping_registers(me, SIGA);
        if (forked == 0)
            quit(ok ? 7 : 8);
        report(syscall2(SYS_WAIT, forked, 0)); /* 7 */
        report(ok);
        break;
    }
    case SIG_ASYNC: {
        sig_action(SIGA, set_flag);
        u64 child = syscall2(SYS_FORK, 0, 0);
        if (child == 0) {
            while (!flag) /* no system calls: delivery needs the timer */
                ;
            quit(flag);
        }
        report(syscall2(SYS_KILL, child, SIGA));
        report(syscall2(SYS_WAIT, child, 0)); /* SIGA */
        report(flag);                         /* 0: only the target ran it */
        break;
    }
    case SIG_KILL: {
        sig_action(SIGKILL, on_signal);
        u64 child = syscall2(SYS_FORK, 0, 0);
        if (child == 0)
            for (;;)
                ;
        report(syscall2(SYS_KILL, child, SIGKILL));
        report(syscall2(SYS_WAIT, child, 0));
        syscall2(SYS_KILL, syscall2(SYS_GETPID, 0, 0), SIGKILL);
        report(hits); /* not reached */
        break;
    }
    case SIG_DEFAULT:
        syscall2(SYS_KILL, syscall2(SYS_GETPID, 0, 0), SIGB);
        code = 1; /* not reached */
        break;
    case SIG_FORGE_RIP:
        forge(arg, 0x202);
    case SIG_FORGE_FLAGS:
        forge((u64)forged_target, 0x3000); /* IOPL 3, interrupts off */
    case SYSCALL_INSN: /* the Linux entry is not for this interface */
        __asm__ volatile("syscall" : : "a"((u64)SYS_GETPID) : "rcx", "r11", "memory");
        code = 1; /* not reached */
        break;
    }
    quit(code);
}

__attribute__((noreturn, section(".text.start"))) void _start(u64 mode, u64 arg)
{
    run(mode, arg);
}

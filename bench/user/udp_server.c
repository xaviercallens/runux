// A small request server, one static binary for Linux and RunuX. One datagram
// is one request; the reply is what the kernel did. Requests:
//   ping | file TEXT | pipe TEXT | fork N | badsyscall | bench N | quit
// On Linux it configures eth0 as 10.0.2.15 itself (RunuX has that address
// built in and refuses the ioctls).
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
#define sys(n, a, b, c) sys6(n, (i64)(a), (i64)(b), (i64)(c), 0, 0, 0)
enum { READ = 0, WRITE = 1, OPEN = 2, CLOSE = 3, IOCTL = 16, PIPE = 22, GETPPID = 110, SOCKET = 41,
       SENDTO = 44, RECVFROM = 45, BIND = 49, FORK = 57, WAIT4 = 61, CLOCK_GETTIME = 228, EXIT_GROUP = 231 };

struct sockaddr_in { unsigned short family, port; unsigned char addr[4], zero[8]; };
struct ifreq { char name[16]; union { struct sockaddr_in addr; short flags; char pad[24]; } u; };

static int put(char *out, int at, const char *s) {
    while (*s) out[at++] = *s++;
    return at;
}
static int put_number(char *out, int at, u64 v) {
    char d[24];
    int n = 0;
    do d[n++] = '0' + v % 10; while (v /= 10);
    while (n) out[at++] = d[--n];
    return at;
}
static int starts(const char *s, int n, const char *prefix) {
    int i = 0;
    for (; prefix[i]; i++)
        if (i >= n || s[i] != prefix[i]) return 0;
    return i;
}
static u64 number(const char *s, int n) {
    u64 v = 0;
    for (int i = 0; i < n && s[i] >= '0' && s[i] <= '9'; i++) v = v * 10 + (s[i] - '0');
    return v;
}
static u64 now_ns(void) {
    struct { i64 sec, nsec; } t;
    sys(CLOCK_GETTIME, 1, &t, 0);
    return (u64)t.sec * 1000000000UL + (u64)t.nsec;
}

static void configure(int sock) {
    struct ifreq r = {.name = "eth0"};
    r.u.addr = (struct sockaddr_in){2, 0, {10, 0, 2, 15}, {0}};
    sys(IOCTL, sock, 0x8916, &r);  // SIOCSIFADDR
    r.u.addr = (struct sockaddr_in){2, 0, {255, 255, 255, 0}, {0}};
    sys(IOCTL, sock, 0x891c, &r);  // SIOCSIFNETMASK
    r.u.flags = 1;                 // IFF_UP
    sys(IOCTL, sock, 0x8914, &r);  // SIOCSIFFLAGS
}

// Returns the reply length.
static int handle(const char *q, int n, char *out) {
    char back[512];
    int k;
    if (starts(q, n, "ping")) return put(out, 0, "pong");
    if ((k = starts(q, n, "file "))) {
        i64 fd = sys(OPEN, "/tmp/srv_file", 0100 | 01000 | 2, 0600);
        i64 wrote = sys(WRITE, fd, q + k, n - k);
        sys(8 /* lseek */, fd, 0, 0);
        i64 got = sys(READ, fd, back, sizeof back);
        sys(CLOSE, fd, 0, 0);
        int at = put_number(out, put(out, 0, "file "), wrote);
        at = put(out, at, " ");
        for (i64 i = 0; i < got && at < 500; i++) out[at++] = back[i];
        return at;
    }
    if ((k = starts(q, n, "pipe "))) {
        int p[2];
        if (sys(PIPE, p, 0, 0)) return put(out, 0, "pipe error");
        sys(WRITE, p[1], q + k, n - k);
        i64 got = sys(READ, p[0], back, sizeof back);
        sys(CLOSE, p[0], 0, 0);
        sys(CLOSE, p[1], 0, 0);
        int at = put(out, 0, "pipe ");
        for (i64 i = 0; i < got && at < 500; i++) out[at++] = back[i];
        return at;
    }
    if ((k = starts(q, n, "fork "))) {
        i64 child = sys(FORK, 0, 0, 0);
        if (child == 0) sys(EXIT_GROUP, number(q + k, n - k), 0, 0);
        int status = -1;
        sys6(WAIT4, child, (i64)&status, 0, 0, 0, 0);
        return put_number(out, put(out, 0, "status "), (u64)status >> 8);
    }
    if (starts(q, n, "badsyscall")) return put_number(out, put(out, 0, "errno "), -sys(500, 0, 0, 0));
    if ((k = starts(q, n, "bench "))) {
        u64 count = number(q + k, n - k);
        if (count == 0 || count > 1000000) return put(out, 0, "bad count");
        u64 start = now_ns();
        for (u64 i = 0; i < count; i++) sys(GETPPID, 0, 0, 0);
        return put_number(out, put(out, 0, "ns "), (now_ns() - start) / count);
    }
    return put(out, 0, "unknown");
}

static void print(const char *s) {
    int n = 0;
    while (s[n]) n++;
    sys(WRITE, 1, s, n);
}

int run(void) {
    i64 sock = sys(SOCKET, 2, 2, 0);
    if (sock < 0) return 1;
    configure(sock);
    struct sockaddr_in me = {2, (unsigned short)(7777 >> 8 | (7777 & 0xff) << 8), {0}, {0}};
    if (sys(BIND, sock, &me, sizeof me)) return 2;
    print("SRV ready\n");
    for (;;) {
        char q[512], out[600];
        struct sockaddr_in from;
        unsigned int len = sizeof from;
        i64 n = sys6(RECVFROM, sock, (i64)q, sizeof q, 0, (i64)&from, (i64)&len);
        if (n < 0) return 3;
        int quit = starts(q, n, "quit");
        int size = quit ? put(out, 0, "bye") : handle(q, n, out);
        sys6(SENDTO, sock, (i64)out, size, 0, (i64)&from, sizeof from);
        if (quit) break;
    }
    // As Linux init, exiting reboots: let the reply and the console drain.
    for (u64 end = now_ns() + 1000000000UL; now_ns() < end;) {}
    return 0;
}

__asm__(".text\n.global _start\n_start:\n"
        " xor %ebp, %ebp\n and $-16, %rsp\n"
        " call run\n mov %eax, %edi\n mov $231, %eax\n syscall\n");

#!/usr/bin/env python3
"""Send the same requests to the two servers at once and compare the replies.

Usage: dual_client.py RUNUX_PORT LINUX_PORT
Exit 0 only if every functional reply is identical and as expected. The round
trip time is mostly the QEMU network path; the `bench` reply is measured inside
each guest and is the kernel comparison.
"""

import socket
import statistics
import sys
import time
from concurrent.futures import ThreadPoolExecutor

EXPECTED = [
    ("ping", "pong"),
    ("file hello kernel", "file 12 hello kernel"),
    ("pipe through a pipe", "pipe through a pipe"),
    ("fork 7", "status 7"),
    ("badsyscall", "errno 38"),
    ("nonsense", "unknown"),
]


def ask(sock: socket.socket, port: int, text: str) -> str:
    sock.sendto(text.encode(), ("127.0.0.1", port))
    return sock.recv(2048).decode(errors="replace")


def connect(port: int) -> socket.socket:
    """Wait until the server answers: the guest may still be booting."""
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.settimeout(1.0)
    for _ in range(90):
        try:
            if ask(sock, port, "ping") == "pong":
                time.sleep(0.5)
                sock.setblocking(False)
                try:  # drop late replies to earlier pings
                    while True:
                        sock.recv(2048)
                except BlockingIOError:
                    pass
                sock.settimeout(10.0)
                return sock
        except (TimeoutError, ConnectionError):
            pass
    sys.exit(f"no server on port {port}")


def session(port: int) -> tuple[list[str], float, float]:
    sock = connect(port)
    replies = [ask(sock, port, q) for q, _ in EXPECTED]
    times = []
    for _ in range(1000):
        start = time.perf_counter()
        ask(sock, port, "ping")
        times.append(time.perf_counter() - start)
    bench = [int(ask(sock, port, "bench 200000").split()[1]) for _ in range(5)]
    ask(sock, port, "quit")
    return replies, statistics.median(times) * 1e6, statistics.median(bench)


def main() -> int:
    ports = [int(p) for p in sys.argv[1:3]]
    with ThreadPoolExecutor(2) as pool:
        (r, r_rtt, r_ns), (l, l_rtt, l_ns) = pool.map(session, ports)
    same = 0
    for (request, want), a, b in zip(EXPECTED, r, l):
        ok = a == b == want
        same += ok
        print(f"{'ok ' if ok else 'BAD'} {request!r}: RunuX {a!r} Linux {b!r}")
    print(f"functional: {same}/{len(EXPECTED)} identical and correct")
    print(f"round trip median us (1000 pings): RunuX {r_rtt:.0f}, Linux {l_rtt:.0f}")
    print(f"getppid ns in guest (median of 5x200000): RunuX {r_ns}, Linux {l_ns}, ratio {r_ns / l_ns:.2f}")
    return 0 if same == len(EXPECTED) else 1


if __name__ == "__main__":
    sys.exit(main())

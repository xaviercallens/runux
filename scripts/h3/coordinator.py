#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Step H3 (docs/CHANTIER_RUNUX_HPC.md): host-side coordinator of a parameter
sweep of the Robertson problem over UDP workers (scripts/h3/sweep_worker.rs).

Each worker has at most one request outstanding. A request without an answer
after --timeout seconds is sent again (to the same worker), at most --retries
times. Replies are matched by point id; a duplicate reply (the answer to a
retried request whose first reply was only late) must equal the first one.

Losses can be injected to test the retry path: --drop-requests K does not send
the first transmission of every K-th point, --drop-replies K throws away the
first reply to every K-th point. They are counted separately from real
losses (retries beyond the injected ones).

  coordinator.py sweep HOST:PORT [HOST:PORT ...] --out RESULTS.json
  coordinator.py local WORKER_BINARY --out RESULTS.json   (Linux reference)
  coordinator.py compare A.json B.json
"""
import argparse
import itertools
import json
import selectors
import socket
import struct
import subprocess
import sys
import time


def grid(count: int) -> list[tuple[float, float, float]]:
    """The sweep points: rate constants around Robertson's (0.04, 3e7, 1e4)."""
    k1 = [0.01, 0.015, 0.02, 0.03, 0.04, 0.06, 0.08, 0.1]
    k2 = [1e7, 2e7, 3e7, 6e7]
    k3 = [2.5e3, 3.5e3, 5e3, 7e3, 1e4, 1.4e4, 2e4, 2.8e4]
    points = list(itertools.product(k1, k2, k3))
    if not 1 <= count <= len(points):
        raise SystemExit(f"--points must be between 1 and {len(points)}")
    return points[:count]


def hexf(value: float) -> str:
    return "%016x" % struct.unpack("<Q", struct.pack("<d", value))[0]


def request(pid: int, point: tuple[float, float, float]) -> bytes:
    return ("P %d %s %s %s" % (pid, *map(hexf, point))).encode()


def parse_reply(data: bytes) -> tuple[int, str] | None:
    """(point id, result text) of an `R` or `E` reply, else None."""
    words = data.decode(errors="replace").split(maxsplit=2)
    if len(words) == 3 and words[0] in ("R", "E") and words[1].isdigit():
        return int(words[1]), words[0] + " " + words[2]
    return None


def loadavg() -> str:
    with open("/proc/loadavg") as f:
        return " ".join(f.read().split()[:3])


def wait_ready(addrs: list[tuple[str, int]], limit: float) -> list[float]:
    """Send `H` to every worker every 0.25 s until each answers READY.
    Returns the seconds each took."""
    socks = [socket.socket(socket.AF_INET, socket.SOCK_DGRAM) for _ in addrs]
    start = time.monotonic()
    ready: list[float | None] = [None] * len(addrs)
    try:
        while None in ready:
            if time.monotonic() - start > limit:
                missing = [f"{h}:{p}" for (h, p), r in zip(addrs, ready) if r is None]
                raise SystemExit(f"workers not ready after {limit} s: {' '.join(missing)}")
            for i, (sock, addr) in enumerate(zip(socks, addrs)):
                if ready[i] is None:
                    sock.sendto(b"H", addr)
            deadline = time.monotonic() + 0.25
            while (left := deadline - time.monotonic()) > 0:
                sel = selectors.DefaultSelector()
                for i, sock in enumerate(socks):
                    if ready[i] is None:
                        sel.register(sock, selectors.EVENT_READ, i)
                events = sel.select(left)
                sel.close()
                for key, _ in events:
                    data, _ = key.fileobj.recvfrom(2048)
                    if data == b"READY" and ready[key.data] is None:
                        ready[key.data] = time.monotonic() - start
                if None not in ready:
                    break
    finally:
        for sock in socks:
            sock.close()
    return [r for r in ready if r is not None]


def sweep(args: argparse.Namespace) -> dict:
    addrs = []
    for spec in args.workers:
        host, port = spec.rsplit(":", 1)
        addrs.append((host, int(port)))
    points = grid(args.points)
    load_before = loadavg()
    ready = wait_ready(addrs, args.ready_timeout)

    socks = []
    sel = selectors.DefaultSelector()
    for i in range(len(addrs)):
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        sel.register(sock, selectors.EVENT_READ, i)
        socks.append(sock)

    todo = list(range(len(points)))
    todo.reverse()
    results: dict[int, str] = {}
    by_worker = [0] * len(addrs)
    # Per worker: (point id, deadline, transmissions) of the request in flight.
    busy: list[tuple[int, float, int] | None] = [None] * len(addrs)
    stats = {"transmissions": 0, "retries": 0, "injected_request_drops": 0,
             "injected_reply_drops": 0, "duplicates": 0, "stray": 0}
    dropped_reply = set()

    def transmit(w: int, pid: int, count: int) -> None:
        busy[w] = (pid, time.monotonic() + args.timeout, count + 1)
        if count == 0 and args.drop_requests and pid % args.drop_requests == 0:
            stats["injected_request_drops"] += 1
            return
        socks[w].sendto(request(pid, points[pid]), addrs[w])
        stats["transmissions"] += 1

    start = time.monotonic()
    while len(results) < len(points):
        for w in range(len(addrs)):
            if busy[w] is None and todo:
                transmit(w, todo.pop(), 0)
        now = time.monotonic()
        for w, flight in enumerate(busy):
            if flight is not None and now >= flight[1]:
                pid, _, count = flight
                if count > args.retries:
                    raise SystemExit(f"point {pid}: no answer from {addrs[w]} after {count} transmissions")
                stats["retries"] += 1
                transmit(w, pid, count)
        waits = [f[1] for f in busy if f is not None]
        timeout = max(0.0, min(waits) - time.monotonic()) if waits else 0.0
        for key, _ in sel.select(timeout):
            w = key.data
            data, _ = key.fileobj.recvfrom(2048)
            reply = parse_reply(data)
            if reply is None:
                stats["stray"] += 1
                continue
            pid, text = reply
            if pid >= len(points):
                stats["stray"] += 1
                continue
            if args.drop_replies and pid % args.drop_replies == 0 and pid not in dropped_reply:
                dropped_reply.add(pid)
                stats["injected_reply_drops"] += 1
                continue
            if pid in results:
                stats["duplicates"] += 1
                if results[pid] != text:
                    raise SystemExit(f"point {pid}: two different answers: {results[pid]!r} and {text!r}")
            else:
                results[pid] = text
                by_worker[w] += 1
            if busy[w] is not None and busy[w][0] == pid:
                busy[w] = None
    wall = time.monotonic() - start

    for w, addr in enumerate(addrs):
        for _ in range(20):
            socks[w].sendto(b"Q", addr)
            if sel.select(0.25) and socks[w].recvfrom(2048)[0] == b"BYE":
                break
    sel.close()
    for sock in socks:
        sock.close()
    real_losses = stats["retries"] - stats["injected_request_drops"] - stats["injected_reply_drops"]
    return {
        "workers": [f"{h}:{p}" for h, p in addrs],
        "points": len(points),
        "ready_seconds": ready,
        "sweep_seconds": wall,
        "points_per_worker": by_worker,
        "retries_beyond_injected": real_losses,
        "loadavg_before": load_before,
        "loadavg_after": loadavg(),
        **stats,
        "results": {str(k): v for k, v in sorted(results.items())},
    }


def local(args: argparse.Namespace) -> dict:
    points = grid(args.points)
    lines = b"\n".join(request(i, p) for i, p in enumerate(points)) + b"\nQ\n"
    start = time.monotonic()
    out = subprocess.run([args.binary, "local"], input=lines, capture_output=True, check=True).stdout
    wall = time.monotonic() - start
    results = {}
    for line in out.splitlines():
        reply = parse_reply(line)
        if reply is None:
            raise SystemExit(f"bad reference line: {line!r}")
        results[str(reply[0])] = reply[1]
    if len(results) != len(points):
        raise SystemExit(f"reference has {len(results)} results for {len(points)} points")
    return {"points": len(points), "sweep_seconds": wall, "loadavg_after": loadavg(),
            "results": results}


def compare(args: argparse.Namespace) -> int:
    a = json.load(open(args.a))["results"]
    b = json.load(open(args.b))["results"]
    errors = [k for k in a if a[k].startswith("E")] + [k for k in b if b[k].startswith("E")]
    if errors:
        print(f"FAIL: solver errors at points {sorted(set(errors), key=int)}")
        return 1
    if a.keys() != b.keys():
        print(f"FAIL: different point sets ({len(a)} and {len(b)})")
        return 1
    differ = [k for k in a if a[k] != b[k]]
    if differ:
        worst = 0.0
        for k in differ:
            for x, y in zip(a[k].split()[1:4], b[k].split()[1:4]):
                fx, fy = (struct.unpack(">d", bytes.fromhex(v))[0] for v in (x, y))
                worst = max(worst, abs(fx - fy))
        steps = sum(a[k].split()[4:] != b[k].split()[4:] for k in differ)
        print(f"FAIL: {len(differ)} of {len(a)} points differ (largest absolute difference {worst:.1e}, "
              f"{steps} with other step counts), first: {differ[0]}: {a[differ[0]]!r} vs {b[differ[0]]!r}")
        return 1
    print(f"identical: {len(a)} points, every f64 bit pattern and step count equal")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("sweep")
    s.add_argument("workers", nargs="+", help="HOST:PORT of each worker")
    s.add_argument("--points", type=int, default=256)
    s.add_argument("--timeout", type=float, default=1.0, help="seconds before a request is sent again")
    s.add_argument("--retries", type=int, default=8)
    s.add_argument("--ready-timeout", type=float, default=300.0)
    s.add_argument("--drop-requests", type=int, default=0)
    s.add_argument("--drop-replies", type=int, default=0)
    s.add_argument("--out", required=True)
    l = sub.add_parser("local")
    l.add_argument("binary")
    l.add_argument("--points", type=int, default=256)
    l.add_argument("--out", required=True)
    c = sub.add_parser("compare")
    c.add_argument("a")
    c.add_argument("b")
    args = parser.parse_args()
    if args.cmd == "compare":
        return compare(args)
    report = sweep(args) if args.cmd == "sweep" else local(args)
    with open(args.out, "w") as f:
        json.dump(report, f, indent=1)
    summary = {k: v for k, v in report.items() if k != "results"}
    print(json.dumps(summary))
    return 0


if __name__ == "__main__":
    sys.exit(main())

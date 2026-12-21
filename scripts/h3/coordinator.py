#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Step H3 (docs/CHANTIER_RUNUX_HPC.md): host-side coordinator of a parameter
sweep of the Robertson problem over UDP workers (scripts/h3/sweep_worker.rs).

Each worker has at most one request outstanding. A request without an answer
after --timeout seconds is sent again (to the same worker), at most --retries
times. Replies are matched by point id; a duplicate reply (the answer to a
retried request whose first reply was only late) must equal the first one.

Step H4: a worker whose request is still unanswered after --retries + 1
transmissions (so after (retries + 1) * timeout seconds of silence) is declared
dead. Its point goes back to the queue and the live workers take it; the sweep
fails only when no worker is left. A late reply from a worker declared dead is
still accepted (and checked against any other answer to the same point).

With --checkpoint FILE every result is appended to FILE (JSON lines, flushed
after each result, not fsynced: it survives a coordinator crash, not a host
crash). A coordinator started again with the same FILE checks that it
describes the same sweep, keeps its results and asks only for the others.

Faults for the H4 test: --kill-pid-file F --kill-after K sends SIGTERM to the
process whose id is in F (a QEMU -pidfile, checked to be a QEMU process) once
K results have arrived; --crash-after K makes the coordinator send SIGTERM to
itself once K new results are in the checkpoint.

Losses can be injected to test the retry path: --drop-requests K does not send
the first transmission of every K-th point, --drop-replies K throws away the
first reply to every K-th point. They are counted separately from real
losses (retries beyond the injected ones).

  coordinator.py sweep HOST:PORT [HOST:PORT ...] --out RESULTS.json [--checkpoint FILE]
  coordinator.py local WORKER_BINARY --out RESULTS.json   (Linux reference)
  coordinator.py compare A.json B.json
"""
import argparse
import hashlib
import itertools
import json
import os
import selectors
import signal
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


def sweep_digest(points: list[tuple[float, float, float]]) -> str:
    """Identifies a sweep: the SHA-256 of all its requests."""
    return hashlib.sha256(b"\n".join(request(i, p) for i, p in enumerate(points))).hexdigest()


def load_checkpoint(path: str, points: list[tuple[float, float, float]]) -> tuple[dict[int, str], float | None]:
    """Results already in the checkpoint at `path` and the wall-clock time the
    sweep first started; ({}, None) when there is no checkpoint. A last line
    cut short by a crash is dropped (and cut from the file)."""
    if not os.path.exists(path):
        return {}, None
    with open(path, "rb") as f:
        data = f.read()
    complete = data[:data.rfind(b"\n") + 1]
    if len(complete) != len(data):
        with open(path, "r+b") as f:
            f.truncate(len(complete))
    lines = complete.decode().splitlines()
    if not lines:
        return {}, None
    head = json.loads(lines[0])
    if head.get("sweep") != sweep_digest(points) or head.get("points") != len(points):
        raise SystemExit(f"checkpoint {path} is for another sweep")
    results: dict[int, str] = {}
    for line in lines[1:]:
        entry = json.loads(line)
        pid, text = int(entry["id"]), entry["result"]
        if not 0 <= pid < len(points):
            raise SystemExit(f"checkpoint {path}: point {pid} out of range")
        if results.get(pid, text) != text:
            raise SystemExit(f"checkpoint {path}: two different answers to point {pid}")
        results[pid] = text
    return results, float(head["started"])


def is_qemu(pid: int) -> bool:
    try:
        with open(f"/proc/{pid}/comm") as f:
            return f.read().startswith("qemu")
    except OSError:
        return False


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

    checkpoint = getattr(args, "checkpoint", None)
    results: dict[int, str] = {}
    first_started = None
    if checkpoint:
        results, first_started = load_checkpoint(checkpoint, points)
    resumed = len(results)
    todo = [pid for pid in range(len(points)) if pid not in results]
    todo.reverse()
    by_worker = [0] * len(addrs)
    # Per worker: (point id, deadline, transmissions) of the request in flight.
    busy: list[tuple[int, float, int] | None] = [None] * len(addrs)
    alive = [True] * len(addrs)
    stats = {"transmissions": 0, "retries": 0, "injected_request_drops": 0,
             "injected_reply_drops": 0, "duplicates": 0, "stray": 0, "reassigned": 0}
    dead: list[dict] = []
    killed: dict | None = None
    dropped_reply = set()
    kill_after = getattr(args, "kill_after", 0)
    crash_after = getattr(args, "crash_after", 0)
    if crash_after and not checkpoint:
        raise SystemExit("--crash-after needs --checkpoint")
    if kill_after and not getattr(args, "kill_pid_file", None):
        raise SystemExit("--kill-after needs --kill-pid-file")

    start = time.monotonic()
    log = None
    if checkpoint:
        if first_started is None:
            first_started = time.time()
            with open(checkpoint, "w") as f:
                f.write(json.dumps({"sweep": sweep_digest(points), "points": len(points),
                                    "started": first_started}) + "\n")
        log = open(checkpoint, "a")

    def transmit(w: int, pid: int, count: int) -> None:
        busy[w] = (pid, time.monotonic() + args.timeout, count + 1)
        if count == 0 and args.drop_requests and pid % args.drop_requests == 0:
            stats["injected_request_drops"] += 1
            return
        try:
            socks[w].sendto(request(pid, points[pid]), addrs[w])
        except OSError:
            pass  # counted as a transmission: the timeout handles it like a loss
        stats["transmissions"] += 1

    def record(w: int, pid: int, text: str) -> None:
        nonlocal killed
        results[pid] = text
        by_worker[w] += 1
        new = len(results) - resumed
        if log is not None:
            log.write(json.dumps({"id": pid, "result": text}) + "\n")
            log.flush()
            if crash_after and new >= crash_after:
                # A crash: no clean-up, no report, no `Q` to the workers.
                os.kill(os.getpid(), signal.SIGTERM)
        if kill_after and killed is None and new >= kill_after:
            with open(args.kill_pid_file) as f:
                victim = int(f.read().split()[0])
            if not is_qemu(victim):
                raise SystemExit(f"--kill-pid-file names process {victim}, which is not QEMU")
            os.kill(victim, signal.SIGTERM)
            killed = {"pid": victim, "after_results": new, "at_seconds": time.monotonic() - start}

    while len(results) < len(points):
        for w in range(len(addrs)):
            if alive[w] and busy[w] is None and todo:
                transmit(w, todo.pop(), 0)
        now = time.monotonic()
        for w, flight in enumerate(busy):
            if flight is not None and now >= flight[1]:
                pid, _, count = flight
                if count > args.retries:
                    # Dead: give its point to the others.
                    alive[w] = False
                    busy[w] = None
                    dead.append({"worker": f"{addrs[w][0]}:{addrs[w][1]}", "point": pid,
                                 "transmissions": count, "at_seconds": now - start})
                    if pid not in results:
                        todo.append(pid)
                        stats["reassigned"] += 1
                    if not any(alive):
                        raise SystemExit(f"point {pid}: no answer from {addrs[w]} after {count} transmissions, "
                                         "and no live worker left")
                    continue
                stats["retries"] += 1
                transmit(w, pid, count)
        waits = [f[1] for f in busy if f is not None]
        timeout = max(0.0, min(waits) - time.monotonic()) if waits else 0.0
        for key, _ in sel.select(timeout):
            w = key.data
            try:
                data, _ = key.fileobj.recvfrom(2048)
            except OSError:
                continue  # an ICMP error from a dead worker's port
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
                record(w, pid, text)
            if busy[w] is not None and busy[w][0] == pid:
                busy[w] = None
    wall = time.monotonic() - start
    if log is not None:
        log.close()

    sel.close()
    for w, addr in enumerate(addrs):
        if not alive[w]:
            continue
        socks[w].settimeout(0.25)
        for _ in range(20):
            try:
                socks[w].sendto(b"Q", addr)
                if socks[w].recvfrom(2048)[0] == b"BYE":
                    break
            except OSError:  # includes the timeout; a late reply to a point is skipped too
                pass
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
        "dead_workers": dead,
        "killed": killed,
        "resumed_points": resumed,
        "since_first_start_seconds": time.time() - first_started if first_started is not None else None,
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
    s.add_argument("--checkpoint", help="results file to append to and resume from")
    s.add_argument("--kill-pid-file", help="H4 test: file with the process id of the VM to stop")
    s.add_argument("--kill-after", type=int, default=0, help="H4 test: stop that VM after this many results")
    s.add_argument("--crash-after", type=int, default=0,
                   help="H4 test: the coordinator stops itself after this many new results (needs --checkpoint)")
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

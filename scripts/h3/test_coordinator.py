#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The H3 coordinator against UDP workers written here in Python: every point
answered once, lost datagrams sent again, injected losses counted, and two
different answers to one point refused. H4: a silent worker declared dead and
its point given to another, and a sweep resumed from a checkpoint after the
coordinator was stopped. No VM and no solver needed."""
from __future__ import annotations

import argparse
import json
import os
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import unittest

import coordinator


class FakeWorker(threading.Thread):
    """Answers `P id ...` with a result derived from the request; ignores the
    first `lose` requests for every point id in `lose_ids` (a real loss: the
    datagram was sent and never answered); with `wrong_second`, the second
    answer to a point differs from the first; with `twice`, every request is
    answered twice (a duplicated datagram); after `die_after` answered points it
answers nothing more (a dead VM, as seen from the coordinator)."""

    def __init__(self, lose_ids: set[int] = frozenset(), lose: int = 1, wrong_second: bool = False,
                 twice: bool = False, die_after: int | None = None) -> None:
        super().__init__(daemon=True)
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.bind(("127.0.0.1", 0))
        self.port = self.sock.getsockname()[1]
        self.lose_ids, self.lose, self.wrong_second, self.twice = lose_ids, lose, wrong_second, twice
        self.die_after = die_after
        self.seen: dict[int, int] = {}
        self.requests = 0
        self.answered = 0

    def run(self) -> None:
        while True:
            data, peer = self.sock.recvfrom(2048)
            words = data.decode().split()
            if words == ["H"]:
                self.sock.sendto(b"READY", peer)
            elif words == ["Q"]:
                self.sock.sendto(b"BYE", peer)
                return
            elif words[0] == "P":
                if self.die_after is not None and self.answered >= self.die_after:
                    continue
                self.requests += 1
                pid = int(words[1])
                self.seen[pid] = self.seen.get(pid, 0) + 1
                if pid in self.lose_ids and self.seen[pid] <= self.lose:
                    continue
                for copy in range(2 if self.twice else 1):
                    tag = self.seen[pid] + copy if self.wrong_second else 0
                    reply = f"R {pid} {words[2]} {words[3]} {words[4]} {tag} 0"
                    self.sock.sendto(reply.encode(), peer)
                self.answered += 1


def options(workers: list[FakeWorker], points: int, **extra: object) -> argparse.Namespace:
    args = dict(workers=[f"127.0.0.1:{w.port}" for w in workers], points=points, timeout=0.05,
                retries=4, ready_timeout=5.0, drop_requests=0, drop_replies=0)
    args.update(extra)
    return argparse.Namespace(**args)


def start(*workers: FakeWorker) -> list[FakeWorker]:
    for w in workers:
        w.start()
    return list(workers)


class SweepTest(unittest.TestCase):
    def test_every_point_once_over_two_workers(self) -> None:
        workers = start(FakeWorker(), FakeWorker())
        report = coordinator.sweep(options(workers, 40))
        self.assertEqual(len(report["results"]), 40)
        self.assertEqual(sum(report["points_per_worker"]), 40)
        self.assertEqual(report["retries"], 0)
        for pid, text in report["results"].items():
            k = coordinator.grid(40)[int(pid)]
            self.assertEqual(text.split()[1:4], [coordinator.hexf(v) for v in k])

    def test_lost_datagrams_are_sent_again(self) -> None:
        workers = start(FakeWorker(lose_ids={3, 7, 11}, lose=2))
        report = coordinator.sweep(options(workers, 16))
        self.assertEqual(len(report["results"]), 16)
        self.assertEqual(report["retries"], 6)
        self.assertEqual(report["retries_beyond_injected"], 6)
        self.assertEqual(workers[0].requests, 16 + 6)

    def test_injected_losses_are_counted_apart(self) -> None:
        workers = start(FakeWorker())
        report = coordinator.sweep(options(workers, 20, drop_requests=5, drop_replies=3))
        self.assertEqual(len(report["results"]), 20)
        self.assertEqual(report["injected_request_drops"], 4)  # ids 0, 5, 10, 15
        self.assertEqual(report["injected_reply_drops"], 7)  # ids 0, 3, ..., 18
        self.assertEqual(report["retries"], 11)
        self.assertEqual(report["retries_beyond_injected"], 0)

    def test_too_many_losses_fail(self) -> None:
        workers = start(FakeWorker(lose_ids={2}, lose=100))
        with self.assertRaises(SystemExit):
            coordinator.sweep(options(workers, 4, retries=2))

    def test_two_different_answers_fail(self) -> None:
        # The worker answers each request twice, differently.
        workers = start(FakeWorker(wrong_second=True, twice=True))
        with self.assertRaises(SystemExit):
            coordinator.sweep(options(workers, 2))

    def test_same_answer_twice_is_a_duplicate(self) -> None:
        workers = start(FakeWorker(twice=True))
        report = coordinator.sweep(options(workers, 3))
        self.assertEqual(len(report["results"]), 3)
        self.assertGreaterEqual(report["duplicates"], 2)


class RecoveryTest(unittest.TestCase):
    """Step H4."""

    def test_dead_worker_points_go_to_the_others(self) -> None:
        workers = start(FakeWorker(), FakeWorker(die_after=3), FakeWorker())
        report = coordinator.sweep(options(workers, 30, retries=2))
        self.assertEqual(sorted(map(int, report["results"])), list(range(30)))
        self.assertEqual(len(report["dead_workers"]), 1)
        dead = report["dead_workers"][0]
        self.assertEqual(dead["worker"], f"127.0.0.1:{workers[1].port}")
        self.assertEqual(dead["transmissions"], 3)  # retries + 1
        self.assertEqual(report["reassigned"], 1)
        self.assertEqual(report["points_per_worker"][1], 3)
        self.assertEqual(report["points_per_worker"][0] + report["points_per_worker"][2], 27)
        for pid, text in report["results"].items():
            k = coordinator.grid(30)[int(pid)]
            self.assertEqual(text.split()[1:4], [coordinator.hexf(v) for v in k])

    def test_every_worker_dead_fails(self) -> None:
        workers = start(FakeWorker(die_after=2), FakeWorker(die_after=1))
        with self.assertRaises(SystemExit):
            coordinator.sweep(options(workers, 10, retries=1))

    def test_kill_refuses_a_process_that_is_not_qemu(self) -> None:
        workers = start(FakeWorker())
        with tempfile.TemporaryDirectory() as d:
            pid_file = os.path.join(d, "pid")
            with open(pid_file, "w") as f:
                f.write(f"{os.getpid()}\n")
            with self.assertRaises(SystemExit):
                coordinator.sweep(options(workers, 4, kill_pid_file=pid_file, kill_after=2))
        self.assertFalse(coordinator.is_qemu(os.getpid()))

    def test_resume_after_coordinator_crash(self) -> None:
        workers = start(FakeWorker())
        with tempfile.TemporaryDirectory() as d:
            ckpt = os.path.join(d, "ckpt.jsonl")
            out = os.path.join(d, "out.json")
            # A real coordinator process that stops itself (SIGTERM) after 7 results.
            run = subprocess.run([sys.executable, coordinator.__file__, "sweep", f"127.0.0.1:{workers[0].port}",
                                  "--points", "20", "--timeout", "0.05", "--checkpoint", ckpt,
                                  "--crash-after", "7", "--out", out], capture_output=True)
            self.assertEqual(run.returncode, -signal.SIGTERM)
            self.assertFalse(os.path.exists(out))
            with open(ckpt) as f:
                self.assertEqual(len(f.read().splitlines()), 1 + 7)
            # A crash in the middle of a line: that line is dropped.
            with open(ckpt, "a") as f:
                f.write('{"id": 19, "res')
            report = coordinator.sweep(options(workers, 20, checkpoint=ckpt))
            self.assertEqual(report["resumed_points"], 7)
            self.assertEqual(sorted(map(int, report["results"])), list(range(20)))
            self.assertEqual(sum(report["points_per_worker"]), 13)
            self.assertEqual(workers[0].requests, 20)  # one worker, one request in flight: none asked twice
            self.assertGreaterEqual(report["since_first_start_seconds"], report["sweep_seconds"])
            with open(ckpt) as f:
                lines = f.read().splitlines()
            self.assertEqual(len(lines), 1 + 20)
            self.assertEqual({json.loads(x)["id"] for x in lines[1:]}, set(range(20)))
            # The same file for another sweep is refused.
            with self.assertRaises(SystemExit):
                coordinator.load_checkpoint(ckpt, coordinator.grid(21))

    def test_checkpoint_with_two_answers_is_refused(self) -> None:
        points = coordinator.grid(3)
        with tempfile.TemporaryDirectory() as d:
            ckpt = os.path.join(d, "ckpt.jsonl")
            with open(ckpt, "w") as f:
                f.write(json.dumps({"sweep": coordinator.sweep_digest(points), "points": 3, "started": 0.0}) + "\n")
                f.write(json.dumps({"id": 1, "result": "R 1 a b c 1 2"}) + "\n")
                f.write(json.dumps({"id": 1, "result": "R 1 a b d 1 2"}) + "\n")
            with self.assertRaises(SystemExit):
                coordinator.load_checkpoint(ckpt, points)


class CompareTest(unittest.TestCase):
    def test_compare_bits(self) -> None:
        import json
        import tempfile
        import os
        one = "R 3ff0000000000000 0000000000000000 0000000000000000 10 20"
        two = "R 3ff0000000000001 0000000000000000 0000000000000000 10 20"
        with tempfile.TemporaryDirectory() as d:
            paths = []
            for name, text in (("a", one), ("b", one), ("c", two), ("e", "E MaxSteps")):
                path = os.path.join(d, name)
                with open(path, "w") as f:
                    json.dump({"results": {"0": text}}, f)
                paths.append(path)
            a, b, c, e = paths
            ns = argparse.Namespace
            self.assertEqual(coordinator.compare(ns(a=a, b=b)), 0)
            self.assertEqual(coordinator.compare(ns(a=a, b=c)), 1)
            self.assertEqual(coordinator.compare(ns(a=a, b=e)), 1)


if __name__ == "__main__":
    unittest.main()

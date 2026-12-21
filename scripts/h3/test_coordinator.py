#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The H3 coordinator against UDP workers written here in Python: every point
answered once, lost datagrams sent again, injected losses counted, and two
different answers to one point refused. No VM and no solver needed."""
from __future__ import annotations

import argparse
import socket
import threading
import unittest

import coordinator


class FakeWorker(threading.Thread):
    """Answers `P id ...` with a result derived from the request; ignores the
    first `lose` requests for every point id in `lose_ids` (a real loss: the
    datagram was sent and never answered); with `wrong_second`, the second
    answer to a point differs from the first; with `twice`, every request is
    answered twice (a duplicated datagram)."""

    def __init__(self, lose_ids: set[int] = frozenset(), lose: int = 1, wrong_second: bool = False,
                 twice: bool = False) -> None:
        super().__init__(daemon=True)
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.bind(("127.0.0.1", 0))
        self.port = self.sock.getsockname()[1]
        self.lose_ids, self.lose, self.wrong_second, self.twice = lose_ids, lose, wrong_second, twice
        self.seen: dict[int, int] = {}
        self.requests = 0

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
                self.requests += 1
                pid = int(words[1])
                self.seen[pid] = self.seen.get(pid, 0) + 1
                if pid in self.lose_ids and self.seen[pid] <= self.lose:
                    continue
                for copy in range(2 if self.twice else 1):
                    tag = self.seen[pid] + copy if self.wrong_second else 0
                    reply = f"R {pid} {words[2]} {words[3]} {words[4]} {tag} 0"
                    self.sock.sendto(reply.encode(), peer)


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

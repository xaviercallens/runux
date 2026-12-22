#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""G4 offload server in Python: the wire protocol of ``offload-server``
(tools/offload, docs/G4_OFFLOAD.md), the product computed with torch.

Usage: server.py [--listen 127.0.0.1:PORT] [--threads T] [--drop-in N]
                 [--drop-out M] [--device cpu|tpu] [--arith float32|int32]
                 [--self-check-only]
  --threads T     torch threads (default 1; 0: torch's default)
  --drop-in N     lose every N-th datagram received (tests of the retries)
  --drop-out M    lose every M-th datagram sent
  --device        cpu (default) or tpu through TorchTPU (never tested here)
  --arith         float32 (default; exact for int8 and k <= 512, proof in
                  g4_compute.py) or int32
  --self-check-only  run the start-up check and exit (0 if exact)

Before it listens, the server compares products computed on the device with
an integer reference on the CPU and exits with status 3 if one value
differs. It prints the same lines as ``offload-server`` (counters at most
once a second, one ``computed`` line per product), so scripts/g4_offload.sh
and scripts/g4b_crossover.sh read either. It runs until it is killed.
"""

from __future__ import annotations

import argparse
import signal
import socket
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from g4_protocol import Dropper, Server, ServerStats, serve  # noqa: E402


def parse_listen(s: str) -> tuple[str, int]:
    host, _, port = s.rpartition(":")
    return host or "127.0.0.1", int(port)


def main(argv: list[str]) -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--listen", default="127.0.0.1:17940")
    p.add_argument("--threads", type=int, default=1)
    p.add_argument("--drop-in", type=int, default=0)
    p.add_argument("--drop-out", type=int, default=0)
    p.add_argument("--device", choices=("cpu", "tpu"), default="cpu")
    p.add_argument("--arith", choices=("float32", "int32"), default="float32")
    p.add_argument("--self-check-only", action="store_true")
    args = p.parse_args(argv)

    from g4_compute import SelfCheckFailed, Torch, self_check

    matmul = Torch(args.device, args.arith, args.threads)
    try:
        secs = self_check(matmul)
    except SelfCheckFailed as e:
        print(f"offload-server: SELF-CHECK FAILED, not serving: {e}", flush=True)
        return 3
    print(f"offload-server: self-check exact ({matmul.description}) in {secs:.2f} s", flush=True)
    if args.self_check_only:
        return 0

    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(parse_listen(args.listen))
    sock.settimeout(0.2)
    print(f"offload-server: listening on UDP {sock.getsockname()[0]}:{sock.getsockname()[1]} "
          f"(python server, {matmul.description}); drop-in {args.drop_in} drop-out {args.drop_out}", flush=True)
    stopping = False

    def on_term(_sig: int, _frame: object) -> None:
        nonlocal stopping
        stopping = True

    signal.signal(signal.SIGTERM, on_term)
    signal.signal(signal.SIGINT, on_term)
    server = Server(matmul, threads=matmul.threads)
    last = ServerStats()
    last_print = time.monotonic()

    def counters(s: Server, din: Dropper, dout: Dropper) -> str:
        t = s.stats
        return (f"offload-server: received {t.received} computed {t.computed} polls {t.polls} missing {t.missing_sent} "
                f"result-chunks {t.result_chunks_sent} resent {t.result_chunks_resent} refused {t.refused} "
                f"ignored {t.ignored} hellos {t.hellos} injected-drops in {din.dropped} out {dout.dropped}")

    def stop(s: Server, din: Dropper, dout: Dropper) -> bool:
        nonlocal last, last_print
        for c in s.computed:
            print(f"offload-server: computed shape={c.shape.m}x{c.shape.k}x{c.shape.n} threads={c.threads} "
                  f"us={c.seconds * 1e6:.1f}", flush=True)
        s.computed.clear()
        if s.stats != last and time.monotonic() - last_print >= 1.0:
            print(counters(s, din, dout), flush=True)
            last = ServerStats(**vars(s.stats))
            last_print = time.monotonic()
        if stopping:
            print(counters(s, din, dout), flush=True)
        return stopping

    serve(sock, Dropper(args.drop_in), Dropper(args.drop_out), server, stop)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

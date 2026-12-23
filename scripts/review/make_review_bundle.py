#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Step 6 preparation: list the kernel files a model review would read, in chunks.

Local only: no network, no gateway call, nothing is sent anywhere. It writes a
manifest (path, bytes, sha256, rough token estimate, chunk number) and refuses
any path that looks private or secret. Run it with `--manifest out.json` to save
the manifest; without it, it prints a summary.
"""
import argparse, hashlib, json, pathlib, re, sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
SCOPES = {
    "kcore": ["crates/kcore/src"],
    "kernel": ["kernel/x86_64/src"],
    "offload": ["tools/offload/src", "tools/tpu_offload"],
}
DENY = re.compile(r"(\.env|credentials|secret|token|id_rsa|\.pem$|runux-ai-runtime|"
                  r"rust-linux-mini-kernel|/target/|\.lake/)", re.I)
SECRET = re.compile(r"(AKIA[0-9A-Z]{16}|-----BEGIN [A-Z ]*PRIVATE KEY|ya29\.[0-9A-Za-z_-]{20,}|"
                    r"sk-[A-Za-z0-9]{20,}|[\w.+-]+@[\w-]+\.[\w.]+)")
EXT = {".rs", ".py", ".c", ".S", ".lean"}


def files(scope):
    for d in SCOPES[scope]:
        for p in sorted((ROOT / d).rglob("*")):
            if p.is_file() and p.suffix in EXT:
                yield p


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--scope", choices=sorted(SCOPES), action="append")
    ap.add_argument("--chunk-tokens", type=int, default=40000)
    ap.add_argument("--manifest")
    a = ap.parse_args()
    items, refused, flagged = [], [], []
    for sc in a.scope or sorted(SCOPES):
        for p in files(sc):
            rel = p.relative_to(ROOT).as_posix()
            if DENY.search(rel):
                refused.append(rel)
                continue
            data = p.read_bytes()
            if SECRET.search(data.decode("utf-8", "replace")):
                flagged.append(rel)
                continue
            items.append({"scope": sc, "path": rel, "bytes": len(data),
                          "sha256": hashlib.sha256(data).hexdigest(),
                          "tokens_est": len(data) // 4})
    chunk, used = 1, 0
    for it in items:
        if used and used + it["tokens_est"] > a.chunk_tokens:
            chunk, used = chunk + 1, 0
        it["chunk"] = chunk
        used += it["tokens_est"]
    total = sum(i["tokens_est"] for i in items)
    print(f"{len(items)} files, ~{total} tokens, {chunk if items else 0} chunks of <= {a.chunk_tokens}")
    print(f"refused by path: {len(refused)}; held back because they match a secret/e-mail pattern: {len(flagged)}")
    for f in flagged:
        print("  HELD:", f)
    if a.manifest:
        pathlib.Path(a.manifest).write_text(json.dumps(
            {"files": items, "refused": refused, "held": flagged}, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())

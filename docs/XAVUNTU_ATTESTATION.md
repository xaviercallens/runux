# Companion launch and image check (X7, X8)

`scripts/xavuntu/companion.py` starts RunuX as a companion kernel from an
Ubuntu host: it boots the H3 worker VM under QEMU/KVM, sends one Robertson
solve request over UDP (a port forwarded on 127.0.0.1 only), prints the
result, and stops the VM by the process id it started. With `--reference` it
runs the same worker program on the host (`worker local`, SSE2 libm, as in
H3) and requires the answer to be equal bit for bit, step counts included.

## Hash check

1. `REPRO_MANIFEST=HASHES REPRO_KERNEL_OUT=runux.elf scripts/reproducible_build.sh`
   builds the kernel twice from two exports of the committed tree and, only if
   the two ELF files are identical, writes `HASH  runux.elf` to `HASHES`.
2. Add the boot module's line (`sha256sum worker >> HASHES`).
3. `companion.py --kernel runux.elf --module worker --manifest HASHES`
   prints the SHA-256 of both files and compares them with the list. A file
   that is not listed, or whose hash differs, is refused with exit status 3
   and no VM is started. The two files are then copied to a private
   directory, hashed again, and the boot ISO is built from the copies, so a
   file swapped between the check and the boot is not the one that runs.

`scripts/xavuntu/test_companion.py` (run by CI, no KVM needed) covers the
list parser, a matching pair, a one-byte change in the kernel, a one-byte
change in the module, an unlisted file, a missing list, and checks that QEMU
is never executed after a refusal.

## What this does not prove

- No remote attestation. Nothing is signed or sent to a verifier; the check
  is local and the host decides to trust the list.
- No TPM, no measured or secure boot. The hashes are computed by the same
  host software that launches the VM; a compromised host (or a compromised
  hash list, which is not signed) defeats the check.
- It says nothing about what the guest does after boot, about GRUB, QEMU,
  the firmware, or the ISO image itself (only the two files placed in it).
- The kernel hash is reproducible across two build directories on one
  toolchain; the boot module (the worker program) is not built by that
  script, so its line comes from whoever built it.
- Protection of the UDP channel is none: any local process can send to the
  forwarded port.

## Where the worker binary comes from

The boot module is the `h3_worker` example, built by `scripts/h3_sweep.sh`
(step 1: it copies `scripts/h3/sweep_worker.rs` into a rusty-SUNDIALS clone as
`examples/h3_worker.rs` and runs `cargo build --release --locked --offline
--example h3_worker` with the linker setup of that script). The worker source
last changed in RunuX commit 83d6c50. The binary used for the checks of this
tool has SHA-256 5874b148683e899ed143d16150f286a6f7850a08ffcb7a1412e993ba4497810f.
The commit of the rusty-SUNDIALS clone that produced that exact binary was not
recorded when it was built (the clone used in this work was at 18c54ace, but
that is not proof of what built the file). Rebuilding with the script and
listing the new hash in the hash list is the way to get a binary with known
provenance; the tool does not build it.

## Evidence of a real run

On a KVM host, `companion.py --kernel runux.elf --module worker --manifest
HASHES --reference` under the QEMU lock matched both hashes, returned
`R 1 3e6e6013bf2f9721 3d4fd9ceebdc83d6 3fefffffe19fe465 903 2536`, identical
to the host reference bit for bit, stopped the VM and exited 0 (independent
verification run).

## Stopping the VM

The tool starts QEMU, and any `--qemu-prefix` wrapper such as `flock`, in its
own process group and stops the whole group (SIGTERM, then SIGKILL after 10 s),
so a wrapper cannot leave QEMU running. CI tests this with a forking wrapper
and a fake QEMU. The kernel and module must have different base names.

## One-command demo (X9)

`scripts/xavuntu/demo.sh PATH/TO/rusty-SUNDIALS [--cpu N]` builds the `.deb` and
runs the companion tool it installs, builds the kernel twice and the worker,
checks the hash list, checks that a one-byte change in the worker is refused,
solves Robertson in the VM over UDP and compares with the Linux run bit for
bit. It prints one summary table and exits non-zero if any row fails. The
hash list is built in the same run (kernel from the two reproducible builds,
worker from this build), so it shows the checks work, not that the worker comes
from a trusted source. The `.deb` itself is not reproducible (its hash changes
between builds). Three consecutive runs passed on the branch that added it.

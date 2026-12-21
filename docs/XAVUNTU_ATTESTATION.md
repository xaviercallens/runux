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

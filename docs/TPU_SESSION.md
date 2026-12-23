<!-- SPDX-License-Identifier: GPL-2.0-only -->
# TPU session: RunuX and TorchTPU on one spot Cloud TPU v6e-1 VM

Step toward G4 "TPU" of [CHANTIER_GPU_TPU.md](CHANTIER_GPU_TPU.md): run the
RunuX guest of [G4_OFFLOAD.md](G4_OFFLOAD.md) on a Cloud TPU VM and offload
its INT8 products to the TPU through TorchTPU, with the CPU server on the same
VM as baseline. This page describes the scripts and what was checked before
any money is spent. **One TPU session was run on 2026-12-22 (see "Results of the first session" below).**

## Cost

One v6e-1 is one Trillium chip. On 2026-12-22 the Cloud TPU pricing page
lists v6e on demand at 2.70 USD per chip-hour (us-east1, us-east5),
2.97 (europe-west4); it gives no spot price ("spot prices are dynamic and can
change up to once every 30 days"). A third-party listing gives 1.40 USD for
us-east5 spot (not checked against Google). `run_session.sh` therefore takes
the price as an argument, read by the operator on the day, and refuses to
start if `price x max-hours + overhead` exceeds the budget (5 USD by
default). With 1.40 USD/h and the default 1.5 h: 2.35 USD. Even at the
on-demand price, 1.5 h is 4.30 USD. The host trap deletes the VM; the
watchdog deletes it at the deadline if the host is gone (permission checked
at start); powering off does not stop TPU billing.

## Files

| File | Runs on | Does |
|---|---|---|
| `scripts/tpu/make_bundle.sh OUT` | build host | builds the kernel, the static G4 client (`offload-guest`, boot module and digest tool) and the static CPU server; packs them with the VM scripts, `SOURCE.txt` and `SHA256SUMS`; prints the tarball and the SHA-256 of `SHA256SUMS` |
| `scripts/tpu/run_session.sh` | build host | price check, creates ONE spot v6e-1, runs the session, downloads the results, always deletes the VM and checks that none is left |
| `scripts/tpu/watchdog.sh` | VM, startup-script | deletes the VM at the deadline through the Cloud TPU API, even if the build host is gone |
| `scripts/tpu/bootstrap.sh` | VM | checks the bundle, installs QEMU/GRUB packages and TorchTPU in a venv, writes `env.json` |
| `scripts/tpu/experiment.sh` | VM | TorchTPU self-check, RunuX default boot, offload boots CPU/TPU alternated, `results.json` |
| `scripts/tpu/tpu_selfcheck.py` | VM | TPU present; INT8 product exact on the device, per path |
| `scripts/tpu/summarize.py` | VM | `results.json` and a Markdown table |
| `scripts/tpu/resident_summary.py` | VM | the resident stage: `resident.json` and `resident.md` |
| `scripts/tpu/test_run_session.sh` | build host | guard-rail tests of `run_session.sh` with a fake `gcloud` |
| `tools/tpu_offload/server.py` | VM | the TPU server; written separately (interface below) |

`scripts/x86_64_boot_test.sh` takes `RUNUX_KERNEL=FILE` to boot a prebuilt
kernel instead of building one (the VM has no Rust toolchain); everything
else in that script, checks included, is the one CI runs.

## Use

```sh
scripts/tpu/make_bundle.sh /some/dir          # prints BUNDLE=... and SUMS_SHA256=...
scripts/tpu/test_run_session.sh               # guard rails, no cloud call
scripts/tpu/run_session.sh --project P --zone us-east5-b --price-per-hour 1.40 \
    --bundle BUNDLE --sums-sha256 SUMS --dry-run          # prints every gcloud command, runs none
scripts/tpu/run_session.sh --project P --zone us-east5-b --price-per-hour 1.40 \
    --bundle BUNDLE --sums-sha256 SUMS [--max-hours 1.5] [--experiment-args "--boots 7"]
```

v6e-1 is listed (`gcloud compute tpus accelerator-types list`) in
us-central1-a/b, us-east1-d, us-east5-a/b, europe-west4-a, us-south1-a and
asia-northeast1-b for the project; the listing does not show spot capacity
or quota. TPU software version: `v2-alpha-tpuv6e`, the only one Google lists
for v6e.

Results land in `--results` (default `./tpu-results/NAME`):
`runux-results/results.json`, every boot's log and serial output, the server
logs, `selfcheck.json`, `env.json`, `pip-freeze.txt`, `runux-bootstrap.log`,
and `session.json` (name, zone, price, estimate, times, exit status).

## What a session does

1. **Host, before anything is created.** Price check (exit 4 if over
   budget). The bundle's `SHA256SUMS` must hash to `--sums-sha256` (exit 4).
   No TPU node of the name prefix may exist in the zone (exit 4).
2. **Create.** `gcloud compute tpus tpu-vm create NAME --accelerator-type=v6e-1
   --version=v2-alpha-tpuv6e --spot --scopes=cloud-platform`, a unique name
   (`runux-t3-MMDD-HHMMSS-RANDOM`), labels, metadata `runux-deadline`,
   `runux-node`, `runux-zone`, `runux-project`, and `watchdog.sh` as
   `startup-script`.
3. **Watchdog.** Started by the VM itself at boot, before the host connects.
   At `start + max-hours - 5 min` it sends `DELETE
   tpu.googleapis.com/v2/projects/P/locations/Z/nodes/NAME` with the VM's
   service-account token, then again every minute until a GET of the node
   answers 404. It never powers the VM off: that would stop the watchdog
   itself, and powering off the guest of a TPU VM neither deletes the node
   nor reliably stops TPU billing. The host waits until `watchdog.sh --check`
   reports the loop running, a 200 to a GET of the node, and
   `delete_perm=granted` from `POST
   cloudresourcemanager.googleapis.com/v1/projects/P:testIamPermissions`
   with `{"permissions":["tpu.nodes.delete"]}`. `delete_perm=missing` (an
   HTTP 200 answer without the permission) stops the session at once; any
   other HTTP status gives `delete_perm=unknown`, which is retried like the
   other checks (9 checks, 15 s apart). Either way it exits 1 before copying
   anything, with the cause, and the trap deletes the VM (the default compute
   service account has `tpu.nodes.delete` through the Editor role, if the
   project still grants it).
4. **Run.** Copy the bundle, `bootstrap.sh --sums-sha256 ...`, then
   `experiment.sh`, under a host-side time limit that ends 5 minutes before
   the watchdog's deadline.
5. **Results** are downloaded whatever the experiment's status.
6. **Always** (trap on exit, error, Ctrl-C, TERM, HUP): kill the running
   `gcloud` call, delete the node (3 tries), list the zone's nodes (3 tries),
   and exit 3 with the command to delete or list by hand if the node or any
   other of the prefix is still listed, or if the list itself fails ("verified:
   no node" is printed only after a successful list). The gcloud calls run in the background and are waited
   for, so a signal reaches the cleanup at once instead of after the current
   ssh.

## On the VM

`bootstrap.sh`:
- packages: `qemu-system-x86 grub-pc-bin grub-common xorriso mtools
  google-perftools python3-venv` (`ovmf grub-efi-amd64-bin` with `--uefi`;
  not needed: RunuX boots by BIOS GRUB Multiboot2), waiting up to 15 min for
  the dpkg lock (unattended upgrades at first boot);
- Python 3.11 or later (torch_tpu requires it): the newest of 3.13, 3.12,
  3.11 present, otherwise `python3.11` from the archive (Ubuntu 22.04 ships
  3.10);
- `pip install torch_tpu==0.3.0 torch==2.15.0 libtpu==0.0.55 numpy
  --extra-index-url https://download.pytorch.org/whl/cpu`, the install of the
  [torch_tpu README](https://github.com/google-pytorch/torch_tpu) with pinned
  versions. Why torch 2.15.0: torch_tpu 0.3.0 contains glue libraries for
  torch 2.11 to 2.15 only; with torch 2.16.0 (the newest, which pip picks
  otherwise) `import torch` fails with an undefined symbol
  (`c10d::Work::getCompletionKey`). Checked on 2026-12-22 by installing the
  wheels on an x86-64 host without TPU: with 2.15.0 the import succeeds and
  `torch.tpu` exists; there is no device to go further. tcmalloc is preloaded
  (`LD_PRELOAD`) as torch_tpu asks.

`experiment.sh`:
1. `tpu_selfcheck.py`: `torch.accelerator.current_accelerator()` must be
   `tpu` with at least one device; then six ways of computing `a b^T` on the
   device (`int32` matmul, `torch._int_mm`, float32 at precision highest,
   high and medium, bfloat16), each compared bit for bit with an int64 NumPy
   product on random shapes up to 512 x 512 x 512 and on the extreme values
   (k = 512, every entry -128: sum 2^23). A path is exact only if exact on
   every case. bfloat16 output cannot hold sums above 256 exactly and is
   expected to fail; it is there to show that the check can fail. On the CPU
   (`--device cpu`, a test of the script) the first five are exact and
   bfloat16 is not.
2. RunuX default boot, `x86_64_boot_test.sh` with the prebuilt kernel, under
   TCG; again under KVM if `/dev/kvm` is usable (nested virtualisation is not
   expected on a TPU VM, so TCG is the plan).
3. `--boots` (7) pairs of offload boots, CPU server then TPU server, guest
   `-smp 1` pinned to `--guest-cpus` (2,3), server on the other CPUs: 100
   random products checked bit for bit, `--large` shapes (64:128:256:512)
   timed local against offload, `--large-samples` (5) each, digests
   recomputed on the VM. Under TCG the guest's local `kcore` time is that of
   an emulated CPU, so "offload / local" measures the offload against TCG,
   not against a real CPU; the CPU-server boots are the reference for what
   the TPU adds.

The guest reaches the server at 10.0.2.2:PORT, which QEMU's user network
delivers to 127.0.0.1:PORT on the VM. The guest is the client, so no
`hostfwd` is needed.

### Interface of `tools/tpu_offload/server.py`

`experiment.sh` calls `python server.py --listen 127.0.0.1:PORT --device tpu`.
The server must speak the UDP protocol of `tools/offload/src/lib.rs` (the
guest is unchanged), compute `c = a b^T` on the device (float32 by default,
exact for these shapes as its self-check verifies; `--arith int32`
optional), run its self-check and then print a line containing `listening`
once the socket is bound (experiment.sh boots the guest only after that
line, waiting at most `--listen-timeout`, default 600 s, and logs the
self-check line; if the server exits first, the boot fails with the
server's last lines), run until SIGTERM, and print one line per product,
`offload-server: computed shape=MxKxN threads=1 us=T` (T from the complete
request to the encoded result), as `offload-server` does, so compute and
transport can be told apart. If the bundle has no `server.py`, the TPU boots
are skipped and the log says so.

### Resident-model stage (not run on a TPU yet)

`experiment.sh` step 1c, after the benchmarks and before the default boot
(skip with `--skip-resident`). The mode is described in
[G4_OFFLOAD.md, "Resident model"](G4_OFFLOAD.md#resident-model): the guest
loads once a model of `L` int8 matrices `K x K`, generated on the server from
a seed (standing for a model loaded from storage; no weights cross the
network), then each request sends only an input `M x K` and gets back the
digest of the final matrix of the `L`-layer chain and the server's timings.

For each shape of `--resident-shapes` (default `8:4096:128,16:8192:256`, so
the host CPU server's compute is visible: about 17 and 275 G multiply-adds per
chain):
1. the host reference (`tools/tpu_offload/resident_reference.py`, numpy
   float64, run by the JAX venv's python) computes the digests of the
   `--resident-chains` (3) inputs, once per shape (`resident_ref_N.json`);
2. `--resident-boots` (2) pairs of boots, alternated: the CPU server
   (`artifacts/offload-server --threads 0`) then the JAX server
   (`$VENV-jax/bin/python server.py --resident --device tpu`; with
   `--device cpu`, a test of the script, `--device jax-cpu`). The guest
   (`-smp 1`, TCG) runs `--resident L:K:M --chains 3 --naive 2:512:32`: the
   resident chains, then a small chain both as layer-by-layer product requests
   and as one resident chain;
3. a boot is `exact` only if the guest printed `G4R DONE ok=true` with every
   chain and `naive=match`, and every chain's digest, first row and model
   digest equal the host reference. Anything else sets the experiment's
   failure status.

`resident.json` holds each boot's chains (digest, server compute and total
us, guest round trip us), load time, the naive comparison and the verdict;
`resident.md` the medians per shape and server. Without the JAX venv the JAX
boots are skipped and the log says so. The TPU server owns the TPU alone:
the benchmarks have exited before, and each server is stopped before the next
boot. Budget: 8 boots by default (2 shapes x 2 servers x 2); the JAX server's
load at `16:8192:256` generates 1 GiB of weights on the host and uploads them,
and the CPU server's chain at that shape is several seconds per chain. Each
boot is a full default boot (every kernel test) followed by the guest, and
the kernel gives the guest program 600 s (60 000 ticks at 100 Hz) for the
load, the chains and the naive comparison together. On the build host under
TCG (6 server CPUs, loaded) one boot at `2:8192:256` took about 1.5 min with
either server (CPU server 9.6 s per chain, JAX CPU simulator load 16 s), so
the default 8 boots plus the references should take some 15 to 30 minutes
on the VM (not measured there); the stage runs before the default boot and
the offload boots, so leave time for it in `--max-hours`.

JAX CPU simulator: `server.py --resident --device jax-cpu` runs this JAX code
unchanged on JAX's CPU backend (`JAX_PLATFORMS=cpu` forced), so the digests
can be checked anywhere, and CI does (job `resident-jax-cpu`). It shows that
the integer arithmetic and the protocol are identical to the CPU servers' and
the reference's, so exactness carries over to a TPU that implements
`dot_general` int8 -> int32 as specified (which the server's start-up
self-check verifies on the device). It says nothing about TPU timings,
TPU-specific compilation or memory layout, HBM limits or transfer costs.

## Checked on the build host (2026-12-22)

- `run_session.sh --dry-run`: prints list, create (with `--spot`,
  `v6e-1`, watchdog), ssh, scp, delete and the final list; no gcloud call
  runs.
- `test_run_session.sh`, fake `gcloud` on `PATH`: 21 of 21 checks. Over
  budget refused with no gcloud call; dry run makes no call; existing node
  of the prefix refused; failed experiment, failed (partial) create and
  SIGTERM during the run all end with the node deleted and the zone listed
  after the delete; a delete that does nothing is reported as LEFTOVER (exit
  3); a failed delete followed by a failed list is reported as LEFTOVER?
  (exit 3, no "verified" line); a passing session downloads the results; a
  bundle hash mismatch is refused; a missing `tpu.nodes.delete` stops the
  session before any copy; `delete_perm=unknown` is retried, and if it
  persists the session stops with that cause.
- `bash -n` and shellcheck 0.12.0 (`shellcheck -x`) on every script of
  `scripts/tpu/` and on `x86_64_boot_test.sh`: no finding.
- `bootstrap.sh --verify-only`: accepts the bundle; refuses a wrong
  `--sums-sha256` and a bundle with one byte added to `offload-guest`.
- **RunuX default boot with the Ubuntu 24.04 packages, TCG, no KVM.**
  `qemu-system-x86 1:8.2.2+ds-0ubuntu1.20` (noble-updates; QEMU 8.2.2),
  `seabios 1.16.3-2`, and the libraries it needs that the build host lacks,
  were downloaded from archive.ubuntu.com, checked against the SHA-256 of the
  archive's `Packages` index, and unpacked without root (`dpkg -x`); the ISO
  was built with the same release's `grub-pc-bin`/`grub-common`
  2.12-1ubuntu7.3, `xorriso` 1:1.5.6-1.1ubuntu3 and `mtools` 4.0.43-1build1
  (`grub-mkrescue -d` pointing at the unpacked modules). The boot script with
  the prebuilt kernel and `-accel tcg`: PASS, 50/50 capabilities, 87 s on the
  loaded build host (one boot, not a timing). CI already boots under TCG on
  GitHub's ubuntu-24.04 runners with the apt packages. QEMU
  unpacked outside `/usr` needs `QEMU_MODULE_DIR` (TCG is a loadable module
  in Ubuntu's build: without it, "could not load module for type
  'tcg-accel-ops'") and `-L` for its firmware; an apt install needs neither.
- The whole VM side (`bootstrap.sh --verify-only`, then `experiment.sh` on
  the unpacked bundle with that QEMU, TCG, 2 boot pairs, shapes 64 and 128,
  and a stand-in for `server.py` that runs the CPU server): self-check
  reports no TPU (expected here) and the run goes on; default boots pass
  under TCG and KVM; every offload boot bit-exact; `results.json` written.

## Not verified

- Anything on a real TPU VM: whether `v2-alpha-tpuv6e` is Ubuntu 22.04 or
  24.04 (bootstrap handles both), whether `/dev/kvm` exists there, the
  TorchTPU device and exactness, the watchdog's actual DELETE (the
  permission is checked at start, the call itself only at the deadline), spot
  availability and quota in the zone, and the time and cost of a session.
- `tools/tpu_offload/server.py` (another task).
- No timing comparison was made here: the boots above were run to check
  correctness, once each, on a shared and loaded host.


## Results of the first session (2026-12-22)

Capacity first. Spot `v6e-1` creation was refused ("no more capacity" or
"Insufficient capacity") in us-central1-b, us-east5-b, us-east5-a,
us-east1-d, us-central1-a, europe-west4-a and us-south1-a; nothing was
created and `run_session.sh` verified each time that no node was left. The
eighth zone, **asia-northeast1-b**, accepted the spot request.

Cost: the VM lived about 617 s. At the 3.24 USD/h on-demand price used as the
cap, that is at most 0.56 USD; the spot price actually charged was not read
from the bill. The refused attempts add about 1.1 USD at most by the same
arithmetic (their lifetimes were 76 s to 814 s), assuming a refused create is
billed at all, which was not checked. The VM was deleted by the host trap and
a final list showed no node left.

Host: Cloud TPU VM, Ubuntu 22.04.5, AMD EPYC 9B14, 44 vCPUs, no `/dev/kvm`
(so RunuX could only run under QEMU TCG), QEMU 6.2.0, Python 3.11.18,
torch 2.15.0+cpu, torch_tpu 0.3.0, libtpu 0.0.55. `import torch_tpu` works and
`torch.accelerator.current_accelerator()` reports `tpu` ("TPU v6e", 32 GiB
HBM, 918 TFLOP/s bf16).

**INT8 product on the TPU (self-check, bit for bit against an int64 product,
8 cases up to 512 x 512 x 512 and the extreme k = 512 cases):**

| Path | Result |
|---|---|
| `int32` matmul | not implemented (`mm(): not implemented for int32`) |
| `torch._int_mm` | not implemented for TPU |
| float32, precision highest / high / medium | **exact in every case**, median 1.28-1.34 ms per product for the self-check's 7 runs |
| bfloat16 | not exact (max error 500 to 1021), as expected |

So the exactness argument of `docs/TPU_LITERATURE.md` (int8 inputs, K <= 512,
float32 accumulate) holds on a real v6e, and the TPU server must use the
float32 path, not an integer one.

**What did not work, and what that does and does not show:**
- The RunuX boots all failed, the CPU-server ones as well as the TPU-server
  ones (7 pairs). Under QEMU 6.2 TCG on this host the guest's Linux-module
  test `faults` failed (guest signal 11 at vector 13 and 14), giving 12 of 13,
  and the run stopped before the offload part: no `[OFFLOAD]` line, so **the
  TPU server has not served a single RunuX request**, and there are no
  offload timings and no crossover figures. The same default boot passes on the
  development host (newer QEMU, KVM or TCG), so the cause is probably the
  older QEMU 6.2 TCG or this CPU, but this was not investigated.
- A second session would need a newer QEMU on the VM (or a prebuilt one in the
  bundle) before the experiment can say anything about offload to the TPU.
- RunuX itself does not run on the TPU: it ran as a QEMU guest on the host
  CPU, and the TPU was only addressed by Python through TorchTPU.


## Results of the third session (2026-12-22): the offload ran on a TPU

Session 2 (same zone) lost its QEMU build at the configure step ("found no
usable tomli", Python 3.10) and fell back to QEMU 6.2, so it added nothing.
Session 3 installed `python3-tomli`, built **QEMU 10.2.1** on the VM and ran
the whole experiment: VM lifetime about 629 s in asia-northeast1-b
(at most 0.57 USD at the 3.24 USD/h cap price; the real spot charge was not
read from the bill), deleted by the host trap, no node left.

- Default RunuX boot under TCG on the VM: **50 of 50 checks, Linux module 13
  of 13** (the `faults` failure of session 1 was the QEMU 6.2 TCG).
- 3 pairs of offload boots (CPU server, then TPU server, alternated; guest
  `-smp 1` under TCG, no KVM on the VM): every boot **exact, 100 of 100
  random products and 4 of 4 large products bit-exact**, for both servers. The
  TPU server's start-up self-check was exact (torch 2.15.0+cpu, device tpu,
  float32, 0.72 s).

Medians over 3 boots (range), microseconds per product:

| shape | server | local (guest, TCG) | offload round trip | server compute | offload / local |
|---|---|---|---|---|---|
| 64^3 | cpu | 2285 | 1140 | 54 | 0.49 |
| 64^3 | tpu | 2286 | 2209 | 1007 | 0.97 |
| 128^3 | cpu | 17359 | 4858 | 398 | 0.28 |
| 128^3 | tpu | 17370 | 6233 | 1489 | 0.36 |
| 256^3 | cpu | 135260 | 19175 | 1598 | 0.14 |
| 256^3 | tpu | 135192 | 20397 | 2619 | 0.15 |
| 512^3 | cpu | 1070054 | 75049 | 3190 | 0.07 |
| 512^3 | tpu | 1069898 | 92922 | 3758 | 0.09 |

How to read it:
- **The "local" column is the guest computing in software under TCG
  emulation**, which is slow; offload therefore beats it at every size, and
  that says little about the TPU. This is not the native-speed comparison of
  G4b.
- **The TPU server was slower than the host CPU server at every size** here
  (server compute 1.0 to 3.8 ms against 0.05 to 3.2 ms; round trip 1.0 to 1.2
  times the CPU one). The host has 44 AMD EPYC vCPUs with AVX2; one INT8
  product of at most 512^3 does not amortise the TPU dispatch and transfer.
  The TPU's advantage, if any, needs larger or batched products; not measured.
- The round trip is dominated by the UDP transport through the emulated
  network (tens of ms at 512^3), not by the compute.
- Only 3 pairs, one VM, one zone; the ranges above are small but do not
  amount to a statistical claim. KVM was not available, so no native-speed
  guest.

What this shows: RunuX, as a QEMU guest on a Cloud TPU VM, offloaded INT8
matrix products to a TorchTPU server and got bit-exact results back, with the
exactness verified against an int64 reference. It does not show a TPU speed-up,
and the model work (JEPA-X, GWAYA) was not part of this session.


## Results of the fourth session (2026-12-22): where the TPU beats the host CPU

Same zone (asia-northeast1-b), VM lifetime about 633 s (at most 0.57 USD at the
3.24 USD/h cap price; real spot charge not read from the bill), deleted, no
node left. QEMU 10.2.1 built again; default boot 50 of 50; 2 pairs of offload
boots exact (100/100 and 4/4) with both servers; offload timings as in the
third session (TPU server compute 1.0 ms at 64^3 and 4.2 ms at 512^3, the host
CPU server 0.05 and 3.3 ms). Research notes: [TPU_RESEARCH2.md](TPU_RESEARCH2.md).

**Compute only, torch_tpu, float32 product of int8-valued inputs, K = 512
(exact), median of 7 after 3 warm-ups, microseconds:**

| shape | host CPU (torch, all threads) | TPU, inputs on the device | TPU, host in and out | device / CPU | with transfer / CPU |
|---|---|---|---|---|---|
| 512 x 512 x 512 | 304 | 208 | 1160 | 0.68 | 3.81 |
| 1024 x 512 x 1024 | 999 | 197 | 2007 | 0.20 | 2.01 |
| 2048 x 512 x 2048 | 4128 | 205 | 4940 | 0.05 | 1.20 |
| 4096 x 512 x 4096 | 17063 | 246 | 25947 | 0.01 | 1.52 |
| 8192 x 512 x 8192 | 69111 | 482 | 136166 | 0.01 | 1.97 |
| 64 x (512^3) batch | 10076 | 316 | 31036 | 0.03 | 3.08 |

All cases bit-exact against the CPU product. The device time is flat near
200 us up to 4096^2: a dispatch floor, not compute. The `torch.accelerator`
synchronisation call was used and the result is read back in the "with
transfer" column; whether the "device" column fully waits for completion was
not cross-checked.

**JAX 0.10.2, `lax.dot_general` int8 x int8 with an int32 result (native INT8
on the MXU), device-resident, exact against a float64 host product in all 10
cases:**

| shape (M x K x N) | time (us) | TOPS |
|---|---|---|
| 512 x 512 x 512 | 146 | 1.8 |
| 2048 x 512 x 2048 | 151 | 28.5 |
| 8192 x 512 x 8192 | 311 | 221 |
| 1024 x 4096 x 1024 | 140 | 61.6 |
| 4096 x 4096 x 4096 | 241 | 569 |
| 8192 x 4096 x 8192 | 513 | 1072 |

So: **JAX int8 is exact for any K tested (4096, beyond the float32 limit of
512) and reaches about 1 POPS** at 8192 x 4096 x 8192, and the TPU compute
beats the host CPU from about 1024^2 (5x at 1024, 20x at 2048, 70-140x at
4096-8192) **when the data already sits on the device**. Moving the operands in
and the result out over the host link eats the gain: with transfer the TPU is
slower than the CPU at 512^3 (3.8x) and only roughly 1.2-2x slower at larger
sizes here, so a remote client sending products one by one over UDP, as RunuX
does, gains nothing; the gain needs data kept on the device (weights, chains of
products, batches). Caveats: one VM, one zone, 7 repeats, no confidence
intervals; the JAX numbers are device-resident times, not end to end; the
torch_tpu path is float32 (about 2x the data of int8 at the host link).

Next step this suggests: a server that keeps matrices resident on the device
and chains operations (an INT8 layer stack), driven from RunuX, measured end
to end; not done.


## Results of the fifth session (2026-12-23): resident model, end to end from a RunuX guest

Capacity: asia-northeast1-b, us-east5-a, us-east5-b, us-east1-d, us-central1-a
and us-central1-b refused the spot request ("no more capacity"); **europe-west4-a**
accepted. The VM lived about 764 s (at most 0.63 USD at the 2.97 USD/h cap
price; the six attempts together at most 1.48 USD at their cap prices; real
spot charges not read from the bill). Deleted, no node left in any of the
eight zones. QEMU 10.2.1 built on the VM; default boot 50 of 50; stage
`resident: ok=true`, 8 boots, every one **exact**: the guest's digests equal
the host reference recomputed independently (`resident_reference.py`), the
CPU and TPU servers return identical digests, and the guest also checked the
naive comparison (match).

The guest (RunuX under QEMU TCG) loads an L-layer int8 model (weights generated
server-side from a seed: a stand-in for loading a model from storage, not an
upload), then sends only the M x K input and receives a 64-bit digest, the first
row and the server timings. Medians of 2 boots x 3 chains:

| shape L:K:M | server | server compute | server total | guest round trip | model load |
|---|---|---|---|---|---|
| 8:4096:128 | CPU (Rust, plain x86-64) | 176.9 ms | 177.6 ms | 204.5 ms | 0.0 s |
| 8:4096:128 | TPU (JAX int8, v6e) | 0.4 ms | 11.1 ms | 38.2 ms | 1.2 s |
| 16:8192:256 | CPU (Rust, plain x86-64) | 2780 ms | 2784 ms | 2883 ms | 0.2 s |
| 16:8192:256 | TPU (JAX int8, v6e) | 1.1 ms | 34.8 ms | 143.8 ms | 5.1 s |

End to end the TPU is **5.4x faster at 8:4096:128 and 20x faster at
16:8192:256** than the CPU server, with the same digests. Of the TPU's round
trip, the device compute is about 1 percent; the rest is the UDP transport
through the emulated network, the host-side digest and the input upload
(server total 11 to 35 ms, guest round trip 38 to 144 ms).
The naive mode (each layer a separate product, intermediates sent both ways)
moved 688 KB per chain against 17 KB resident and was 13 to 14 times slower
than resident at a small shape (2 layers, K = 512, M = 32), with either server.

Same session, compute only (torch_tpu float32, K = 512, microseconds; the
host CPU column is torch on all 44 vCPUs, much faster than the Rust server
above): 8192 x 512 x 8192: CPU 44745, TPU resident 478, TPU with transfers
41458; 4096^2: 17241, 223, 27407; 512^3: 290, 188, 1350. JAX int8 again exact in
all 10 cases. Compared with the optimised torch CPU path the TPU gain in the
resident chain would be smaller than against the plain Rust server: the torch
product at 8192 x 512 x 8192 is about 1.5 TFLOP/s, so 16:8192:256 (about 550
GFLOP) would take of the order of 0.4 s on the host, still about 3x the TPU's
144 ms round trip (an extrapolation, not measured).

Caveats: one VM, one zone, 2 boots per shape and 3 chains each (ranges are
narrow but this is not a statistical claim); the CPU baseline is our plain
Rust server (SSE2 integer code), not a tuned library; the model is synthetic
and its weights are generated on the server; only a digest and one row come
back; the guest runs under TCG with no KVM. What it shows: with the model
resident on the TPU, a RunuX guest gets bit-exact, verified results from a
real TPU over UDP and the TPU's compute advantage survives the transport.
JEPA-X and GWAYA were not part of this session.

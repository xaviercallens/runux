# Can RunuX compute on a real GPU or TPU? (chantier 3, feasibility)

2026-12-21. Short answer: **not by driving the accelerator itself**, now or
with any effort this project can afford. RunuX can reach an accelerator only
**through a Linux host** that runs the vendor (or Mesa) driver, which is what
G4 does today with the host CPU standing in for the GPU. The verdict per
milestone is at the end. Plan: [CHANTIER_GPU_TPU.md](CHANTIER_GPU_TPU.md).

## What RunuX does with a GPU today (G5, first step)

`kernel/x86_64/src/virtio_gpu.rs` drives QEMU's paravirtual GPU
(`-device virtio-gpu-pci`, virtio device 16, PCI id `1af4:1050`), polled:

- PCI enumeration finds the function; the kernel's own virtio transport
  (`kernel/x86_64/src/virtio.rs`, already used by virtio-blk, -net and -scsi)
  resets it and negotiates only `VIRTIO_F_VERSION_1` (no 3D, no EDID);
- `num_scanouts` is read from the device configuration and must be 1 to 16;
- control queue 0 is set up, and `VIRTIO_GPU_CMD_GET_DISPLAY_INFO` is sent
  twice with `VIRTIO_GPU_FLAG_FENCE` and two fence ids (1 and 2^32 + 2);
- each answer must be `RESP_OK_DISPLAY_INFO`, at least 408 bytes, carry the
  fence flag and its own fence id (`kcore::virtio_gpu::parse_display_info`,
  host-tested with short, unfenced, wrong-fence, error-type and bad-`enabled`
  answers); the two answers must agree, every descriptor must be back and
  closing the device must return every frame.

`scripts/x86_64_boot_test.sh` gives QEMU `xres=1024,yres=768` and requires the
line `scanout0=1024x768+0+0 enabled=true fences=2 ...` plus
`[GPU] PASS virtio_gpu_display_info`. With `xres=800,yres=600` instead the
kernel printed `800x600` and the script failed, so the size comes from the
device. Three boots in a row passed (2026-12-21, QEMU 10.2.1, SeaBIOS, 2 vCPUs).

Provenance: no external code. `virtio-drivers` (rcore-os, MIT/Apache) was not
imported: the kernel already had a tested virtio PCI transport and split
virtqueue, and adding the crate would have brought a second transport, a
second DMA allocator interface and a new dependency for one command. The
request and answer layouts follow the virtio 1.2 specification, section 5.7
[1]. The mini-kernel (commit `2813b68ac77f6dd72c9be60ac7c505f57c2efd7c`)
has no virtio-gpu driver, only the PCI id constant that RunuX already carries
in `driver_pci_core`.

## The 2D path, checked from the host (G5, second step)

2026-12-22. After GET_DISPLAY_INFO the kernel puts a frame of its own on the
display (`tests_gpu::virtio_gpu_2d`), at the size scanout 0 reports:

1. it allocates a 1024 x 768 x 4-byte framebuffer (768 contiguous frames) and
   fills it with a fixed pattern (`kcore::virtio_gpu::pattern`: each channel
   depends on both coordinates, so a transposed, shifted or mirrored copy
   does not match), then hashes it read back as R, G, B (FNV-1a 64);
2. `RESOURCE_CREATE_2D` (resource 1, `B8G8R8X8_UNORM`),
   `RESOURCE_ATTACH_BACKING` (three `virtio_gpu_mem_entry` of at most 1 MiB, so
   the scatter list is used), `SET_SCANOUT` (scanout 0, whole rectangle),
   `TRANSFER_TO_HOST_2D` and `RESOURCE_FLUSH`, each fenced with its own id;
   every answer must be `RESP_OK_NODATA` with that fence
   (`kcore::virtio_gpu::parse_nodata`);
3. a flush of resource 2, which does not exist, must be refused with
   `RESP_ERR_INVALID_RESOURCE_ID`, and the driver must report that refusal
   as an error when it expected OK; an empty scatter list is refused by the
   driver before anything is sent;
4. teardown: `SET_SCANOUT` with resource 0, `RESOURCE_DETACH_BACKING`,
   `RESOURCE_UNREF`, all OK, then a flush of the dropped resource must be
   refused; every descriptor is back and closing the device returns every
   frame, framebuffer included.

The request encoders and the answer check are host-tested against the field
order and sizes of virtio 1.2, section 5.7.6.8 (`command_encodings`,
`nodata_answers_are_checked`); the 1024 x 768 pattern hash
`0x14f1ba2d1ec2ee38` was computed by a separate Python implementation and is
asserted both in a host test and by `scripts/x86_64_boot_test.sh`, which also
requires every device answer above.

**Host-side check.** `scripts/virtio_gpu_screendump.sh` boots the kernel with
`gpu_hold` on its command line (it then runs only this test and halts with the
frame on the scanout), QEMU with `-display none` and a QMP socket. When the
guest prints its hash, the script asks QMP for a `screendump` (a P6 PPM),
hashes its pixel bytes, recomputes the pattern itself, and requires the three
hashes to be equal and zero differing pixels. Result, 2026-12-22, QEMU 10.2.1,
SeaBIOS, TCG, 2 vCPUs: **3 of 3 boots** with
`guest_fnv1a = screendump_fnv1a = pattern_fnv1a = 0x14f1ba2d1ec2ee38`,
`differing_pixels=0`. Negative control: a kernel that transferred only the
top half of the rectangle (temporary change, not committed) gave
`screendump_fnv1a=0x34bc9f76fb749b8c` and `differing_pixels=393216`
(exactly the bottom half), and the script failed; so the screendump shows what
the device received through TRANSFER_TO_HOST_2D, not the guest's memory.

Cost on the boot test: wall time of `scripts/x86_64_boot_test.sh` (ISO build
and QEMU, kernel already built), 7 boots each of main and of this change,
alternated, QEMU pinned to two host CPUs, on a shared and loaded machine:
main median 36.4 s (range 34.5 to 52.2 s), with the 2D path 34.7 s (33.6 to
58.7 s). The noise is far larger than the effect; the added test is not
measurable at this precision and stays well inside the script's 90 s limit.

Note for local runs: Debian/Ubuntu build virtio-gpu as a QEMU module
(`hw-display-virtio-gpu-pci.so`). A QEMU unpacked outside `/usr` needs
`QEMU_MODULE_DIR` pointing at its module directory, or the boot fails with
"'virtio-gpu-pci' is not a valid device model name".

What this is not: virtio-gpu in 2D mode is a framebuffer device. It has no
compute. Compute over virtio-gpu exists only with the host-side 3D back ends
(virglrenderer for OpenGL, Venus for Vulkan) [2], and then the guest must
run a full Mesa user-space driver (virgl or Venus) over the Linux DRM ioctl
interface.

## Is a compute path (virgl / Venus) within reach? (2026-12-22)

**What the host QEMU supports.** The QEMU used by the scripts (Ubuntu
`qemu-system-x86` 10.2.1) has no 3D device by itself: `virtio-gpu-gl-pci` and
the `egl-headless` display are in the separate package
`qemu-system-modules-opengl`, which needs `libvirglrenderer1` (1.2.0), and
Venus also needs `virgl_render_server` from `virgl-server`. None is installed
on this host; all three were fetched with `apt-get download` and unpacked
outside `/usr`, without root (`QEMU_MODULE_DIR` and `LD_LIBRARY_PATH` pointing
at them, `RENDER_SERVER_EXEC_PATH` at the render server). The user has
read-write access to the render nodes (`renderD128`, i915; `renderD129`,
nouveau). Vulkan drivers installed on the host: Intel (`hasvk` for this
Haswell GPU), NVK (nouveau), lavapipe (CPU) and others.

Measured with `scripts/virtio_gpu_screendump.sh` and `GPU_DEVICE` /
`GPU_QEMU_ARGS`, features read from QMP `x-query-virtio-status`, capability
sets from `VIRTIO_GPU_CMD_GET_CAPSET_INFO` sent by a temporary (not
committed) probe in the kernel:

| device | QEMU starts | features offered | capability sets | RunuX 2D path | screendump |
|---|---|---|---|---|---|
| `virtio-gpu-pci`, `-display none` | yes | EDID | none | all answers OK | equal, 3 of 3 |
| `virtio-gpu-gl-pci`, `-display egl-headless` | yes | VIRGL, CONTEXT_INIT, EDID | VIRGL v1 (308 bytes), VIRGL2 v2 (1408) | create, attach, scanout, transfer, flush OK; the flush of a missing resource is **accepted** (`RESP_OK_NODATA`), so the strict check fails there | QMP answers "no surface" (the scanout is a GL texture) |
| `virtio-gpu-gl-pci,venus=on,blob=on,hostmem=256M`, memfd guest memory | yes | VIRGL, CONTEXT_INIT, RESOURCE_BLOB, EDID | VIRGL, VIRGL2 and **VENUS** (id 4, 160 bytes) | as above | as above |

So the host side of a Vulkan compute path exists and starts here: QEMU
counts the Venus capability set only when virglrenderer reports a non-zero
size for it, which it did (160 bytes). This shows that Venus is configured and
answers; it does not show that a Vulkan device works behind it: which host
Vulkan driver the render server would pick was not determined, and no Vulkan
command was sent.

**What is missing, all on the guest side.** A guest uses Venus by running
Mesa's Venus Vulkan driver, which talks to the kernel through the Linux
virtio-gpu DRM interface (`DRM_IOCTL_VIRTGPU_*`: GETPARAM, GET_CAPS,
CONTEXT_INIT, RESOURCE_CREATE_BLOB, MAP, EXECBUFFER with fences, WAIT) on a
`/dev/dri/renderD*` node. RunuX would need:

1. in the driver: negotiate `VIRGL`, `CONTEXT_INIT` and `RESOURCE_BLOB`;
   `GET_CAPSET_INFO`/`GET_CAPSET`; `CTX_CREATE` with the Venus context type,
   `CTX_ATTACH_RESOURCE`, `SUBMIT_3D` (the Venus command stream is opaque to
   the kernel), `RESOURCE_CREATE_BLOB` and `RESOURCE_MAP_BLOB` (host memory
   mapped through the device's shared-memory region, PCI BAR 4 with
   `hostmem`), and fences per context ring; probably interrupts instead of
   polling;
2. in the Linux layer: a DRM render node with those ioctls, `mmap` of blob
   resources, and sync file descriptors or fence waits;
3. in user space: Mesa's Venus driver and the Vulkan loader, built for
   RunuX's Linux ABI (dynamic linking, threads, `dlopen` of the ICD), plus a
   compute program; then compare its results with `kcore::int8` as G4 does.

Each of the three is larger than the 2D path (the DRM layer and Mesa
especially); the device commands of step 1 are the smallest part and could
be host-tested like the 2D encoders. The virgl (OpenGL) route needs the same
DRM layer and Mesa's virgl Gallium driver and gives only OpenGL compute
shaders, so Venus is the one worth aiming at. Verdict below: "possible with
large effort", now with the host side shown to start on this machine.

## What this host has

Measured 2026-12-21 without root, from the PCI, IOMMU and loaded-module
listings the kernel exposes to users:

| item | value |
|---|---|
| CPU | a Haswell-class laptop CPU with VT-x and KVM |
| GPUs | an integrated Intel GPU, and a Kepler-class (GK104) NVIDIA laptop GPU on an MXM module, driven by `nouveau` |
| NVIDIA proprietary driver | not installed |
| IOMMU | VT-d active |
| NVIDIA GPU's IOMMU group | the GPU, its audio function and the PCIe root port above them, nothing else |
| VFIO | not loaded |
| Mesa | 26.2, with the NVK Vulkan driver |
| Other accelerators | none |

The other accelerators of the project (a shared Tesla T4 on a cloud VM, and
recent RTX cards) were not used here. No cloud resource was started for this
document.

## What passthrough (VFIO) would need, and what it would give

VFIO hands a whole PCI device, with its IOMMU group, to a user-space program
such as QEMU [3]. On this host that means: unbind the GPU and its audio function
from `nouveau` and `snd_hda_intel`, bind them to `vfio-pci` (root needed:
not done here), and start QEMU with `-device vfio-pci,host=<GPU address>`. The
group is usable in principle (the only other member is the PCIe root port,
which may stay with its own driver). Known risk, not tested: on laptop MXM
GPUs the video BIOS often comes from ACPI rather than from the card's option
ROM, and passthrough of such GPUs frequently needs a ROM file extracted by hand.

What it would give RunuX: a real NVIDIA PCI function in the guest, with
nothing to drive it. VFIO moves the device, not the driver. Everything below
would still have to be written inside RunuX.

## What a GPU compute driver needs

For any NVIDIA GPU, compute means at least: memory management (VRAM and the
GPU's own page tables), engine initialisation including the graphics/compute
context-switch microcode, command submission through channels and push
buffers, fences, and a compiler from a kernel language to the GPU's machine
code (the ISA is not documented by NVIDIA; nouveau and Mesa reverse-engineered
it). By generation:

- **Kepler (this host's GK104):** the last NVIDIA generation that an open
  driver can bring up without NVIDIA-signed firmware: from Maxwell 2 on,
  firmware must be signed by NVIDIA, and nouveau cannot reclock GM20x, GP10x
  or GV100 [4][5]. NVK, Mesa's Vulkan driver, advertises Kepler since Mesa
  25.2, limited to Vulkan 1.2 and described as poorly tested [6][7]. So an
  open compute path exists for this card **on Linux**: kernel `nouveau` plus
  Mesa NVK (Vulkan compute shaders). Not tried here. NVIDIA's own stack for
  Kepler ends with the 470 legacy driver branch [8].
- **Turing and later (the T4, the RTX cards):** the driver must load NVIDIA's
  GSP firmware (tens of megabytes of signed binary) onto the GPU's RISC-V
  processor and talk to it over an RPC protocol tied to the firmware version
  [5][9]. Linux's new Rust driver nova targets exactly this; its
  documentation describes firmware boot (FSP, FWSEC, Falcon, VBIOS) and no
  compute submission yet [10].

A RunuX port of either path means writing the kernel part (the equivalent of
nouveau's `nvkm` plus a DRM-like submission interface) and running Mesa's NVK
as a Linux user program on top of it. Both are each several times the size of
the whole RunuX kernel (`kernel/x86_64/src` is about 11 000 lines). That is
the "large effort" of the table below, and for Turing+ it would still depend
on NVIDIA's firmware blob and its ABI changes.

## What a TPU VM offers

A Cloud TPU VM is a Linux VM on a host attached to TPU chips, with root
access; user code reaches the chips through Google's TPU runtime (libtpu,
loaded by JAX/PyTorch-XLA/PJRT) [11]. The TPU's register interface is not
public, and the TPU is not offered to a custom guest kernel. RunuX can
therefore use a TPU only as G4 does: send work to a service on a TPU VM.
TPU VMs are paid; none was started.

## Offload through the host: what the path costs (G4b)

2026-12-22, details in [G4_OFFLOAD.md](G4_OFFLOAD.md#g4b-larger-shapes-a-multi-threaded-server-and-the-guests-other-cpus).
The only way from RunuX to an accelerator is a service on the host, so the
question for every GPU or TPU plan is what the trip costs. Measured with the
host CPU as the server (7 alternated boots per variant, 24 of 24 boots
bit-exact up to 512 x 512 x 512, digests recomputed on the host):

- UDP through QEMU's user network carries 34 to 39 MB/s, about 36-40 µs per
  1.4 KB datagram in the guest, plus about 120 µs per round trip once the
  vCPU and QEMU's I/O thread have a host CPU each (about 1 ms when they share
  one, as in G4).
- At host load 1.8-3.5, offload to the host CPU beats the guest's
  single-CPU `kcore` from 256 x 256 x 256 (0.72-0.80 of the local time with
  6 server threads; already 0.81-0.98 with one), and the guest's four CPUs
  from 448. At 192 the noise is as large as the difference.
- On a loaded host (load 7-16, 7 alternated boots, all bit-exact) the
  transport fell to 16-17 MB/s (about 80 µs per datagram): offload with 6
  threads is slower at 256 x 256 x 256 (1.55 of the local time, range
  1.07-1.82) and faster at 512 x 512 x 512 in 6 of 7 boots (0.90, range
  0.82-1.14). The crossover point depends on host load.
- These wins come from faster host code (AVX2, 30-50 ms for a 512-cube on one
  host thread against 129 ms in the guest) and more host cores. The
  transport of a 512-cube alone is 46 ms; a guest product as fast as the
  host's single thread would beat offload at every shape measured.

**What a real accelerator changes:** it removes the server's compute
(microseconds for these shapes on a T4), not the transport. On this path an
infinitely fast GPU would beat the guest's current single-CPU code from
between 128 and 192, its four CPUs from between 256 and 320, and a guest
product as fast as the host's only from about 790 (extrapolated). The
accelerator plan therefore depends first on the transport: a shared-memory
ring or virtio-vsock (moderate effort, below) instead of UDP through slirp,
and, on the present path, a larger receive ring and asynchronous transmit in
RunuX's virtio-net driver. A TPU, reached over the network from a TPU VM,
needs still larger products per request. Nothing was run on a GPU, TPU or
paid resource.

## Verdict per milestone

| milestone | verdict | why |
|---|---|---|
| G1 CPU inference on RunuX | done | stories15M, same text as Linux ([CHANTIER_GPU_TPU.md](CHANTIER_GPU_TPU.md)) |
| G2/G3 integer kernels and proofs | possible now | CPU only; G2 and part of G3 are in `kcore::int8` and `specs/aeneas` |
| G4 offload to a **real GPU** through the host | possible now; pays only for large products until the transport changes | replace the CPU server of [G4_OFFLOAD.md](G4_OFFLOAD.md) by a GPU one on a host with a working driver (T4 or RTX, after reservation; on this host NVK/Vulkan, untested). RunuX does not change. G4b: on the UDP path (34-39 MB/s at host load 1.8-3.5) offload to the host CPU wins from 256 x 256 x 256 against the guest's one-CPU `kcore`, and only from about 512 at host load 7-16 (16-17 MB/s); with an infinitely fast GPU the transport alone would set the threshold, between 128 and 192 against that code, about 790 against a local product as fast as the host's |
| G4 offload to a TPU | possible now, paid | same protocol, server on a TPU VM via JAX/PJRT; needs the owner's approval to launch |
| G4 over virtio-vsock or shared memory instead of UDP | possible with moderate effort; the prerequisite for any accelerator gain on mid-size products | a new virtio device driver in RunuX, on the transport used here |
| G5 virtio-gpu 2D (resources, transfer, fence, zeroing on release) | done, except zeroing | discovery, fenced GET_DISPLAY_INFO, and the 2D path above with the host screendump equal to the guest pattern (3 of 3 boots); zeroing a released resource is not checked yet |
| G5 compute through virtio-gpu (Venus/virgl) | possible with large effort | host side starts here (QEMU with the opengl modules unpacked without root, Venus capability set offered, see above); missing: 3D/blob commands in the driver, a DRM render node in RunuX's Linux layer, and Mesa's Venus driver running on RunuX |
| G6 DMA isolation (IOMMU in RunuX, emulated VT-d) | possible with large effort | QEMU emulates `intel-iommu`; the mini-kernel's `iommu_vtd` is an in-memory model with known defects (CHANTIER_GPU_TPU.md), so it is to be written |
| RunuX drives this host's Kepler GPU (VFIO + own driver) | not realistic | possible in principle without NVIDIA firmware, but it is a nouveau+NVK-sized port for a 2014 laptop GPU |
| RunuX drives a Turing+ GPU (T4, RTX) | not realistic | needs NVIDIA's signed GSP firmware and its versioned RPC; Linux's own Rust driver for it (nova) documents firmware boot, not compute |
| RunuX drives a TPU | not realistic | no public interface; the TPU is only reachable through Google's runtime on a TPU VM |
| G7 follow nova | watch only | outside RunuX |

## Sources

1. Virtio 1.2 specification, section 5.7 "GPU Device": https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html
2. Mesa, Venus (Vulkan over virtio-gpu): https://docs.mesa3d.org/drivers/venus.html
3. Linux kernel documentation, VFIO: https://docs.kernel.org/driver-api/vfio.html
4. Nouveau project page (reclocking and signed firmware): https://nouveau.freedesktop.org/
5. LWN, "Nouveau in the times of firmware" (2022): https://lwn.net/Articles/910343/ ; Linux Plumbers 2022 slides: https://linuxplumbersconf.org/event/16/contributions/1202/attachments/992/1919/nouveau%20in%20the%20times%20of%20firmware.pdf
6. Mesa documentation, NVK: https://docs.mesa3d.org/drivers/nvk.html
7. Collabora, "Mesa 25.2 brings new hardware support for nouveau users": https://collabora.com/news-and-blog/news-and-events/mesa-25.2-brings-new-hardware-support-for-nouveau-users.html
8. NVIDIA, legacy GPU support (470 is the last branch for Kepler): https://nvidia.com/en-us/drivers/unix/legacy-gpu
9. NVIDIA driver README, GSP firmware: https://download.nvidia.com/XFree86/Linux-x86_64/575.64/README/gsp.html
10. Linux kernel documentation, nova: https://docs.kernel.org/gpu/nova/index.html
11. Google Cloud, TPU architecture: https://docs.cloud.google.com/tpu/docs/system-architecture

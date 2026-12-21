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

Note for local runs: Debian/Ubuntu build virtio-gpu as a QEMU module
(`hw-display-virtio-gpu-pci.so`). A QEMU unpacked outside `/usr` needs
`QEMU_MODULE_DIR` pointing at its module directory, or the boot fails with
"'virtio-gpu-pci' is not a valid device model name".

What this is not: virtio-gpu in 2D mode is a framebuffer device. It has no
compute. Compute over virtio-gpu exists only with the host-side 3D back ends
(virglrenderer for OpenGL, Venus for Vulkan) [2], and then the guest must
run a full Mesa user-space driver (virgl or Venus) over the Linux DRM ioctl
interface. The QEMU build used here has no `virtio-gpu-gl` module.

## What this host has

Measured 2026-12-21 with `lspci -nn`, `/sys/kernel/iommu_groups`,
`/sys/class/iommu`, `lsmod`, `/proc/cpuinfo` and `dpkg -l`, without root:

| item | value |
|---|---|
| CPU | Intel Core i7-4930MX (Haswell, 4 cores / 8 threads), `vmx`, `/dev/kvm` present |
| GPUs | Intel HD 4600 (`8086:0416`, `i915`) and NVIDIA Quadro K3100M (`10de:11b6`, GK104 Kepler, MXM laptop module), driven by `nouveau` |
| NVIDIA proprietary driver | not installed (no `/dev/nvidia*`) |
| IOMMU | VT-d active (`dmar0`, `dmar1`, 19 IOMMU groups) |
| K3100M IOMMU group 2 | root port `00:01.0`, GPU `01:00.0`, its audio function `01:00.1` |
| VFIO | not loaded (no `/dev/vfio`) |
| Mesa | 26.2.4, with the NVK Vulkan driver (`nouveau_icd.json`) |
| Other accelerators | none (no `/dev/accel`, no `/dev/kfd`) |

The other machines of the project are documented elsewhere and were not used
here: the shared Tesla T4 on a Compute Engine VM, and RTX 5090/5080 cards used
by xLayerStoRm. No cloud resource was started for this document.

## What passthrough (VFIO) would need, and what it would give

VFIO hands a whole PCI device, with its IOMMU group, to a user-space program
such as QEMU [3]. On this host that means: unbind `01:00.0` and `01:00.1`
from `nouveau` and `snd_hda_intel`, bind them to `vfio-pci` (root needed:
not done here), and start QEMU with `-device vfio-pci,host=01:00.0`. The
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

## Verdict per milestone

| milestone | verdict | why |
|---|---|---|
| G1 CPU inference on RunuX | done | stories15M, same text as Linux ([CHANTIER_GPU_TPU.md](CHANTIER_GPU_TPU.md)) |
| G2/G3 integer kernels and proofs | possible now | CPU only; G2 and part of G3 are in `kcore::int8` and `specs/aeneas` |
| G4 offload to a **real GPU** through the host | possible now | replace the CPU server of [G4_OFFLOAD.md](G4_OFFLOAD.md) by a GPU one on a host with a working driver (T4 or RTX, after reservation; on this host NVK/Vulkan, untested). RunuX does not change |
| G4 offload to a TPU | possible now, paid | same protocol, server on a TPU VM via JAX/PJRT; needs the owner's approval to launch |
| G4 over virtio-vsock or shared memory instead of UDP | possible with moderate effort | a new virtio device driver in RunuX, on the transport used here |
| G5 virtio-gpu 2D (resources, transfer, fence, zeroing on release) | possible now | first step done above (discovery, negotiation, control queue, fenced GET_DISPLAY_INFO); the rest is more commands on the same queue |
| G5 compute through virtio-gpu (Venus/virgl) | possible with large effort | needs a QEMU with virglrenderer, a DRM-compatible virtio-gpu interface in RunuX's Linux layer, and Mesa's Venus driver running on RunuX |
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

//! Hardware-independent kernel logic. The kernel runs this code, and
//! `cargo test -p kcore` exercises the same code on the host.
#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod bitmap;
pub mod elf;
pub mod funnel;
pub mod udp;
pub mod icmp;
pub mod heap;
pub mod klog;
pub mod logring;
pub mod queue;
pub mod ramfs;
pub mod usermem;
pub mod cow;
pub mod pagecache;
pub mod signal;
pub mod timer;
pub mod workq;
pub mod acpi;
pub mod smp;
pub mod virtio;
pub mod virtio_gpu;
pub mod linux;
pub mod dhcp;
pub mod gpt;
pub mod scsi;
pub mod int8;
pub mod job;
pub mod random;
pub mod seccomp;
pub mod ticket;

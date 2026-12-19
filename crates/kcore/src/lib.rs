//! Hardware-independent kernel logic. The kernel runs this code, and
//! `cargo test -p kcore` exercises the same code on the host.
#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod bitmap;
pub mod heap;
pub mod logring;
pub mod queue;
pub mod ramfs;

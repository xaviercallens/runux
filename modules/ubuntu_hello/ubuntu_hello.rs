// SPDX-License-Identifier: GPL-2.0

//! Rust "hello" module for a stock Ubuntu kernel (TODO X4).
//!
//! Based on the Rust-for-Linux out-of-tree module template
//! (<https://github.com/Rust-for-Linux/rust-out-of-tree-module>).

use kernel::prelude::*;

module! {
    type: UbuntuHello,
    name: "ubuntu_hello",
    authors: ["RunuX contributors"],
    description: "Rust hello module for a load/unload test",
    license: "GPL",
    params: {
        inject_warning: u8 {
            default: 0,
            description: "Set to 1 to raise a WARN at load time (negative control of the test)",
        },
    },
}

struct UbuntuHello {
    numbers: KVec<i32>,
}

impl kernel::Module for UbuntuHello {
    fn init(_module: &'static ThisModule) -> Result<Self> {
        // A heap allocation, so that each cycle also allocates and frees.
        let mut numbers = KVec::new();
        numbers.push(72, GFP_KERNEL)?;
        numbers.push(108, GFP_KERNEL)?;
        numbers.push(200, GFP_KERNEL)?;

        kernel::warn_on!(*module_parameters::inject_warning.value() == 1);
        pr_info!("loaded\n");

        Ok(UbuntuHello { numbers })
    }
}

impl Drop for UbuntuHello {
    fn drop(&mut self) {
        pr_info!("unloaded, numbers were {:?}\n", self.numbers);
    }
}

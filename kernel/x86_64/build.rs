use std::{env, path::PathBuf, process::Command};

/// Compile the C comparison functions with flags matching the kernel build:
/// freestanding, no red zone, no SSE (the Rust target is soft-float).
fn main() {
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let obj = out.join("twins.o");
    let cc = env::var("CC").unwrap_or_else(|_| "gcc".into());
    let status = Command::new(&cc)
        .args(["-O2", "-ffreestanding", "-fno-pie", "-fno-stack-protector", "-mno-red-zone"])
        .args(["-mgeneral-regs-only", "-fno-asynchronous-unwind-tables", "-Wall", "-Werror"])
        // Same branch alignment as the Rust side (.cargo/config.toml).
        .arg("-Wa,-mbranches-within-32B-boundaries")
        .args(["-c", "c/twins.c", "-o"])
        .arg(&obj)
        .status()
        .expect("failed to run the C compiler");
    assert!(status.success(), "C compile failed");
    println!("cargo:rustc-link-arg={}", obj.display());
    println!("cargo:rerun-if-changed=c/twins.c");
    println!("cargo:rerun-if-env-changed=CC");
}

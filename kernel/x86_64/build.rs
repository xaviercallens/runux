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
    build_user_program(&cc, &out);
    build_linux_program(&cc, &out, "user/linux.c", "linux.elf", "RUNUX_LINUX_ELF");
    build_linux_program(&cc, &out, "user/random.c", "random.elf", "RUNUX_RANDOM_ELF");
    let selftest = "../../bench/user/kselftest_lite.c";
    build_linux_program(&cc, &out, selftest, "kselftest_lite.elf", "RUNUX_KSELFTEST_ELF");
    let seccomp = "../../bench/user/seccomp_lite.c";
    build_linux_program(&cc, &out, seccomp, "seccomp_lite.elf", "RUNUX_SECCOMP_ELF");
    let server = "../../bench/user/udp_server.c";
    build_linux_program(&cc, &out, server, "udp_server.elf", "RUNUX_UDPSERVER_ELF");
    let klog = "../../bench/user/klog_test.c";
    build_linux_program(&cc, &out, klog, "klog_test.elf", "RUNUX_KLOG_ELF");
    // The benchmark binary that also runs on Linux (scripts/bench/linux_compare.sh).
    let bench = "../../bench/user/lmbench_lite.c";
    build_linux_program(&cc, &out, bench, "lmbench_lite.elf", "RUNUX_LMBENCH_ELF");
}

/// Link user/init.c into a static ELF64 executable that the kernel embeds
/// (`env!("RUNUX_USER_ELF")`) and loads into a ring-3 address space.
fn build_user_program(cc: &str, out: &std::path::Path) {
    let elf = out.join("init.elf");
    let status = Command::new(cc)
        .args(["-O2", "-ffreestanding", "-fno-pie", "-no-pie", "-nostdlib", "-static"])
        .args(["-mno-red-zone", "-mgeneral-regs-only", "-fno-stack-protector", "-fcf-protection=none"])
        .args(["-fno-asynchronous-unwind-tables", "-fno-tree-loop-distribute-patterns"])
        .args(["-Wall", "-Werror", "-s", "-Wl,--build-id=none", "-Wl,-z,max-page-size=4096"])
        .args(["-Wl,-T,user/user.ld", "user/init.c", "-o"])
        .arg(&elf)
        .status()
        .expect("failed to run the C compiler");
    assert!(status.success(), "user program build failed");
    println!("cargo:rustc-env=RUNUX_USER_ELF={}", elf.display());
    println!("cargo:rerun-if-changed=user/init.c");
    println!("cargo:rerun-if-changed=user/user.ld");
}

/// Build `source` as an ordinary static, freestanding Linux executable, with
/// the toolchain's default layout. The same file runs on Linux.
fn build_linux_program(cc: &str, out: &std::path::Path, source: &str, name: &str, var: &str) {
    let elf = out.join(name);
    let status = Command::new(cc)
        .args(["-O2", "-ffreestanding", "-fno-pie", "-no-pie", "-nostdlib", "-static"])
        .args(["-fno-stack-protector", "-fno-tree-loop-distribute-patterns"])
        .args(["-fno-asynchronous-unwind-tables", "-Wall", "-Werror", "-s", "-Wl,--build-id=none"])
        .args([source, "-o"])
        .arg(&elf)
        .status()
        .expect("failed to run the C compiler");
    assert!(status.success(), "Linux test program build failed");
    println!("cargo:rustc-env={var}={}", elf.display());
    println!("cargo:rerun-if-changed={source}");
}

// In-kernel capability test runner. Each case is one benchmark capability
// (see docs/BENCHMARK.md). Results go to the serial console as
//   [CAP] C05 PASS physical_frame_allocator
// and one summary line:
//   [SUMMARY] total=18 passed=N failed=M

pub struct Case {
    pub id: &'static str,
    pub name: &'static str,
    pub run: fn() -> bool,
}

/// Run every case in order. Returns (passed, failed).
pub fn run_all(cases: &[Case]) -> (usize, usize) {
    let mut passed = 0;
    for case in cases {
        let ok = (case.run)();
        if ok {
            passed += 1;
        }
        kprintln!(
            "[CAP] {} {} {}",
            case.id,
            if ok { "PASS" } else { "FAIL" },
            case.name
        );
    }
    let total = cases.len();
    kprintln!("[SUMMARY] total={} passed={} failed={}", total, passed, total - passed);
    (passed, total - passed)
}

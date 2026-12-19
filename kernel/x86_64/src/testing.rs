// In-kernel capability test runner. Each case is one benchmark capability
// (see docs/BENCHMARK.md). Results go to the serial console as
//   [CAP] C05 PASS physical_frame_allocator
// and one summary line:
//   [SUMMARY] total=18 passed=N failed=M

pub struct Case {
    pub id: &'static str,
    pub name: &'static str,
    /// None = capability not implemented yet (reported TODO, scored as failed).
    pub run: Option<fn() -> bool>,
}

/// Run every case in order. Returns (passed, failed).
pub fn run_all(cases: &[Case]) -> (usize, usize) {
    let mut passed = 0;
    for case in cases {
        let status = match case.run {
            Some(run) if run() => {
                passed += 1;
                "PASS"
            }
            Some(_) => "FAIL",
            None => "TODO",
        };
        kprintln!("[CAP] {} {} {}", case.id, status, case.name);
    }
    let total = cases.len();
    kprintln!("[SUMMARY] total={} passed={} failed={}", total, passed, total - passed);
    (passed, total - passed)
}

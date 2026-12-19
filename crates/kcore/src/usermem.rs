//! Checks on addresses supplied by user code. Mirrors
//! `specs/lean4/RunuxSpec/UserMode.lean`.

/// `rangeOk`: `[ptr, ptr + len)` lies in `[base, top]`, without computing
/// `ptr + len` (which can wrap).
pub fn range_ok(base: u64, top: u64, ptr: u64, len: u64) -> bool {
    base <= ptr && ptr <= top && len <= top - ptr
}

/// `sysReturn`: may the kernel resume user code at `rip` with stack `rsp`?
pub fn sys_return_ok(base: u64, top: u64, rip: u64, rsp: u64) -> bool {
    base <= rip && rip < top && rsp <= top
}

/// `PagesOk`: every page from the first to the last byte satisfies `page_ok`,
/// which receives the page-aligned address. The range must already have passed
/// `range_ok`.
pub fn pages_ok(ptr: u64, len: u64, mut page_ok: impl FnMut(u64) -> bool) -> bool {
    if len == 0 {
        return true;
    }
    let Some(last) = ptr.checked_add(len - 1) else {
        return false;
    };
    (ptr / 4096..=last / 4096).all(|vpn| page_ok(vpn * 4096))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = 0x4000_0000;
    const TOP: u64 = 0x8000_0000;

    #[test]
    fn range_accepts_exactly_user_buffers() {
        assert!(range_ok(BASE, TOP, BASE, TOP - BASE));
        assert!(range_ok(BASE, TOP, TOP, 0));
        assert!(!range_ok(BASE, TOP, TOP, 1));
        assert!(!range_ok(BASE, TOP, BASE - 1, 1));
        assert!(!range_ok(BASE, TOP, 0x10_0000, 8));
    }

    #[test]
    fn range_rejects_wrap_around() {
        // `ptr + len` wraps to 0x10, which a naive check would accept.
        assert!(!range_ok(BASE, TOP, BASE, u64::MAX - BASE + 0x11));
        assert!(!range_ok(BASE, TOP, 0xFFFF_FFFF_FFFF_FFF0, 0x20));
    }

    #[test]
    fn sys_return_refuses_kernel_and_non_canonical_targets() {
        assert!(sys_return_ok(BASE, TOP, BASE, TOP));
        assert!(sys_return_ok(BASE, TOP, TOP - 1, 0));
        assert!(!sys_return_ok(BASE, TOP, 0x10_0000, TOP));
        assert!(!sys_return_ok(BASE, TOP, TOP, TOP));
        assert!(!sys_return_ok(BASE, TOP, 0x8000_0000_0000, TOP));
        assert!(!sys_return_ok(BASE, TOP, BASE, TOP + 1));
    }

    #[test]
    fn every_covering_page_is_checked() {
        let mapped = |page: u64| page == BASE;
        assert!(pages_ok(BASE + 4095, 1, mapped));
        assert!(!pages_ok(BASE + 4095, 2, mapped));
        assert!(!pages_ok(BASE, 8192, mapped));
        assert!(pages_ok(BASE + 4096, 0, mapped));
    }
}

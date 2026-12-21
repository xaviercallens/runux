// SPDX-License-Identifier: GPL-2.0-only
// Private file mappings through a small page cache (`kcore::pagecache`). The
// first `mmap` of a page reads it into a frame that the cache keeps; every
// mapping of that page then shares the frame read-only, copy-on-write when the
// mapping is writable, as Linux maps its page cache (mm/filemap.c). A write
// through a mapping copies the page (`AddressSpace::break_cow`: the cache's
// reference keeps the count above one), so the file never changes.
//
// The cache holds one frame reference per entry. It drops the entries of a
// handle when the handle closes, and those of a file when the file is written
// or truncated; mappings keep their own references until munmap or exit.

use super::{fs_errno, io, Io, PAGE};
use crate::frames;
use crate::uspace::AddressSpace;
use kcore::linux::errno;
use kcore::pagecache::PageCache;
use kcore::ramfs::RamFs;

/// Pages the cache holds at most (1 MiB of file data).
const SLOTS: usize = 256;

pub(super) type Cache = PageCache<SLOTS>;

/// Access of a mapping: (ring 3 may access, private-writable, executable).
pub(super) type Access = (bool, bool, bool);

/// A new frame with page `index` of `handle`, zero after the end of the file.
/// Moves the handle's offset.
fn read_page(fs: &mut RamFs, handle: usize, index: u64) -> Result<u64, u64> {
    let frame = frames::alloc().ok_or(errno::ENOMEM)?;
    // SAFETY: a fresh frame is identity-mapped and nobody else refers to it.
    let page = unsafe { core::slice::from_raw_parts_mut(frame as *mut u8, PAGE as usize) };
    match fs.seek(handle, (index * PAGE) as usize).and_then(|()| fs.read(handle, page)) {
        Ok(n) => {
            page[n..].fill(0);
            Ok(frame)
        }
        Err(e) => {
            frames::free(frame);
            Err(fs_errno(e))
        }
    }
}

/// Map `pages` pages of the file open as `handle`, from the page-aligned
/// `offset`, at the unmapped `start`. Pages wholly past the end of the file
/// are fresh zero pages. On failure nothing stays mapped or cached.
pub(super) fn map(space: &AddressSpace, handle: usize, start: u64, pages: u64, offset: u64, access: Access) -> Result<(), u64> {
    let (user, write, exec) = access;
    io(|io| {
        let Io { fs, cache, .. } = io;
        let fs = fs.as_mut().ok_or(errno::EBADF)?;
        let (inode, size, at) = fs.stat(handle).map_err(fs_errno)?;
        let (first, held) = (offset / PAGE, (size as u64).div_ceil(PAGE));
        let mut missed = false;
        let mut result = Ok(());
        for k in 0..pages {
            let (vaddr, index) = (start + k * PAGE, first + k);
            let mapped = if index >= held {
                space.map_zero(vaddr, user, write, exec).then_some(()).ok_or(errno::ENOMEM)
            } else {
                let cached = cache.get(handle, index).filter(|&f| frames::share(f));
                missed |= cached.is_none();
                cached.map_or_else(|| read_page(fs, handle, index), Ok).and_then(|frame| {
                    if space.map_frame(vaddr, frame, user, write, exec) {
                        Ok(())
                    } else {
                        frames::free(frame);
                        Err(errno::ENOMEM)
                    }
                })
            };
            if let Err(e) = mapped {
                space.unmap(start, k);
                result = Err(e);
                break;
            }
        }
        if missed {
            // Cannot fail: `at` is the handle's own offset.
            let _ = fs.seek(handle, at);
        }
        result?;
        // Only a mapping that succeeded leaves pages in the cache.
        if missed {
            for k in 0..pages.min(held.saturating_sub(first)) {
                let index = first + k;
                if cache.get(handle, index).is_some() {
                    continue;
                }
                if let Some((frame, _)) = space.frame_of(start + k * PAGE) {
                    if frames::share(frame) && !cache.insert(handle, inode, index, frame) {
                        frames::free(frame);
                    }
                }
            }
        }
        Ok(())
    })
}

/// `handle` is being closed: give back the frames cached for it.
pub(super) fn closed(cache: &mut Cache, handle: usize) {
    cache.remove_handle(handle, frames::free);
}

/// The file open as `handle` was written or truncated: its cached pages are
/// stale. Mappings made before keep the pages they had.
pub(super) fn changed(io: &mut Io, handle: usize) {
    if io.cache.is_empty() {
        return;
    }
    if let Some(Ok((inode, _, _))) = io.fs.as_mut().map(|fs| fs.stat(handle)) {
        io.cache.remove_inode(inode, frames::free);
    }
}

fn cached_pages() -> usize {
    io(|io| io.cache.len())
}

// ---- selftest ----------------------------------------------------------

const TEST_FILE: &str = "/tmp/pagecache";
const TEST_SIZE: usize = 2 * PAGE as usize + 100;

fn pattern(i: usize) -> u8 {
    (i * 7 + 1) as u8
}

/// Create the test file and open it; None if the filesystem refuses.
fn test_file() -> Option<usize> {
    io(|io| {
        let fs = io.fs.get_or_insert_with(RamFs::new);
        fs.create(TEST_FILE).ok()?;
        let h = fs.open(TEST_FILE).ok()?;
        let mut chunk = [0u8; 256];
        let mut done = 0;
        while done < TEST_SIZE {
            let n = chunk.len().min(TEST_SIZE - done);
            chunk[..n].iter_mut().enumerate().for_each(|(i, b)| *b = pattern(done + i));
            fs.write(h, &chunk[..n]).ok()?;
            done += n;
        }
        Some(h)
    })
}

fn byte(space: &AddressSpace, vaddr: u64) -> Option<u8> {
    let mut b = [0];
    space.copy_from_user(vaddr, 1, &mut b).map(|_| b[0])
}

/// Whether the mapping at `at` of pages from `first` shows the file.
fn shows_file(space: &AddressSpace, at: u64, first: u64, pages: u64) -> bool {
    let mut page = [0u8; PAGE as usize];
    (0..pages).all(|k| {
        let from = ((first + k) * PAGE) as usize;
        space.copy_from_user(at + k * PAGE, PAGE, &mut page).is_some()
            && page.iter().enumerate().all(|(i, &b)| b == if from + i < TEST_SIZE { pattern(from + i) } else { 0 })
    })
}

/// Take every free frame, chained through their first words.
fn drain() -> u64 {
    let mut head = 0;
    while let Some(frame) = frames::alloc() {
        // SAFETY: a fresh, identity-mapped, unshared frame.
        unsafe { (frame as *mut u64).write_volatile(head) };
        head = frame;
    }
    head
}

/// Give back up to `n` frames of the chain (all for `usize::MAX`); returns the rest.
fn refill(mut head: u64, n: usize) -> u64 {
    for _ in 0..n {
        if head == 0 {
            break;
        }
        // SAFETY: `head` is a frame owned by the chain.
        let next = unsafe { (head as *const u64).read_volatile() };
        frames::free(head);
        head = next;
    }
    head
}

/// Sharing, copy-on-write, invalidation, a failed mapping and release, checked
/// on page tables and frame counts. `program` is any static Linux executable
/// (for an address space). Leaves no file, frame or cache entry behind.
pub fn selftest(program: &[u8]) -> bool {
    let free = frames::free_count();
    if cached_pages() != 0 {
        return false;
    }
    let Ok((space, _, _)) = crate::uspace::load_linux(program, &[b"pc"], &[]) else {
        return false;
    };
    let Some(h) = test_file() else {
        space.destroy();
        return false;
    };
    let rw = (true, true, false);
    let page = |k: u64| super::MMAP_LO + k * PAGE;
    let ok = (|| {
        let refs = |at: u64| space.frame_of(at).map(|(f, _)| frames::refs(f));
        // Two mappings of 3 file pages and one past the end.
        map(&space, h, page(0), 4, 0, rw).ok()?;
        let one = frames::free_count();
        map(&space, h, page(4), 4, 0, rw).ok()?;
        let shared = (0..3).all(|k| space.frame_of(page(k)).is_some_and(|(f, w)| !w && Some((f, w)) == space.frame_of(page(4 + k))))
            && (0..3).all(|k| refs(page(k)) == Some(3))
            && space.frame_of(page(3)).map(|f| f.0) != space.frame_of(page(7)).map(|f| f.0)
            && refs(page(3)) == Some(1)
            && one - frames::free_count() == 1 // the zero page only
            && cached_pages() == 3
            && shows_file(&space, page(0), 0, 4)
            && shows_file(&space, page(4), 0, 4);
        // A write copies; the file, the cache and the other mapping keep theirs.
        let f0 = space.frame_of(page(0))?.0;
        let cow = space.copy_to_user(page(4), &[0xEE])
            && space.frame_of(page(4))?.0 != f0
            && byte(&space, page(4)) == Some(0xEE)
            && frames::refs(f0) == 2
            && shows_file(&space, page(0), 0, 1)
            && io(|io| io.cache.get(h, 0)) == Some(f0)
            && cached_pages() == 3;
        // A mapping at an offset shares the cached page.
        map(&space, h, page(8), 1, PAGE, (true, false, false)).ok()?;
        let offset = space.frame_of(page(8)) == space.frame_of(page(1)) && refs(page(1)) == Some(4);
        // Writing the file drops its pages from the cache; old mappings keep theirs.
        io(|io| {
            let fs = io.fs.as_mut()?;
            fs.seek(h, 0).ok()?;
            fs.write(h, b"Q").ok()?;
            changed(io, h);
            Some(())
        })?;
        let dropped = cached_pages() == 0 && frames::refs(f0) == 1 && refs(page(1)) == Some(3);
        map(&space, h, page(9), 1, 0, rw).ok()?;
        let fresh = space.frame_of(page(9))?.0 != f0 && byte(&space, page(9)) == Some(b'Q') && cached_pages() == 1;
        // Out of memory part-way: nothing stays mapped, cached or allocated.
        let chain = refill(drain(), 1);
        let left = frames::free_count();
        let failed = map(&space, h, page(10), 2, PAGE, rw) == Err(errno::ENOMEM)
            && frames::free_count() == left
            && cached_pages() == 1
            && space.frame_of(page(10)).is_none();
        refill(chain, usize::MAX);
        space.unmap(page(0), 10);
        let unmapped = cached_pages() == 1 && refs(page(9)).is_none();
        Some(shared && cow && offset && dropped && fresh && failed && unmapped)
    })();
    let closed_all = io(|io| {
        closed(&mut io.cache, h);
        let fs = io.fs.as_mut()?;
        fs.close(h).ok()?;
        fs.unlink(TEST_FILE).ok()
    });
    space.destroy();
    ok == Some(true) && closed_all.is_some() && cached_pages() == 0 && frames::free_count() == free
}

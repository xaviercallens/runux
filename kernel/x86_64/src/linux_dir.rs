// The directory namespace of Linux processes: the working directory, path
// resolution, directory creation and removal, listings and `stat` by name.
// Written from the man pages mkdir(2), rmdir(2), unlink(2), getdents64(2),
// getcwd(2), chdir(2), stat(2), access(2), umask(2), utimensat(2) and
// path_resolution(7). A child module of `linux`, whose tables it uses.
//
// Limits: relative paths resolve against the working directory only; a
// directory descriptor as `dirfd` is refused with EOPNOTSUPP. There are no
// symbolic links, owners, permissions or timestamps.
use super::{fs_errno, heap_has, lookup, proc, space, user_string, Kind, Sys, MAX_NODES, O_ACCMODE, O_CREAT};
use super::{AT_FDCWD, CHUNK, PAGE, PATH_MAX};
use crate::uspace::AddressSpace;
use kcore::linux::errno;
use kcore::ramfs::{self, Meta, RamFs};

const O_DIRECTORY: u64 = 0o200_000;
const AT_SYMLINK_NOFOLLOW: u64 = 0x100;
const AT_REMOVEDIR: u64 = 0x200;
const AT_NO_AUTOMOUNT: u64 = 0x800;
const AT_EMPTY_PATH: u64 = 0x1000;
const S_IFCHR: u32 = 0o020_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFREG: u32 = 0o100_000;
const DT_DIR: u8 = 4;
const DT_REG: u8 = 8;
/// `struct linux_dirent64`: d_ino 8, d_off 8, d_reclen 2, d_type 1, then the name.
const DIRENT_HEADER: usize = 19;

/// The per-process filesystem context, kept by `execve` and copied by `fork`.
#[derive(Clone, Copy)]
pub(super) struct FsContext {
    cwd: [u8; PATH_MAX],
    cwd_len: usize,
    umask: u64,
}

impl FsContext {
    pub(super) const ROOT: Self = {
        let mut cwd = [0; PATH_MAX];
        cwd[0] = b'/';
        Self { cwd, cwd_len: 1, umask: 0o022 }
    };

    fn cwd(&self) -> &str {
        // Only ever set from a `&str`.
        core::str::from_utf8(&self.cwd[..self.cwd_len]).unwrap_or("/")
    }
}

/// Live files and directories, the root included (0 before the first file).
pub fn fs_nodes() -> usize {
    super::io(|io| io.fs.as_ref().map_or(0, RamFs::node_count))
}

/// The absolute, normal form of `raw` for process `pid`, written into `out`.
pub(super) fn resolve<'a>(pid: usize, raw: &[u8], out: &'a mut [u8; PATH_MAX]) -> Result<&'a str, u64> {
    let raw = core::str::from_utf8(raw).map_err(|_| errno::ENOENT)?;
    let ctx = proc(pid, |p| p.fsctx);
    let n = ramfs::normalize(ctx.cwd(), raw, out).map_err(fs_errno)?;
    core::str::from_utf8(&out[..n]).map_err(|_| errno::ENOENT)
}

/// The path at `ptr` as `openat(2)` and the other `*at` calls take it: relative
/// to the working directory for AT_FDCWD. Also returns the raw last component.
fn at_path(pid: usize, dirfd: u64, ptr: u64, out: &mut [u8; PATH_MAX]) -> Result<(&str, Last), u64> {
    let mut raw = [0u8; PATH_MAX];
    let n = user_string(&space(pid), ptr, &mut raw)?;
    if dirfd as u32 != AT_FDCWD && raw.first() != Some(&b'/') {
        return Err(match lookup(pid, dirfd) {
            Err(e) => e,
            Ok((_, Kind::File { handle, .. })) if is_dir_handle(handle) => errno::EOPNOTSUPP,
            Ok(_) => errno::ENOTDIR,
        });
    }
    let last = Last::of(&raw[..n]);
    Ok((resolve(pid, &raw[..n], out)?, last))
}

/// The last component of a path as written, before normalisation.
#[derive(Clone, Copy, PartialEq)]
enum Last {
    Dot,
    DotDot,
    Name,
}

impl Last {
    fn of(raw: &[u8]) -> Self {
        let trimmed = raw.iter().rposition(|&b| b != b'/').map_or(&raw[..0], |end| &raw[..=end]);
        match trimmed.rsplit(|&b| b == b'/').next() {
            Some(b".") => Last::Dot,
            Some(b"..") => Last::DotDot,
            _ => Last::Name,
        }
    }
}

pub(super) fn is_dir_handle(handle: usize) -> bool {
    super::io(|io| io.fs.as_ref().is_some_and(|fs| fs.handle_meta(handle).is_ok_and(|m| m.is_dir)))
}

fn with_fs<R>(f: impl FnOnce(&mut RamFs) -> Result<R, u64>) -> Result<R, u64> {
    super::io(|io| f(io.fs.get_or_insert_with(RamFs::new)))
}

// ---- open ---------------------------------------------------------------

/// O_DIRECTORY with O_CREAT is refused before anything is created.
pub(super) fn check_open_flags(flags: u64) -> Result<(), u64> {
    if flags & O_DIRECTORY != 0 && flags & O_CREAT != 0 {
        return Err(errno::EINVAL);
    }
    Ok(())
}

/// A handle for `open(2)`: a directory opens read-only, for `getdents64`;
/// O_DIRECTORY on anything else is ENOTDIR.
pub(super) fn open_node(fs: &mut RamFs, path: &str, flags: u64) -> Result<usize, u64> {
    let meta = fs.metadata(path).map_err(fs_errno)?;
    match (meta.is_dir, flags & O_DIRECTORY != 0) {
        (true, _) if flags & (O_ACCMODE | O_CREAT) != 0 => Err(errno::EISDIR),
        (true, _) => fs.open_dir(path).map_err(fs_errno),
        (false, true) => Err(errno::ENOTDIR),
        (false, false) => fs.open(path).map_err(fs_errno),
    }
}

/// openat(2), with the dirfd rules of `at_path`.
pub(super) fn openat(pid: usize, dirfd: u64, path: u64, flags: u64) -> Sys {
    let mut buf = [0u8; PATH_MAX];
    let (path, _) = at_path(pid, dirfd, path, &mut buf)?;
    super::open_path(pid, path, flags)
}

// ---- the working directory ----------------------------------------------

/// getcwd(2): the length with the NUL, or ERANGE if `size` is too small.
pub(super) fn getcwd(pid: usize, buf: u64, size: u64) -> Sys {
    let ctx = proc(pid, |p| p.fsctx);
    let len = ctx.cwd_len;
    if size < len as u64 + 1 {
        return Err(errno::ERANGE);
    }
    let mut out = [0u8; PATH_MAX + 1];
    out[..len].copy_from_slice(&ctx.cwd[..len]);
    if !space(pid).copy_to_user(buf, &out[..=len]) {
        return Err(errno::EFAULT);
    }
    Ok(len as u64 + 1)
}

/// chdir(2): the directory must exist.
pub(super) fn chdir(pid: usize, path: u64) -> Sys {
    let mut buf = [0u8; PATH_MAX];
    let (path, _) = at_path(pid, AT_FDCWD as u64, path, &mut buf)?;
    let meta = with_fs(|fs| fs.metadata(path).map_err(fs_errno))?;
    if !meta.is_dir {
        return Err(errno::ENOTDIR);
    }
    proc(pid, |p| {
        p.fsctx.cwd[..path.len()].copy_from_slice(path.as_bytes());
        p.fsctx.cwd_len = path.len();
    });
    Ok(0)
}

/// umask(2): the previous mask. Modes are not stored, but the mask is kept.
pub(super) fn umask(pid: usize, mask: u64) -> Sys {
    Ok(proc(pid, |p| core::mem::replace(&mut p.fsctx.umask, mask & 0o777)))
}

// ---- creation and removal -----------------------------------------------

/// mkdir(2) and mkdirat(2). The mode is not stored: there are no permissions.
pub(super) fn mkdirat(pid: usize, dirfd: u64, path: u64) -> Sys {
    let mut buf = [0u8; PATH_MAX];
    let (path, _) = at_path(pid, dirfd, path, &mut buf)?;
    with_fs(|fs| {
        if path == "/" || fs.metadata(path).is_ok() {
            return Err(errno::EEXIST);
        }
        if fs.node_count() >= MAX_NODES || !heap_has(0) {
            // The parent's own errors come first, as on Linux.
            let parent = path.rsplit_once('/').map_or("/", |(p, _)| p);
            return Err(match fs.metadata(parent) {
                Ok(m) if m.is_dir => errno::ENOSPC,
                Ok(_) => errno::ENOTDIR,
                Err(e) => fs_errno(e),
            });
        }
        fs.mkdir(path).map_err(fs_errno)?;
        Ok(0)
    })
}

/// unlink(2), rmdir(2) and unlinkat(2) with or without AT_REMOVEDIR.
pub(super) fn unlinkat(pid: usize, dirfd: u64, path: u64, flags: u64) -> Sys {
    if flags & !AT_REMOVEDIR != 0 {
        return Err(errno::EINVAL);
    }
    let mut buf = [0u8; PATH_MAX];
    let (path, last) = at_path(pid, dirfd, path, &mut buf)?;
    if flags & AT_REMOVEDIR == 0 {
        return with_fs(|fs| fs.unlink(path).map_err(fs_errno)).map(|()| 0);
    }
    // rmdir(2): "." is EINVAL and ".." ENOTEMPTY, whatever they name.
    match last {
        Last::Dot => Err(errno::EINVAL),
        Last::DotDot => Err(errno::ENOTEMPTY),
        Last::Name => with_fs(|fs| fs.rmdir(path).map_err(fs_errno)).map(|()| 0),
    }
}

// ---- listings -------------------------------------------------------------

/// getdents64(2): as many whole `linux_dirent64` records as fit; 0 at the end,
/// EINVAL if not even the next one fits. The position stays with the open file.
pub(super) fn getdents64(pid: usize, fd: u64, ptr: u64, count: u64) -> Sys {
    let handle = match lookup(pid, fd)?.1 {
        Kind::File { handle, .. } if is_dir_handle(handle) => handle,
        _ => return Err(errno::ENOTDIR),
    };
    let space = space(pid);
    if !space.check(ptr, count, true) {
        return Err(errno::EFAULT);
    }
    let room = count.min(CHUNK as u64) as usize;
    let mut out = [0u8; CHUNK];
    let used = with_fs(|fs| {
        let mut used = 0;
        while let Some(e) = fs.dir_entry(handle).map_err(fs_errno)? {
            let reclen = (DIRENT_HEADER + e.name.len() + 1).next_multiple_of(8);
            if used + reclen > room {
                if used == 0 {
                    return Err(errno::EINVAL);
                }
                break;
            }
            let (ino, kind, len) = (e.inode as u64 + 1, if e.is_dir { DT_DIR } else { DT_REG }, e.name.len());
            out[used + DIRENT_HEADER..used + DIRENT_HEADER + len].copy_from_slice(e.name.as_bytes());
            fs.dir_advance(handle).map_err(fs_errno)?;
            let next = fs.stat(handle).map_err(fs_errno)?.2 as u64;
            let rec = &mut out[used..used + reclen];
            rec[0..8].copy_from_slice(&ino.to_le_bytes());
            rec[8..16].copy_from_slice(&next.to_le_bytes());
            rec[16..18].copy_from_slice(&(reclen as u16).to_le_bytes());
            rec[18] = kind;
            // The NUL and the padding: `out` may hold an earlier, longer name.
            rec[DIRENT_HEADER + len..].fill(0);
            used += reclen;
        }
        Ok(used)
    })?;
    if !space.copy_to_user(ptr, &out[..used]) {
        return Err(errno::EFAULT);
    }
    Ok(used as u64)
}

// ---- stat and access by name ----------------------------------------------

/// The `stat` triple (inode, size, mode) of a resolved path.
fn path_stat(path: &str) -> Result<(u64, u64, u32), u64> {
    match path {
        // The device files `open` provides; their numbers cannot clash with
        // filesystem inodes, which are below MAX_NODES.
        "/dev/null" => Ok((u64::from(u32::MAX) - 1, 0, S_IFCHR | 0o666)),
        "/dev/zero" => Ok((u64::from(u32::MAX), 0, S_IFCHR | 0o666)),
        _ => with_fs(|fs| fs.metadata(path).map_err(fs_errno)).map(meta_stat),
    }
}

/// The `stat` triple of a filesystem node: inodes are reported from 1.
pub(super) fn meta_stat(m: Meta) -> (u64, u64, u32) {
    let mode = if m.is_dir { S_IFDIR | 0o755 } else { S_IFREG | 0o644 };
    (m.inode as u64 + 1, m.size as u64, mode)
}

/// Write the x86_64 `struct stat`: ino 8, nlink 16, mode 24, size 48,
/// blksize 56, blocks 64; owner, device and times are zero.
pub(super) fn write_stat(space: &AddressSpace, out: u64, (ino, size, mode): (u64, u64, u32)) -> Sys {
    let nlink: u64 = if mode & 0o170_000 == S_IFDIR { 2 } else { 1 };
    let mut st = [0u8; 144];
    st[8..16].copy_from_slice(&ino.to_le_bytes());
    st[16..24].copy_from_slice(&nlink.to_le_bytes());
    st[24..28].copy_from_slice(&mode.to_le_bytes());
    st[48..56].copy_from_slice(&size.to_le_bytes());
    st[56..64].copy_from_slice(&PAGE.to_le_bytes());
    st[64..72].copy_from_slice(&size.div_ceil(512).to_le_bytes());
    if space.copy_to_user(out, &st) {
        Ok(0)
    } else {
        Err(errno::EFAULT)
    }
}

/// stat(2), lstat(2) (no symbolic links: the same) and newfstatat(2).
pub(super) fn newfstatat(pid: usize, dirfd: u64, path: u64, out: u64, flags: u64) -> Sys {
    if flags & !(AT_SYMLINK_NOFOLLOW | AT_NO_AUTOMOUNT | AT_EMPTY_PATH) != 0 {
        return Err(errno::EINVAL);
    }
    if flags & AT_EMPTY_PATH != 0 {
        let mut first = [0u8; 1];
        space(pid).copy_from_user(path, 1, &mut first).ok_or(errno::EFAULT)?;
        if first[0] == 0 && dirfd as u32 != AT_FDCWD {
            return super::fstat(pid, dirfd, out);
        }
        if first[0] == 0 {
            // The working directory itself.
            let cwd = proc(pid, |p| p.fsctx);
            return write_stat(&space(pid), out, path_stat(cwd.cwd())?);
        }
    }
    let mut buf = [0u8; PATH_MAX];
    let (path, _) = at_path(pid, dirfd, path, &mut buf)?;
    write_stat(&space(pid), out, path_stat(path)?)
}

/// access(2) and faccessat(2) for the only user, root: X_OK needs an
/// execute bit, which regular files (mode 0644) do not have.
pub(super) fn faccessat(pid: usize, dirfd: u64, path: u64, mode: u64) -> Sys {
    const X_OK: u64 = 1;
    if mode & !7 != 0 {
        return Err(errno::EINVAL);
    }
    let mut buf = [0u8; PATH_MAX];
    let (path, _) = at_path(pid, dirfd, path, &mut buf)?;
    let (_, _, st_mode) = path_stat(path)?;
    if mode & X_OK != 0 && st_mode & 0o111 == 0 {
        return Err(errno::EACCES);
    }
    Ok(0)
}

/// readlinkat(2): the filesystem has no symbolic links, so an existing path is
/// not one (EINVAL) and a missing one is ENOENT; /proc does not exist either.
pub(super) fn readlinkat(pid: usize, dirfd: u64, path: u64, buf: u64, size: u64) -> Sys {
    if size == 0 || size > i32::MAX as u64 {
        return Err(errno::EINVAL);
    }
    let mut pathbuf = [0u8; PATH_MAX];
    let (path, _) = at_path(pid, dirfd, path, &mut pathbuf)?;
    path_stat(path)?;
    let _ = buf;
    Err(errno::EINVAL)
}

/// utimensat(2): path errors are reported, but timestamps are not stored, so
/// setting them on an existing file is refused with EPERM.
pub(super) fn utimensat(pid: usize, dirfd: u64, path: u64) -> Sys {
    if path == 0 {
        lookup(pid, dirfd)?;
        return Err(errno::EPERM);
    }
    let mut buf = [0u8; PATH_MAX];
    let (path, _) = at_path(pid, dirfd, path, &mut buf)?;
    path_stat(path)?;
    Err(errno::EPERM)
}

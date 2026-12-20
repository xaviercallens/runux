//! In-memory filesystem with a file-descriptor table.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum FsError {
    NotFound,
    Exists,
    NotDir,
    IsDir,
    NotEmpty,
    BadFd,
    Invalid,
    NoSpace,
    /// The node is open, or is the root.
    Busy,
    /// A path longer than the buffer it must fit in.
    TooLong,
}

/// The largest file: the store lives in the small kernel heap.
pub const MAX_FILE: usize = 64 * 1024;

enum Node {
    /// Entries by name, and the parent directory (the root is its own).
    Dir(BTreeMap<String, usize>, usize),
    File(Vec<u8>),
}

struct OpenFile {
    inode: usize,
    /// Bytes for a file. For a directory, the position of the next entry:
    /// 0 is `.`, 1 is `..`, `2 + k` the k-th name in order.
    offset: usize,
    /// Directories only: the last name returned, so that removing an entry
    /// already returned does not make the listing skip the next one.
    last: Option<String>,
}

/// One entry of a directory listing.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct DirEntry<'a> {
    pub name: &'a str,
    pub inode: usize,
    pub is_dir: bool,
}

/// What `stat` reports about a node.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Meta {
    pub inode: usize,
    pub is_dir: bool,
    pub size: usize,
}

/// Write into `out` the absolute form of `path`, relative to the absolute,
/// already normal `cwd` unless it starts with `/`: no `.`, `..` or empty
/// components, `..` of the root is the root (as in path_resolution(7)).
/// Returns the length. Purely lexical: the filesystem has no symbolic links.
pub fn normalize(cwd: &str, path: &str, out: &mut [u8]) -> Result<usize, FsError> {
    if path.is_empty() {
        return Err(FsError::NotFound);
    }
    let base = if path.starts_with('/') { "" } else { cwd };
    *out.first_mut().ok_or(FsError::TooLong)? = b'/';
    let mut len = 1;
    for part in base.split('/').chain(path.split('/')) {
        match part {
            "" | "." => {}
            ".." => len = out[..len].iter().rposition(|&b| b == b'/').unwrap_or(0).max(1),
            _ => {
                let at = if len == 1 { 1 } else { len + 1 };
                let end = at + part.len();
                if end > out.len() {
                    return Err(FsError::TooLong);
                }
                out[at - 1] = b'/';
                out[at..end].copy_from_slice(part.as_bytes());
                len = end;
            }
        }
    }
    Ok(len)
}

pub struct RamFs {
    nodes: Vec<Option<Node>>,
    open: Vec<Option<OpenFile>>,
}

impl Default for RamFs {
    fn default() -> Self {
        Self::new()
    }
}

impl RamFs {
    pub fn new() -> Self {
        let mut nodes = Vec::new();
        nodes.push(Some(Node::Dir(BTreeMap::new(), 0)));
        Self { nodes, open: Vec::new() }
    }

    /// Files and directories that exist, the root included.
    pub fn node_count(&self) -> usize {
        self.nodes.iter().flatten().count()
    }

    fn lookup(&self, path: &str) -> Result<usize, FsError> {
        let mut ino = 0;
        for part in path.split('/').filter(|p| !p.is_empty()) {
            match &self.nodes[ino] {
                Some(Node::Dir(d, _)) => ino = *d.get(part).ok_or(FsError::NotFound)?,
                _ => return Err(FsError::NotDir),
            }
        }
        Ok(ino)
    }

    fn split(path: &str) -> Result<(&str, &str), FsError> {
        let path = path.trim_end_matches('/');
        let (parent, name) = path.rsplit_once('/').ok_or(FsError::Invalid)?;
        if name.is_empty() {
            return Err(FsError::Invalid);
        }
        Ok((parent, name))
    }

    fn dir_mut(&mut self, ino: usize) -> Result<&mut BTreeMap<String, usize>, FsError> {
        match &mut self.nodes[ino] {
            Some(Node::Dir(d, _)) => Ok(d),
            _ => Err(FsError::NotDir),
        }
    }

    /// Add a node; `make` receives the parent's inode. Freed inodes are reused.
    fn add(&mut self, path: &str, make: impl FnOnce(usize) -> Node) -> Result<(), FsError> {
        let (parent, name) = Self::split(path)?;
        let dir = self.lookup(parent)?;
        let next = self.nodes.iter().position(Option::is_none).unwrap_or(self.nodes.len());
        let entries = self.dir_mut(dir)?;
        if entries.contains_key(name) {
            return Err(FsError::Exists);
        }
        entries.insert(String::from(name), next);
        let node = Some(make(dir));
        match self.nodes.get_mut(next) {
            Some(slot) => *slot = node,
            None => self.nodes.push(node),
        }
        Ok(())
    }

    pub fn mkdir(&mut self, path: &str) -> Result<(), FsError> {
        self.add(path, |parent| Node::Dir(BTreeMap::new(), parent))
    }

    pub fn create(&mut self, path: &str) -> Result<(), FsError> {
        self.add(path, |_| Node::File(Vec::new()))
    }

    /// What a path names, without opening it.
    pub fn metadata(&self, path: &str) -> Result<Meta, FsError> {
        let inode = self.lookup(path)?;
        Ok(self.meta(inode))
    }

    fn meta(&self, inode: usize) -> Meta {
        match &self.nodes[inode] {
            Some(Node::File(c)) => Meta { inode, is_dir: false, size: c.len() },
            _ => Meta { inode, is_dir: true, size: 0 },
        }
    }

    /// Remove an empty directory, as rmdir(2): `NotDir` for anything else,
    /// `NotEmpty` if it has entries, `Busy` for the root or an open directory.
    pub fn rmdir(&mut self, path: &str) -> Result<(), FsError> {
        let ino = self.lookup(path)?;
        match &self.nodes[ino] {
            Some(Node::Dir(..)) if ino == 0 => Err(FsError::Busy),
            Some(Node::Dir(d, _)) if !d.is_empty() => Err(FsError::NotEmpty),
            Some(Node::Dir(..)) => self.unlink_node(path, ino),
            _ => Err(FsError::NotDir),
        }
    }

    /// Remove a file, as unlink(2): `IsDir` for a directory, `Busy` while open.
    pub fn unlink(&mut self, path: &str) -> Result<(), FsError> {
        let ino = self.lookup(path)?;
        match &self.nodes[ino] {
            Some(Node::File(_)) => self.unlink_node(path, ino),
            _ => Err(FsError::IsDir),
        }
    }

    fn unlink_node(&mut self, path: &str, ino: usize) -> Result<(), FsError> {
        if self.open.iter().flatten().any(|f| f.inode == ino) {
            return Err(FsError::Busy);
        }
        let (parent, name) = Self::split(path)?;
        let dir = self.lookup(parent)?;
        self.dir_mut(dir)?.remove(name);
        self.nodes[ino] = None;
        Ok(())
    }

    /// Remove a file or an empty directory.
    pub fn remove(&mut self, path: &str) -> Result<(), FsError> {
        let (parent, name) = Self::split(path)?;
        let ino = self.lookup(path)?;
        if matches!(&self.nodes[ino], Some(Node::Dir(d, _)) if !d.is_empty()) {
            return Err(FsError::NotEmpty);
        }
        if self.open.iter().flatten().any(|f| f.inode == ino) {
            return Err(FsError::Invalid);
        }
        let dir = self.lookup(parent)?;
        self.dir_mut(dir)?.remove(name);
        self.nodes[ino] = None;
        Ok(())
    }

    pub fn readdir(&self, path: &str) -> Result<Vec<&str>, FsError> {
        Ok(self.entries(path)?.iter().map(|e| e.name).collect())
    }

    /// The entries of a directory in name order, without `.` and `..`.
    pub fn entries(&self, path: &str) -> Result<Vec<DirEntry<'_>>, FsError> {
        match &self.nodes[self.lookup(path)?] {
            Some(Node::Dir(d, _)) => Ok(d.iter().map(|(name, &ino)| self.entry(name, ino)).collect()),
            _ => Err(FsError::NotDir),
        }
    }

    fn entry<'a>(&self, name: &'a str, inode: usize) -> DirEntry<'a> {
        DirEntry { name, inode, is_dir: self.meta(inode).is_dir }
    }

    pub fn open(&mut self, path: &str) -> Result<usize, FsError> {
        let inode = self.lookup(path)?;
        if !matches!(self.nodes[inode], Some(Node::File(_))) {
            return Err(FsError::IsDir);
        }
        self.new_handle(inode)
    }

    /// Open a directory for `dir_entry`; `NotDir` for a file.
    pub fn open_dir(&mut self, path: &str) -> Result<usize, FsError> {
        let inode = self.lookup(path)?;
        if !self.meta(inode).is_dir {
            return Err(FsError::NotDir);
        }
        self.new_handle(inode)
    }

    fn new_handle(&mut self, inode: usize) -> Result<usize, FsError> {
        let file = Some(OpenFile { inode, offset: 0, last: None });
        if let Some(fd) = self.open.iter().position(Option::is_none) {
            self.open[fd] = file;
            Ok(fd)
        } else {
            self.open.push(file);
            Ok(self.open.len() - 1)
        }
    }

    fn handle(&mut self, fd: usize) -> Result<(&mut OpenFile, &mut Vec<u8>), FsError> {
        let f = self.open.get_mut(fd).and_then(Option::as_mut).ok_or(FsError::BadFd)?;
        match &mut self.nodes[f.inode] {
            Some(Node::File(content)) => Ok((f, content)),
            _ => Err(FsError::IsDir),
        }
    }

    fn open_file(&self, fd: usize) -> Result<&OpenFile, FsError> {
        self.open.get(fd).and_then(Option::as_ref).ok_or(FsError::BadFd)
    }

    /// (inode, size, offset) of an open file or directory.
    pub fn stat(&mut self, fd: usize) -> Result<(usize, usize, usize), FsError> {
        let f = self.open_file(fd)?;
        Ok((f.inode, self.meta(f.inode).size, f.offset))
    }

    /// What an open file or directory is.
    pub fn handle_meta(&self, fd: usize) -> Result<Meta, FsError> {
        Ok(self.meta(self.open_file(fd)?.inode))
    }

    /// Move the offset; it may pass the end but not `MAX_FILE`. For a
    /// directory, the position of the next entry (see `OpenFile::offset`).
    pub fn seek(&mut self, fd: usize, offset: usize) -> Result<(), FsError> {
        if offset > MAX_FILE {
            return Err(FsError::Invalid);
        }
        let f = self.open.get_mut(fd).and_then(Option::as_mut).ok_or(FsError::BadFd)?;
        f.offset = offset;
        f.last = None;
        Ok(())
    }

    /// The entry at the position of directory handle `fd`, or None at the
    /// end; the position does not move (see `dir_advance`).
    pub fn dir_entry(&self, fd: usize) -> Result<Option<DirEntry<'_>>, FsError> {
        let f = self.open_file(fd)?;
        let Some(Node::Dir(d, parent)) = &self.nodes[f.inode] else {
            return Err(FsError::NotDir);
        };
        Ok(match (f.offset, &f.last) {
            (0, _) => Some(DirEntry { name: ".", inode: f.inode, is_dir: true }),
            (1, _) => Some(DirEntry { name: "..", inode: *parent, is_dir: true }),
            (_, Some(last)) => {
                let after = (core::ops::Bound::Excluded(last.as_str()), core::ops::Bound::Unbounded);
                d.range::<str, _>(after).next().map(|(name, &ino)| self.entry(name, ino))
            }
            (k, None) => d.iter().nth(k - 2).map(|(name, &ino)| self.entry(name, ino)),
        })
    }

    /// Move directory handle `fd` past the entry `dir_entry` returned.
    pub fn dir_advance(&mut self, fd: usize) -> Result<(), FsError> {
        let name = match self.dir_entry(fd)? {
            Some(e) if e.name != "." && e.name != ".." => Some(String::from(e.name)),
            Some(_) => None,
            None => return Ok(()),
        };
        let f = self.open.get_mut(fd).and_then(Option::as_mut).ok_or(FsError::BadFd)?;
        f.offset += 1;
        if name.is_some() {
            f.last = name;
        }
        Ok(())
    }

    pub fn truncate(&mut self, fd: usize) -> Result<(), FsError> {
        // Not `clear`: that would keep the file's memory allocated.
        *self.handle(fd)?.1 = Vec::new();
        Ok(())
    }

    pub fn close(&mut self, fd: usize) -> Result<(), FsError> {
        self.open.get_mut(fd).and_then(Option::take).map(|_| ()).ok_or(FsError::BadFd)
    }

    pub fn write(&mut self, fd: usize, data: &[u8]) -> Result<usize, FsError> {
        let f = self.open.get_mut(fd).and_then(Option::as_mut).ok_or(FsError::BadFd)?;
        let Some(Node::File(content)) = &mut self.nodes[f.inode] else {
            return Err(FsError::IsDir);
        };
        let end = f.offset.checked_add(data.len()).filter(|&e| e <= MAX_FILE);
        let end = end.ok_or(FsError::NoSpace)?;
        if content.len() < end {
            content.try_reserve(end - content.len()).map_err(|_| FsError::NoSpace)?;
            content.resize(end, 0);
        }
        content[f.offset..end].copy_from_slice(data);
        f.offset = end;
        Ok(data.len())
    }

    pub fn read(&mut self, fd: usize, buf: &mut [u8]) -> Result<usize, FsError> {
        let f = self.open.get_mut(fd).and_then(Option::as_mut).ok_or(FsError::BadFd)?;
        let Some(Node::File(content)) = &self.nodes[f.inode] else {
            return Err(FsError::IsDir);
        };
        let n = buf.len().min(content.len().saturating_sub(f.offset));
        buf[..n].copy_from_slice(&content[f.offset..f.offset + n]);
        f.offset += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_round_trip_and_unlink() {
        let mut fs = RamFs::new();
        fs.create("/a").unwrap();
        let w = fs.open("/a").unwrap();
        assert_eq!(fs.write(w, b"hello "), Ok(6));
        assert_eq!(fs.write(w, b"world"), Ok(5));
        let r = fs.open("/a").unwrap();
        let mut buf = [0u8; 32];
        assert_eq!(fs.read(r, &mut buf), Ok(11));
        assert_eq!(&buf[..11], b"hello world");
        assert_eq!(fs.read(r, &mut buf), Ok(0));
        assert_eq!(fs.remove("/a"), Err(FsError::Invalid), "open files stay");
        fs.close(w).unwrap();
        fs.close(r).unwrap();
        fs.remove("/a").unwrap();
        assert_eq!(fs.open("/a"), Err(FsError::NotFound));
    }

    #[test]
    fn seek_truncate_and_size_limit() {
        let mut fs = RamFs::new();
        fs.create("/a").unwrap();
        let fd = fs.open("/a").unwrap();
        assert_eq!(fs.write(fd, b"abcdef"), Ok(6));
        fs.seek(fd, 2).unwrap();
        let mut b = [0; 2];
        assert_eq!(fs.read(fd, &mut b), Ok(2));
        assert_eq!((&b, fs.stat(fd).map(|s| (s.1, s.2))), (b"cd", Ok((6, 4))));
        fs.seek(fd, MAX_FILE).unwrap();
        assert_eq!(fs.write(fd, b"x"), Err(FsError::NoSpace));
        assert_eq!(fs.seek(fd, MAX_FILE + 1), Err(FsError::Invalid));
        fs.truncate(fd).unwrap();
        assert_eq!(fs.stat(fd).map(|s| s.1), Ok(0));
        fs.close(fd).unwrap();
        assert_eq!(fs.stat(fd), Err(FsError::BadFd));
        assert_eq!(fs.node_count(), 2);
    }

    #[test]
    fn directories() {
        let mut fs = RamFs::new();
        fs.mkdir("/etc").unwrap();
        fs.mkdir("/etc/x").unwrap();
        fs.create("/etc/x/f").unwrap();
        assert_eq!(fs.readdir("/etc"), Ok(alloc::vec!["x"]));
        assert_eq!(fs.remove("/etc/x"), Err(FsError::NotEmpty));
        assert_eq!(fs.mkdir("/etc"), Err(FsError::Exists));
        assert_eq!(fs.mkdir("/no/dir"), Err(FsError::NotFound));
        assert_eq!(fs.create("/etc/x/f/g"), Err(FsError::NotDir));
        assert_eq!(fs.open("/etc"), Err(FsError::IsDir));
    }

    #[test]
    fn descriptors_are_reused_and_checked() {
        let mut fs = RamFs::new();
        fs.create("/a").unwrap();
        let fd = fs.open("/a").unwrap();
        fs.close(fd).unwrap();
        assert_eq!(fs.close(fd), Err(FsError::BadFd));
        assert_eq!(fs.write(fd, b"x"), Err(FsError::BadFd));
        assert_eq!(fs.open("/a"), Ok(fd));
    }

    fn norm(cwd: &str, path: &str) -> Result<String, FsError> {
        let mut out = [0u8; 32];
        let n = normalize(cwd, path, &mut out)?;
        Ok(String::from(core::str::from_utf8(&out[..n]).unwrap()))
    }

    #[test]
    fn normalize_joins_and_resolves_dots() {
        let ok = |cwd, path, want: &str| assert_eq!(norm(cwd, path).as_deref(), Ok(want), "{cwd} + {path}");
        ok("/", "a", "/a");
        ok("/a/b", "c", "/a/b/c");
        ok("/a/b", "/x//y/", "/x/y");
        ok("/a/b", "..", "/a");
        ok("/a/b", "../..", "/");
        ok("/a/b", "../../../..", "/");
        ok("/a", "./b/./c/../d", "/a/b/d");
        ok("/", ".", "/");
        ok("/", "/", "/");
        ok("/", "//", "/");
        assert_eq!(norm("/", ""), Err(FsError::NotFound));
        ok("/", "/..", "/");
        ok("/abc", "..x", "/abc/..x");
        ok("/abc", "...", "/abc/...");
    }

    #[test]
    fn normalize_is_bounded() {
        let mut out = [0u8; 4];
        assert_eq!(normalize("/", "abc", &mut out), Ok(4));
        assert_eq!(normalize("/", "abcd", &mut out), Err(FsError::TooLong));
        assert_eq!(normalize("/ab", "c", &mut out), Err(FsError::TooLong));
        assert_eq!(normalize("/", "abcd/..", &mut out), Err(FsError::TooLong));
        assert_eq!(normalize("/", "x", &mut []), Err(FsError::TooLong));
        assert_eq!(normalize("/", "..", &mut out[..1]), Ok(1));
    }

    #[test]
    fn rmdir_and_unlink_differ() {
        let mut fs = RamFs::new();
        fs.mkdir("/d").unwrap();
        fs.create("/d/f").unwrap();
        assert_eq!(fs.rmdir("/d"), Err(FsError::NotEmpty));
        assert_eq!(fs.unlink("/d"), Err(FsError::IsDir));
        assert_eq!(fs.rmdir("/d/f"), Err(FsError::NotDir));
        assert_eq!(fs.rmdir("/"), Err(FsError::Busy));
        assert_eq!(fs.rmdir("/none"), Err(FsError::NotFound));
        let h = fs.open("/d/f").unwrap();
        assert_eq!(fs.unlink("/d/f"), Err(FsError::Busy));
        fs.close(h).unwrap();
        fs.unlink("/d/f").unwrap();
        let h = fs.open_dir("/d").unwrap();
        assert_eq!(fs.rmdir("/d"), Err(FsError::Busy));
        fs.close(h).unwrap();
        fs.rmdir("/d").unwrap();
        assert_eq!(fs.metadata("/d"), Err(FsError::NotFound));
        assert_eq!(fs.node_count(), 1);
    }

    #[test]
    fn inodes_are_reused_and_counted_live() {
        let mut fs = RamFs::new();
        fs.create("/a").unwrap();
        fs.create("/b").unwrap();
        let a = fs.metadata("/a").unwrap().inode;
        fs.unlink("/a").unwrap();
        assert_eq!(fs.node_count(), 2);
        fs.mkdir("/c").unwrap();
        assert_eq!(fs.metadata("/c"), Ok(Meta { inode: a, is_dir: true, size: 0 }));
        assert_eq!(fs.metadata("/b").map(|m| m.is_dir), Ok(false));
    }

    #[test]
    fn typed_entries_and_metadata() {
        let mut fs = RamFs::new();
        fs.mkdir("/d").unwrap();
        fs.mkdir("/d/sub").unwrap();
        fs.create("/d/f").unwrap();
        let h = fs.open("/d/f").unwrap();
        fs.write(h, b"xyz").unwrap();
        let sub = fs.metadata("/d/sub").unwrap().inode;
        let f = fs.metadata("/d/f").unwrap();
        assert_eq!((f.is_dir, f.size), (false, 3));
        assert_eq!(fs.handle_meta(h), Ok(f));
        assert_eq!(
            fs.entries("/d"),
            Ok(alloc::vec![
                DirEntry { name: "f", inode: f.inode, is_dir: false },
                DirEntry { name: "sub", inode: sub, is_dir: true },
            ])
        );
        assert_eq!(fs.entries("/d/f"), Err(FsError::NotDir));
        assert_eq!(fs.open_dir("/d/f"), Err(FsError::NotDir));
        assert_eq!(fs.handle_meta(99), Err(FsError::BadFd));
    }

    /// Every entry of directory handle `h` from its position, advancing.
    fn listing(fs: &mut RamFs, h: usize) -> Vec<(String, usize, bool)> {
        let mut out = Vec::new();
        while let Some(e) = fs.dir_entry(h).unwrap() {
            out.push((String::from(e.name), e.inode, e.is_dir));
            fs.dir_advance(h).unwrap();
        }
        out
    }

    #[test]
    fn directory_handles_list_dot_entries_and_survive_removal() {
        let mut fs = RamFs::new();
        fs.mkdir("/d").unwrap();
        for name in ["/d/a", "/d/b", "/d/c"] {
            fs.create(name).unwrap();
        }
        let d = fs.metadata("/d").unwrap().inode;
        let h = fs.open_dir("/d").unwrap();
        let names = |l: &[(String, usize, bool)]| l.iter().map(|e| e.0.clone()).collect::<Vec<_>>();
        let all = listing(&mut fs, h);
        assert_eq!(names(&all), [".", "..", "a", "b", "c"]);
        assert_eq!((all[0].1, all[0].2, all[1].1, all[2].2), (d, true, 0, false));
        assert_eq!(fs.dir_entry(h), Ok(None));
        fs.dir_advance(h).unwrap();
        assert_eq!(fs.stat(h).map(|s| s.2), Ok(5));
        // Rewind, take two names, remove the one returned: nothing is skipped.
        fs.seek(h, 0).unwrap();
        for _ in 0..3 {
            fs.dir_advance(h).unwrap();
        }
        fs.unlink("/d/a").unwrap();
        assert_eq!(names(&listing(&mut fs, h)), ["b", "c"]);
        fs.seek(h, 3).unwrap();
        assert_eq!(names(&listing(&mut fs, h)), ["c"]);
        assert_eq!(fs.read(h, &mut [0; 4]), Err(FsError::IsDir));
        assert_eq!(fs.write(h, b"x"), Err(FsError::IsDir));
        assert_eq!(fs.truncate(h), Err(FsError::IsDir));
        assert_eq!(fs.handle_meta(h).map(|m| m.is_dir), Ok(true));
        let f = fs.open("/d/b").unwrap();
        assert_eq!(fs.dir_entry(f), Err(FsError::NotDir));
        assert_eq!(fs.dir_advance(f), Err(FsError::NotDir));
        assert_eq!(fs.dir_entry(42), Err(FsError::BadFd));
        let root = fs.open_dir("/").unwrap();
        assert_eq!(listing(&mut fs, root)[1], (String::from(".."), 0, true));
    }
}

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
}

/// The largest file: the store lives in the small kernel heap.
pub const MAX_FILE: usize = 64 * 1024;

enum Node {
    Dir(BTreeMap<String, usize>),
    File(Vec<u8>),
}

struct OpenFile {
    inode: usize,
    offset: usize,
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
        nodes.push(Some(Node::Dir(BTreeMap::new())));
        Self { nodes, open: Vec::new() }
    }

    /// Nodes ever created, the root included.
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    fn lookup(&self, path: &str) -> Result<usize, FsError> {
        let mut ino = 0;
        for part in path.split('/').filter(|p| !p.is_empty()) {
            match &self.nodes[ino] {
                Some(Node::Dir(d)) => ino = *d.get(part).ok_or(FsError::NotFound)?,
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
            Some(Node::Dir(d)) => Ok(d),
            _ => Err(FsError::NotDir),
        }
    }

    fn add(&mut self, path: &str, node: Node) -> Result<(), FsError> {
        let (parent, name) = Self::split(path)?;
        let dir = self.lookup(parent)?;
        let next = self.nodes.len();
        let entries = self.dir_mut(dir)?;
        if entries.contains_key(name) {
            return Err(FsError::Exists);
        }
        entries.insert(String::from(name), next);
        self.nodes.push(Some(node));
        Ok(())
    }

    pub fn mkdir(&mut self, path: &str) -> Result<(), FsError> {
        self.add(path, Node::Dir(BTreeMap::new()))
    }

    pub fn create(&mut self, path: &str) -> Result<(), FsError> {
        self.add(path, Node::File(Vec::new()))
    }

    /// Remove a file or an empty directory.
    pub fn remove(&mut self, path: &str) -> Result<(), FsError> {
        let (parent, name) = Self::split(path)?;
        let ino = self.lookup(path)?;
        if matches!(&self.nodes[ino], Some(Node::Dir(d)) if !d.is_empty()) {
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
        match &self.nodes[self.lookup(path)?] {
            Some(Node::Dir(d)) => Ok(d.keys().map(String::as_str).collect()),
            _ => Err(FsError::NotDir),
        }
    }

    pub fn open(&mut self, path: &str) -> Result<usize, FsError> {
        let inode = self.lookup(path)?;
        if !matches!(self.nodes[inode], Some(Node::File(_))) {
            return Err(FsError::IsDir);
        }
        let file = Some(OpenFile { inode, offset: 0 });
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
            _ => Err(FsError::BadFd),
        }
    }

    /// (inode, size, offset) of an open file.
    pub fn stat(&mut self, fd: usize) -> Result<(usize, usize, usize), FsError> {
        self.handle(fd).map(|(f, c)| (f.inode, c.len(), f.offset))
    }

    /// Move the offset; it may pass the end but not `MAX_FILE`.
    pub fn seek(&mut self, fd: usize, offset: usize) -> Result<(), FsError> {
        if offset > MAX_FILE {
            return Err(FsError::Invalid);
        }
        self.handle(fd)?.0.offset = offset;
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
            return Err(FsError::BadFd);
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
            return Err(FsError::BadFd);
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
}

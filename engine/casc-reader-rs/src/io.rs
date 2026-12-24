//! Read-only file access confined to the installation root, with the standard library only.
//!
//! The standard library cannot open a file relative to a held directory handle or name the path of an open
//! handle, so confinement is checked by name, before and after each open:
//!
//! - A request is a relative path of normal components only (no root, prefix, `.` or `..`).
//! - Before the open, each component is looked up in its parent without following links
//!   ([`std::fs::symlink_metadata`]); a symbolic link (on Windows also a junction or other name-surrogate
//!   reparse point) is refused. A name that does not exist as written is matched ignoring ASCII case against
//!   the entries of its parent; two entries that differ only in case make the name ambiguous and are refused.
//! - After the open, the path is checked again the same way, [`std::fs::canonicalize`] of it must be the
//!   canonical root followed by the same components, and the metadata of the open handle (type, length,
//!   modification time) must equal the metadata of the checked entry.
//!
//! What this cannot exclude is a writer inside the installation that replaces a component with a link and
//! restores it between the checks and the open, every time. The installation is expected to be a directory
//! that only its owner writes.
//!
//! An open file is read at explicit positions (`pread` on Unix, `ReadFile` with an offset on Windows), so one
//! handle serves several threads without a shared cursor.
use super::*;
use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata};
use std::path::{Component, PathBuf};
#[cfg(not(any(unix, windows)))]
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

pub(crate) struct InstallIo {
    root: PathBuf,
}

/// Reads at an explicit position.
pub(crate) trait ReadAt {
    /// Fills `buf` from the bytes at `at`; fewer bytes than `buf` holds is an error.
    fn read_exact_at(&self, buf: &mut [u8], at: u64) -> std::io::Result<()>;
}

impl ReadAt for [u8] {
    fn read_exact_at(&self, buf: &mut [u8], at: u64) -> std::io::Result<()> {
        let part = usize::try_from(at)
            .ok()
            .and_then(|at| self.get(at..at.checked_add(buf.len())?))
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::UnexpectedEof))?;
        buf.copy_from_slice(part);
        Ok(())
    }
}

/// An open file of the installation.
pub(crate) struct InstallFile {
    file: File,
    len: u64,
    /// The metadata checked at open.
    opened: Metadata,
    /// Serializes the seek and read of a positional read where the platform has no positional read.
    #[cfg(not(any(unix, windows)))]
    cursor: Mutex<()>,
}

/// What identifies a version of a file without reading it: its length, modification time and, where the
/// standard library exposes them, its device and inode numbers and change time (Unix) or creation time and
/// attributes (Windows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fingerprint {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    id: (u64, u64, i64, i64, u32),
    #[cfg(windows)]
    id: (u64, u64, u32),
}

/// A file modified (and changed) at least this long ago is taken to be settled: a later write cannot fall
/// within the timestamp resolution of its file system and leave its times unchanged.
const SETTLED: Duration = Duration::from_secs(2);

impl Fingerprint {
    pub fn of(m: &Metadata) -> Self {
        #[cfg(unix)]
        let id = {
            use std::os::unix::fs::MetadataExt;
            (m.dev(), m.ino(), m.ctime(), m.ctime_nsec(), m.mode())
        };
        #[cfg(windows)]
        let id = {
            use std::os::windows::fs::MetadataExt;
            (m.creation_time(), m.last_write_time(), m.file_attributes())
        };
        Self {
            len: m.len(),
            modified: m.modified().ok(),
            #[cfg(any(unix, windows))]
            id,
        }
    }

    /// Whether the file was last modified (and on Unix last changed) long enough ago (see [`SETTLED`]).
    pub fn settled(&self) -> bool {
        let now = SystemTime::now();
        let old = |t: SystemTime| now.duration_since(t).is_ok_and(|age| age >= SETTLED);
        #[cfg(unix)]
        let changed = u64::try_from(self.id.2)
            .ok()
            .and_then(|s| u32::try_from(self.id.3).ok().map(|n| Duration::new(s, n)))
            .and_then(|d| SystemTime::UNIX_EPOCH.checked_add(d))
            .is_some_and(old);
        #[cfg(not(unix))]
        let changed = true;
        changed && self.modified.is_some_and(old)
    }
}

fn same_object(a: &Metadata, b: &Metadata) -> bool {
    a.file_type() == b.file_type()
        && a.len() == b.len()
        && match (a.modified(), b.modified()) {
            (Ok(x), Ok(y)) => x == y,
            (Err(_), Err(_)) => true,
            _ => false,
        }
}

fn is_link(m: &Metadata) -> bool {
    m.file_type().is_symlink()
}

fn component_text(name: &OsStr) -> Result<&str> {
    let s = name.to_str().ok_or_else(|| corrupt("installation path component is not UTF-8"))?;
    if s.is_empty() || s.contains(['/', '\\', '\0', ':']) {
        return Err(corrupt("unsafe installation path component"));
    }
    Ok(s)
}

impl InstallIo {
    pub fn new(root: &Path) -> Result<Arc<Self>> {
        let root = std::fs::canonicalize(root)?;
        if !std::fs::metadata(&root)?.is_dir() {
            return Err(corrupt("installation root is not a directory"));
        }
        Ok(Arc::new(Self { root }))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn components(relative: &Path) -> Result<Vec<&OsStr>> {
        let mut out = Vec::new();
        for c in relative.components() {
            match c {
                Component::Normal(name) => out.push(name),
                _ => return Err(corrupt("unsafe relative installation path")),
            }
        }
        if out.is_empty() {
            return Err(corrupt("empty relative installation path"));
        }
        Ok(out)
    }

    /// The entry `name` of the directory `parent`: its name as stored and its metadata. Links are refused.
    fn entry(parent: &Path, name: &OsStr) -> Result<(OsString, Metadata)> {
        let wanted = component_text(name)?;
        match std::fs::symlink_metadata(parent.join(name)) {
            Ok(m) if is_link(&m) => return Err(corrupt(format!("link inside the installation: {wanted}"))),
            Ok(m) => return Ok((name.to_owned(), m)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let mut found: Option<OsString> = None;
        for row in std::fs::read_dir(parent)? {
            let row = row?;
            let other = row.file_name();
            if other.to_str().is_some_and(|s| s.eq_ignore_ascii_case(wanted)) {
                if found.is_some() {
                    return Err(corrupt(format!("names differing only in case: {wanted}")));
                }
                found = Some(other);
            }
        }
        let Some(actual) = found else {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("{wanted} not found")).into());
        };
        let m = std::fs::symlink_metadata(parent.join(&actual))?;
        if is_link(&m) {
            return Err(corrupt(format!("link inside the installation: {wanted}")));
        }
        Ok((actual, m))
    }

    /// Resolves `relative` below the root without following links: the full path and the metadata of its
    /// last component.
    fn resolve(&self, relative: &Path) -> Result<(PathBuf, Metadata)> {
        let parts = Self::components(relative)?;
        let mut path = self.root.clone();
        let last = parts.len() - 1;
        for (i, name) in parts.into_iter().enumerate() {
            let (actual, meta) = Self::entry(&path, name)?;
            if i < last && !meta.is_dir() {
                return Err(corrupt("installation path component is not a directory"));
            }
            path.push(actual);
            if i == last {
                return Ok((path, meta));
            }
        }
        unreachable!("a path has at least one component")
    }

    /// The checks after an open: the same entry, reached without links, inside the root.
    fn confirm(&self, relative: &Path, path: &Path, opened: &Metadata) -> Result<()> {
        let (again, meta) = self.resolve(relative)?;
        if again != path || !same_object(&meta, opened) {
            return Err(corrupt("installation entry changed while it was opened"));
        }
        let real = std::fs::canonicalize(path)?;
        let tail =
            real.strip_prefix(&self.root).map_err(|_| corrupt("opened entry resolves outside the installation"))?;
        let expected = path.strip_prefix(&self.root).map_err(|_| corrupt("installation path"))?;
        let same = tail.components().count() == expected.components().count()
            && tail.components().zip(expected.components()).all(|(a, b)| {
                a.as_os_str().to_str().zip(b.as_os_str().to_str()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
            });
        if !same {
            return Err(corrupt(format!("opened entry resolves elsewhere: {}", real.display())));
        }
        Ok(())
    }

    pub fn open(self: &Arc<Self>, relative: &Path) -> Result<InstallFile> {
        Ok(self.open_resolved(relative)?.0)
    }

    /// [`Self::open`], with the full path the file was opened at.
    fn open_resolved(self: &Arc<Self>, relative: &Path) -> Result<(InstallFile, PathBuf)> {
        let (path, meta) = self.resolve(relative)?;
        if !meta.is_file() {
            return Err(corrupt("installation entry is not a file"));
        }
        let file = File::open(&path)?;
        let opened = file.metadata()?;
        self.confirm(relative, &path, &opened)?;
        let file = InstallFile {
            file,
            len: opened.len(),
            opened,
            #[cfg(not(any(unix, windows)))]
            cursor: Mutex::new(()),
        };
        Ok((file, path))
    }

    pub fn read_file(self: &Arc<Self>, relative: &Path, max: usize, w: &mut Work) -> Result<Vec<u8>> {
        Ok(self.read_file_versioned(relative, max, w)?.0)
    }

    /// [`Self::read_file`], with the full path of the file and its fingerprint taken before it was read.
    pub fn read_file_versioned(
        self: &Arc<Self>,
        relative: &Path,
        max: usize,
        w: &mut Work,
    ) -> Result<(Vec<u8>, PathBuf, Fingerprint)> {
        let (file, path) = self.open_resolved(relative)?;
        let n = usize::try_from(file.len).map_err(|_| Error::Limit("file length"))?;
        if n > max {
            return Err(Error::Limit("input size"));
        }
        w.add(n)?;
        let mut b = Vec::new();
        b.try_reserve_exact(n).map_err(|_| Error::Limit("input allocation"))?;
        b.resize(n, 0);
        file.read_exact_at(&mut b, 0)?;
        if file.file.metadata()?.len() != n as u64 {
            return Err(corrupt("input changed size"));
        }
        Ok((b, path, Fingerprint::of(&file.opened)))
    }

    /// The fingerprint of the file at `path` (a path that [`Self::read_file_versioned`] returned), without
    /// following a link; `None` if it is no longer a plain file.
    pub fn fingerprint(path: &Path) -> Option<Fingerprint> {
        std::fs::symlink_metadata(path).ok().filter(Metadata::is_file).map(|m| Fingerprint::of(&m))
    }

    /// The names in the directory `relative`, at most `max` of them.
    pub fn enumerate(self: &Arc<Self>, relative: &Path, max: usize) -> Result<Vec<OsString>> {
        if max == 0 {
            return Err(Error::Limit("directory entries"));
        }
        let (path, meta) = self.resolve(relative)?;
        if !meta.is_dir() {
            return Err(corrupt("installation entry is not a directory"));
        }
        let mut out = Vec::new();
        for row in std::fs::read_dir(&path)? {
            let name = row?.file_name();
            if out.len() >= max {
                return Err(Error::Limit("directory entries"));
            }
            out.push(name);
        }
        let after = std::fs::symlink_metadata(&path)?;
        self.confirm(relative, &path, &after)?;
        Ok(out)
    }
}

impl InstallFile {
    /// The length at open.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether the open file still has the type, length and modification time it had at open.
    pub fn unchanged(&self) -> bool {
        self.file.metadata().is_ok_and(|now| same_object(&now, &self.opened))
    }
}

impl ReadAt for InstallFile {
    fn read_exact_at(&self, buf: &mut [u8], at: u64) -> std::io::Result<()> {
        #[cfg(test)]
        super::tests::probe::note_read(at, buf.len());
        #[cfg(unix)]
        {
            std::os::unix::fs::FileExt::read_exact_at(&self.file, buf, at)
        }
        #[cfg(windows)]
        {
            let (mut buf, mut at) = (buf, at);
            while !buf.is_empty() {
                match std::os::windows::fs::FileExt::seek_read(&self.file, buf, at) {
                    Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                    Ok(n) => {
                        buf = &mut buf[n..];
                        at += n as u64;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        }
        #[cfg(not(any(unix, windows)))]
        {
            use std::io::{Read, Seek, SeekFrom};
            let _cursor = self.cursor.lock().map_err(|_| std::io::Error::other("file cursor lock poisoned"))?;
            let mut file = &self.file;
            file.seek(SeekFrom::Start(at))?;
            file.read_exact(buf)
        }
    }
}

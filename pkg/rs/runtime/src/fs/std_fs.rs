//! The native backing: `std::fs`, confinement by real paths. This is
//! the one module of the reading crates that canonicalises a path; the
//! check's grep gate holds every other module to lexical resolution.
//!
//! Confinement is a check and an open. The check canonicalises the path
//! and compares it with the root; the open must then reach the file the
//! check resolved and nothing else, or a link swapped in between (a
//! time-of-check to time-of-use race) would lead it out of the tree. On
//! Linux and Android the open is the check's own result taken without
//! following a link: the real path is walked from `/` one component at a
//! time, each opened relative to the directory before it with
//! `O_NOFOLLOW` (`openat`, `fstatat` with `AT_SYMLINK_NOFOLLOW`), so a
//! link that takes any component's place between the check and the open
//! fails the operation instead of being followed. Elsewhere the open is
//! by path, after the check, and the race stays open.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{
    DirEntry, EntryKind, FsError, HostFs, NormPath, SourceFs, std_file_kind, std_file_size,
    std_read_file, std_read_file_prefix,
};

/// One tree of the host's files read through `std::fs`. Its root is a
/// real path, and a path under it is confined by comparing its real
/// path with the root: a link inside the tree whose target lies
/// outside it leaves the tree as surely as a `..` does. On Linux and
/// Android the file is then opened by that real path with no link
/// followed, so what is read is what was checked.
#[derive(Clone, Debug)]
pub struct StdFs {
    root: PathBuf,
}

impl StdFs {
    /// The tree at `root`, a real path ([`StdHost::locate`] gives one).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The real path of `relative`, confined.
    fn confined(&self, relative: &NormPath) -> Result<PathBuf, FsError> {
        let path = relative.under(&self.root);
        let resolved = std::fs::canonicalize(&path)?;
        if resolved.starts_with(&self.root) {
            Ok(resolved)
        } else {
            Err(FsError::outside(format!(
                "{} resolves outside its tree",
                path.display()
            )))
        }
    }

    /// What a failed open of the confined `relative` reports: a link
    /// that took the place of a component after the check leaves the
    /// tree as far as the reading can tell.
    fn refused(&self, relative: &NormPath, refusal: open::Refusal) -> FsError {
        match refusal {
            open::Refusal::Link => FsError::outside(format!(
                "{} changed to a link while it was opened",
                relative.under(&self.root).display()
            )),
            open::Refusal::Host(error) => error,
        }
    }
}

impl SourceFs for StdFs {
    fn read(&self, relative: &NormPath) -> Result<Vec<u8>, FsError> {
        open::read(&self.confined(relative)?).map_err(|refusal| self.refused(relative, refusal))
    }

    fn kind(&self, relative: &NormPath) -> Result<EntryKind, FsError> {
        open::kind(&self.confined(relative)?).map_err(|refusal| self.refused(relative, refusal))
    }

    fn list(&self, relative: &NormPath) -> Result<Vec<DirEntry>, FsError> {
        open::list(&self.confined(relative)?).map_err(|refusal| self.refused(relative, refusal))
    }

    fn identity(&self, relative: &NormPath) -> Result<PathBuf, FsError> {
        self.confined(relative)
    }

    fn display(&self, relative: &NormPath) -> Option<PathBuf> {
        Some(relative.under(&self.root))
    }

    fn size(&self, relative: &NormPath) -> Option<u64> {
        open::size(&self.confined(relative).ok()?).ok()
    }
}

/// The native host: a path is located by its real path, and a
/// directory opens as a [`StdFs`].
#[derive(Clone, Copy, Debug, Default)]
pub struct StdHost;

impl HostFs for StdHost {
    fn locate(&self, path: &Path) -> Result<PathBuf, FsError> {
        Ok(std::fs::canonicalize(path)?)
    }

    fn tree(&self, located: &Path) -> Arc<dyn SourceFs> {
        Arc::new(StdFs::new(located))
    }

    fn follow_link(&self, path: &Path) -> Result<PathBuf, FsError> {
        if std::fs::symlink_metadata(path)?.file_type().is_symlink() {
            Ok(std::fs::canonicalize(path)?)
        } else {
            Ok(path.to_path_buf())
        }
    }

    fn read_file(&self, path: &Path) -> Result<Vec<u8>, FsError> {
        std_read_file(path)
    }

    fn read_file_prefix(&self, path: &Path, max: u64) -> Result<Vec<u8>, FsError> {
        std_read_file_prefix(path, max)
    }

    fn file_kind(&self, path: &Path) -> Result<EntryKind, FsError> {
        std_file_kind(path)
    }

    fn file_size(&self, path: &Path) -> Option<u64> {
        std_file_size(path)
    }

    fn working_dir(&self) -> Option<PathBuf> {
        std::env::current_dir().ok()
    }
}

/// Opening a real path the check confined, without following a link:
/// each component is opened relative to the directory before it, from
/// `/`, with `O_NOFOLLOW`. Intermediate directories are opened with
/// `O_PATH`, which asks for no permission beyond the search a lookup by
/// path needs, and the last component is opened or stat'ed as the
/// operation needs it (`O_RDONLY` for a read or a listing, as `std::fs`
/// opens it; `fstatat` for a kind or a size, which opens nothing). A
/// real path holds no link, so on a tree nobody changes every
/// operation reads what `std::fs` would read by that path, and fails
/// as it fails. Like `std::fs`, each call is retried when a signal
/// interrupts it (`EINTR`).
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) mod open {
    use std::ffi::OsStr;
    use std::io::Read as _;
    use std::os::fd::OwnedFd;
    use std::os::unix::ffi::OsStrExt as _;
    use std::path::{Component, Path};

    use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, Stat};
    use rustix::io::{Errno, retry_on_intr};

    use crate::fs::{DirEntry, EntryKind, FsError};

    /// Why an open of a confined path failed.
    #[derive(Debug)]
    pub(in crate::fs) enum Refusal {
        /// A component is a link now: it took the place of what the
        /// check resolved, and is not followed.
        Link,
        /// What the host reports, in `std::fs`'s words.
        Host(FsError),
    }

    impl From<Errno> for Refusal {
        fn from(errno: Errno) -> Self {
            Self::Host(std::io::Error::from(errno).into())
        }
    }

    impl From<std::io::Error> for Refusal {
        fn from(error: std::io::Error) -> Self {
            Self::Host(error.into())
        }
    }

    /// The directory holding the last component of the absolute real
    /// path `path`, opened from `/` with no link followed, and that
    /// component; `None` for `/` itself.
    fn parent(path: &Path) -> Result<(OwnedFd, Option<&OsStr>), Refusal> {
        let mut names = Vec::new();
        for component in path.components() {
            match component {
                Component::RootDir => {}
                Component::Normal(name) => names.push(name),
                // A real path holds none of these.
                Component::Prefix(_) | Component::CurDir | Component::ParentDir => {
                    return Err(Errno::INVAL.into());
                }
            }
        }
        if !path.has_root() {
            return Err(Errno::INVAL.into());
        }
        let last = names.pop();
        let mut dir = retry_on_intr(|| {
            rustix::fs::openat(
                CWD,
                "/",
                OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
                Mode::empty(),
            )
        })?;
        for name in names {
            dir = at(&dir, name, OFlags::PATH | OFlags::DIRECTORY)?;
        }
        Ok((dir, last))
    }

    /// `name` in `dir`, opened with `flags` and no link followed. A
    /// failure where `name` is a link now is [`Refusal::Link`].
    fn at(dir: &OwnedFd, name: &OsStr, flags: OFlags) -> Result<OwnedFd, Refusal> {
        retry_on_intr(|| {
            rustix::fs::openat(
                dir,
                name,
                flags | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
        })
        .map_err(|errno| match lstat(dir, name) {
            Ok(stat) if is_link(&stat) => Refusal::Link,
            _ => errno.into(),
        })
    }

    fn lstat(dir: &OwnedFd, name: &OsStr) -> Result<Stat, Errno> {
        retry_on_intr(|| rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW))
    }

    fn is_link(stat: &Stat) -> bool {
        FileType::from_raw_mode(stat.st_mode) == FileType::Symlink
    }

    /// The real path `path` opened as `flags` asks.
    fn open(path: &Path, flags: OFlags) -> Result<OwnedFd, Refusal> {
        match parent(path)? {
            (dir, Some(name)) => at(&dir, name, flags),
            (dir, None) => at(&dir, OsStr::new("."), flags),
        }
    }

    /// The status of the real path `path`, its last component not
    /// followed.
    fn stat(path: &Path) -> Result<Stat, Refusal> {
        let stat = match parent(path)? {
            (dir, Some(name)) => lstat(&dir, name)?,
            (dir, None) => retry_on_intr(|| rustix::fs::fstat(&dir))?,
        };
        if is_link(&stat) {
            return Err(Refusal::Link);
        }
        Ok(stat)
    }

    pub(in crate::fs) fn read(path: &Path) -> Result<Vec<u8>, Refusal> {
        let mut file = std::fs::File::from(open(path, OFlags::RDONLY)?);
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    pub(in crate::fs) fn kind(path: &Path) -> Result<EntryKind, Refusal> {
        Ok(match FileType::from_raw_mode(stat(path)?.st_mode) {
            FileType::Directory => EntryKind::Dir,
            FileType::RegularFile => EntryKind::File,
            _ => EntryKind::Other,
        })
    }

    pub(in crate::fs) fn size(path: &Path) -> Result<u64, Refusal> {
        u64::try_from(stat(path)?.st_size).map_err(|_| Errno::OVERFLOW.into())
    }

    /// The entries of the real directory `path`, as
    /// [`crate::fs::list_dir`] lists them.
    pub(in crate::fs) fn list(path: &Path) -> Result<Vec<DirEntry>, Refusal> {
        let dir = open(path, OFlags::RDONLY | OFlags::DIRECTORY)?;
        let mut entries = Vec::new();
        // `getdents64` is retried on `EINTR` by `Dir` itself.
        for entry in retry_on_intr(|| Dir::read_from(&dir))? {
            let entry = entry?;
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            if name == "." || name == ".." {
                continue;
            }
            let file_type = match entry.file_type() {
                FileType::Unknown => FileType::from_raw_mode(lstat(&dir, name)?.st_mode),
                known => known,
            };
            let kind = match file_type {
                FileType::Symlink => EntryKind::Link,
                FileType::Directory => EntryKind::Dir,
                FileType::RegularFile => EntryKind::File,
                _ => EntryKind::Other,
            };
            entries.push(match name.to_str() {
                Some(name) => DirEntry::new(name, kind),
                None => DirEntry::lossy(name.to_string_lossy(), kind),
            });
        }
        Ok(entries)
    }
}

/// Opening a real path the check confined by that path, following
/// links: on these hosts a link swapped in after the check is followed.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub(super) mod open {
    use std::path::Path;

    use crate::fs::{DirEntry, EntryKind, FsError, followed_kind, list_dir};

    /// Why an open of a confined path failed: what the host reports.
    #[derive(Debug)]
    pub(in crate::fs) enum Refusal {
        /// Never made here: a link is followed.
        #[expect(dead_code, reason = "only the no-follow open detects a link")]
        Link,
        Host(FsError),
    }

    impl From<std::io::Error> for Refusal {
        fn from(error: std::io::Error) -> Self {
            Self::Host(error.into())
        }
    }

    pub(in crate::fs) fn read(path: &Path) -> Result<Vec<u8>, Refusal> {
        Ok(std::fs::read(path)?)
    }

    pub(in crate::fs) fn kind(path: &Path) -> Result<EntryKind, Refusal> {
        Ok(followed_kind(&std::fs::metadata(path)?))
    }

    pub(in crate::fs) fn size(path: &Path) -> Result<u64, Refusal> {
        Ok(std::fs::metadata(path)?.len())
    }

    pub(in crate::fs) fn list(path: &Path) -> Result<Vec<DirEntry>, Refusal> {
        list_dir(path).map_err(Refusal::Host)
    }
}

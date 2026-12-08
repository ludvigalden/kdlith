//! The native backing: `std::fs`, confinement by real paths. This is
//! the one module of the reading crates that canonicalises a path; the
//! check's grep gate holds every other module to lexical resolution.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{
    DirEntry, EntryKind, FsError, HostFs, NormPath, SourceFs, followed_kind, list_dir,
    std_file_kind, std_file_size, std_read_file, std_read_file_prefix,
};

/// One tree of the host's files read through `std::fs`. Its root is a
/// real path, and a path under it is confined by comparing its real
/// path with the root: a link inside the tree whose target lies
/// outside it leaves the tree as surely as a `..` does.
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
}

impl SourceFs for StdFs {
    fn read(&self, relative: &NormPath) -> Result<Vec<u8>, FsError> {
        Ok(std::fs::read(self.confined(relative)?)?)
    }

    fn kind(&self, relative: &NormPath) -> Result<EntryKind, FsError> {
        Ok(followed_kind(&std::fs::metadata(self.confined(relative)?)?))
    }

    fn list(&self, relative: &NormPath) -> Result<Vec<DirEntry>, FsError> {
        list_dir(&self.confined(relative)?)
    }

    fn identity(&self, relative: &NormPath) -> Result<PathBuf, FsError> {
        self.confined(relative)
    }

    fn display(&self, relative: &NormPath) -> Option<PathBuf> {
        Some(relative.under(&self.root))
    }

    fn size(&self, relative: &NormPath) -> Option<u64> {
        let path = self.confined(relative).ok()?;
        std::fs::metadata(path).ok().map(|meta| meta.len())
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

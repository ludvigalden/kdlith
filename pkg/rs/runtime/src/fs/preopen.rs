//! The WASI backing: `std::fs` under a preopened directory, confinement
//! by lexical resolution. The host refuses to leave a preopen; inside
//! one, a link whose target is absolute or walks back up with `..` is
//! the one shape that can leave a tree, and it is refused as leaving
//! it, so a native and a WASI reading report the same escape.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use super::{
    DirEntry, EntryKind, FsError, HostFs, NormPath, SourceFs, followed_kind, lexical, list_dir,
};

/// One tree of the host's files read through `std::fs` without
/// resolving real paths, which `wasm32-wasip1` cannot: a path is
/// confined lexically, and every link on the way to it whose target is
/// absolute or holds `..` fails closed.
#[derive(Clone, Debug)]
pub struct PreopenFs {
    root: PathBuf,
}

impl PreopenFs {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The host path of `relative`, every link on the way checked.
    fn confined(&self, relative: &NormPath) -> Result<PathBuf, FsError> {
        let mut path = self.root.clone();
        for segment in relative.segments() {
            path.push(segment);
            check_link(&path)?;
        }
        Ok(path)
    }
}

/// Refuse a link whose target can leave the tree it sits in.
fn check_link(path: &Path) -> Result<(), FsError> {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        // What is not there is reported by the operation itself.
        return Ok(());
    };
    if !meta.file_type().is_symlink() {
        return Ok(());
    }
    let target = std::fs::read_link(path)?;
    let leaves = target.is_absolute()
        || target
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::RootDir));
    if leaves {
        return Err(FsError::outside(format!(
            "{} is a link whose target is absolute or walks back up",
            path.display()
        )));
    }
    Ok(())
}

impl SourceFs for PreopenFs {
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

/// The WASI host: a path is located lexically, from the working
/// directory when it is relative, and a directory opens as a
/// [`PreopenFs`].
#[derive(Clone, Copy, Debug, Default)]
pub struct PreopenHost;

impl HostFs for PreopenHost {
    fn locate(&self, path: &Path) -> Result<PathBuf, FsError> {
        let path = match std::env::current_dir() {
            Ok(dir) if path.is_relative() => dir.join(path),
            _ => path.to_path_buf(),
        };
        let path = lexical(&path);
        std::fs::metadata(&path)?;
        Ok(path)
    }

    fn tree(&self, located: &Path) -> Arc<dyn SourceFs> {
        Arc::new(PreopenFs::new(located))
    }
}

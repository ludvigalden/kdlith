//! The WASI backing: `std::fs` under a preopened directory, confinement
//! by lexical resolution. The host refuses to leave a preopen, but
//! inside one a link may point anywhere the preopen reaches. So the
//! backing never lets the host follow a link: it resolves every link on
//! the way itself, splicing its target in place of the link and
//! checking each component that results, and hands the host a path
//! that holds no link. A target that is absolute, a `..` that leaves
//! the tree's root, or a chain longer than [`MAX_LINK_HOPS`] fails
//! closed as leaving the tree, so a native and a WASI reading report
//! the same escape.

use std::collections::VecDeque;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use super::{
    DirEntry, EntryKind, FsError, HostFs, NormPath, SourceFs, followed_kind, lexical, list_dir,
    std_file_kind, std_file_size, std_read_file,
};

/// The most links one path resolves through, as a host bounds a chain
/// (Linux's `MAXSYMLINKS`).
pub const MAX_LINK_HOPS: usize = 40;

/// One tree of the host's files read through `std::fs` without
/// resolving real paths, which `wasm32-wasip1` cannot: every link on
/// the way to a path is resolved lexically under the tree's root.
#[derive(Clone, Debug)]
pub struct PreopenFs {
    root: PathBuf,
}

impl PreopenFs {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The host path of `relative` with every link on the way resolved
    /// under the root, so that the path holds no link: the one the
    /// operation is then handed.
    fn confined(&self, relative: &NormPath) -> Result<PathBuf, FsError> {
        let outside =
            |why: &str| FsError::outside(format!("{} {why}", relative.under(&self.root).display()));
        let mut pending: VecDeque<String> = relative.segments().map(str::to_owned).collect();
        let mut resolved: Vec<String> = Vec::new();
        let mut hops = 0usize;
        // Once a component is missing, the rest is resolved lexically
        // alone: nothing under it can be a link.
        let mut absent = false;
        while let Some(segment) = pending.pop_front() {
            match segment.as_str() {
                "" | "." => continue,
                ".." => {
                    if resolved.pop().is_none() {
                        return Err(outside("resolves through a link out of its tree"));
                    }
                    continue;
                }
                _ => {}
            }
            if absent {
                resolved.push(segment);
                continue;
            }
            let mut path = self.root.clone();
            path.extend(&resolved);
            path.push(&segment);
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                // What is not there is reported by the operation itself,
                // on a path that holds no link.
                absent = true;
                resolved.push(segment);
                continue;
            };
            if !meta.file_type().is_symlink() {
                resolved.push(segment);
                continue;
            }
            hops += 1;
            if hops > MAX_LINK_HOPS {
                return Err(outside("resolves through too many links"));
            }
            let target = std::fs::read_link(&path)?;
            let mut spliced = Vec::new();
            for component in target.components() {
                match component {
                    Component::Normal(name) => match name.to_str() {
                        Some(name) => spliced.push(name.to_owned()),
                        None => return Err(outside("is a link whose target is not UTF-8")),
                    },
                    Component::CurDir => {}
                    Component::ParentDir => spliced.push("..".to_owned()),
                    Component::RootDir | Component::Prefix(_) => {
                        return Err(outside("is a link whose target is absolute"));
                    }
                }
            }
            for name in spliced.into_iter().rev() {
                pending.push_front(name);
            }
        }
        let mut path = self.root.clone();
        path.extend(&resolved);
        Ok(path)
    }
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

    fn read_file(&self, path: &Path) -> Result<Vec<u8>, FsError> {
        std_read_file(path)
    }

    fn file_kind(&self, path: &Path) -> Result<EntryKind, FsError> {
        std_file_kind(path)
    }

    fn file_size(&self, path: &Path) -> Option<u64> {
        std_file_size(path)
    }
}

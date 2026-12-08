//! The in-memory backing: files held by normalised path, with no links,
//! so lexical resolution is the whole of confinement.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{DirEntry, EntryKind, FsError, HostFs, NormPath, SourceFs, lexical};

/// Files held in memory, each keyed by a `/`-separated path. As a tree
/// ([`SourceFs`]) it serves the files under its root; a directory exists
/// where a file lies under it or where one is inserted.
///
/// It also serves as a host ([`HostFs`]): files inserted under absolute
/// keys mirror a part of the host's filesystem, a relative host path is
/// read from the base, and every directory it holds opens as a tree
/// over the same files. The fixture harness mounts a scenario's
/// directory so.
#[derive(Clone, Debug, Default)]
pub struct MemFs {
    files: Arc<BTreeMap<String, Arc<[u8]>>>,
    dirs: Arc<BTreeSet<String>>,
    /// The key of this tree's root; empty for the whole map.
    root: String,
    /// What a relative host path is read from.
    base: Option<PathBuf>,
}

impl MemFs {
    pub fn new() -> Self {
        Self::default()
    }

    /// A tree holding `files`, each keyed by its normalised path.
    pub fn from_files<I, K, V>(files: I) -> Result<Self, super::PathError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<[u8]>,
    {
        let mut fs = Self::new();
        for (key, bytes) in files {
            let key = NormPath::parse(key.as_ref())?;
            fs.insert(key.as_str(), bytes.as_ref());
        }
        Ok(fs)
    }

    /// The tree rooted at the held directory `key`, over the same files.
    #[must_use]
    pub fn at(&self, key: &str) -> Self {
        Self {
            root: match key.trim_end_matches('/') {
                "" if key.starts_with('/') => "/".to_owned(),
                root => root.to_owned(),
            },
            ..self.clone()
        }
    }

    /// Read relative host paths from `base`, as a process reads them
    /// from its working directory.
    #[must_use]
    pub fn with_base(mut self, base: impl Into<PathBuf>) -> Self {
        self.base = Some(base.into());
        self
    }

    /// Hold `bytes` as the file `key`.
    pub fn insert(&mut self, key: &str, bytes: &[u8]) {
        Arc::make_mut(&mut self.files).insert(key.to_owned(), Arc::from(bytes));
    }

    /// Hold the directory `key`, empty or not.
    pub fn insert_dir(&mut self, key: &str) {
        Arc::make_mut(&mut self.dirs).insert(key.trim_end_matches('/').to_owned());
    }

    /// The key of `relative` under this tree's root.
    fn key(&self, relative: &NormPath) -> String {
        match (self.root.as_str(), relative.as_str()) {
            (root, "") => root.to_owned(),
            ("", rest) => rest.to_owned(),
            ("/", rest) => format!("/{rest}"),
            (root, rest) => format!("{root}/{rest}"),
        }
    }

    /// The key of the host path `path`, read from the base when it is
    /// relative.
    fn host_key(&self, path: &Path) -> String {
        let path = match &self.base {
            Some(base) if path.is_relative() => base.join(path),
            _ => path.to_path_buf(),
        };
        lexical(&path).to_string_lossy().into_owned()
    }

    /// What the key `key` names.
    fn kind_of(&self, key: &str) -> Option<EntryKind> {
        if self.files.contains_key(key) {
            return Some(EntryKind::File);
        }
        let prefix = dir_prefix(key);
        let held = self.dirs.contains(key)
            || self
                .files
                .range(prefix.clone()..)
                .next()
                .is_some_and(|(file, _)| file.starts_with(&prefix))
            || self.dirs.iter().any(|dir| dir.starts_with(&prefix));
        held.then_some(EntryKind::Dir)
    }
}

/// The prefix every key under the directory `key` starts with.
fn dir_prefix(key: &str) -> String {
    if key.is_empty() || key.ends_with('/') {
        key.to_owned()
    } else {
        format!("{key}/")
    }
}

fn missing(relative: &NormPath) -> FsError {
    FsError::not_found(format!("{relative}: no such file held in memory"))
}

impl SourceFs for MemFs {
    fn read(&self, relative: &NormPath) -> Result<Vec<u8>, FsError> {
        let key = self.key(relative);
        match self.files.get(&key) {
            Some(bytes) => Ok(bytes.to_vec()),
            None if self.kind_of(&key).is_some() => {
                Err(FsError::other(format!("{relative} is a directory")))
            }
            None => Err(missing(relative)),
        }
    }

    fn kind(&self, relative: &NormPath) -> Result<EntryKind, FsError> {
        self.kind_of(&self.key(relative))
            .ok_or_else(|| missing(relative))
    }

    fn list(&self, relative: &NormPath) -> Result<Vec<DirEntry>, FsError> {
        let key = self.key(relative);
        if self.kind_of(&key) != Some(EntryKind::Dir) {
            return Err(FsError::other(format!("{relative} is not a directory")));
        }
        let prefix = dir_prefix(&key);
        let mut entries: BTreeMap<String, EntryKind> = BTreeMap::new();
        let files = self
            .files
            .range(prefix.clone()..)
            .map(|(file, _)| (file, EntryKind::File))
            .take_while(|(file, _)| file.starts_with(&prefix));
        let dirs = self
            .dirs
            .iter()
            .filter(|dir| dir.starts_with(&prefix))
            .map(|dir| (dir, EntryKind::Dir));
        for (path, kind) in files.chain(dirs) {
            let rest = &path[prefix.len()..];
            if rest.is_empty() {
                continue;
            }
            match rest.split_once('/') {
                Some((name, _)) => {
                    entries.insert(name.to_owned(), EntryKind::Dir);
                }
                None => {
                    entries.entry(rest.to_owned()).or_insert(kind);
                }
            }
        }
        Ok(entries
            .into_iter()
            .map(|(name, kind)| DirEntry::new(name, kind))
            .collect())
    }

    fn identity(&self, relative: &NormPath) -> Result<PathBuf, FsError> {
        let key = self.key(relative);
        if self.kind_of(&key).is_none() {
            return Err(missing(relative));
        }
        Ok(PathBuf::from(key))
    }

    fn size(&self, relative: &NormPath) -> Option<u64> {
        let bytes = self.files.get(&self.key(relative))?;
        u64::try_from(bytes.len()).ok()
    }
}

impl HostFs for MemFs {
    fn locate(&self, path: &Path) -> Result<PathBuf, FsError> {
        let key = self.host_key(path);
        if self.kind_of(&key).is_some() {
            Ok(PathBuf::from(key))
        } else {
            Err(FsError::not_found(format!(
                "{key}: no such file held in memory"
            )))
        }
    }

    fn tree(&self, located: &Path) -> Arc<dyn SourceFs> {
        Arc::new(self.at(&located.to_string_lossy()))
    }

    fn read_file(&self, path: &Path) -> Result<Vec<u8>, FsError> {
        let key = self.host_key(path);
        match self.files.get(&key) {
            Some(bytes) => Ok(bytes.to_vec()),
            None if self.kind_of(&key).is_some() => {
                Err(FsError::other(format!("{key} is a directory")))
            }
            None => Err(FsError::not_found(format!(
                "{key}: no such file held in memory"
            ))),
        }
    }

    fn read_file_prefix(&self, path: &Path, max: u64) -> Result<Vec<u8>, FsError> {
        let mut bytes = self.read_file(path)?;
        bytes.truncate(usize::try_from(max).unwrap_or(usize::MAX));
        Ok(bytes)
    }

    fn file_kind(&self, path: &Path) -> Result<EntryKind, FsError> {
        let key = self.host_key(path);
        self.kind_of(&key)
            .ok_or_else(|| FsError::not_found(format!("{key}: no such file held in memory")))
    }

    fn file_size(&self, path: &Path) -> Option<u64> {
        let bytes = self.files.get(&self.host_key(path))?;
        u64::try_from(bytes.len()).ok()
    }

    fn working_dir(&self) -> Option<PathBuf> {
        self.base.clone()
    }
}

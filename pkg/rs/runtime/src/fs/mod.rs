//! The filesystem backings a reading reads its documents through. Each
//! tree a reading resolves against (the project root, a directory or
//! embedded named source, a store tree) is one backing, and a document
//! is named in it by a normalised path under its root. Resolution is
//! lexical; the one defence it cannot give, against an escape through a
//! link, belongs to the backing: [`StdFs`] compares real paths (and on
//! Linux and Android opens the real path it checked with no link
//! followed, so a link swapped in after the check is refused),
//! [`PreopenFs`] resolves every link itself under the tree's root and
//! refuses one that leaves it (its open, by path, follows a link
//! swapped in after that), and [`MemFs`] has no links. A document
//! the invocation names (an entry, a manifest) is a host file, read
//! through the [`HostFs`] by the path the host located it at.

mod mem;
mod preopen;
mod std_fs;
#[cfg(all(test, unix))]
mod tests;

use std::cell::RefCell;
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

pub use mem::MemFs;
pub use preopen::{PreopenFs, PreopenHost};
pub use std_fs::{StdFs, StdHost};

/// A path under a tree's root, normalised lexically: `/`-separated, no
/// empty or `.` segment, and no `..`. The empty path is the root.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NormPath(Arc<str>);

/// Why a path is not a normalised path under a root.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PathError {
    /// It starts at `/`.
    Absolute,
    /// It separates with a backslash.
    Backslash,
    /// A `..` leaves the root.
    Leaves,
    /// A name of one entry is empty, `.`, `..`, or holds a `/`.
    NotAName,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PathError::Absolute => "it is absolute",
            PathError::Backslash => "it uses a backslash; paths separate with /",
            PathError::Leaves => "a .. leaves the root",
            PathError::NotAName => "it is not the name of one entry",
        })
    }
}

impl std::error::Error for PathError {}

impl NormPath {
    /// The root of a tree.
    pub fn root() -> Self {
        Self(Arc::from(""))
    }

    /// `path` with `.` and empty segments dropped and each `..` taking
    /// back the segment before it. An absolute path, a backslash, or a
    /// `..` that would leave the root is refused.
    pub fn parse(path: &str) -> Result<Self, PathError> {
        if path.starts_with('/') {
            return Err(PathError::Absolute);
        }
        if path.contains('\\') {
            return Err(PathError::Backslash);
        }
        let mut segments: Vec<&str> = Vec::new();
        for segment in path.split('/') {
            match segment {
                "" | "." => {}
                ".." => {
                    segments.pop().ok_or(PathError::Leaves)?;
                }
                other => segments.push(other),
            }
        }
        Ok(Self(Arc::from(segments.join("/"))))
    }

    /// The entry `name` of this directory, as a listing names it. A
    /// listed name is taken as it is, a backslash included; only a name
    /// that is not one entry (empty, `.`, `..`, or holding a `/`) is
    /// refused.
    pub fn child(&self, name: &str) -> Result<Self, PathError> {
        if matches!(name, "" | "." | "..") || name.contains('/') {
            return Err(PathError::NotAName);
        }
        if self.is_root() {
            Ok(Self(Arc::from(name)))
        } else {
            Ok(Self(Arc::from(format!("{}/{name}", self.0))))
        }
    }

    /// The path the `/`-separated names `path` spell, each taken as
    /// [`NormPath::child`] takes it; empty segments are dropped. The
    /// inverse of [`NormPath::as_str`].
    pub fn from_names(path: &str) -> Result<Self, PathError> {
        path.split('/')
            .filter(|segment| !segment.is_empty())
            .try_fold(Self::root(), |path, name| path.child(name))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    /// `rest`, read from this path as a directory, normalised.
    pub fn join(&self, rest: &str) -> Result<Self, PathError> {
        if self.is_root() {
            Self::parse(rest)
        } else {
            Self::parse(&format!("{}/{rest}", self.0))
        }
    }

    /// The directory holding this path; the root's is the root.
    pub fn parent(&self) -> Self {
        match self.0.rsplit_once('/') {
            Some((dir, _)) => Self(Arc::from(dir)),
            None => Self::root(),
        }
    }

    /// The last segment; empty for the root.
    pub fn file_name(&self) -> &str {
        self.0.rsplit_once('/').map_or(&self.0, |(_, name)| name)
    }

    /// The segments, outermost first; none for the root.
    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('/').filter(|segment| !segment.is_empty())
    }

    /// `root` joined with this path as the host spells it.
    pub fn under(&self, root: &Path) -> PathBuf {
        let mut path = root.to_path_buf();
        path.extend(self.segments());
        path
    }
}

impl fmt::Debug for NormPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", &*self.0)
    }
}

impl fmt::Display for NormPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a path names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum EntryKind {
    File,
    Dir,
    /// A link, as a listing reports it; [`SourceFs::kind`] follows it.
    Link,
    /// Anything else: a device, a socket, a pipe.
    Other,
}

/// One entry of a directory, as a listing reports it: links are not
/// followed.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DirEntry {
    pub name: String,
    pub kind: EntryKind,
    /// The host's name is not UTF-8: `name` renders it with what is not
    /// replaced, and names no entry the backing can serve.
    pub lossy: bool,
}

impl DirEntry {
    pub fn new(name: impl Into<String>, kind: EntryKind) -> Self {
        Self {
            name: name.into(),
            kind,
            lossy: false,
        }
    }

    /// An entry whose host name is not UTF-8, rendered as `name`.
    pub fn lossy(name: impl Into<String>, kind: EntryKind) -> Self {
        Self {
            lossy: true,
            ..Self::new(name, kind)
        }
    }
}

/// Why a backing could not serve a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FsErrorKind {
    /// Nothing is there.
    NotFound,
    /// The path leaves its tree through a link.
    Outside,
    /// Anything else the backing reports.
    Other,
}

/// A backing's failure, with the message a diagnostic shows.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FsError {
    pub kind: FsErrorKind,
    pub message: String,
}

impl FsError {
    pub fn new(kind: FsErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(FsErrorKind::NotFound, message)
    }

    pub fn outside(message: impl Into<String>) -> Self {
        Self::new(FsErrorKind::Outside, message)
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self::new(FsErrorKind::Other, message)
    }
}

impl From<std::io::Error> for FsError {
    fn from(error: std::io::Error) -> Self {
        let kind = match error.kind() {
            std::io::ErrorKind::NotFound => FsErrorKind::NotFound,
            _ => FsErrorKind::Other,
        };
        Self::new(kind, error.to_string())
    }
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for FsError {}

/// One tree of files a reading reads through, addressed by normalised
/// paths under its root; it serves nothing outside the tree. A
/// reading's workers read through it too, hence `Send + Sync`.
pub trait SourceFs: Send + Sync {
    /// The bytes of a confined file; the caller bounds the size
    /// (`MAX_DOCUMENT_BYTES`), asking [`SourceFs::size`] first.
    fn read(&self, relative: &NormPath) -> Result<Vec<u8>, FsError>;

    /// What a confined path names, links followed inside the tree; a
    /// link whose target leaves the tree is [`FsErrorKind::Outside`].
    fn kind(&self, relative: &NormPath) -> Result<EntryKind, FsError>;

    /// The entries of a confined directory, links not followed.
    fn list(&self, relative: &NormPath) -> Result<Vec<DirEntry>, FsError>;

    /// The identity of a confined path in a reading: two paths with
    /// one identity are one document (a repeat, a cycle, a replay).
    /// [`StdFs`] gives the real path and [`PreopenFs`] the path with
    /// every link resolved lexically under the root, so two spellings
    /// of one file through a link are one document; [`MemFs`], which
    /// has no links, gives its key.
    fn identity(&self, relative: &NormPath) -> Result<PathBuf, FsError>;

    /// The host path a diagnostic may show; `None` for memory.
    fn display(&self, _relative: &NormPath) -> Option<PathBuf> {
        None
    }

    /// The size of a file in bytes, when the backing knows it without
    /// reading it.
    fn size(&self, _relative: &NormPath) -> Option<u64> {
        None
    }
}

/// The host side of a reading's backing: how it locates a path the
/// invocation names (the project root, an entry document, a directory
/// source, a store tree) and opens a directory it located as a tree.
pub trait HostFs: Send + Sync {
    /// The path a reading identifies the host path `path` by: its real
    /// path where the host can give one, else `path` normalised
    /// lexically. A path that names nothing is
    /// [`FsErrorKind::NotFound`].
    fn locate(&self, path: &Path) -> Result<PathBuf, FsError>;

    /// The tree rooted at the directory `located`, a path
    /// [`HostFs::locate`] gave.
    fn tree(&self, located: &Path) -> Arc<dyn SourceFs>;

    /// The bytes of the host file `path`, read as the host names it:
    /// a document the invocation names (an entry, a manifest, an
    /// overrides file) is read by its own path, whatever its name.
    fn read_file(&self, path: &Path) -> Result<Vec<u8>, FsError>;

    /// At most the first `max` bytes of the host file `path`, read
    /// without reading the rest: a device or a pipe that never ends
    /// is read no further.
    fn read_file_prefix(&self, path: &Path, max: u64) -> Result<Vec<u8>, FsError>;

    /// What the host path `path` names, links followed.
    fn file_kind(&self, path: &Path) -> Result<EntryKind, FsError>;

    /// The size of the host file `path`, when the host knows it.
    fn file_size(&self, path: &Path) -> Option<u64>;

    /// The file the host path `path` names when it is a symbolic link,
    /// `path` itself when it is not: where a write that must replace the
    /// file a link names (`fmt`) puts its staged copy. The default has
    /// no links.
    fn follow_link(&self, path: &Path) -> Result<PathBuf, FsError> {
        Ok(path.to_path_buf())
    }

    /// The directory the host reads a relative path from, as the
    /// reading gives it a lexical base: profile match rules compare an
    /// entry's path made absolute from it. `None` when the host has
    /// none, and a relative path then stays relative.
    fn working_dir(&self) -> Option<PathBuf> {
        None
    }
}

/// `path` with `.` dropped and each `..` taking back the component
/// before it; a `..` at the root of an absolute path stays at the root,
/// and a leading `..` of a relative path is kept.
pub fn lexical(path: &Path) -> PathBuf {
    let mut out: Vec<Component<'_>> = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match out.last() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => out.push(component),
            },
            other => out.push(other),
        }
    }
    if out.is_empty() {
        return PathBuf::from(".");
    }
    out.iter().collect()
}

thread_local! {
    static DEFAULT: RefCell<Option<Arc<dyn HostFs>>> = const { RefCell::new(None) };
}

/// The host backing a reading uses when its options name none:
/// [`StdHost`], or [`PreopenHost`] when the target OS is WASI.
pub fn default_host() -> Arc<dyn HostFs> {
    default_host_at(None)
}

/// [`default_host`] for a reading that declares the root `base`: where
/// the target OS is WASI, whose working directory is emulated from `/`
/// and says nothing of where the launcher stands, a relative path is
/// read from `base` when it is absolute. A native host keeps its real
/// working directory, whatever `base` is.
pub fn default_host_at(base: Option<&Path>) -> Arc<dyn HostFs> {
    if let Some(host) = DEFAULT.with(|default| default.borrow().clone()) {
        return host;
    }
    platform_host_at(base)
}

/// The platform's own host backing, whatever a thread's default is:
/// [`StdHost`], or [`PreopenHost`] when the target OS is WASI. What
/// writes to the real filesystem (`fmt`) resolves links through it, not
/// through a reading's host, which an embedder may have replaced by one
/// with no links.
pub fn platform_host() -> Arc<dyn HostFs> {
    platform_host_at(None)
}

fn platform_host_at(base: Option<&Path>) -> Arc<dyn HostFs> {
    #[cfg(target_os = "wasi")]
    {
        Arc::new(match base {
            Some(base) if base.is_absolute() => PreopenHost::at(base),
            _ => PreopenHost::new(),
        })
    }
    #[cfg(not(target_os = "wasi"))]
    {
        let _ = base;
        Arc::new(StdHost)
    }
}

/// Run `f` with `host` as this thread's default host backing: every
/// reading on the thread whose options name none reads through it. A
/// test seam: the fixture harness runs the suite over a [`MemFs`] so.
#[doc(hidden)]
pub fn with_default_host<T>(host: Arc<dyn HostFs>, f: impl FnOnce() -> T) -> T {
    /// Puts the previous default back when dropped, so a panic caught
    /// outside leaves the thread as it found it.
    struct Restore(Option<Arc<dyn HostFs>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous = self.0.take();
            DEFAULT.with(|default| *default.borrow_mut() = previous);
        }
    }
    let _restore = Restore(DEFAULT.with(|default| default.borrow_mut().replace(host)));
    f()
}

/// The entry kind of a file type, links not followed.
fn listed_kind(kind: std::fs::FileType) -> EntryKind {
    if kind.is_symlink() {
        EntryKind::Link
    } else if kind.is_dir() {
        EntryKind::Dir
    } else if kind.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    }
}

/// The entry kind of metadata, links followed.
fn followed_kind(meta: &std::fs::Metadata) -> EntryKind {
    if meta.is_dir() {
        EntryKind::Dir
    } else if meta.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    }
}

/// A directory's entries as the host lists them, links not followed.
/// An entry the host fails to read, or whose type it fails to give,
/// fails the listing: a listing is whole or it is an error.
fn list_dir(dir: &Path) -> Result<Vec<DirEntry>, FsError> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = listed_kind(entry.file_type()?);
        entries.push(match entry.file_name().into_string() {
            Ok(name) => DirEntry::new(name, kind),
            Err(name) => DirEntry::lossy(name.to_string_lossy(), kind),
        });
    }
    Ok(entries)
}

/// The host file `path` read through `std::fs`, as the native and the
/// WASI hosts read a path the invocation names.
fn std_read_file(path: &Path) -> Result<Vec<u8>, FsError> {
    Ok(std::fs::read(path)?)
}

fn std_read_file_prefix(path: &Path, max: u64) -> Result<Vec<u8>, FsError> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(max)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn std_file_kind(path: &Path) -> Result<EntryKind, FsError> {
    Ok(followed_kind(&std::fs::metadata(path)?))
}

fn std_file_size(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|meta| meta.len())
}

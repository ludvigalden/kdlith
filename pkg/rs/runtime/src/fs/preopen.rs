//! The WASI backing: `std::fs` under a preopened directory, confinement
//! by lexical resolution. The host refuses to leave a preopen, but
//! inside one a link may point anywhere the preopen reaches. So the
//! backing never lets the host follow a link: it resolves every link on
//! the way itself, splicing its target in place of the link and
//! checking each component that results, and hands the host a path
//! that holds no link. A target that is absolute or a `..` that leaves
//! the tree's root fails closed as leaving the tree, so a native and a
//! WASI reading report the same escape; where the host would find
//! nothing there, or loop (a chain longer than [`MAX_LINK_HOPS`]), it
//! reports what a native reading reports. One shape differs: a link
//! that leaves the tree and comes back into it is refused here, where
//! a native reading, comparing real paths, follows it.
//!
//! The resolution and the open are two steps. Stable `std` on
//! `wasm32-wasip1` offers neither `openat` nor `O_NOFOLLOW`, so the
//! host opens the resolved path by name and follows a link on it: one
//! swapped into the path between the two is followed. The preopen
//! bounds where that can lead, but a tree's root is usually below its
//! preopen (a launcher may preopen `/`), so inside the preopen the
//! resolution here is the only confinement, and it is not atomic.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use super::{
    DirEntry, EntryKind, FsError, FsErrorKind, HostFs, NormPath, SourceFs, followed_kind, list_dir,
    std_file_kind, std_file_size, std_read_file, std_read_file_prefix,
};

/// The most links one path resolves through, as a host bounds a chain
/// (Linux's `MAXSYMLINKS`).
pub const MAX_LINK_HOPS: usize = 40;

/// The error a host gives a path that resolves through too many links
/// (`ELOOP`), in the host's own words.
fn loop_error() -> FsError {
    #[cfg(target_os = "linux")]
    let error = std::io::Error::from_raw_os_error(40);
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
    let error = std::io::Error::from_raw_os_error(62);
    #[cfg(target_os = "wasi")]
    let error = std::io::Error::from_raw_os_error(32);
    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "wasi"
    )))]
    let error = std::io::Error::other("too many levels of symbolic links");
    FsError::from(error)
}

/// Why resolving a path's links stopped short of a path.
enum Stop {
    /// What the host reports for the path: a component missing or not a
    /// directory under a later `..`, or a link that cannot be read.
    Error(FsError),
    /// More than [`MAX_LINK_HOPS`] links.
    Loop,
    /// A confined resolution leaves its root: at the host path `at`,
    /// with the rest of the path after it.
    Leaves { at: PathBuf },
}

/// The components of a path as names and `..`, the root and `.` left
/// out.
fn names(path: &Path) -> impl Iterator<Item = OsString> + '_ {
    path.components().filter_map(|component| match component {
        Component::Normal(name) => Some(name.to_owned()),
        Component::ParentDir => Some(OsString::from("..")),
        Component::CurDir | Component::RootDir | Component::Prefix(_) => None,
    })
}

/// Resolve every link of `pending`, read from the directory `root`
/// (itself holding no link), as the kernel resolves a path: a link's
/// target replaces it and is resolved in turn, a `..` takes back the
/// component before it, and one after a missing component, or after
/// one that is not a directory, fails as the kernel fails it. The
/// result holds no link. `confine`: a `..` past `root` or an absolute
/// target leaves it ([`Stop::Leaves`]); otherwise `root` is the host's
/// root, where `..` stays and an absolute target starts over.
fn resolve_links(
    root: &Path,
    mut pending: VecDeque<OsString>,
    confine: bool,
    hops: &mut usize,
) -> Result<PathBuf, Stop> {
    let mut resolved: Vec<OsString> = Vec::new();
    // Once a component is missing or not a directory, nothing under it
    // can be a link: the rest is resolved lexically, and a `..` fails as
    // the lookup of that component failed.
    let mut missing: Option<FsError> = None;
    let at = |resolved: &[OsString]| {
        let mut path = root.to_path_buf();
        path.extend(resolved);
        path
    };
    while let Some(segment) = pending.pop_front() {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            if let Some(error) = &missing {
                return Err(Stop::Error(error.clone()));
            }
            match resolved.last() {
                Some(last) if last != ".." => {
                    resolved.pop();
                }
                _ if confine => {
                    let mut at = root.join("..");
                    at.extend(pending);
                    return Err(Stop::Leaves { at });
                }
                // A relative path (an empty root) keeps the `..` it
                // cannot take back; the host's root keeps none.
                _ if root.as_os_str().is_empty() => resolved.push(segment),
                _ => {}
            }
            continue;
        }
        if missing.is_some() {
            resolved.push(segment);
            continue;
        }
        let path = at(&resolved).join(&segment);
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) => {
                missing = Some(error.into());
                resolved.push(segment);
                continue;
            }
        };
        if !meta.file_type().is_symlink() {
            resolved.push(segment);
            continue;
        }
        *hops += 1;
        if *hops > MAX_LINK_HOPS {
            return Err(Stop::Loop);
        }
        let target = std::fs::read_link(&path).map_err(|error| Stop::Error(error.into()))?;
        if target.has_root() {
            if confine {
                let mut at = target;
                at.extend(pending);
                return Err(Stop::Leaves { at });
            }
            resolved.clear();
        }
        let spliced: Vec<OsString> = names(&target).collect();
        for name in spliced.into_iter().rev() {
            pending.push_front(name);
        }
    }
    Ok(at(&resolved))
}

/// What a relative host path is read from. A WASI process has no
/// working directory of its own: wasi-libc emulates one from `/`,
/// whatever the launcher stood in. So the launcher's own, which it
/// gives as `PWD`, is taken where the guest can reach it (a launcher
/// that preopens `/`, or a parent of it); else the base the host was
/// given, the root a reading declares; else the emulated one, which a
/// launcher that preopens `.` reads its relative paths through.
fn working_dir(base: Option<&Path>) -> Option<PathBuf> {
    launcher_dir()
        .or_else(|| base.map(Path::to_path_buf))
        .or_else(|| std::env::current_dir().ok())
}

/// The launcher's working directory (`PWD`), when it is an absolute
/// path to a directory the guest can open.
fn launcher_dir() -> Option<PathBuf> {
    let pwd = PathBuf::from(std::env::var_os("PWD")?);
    (pwd.is_absolute() && std::fs::metadata(&pwd).is_ok_and(|meta| meta.is_dir())).then_some(pwd)
}

/// A host path with its links resolved, as a real path is given: a
/// relative path is read from `base` (the host's working directory
/// without one), and a path that names nothing fails.
fn host_resolved(path: &Path, base: Option<&Path>, hops: &mut usize) -> Result<PathBuf, FsError> {
    let path = match working_dir(base) {
        Some(dir) if path.is_relative() => dir.join(path),
        _ => path.to_path_buf(),
    };
    let root = path
        .ancestors()
        .last()
        .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
    match resolve_links(&root, names(&path).collect(), false, hops) {
        Ok(resolved) => {
            std::fs::symlink_metadata(&resolved)?;
            Ok(resolved)
        }
        Err(Stop::Error(error)) => Err(error),
        Err(Stop::Loop) => Err(loop_error()),
        Err(Stop::Leaves { .. }) => Err(FsError::other("a host path cannot leave the host")),
    }
}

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
    /// operation is then handed. A path that leaves the root is
    /// refused as leaving it, unless the host would find nothing there
    /// or loop, which it reports as a native reading does.
    fn confined(&self, relative: &NormPath) -> Result<PathBuf, FsError> {
        let mut hops = 0usize;
        let pending = relative.segments().map(OsString::from).collect();
        match resolve_links(&self.root, pending, true, &mut hops) {
            Ok(path) => Ok(path),
            Err(Stop::Error(error)) => Err(error),
            Err(Stop::Loop) => Err(loop_error()),
            Err(Stop::Leaves { at }) => {
                let outside = FsError::outside(format!(
                    "{} resolves through a link out of its tree",
                    relative.under(&self.root).display()
                ));
                match host_resolved(&at, None, &mut hops) {
                    Err(error) if error.kind == FsErrorKind::NotFound => Err(error),
                    Err(error) if error.message == loop_error().message => Err(error),
                    _ => Err(outside),
                }
            }
        }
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

/// The WASI host: a path is located with its links resolved component
/// by component, as a native host gives its real path (from the
/// working directory when it is relative), and a directory opens as a
/// [`PreopenFs`]. The working directory of a WASI process is emulated
/// from `/` and says nothing of where its launcher stands, so a relative
/// path is read from the launcher's own (`PWD`) where the guest reaches
/// it, else from the base a host may be given ([`PreopenHost::at`]):
/// the root a reading declares.
#[derive(Clone, Debug, Default)]
pub struct PreopenHost {
    base: Option<PathBuf>,
}

impl PreopenHost {
    /// A host reading relative paths from the process's working
    /// directory.
    pub fn new() -> Self {
        Self::default()
    }

    /// A host reading relative paths from `base`, an absolute path the
    /// launcher preopened.
    pub fn at(base: impl Into<PathBuf>) -> Self {
        Self {
            base: Some(base.into()),
        }
    }
}

/// Why `PreopenHost::follow` stopped.
enum Followed {
    /// Too many links: the host's `ELOOP`.
    Loop,
    /// Any other failure, in the host's words.
    Error(FsError),
}

impl PreopenHost {
    /// `path` with the links of its directories and its own resolved as
    /// the host resolves them, `..` of a link's target taken beside the
    /// directory the link is really in: Node's WASI (and wasi-libc)
    /// would take it beside the spelling's. Where nothing resolves
    /// (a missing file, a loop) the path stays, and the host's own
    /// error follows from using it; any other failure is returned.
    fn followed(&self, path: &Path) -> Result<PathBuf, FsError> {
        match self.follow(path) {
            Ok(followed) => Ok(followed),
            Err(Followed::Loop) => Ok(path.to_path_buf()),
            Err(Followed::Error(error)) if error.kind == FsErrorKind::NotFound => {
                Ok(path.to_path_buf())
            }
            Err(Followed::Error(error)) => Err(error),
        }
    }

    /// `follow_link`, with a link loop told apart from other failures.
    fn follow(&self, path: &Path) -> Result<PathBuf, Followed> {
        let mut path = path.to_path_buf();
        let mut hops = 0usize;
        loop {
            // The directory the name is in has no link left, as the
            // host resolves it; the name itself is the one to follow.
            let Some(name) = path.file_name().map(ToOwned::to_owned) else {
                return Ok(path);
            };
            let dir = path.parent().unwrap_or_else(|| Path::new(""));
            let root = if dir.is_absolute() {
                PathBuf::from("/")
            } else {
                PathBuf::new()
            };
            let dir = match resolve_links(&root, names(dir).collect(), false, &mut hops) {
                Ok(dir) => dir,
                Err(Stop::Error(error)) => return Err(Followed::Error(error)),
                Err(Stop::Loop) => return Err(Followed::Loop),
                Err(Stop::Leaves { .. }) => {
                    return Err(Followed::Error(FsError::other(
                        "a host path cannot leave the host",
                    )));
                }
            };
            path = dir.join(&name);
            if !std::fs::symlink_metadata(&path)
                .map_err(|e| Followed::Error(e.into()))?
                .file_type()
                .is_symlink()
            {
                return Ok(path);
            }
            hops += 1;
            if hops > MAX_LINK_HOPS {
                return Err(Followed::Loop);
            }
            let target = std::fs::read_link(&path).map_err(|e| Followed::Error(e.into()))?;
            path = if target.has_root() {
                target
            } else {
                dir.join(target)
            };
        }
    }
}

impl HostFs for PreopenHost {
    fn locate(&self, path: &Path) -> Result<PathBuf, FsError> {
        host_resolved(path, self.base.as_deref(), &mut 0)
    }

    fn working_dir(&self) -> Option<PathBuf> {
        working_dir(self.base.as_deref())
    }

    fn tree(&self, located: &Path) -> Arc<dyn SourceFs> {
        Arc::new(PreopenFs::new(located))
    }

    /// The file a link chain ends at: the directory the name is in is
    /// resolved link by link first (as `locate` does), then the name's
    /// own links are read, each target taken beside the directory its
    /// link is really in. The path keeps a relative spelling, which a
    /// preopen of `.` reaches and an absolute one does not. Real paths
    /// are not available.
    fn follow_link(&self, path: &Path) -> Result<PathBuf, FsError> {
        self.follow(path).map_err(|stop| match stop {
            Followed::Loop => loop_error(),
            Followed::Error(error) => error,
        })
    }

    fn read_file(&self, path: &Path) -> Result<Vec<u8>, FsError> {
        std_read_file(&self.followed(path)?)
    }

    fn read_file_prefix(&self, path: &Path, max: u64) -> Result<Vec<u8>, FsError> {
        std_read_file_prefix(&self.followed(path)?, max)
    }

    fn file_kind(&self, path: &Path) -> Result<EntryKind, FsError> {
        std_file_kind(&self.followed(path)?)
    }

    fn file_size(&self, path: &Path) -> Option<u64> {
        self.followed(path)
            .ok()
            .and_then(|path| std_file_size(&path))
    }
}

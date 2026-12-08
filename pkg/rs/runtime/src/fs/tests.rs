//! The backings' confinement against real links on the host: a tree
//! under a scratch directory, links into and out of it, read through
//! [`StdFs`] and [`PreopenFs`] alike.

use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::{
    EntryKind, FsErrorKind, HostFs, MemFs, NormPath, PreopenFs, SourceFs, StdFs, StdHost,
    default_host, with_default_host,
};

/// A scratch directory removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let at = std::env::temp_dir().join(format!(
            "kdlith-runtime-fs-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).unwrap();
        Self(std::fs::canonicalize(&at).unwrap())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// `base/outside.kdl` and `base/a/outdir/x.kdl` outside the tree
/// `base/a/tree`, which holds `file.kdl`, `dir/inner.kdl`, and these
/// links:
///
/// - `abs` → the absolute path of `outside.kdl`
/// - `up` → `../../outside.kdl`
/// - `b` → the absolute path of `outside.kdl`, and `chain` → `b`
/// - `e` → `../..`, and `d` → `e` (so `d/outside.kdl` is `base/outside.kdl`)
/// - `outdir` → `../outdir`, a directory outside
/// - `alias` → `file.kdl`, `dirlink` → `dir`, `dir/back` → `../file.kdl`
/// - `loop1` → `loop2` → `loop1`
fn layout() -> (Scratch, PathBuf) {
    let scratch = Scratch::new();
    let base = scratch.0.clone();
    let tree = base.join("a/tree");
    write(&base.join("outside.kdl"), "outside\n");
    write(&base.join("a/outdir/x.kdl"), "outdir\n");
    write(&tree.join("file.kdl"), "file\n");
    write(&tree.join("dir/inner.kdl"), "inner\n");
    let outside = base.join("outside.kdl");
    symlink(&outside, tree.join("abs")).unwrap();
    symlink("../../outside.kdl", tree.join("up")).unwrap();
    symlink(&outside, tree.join("b")).unwrap();
    symlink("b", tree.join("chain")).unwrap();
    symlink("../..", tree.join("e")).unwrap();
    symlink("e", tree.join("d")).unwrap();
    symlink("../outdir", tree.join("outdir")).unwrap();
    symlink("file.kdl", tree.join("alias")).unwrap();
    symlink("dir", tree.join("dirlink")).unwrap();
    symlink("../file.kdl", tree.join("dir/back")).unwrap();
    symlink("loop2", tree.join("loop1")).unwrap();
    symlink("loop1", tree.join("loop2")).unwrap();
    (scratch, tree)
}

fn path(text: &str) -> NormPath {
    NormPath::parse(text).unwrap()
}

/// Both backings over the tree.
fn backings(tree: &Path) -> [(&'static str, Box<dyn SourceFs>); 2] {
    [
        ("StdFs", Box::new(StdFs::new(tree))),
        ("PreopenFs", Box::new(PreopenFs::new(tree))),
    ]
}

/// Every operation on `relative` fails as leaving the tree.
fn assert_outside(name: &str, fs: &dyn SourceFs, relative: &str) {
    let at = path(relative);
    let kind = |result: Result<(), super::FsError>| result.map_err(|error| error.kind);
    assert_eq!(
        kind(fs.read(&at).map(drop)),
        Err(FsErrorKind::Outside),
        "{name}: read {relative}"
    );
    assert_eq!(
        kind(fs.kind(&at).map(drop)),
        Err(FsErrorKind::Outside),
        "{name}: kind {relative}"
    );
    assert_eq!(
        kind(fs.identity(&at).map(drop)),
        Err(FsErrorKind::Outside),
        "{name}: identity {relative}"
    );
    assert_eq!(fs.size(&at), None, "{name}: size {relative}");
}

#[test]
fn an_absolute_link_target_is_refused() {
    let (_scratch, tree) = layout();
    for (name, fs) in backings(&tree) {
        assert_outside(name, fs.as_ref(), "abs");
    }
}

#[test]
fn a_dotdot_link_target_leaving_the_tree_is_refused() {
    let (_scratch, tree) = layout();
    for (name, fs) in backings(&tree) {
        assert_outside(name, fs.as_ref(), "up");
    }
}

#[test]
fn a_chain_to_an_absolute_target_is_refused() {
    let (_scratch, tree) = layout();
    for (name, fs) in backings(&tree) {
        assert_outside(name, fs.as_ref(), "chain");
    }
}

#[test]
fn a_chain_through_a_dotdot_directory_link_is_refused() {
    let (_scratch, tree) = layout();
    for (name, fs) in backings(&tree) {
        assert_outside(name, fs.as_ref(), "d/outside.kdl");
        let listed = fs.list(&path("d")).map_err(|error| error.kind);
        assert_eq!(listed, Err(FsErrorKind::Outside), "{name}: list d");
    }
}

#[test]
fn a_linked_directory_outside_the_tree_is_refused() {
    let (_scratch, tree) = layout();
    for (name, fs) in backings(&tree) {
        assert_outside(name, fs.as_ref(), "outdir");
        assert_outside(name, fs.as_ref(), "outdir/x.kdl");
        let listed = fs.list(&path("outdir")).map_err(|error| error.kind);
        assert_eq!(listed, Err(FsErrorKind::Outside), "{name}: list outdir");
    }
}

#[test]
fn a_link_loop_fails() {
    let (_scratch, tree) = layout();
    for (name, fs) in backings(&tree) {
        assert!(fs.read(&path("loop1")).is_err(), "{name}: read loop1");
    }
    let preopen = PreopenFs::new(&tree);
    let error = preopen.read(&path("loop1")).unwrap_err();
    assert_eq!(error.kind, FsErrorKind::Outside, "{}", error.message);
}

#[test]
fn an_in_tree_relative_link_is_followed() {
    let (_scratch, tree) = layout();
    for (name, fs) in backings(&tree) {
        let fs = fs.as_ref();
        assert_eq!(fs.read(&path("alias")).unwrap(), b"file\n", "{name}");
        assert_eq!(fs.kind(&path("alias")).unwrap(), EntryKind::File, "{name}");
        assert_eq!(fs.size(&path("alias")), Some(5), "{name}");
        assert_eq!(fs.kind(&path("dirlink")).unwrap(), EntryKind::Dir, "{name}");
        assert_eq!(
            fs.read(&path("dirlink/inner.kdl")).unwrap(),
            b"inner\n",
            "{name}"
        );
        assert_eq!(fs.read(&path("dir/back")).unwrap(), b"file\n", "{name}");
        let listed = fs.list(&path("dirlink")).unwrap();
        let mut names: Vec<&str> = listed.iter().map(|entry| entry.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["back", "inner.kdl"], "{name}");
    }
}

#[test]
fn two_spellings_through_an_in_tree_link_are_one_identity() {
    let (_scratch, tree) = layout();
    for (name, fs) in backings(&tree) {
        let fs = fs.as_ref();
        let file = fs.identity(&path("file.kdl")).unwrap();
        assert_eq!(fs.identity(&path("alias")).unwrap(), file, "{name}");
        assert_eq!(fs.identity(&path("dir/back")).unwrap(), file, "{name}");
        assert_eq!(
            fs.identity(&path("dirlink/inner.kdl")).unwrap(),
            fs.identity(&path("dir/inner.kdl")).unwrap(),
            "{name}"
        );
    }
    let std = StdFs::new(&tree);
    assert_eq!(std.identity(&path("alias")).unwrap(), tree.join("file.kdl"));
}

#[test]
fn a_listing_marks_a_name_that_is_not_utf8() {
    let (_scratch, tree) = layout();
    let raw = std::ffi::OsStr::from_bytes(b"bad\xffname.kdl");
    std::fs::write(tree.join("dir").join(raw), "x").unwrap();
    for (name, fs) in backings(&tree) {
        let listed = fs.list(&path("dir")).unwrap();
        let lossy: Vec<&str> = listed
            .iter()
            .filter(|entry| entry.lossy)
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(lossy, ["bad\u{fffd}name.kdl"], "{name}");
    }
}

#[test]
fn a_host_reads_a_file_by_any_name() {
    let (_scratch, tree) = layout();
    let raw = std::ffi::OsStr::from_bytes(b"a\\b\xff.kdl");
    let file = tree.join("dir").join(raw);
    std::fs::write(&file, "named").unwrap();
    assert_eq!(StdHost.read_file(&file).unwrap(), b"named");
    assert_eq!(StdHost.file_kind(&file).unwrap(), EntryKind::File);
    assert_eq!(StdHost.file_size(&file), Some(5));
}

#[test]
fn a_child_name_keeps_a_backslash() {
    let dir = path("dir");
    assert_eq!(dir.child("a\\b").unwrap().as_str(), "dir/a\\b");
    assert!(dir.child("..").is_err());
    assert!(dir.child("a/b").is_err());
    assert!(NormPath::parse("a\\b").is_err());
    assert_eq!(NormPath::from_names("x/a\\b").unwrap().as_str(), "x/a\\b");
}

#[test]
fn a_panic_leaves_the_default_host_as_it_was() {
    let mem: Arc<dyn HostFs> = Arc::new(MemFs::new());
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_default_host(mem, || panic!("inside"))
    }));
    assert!(caught.is_err());
    // An empty MemFs holds nothing; the native host locates the root.
    assert!(default_host().locate(Path::new("/")).is_ok());
}

#[test]
fn a_session_locates_through_its_own_host() {
    use crate::{Admission, Context, ContextLayout, Invocations, Repeated};
    let mut mem = MemFs::new();
    mem.insert("/held/entry.kdl", b"entry");
    mem.insert("/held/part.kdl", b"part");
    let host: Arc<dyn HostFs> = Arc::new(mem);
    let context = || Context::new(ContextLayout::new());
    // The paths exist only in memory: the default host finds neither.
    let mut native = Invocations::new();
    assert!(
        native
            .enter_root(Path::new("/held/entry.kdl"), context())
            .is_err()
    );
    let mut session = Invocations::new().with_host(host);
    let entry = session
        .enter_root(Path::new("/held/entry.kdl"), context())
        .unwrap();
    assert_eq!(
        session.get(entry).unwrap().path,
        PathBuf::from("/held/entry.kdl")
    );
    let admitted = session
        .request_projected("part.kdl", Repeated::Reject, context())
        .unwrap();
    let Admission::Invoke(part) = admitted else {
        panic!("{admitted:?}");
    };
    assert_eq!(
        session.get(part).unwrap().path,
        PathBuf::from("/held/part.kdl")
    );
}

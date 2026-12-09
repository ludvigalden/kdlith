//! The engine's reading through its host backing against real files on
//! the host: a link on a pattern's way out of the source, entry and
//! walked names that are not portable, and the tree digest's account
//! of every entry. The fixture corpus holds no link and no name that is
//! not UTF-8, so these are tested here.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use kdlith_diagnostic::ByteSpan;
use kdlith_runtime::{HostFs, MemFs, NormPath, StdFs, StdHost};

use crate::definition::{LocationsDecl, Patterns};
use crate::diag::Site;
use crate::digest::{digest_tree, files_digest, tree_digest_with};
use crate::documents::{read_host_text, read_opened};
use crate::locations::{Home, Importer, Opened, Place, Sources};
use crate::sources::SourceInputs;

/// A scratch directory removed when dropped, at its real path.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let at = std::env::temp_dir().join(format!(
            "kdlith-engine-fs-{}-{}",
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

/// The source set of a project rooted at `root`, read natively.
fn sources(root: &Path) -> Sources {
    let inputs = SourceInputs {
        host: Arc::new(StdHost),
        root: Some(root),
        registered: &[],
        manifest: None,
        overlay: None,
        overrides: &[],
        store: None,
        lock: None,
    };
    match Sources::admit(&inputs, "data-document") {
        Ok((sources, _)) => sources,
        Err(records) => panic!("{records:?}"),
    }
}

fn patterns(allow_empty: bool) -> LocationsDecl {
    LocationsDecl {
        patterns: Patterns {
            star: true,
            doublestar: true,
            braces: true,
        },
        allow_empty,
        site: Site::new(0, ByteSpan::new(0, 0)),
    }
}

/// The codes `expression`, written in `entry.kdl` at the root, resolves
/// to, or the code it fails with.
fn resolve(sources: &Sources, expression: &str, allow_empty: bool) -> Result<Vec<String>, String> {
    let place = Place {
        home: Home::Local(sources.root.clone()),
        relative: "entry.kdl".to_owned(),
        file: None,
    };
    let importer = Importer {
        place: &place,
        shown: "entry.kdl",
    };
    let rule = patterns(allow_empty);
    sources
        .resolve(expression, Some(importer), Some(&rule), "data-document")
        .map(|targets| targets.into_iter().map(|target| target.shown).collect())
        .map_err(|record| record.code)
}

#[test]
fn a_pattern_through_a_link_out_of_the_source_walks_it_as_main_did() {
    let scratch = Scratch::new();
    let root = scratch.0.join("project");
    write(&root.join("entry.kdl"), "");
    write(&root.join("lib/in.kdl"), "");
    write(&scratch.0.join("outside/a.kdl"), "");
    std::fs::create_dir_all(scratch.0.join("empty")).unwrap();
    symlink("../outside", root.join("out")).unwrap();
    symlink("../empty", root.join("bare")).unwrap();
    symlink("lib", root.join("inlink")).unwrap();
    let sources = sources(&root);
    // A literal directory on the way that leaves the source is walked
    // where it leads, as main walked it: a match there is the escape,
    // and no match is no match.
    for allow_empty in [false, true] {
        assert_eq!(
            resolve(&sources, "out/*.kdl", allow_empty),
            Err("KDLITH-LOC002".to_owned())
        );
        assert_eq!(
            resolve(&sources, "out/*.png", allow_empty),
            if allow_empty {
                Ok(Vec::new())
            } else {
                Err("KDLITH-LOC001".to_owned())
            }
        );
    }
    assert_eq!(
        resolve(&sources, "bare/*.kdl", false),
        Err("KDLITH-LOC001".to_owned())
    );
    assert_eq!(resolve(&sources, "bare/*.kdl", true), Ok(Vec::new()));
    // A link inside the source is walked.
    assert_eq!(
        resolve(&sources, "inlink/*.kdl", false),
        Ok(vec!["inlink/in.kdl".to_owned()])
    );
}

#[test]
fn an_unconfined_pattern_follows_a_directory_link_out() {
    let scratch = Scratch::new();
    let root = scratch.0.join("project");
    write(&root.join("defs/entry.kdl"), "");
    write(&scratch.0.join("shared/a.kdl"), "");
    write(&scratch.0.join("shared/b.txt"), "");
    symlink("../../shared", root.join("defs/vendor")).unwrap();
    let sources = sources(&root);
    let located = StdHost.locate(&root.join("defs/entry.kdl")).unwrap();
    let place = sources.entry_place(&located, "defs/entry.kdl", false);
    assert!(matches!(place.home, Home::Unconfined(_)));
    let importer = Importer {
        place: &place,
        shown: "defs/entry.kdl",
    };
    let rule = patterns(false);
    let targets = sources
        .resolve("vendor/*.kdl", Some(importer), Some(&rule), "meta-schema")
        .map_err(|record| record.code)
        .unwrap();
    let shown: Vec<&str> = targets.iter().map(|target| target.shown.as_str()).collect();
    assert_eq!(shown, ["defs/vendor/a.kdl"]);
    assert_eq!(targets[0].resolved, scratch.0.join("shared/a.kdl"));
}

#[test]
fn a_doublestar_does_not_walk_a_directory_whose_name_is_not_utf8() {
    let scratch = Scratch::new();
    let root = scratch.0.clone();
    write(&root.join("entry.kdl"), "");
    write(&root.join("lib/a.kdl"), "");
    let odd = root.join("lib").join(OsStr::from_bytes(b"d\xff"));
    write(&odd.join("x.png"), "");
    let sources = sources(&root);
    assert_eq!(
        resolve(&sources, "lib/**/*.kdl", false),
        Ok(vec!["lib/a.kdl".to_owned()])
    );
}

#[test]
fn a_walked_name_with_a_backslash_resolves() {
    let scratch = Scratch::new();
    let root = scratch.0.clone();
    write(&root.join("entry.kdl"), "");
    write(&root.join("lib/a\\b.kdl"), "x");
    let sources = sources(&root);
    assert_eq!(
        resolve(&sources, "lib/*.kdl", false),
        Ok(vec!["lib/a\\b.kdl".to_owned()])
    );
}

#[test]
fn an_entry_is_read_by_the_path_it_was_located_at() {
    let scratch = Scratch::new();
    let root = scratch.0.join("project");
    write(&root.join("keep.kdl"), "");
    // A directory that is not UTF-8, and a file name with a backslash.
    let dir = root.join(OsStr::from_bytes(b"d\xff"));
    let file = dir.join("a\\b.kdl");
    write(&file, "entry text");
    let sources = sources(&root);
    let located = StdHost.locate(&file).unwrap();
    for confined in [true, false] {
        let place = sources.entry_place(&located, "shown.kdl", confined);
        assert_eq!(place.file.as_deref(), Some(located.as_path()));
        let opened = sources.opened(&place).unwrap();
        assert!(matches!(&opened, Opened::Host(_, path) if *path == located));
        let text = read_opened(&opened, "shown.kdl", "document size", "data-document");
        assert_eq!(text.as_deref().ok(), Some("entry text"));
    }
    let text = read_host_text(&StdHost, &file, "shown", "document size", "data-document");
    assert_eq!(text.as_deref().ok(), Some("entry text"));
}

#[test]
fn a_digest_counts_every_entry() {
    let scratch = Scratch::new();
    let root = scratch.0.clone();
    write(&root.join("a.kdl"), "a");
    write(&root.join("sub/b.kdl"), "b");
    let tree = StdFs::new(&root);
    let whole = digest_tree(&tree, &NormPath::root()).unwrap();
    let expected = files_digest([("a.kdl", "a"), ("sub/b.kdl", "b")]).unwrap();
    assert_eq!(whole, expected);
    // The same tree held in memory digests alike, through its host.
    let mut mem = MemFs::new();
    mem.insert("/m/a.kdl", b"a");
    mem.insert("/m/sub/b.kdl", b"b");
    assert_eq!(tree_digest_with(&mem, Path::new("/m")).unwrap(), expected);

    // A name that is not UTF-8 fails the digest, in main's words.
    let bad = root.join("sub").join(OsStr::from_bytes(b"c\xff.kdl"));
    std::fs::write(&bad, "c").unwrap();
    let error = digest_tree(&tree, &NormPath::root()).unwrap_err();
    assert_eq!(error, format!("the path {} is not UTF-8", bad.display()));
    std::fs::remove_file(&bad).unwrap();

    // A backslash is no canonical line, in main's words.
    write(&root.join("sub/c\\d.kdl"), "c");
    let error = digest_tree(&tree, &NormPath::root()).unwrap_err();
    assert_eq!(
        error,
        format!("the path {:?} has no canonical line", "sub/c\\d.kdl")
    );
}

#[test]
fn a_digest_refuses_a_listing_it_cannot_read() {
    let scratch = Scratch::new();
    let tree = StdFs::new(&scratch.0);
    let error = digest_tree(&tree, &NormPath::parse("missing").unwrap()).unwrap_err();
    assert!(error.contains("os error"), "{error}");
}

/// The anchored place under a link is where a file entry through the
/// same link is: `alias/x.kdl` with `alias -> a/b` stands in `a/b`, so
/// `../y.kdl` from it is `a/y.kdl`, not `y.kdl` at the root.
#[cfg(unix)]
#[test]
fn an_anchored_home_through_a_link_takes_the_place_of_the_directory_it_names() {
    let scratch = Scratch::new();
    let root = scratch.0.clone();
    std::fs::create_dir_all(root.join("a/b")).unwrap();
    std::os::unix::fs::symlink("a/b", root.join("alias")).unwrap();
    let inputs = SourceInputs {
        host: Arc::new(StdHost),
        root: Some(&root),
        registered: &[],
        manifest: None,
        overlay: None,
        overrides: &[],
        store: None,
        lock: None,
    };
    let sources = match Sources::admit(&inputs, "data-document") {
        Ok((sources, _)) => sources,
        Err(records) => panic!("{records:?}"),
    };
    let home = crate::SourceHome::LocalAt {
        dir: NormPath::parse("alias").unwrap(),
    };
    let (place, identity) = sources
        .anchor(&home, "alias/x.kdl", "data-document")
        .unwrap();
    assert_eq!(place.relative, "a/b/x.kdl");
    assert_eq!(identity, root.join("a/b/x.kdl"));
    // The file entry through the same link is placed alike.
    let entry = sources.entry_place(&root.join("a/b/x.kdl"), "alias/x.kdl", true);
    assert_eq!(entry.relative, place.relative);
}

/// The codes `locate_use` refuses `path` with, under a project at `root`
/// with source `probe` registered at `root/probe`.
fn use_refusal(root: &Path, path: &str) -> Vec<String> {
    let options = crate::ReadOptions::new()
        .with_root(root)
        .with_source("probe", crate::SourceTree::dir(root.join("probe")));
    let request = crate::uses::UseRequest::new("probe", path, "0");
    match crate::uses::locate_use(&options, &request) {
        Ok(entry) => panic!("{path} located at {}", entry.shown()),
        Err(records) => records.into_iter().map(|record| record.code).collect(),
    }
}

/// The entry a module-path `path` locates through the workspace
/// directory `dir`.
fn workspace_entry(dir: &Path, path: &str) -> Result<crate::uses::UseEntry, Vec<String>> {
    let options = crate::ReadOptions::new()
        .with_root(dir)
        .with_workspace_dirs(vec![dir.to_owned()]);
    let request = crate::uses::UseRequest::new("probe", path, "0");
    crate::uses::locate_use(&options, &request)
        .map_err(|records| records.into_iter().map(|record| record.code).collect())
}

#[test]
fn a_workspace_use_roots_at_the_directory_its_path_names() {
    let scratch = Scratch::new();
    let root = &scratch.0;
    let doc = "schema probe version=\"0\"\n";
    write(&root.join("probe/schema/probe.kdl"), doc);
    write(&root.join("probe/probe.kdl"), "not a schema {\n");
    write(&root.join("probe/a/b/c.kdl"), doc);
    write(&root.join("probe/x.kdl"), doc);
    let probe = workspace_entry(root, "github.com/example/probe/schema/probe.kdl").unwrap();
    assert_eq!(probe.relative, "probe.kdl");
    // The same tree and digest as a source registered at the schema
    // directory.
    let options = crate::ReadOptions::new()
        .with_root(root)
        .with_source("probe", crate::SourceTree::dir(root.join("probe/schema")));
    let request = crate::uses::UseRequest::new("probe", "$probe/probe.kdl", "0");
    let source = crate::uses::locate_use(&options, &request).unwrap();
    assert_eq!(probe.digest(), source.digest());
    assert!(probe.digest().is_ok());
    let deep = workspace_entry(root, "github.com/example/probe/a/b/c.kdl").unwrap();
    assert_eq!(deep.relative, "c.kdl");
    let top = workspace_entry(root, "github.com/example/probe/x.kdl").unwrap();
    assert_eq!(top.relative, "x.kdl");
    // A path is normalised first: the detour reads the same entry.
    let detour =
        workspace_entry(root, "github.com/example/probe/tools/../schema/probe.kdl").unwrap();
    assert_eq!(detour.shown(), probe.shown());
    assert_eq!(detour.digest(), probe.digest());
    // Climbing above the repository is a location fault.
    assert_eq!(
        workspace_entry(root, "github.com/example/probe/schema/../../x.kdl").unwrap_err(),
        ["KDLITH-LOC002"]
    );
}

#[test]
fn a_workspace_source_path_that_is_a_link_out_of_the_checkout_leaves_it() {
    let scratch = Scratch::new();
    let root = &scratch.0;
    write(
        &root.join("elsewhere/probe.kdl"),
        "schema probe version=\"0\"\n",
    );
    std::fs::create_dir_all(root.join("probe")).unwrap();
    symlink(root.join("elsewhere"), root.join("probe/schema")).unwrap();
    assert_eq!(
        workspace_entry(root, "github.com/example/probe/schema/probe.kdl").unwrap_err(),
        ["KDLITH-LOC002"]
    );
    // Also when the link's target lacks the file: refused, not skipped
    // to the next workspace directory.
    assert_eq!(
        workspace_entry(root, "github.com/example/probe/schema/absent.kdl").unwrap_err(),
        ["KDLITH-LOC002"]
    );
}

#[test]
fn a_use_through_a_link_out_of_its_source_leaves_it() {
    let scratch = Scratch::new();
    let root = &scratch.0;
    write(&root.join("outside.kdl"), "schema outside version=\"0\"\n");
    std::fs::create_dir_all(root.join("probe")).unwrap();
    symlink(root.join("outside.kdl"), root.join("probe/probe.kdl")).unwrap();
    // The same refusal by a `$name/` use and by a module path whose
    // repository is the registered source: the location leaves $probe.
    for path in ["$probe/probe.kdl", "github.com/example/probe/probe.kdl"] {
        assert_eq!(use_refusal(root, path), ["KDLITH-LOC002"], "{path}");
    }
}

#[test]
fn a_used_tree_holding_a_link_has_no_digest_and_says_why() {
    let scratch = Scratch::new();
    let root = &scratch.0;
    write(
        &root.join("probe/probe.kdl"),
        "schema probe version=\"0\"\n",
    );
    write(&root.join("elsewhere.txt"), "x\n");
    symlink(root.join("elsewhere.txt"), root.join("probe/link.txt")).unwrap();
    let options = crate::ReadOptions::new()
        .with_root(root)
        .with_source("probe", crate::SourceTree::dir(root.join("probe")));
    let request = crate::uses::UseRequest::new("probe", "$probe/probe.kdl", "0");
    let entry = crate::uses::locate_use(&options, &request).unwrap();
    // Located without digesting: the digest is computed when asked, and
    // its failure is a reason, not an absent value.
    assert!(entry.digest().is_err(), "{:?}", entry.digest());
}

#[test]
fn a_registered_source_path_that_is_a_link_out_of_the_tree_leaves_it() {
    let scratch = Scratch::new();
    let root = &scratch.0;
    write(
        &root.join("elsewhere/probe.kdl"),
        "schema probe version=\"0\"\n",
    );
    std::fs::create_dir_all(root.join("probe")).unwrap();
    symlink(root.join("elsewhere"), root.join("probe/schema")).unwrap();
    // The link's target holds the file and lacks it alike.
    for file in ["probe.kdl", "absent.kdl"] {
        let path = format!("github.com/example/probe/schema/{file}");
        assert_eq!(use_refusal(root, &path), ["KDLITH-LOC002"], "{path}");
    }
}

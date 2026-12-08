//! The place an anchored in-memory document takes (`Sources::anchor`),
//! over an in-memory host so no file of the machine is read, and the
//! working directory a profile match path is made absolute from.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kdlith_runtime::{MemFs, NormPath};

use crate::SourceHome;
use crate::definition::match_path_in;
use crate::locations::{Home, Place, SourceTree, Sources};
use crate::sources::SourceInputs;

/// A project at `/proj` holding `map/` and `entry.kdl`, and an embedded
/// source `lib` holding `core/part.kdl`.
fn sources() -> Sources {
    let mut fs = MemFs::new();
    fs.insert("/proj/map/part.kdl", b"part beside");
    fs.insert("/proj/entry.kdl", b"part entry");
    let registered = [(
        "lib".to_owned(),
        SourceTree::embedded([("core/part.kdl", "part shared")]),
    )];
    let inputs = SourceInputs {
        host: Arc::new(fs),
        root: Some(Path::new("/proj")),
        registered: &registered,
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

fn dir(path: &str) -> NormPath {
    NormPath::parse(path).unwrap()
}

fn anchor(sources: &Sources, home: &SourceHome, shown: &str) -> Result<(Place, PathBuf), String> {
    sources
        .anchor(home, shown, "data-document")
        .map_err(|record| {
            format!(
                "{}: {}",
                record.code,
                record.message.as_deref().unwrap_or_default()
            )
        })
}

#[test]
fn a_local_home_places_the_document_in_its_directory() {
    let sources = sources();
    let home = SourceHome::LocalAt { dir: dir("map") };
    let (place, identity) = anchor(&sources, &home, "entry.kdl").unwrap();
    assert!(matches!(place.home, Home::Local(_)));
    assert_eq!(place.relative, "map/entry.kdl");
    assert!(place.file.is_none());
    // The file is not there; its identity is the directory's under the name.
    assert_eq!(identity, PathBuf::from("/proj/map/entry.kdl"));
}

#[test]
fn a_home_gives_the_identity_of_the_file_it_stands_for() {
    let sources = sources();
    let home = SourceHome::LocalAt { dir: dir("") };
    let (place, identity) = anchor(&sources, &home, "entry.kdl").unwrap();
    assert_eq!(place.relative, "entry.kdl");
    assert_eq!(identity, PathBuf::from("/proj/entry.kdl"));
}

#[test]
fn only_the_last_segment_of_the_shown_name_is_the_file_name() {
    let sources = sources();
    let home = SourceHome::LocalAt { dir: dir("map") };
    let named = |shown: &str| anchor(&sources, &home, shown).unwrap().0.relative;
    assert_eq!(named("sub/dir/x.kdl"), "map/x.kdl");
    assert_eq!(named("sub\\x.kdl"), "map/x.kdl");
    assert_eq!(named("-"), "map/-");
    assert_eq!(named(""), "map/<stdin>");
    assert_eq!(named(".."), "map/<stdin>");
}

#[test]
fn a_home_directory_the_source_lacks_is_loc012() {
    let sources = sources();
    let missing = SourceHome::LocalAt {
        dir: dir("nowhere"),
    };
    let failure = anchor(&sources, &missing, "entry.kdl").unwrap_err();
    assert!(failure.starts_with("KDLITH-LOC012: "), "{failure}");
    assert!(failure.contains("nowhere"), "{failure}");
    // A file is not a directory.
    let file = SourceHome::LocalAt {
        dir: dir("entry.kdl"),
    };
    let failure = anchor(&sources, &file, "x.kdl").unwrap_err();
    assert!(failure.starts_with("KDLITH-LOC012: "), "{failure}");
    assert!(failure.contains("not a directory"), "{failure}");
}

#[test]
fn a_named_home_is_a_directory_of_its_source() {
    let sources = sources();
    let home = SourceHome::Named {
        source: "lib".to_owned(),
        dir: dir("core"),
    };
    let (place, identity) = anchor(&sources, &home, "entry.kdl").unwrap();
    assert!(matches!(&place.home, Home::Named(name) if name == "lib"));
    assert_eq!(place.relative, "core/entry.kdl");
    assert!(identity.ends_with("core/entry.kdl"), "{identity:?}");

    let missing = SourceHome::Named {
        source: "lib".to_owned(),
        dir: dir("nope"),
    };
    let failure = anchor(&sources, &missing, "entry.kdl").unwrap_err();
    assert!(failure.starts_with("KDLITH-LOC012: "), "{failure}");
    assert!(failure.contains("$lib"), "{failure}");

    let unknown = SourceHome::Named {
        source: "gone".to_owned(),
        dir: dir(""),
    };
    let failure = anchor(&sources, &unknown, "entry.kdl").unwrap_err();
    assert!(failure.starts_with("KDLITH-LOC003: "), "{failure}");
}

#[test]
fn a_match_path_reads_relative_paths_from_the_base_it_is_given() {
    let base = Some(Path::new("/work"));
    assert_eq!(match_path_in("a/x.kdl", None, base), "a/x.kdl");
    assert_eq!(match_path_in("/work/a/x.kdl", None, base), "a/x.kdl");
    assert_eq!(
        match_path_in("/work/sub/x.kdl", Some(Path::new("sub")), base),
        "x.kdl"
    );
    // Outside the root, the normalized absolute path stays.
    assert_eq!(match_path_in("../x.kdl", None, base), "/x.kdl");
    // Without a base a relative path is compared as spelled.
    assert_eq!(match_path_in("a/./x.kdl", None, None), "a/x.kdl");
    assert_eq!(
        match_path_in("a/x.kdl", Some(Path::new(".")), None),
        "a/x.kdl"
    );
}

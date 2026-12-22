//! Locations and sources: every import path names a document in a
//! named tree of files and never leaves the tree it resolved against;
//! hosts add trees backed by a directory or by embedded files.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use kdlith_diagnostic::{ByteSpan, DiagnosticRecord};
use kdlith_model::Value;
use kdlith_runtime::{EntryKind, FsError, FsErrorKind, HostFs, NormPath, SourceFs};

use crate::data::SourceHome;
use crate::definition::{LocationsDecl, Patterns};
use crate::diag::{
    ASSET_MISMATCH, DOCUMENT_HOME_MISSING, LOCATION_NOT_ADMITTED, LOCATION_OUTSIDE_SOURCE,
    LOCATION_UNRESOLVED, SOURCE_UNKNOWN, SOURCE_UNREADABLE, Site, record,
};
use crate::digest::{bytes_digest, digest_tree};
use crate::sources::{Entry, Tree};
use crate::syntax::{ParsedDocument, SyntaxNode};
use crate::types::{AssetBase, AssetDecl, AssetKind};

/// Why a location naming no file in its source does not resolve.
const NO_SUCH_FILE: &str = "the source holds no such file";
const NOT_A_FILE: &str = "not a file";

/// The tree a named source holds: a directory on disk, or files held in
/// memory keyed by their normalized path relative to the source's root
/// (`profiles/core.kdl`), such as files embedded in a host binary.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SourceTree {
    Dir(PathBuf),
    Embedded(BTreeMap<String, String>),
}

impl SourceTree {
    /// A source backed by the directory `root`.
    pub fn dir(root: impl Into<PathBuf>) -> Self {
        SourceTree::Dir(root.into())
    }

    /// A source backed by `files`, each keyed by its normalized path
    /// relative to the source's root.
    pub fn embedded<I, K, V>(files: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        SourceTree::Embedded(
            files
                .into_iter()
                .map(|(key, text)| (key.into(), text.into()))
                .collect(),
        )
    }
}

/// The root of the local source one entry document belongs to: the
/// project root, or, for an entry outside it, the entry's own directory.
/// A meta-schema definition document's directory is held so too.
pub(crate) struct LocalRoot {
    /// The directory as the host backing located it.
    dir: PathBuf,
    tree: Arc<dyn SourceFs>,
    /// How a path under the root is shown: empty for the project root,
    /// so its documents show root-relative, else the entry's directory
    /// as the invocation spelled it.
    shown: PathBuf,
}

impl std::fmt::Debug for LocalRoot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LocalRoot({})", self.dir.display())
    }
}

impl LocalRoot {
    /// The project root at its located path.
    pub(crate) fn project(dir: PathBuf, tree: Arc<dyn SourceFs>) -> Self {
        Self {
            dir,
            tree,
            shown: PathBuf::new(),
        }
    }
}

/// The source a document was loaded from.
#[derive(Clone, Debug)]
pub(crate) enum Home {
    Local(Rc<LocalRoot>),
    /// A meta-schema definition document read from the local source: its
    /// relative locations follow its own directory unconfined.
    Unconfined(Rc<LocalRoot>),
    Named(String),
}

/// Where a document sits: its source and its normalized path under that
/// source's root. A document held in memory as an entry has none.
#[derive(Clone, Debug)]
pub(crate) struct Place {
    pub(crate) home: Home,
    pub(crate) relative: String,
    /// The host path a document the invocation names (an entry) or an
    /// unconfined definition document is read by, as the host located
    /// it: the path its identity names. `None` for a document read
    /// through its source's tree.
    pub(crate) file: Option<PathBuf>,
}

/// Where a placed document's bytes are read from.
pub(crate) enum Opened {
    /// The file `.1` of a source's tree.
    Tree(Arc<dyn SourceFs>, NormPath),
    /// The host file `.1`, read by its own path.
    Host(Arc<dyn HostFs>, PathBuf),
}

/// One document a location resolved to.
pub(crate) struct Target {
    /// The invocation's identity, as the source's backing gives it.
    pub(crate) resolved: PathBuf,
    pub(crate) shown: String,
    pub(crate) place: Place,
}

/// The source set a reading resolved its assets against, kept so a host
/// opens each asset through the same trees and confinement.
#[derive(Clone)]
pub(crate) struct AssetSet(pub(crate) Rc<Sources>);

impl std::fmt::Debug for AssetSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AssetSet({:016x})", self.0.fingerprint)
    }
}

/// One asset a location resolved to, shown as its source shows it.
pub(crate) struct AssetTarget {
    pub(crate) shown: String,
    /// The source's name; empty for the local source.
    pub(crate) source: String,
    pub(crate) digest: Option<String>,
}

/// Why an asset location names nothing usable.
enum Missing {
    NoSuchFile,
    Outside,
    Unreadable(String),
}

/// What an asset location names, in the tree that holds it; its bytes
/// are read only when a digest or a host's open asks for them.
enum AssetContent {
    File(Arc<dyn SourceFs>, NormPath),
    Dir(Arc<dyn SourceFs>, NormPath),
}

impl AssetContent {
    /// A file's bytes.
    fn bytes(tree: &dyn SourceFs, relative: &NormPath) -> Result<Vec<u8>, String> {
        tree.read(relative).map_err(|error| error.message)
    }

    /// The content digest: a file's bytes, or a directory's canonical
    /// tree digest, as a source is pinned by.
    fn digest(&self) -> Result<String, String> {
        match self {
            AssetContent::File(tree, relative) => {
                Ok(bytes_digest(&Self::bytes(tree.as_ref(), relative)?))
            }
            AssetContent::Dir(tree, relative) => digest_tree(tree.as_ref(), relative),
        }
    }
}

/// A file or directory under the root of `tree`; a link whose target
/// leaves the tree leaves the source.
fn tree_asset(tree: &Arc<dyn SourceFs>, relative: &str) -> Result<AssetContent, Missing> {
    let path = norm(relative).map_err(Missing::Unreadable)?;
    match tree.kind(&path) {
        Ok(EntryKind::Dir) => Ok(AssetContent::Dir(tree.clone(), path)),
        Ok(EntryKind::File) => Ok(AssetContent::File(tree.clone(), path)),
        Ok(_) => Err(Missing::Unreadable(
            "neither a file nor a directory".to_owned(),
        )),
        Err(error) => Err(match error.kind {
            FsErrorKind::NotFound => Missing::NoSuchFile,
            FsErrorKind::Outside => Missing::Outside,
            _ => Missing::Unreadable(error.message),
        }),
    }
}

/// Whether a file name ends in `.EXTENSION` after a non-empty stem.
fn has_extension(name: &str, extension: &str) -> bool {
    name.strip_suffix(extension)
        .and_then(|stem| stem.strip_suffix('.'))
        .is_some_and(|stem| !stem.is_empty())
}

/// The sources one reading resolves locations against, each validated
/// before any document is read (see `crate::sources`).
pub(crate) struct Sources {
    /// How the reading locates and opens the host's paths.
    pub(crate) host: Arc<dyn HostFs>,
    /// The project root, located: the local source's root.
    pub(crate) root: Rc<LocalRoot>,
    pub(crate) named: BTreeMap<String, Entry>,
    /// Identifies the trees: the root's and each directory's canonical
    /// path, each embedded file's key and text, each origin's store path.
    pub(crate) fingerprint: u64,
    /// The named sources a location of the reading entered.
    pub(crate) used: RefCell<BTreeSet<String>>,
    /// The identity of each anchored in-memory document, by the source
    /// it is anchored in (`None` for the local source) and its
    /// relative path: the file it stands for exists in the reading
    /// whether the source holds one there or not.
    pub(crate) anchored: RefCell<BTreeMap<(Option<String>, String), PathBuf>>,
}

impl Sources {
    /// The fingerprint of the trees this source set resolves against.
    pub(crate) fn fingerprint(&self) -> u64 {
        self.fingerprint
    }

    /// The place of an entry document the host located at `located`:
    /// under the project root, the local source; otherwise an ad hoc
    /// local source rooted at its own directory. A meta-schema
    /// definition's entries resolve their relative locations unconfined.
    pub(crate) fn entry_place(&self, located: &Path, shown: &str, confined: bool) -> Place {
        let file = located.file_name().map_or_else(String::new, portable);
        if confined && let Ok(relative) = located.strip_prefix(&self.root.dir) {
            return Place {
                home: Home::Local(self.root.clone()),
                relative: portable(relative.as_os_str()),
                file: Some(located.to_owned()),
            };
        }
        let dir = located.parent().unwrap_or(Path::new("")).to_owned();
        let shown = Path::new(shown)
            .parent()
            .unwrap_or(Path::new(""))
            .to_owned();
        let root = Rc::new(LocalRoot {
            tree: self.host.tree(&dir),
            dir,
            shown,
        });
        Place {
            home: if confined {
                Home::Local(root)
            } else {
                Home::Unconfined(root)
            },
            relative: file,
            file: Some(located.to_owned()),
        }
    }

    /// The place an in-memory document shown as `shown` takes when it is
    /// anchored at `home`, and the identity of the file it stands for: a
    /// file of that name in the home directory, whether the source holds
    /// one there or not. The directory must be one the source holds
    /// (`KDLITH-LOC012`), a named source one the reading registers
    /// (`KDLITH-LOC003`). Its identity is the tree's for the file where
    /// one exists, so an import of that file is the document itself (a
    /// cycle, a repeat); else the directory's identity under the name.
    pub(crate) fn anchor(
        &self,
        home: &SourceHome,
        shown: &str,
        origin: &str,
    ) -> Result<(Place, PathBuf), Box<DiagnosticRecord>> {
        let (home, dir, source) = match home {
            SourceHome::LocalAt { dir } => (
                Home::Local(self.root.clone()),
                dir,
                "the local source".to_owned(),
            ),
            SourceHome::Named { source, dir } => (
                self.named_home(&format!("${source}/{dir}"), source, origin)?,
                dir,
                format!("${source}"),
            ),
        };
        let spelled = if dir.is_root() { "." } else { dir.as_str() };
        let refused = |reason: &str| {
            Box::new(
                record(
                    DOCUMENT_HOME_MISSING,
                    &[shown, spelled, &source, reason],
                    origin,
                )
                .with_source(shown),
            )
        };
        let tree = self
            .tree(&home)
            .ok_or_else(|| refused("the source is not located"))?;
        match tree.kind(dir) {
            Ok(EntryKind::Dir) => {}
            Ok(_) => return Err(refused("it is not a directory")),
            Err(error) => {
                return Err(refused(match error.kind {
                    FsErrorKind::NotFound => "it holds no such directory",
                    FsErrorKind::Outside => "it leaves the source",
                    _ => &error.message,
                }));
            }
        }
        let name = anchored_name(shown);
        // Where the directory really is under the local root, as a file
        // entry's place is: a link on the way leads to the directory it
        // names, so `../` from the document means that directory's
        // parent. Elsewhere (a named source, a tree that gives no
        // path under the root) the spelling is the place.
        let canonical = match &home {
            Home::Local(root) => tree
                .identity(dir)
                .ok()
                .and_then(|id| {
                    id.strip_prefix(&root.dir)
                        .ok()
                        .map(|under| portable(under.as_os_str()))
                })
                .and_then(|under| NormPath::parse(&under).ok()),
            _ => None,
        };
        let relative = canonical
            .as_ref()
            .unwrap_or(dir)
            .child(&name)
            .map_err(|error| refused(&error.to_string()))?;
        let identity = match tree.identity(&relative) {
            Ok(identity) => identity,
            Err(_) => tree
                .identity(dir)
                .map(|dir| dir.join(&name))
                .map_err(|error| refused(&error.message))?,
        };
        let key = match &home {
            Home::Named(name) => Some(name.clone()),
            _ => None,
        };
        self.anchored
            .borrow_mut()
            .insert((key, relative.as_str().to_owned()), identity.clone());
        let place = Place {
            home,
            relative: relative.as_str().to_owned(),
            file: None,
        };
        Ok((place, identity))
    }

    /// Where the document at `place` is read from: the host file an
    /// entry or an unconfined document was located at, else the file
    /// of its source's tree.
    pub(crate) fn opened(&self, place: &Place) -> Result<Opened, String> {
        if let Some(file) = &place.file {
            return Ok(Opened::Host(self.host.clone(), file.clone()));
        }
        let tree = self
            .tree(&place.home)
            .ok_or_else(|| "the document belongs to no source".to_owned())?;
        Ok(Opened::Tree(tree, norm(&place.relative)?))
    }

    /// The tree a document of `home` is read from; `None` for a named
    /// source the set does not hold or has not located.
    pub(crate) fn tree(&self, home: &Home) -> Option<Arc<dyn SourceFs>> {
        match home {
            Home::Local(root) | Home::Unconfined(root) => Some(root.tree.clone()),
            Home::Named(name) => self.view(name),
        }
    }

    /// Resolve the location `expression`, written in the document
    /// `importer` names (`None` for a document held in memory), under the
    /// locations rule `rule`.
    pub(crate) fn resolve(
        &self,
        expression: &str,
        importer: Option<Importer<'_>>,
        rule: Option<&LocationsDecl>,
        origin: &str,
    ) -> Result<Vec<Target>, Box<DiagnosticRecord>> {
        let parsed = parse(expression, rule).map_err(|error| error.record(expression, origin))?;
        let (home, start, rest) = match &parsed.base {
            Base::Named(name) => (
                self.named_home(expression, name, origin)?,
                String::new(),
                parsed.path.as_str(),
            ),
            Base::Root | Base::Relative => {
                let Some(importer) = importer else {
                    return Err(unresolved(
                        expression,
                        "a document held in memory belongs to no source; name one with $name/",
                        origin,
                    ));
                };
                let place = importer.place;
                if let Home::Unconfined(root) = &place.home {
                    return self.unconfined(expression, &parsed, (root, importer), rule, origin);
                }
                let start = match parsed.base {
                    Base::Root => String::new(),
                    _ => parent(&place.relative).to_owned(),
                };
                (place.home.clone(), start, parsed.path.as_str())
            }
        };
        let outside = || {
            Box::new(record(
                LOCATION_OUTSIDE_SOURCE,
                &[expression, &home_name(&home)],
                origin,
            ))
        };
        if parsed.patterns {
            let pattern = join_pattern(&start, rest).ok_or_else(outside)?;
            return self.expand(expression, &home, &pattern, rule, origin);
        }
        let relative = normalize(&join(&start, rest)).ok_or_else(outside)?;
        if relative.is_empty() {
            return Err(unresolved(
                expression,
                "it names the source's root, not a document",
                origin,
            ));
        }
        self.locate(expression, &home, relative, origin)
            .map(|target| vec![target])
    }

    /// The home of `$name/`: an unregistered name is `KDLITH-LOC003`,
    /// and an origin the store does not hold, or holds under another
    /// digest than its pin, fails as it is entered.
    fn named_home(
        &self,
        expression: &str,
        name: &str,
        origin: &str,
    ) -> Result<Home, Box<DiagnosticRecord>> {
        if self.holds(name) {
            self.enter(name, origin)?;
            return Ok(Home::Named(name.to_owned()));
        }
        let known: Vec<&str> = self.named.keys().map(String::as_str).collect();
        let reason = if known.is_empty() {
            "the reading has no named sources".to_owned()
        } else {
            format!("the reading's sources are {}", known.join(", "))
        };
        Err(Box::new(record(
            SOURCE_UNKNOWN,
            &[expression, name, &reason],
            origin,
        )))
    }

    /// The one document `relative` names under `home`'s root.
    fn locate(
        &self,
        expression: &str,
        home: &Home,
        relative: String,
        origin: &str,
    ) -> Result<Target, Box<DiagnosticRecord>> {
        let shown = shown(home, &relative);
        let outside = || {
            Box::new(record(
                LOCATION_OUTSIDE_SOURCE,
                &[expression, &home_name(home)],
                origin,
            ))
        };
        let tree = match home {
            Home::Unconfined(_) => return Err(outside()),
            _ => self
                .tree(home)
                .ok_or_else(|| unresolved(expression, "the source is not registered", origin))?,
        };
        let path = norm(&relative).map_err(|reason| unresolved(&shown, &reason, origin))?;
        // A missing file reads alike whatever backs the source, and a
        // link inside the source whose target lies outside it leaves the
        // source as surely as a `..` does.
        let failed = |error: FsError| match error.kind {
            FsErrorKind::NotFound => unresolved(&shown, &no_such_file(home), origin),
            FsErrorKind::Outside => outside(),
            _ => unresolved(&shown, &error.message, origin),
        };
        // An anchored in-memory document is there, whatever the source
        // holds at its place.
        let key = match home {
            Home::Named(name) => Some(name.clone()),
            _ => None,
        };
        let held = self
            .anchored
            .borrow()
            .get(&(key, relative.clone()))
            .cloned();
        let resolved = match (tree.kind(&path), held) {
            (Ok(EntryKind::File), _) => tree.identity(&path).map_err(failed)?,
            (Ok(_), None) => return Err(unresolved(&shown, NOT_A_FILE, origin)),
            (Ok(_), Some(identity)) => identity,
            (Err(error), None) => return Err(failed(error)),
            (Err(_), Some(identity)) => identity,
        };
        Ok(Target {
            resolved,
            shown,
            place: Place {
                home: home.clone(),
                relative,
                file: None,
            },
        })
    }

    /// The documents `pattern`, normalized under `home`'s root, matches:
    /// a walk of a directory-backed source or the keys of an embedded
    /// one, in portable-path-byte order. Zero matches do not resolve
    /// unless the rule allows an empty match.
    fn expand(
        &self,
        expression: &str,
        home: &Home,
        pattern: &[Segment],
        rule: Option<&LocationsDecl>,
        origin: &str,
    ) -> Result<Vec<Target>, Box<DiagnosticRecord>> {
        let candidates = self.candidates(home, pattern, origin)?;
        if candidates.is_empty() && !rule.is_some_and(|rule| rule.allow_empty) {
            return Err(unresolved(
                expression,
                "the pattern matches no document, and the locations rule allows no empty match",
                origin,
            ));
        }
        candidates
            .into_iter()
            .map(|relative| self.locate(expression, home, relative, origin))
            .collect()
    }

    /// The files under `home`'s root `pattern` matches, in
    /// portable-path-byte order.
    fn candidates(
        &self,
        home: &Home,
        pattern: &[Segment],
        origin: &str,
    ) -> Result<Vec<String>, Box<DiagnosticRecord>> {
        Ok(match home {
            Home::Unconfined(_) => Vec::new(),
            _ => match self.tree(home) {
                Some(tree) => walk_matches(self.host.as_ref(), tree.as_ref(), pattern, origin)?,
                None => Vec::new(),
            },
        })
    }

    /// Resolve the asset location `expression`, written in the document
    /// at `place` (`None` for a document held in memory), as the asset
    /// type `ty` declares: located as an import location is, except that
    /// a relative spelling starts at the source's root under `base
    /// source`, and a pattern is admitted only where the type enables it
    /// and the value is one item of a list. Each asset is checked for
    /// existence, kind, and extension, and read only for its digest.
    pub(crate) fn resolve_asset(
        &self,
        expression: &str,
        place: Option<&Place>,
        (ty, decl): (&str, &AssetDecl),
        listed: bool,
        origin: &str,
    ) -> Result<Vec<AssetTarget>, Box<DiagnosticRecord>> {
        let rule = decl.patterns.then(|| LocationsDecl {
            patterns: Patterns {
                star: true,
                doublestar: true,
                braces: true,
            },
            allow_empty: false,
            site: Site::new(0, ByteSpan::new(0, 0)),
        });
        let parsed =
            parse(expression, rule.as_ref()).map_err(|error| error.record(expression, origin))?;
        if parsed.patterns && !listed {
            let reason = NotAdmitted("a pattern expands only as one item of a list".to_owned());
            return Err(reason.record(expression, origin));
        }
        let (home, start) = match &parsed.base {
            Base::Named(name) => (self.named_home(expression, name, origin)?, String::new()),
            Base::Root | Base::Relative => {
                let Some(place) = place else {
                    return Err(unresolved(
                        expression,
                        "a document held in memory belongs to no source; name one with $name/",
                        origin,
                    ));
                };
                let start = match (&parsed.base, decl.base) {
                    (Base::Relative, AssetBase::Document) => parent(&place.relative).to_owned(),
                    _ => String::new(),
                };
                (place.home.clone(), start)
            }
        };
        let outside = || {
            Box::new(record(
                LOCATION_OUTSIDE_SOURCE,
                &[expression, &home_name(&home)],
                origin,
            ))
        };
        if let Home::Unconfined(_) = home {
            return Err(outside());
        }
        let relatives = if parsed.patterns {
            let pattern = join_pattern(&start, &parsed.path).ok_or_else(outside)?;
            let found = self.candidates(&home, &pattern, origin)?;
            if found.is_empty() {
                return Err(unresolved(
                    expression,
                    "the pattern matches no file",
                    origin,
                ));
            }
            found
        } else {
            let relative = normalize(&join(&start, &parsed.path)).ok_or_else(outside)?;
            if relative.is_empty() {
                return Err(unresolved(
                    expression,
                    "it names the source's root, not an asset",
                    origin,
                ));
            }
            vec![relative]
        };
        relatives
            .into_iter()
            .map(|relative| self.asset(expression, &home, relative, (ty, decl), origin))
            .collect()
    }

    /// The asset `relative` names under `home`'s root, checked against
    /// its type.
    fn asset(
        &self,
        expression: &str,
        home: &Home,
        relative: String,
        (ty, decl): (&str, &AssetDecl),
        origin: &str,
    ) -> Result<AssetTarget, Box<DiagnosticRecord>> {
        let shown = shown(home, &relative);
        let content = self
            .content(home, &relative)
            .map_err(|missing| match missing {
                Missing::NoSuchFile => unresolved(&shown, &no_such_file(home), origin),
                Missing::Unreadable(reason) => unresolved(&shown, &reason, origin),
                Missing::Outside => Box::new(record(
                    LOCATION_OUTSIDE_SOURCE,
                    &[expression, &home_name(home)],
                    origin,
                )),
            })?;
        let mismatch =
            |reason: &str| Box::new(record(ASSET_MISMATCH, &[&shown, ty, reason], origin));
        match (decl.kind, &content) {
            (AssetKind::File, AssetContent::Dir(..)) => {
                return Err(mismatch("it is a directory; the type admits a file"));
            }
            (AssetKind::Dir, AssetContent::File(..)) => {
                return Err(mismatch("it is a file; the type admits a directory"));
            }
            _ => {}
        }
        let name = relative.rsplit('/').next().unwrap_or_default();
        if !decl.extensions.is_empty()
            && !decl
                .extensions
                .iter()
                .any(|extension| has_extension(name, extension))
        {
            let admitted: Vec<String> = decl.extensions.iter().map(|e| format!(".{e}")).collect();
            let reason = format!("its name does not end in {}", admitted.join(" or "));
            return Err(mismatch(&reason));
        }
        let digest = if decl.digest {
            let digest = content
                .digest()
                .map_err(|reason| unresolved(&shown, &reason, origin))?;
            Some(digest)
        } else {
            None
        };
        let source = match home {
            Home::Named(name) => name.clone(),
            _ => String::new(),
        };
        Ok(AssetTarget {
            shown,
            source,
            digest,
        })
    }

    /// What `relative` names under `home`'s root.
    fn content(&self, home: &Home, relative: &str) -> Result<AssetContent, Missing> {
        match home {
            Home::Unconfined(_) => Err(Missing::Outside),
            _ => match self.tree(home) {
                Some(tree) => tree_asset(&tree, relative),
                None => Err(Missing::NoSuchFile),
            },
        }
    }

    /// The bytes of the file asset a reading resolved, located again
    /// from its source and shown location under this source set, so a
    /// host reading it stays inside the same confinement.
    pub(crate) fn open_asset(&self, source: &str, location: &str) -> Result<Vec<u8>, String> {
        let (home, relative) = if source.is_empty() {
            (Home::Local(self.root.clone()), location)
        } else {
            if !self.holds(source) {
                return Err(format!("the reading has no source ${source}"));
            }
            self.enter(source, "data-document")
                .map_err(|failure| failure.message.unwrap_or_default())?;
            let prefix = format!("${source}/");
            let relative = location
                .strip_prefix(&prefix)
                .ok_or_else(|| format!("{location} is not a location in ${source}"))?;
            (Home::Named(source.to_owned()), relative)
        };
        if relative.is_empty() || normalize(relative).as_deref() != Some(relative) {
            return Err(format!("{location} is not a normalized location"));
        }
        match self.content(&home, relative) {
            Ok(AssetContent::File(tree, path)) => AssetContent::bytes(tree.as_ref(), &path),
            Ok(AssetContent::Dir(..)) => Err(format!("{location} is a directory, not a file")),
            Err(Missing::NoSuchFile) => Err(format!("{location}: {NO_SUCH_FILE}")),
            Err(Missing::Outside) => Err(format!("{location} resolves outside its source")),
            Err(Missing::Unreadable(reason)) => Err(format!("{location}: {reason}")),
        }
    }

    /// A relative or root location written in an unconfined definition
    /// document: resolved from its own directory, or from the project
    /// root, and shown relative to the importer as shown, or to the root.
    fn unconfined(
        &self,
        expression: &str,
        parsed: &Parsed,
        (own, importer): (&Rc<LocalRoot>, Importer<'_>),
        rule: Option<&LocationsDecl>,
        origin: &str,
    ) -> Result<Vec<Target>, Box<DiagnosticRecord>> {
        let (from, shown_dir) = match parsed.base {
            Base::Root => (&self.root, PathBuf::new()),
            _ => (
                own,
                Path::new(importer.shown)
                    .parent()
                    .unwrap_or(Path::new(""))
                    .to_owned(),
            ),
        };
        let relatives: Vec<String> = if parsed.patterns {
            let pattern = parse_segments(&parsed.path);
            let found = walk_matches(self.host.as_ref(), from.tree.as_ref(), &pattern, origin)?;
            if found.is_empty() && !rule.is_some_and(|rule| rule.allow_empty) {
                return Err(unresolved(
                    expression,
                    "the pattern matches no document, and the locations rule allows no empty match",
                    origin,
                ));
            }
            found
        } else {
            vec![parsed.path.clone()]
        };
        let mut targets = Vec::with_capacity(relatives.len());
        for relative in relatives {
            let shown = shown_dir.join(&relative).display().to_string();
            let failed = |error: FsError| unresolved(&shown, &error.message, origin);
            // An unconfined document is a host file, read by the path the
            // host located it at, as its identity names it.
            let located = self
                .host
                .locate(&from.dir.join(&relative))
                .map_err(failed)?;
            if self.host.file_kind(&located).map_err(failed)? != EntryKind::File {
                return Err(unresolved(&shown, "not a file", origin));
            }
            let dir = located.parent().unwrap_or(Path::new("")).to_owned();
            let name = located.file_name().map_or_else(String::new, portable);
            targets.push(Target {
                resolved: located.clone(),
                shown,
                place: Place {
                    home: Home::Unconfined(Rc::new(LocalRoot {
                        tree: self.host.tree(&dir),
                        dir,
                        shown: PathBuf::new(),
                    })),
                    relative: name,
                    file: Some(located),
                },
            });
        }
        Ok(targets)
    }
}

/// The document a location is written in.
#[derive(Clone, Copy)]
pub(crate) struct Importer<'i> {
    pub(crate) place: &'i Place,
    /// Its path as the reading shows it.
    pub(crate) shown: &'i str,
}

/// How a location starts.
enum Base {
    /// Relative to the importing document's directory.
    Relative,
    /// From the importing document's source root (a leading `/`).
    Root,
    /// From the root of the named source (`$name/`).
    Named(String),
}

/// A location parsed and checked against its rule.
struct Parsed {
    base: Base,
    /// The path after its base, as written.
    path: String,
    /// Whether the path uses pattern syntax the rule admits.
    patterns: bool,
}

/// Why a location's syntax is not admitted (`KDLITH-LOC004`).
#[derive(Debug)]
pub(crate) struct NotAdmitted(String);

impl NotAdmitted {
    fn record(&self, expression: &str, origin: &str) -> Box<DiagnosticRecord> {
        Box::new(record(
            LOCATION_NOT_ADMITTED,
            &[expression, &self.0],
            origin,
        ))
    }

    /// The `KDLITH-LOC004` record of an import written at `site`.
    pub(crate) fn values<'a>(&'a self, expression: &'a str) -> [&'a str; 2] {
        [expression, &self.0]
    }
}

/// Check a location's syntax under `rule` without resolving it: the
/// compile-time check of a schema's own imports.
pub(crate) fn check(expression: &str, rule: Option<&LocationsDecl>) -> Result<(), NotAdmitted> {
    parse(expression, rule).map(|_| ())
}

fn parse(expression: &str, rule: Option<&LocationsDecl>) -> Result<Parsed, NotAdmitted> {
    let not_admitted = |reason: &str| NotAdmitted(reason.to_owned());
    if expression.is_empty() {
        return Err(not_admitted("it is empty"));
    }
    if expression.contains('\\') {
        return Err(not_admitted(
            "it uses a backslash; locations separate with /",
        ));
    }
    let (base, path) = if let Some(rest) = expression.strip_prefix('$') {
        let (name, path) = rest.split_once('/').unwrap_or((rest, ""));
        if name.starts_with('{') || !is_source_name(name) {
            return Err(not_admitted(
                "it uses environment-variable interpolation or a malformed $name",
            ));
        }
        if path.split('/').all(|segment| segment.is_empty()) {
            return Err(not_admitted(
                "it names a source without a path; write $name/PATH",
            ));
        }
        (Base::Named(name.to_owned()), path)
    } else if let Some(rest) = expression.strip_prefix('/') {
        (Base::Root, rest)
    } else {
        (Base::Relative, expression)
    };
    if path.contains('$') {
        return Err(not_admitted(
            "it uses environment-variable interpolation or a malformed $name",
        ));
    }
    if path.contains(['?', '[']) {
        return Err(not_admitted(
            "it uses pattern syntax no rule defines (only star, doublestar, and braces)",
        ));
    }
    let admitted = rule.map_or_else(Patterns::default, |rule| rule.patterns);
    let mut patterns = false;
    let mut after_pattern = false;
    for segment in path.split('/') {
        let doublestar = segment.contains("**");
        let star = !doublestar && segment.contains('*');
        let braces = segment.contains(['{', '}']);
        if doublestar && !admitted.doublestar {
            return Err(not_admitted(
                "it uses doublestar, which no rule here admits",
            ));
        }
        if star && !admitted.star {
            return Err(not_admitted("it uses star, which no rule here admits"));
        }
        if braces {
            if !admitted.braces {
                return Err(not_admitted(
                    "it uses brace alternatives, which no rule here admits",
                ));
            }
            if !balanced_alternatives(segment) {
                return Err(not_admitted("it has malformed brace alternatives"));
            }
        }
        if after_pattern && matches!(segment, "." | "..") {
            return Err(not_admitted("it walks back up after a pattern segment"));
        }
        if doublestar || star || braces {
            patterns = true;
            after_pattern = true;
        }
    }
    Ok(Parsed {
        base,
        path: path.to_owned(),
        patterns,
    })
}

/// One segment of a pattern location.
#[derive(Clone, Debug)]
enum Segment {
    Literal(String),
    /// `*` and `{a,b}` within one path segment.
    Pattern(String),
    /// `**`: zero or more directory segments.
    Doublestar,
}

fn parse_segments(path: &str) -> Vec<Segment> {
    path.split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .map(|segment| {
            if segment.contains("**") {
                Segment::Doublestar
            } else if segment.contains(['*', '{', '}']) {
                Segment::Pattern(segment.to_owned())
            } else {
                Segment::Literal(segment.to_owned())
            }
        })
        .collect()
}

/// A pattern path joined onto `start` with its literal prefix normalized
/// lexically; `None` when the prefix leaves the root.
fn join_pattern(start: &str, rest: &str) -> Option<Vec<Segment>> {
    let joined = join(start, rest);
    let segments: Vec<&str> = joined.split('/').collect();
    let first = segments
        .iter()
        .position(|segment| segment.contains(['*', '{', '}']))
        .unwrap_or(segments.len());
    let prefix = normalize(&segments[..first].join("/"))?;
    let mut pattern = parse_segments(&prefix);
    pattern.extend(parse_segments(&segments[first..].join("/")));
    Some(pattern)
}

/// Every file of `tree` whose path from the tree's root `pattern`
/// matches, in portable-path-byte order. A directory a literal segment
/// names is followed through a link, as the host follows it, even one
/// that leaves the tree (read through `host`): a match there is taken,
/// so that locating it in a confined source reports the escape
/// (`KDLITH-LOC002`), and an unconfined definition document reads it.
/// A directory a pattern or a doublestar reaches is not followed
/// through a link, nor one whose name is not UTF-8. A directory that
/// cannot be read fails closed (`KDLITH-SRC001`).
fn walk_matches(
    host: &dyn HostFs,
    tree: &dyn SourceFs,
    pattern: &[Segment],
    origin: &str,
) -> Result<Vec<String>, Box<DiagnosticRecord>> {
    let mut found = Vec::new();
    let walk = Walk {
        host,
        origin,
        prefix: String::new(),
    };
    walk.walk(tree, &NormPath::root(), pattern, &mut found)?;
    found.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    found.dedup();
    Ok(found)
}

/// One walk of a pattern through a tree, and through the trees beyond
/// it a literal segment's link leads to.
struct Walk<'w> {
    host: &'w dyn HostFs,
    origin: &'w str,
    /// The path, from the walked source's root, of the tree being walked.
    prefix: String,
}

impl Walk<'_> {
    /// `path` of the tree being walked, from the source's root.
    fn spelled(&self, path: &NormPath) -> String {
        match (self.prefix.as_str(), path.as_str()) {
            ("", path) => path.to_owned(),
            (prefix, "") => prefix.to_owned(),
            (prefix, path) => format!("{prefix}/{path}"),
        }
    }

    /// What `path` of `tree`, which leaves it, names on the host, links
    /// followed: its host path, located, with its kind.
    fn beyond(&self, tree: &dyn SourceFs, path: &NormPath) -> Option<(PathBuf, EntryKind)> {
        let shown = tree.display(path)?;
        let located = self.host.locate(&shown).ok()?;
        let kind = self.host.file_kind(&located).ok()?;
        Some((located, kind))
    }

    /// Take `path` when it names a file, a link to one included, inside
    /// the tree or beyond it.
    fn accept(&self, tree: &dyn SourceFs, path: &NormPath, found: &mut Vec<String>) {
        let file = match tree.kind(path) {
            Ok(kind) => kind == EntryKind::File,
            Err(error) if error.kind == FsErrorKind::Outside => self
                .beyond(tree, path)
                .is_some_and(|(_, kind)| kind == EntryKind::File),
            Err(_) => false,
        };
        if file {
            found.push(self.spelled(path));
        }
    }

    /// Take a listed entry when it names a file.
    fn accept_entry(
        &self,
        tree: &dyn SourceFs,
        path: &NormPath,
        kind: EntryKind,
        found: &mut Vec<String>,
    ) {
        match kind {
            EntryKind::File => found.push(self.spelled(path)),
            EntryKind::Link => self.accept(tree, path, found),
            _ => {}
        }
    }

    fn walk(
        &self,
        tree: &dyn SourceFs,
        dir: &NormPath,
        rest: &[Segment],
        found: &mut Vec<String>,
    ) -> Result<(), Box<DiagnosticRecord>> {
        let Some(segment) = rest.first() else {
            return Ok(());
        };
        let further = &rest[1..];
        match segment {
            Segment::Literal(text) => {
                let Ok(next) = dir.child(text) else {
                    return Ok(());
                };
                if further.is_empty() {
                    self.accept(tree, &next, found);
                    return Ok(());
                }
                match tree.kind(&next) {
                    Ok(EntryKind::Dir) => self.walk(tree, &next, further, found),
                    // A directory link on the way that leaves the tree
                    // is walked where it leads, as the host follows it.
                    Err(error) if error.kind == FsErrorKind::Outside => {
                        match self.beyond(tree, &next) {
                            Some((located, EntryKind::Dir)) => {
                                let walk = Walk {
                                    host: self.host,
                                    origin: self.origin,
                                    prefix: self.spelled(&next),
                                };
                                let beyond = self.host.tree(&located);
                                walk.walk(beyond.as_ref(), &NormPath::root(), further, found)
                            }
                            _ => Ok(()),
                        }
                    }
                    _ => Ok(()),
                }
            }
            Segment::Doublestar => {
                self.walk(tree, dir, further, found)?;
                let entries = read_dir(tree, dir, self.origin)?;
                if further.is_empty() {
                    for (child, kind, _) in &entries {
                        self.accept_entry(tree, child, *kind, found);
                    }
                }
                for (child, kind, lossy) in &entries {
                    // A directory whose name is not UTF-8 is not walked:
                    // no path under it can be spelled.
                    if *kind == EntryKind::Dir && !lossy {
                        self.walk(tree, child, rest, found)?;
                    }
                }
                Ok(())
            }
            Segment::Pattern(text) => {
                for (child, kind, lossy) in read_dir(tree, dir, self.origin)? {
                    // A name that is not UTF-8 matches no pattern.
                    if lossy || !matches_pattern(text, child.file_name()) {
                        continue;
                    }
                    if further.is_empty() {
                        self.accept_entry(tree, &child, kind, found);
                    } else if kind == EntryKind::Dir {
                        self.walk(tree, &child, further, found)?;
                    }
                }
                Ok(())
            }
        }
    }
}

/// The entries of one directory, each with its kind, links not
/// followed, and whether its host name is not UTF-8.
fn read_dir(
    tree: &dyn SourceFs,
    dir: &NormPath,
    origin: &str,
) -> Result<Vec<(NormPath, EntryKind, bool)>, Box<DiagnosticRecord>> {
    let listed = tree.list(dir).map_err(|error| {
        let shown = tree
            .display(dir)
            .map_or_else(|| dir.to_string(), |path| path.display().to_string());
        Box::new(record(SOURCE_UNREADABLE, &[&shown, &error.message], origin))
    })?;
    Ok(listed
        .into_iter()
        .filter_map(|entry| Some((dir.child(&entry.name).ok()?, entry.kind, entry.lossy)))
        .collect())
}

/// `{a,b}` alternatives: one flat, non-empty, balanced brace group per
/// occurrence, no nesting.
fn balanced_alternatives(part: &str) -> bool {
    let mut depth = 0usize;
    let mut run = String::new();
    for byte in part.bytes() {
        match byte {
            b'{' => {
                depth += 1;
                if depth > 1 {
                    return false;
                }
                run.clear();
            }
            b'}' => {
                if depth == 0 || run.is_empty() {
                    return false;
                }
                depth -= 1;
            }
            _ if depth == 1 => run.push(byte as char),
            _ => {}
        }
    }
    depth == 0
}

/// Whether one path segment matches a pattern segment: `*` within the
/// segment and flat `{a,b}` alternatives.
fn matches_pattern(pattern: &str, name: &str) -> bool {
    alternatives(pattern)
        .iter()
        .any(|alternative| matches_star(alternative, name))
}

/// The brace alternatives of a pattern segment: the cross-product of its
/// (at most one, flat) brace group with its literal parts.
fn alternatives(pattern: &str) -> Vec<String> {
    let Some(open) = pattern.find('{') else {
        return vec![pattern.to_owned()];
    };
    let Some(close) = pattern[open..].find('}').map(|at| open + at) else {
        return vec![pattern.to_owned()];
    };
    let head = &pattern[..open];
    let tail = &pattern[close + 1..];
    pattern[open + 1..close]
        .split(',')
        .map(|choice| format!("{head}{choice}{tail}"))
        .collect()
}

/// `*` matches any run of bytes within the segment, including none.
fn matches_star(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == name,
        Some((head, rest)) => {
            if !name.starts_with(head) {
                return false;
            }
            let name = &name[head.len()..];
            if rest.is_empty() {
                return true;
            }
            (0..=name.len())
                .filter(|at| name.is_char_boundary(*at))
                .any(|at| matches_star(rest, &name[at..]))
        }
    }
}

/// Whether a path is a literal location in the local source: no
/// `$name/` and no pattern syntax. Meta-schema definitions import only these.
pub fn is_literal(path: &str) -> bool {
    !path.starts_with('$') && !path.contains(['*', '{', '}'])
}

/// The pattern syntax a rule admits as its declaration spells it.
pub fn pattern_names(patterns: &Patterns) -> Vec<&'static str> {
    let mut names = Vec::new();
    if patterns.star {
        names.push("star");
    }
    if patterns.doublestar {
        names.push("doublestar");
    }
    if patterns.braces {
        names.push("braces");
    }
    names
}

/// A locations rule as summaries and listings spell it: its patterns,
/// then whether an empty match is allowed.
pub(crate) fn describe(rule: &LocationsDecl) -> String {
    let allow = if rule.allow_empty { " allow-empty" } else { "" };
    format!("[{}]{allow}", pattern_names(&rule.patterns).join(","))
}

/// The locations rule definition documents declare for their own
/// imports, read from their syntax as each document is read, so a rule
/// written after the import it governs still governs it.
#[derive(Debug, Default)]
pub(crate) struct DeclaredLocations {
    rule: Option<LocationsDecl>,
}

impl DeclaredLocations {
    /// Record the rule one document's schema root declares; the first
    /// declared is kept, as the compiler reports any repeat. Text that
    /// does not parse declares nothing; binding reports it. Whether the
    /// document's root is a schema is returned: a schema definition's
    /// own locations are confined, a meta-schema definition's are not.
    pub(crate) fn scan(&mut self, text: &str) -> bool {
        let Ok(parsed) = ParsedDocument::parse("", text) else {
            return false;
        };
        let Some(root) = parsed.nodes().first().filter(|root| {
            root.name == "schema"
                && !root.args.first().is_some_and(|name| {
                    matches!(&name.value, Value::String(name) if name == crate::META_SCHEMA_NAME)
                })
        }) else {
            return false;
        };
        if self.rule.is_none()
            && let Some(node) = root.children.iter().find(|c| c.name == "locations")
        {
            self.rule = Some(declared_rule(node));
        }
        true
    }

    pub(crate) fn rule(&self) -> Option<&LocationsDecl> {
        self.rule.as_ref()
    }
}

fn declared_rule(node: &SyntaxNode) -> LocationsDecl {
    let patterns = node
        .children
        .iter()
        .find(|c| c.name == "patterns")
        .map_or_else(Patterns::default, |rules| Patterns {
            star: flag(rules, "star"),
            doublestar: flag(rules, "doublestar"),
            braces: flag(rules, "braces"),
        });
    LocationsDecl {
        patterns,
        allow_empty: flag(node, "allow-empty"),
        site: Site::new(0, node.span),
    }
}

/// A boolean property; the rightmost of a repeated key wins.
fn flag(node: &SyntaxNode, key: &str) -> bool {
    matches!(
        node.props
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, scalar)| &scalar.value),
        Some(Value::Bool(true))
    )
}

/// The tree a registered source names, as the reading reads it: a
/// directory opened through the host backing, or embedded files held
/// in memory under the source's name, so each file's identity is its
/// shown spelling.
pub(crate) fn admit_tree(host: &dyn HostFs, name: &str, tree: &SourceTree) -> Result<Tree, String> {
    match tree {
        SourceTree::Dir(path) => open_dir(host, path).map(|(dir, tree)| Tree::Dir(dir, tree)),
        SourceTree::Embedded(files) => {
            let mut held = BTreeMap::new();
            let mut memory = kdlith_runtime::MemFs::new();
            for (key, text) in files {
                if key.is_empty() || normalize(key).as_deref() != Some(key.as_str()) {
                    return Err(format!(
                        "embedded file key {key:?} is not a normalized relative path"
                    ));
                }
                memory.insert(&format!("${name}/{key}"), text.as_bytes());
                held.insert(key.clone(), Rc::from(text.as_str()));
            }
            let tree: Arc<dyn SourceFs> = Arc::new(memory.at(&format!("${name}")));
            Ok(Tree::Embedded(held, tree))
        }
    }
}

/// The directory `path` names, located and opened through the host
/// backing.
pub(crate) fn open_dir(
    host: &dyn HostFs,
    path: &Path,
) -> Result<(PathBuf, Arc<dyn SourceFs>), String> {
    let located = host
        .locate(path)
        .map_err(|error| format!("directory {} does not resolve: {error}", path.display()))?;
    let tree = host.tree(&located);
    if tree.kind(&NormPath::root()) == Ok(EntryKind::Dir) {
        Ok((located, tree))
    } else {
        Err(format!("{} is not a directory", path.display()))
    }
}

/// The path under a tree's root a normalized relative path names, each
/// segment taken as a listing names an entry: a name a walk found keeps
/// its backslash. A path no tree can hold is refused, never read as
/// another.
pub(crate) fn norm(relative: &str) -> Result<NormPath, String> {
    NormPath::from_names(relative)
        .map_err(|error| format!("the path {relative:?} names no file: {error}"))
}

/// `path` with `.` and empty segments dropped and each `..` taking back
/// the segment before it; `None` when a `..` would leave the root or the
/// path is absolute.
pub(crate) fn normalize(path: &str) -> Option<String> {
    if path.starts_with('/') || path.contains('\\') {
        return None;
    }
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            other => segments.push(other),
        }
    }
    Some(segments.join("/"))
}

/// The file name an in-memory document shown as `shown` takes in its home
/// directory: the last segment of its shown spelling.
fn anchored_name(shown: &str) -> String {
    match shown.rsplit(['/', '\\']).next() {
        Some(name) if !matches!(name, "" | "." | "..") => name.to_owned(),
        _ => "<stdin>".to_owned(),
    }
}

fn join(start: &str, rest: &str) -> String {
    if start.is_empty() {
        rest.to_owned()
    } else {
        format!("{start}/{rest}")
    }
}

fn parent(relative: &str) -> &str {
    relative.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// The shown path of `relative` under `home`.
fn shown(home: &Home, relative: &str) -> String {
    match home {
        Home::Local(root) if root.shown.as_os_str().is_empty() => relative.to_owned(),
        Home::Local(root) => root.shown.join(relative).display().to_string(),
        Home::Named(name) => format!("${name}/{relative}"),
        Home::Unconfined(_) => relative.to_owned(),
    }
}

/// Why a location under `home` names no document, with the directory the
/// location was looked for in where it is the invocation's own.
fn no_such_file(home: &Home) -> String {
    match home {
        Home::Named(_) => NO_SUCH_FILE.to_owned(),
        Home::Local(root) | Home::Unconfined(root) if root.shown.as_os_str().is_empty() => {
            "the project root holds no such file".to_owned()
        }
        Home::Local(root) | Home::Unconfined(root) => {
            format!("the directory {} holds no such file", root.shown.display())
        }
    }
}

fn home_name(home: &Home) -> String {
    match home {
        Home::Named(name) => format!("${name}"),
        Home::Local(root) if root.shown.as_os_str().is_empty() => "the project root".to_owned(),
        Home::Local(root) => format!("the directory {}", root.shown.display()),
        Home::Unconfined(_) => "the project root".to_owned(),
    }
}

pub(crate) fn portable(path: &std::ffi::OsStr) -> String {
    path.to_string_lossy().replace('\\', "/")
}

pub(crate) fn is_source_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn unresolved(location: &str, reason: &str, origin: &str) -> Box<DiagnosticRecord> {
    Box::new(record(LOCATION_UNRESOLVED, &[location, reason], origin))
}

//! Schema uses: locating a used schema's root document, by a named
//! source or by a module path through the use layers, and the resolver
//! that compiles it as a definition of its own. kdlith never fetches:
//! resolution reads only what the host's sources, the workspace
//! directories, and the lock name.

use std::collections::BTreeMap;
use std::sync::Arc;

use kdlith_diagnostic::DiagnosticRecord;
use kdlith_runtime::{EntryKind, FsErrorKind, NormPath, SourceFs};
use serde_json::json;

use crate::compile::input::DefinitionInput;
use crate::data::{ReadOptions, Source, SourceHome};
use crate::definition::{CheckScope, Definition};
use crate::diag::{
    LOCATION_OUTSIDE_SOURCE, LOCATION_UNRESOLVED, SOURCE_INTEGRITY, SOURCE_UNKNOWN, USE_CYCLE,
    USE_DIGEST_DRIFT, USE_UNRESOLVED, USE_VERSION_MISMATCH, record,
};
use crate::digest::digest_tree;
use crate::documents::read_text;
use crate::extensions::Extensions;
use crate::locations::{SourceTree, Sources, is_source_name, normalize, open_dir};
use crate::manifest::{Declared, read_lock};

const ORIGIN: &str = "schema-definition";

/// The deepest use chain a resolution follows; a longer one is reported
/// as a cycle, which catches loops identities cannot see.
const MAX_DEPTH: usize = 32;

/// Which layer a module-path use resolved through; a `$name/` use is
/// read from its named source, or from the store when that source is an
/// origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UseVia {
    /// A source the host registers (or a `$name/` source that is not an
    /// origin).
    Source,
    /// A checkout under a workspace directory, read without its pin.
    Workspace,
    /// An origin tree the store holds, through the lock or the manifest.
    Store,
}

impl UseVia {
    /// The layer as `vet schema` prints it.
    pub fn name(self) -> &'static str {
        match self {
            UseVia::Source => "source",
            UseVia::Workspace => "workspace",
            UseVia::Store => "store",
        }
    }
}

/// Where a used schema's root document was found: the source it is read
/// from, its path there, and the layer. The digest of its tree is
/// computed only when asked for ([`UseEntry::digest`]), unless a pin was
/// compared on the way.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct UseEntry {
    pub source: String,
    pub relative: String,
    pub via: UseVia,
    /// The tree the document was read from, the one its digest covers.
    tree: TreeRef,
    /// The tree's digest, once known: the checked pin when the store
    /// gave a pinned tree, else computed on first ask.
    digest: std::sync::OnceLock<Result<String, String>>,
    /// The document's text, read when it was located.
    text: String,
    /// The document's identity: its host path, or for a tree in memory
    /// its key with the source name.
    identity: String,
    /// The tree the source is registered as for the reading, in place
    /// of its registration in the use source set; `None` to read it as
    /// the set holds it.
    registration: Option<SourceTree>,
}

impl UseEntry {
    /// The root document as diagnostics show it: `$source/relative`.
    pub fn shown(&self) -> String {
        format!("${}/{}", self.source, self.relative)
    }

    /// The digest of the tree the use was read from (the checked pin
    /// when the store gave it), or why the tree has none, such as a link
    /// or a special file in it. Computed on first ask.
    pub fn digest(&self) -> Result<&str, &str> {
        self.digest
            .get_or_init(|| digest_tree(self.tree.tree.as_ref(), &self.tree.root))
            .as_deref()
            .map_err(String::as_str)
    }

    /// The options the used schema's documents are read under: the use
    /// source set, with the source registered as located.
    pub(crate) fn options(&self, base: &ReadOptions) -> ReadOptions {
        match &self.registration {
            Some(tree) => base.clone().replacing_source(&self.source, tree.clone()),
            None => base.clone(),
        }
    }

    /// The root document, held as read and anchored in its source, so
    /// its relative and `/` imports stay inside the used schema's tree.
    pub(crate) fn document(&self) -> Source {
        let dir = match self.relative.rsplit_once('/') {
            Some((dir, _)) => NormPath::parse(dir).unwrap_or_else(|_| NormPath::root()),
            None => NormPath::root(),
        };
        Source::new(self.shown(), self.text.clone()).at(SourceHome::Named {
            source: self.source.clone(),
            dir,
        })
    }
}

/// Which uses a compilation resolves.
/// A located tree and the directory of it a digest covers. Two are equal
/// when they are the same opened tree at the same directory.
#[derive(Clone)]
struct TreeRef {
    tree: Arc<dyn SourceFs>,
    root: NormPath,
}

impl std::fmt::Debug for TreeRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TreeRef")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl PartialEq for TreeRef {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::addr_eq(Arc::as_ptr(&self.tree), Arc::as_ptr(&other.tree))
            && self.root == other.root
    }
}

impl Eq for TreeRef {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum UseMode {
    /// The uses some type expression names (typed reuse), and no other:
    /// every load but `vet schema`. A schema whose uses are all untyped
    /// loads without the used schemas' text.
    #[default]
    Referenced,
    /// Every use, transitively: `vet schema`.
    All,
}

/// One use to resolve, as the using schema writes it.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct UseRequest<'a> {
    pub namespace: &'a str,
    pub path: &'a str,
    pub version: &'a str,
}

impl<'a> UseRequest<'a> {
    pub fn new(namespace: &'a str, path: &'a str, version: &'a str) -> Self {
        Self {
            namespace,
            path,
            version,
        }
    }
}

/// What resolves a schema's uses: each request to the used schema,
/// compiled as its own definition, and where it was read. A record
/// without a source is placed at the use that asked for it.
pub trait UseResolver {
    fn resolve(
        &mut self,
        request: &UseRequest<'_>,
    ) -> Result<(Arc<Definition>, UseEntry), Vec<DiagnosticRecord>>;
}

/// The resolver of a compilation that has none: every use it is asked
/// to resolve fails closed.
pub(crate) struct NoResolver;

impl UseResolver for NoResolver {
    fn resolve(
        &mut self,
        request: &UseRequest<'_>,
    ) -> Result<(Arc<Definition>, UseEntry), Vec<DiagnosticRecord>> {
        Err(vec![record(
            USE_UNRESOLVED,
            &[request.path, request.namespace, "no use resolver"],
            ORIGIN,
        )])
    }
}

/// The resolver a schema load runs: it locates each used schema through
/// the use source set, reads its documents with `gather` (the loader's
/// own typed reading, over [`UseEntry`]), and compiles them under the
/// governing meta-schema with complete checking, resolving their own
/// uses through itself. Each used schema compiles once per load, cached
/// by its root document's identity; a schema already on the chain being
/// resolved is a cycle (`KDLITH-USE004`).
pub struct SchemaUses<'o, G> {
    options: ReadOptions,
    meta_schema: &'o Definition,
    extensions: &'o Extensions,
    mode: UseMode,
    gather: G,
    stack: Vec<(String, String)>,
    cache: BTreeMap<String, Arc<Definition>>,
}

impl<'o, G> SchemaUses<'o, G>
where
    G: FnMut(&UseEntry, &ReadOptions) -> Result<DefinitionInput, Vec<DiagnosticRecord>>,
{
    /// A resolver over the use source set `options` names (see
    /// [`ReadOptions::for_uses`]), resolving the uses `mode` selects.
    pub fn new(
        meta_schema: &'o Definition,
        extensions: &'o Extensions,
        options: ReadOptions,
        mode: UseMode,
        gather: G,
    ) -> Self {
        Self {
            options,
            meta_schema,
            extensions,
            mode,
            gather,
            stack: Vec::new(),
            cache: BTreeMap::new(),
        }
    }

    /// The same resolver with the using schema's root document first on
    /// the chain: `identity` names it, `shown` is how a cycle shows it.
    #[must_use]
    pub fn with_root(mut self, identity: impl Into<String>, shown: impl Into<String>) -> Self {
        self.stack.insert(0, (identity.into(), shown.into()));
        self
    }

    /// The uses this resolver resolves.
    pub fn mode(&self) -> UseMode {
        self.mode
    }
}

impl<G> UseResolver for SchemaUses<'_, G>
where
    G: FnMut(&UseEntry, &ReadOptions) -> Result<DefinitionInput, Vec<DiagnosticRecord>>,
{
    fn resolve(
        &mut self,
        request: &UseRequest<'_>,
    ) -> Result<(Arc<Definition>, UseEntry), Vec<DiagnosticRecord>> {
        let entry = locate_use(&self.options, request)?;
        let shown = entry.shown();
        if let Some(at) = self.stack.iter().position(|(id, _)| *id == entry.identity) {
            let mut chain: Vec<&str> = self.stack[at..].iter().map(|(_, s)| s.as_str()).collect();
            chain.push(&shown);
            return Err(vec![record(USE_CYCLE, &[&chain.join(" -> ")], ORIGIN)]);
        }
        if self.stack.len() > MAX_DEPTH {
            let reason = format!("use chain deeper than {MAX_DEPTH} schemas, at {shown}");
            return Err(vec![record(USE_CYCLE, &[&reason], ORIGIN)]);
        }
        let definition = match self.cache.get(&entry.identity) {
            Some(definition) => definition.clone(),
            None => {
                self.stack.push((entry.identity.clone(), shown.clone()));
                let options = entry.options(&self.options);
                let compiled = (self.gather)(&entry, &options).and_then(|input| {
                    let (meta_schema, extensions, mode) =
                        (self.meta_schema, self.extensions, self.mode);
                    crate::compile::compile_schema_input_with_uses(
                        meta_schema,
                        &input,
                        extensions,
                        CheckScope::Complete,
                        self,
                        mode,
                    )
                });
                self.stack.pop();
                let definition = Arc::new(compiled?);
                self.cache
                    .insert(entry.identity.clone(), definition.clone());
                definition
            }
        };
        if definition.version.as_deref() != Some(request.version) {
            let found = definition.version.as_deref().unwrap_or("(none)");
            return Err(vec![record(
                USE_VERSION_MISMATCH,
                &[
                    request.path,
                    request.namespace,
                    request.version,
                    &definition.name,
                    found,
                ],
                ORIGIN,
            )]);
        }
        Ok((definition, entry))
    }
}

/// Locate the root document of the use `request` asks for, under the
/// use source set `options` names: a `$name/PATH` use in that source
/// (`KDLITH-LOC003` when the set holds none, `KDLITH-LOC006` and
/// `KDLITH-LOC007` for an origin as ever); a module path
/// `HOST/OWNER/REPO/PATH` through the host's sources, the workspace
/// directories, and the lock with the store, the first hit winning
/// (`KDLITH-USE001` naming each layer when none yields it). The
/// module path's *source path* is the same on every layer; see
/// [`find`].
pub fn locate_use(
    options: &ReadOptions,
    request: &UseRequest<'_>,
) -> Result<UseEntry, Vec<DiagnosticRecord>> {
    find(options, request.path, request.namespace, true).map(|found| found.entry)
}

/// One located use, with what a drift check compares.
struct Found {
    entry: UseEntry,
    /// The pin the source is declared with, when it has one.
    pin: Option<String>,
    /// Where the tree read is, as messages show it.
    target: String,
}

/// A module path, split: the repository and the path in it.
struct ModulePath<'p> {
    repository: String,
    repo: &'p str,
    rest: &'p str,
}

fn module_path(path: &str) -> Option<ModulePath<'_>> {
    let mut parts = path.splitn(4, '/');
    let host = parts.next()?;
    let owner = parts.next()?;
    let repo = parts.next()?;
    let rest = parts.next()?;
    Some(ModulePath {
        repository: format!("{}/{owner}/{repo}", host.to_ascii_lowercase()),
        repo,
        rest,
    })
}

/// A lock origin's `git`, as a module path names a repository: no
/// scheme, `git@HOST:` as `HOST/`, no trailing `/` or `.git`, the host
/// in lowercase.
fn normalise_git(git: &str) -> String {
    let mut text = git;
    for scheme in ["https://", "http://", "ssh://git@"] {
        if let Some(rest) = text.strip_prefix(scheme) {
            text = rest;
            break;
        }
    }
    let mut owned = match text.strip_prefix("git@") {
        Some(rest) => rest.replacen(':', "/", 1),
        None => text.to_owned(),
    };
    while owned.ends_with('/') {
        owned.pop();
    }
    if let Some(stripped) = owned.strip_suffix(".git") {
        owned = stripped.to_owned();
    }
    match owned.split_once('/') {
        Some((host, rest)) => format!("{}/{rest}", host.to_ascii_lowercase()),
        None => owned.to_ascii_lowercase(),
    }
}

/// The segments of `prefix` lead `path`'s, segment by segment.
fn segment_prefix(prefix: &str, path: &str) -> Option<String> {
    if prefix.is_empty() {
        return Some(path.to_owned());
    }
    let rest = path.strip_prefix(prefix)?;
    rest.strip_prefix('/').map(str::to_owned)
}

/// Find the use `path`. A module path `HOST/OWNER/REPO/PATH` is first
/// normalised lexically; a `PATH` climbing above the repository is
/// `KDLITH-LOC002`. Its source is the repository's tree at the *source
/// path*: the `path=` of the lock entry matching it, else the
/// directory `PATH` names before its final file (`schema/a.kdl` is
/// `schema`, `x.kdl` the repository root). The root document is the
/// rest of `PATH` under the source path, and on every layer that tree
/// is the root of the source: `/` imports resolve there, `..` and
/// links may not leave it, and the digest covers it alone. The tree is
/// `DIR/<source path>` for a registered checkout, `<dir>/REPO/<source
/// path>` for a workspace directory, and the store tree for the lock.
fn find(
    options: &ReadOptions,
    path: &str,
    namespace: &str,
    honour_pin: bool,
) -> Result<Found, Vec<DiagnosticRecord>> {
    if let Some(rest) = path.strip_prefix('$') {
        return named(options, path, rest, honour_pin);
    }
    let unresolved =
        |layers: &str| vec![record(USE_UNRESOLVED, &[path, namespace, layers], ORIGIN)];
    let Some(module) = module_path(path) else {
        return Err(unresolved(
            "nothing: it is neither $name/PATH nor HOST/OWNER/REPO/PATH",
        ));
    };
    // A path climbing out of the repository is refused once the lock
    // has named its source, so the refusal names the source the lock
    // gives the repository; until then it matches as written.
    let normalised = normalize(module.rest);
    let rest = normalised.clone().unwrap_or_else(|| module.rest.to_owned());
    let host = options.fs();
    // The lock entry naming the module's repository with the longest
    // path prefixing the module's path.
    let mut matched: Option<(String, String, String)> = None;
    let mut lock_tried = match (options.lock(), options.lock_beside()) {
        (Some(_), _) => None,
        (None, Some(beside)) => Some(format!("kdlith.lock: none beside {beside}")),
        (None, None) => Some("kdlith.lock: none given".to_owned()),
    };
    if let Some(lock) = options.lock() {
        let declared = read_lock(host.as_ref(), lock, ORIGIN)?;
        let mut best: Vec<(usize, String, String, String)> = Vec::new();
        for decl in declared {
            let Declared::Origin { origin, .. } = decl.declared else {
                continue;
            };
            if normalise_git(&origin.git) != module.repository {
                continue;
            }
            // The manifest reader already normalised `path=`.
            let prefix = origin.path.clone().unwrap_or_default();
            let Some(rel) = segment_prefix(&prefix, &rest) else {
                continue;
            };
            best.push((prefix.len(), decl.name, prefix, rel));
        }
        best.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        match best.as_slice() {
            [] => {
                lock_tried = Some(format!(
                    "kdlith.lock: no entry whose origin is {} with a path prefixing {}",
                    module.repository, rest
                ));
            }
            [first, second, ..] if first.0 == second.0 => {
                let reason = format!(
                    "kdlith.lock: entries {} and {} both match",
                    first.1, second.1
                );
                return Err(unresolved(&reason));
            }
            [first, ..] => matched = Some((first.1.clone(), first.2.clone(), first.3.clone())),
        }
    }
    // Without a lock entry the source path is the directory the path
    // names before its file, the longest `path=` that could match, so
    // a lock with that `path=` reads the same tree to the same digest.
    let (name, sub, rel) = matched.clone().unwrap_or_else(|| {
        let (sub, file) = rest.rsplit_once('/').unwrap_or(("", rest.as_str()));
        (module.repo.to_owned(), sub.to_owned(), file.to_owned())
    });
    if normalised.is_none() {
        return Err(outside(path, &name));
    }
    // A path leaving its tree is the location fault it is on every
    // spelling, `$name/` or module path alike.
    let Some(rel_path) = normalize(&rel).and_then(|rel| NormPath::parse(&rel).ok()) else {
        return Err(outside(path, &name));
    };
    let mut tried: Vec<String> = Vec::new();
    let named_ok = is_source_name(&name);
    let sources = if named_ok {
        Some(Sources::admit(&options.source_inputs(), ORIGIN)?.0)
    } else {
        None
    };
    // 1. A source the host registers, checked against the lock's pin of
    // its name when an entry matched.
    let registered = options
        .registered()
        .iter()
        .find(|(registered, _)| *registered == name)
        .map(|(_, tree)| tree.clone());
    match (&sources, registered) {
        (None, _) => tried.push(format!(
            "host source {name}: repository name {name} is not a source name; declare it in kdlith.lock"
        )),
        (Some(_), None) => tried.push(format!("host source {name}: not registered")),
        (Some(sources), Some(registration)) => {
            let tree = sources.view(&name);
            let sub_path = NormPath::parse(&sub).unwrap_or_else(|_| NormPath::root());
            let full = join(&sub, rel_path.as_str());
            // The source path, like the file, may not leave the
            // registered tree, whether or not its target holds the file.
            if let Some(tree) = &tree
                && [&sub_path, &full].iter().any(|at| {
                    tree.kind(at)
                        .is_err_and(|failure| failure.kind == FsErrorKind::Outside)
                })
            {
                return Err(outside(path, &name));
            }
            match tree.filter(|tree| is_file(tree.as_ref(), &full)) {
                Some(tree) => {
                    let pin = matched.as_ref().and_then(|_| sources.host_pin(&name));
                    let target = format!("${name}");
                    let registration = (!sub.is_empty()).then(|| subtree(&registration, &sub));
                    let entry = entry(
                        &name,
                        &tree,
                        (&full, rel_path.as_str()),
                        UseVia::Source,
                        sub_path,
                        registration,
                    )?;
                    if honour_pin && let Some(pin) = &pin {
                        check_pin(&entry, &name, pin, &target)?;
                    }
                    return Ok(Found { entry, pin, target });
                }
                None => tried.push(format!("host source {name}: {} absent", full.as_str())),
            }
        }
    }
    // 2. A checkout under a workspace directory, read through the host
    // backing; the CLI names the directories on native targets only.
    if !named_ok {
        tried.push(format!(
            "workspace dirs: repository name {name} is not a source name"
        ));
    } else if options.workspace_dirs().is_empty() {
        tried.push("workspace dirs: KDLITH_WORKSPACE_DIRS not set".to_owned());
    } else {
        for dir in options.workspace_dirs() {
            let checkout = dir.join(module.repo);
            let Ok((_, whole)) = open_dir(host.as_ref(), &checkout) else {
                continue;
            };
            // The source path may not leave the checkout, as on the
            // source layer: a symlinked directory out of it is LOC002,
            // whether or not its target holds the file.
            let sub_path = NormPath::parse(&sub).unwrap_or_else(|_| NormPath::root());
            if let Err(failure) = whole.kind(&sub_path)
                && failure.kind == FsErrorKind::Outside
            {
                return Err(outside(path, &name));
            }
            let mut root = checkout;
            if !sub.is_empty() {
                root = root.join(&sub);
            }
            let Ok((_, tree)) = open_dir(host.as_ref(), &root) else {
                continue;
            };
            // The directory reopened by its host path is the one the
            // checkout's own confined view holds at the source path;
            // a link swapped in between is a location fault.
            if !sub.is_empty()
                && !matches!(
                    (whole.identity(&sub_path), tree.identity(&NormPath::root())),
                    (Ok(seen), Ok(opened)) if seen == opened
                )
            {
                return Err(outside(path, &name));
            }
            if let Err(failure) = tree.kind(&rel_path)
                && failure.kind == FsErrorKind::Outside
            {
                return Err(outside(path, &name));
            }
            if !is_file(tree.as_ref(), &rel_path) {
                continue;
            }
            let pin = match (&matched, &sources) {
                (Some(_), Some(sources)) => sources.pin_of(&name),
                _ => None,
            };
            let target = root.display().to_string();
            let registration = Some(SourceTree::Dir(root));
            let entry = entry(
                &name,
                &tree,
                (&rel_path, rel_path.as_str()),
                UseVia::Workspace,
                NormPath::root(),
                registration,
            )?;
            return Ok(Found { entry, pin, target });
        }
        let dirs: Vec<String> = options
            .workspace_dirs()
            .iter()
            .map(|dir| dir.display().to_string())
            .collect();
        let wanted = if sub.is_empty() {
            format!("{}/{}", module.repo, rel_path.as_str())
        } else {
            format!("{}/{sub}/{}", module.repo, rel_path.as_str())
        };
        tried.push(format!(
            "workspace dirs: {wanted} absent in {}",
            dirs.join(", ")
        ));
    }
    // 3. The store, through the lock entry that matched.
    if let (Some(_), Some(sources)) = (&matched, &sources) {
        return store(sources, &name, &rel_path, honour_pin);
    }
    tried.push(lock_tried.unwrap_or_else(|| "kdlith.lock: no entry matches".to_owned()));
    Err(unresolved(&tried.join("; ")))
}

/// `KDLITH-LOC002`: the use's path leaves the tree of source `name`.
fn outside(path: &str, name: &str) -> Vec<DiagnosticRecord> {
    vec![record(
        LOCATION_OUTSIDE_SOURCE,
        &[path, &format!("${name}")],
        ORIGIN,
    )]
}

/// `KDLITH-LOC007` unless the tree `entry` was read from digests to
/// `pin`; the digest, once computed, stays with the entry.
fn check_pin(
    entry: &UseEntry,
    name: &str,
    pin: &str,
    target: &str,
) -> Result<(), Vec<DiagnosticRecord>> {
    let found = match entry.digest() {
        Ok(digest) if digest == pin => return Ok(()),
        Ok(digest) => digest.to_owned(),
        Err(reason) => format!("no digest ({reason})"),
    };
    Err(vec![record(
        SOURCE_INTEGRITY,
        &[name, pin, target, &found],
        ORIGIN,
    )])
}

/// A `$name/PATH` use: the named source of the use source set, with no
/// layers. A source the host registers is checked against the lock's
/// pin of its name, as on the module-path spelling.
fn named(
    options: &ReadOptions,
    path: &str,
    rest: &str,
    honour_pin: bool,
) -> Result<Found, Vec<DiagnosticRecord>> {
    let (name, rel) = rest.split_once('/').unwrap_or((rest, ""));
    let (sources, _) = Sources::admit(&options.source_inputs(), ORIGIN)?;
    if !sources.holds(name) {
        let known: Vec<&str> = sources.named.keys().map(String::as_str).collect();
        let reason = if known.is_empty() {
            "the reading has no named sources".to_owned()
        } else {
            format!("the reading's sources are {}", known.join(", "))
        };
        return Err(vec![record(SOURCE_UNKNOWN, &[path, name, &reason], ORIGIN)]);
    }
    let Some(rel_path) = normalize(rel).and_then(|rel| NormPath::parse(&rel).ok()) else {
        return Err(outside(path, name));
    };
    if sources.is_origin(name) {
        return store(&sources, name, &rel_path, honour_pin);
    }
    sources
        .enter(name, ORIGIN)
        .map_err(|failure| vec![*failure])?;
    let Some(tree) = sources.view(name) else {
        return Err(vec![record(
            LOCATION_UNRESOLVED,
            &[path, "the source is not located"],
            ORIGIN,
        )]);
    };
    // A registered tree stands for its repository, as on the module-path
    // spelling: the document is read under the entry's origin path, where
    // the store reads it and the lock's pin covers it. A path from the
    // repository's root is read there, and a tree that has no such
    // directory is taken for the directory itself.
    let sub = sources.host_path(name).unwrap_or_default();
    let sub_path = NormPath::parse(&sub).unwrap_or_else(|_| NormPath::root());
    let full = join(&sub, rel_path.as_str());
    let leaves = |at: &NormPath| {
        tree.kind(at)
            .is_err_and(|failure| failure.kind == FsErrorKind::Outside)
    };
    if leaves(&sub_path) || leaves(&full) {
        return Err(outside(path, name));
    }
    let beneath = !sub.is_empty() && is_file(tree.as_ref(), &full);
    let registered = options.registered().iter();
    let registration = registered
        .filter(|_| beneath)
        .find(|(registered, _)| *registered == name)
        .map(|(_, tree)| subtree(tree, &sub));
    let digest_root = match tree.kind(&sub_path) {
        Ok(EntryKind::Dir) => sub_path,
        _ => NormPath::root(),
    };
    let entry = entry(
        name,
        &tree,
        (if beneath { &full } else { &rel_path }, rel_path.as_str()),
        UseVia::Source,
        digest_root,
        registration,
    )?;
    let pin = sources.host_pin(name);
    let target = format!("${name}");
    if honour_pin && let Some(pin) = &pin {
        check_pin(&entry, name, pin, &target)?;
    }
    Ok(Found { entry, pin, target })
}

/// An origin source's tree in the store: at its pin when one is
/// honoured (`KDLITH-LOC006`, `KDLITH-LOC007` as ever), else at its
/// unpinned path `origin/<key>`.
fn store(
    sources: &Sources,
    name: &str,
    rel: &NormPath,
    honour_pin: bool,
) -> Result<Found, Vec<DiagnosticRecord>> {
    let pin = sources.pin_of(name);
    let (tree, checked, target) = if honour_pin || pin.is_none() {
        sources
            .enter(name, ORIGIN)
            .map_err(|failure| vec![*failure])?;
        let tree = sources.view(name).ok_or_else(|| {
            vec![record(
                LOCATION_UNRESOLVED,
                &[&format!("${name}"), "the source is not located"],
                ORIGIN,
            )]
        })?;
        let target = sources
            .unpinned_tree(name)
            .map(|(target, _)| target)
            .unwrap_or_default();
        // Entering a pinned tree checked it against its pin.
        (tree, pin.clone(), target)
    } else {
        let Some((target, opened)) = sources.unpinned_tree(name) else {
            return Err(vec![record(
                LOCATION_UNRESOLVED,
                &[&format!("${name}"), "the source is not an origin"],
                ORIGIN,
            )]);
        };
        let tree = opened.map_err(|reason| {
            vec![record(
                LOCATION_UNRESOLVED,
                &[&format!("${name}/{rel}"), &reason],
                ORIGIN,
            )]
        })?;
        (tree, None, target)
    };
    let entry = entry(
        name,
        &tree,
        (rel, rel.as_str()),
        UseVia::Store,
        NormPath::root(),
        None,
    )?;
    if let Some(checked) = checked {
        let _ = entry.digest.set(Ok(checked));
    }
    Ok(Found { entry, pin, target })
}

/// The use entry for the document `at` of `tree` (shown as
/// `$source/relative`), read now; its digest covers `tree` at
/// `digest_root`. A document a link leads out of the tree is
/// `KDLITH-LOC002`.
fn entry(
    source: &str,
    tree: &Arc<dyn SourceFs>,
    (at, relative): (&NormPath, &str),
    via: UseVia,
    digest_root: NormPath,
    registration: Option<SourceTree>,
) -> Result<UseEntry, Vec<DiagnosticRecord>> {
    let shown = format!("${source}/{relative}");
    match tree.kind(at) {
        Ok(EntryKind::File) => {}
        Err(failure) if failure.kind == FsErrorKind::Outside => {
            return Err(outside(&shown, source));
        }
        _ => {
            return Err(vec![record(
                LOCATION_UNRESOLVED,
                &[&shown, "the source holds no such file"],
                ORIGIN,
            )]);
        }
    }
    let text = read_text(tree.as_ref(), at, &shown, "document size", ORIGIN)
        .map_err(|failure| vec![*failure])?;
    // A tree on the host names a document by its own path, so one file
    // reached through two sources, or as the using schema's root, is one
    // document; a tree in memory, by its source and key.
    let identity = match tree.identity(at) {
        Ok(identity) if identity.is_absolute() => identity.display().to_string(),
        Ok(identity) => format!("{source}\0{}", identity.display()),
        Err(_) => format!("{source}\0{relative}"),
    };
    Ok(UseEntry {
        source: source.to_owned(),
        relative: relative.to_owned(),
        via,
        tree: TreeRef {
            tree: tree.clone(),
            root: digest_root,
        },
        digest: std::sync::OnceLock::new(),
        text,
        identity,
        registration,
    })
}

/// The identity a resolver keys the using schema's root document `path`
/// by, as it keys the documents it locates: the host's own path for it,
/// else the path as given.
pub fn root_identity(options: &ReadOptions, path: &std::path::Path) -> String {
    options
        .fs()
        .locate(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .display()
        .to_string()
}

fn is_file(tree: &dyn SourceFs, at: &NormPath) -> bool {
    matches!(tree.kind(at), Ok(EntryKind::File))
}

fn join(sub: &str, rel: &str) -> NormPath {
    let joined = if sub.is_empty() {
        rel.to_owned()
    } else if rel.is_empty() {
        sub.to_owned()
    } else {
        format!("{sub}/{rel}")
    };
    NormPath::parse(&joined).unwrap_or_else(|_| NormPath::root())
}

/// The part of `tree` under `sub`, as a tree of its own.
fn subtree(tree: &SourceTree, sub: &str) -> SourceTree {
    match tree {
        SourceTree::Dir(dir) => SourceTree::Dir(dir.join(sub)),
        SourceTree::Embedded(files) => {
            let prefix = format!("{sub}/");
            SourceTree::Embedded(
                files
                    .iter()
                    .filter_map(|(key, text)| {
                        key.strip_prefix(&prefix)
                            .map(|rest| (rest.to_owned(), text.clone()))
                    })
                    .collect(),
            )
        }
    }
}

/// `KDLITH-USE005` for every resolved use, transitively, whose source
/// is pinned while the tree resolution reads without the pin — the host's
/// source, else the workspace checkout, else the store's `origin/<key>` —
/// digests otherwise. A use with nothing to compare reports nothing.
pub fn check_uses(definition: &Definition, options: &ReadOptions) -> Vec<DiagnosticRecord> {
    let mut found = Vec::new();
    check_into(definition, options, &mut found, &mut Vec::new());
    found
}

fn check_into(
    definition: &Definition,
    options: &ReadOptions,
    found: &mut Vec<DiagnosticRecord>,
    seen: &mut Vec<String>,
) {
    for decl in &definition.uses {
        let Some(resolved) = &decl.resolved else {
            continue;
        };
        let namespace = definition.names.resolve(decl.namespace);
        if !seen.contains(&decl.path) {
            seen.push(decl.path.clone());
            if let Ok(located) = find(options, &decl.path, namespace, false)
                && let Some(pin) = &located.pin
                && located.entry.digest() != Ok(pin.as_str())
            {
                let digest = match located.entry.digest() {
                    Ok(digest) => digest.to_owned(),
                    Err(reason) => format!("no digest ({reason})"),
                };
                let source = located.entry.source.clone();
                let drift = record(
                    USE_DIGEST_DRIFT,
                    &[namespace, &source, pin, &located.target, &digest],
                    ORIGIN,
                )
                .with_fact("source", json!(source))
                .with_fact("namespace", json!(namespace))
                .with_fact("pinned", json!(pin))
                .with_fact("digest", json!(digest))
                .with_fact("target", json!(located.target));
                found.push(drift);
            }
        }
        check_into(&resolved.definition, options, found, seen);
    }
}

/// Every resolved use of `definition`, transitively, depth first in
/// declaration order: its namespace path (`a`, then `a.b` for a use of
/// the used schema), the use, and its resolution.
pub fn resolved_uses(
    definition: &Definition,
) -> Vec<(
    String,
    &crate::definition::UseDecl,
    &crate::definition::ResolvedUse,
)> {
    let mut out = Vec::new();
    walk(definition, "", &mut out);
    out
}

fn walk<'d>(
    definition: &'d Definition,
    prefix: &str,
    out: &mut Vec<(
        String,
        &'d crate::definition::UseDecl,
        &'d crate::definition::ResolvedUse,
    )>,
) {
    for decl in &definition.uses {
        let Some(resolved) = &decl.resolved else {
            continue;
        };
        let namespace = definition.names.resolve(decl.namespace);
        let path = if prefix.is_empty() {
            namespace.to_owned()
        } else {
            format!("{prefix}.{namespace}")
        };
        out.push((path.clone(), decl, resolved));
        walk(&resolved.definition, &path, out);
    }
}

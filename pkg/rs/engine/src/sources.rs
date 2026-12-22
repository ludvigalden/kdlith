//! The source set of one reading: registered and declared trees,
//! overrides applied by layer, origin trees located in the store on
//! first use; and the sources verb's reports. kdlith never fetches.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use kdlith_diagnostic::DiagnosticRecord;
use kdlith_model::{SourceKind, SourceSet, SourceUse};
use kdlith_runtime::{HostFs, NormPath, SourceFs, stable_hash, stable_hash_step};
use serde_json::{Value as Json, json};

use crate::diag::{
    SOURCE_INTEGRITY, SOURCE_INVALID, SOURCE_NOT_MATERIALISED, SOURCE_OVERRIDDEN, SOURCE_UNKNOWN,
    SOURCE_UNPINNED, record,
};
use crate::digest::{digest_tree, files_digest, set_fingerprint};
use crate::locations::{
    LocalRoot, SourceTree, Sources, admit_tree, is_source_name, open_dir, portable,
};
use crate::manifest::{
    Declared, Layer, Override, SourceOrigin, Spot, describe_origin, origin_key, read_lock,
    read_lock_text, read_manifest, read_overrides,
};

/// A named source as a reading resolves against it.
pub(crate) enum Tree {
    /// The directory as the host backing located it, and the tree.
    Dir(PathBuf, Arc<dyn SourceFs>),
    /// The embedded files, and the tree serving them.
    Embedded(BTreeMap<String, Rc<str>>, Arc<dyn SourceFs>),
    /// A tree the store holds, located on the source's first use.
    Origin(Rc<OriginTree>),
}

/// A located store tree: its directory and the tree.
type Located = (PathBuf, Arc<dyn SourceFs>);

/// One named source of the set.
pub(crate) struct Entry {
    pub(crate) tree: Tree,
    /// Where the sources manifest declares it; `None` for a source the
    /// host registers.
    spot: Option<Spot>,
    /// The origin the manifest declares, kept when an override replaces
    /// its tree.
    origin: Option<Rc<OriginTree>>,
    overridden: Option<(Layer, String)>,
    /// The kind the source is declared as, kept when an override
    /// replaces its tree.
    declared: SourceKind,
    /// The identity of the tree a reading reads, computed on first ask.
    identity: OnceCell<Result<String, String>>,
    /// Declared by a `kdlith.lock`, not the sources manifest.
    pub(crate) locked: bool,
    /// The pin a `kdlith.lock` declares for the name of a source the
    /// host registers: a use reading that source checks the registered
    /// tree at `host_path` against it.
    host_pin: Option<String>,
    /// The origin `path` of that entry of the lock.
    host_path: Option<String>,
}

/// An origin source's tree in the store.
pub(crate) struct OriginTree {
    origin: SourceOrigin,
    pinned: Option<String>,
    /// Its path under the store: `sha256/<hex>` when pinned, else
    /// `origin/<key>`.
    relative: String,
    store: Option<PathBuf>,
    located: OnceCell<Result<Located, Box<DiagnosticRecord>>>,
}

impl OriginTree {
    fn new(origin: SourceOrigin, pinned: Option<String>, store: Option<&Path>) -> Self {
        let relative = match pinned.as_deref().and_then(|p| p.strip_prefix("sha256:")) {
            Some(hex) => format!("sha256/{hex}"),
            None => format!("origin/{}", origin_key(&origin)),
        };
        Self {
            origin,
            pinned,
            relative,
            store: store.map(Path::to_path_buf),
            located: OnceCell::new(),
        }
    }

    /// The store path as messages show it.
    fn target(&self) -> String {
        match &self.store {
            Some(store) => store.join(&self.relative).display().to_string(),
            None => format!("<store>/{}", self.relative),
        }
    }

    /// The tree's canonical directory, checked once against its pin:
    /// absent is `KDLITH-LOC006`, a digest other than the pin
    /// `KDLITH-LOC007`.
    fn locate(
        &self,
        host: &dyn HostFs,
        name: &str,
        origin: &str,
    ) -> Result<(), Box<DiagnosticRecord>> {
        match self.located.get_or_init(|| self.check(host, name, origin)) {
            Ok(_) => Ok(()),
            Err(failure) => Err(failure.clone()),
        }
    }

    fn check(
        &self,
        host: &dyn HostFs,
        name: &str,
        origin: &str,
    ) -> Result<Located, Box<DiagnosticRecord>> {
        let target = self.target();
        let absent = |reason: &str| {
            let fetch = format!(
                "Fetch {} into {target}{}; kdlith sources plan lists every origin with its target",
                describe_origin(&self.origin),
                self.pinned
                    .as_deref()
                    .map(|pin| format!(" (its tree must digest to {pin})"))
                    .unwrap_or_default(),
            );
            Box::new(
                record(SOURCE_NOT_MATERIALISED, &[name, &target, reason], origin)
                    .with_correction(fetch),
            )
        };
        let Some(store) = &self.store else {
            return Err(absent("no store is given (--store DIR)"));
        };
        let (dir, tree) = open_dir(host, &store.join(&self.relative))
            .map_err(|_| absent("the store holds no tree there"))?;
        if let Some(pinned) = &self.pinned {
            let digest = digest_tree(tree.as_ref(), &NormPath::root())
                .unwrap_or_else(|reason| format!("no digest ({reason})"));
            if &digest != pinned {
                return Err(Box::new(record(
                    SOURCE_INTEGRITY,
                    &[name, pinned, &target, &digest],
                    origin,
                )));
            }
        }
        Ok((dir, tree))
    }
}

/// What a reading's source set is made from.
pub(crate) struct SourceInputs<'a> {
    pub(crate) host: Arc<dyn HostFs>,
    pub(crate) root: Option<&'a Path>,
    pub(crate) registered: &'a [(String, SourceTree)],
    pub(crate) manifest: Option<&'a Path>,
    pub(crate) overlay: Option<&'a Path>,
    pub(crate) overrides: &'a [(String, PathBuf)],
    pub(crate) store: Option<&'a Path>,
    pub(crate) lock: Option<&'a Path>,
}

/// A tree opened for reading, or why it could not be.
pub(crate) type Opened = Result<Arc<dyn SourceFs>, String>;

impl Sources {
    /// Validate the project root, the registered sources, the sources
    /// manifest, and every override, each failure reported before any
    /// document is read (`KDLITH-LOC005`); then apply the overrides, the
    /// most local layer winning, each reported (`KDLITH-LOC009`) among
    /// the returned warnings.
    pub(crate) fn admit(
        inputs: &SourceInputs<'_>,
        origin: &str,
    ) -> Result<(Self, Vec<DiagnosticRecord>), Vec<DiagnosticRecord>> {
        let mut failures = Vec::new();
        let spelled = inputs
            .root
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let host = inputs.host.clone();
        let canonical = match open_dir(host.as_ref(), &spelled) {
            Ok(located) => Some(located),
            Err(reason) => {
                let subject = "(project root)";
                failures.push(record(SOURCE_INVALID, &[subject, &reason], origin));
                None
            }
        };
        let mut named: BTreeMap<String, Entry> = BTreeMap::new();
        for (name, tree) in inputs.registered {
            let reason = if !is_source_name(name) {
                Some("the name is not a non-empty kebab name".to_owned())
            } else if named.contains_key(name) {
                Some("the source is registered more than once".to_owned())
            } else {
                match admit_tree(host.as_ref(), name, tree) {
                    Ok(tree) => {
                        named.insert(name.clone(), Entry::new(tree, None, None));
                        None
                    }
                    Err(reason) => Some(reason),
                }
            };
            if let Some(reason) = reason {
                failures.push(record(SOURCE_INVALID, &[name, &reason], origin));
            }
        }
        let mut overrides: Vec<Override> = Vec::new();
        if let Some(path) = inputs.manifest {
            match read_manifest(host.as_ref(), path, origin) {
                Ok(manifest) => {
                    for decl in manifest.sources {
                        let entry = match named.get(&decl.name) {
                            Some(entry) if entry.spot.is_none() => {
                                Err("the host registers this name; replace it with an override"
                                    .to_owned())
                            }
                            Some(_) => Err("the source is declared more than once".to_owned()),
                            None => match decl.declared {
                                Declared::Dir(dir) => {
                                    open_dir(host.as_ref(), &dir).map(|(dir, tree)| {
                                        Entry::new(
                                            Tree::Dir(dir, tree),
                                            Some(decl.spot.clone()),
                                            None,
                                        )
                                    })
                                }
                                Declared::Origin { origin, pinned } => {
                                    let tree =
                                        Rc::new(OriginTree::new(origin, pinned, inputs.store));
                                    Ok(Entry::new(
                                        Tree::Origin(tree.clone()),
                                        Some(decl.spot.clone()),
                                        Some(tree),
                                    ))
                                }
                            },
                        };
                        match entry {
                            Ok(entry) => {
                                named.insert(decl.name, entry);
                            }
                            Err(reason) => failures.push(decl.spot.locate(record(
                                SOURCE_INVALID,
                                &[&decl.name, &reason],
                                origin,
                            ))),
                        }
                    }
                    overrides.extend(manifest.overrides);
                }
                Err(records) => failures.extend(records),
            }
        }
        if let Some(path) = inputs.lock {
            match read_lock(host.as_ref(), path, origin) {
                Ok(declared) => {
                    for decl in declared {
                        let Declared::Origin {
                            origin: tree,
                            pinned,
                        } = decl.declared
                        else {
                            continue;
                        };
                        let reason = match named.get_mut(&decl.name) {
                            // A name the host registers is that source,
                            // checked against the lock's pin where a use
                            // reads it.
                            Some(entry) if entry.spot.is_none() => {
                                entry.host_pin = pinned;
                                entry.host_path = tree.path.clone();
                                continue;
                            }
                            Some(entry) if entry.locked => "the source is declared more than once",
                            Some(_) => {
                                "the source is declared in both kdlith.lock and the sources manifest"
                            }
                            None => {
                                let tree = Rc::new(OriginTree::new(tree, pinned, inputs.store));
                                let mut entry = Entry::new(
                                    Tree::Origin(tree.clone()),
                                    Some(decl.spot.clone()),
                                    Some(tree),
                                );
                                entry.locked = true;
                                named.insert(decl.name, entry);
                                continue;
                            }
                        };
                        failures.push(decl.spot.locate(record(
                            SOURCE_INVALID,
                            &[&decl.name, reason],
                            origin,
                        )));
                    }
                }
                Err(records) => failures.extend(records),
            }
        }
        if let Some(path) = inputs.overlay {
            match read_overrides(host.as_ref(), path, origin) {
                Ok(found) => overrides.extend(found),
                Err(records) => failures.extend(records),
            }
        }
        overrides.extend(inputs.overrides.iter().map(|(name, dir)| Override {
            name: name.clone(),
            dir: dir.clone(),
            written: dir.display().to_string(),
            layer: Layer::Cli,
            spot: None,
        }));
        let mut layered: BTreeMap<String, Vec<(Override, Located)>> = BTreeMap::new();
        let mut seen = HashSet::new();
        for found in overrides {
            let reason = if !is_source_name(&found.name) {
                Err("the name is not a non-empty kebab name".to_owned())
            } else if !named.contains_key(&found.name) {
                Err("the override names no declared source; declare it with source".to_owned())
            } else if !seen.insert((found.name.clone(), found.layer)) {
                Err(format!(
                    "the source is overridden more than once in the {} layer",
                    found.layer.name()
                ))
            } else {
                open_dir(host.as_ref(), &found.dir)
            };
            match reason {
                Ok(dir) => layered
                    .entry(found.name.clone())
                    .or_default()
                    .push((found, dir)),
                Err(reason) => {
                    let failure = record(SOURCE_INVALID, &[&found.name, &reason], origin);
                    failures.push(match &found.spot {
                        Some(spot) => spot.locate(failure),
                        None => failure,
                    });
                }
            }
        }
        let Some((canonical, root)) = canonical.filter(|_| failures.is_empty()) else {
            return Err(failures);
        };
        let mut warnings = Vec::new();
        for (name, mut found) in layered {
            found.sort_by_key(|entry| std::cmp::Reverse(entry.0.layer));
            let mut found = found.into_iter();
            let Some((winner, dir)) = found.next() else {
                continue;
            };
            let shadowed: Vec<Override> = found.map(|(shadowed, _)| shadowed).collect();
            let Some(entry) = named.get_mut(&name) else {
                continue;
            };
            let declared = entry.identity();
            entry.tree = Tree::Dir(dir.0, dir.1);
            entry.overridden = Some((winner.layer, winner.written.clone()));
            warnings.push(overridden(&name, &winner, &declared, &shadowed, origin));
        }
        Ok((
            Self {
                fingerprint: fingerprint(&canonical, &named),
                root: Rc::new(LocalRoot::project(canonical, root)),
                host,
                named,
                used: RefCell::new(BTreeSet::new()),
                anchored: RefCell::new(BTreeMap::new()),
            },
            warnings,
        ))
    }

    /// Whether the set holds a source called `name`.
    pub(crate) fn holds(&self, name: &str) -> bool {
        self.named.contains_key(name)
    }

    /// Locate the source `name` for use: an origin tree is found in the
    /// store and checked against its pin on its first use. Each use is
    /// recorded for the unpinned-source notes.
    pub(crate) fn enter(&self, name: &str, origin: &str) -> Result<(), Box<DiagnosticRecord>> {
        let Some(entry) = self.named.get(name) else {
            return Ok(());
        };
        if let Tree::Origin(tree) = &entry.tree {
            tree.locate(self.host.as_ref(), name, origin)?;
        }
        self.used.borrow_mut().insert(name.to_owned());
        Ok(())
    }

    /// The tree backing `name`, once located.
    pub(crate) fn view(&self, name: &str) -> Option<Arc<dyn SourceFs>> {
        match &self.named.get(name)?.tree {
            Tree::Dir(_, tree) | Tree::Embedded(_, tree) => Some(tree.clone()),
            Tree::Origin(tree) => match tree.located.get()? {
                Ok((_, tree)) => Some(tree.clone()),
                Err(_) => None,
            },
        }
    }

    /// One `KDLITH-LOC010` note per unpinned origin source of the
    /// manifest the reading used, in name order, each with the tree's
    /// digest: the value to pin it by. A dir source is never noted, since
    /// it takes no pin and its tree is the manifest's own to version.
    /// Sources the host registers and overridden sources are exempt; an
    /// override is already a warning.
    pub(crate) fn unpinned_notes(&self, origin: &str) -> Vec<DiagnosticRecord> {
        let used = self.used.borrow();
        used.iter()
            .filter_map(|name| {
                let entry = self.named.get(name)?;
                let spot = entry.spot.as_ref()?;
                if entry.overridden.is_some() {
                    return None;
                }
                let kind = match &entry.tree {
                    Tree::Origin(tree) if tree.pinned.is_none() => {
                        tree.located.get()?.as_ref().ok()?;
                        "origin"
                    }
                    _ => return None,
                };
                let digest = entry
                    .read_identity()
                    .map_or_else(|reason| format!("none ({reason})"), str::to_owned);
                let note = record(SOURCE_UNPINNED, &[name, kind, &digest], origin)
                    .with_fact("source", json!(name))
                    .with_fact("kind", json!(kind))
                    .with_fact("digest", json!(digest));
                Some(spot.locate(note))
            })
            .collect()
    }
}

impl Sources {
    /// Whether source `name` is an origin the store holds.
    pub(crate) fn is_origin(&self, name: &str) -> bool {
        matches!(
            self.named.get(name).map(|entry| &entry.tree),
            Some(Tree::Origin(_))
        )
    }

    /// The pin origin source `name` is declared with.
    pub(crate) fn pin_of(&self, name: &str) -> Option<String> {
        self.named.get(name)?.origin.as_ref()?.pinned.clone()
    }

    /// The pin the lock declares for `name`, a source the host
    /// registers.
    pub(crate) fn host_pin(&self, name: &str) -> Option<String> {
        self.named.get(name)?.host_pin.clone()
    }

    /// The path the lock's entry for `name`, a source the host registers,
    /// gives its origin: where its pin covers the registered tree, and
    /// where a use reads it.
    pub(crate) fn host_path(&self, name: &str) -> Option<String> {
        self.named.get(name)?.host_path.clone()
    }

    /// Origin source `name`'s tree at its unpinned store path,
    /// `origin/<key>`, read past any pin, with the path as messages show
    /// it; `None` for a source that is not an origin.
    pub(crate) fn unpinned_tree(&self, name: &str) -> Option<(String, Opened)> {
        let tree = self.named.get(name)?.origin.as_ref()?;
        let relative = format!("origin/{}", origin_key(&tree.origin));
        let Some(store) = &tree.store else {
            return Some((
                format!("<store>/{relative}"),
                Err("no store is given (--store DIR)".to_owned()),
            ));
        };
        let dir = store.join(&relative);
        let opened = open_dir(self.host.as_ref(), &dir).map(|(_, tree)| tree);
        Some((dir.display().to_string(), opened))
    }
}

impl Sources {
    /// Each named source the reading used, by name, with the identity of
    /// the tree it read (`none` when the tree can have none).
    pub(crate) fn used_identities(&self) -> BTreeMap<String, String> {
        let used = self.used.borrow();
        used.iter()
            .filter_map(|name| {
                let entry = self.named.get(name)?;
                let identity = entry.read_identity().unwrap_or("none");
                Some((name.clone(), identity.to_owned()))
            })
            .collect()
    }

    /// The source-set fingerprint of the named sources the reading used;
    /// `None` when it used none.
    pub(crate) fn used_fingerprint(&self) -> Option<String> {
        let used = self.used_identities();
        (!used.is_empty()).then(|| {
            set_fingerprint(
                used.iter()
                    .map(|(name, identity)| (name.as_str(), identity.as_str())),
            )
        })
    }

    /// The identity source `name` reads now, entering it as a reading
    /// would; `None` when the set holds no such source or it cannot be
    /// entered.
    pub(crate) fn identity_of(&self, name: &str, origin: &str) -> Option<String> {
        let entry = self.named.get(name)?;
        self.enter(name, origin).ok()?;
        Some(entry.read_identity().unwrap_or("none").to_owned())
    }

    /// The reading's sources item: the local source first when the
    /// reading read a document from it, with `local` the identity of the
    /// documents it read, then every named source it used, by name.
    pub(crate) fn source_set(&self, local: Option<String>) -> SourceSet {
        let mut sources = Vec::new();
        if let Some(identity) = local {
            sources.push(SourceUse::new(None, SourceKind::Local, Some(identity)));
        }
        let used = self.used.borrow();
        for name in used.iter() {
            if let Some(entry) = self.named.get(name) {
                sources.push(entry.usage(name));
            }
        }
        drop(used);
        SourceSet::new(sources, self.used_fingerprint())
    }
}

impl Entry {
    fn new(tree: Tree, spot: Option<Spot>, origin: Option<Rc<OriginTree>>) -> Self {
        let declared = match (&origin, &tree) {
            (Some(_), _) => SourceKind::Origin,
            (None, Tree::Embedded(..)) => SourceKind::Embedded,
            _ => SourceKind::Dir,
        };
        Self {
            tree,
            spot,
            origin,
            overridden: None,
            declared,
            identity: OnceCell::new(),
            locked: false,
            host_pin: None,
            host_path: None,
        }
    }

    /// The identity of the tree a reading reads: an origin's pin once
    /// its tree is checked against it, else the tree's canonical digest
    /// (an embedded source's is its build digest). An origin the store
    /// does not hold has none.
    fn read_identity(&self) -> Result<&str, &str> {
        let identity = self.identity.get_or_init(|| match &self.tree {
            Tree::Dir(_, tree) => digest_tree(tree.as_ref(), &NormPath::root()),
            Tree::Embedded(files, _) => files_digest(
                files
                    .iter()
                    .map(|(key, text)| (key.as_str(), text.as_bytes())),
            ),
            Tree::Origin(tree) => match tree.located.get() {
                Some(Ok((_, located))) => match &tree.pinned {
                    Some(pinned) => Ok(pinned.clone()),
                    None => digest_tree(located.as_ref(), &NormPath::root()),
                },
                _ => Err("the store holds no checked tree".to_owned()),
            },
        });
        identity.as_deref().map_err(String::as_str)
    }

    /// The entry as the reading's sources item reports it.
    fn usage(&self, name: &str) -> SourceUse {
        let pinned = self.overridden.is_none()
            && match &self.tree {
                Tree::Embedded(..) => true,
                Tree::Origin(tree) => tree.pinned.is_some(),
                Tree::Dir(..) => false,
            };
        let identity = self.read_identity().ok().map(str::to_owned);
        let mut usage =
            SourceUse::new(Some(name.to_owned()), self.declared, identity).pinned(pinned);
        if let Some(origin) = &self.origin {
            usage = usage.with_origin(origin.origin.clone());
        }
        if let Some((layer, directory)) = &self.overridden {
            usage = usage.overridden_by(layer.name(), directory.clone());
        }
        usage
    }

    /// What an override displaces, as `KDLITH-LOC009` names it.
    fn identity(&self) -> String {
        match &self.tree {
            Tree::Embedded(files, _) => {
                let files = files
                    .iter()
                    .map(|(key, text)| (key.as_str(), text.as_bytes()));
                match files_digest(files) {
                    Ok(digest) => format!("embedded {digest}"),
                    Err(_) => "embedded".to_owned(),
                }
            }
            Tree::Origin(tree) => match &tree.pinned {
                Some(pinned) => format!("pinned {pinned}"),
                None => "unpinned".to_owned(),
            },
            Tree::Dir(..) => "unpinned".to_owned(),
        }
    }

    fn kind(&self) -> &'static str {
        match (&self.origin, &self.tree) {
            (Some(_), _) => "origin",
            (None, Tree::Embedded(..)) => "embedded",
            _ => "dir",
        }
    }

    /// The digest of the tree a reading reads: the override's, else the
    /// declared tree's; `None` for an origin the store does not hold.
    fn digest(&self, host: &dyn HostFs) -> Option<Result<String, String>> {
        Some(match &self.tree {
            Tree::Dir(_, tree) => digest_tree(tree.as_ref(), &NormPath::root()),
            Tree::Embedded(files, _) => files_digest(
                files
                    .iter()
                    .map(|(key, text)| (key.as_str(), text.as_bytes())),
            ),
            Tree::Origin(tree) => {
                let store = tree.store.as_ref()?;
                let (_, located) = open_dir(host, &store.join(&tree.relative)).ok()?;
                digest_tree(located.as_ref(), &NormPath::root())
            }
        })
    }
}

/// The `KDLITH-LOC009` warning of one applied override.
fn overridden(
    name: &str,
    winner: &Override,
    declared: &str,
    shadowed: &[Override],
    origin: &str,
) -> DiagnosticRecord {
    let displaced = if shadowed.is_empty() {
        String::new()
    } else {
        let each: Vec<String> = shadowed
            .iter()
            .map(|o| format!("the {} override {}", o.layer.name(), o.written))
            .collect();
        format!("; it displaces {}", each.join(" and "))
    };
    let warning = record(
        SOURCE_OVERRIDDEN,
        &[
            name,
            &winner.written,
            winner.layer.name(),
            declared,
            &displaced,
        ],
        origin,
    )
    .with_fact("source", json!(name))
    .with_fact("layer", json!(winner.layer.name()))
    .with_fact("declared", json!(declared))
    .with_fact("directory", json!(winner.written))
    .with_fact(
        "shadowed",
        Json::Array(
            shadowed
                .iter()
                .map(|o| json!({"layer": o.layer.name(), "directory": o.written}))
                .collect(),
        ),
    );
    match &winner.spot {
        Some(spot) => spot.locate(warning),
        None => warning,
    }
}

fn fingerprint(root: &Path, named: &BTreeMap<String, Entry>) -> u64 {
    let mut hash = stable_hash(portable(root.as_os_str()).as_bytes());
    for (name, entry) in named {
        hash = stable_hash_step(hash, b"\0");
        hash = stable_hash_step(hash, name.as_bytes());
        match &entry.tree {
            Tree::Dir(path, _) => {
                hash = stable_hash_step(hash, b"\0dir\0");
                hash = stable_hash_step(hash, portable(path.as_os_str()).as_bytes());
            }
            Tree::Embedded(files, _) => {
                hash = stable_hash_step(hash, b"\0embedded");
                for (key, text) in files {
                    hash = stable_hash_step(hash, b"\0");
                    hash = stable_hash_step(hash, key.as_bytes());
                    let length = u64::try_from(text.len()).unwrap_or(u64::MAX);
                    hash = stable_hash_step(hash, &length.to_le_bytes());
                    hash = stable_hash_step(hash, text.as_bytes());
                }
            }
            Tree::Origin(tree) => {
                hash = stable_hash_step(hash, b"\0origin\0");
                hash = stable_hash_step(hash, tree.target().as_bytes());
            }
        }
    }
    hash
}

/// What one `kdlith sources` subcommand reports: its lines, and the
/// diagnostics deciding its exit.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct SourcesReport {
    pub lines: Vec<Json>,
    pub records: Vec<DiagnosticRecord>,
}

/// The fetch plan: every origin the sources manifest declares, in name
/// order, with its origin, its pin or `false`, its path under the
/// store, and whether the store holds a tree there.
pub fn plan_sources(options: &crate::ReadOptions) -> Result<SourcesReport, Vec<DiagnosticRecord>> {
    let (sources, warnings) = Sources::admit(&options.source_inputs(), ORIGIN)?;
    let lines = origins(&sources)
        .map(|(name, tree)| {
            let materialised = tree.store.as_ref().is_some_and(|store| {
                open_dir(sources.host.as_ref(), &store.join(&tree.relative)).is_ok()
            });
            json!({
                "source": name,
                "origin": tree.origin,
                "pinned": pin(tree),
                "target": tree.relative,
                "materialised": materialised,
            })
        })
        .collect();
    Ok(SourcesReport {
        lines,
        records: warnings,
    })
}

/// Re-hash every origin tree in the store: one line per origin, in name
/// order, with its status — `verified`, `mismatch` (`KDLITH-LOC007`),
/// `unpinned` (materialised, with no pin to check), or `absent`
/// (`KDLITH-LOC006`).
pub fn verify_sources(
    options: &crate::ReadOptions,
) -> Result<SourcesReport, Vec<DiagnosticRecord>> {
    let (sources, mut records) = Sources::admit(&options.source_inputs(), ORIGIN)?;
    let mut lines = Vec::new();
    for (name, tree) in origins(&sources) {
        let checked = OriginTree::new(
            tree.origin.clone(),
            tree.pinned.clone(),
            tree.store.as_deref(),
        );
        let (status, digest) = match checked.check(sources.host.as_ref(), name, ORIGIN) {
            Ok((_, located)) => {
                let digest = digest_tree(located.as_ref(), &NormPath::root()).ok();
                (
                    if tree.pinned.is_some() {
                        "verified"
                    } else {
                        "unpinned"
                    },
                    digest,
                )
            }
            Err(failure) => {
                let mismatch = failure.code == SOURCE_INTEGRITY;
                let digest = tree.store.as_ref().filter(|_| mismatch).and_then(|store| {
                    let (_, located) =
                        open_dir(sources.host.as_ref(), &store.join(&tree.relative)).ok()?;
                    digest_tree(located.as_ref(), &NormPath::root()).ok()
                });
                records.push(*failure);
                (if mismatch { "mismatch" } else { "absent" }, digest)
            }
        };
        lines.push(json!({
            "source": name,
            "target": tree.relative,
            "pinned": pin(tree),
            "status": status,
            "digest": digest,
        }));
    }
    Ok(SourcesReport { lines, records })
}

/// Every source of the set, in name order: its kind, who declares it,
/// its pin or `false`, the digest of the tree a reading would read (the
/// pinning aid; `null` for an origin the store does not hold), and the
/// override replacing it, if any.
pub fn list_sources(options: &crate::ReadOptions) -> Result<SourcesReport, Vec<DiagnosticRecord>> {
    let (sources, mut records) = Sources::admit(&options.source_inputs(), ORIGIN)?;
    let mut lines = Vec::new();
    for (name, entry) in &sources.named {
        let digest = match entry.digest(sources.host.as_ref()) {
            Some(Ok(digest)) => Json::String(digest),
            Some(Err(reason)) => {
                records.push(record(
                    SOURCE_INVALID,
                    &[name, &format!("its tree has no digest: {reason}")],
                    ORIGIN,
                ));
                Json::Null
            }
            None => Json::Null,
        };
        let pinned = match (&entry.origin, &entry.tree) {
            (Some(tree), _) => pin(tree),
            (None, Tree::Embedded(..)) => digest.clone(),
            _ => Json::Bool(false),
        };
        let overridden = match &entry.overridden {
            Some((layer, directory)) => json!({"layer": layer.name(), "directory": directory}),
            None => Json::Bool(false),
        };
        lines.push(json!({
            "source": name,
            "kind": entry.kind(),
            "declared": match (&entry.spot, entry.locked) {
                (_, true) => "lock",
                (Some(_), false) => "manifest",
                (None, false) => "host",
            },
            "pinned": pinned,
            "digest": digest,
            "overridden": overridden,
        }));
    }
    Ok(SourcesReport { lines, records })
}

/// One source of a reading's source set, as a host that resolves it
/// outside a reading sees it: the kind it is declared as, the origin it
/// declares, and the directory an override replaces its tree with.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct DeclaredSource {
    /// `origin`, `dir`, or `embedded`: the declared kind, which an
    /// override does not change.
    pub kind: &'static str,
    /// The declared origin; `None` unless the kind is `origin`.
    pub origin: Option<SourceOrigin>,
    /// The canonical directory of the override that applies, if any.
    pub overridden: Option<PathBuf>,
}

/// The source `name` of the set `options` name, with the admission
/// warnings (each override's `KDLITH-LOC009`). An unknown name is
/// `KDLITH-LOC003` at `$name/<subject>`. Nothing is fetched.
pub fn declared_source(
    options: &crate::ReadOptions,
    name: &str,
    subject: &str,
) -> Result<(DeclaredSource, Vec<DiagnosticRecord>), Vec<DiagnosticRecord>> {
    let (sources, warnings) = Sources::admit(&options.source_inputs(), ORIGIN)?;
    let Some(entry) = sources.named.get(name) else {
        let known: Vec<&str> = sources.named.keys().map(String::as_str).collect();
        let reason = if known.is_empty() {
            "the source set holds no named sources".to_owned()
        } else {
            format!("the source set holds {}", known.join(", "))
        };
        let location = format!("${name}/{subject}");
        return Err(vec![record(
            SOURCE_UNKNOWN,
            &[&location, name, &reason],
            ORIGIN,
        )]);
    };
    let overridden = match (&entry.overridden, &entry.tree) {
        (Some(_), Tree::Dir(dir, _)) => Some(dir.clone()),
        _ => None,
    };
    let source = DeclaredSource {
        kind: entry.kind(),
        origin: entry.origin.as_ref().map(|tree| tree.origin.clone()),
        overridden,
    };
    Ok((source, warnings))
}

/// What `kdlith sources lock` came to: one line per origin of the lock,
/// the lock's path, and its new text when a pin changed (`None` when
/// every pin stands, so nothing is written).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct LockReport {
    pub report: SourcesReport,
    pub path: PathBuf,
    pub rewritten: Option<String>,
}

/// Pin every origin the lock `options` name declares to the digest of
/// its tree at its unpinned store path, `origin/<key>`, in name order:
/// `pinned` where it had no pin, `repinned` where the pin changes,
/// `unchanged` where it stands. Nothing is read from or written to
/// `sha256/`, and nothing is written at all: the new text is returned
/// for the caller to write, every byte but the pins kept. A tree the
/// store does not hold is `KDLITH-LOC006`, and any failure fails the
/// whole lock.
pub fn lock_sources(options: &crate::ReadOptions) -> Result<LockReport, Vec<DiagnosticRecord>> {
    let host = options.fs();
    let Some(path) = options.lock() else {
        return Err(vec![record(
            SOURCE_INVALID,
            &["kdlith.lock", "no lock is given (--lock FILE)"],
            ORIGIN,
        )]);
    };
    let shown = path.display().to_string();
    let text =
        crate::documents::read_host_text(host.as_ref(), path, &shown, "document size", ORIGIN)
            .map_err(|failure| vec![*failure])?;
    let mut declared = read_lock(host.as_ref(), path, ORIGIN)?;
    declared.sort_by(|a, b| a.name.cmp(&b.name));
    let parsed = crate::syntax::ParsedDocument::parse(shown.clone(), &text)
        .map_err(|failure| vec![*failure])?;
    let mut lines = Vec::new();
    let mut failures = Vec::new();
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    for decl in &declared {
        let Declared::Origin { origin, pinned } = &decl.declared else {
            continue;
        };
        let relative = format!("origin/{}", origin_key(origin));
        let digest = match options.store_dir() {
            None => Err((
                "<store>".to_owned(),
                "no store is given (--store DIR)".to_owned(),
            )),
            Some(store) => {
                let dir = store.join(&relative);
                let shown = dir.display().to_string();
                match open_dir(host.as_ref(), &dir) {
                    Err(_) => Err((shown, "the store holds no tree there".to_owned())),
                    Ok((_, tree)) => digest_tree(tree.as_ref(), &NormPath::root())
                        .map_err(|reason| (shown, format!("its tree has no digest: {reason}"))),
                }
            }
        };
        let digest = match digest {
            Ok(digest) => digest,
            Err((target, reason)) => {
                let fetch = format!(
                    "Fetch {} into {target}; kdlith sources plan lists every origin with its target",
                    describe_origin(origin),
                );
                failures.push(
                    decl.spot.locate(
                        record(
                            SOURCE_NOT_MATERIALISED,
                            &[&decl.name, &target, &reason],
                            ORIGIN,
                        )
                        .with_correction(fetch),
                    ),
                );
                continue;
            }
        };
        let status = match pinned {
            Some(previous) if *previous == digest => "unchanged",
            Some(_) => "repinned",
            None => "pinned",
        };
        if status != "unchanged" {
            match pin_edit(&parsed, &decl.name, &digest) {
                Some(edit) => edits.push(edit),
                None => failures.push(decl.spot.locate(record(
                    SOURCE_INVALID,
                    &[&decl.name, "its origin node cannot be found to pin"],
                    ORIGIN,
                ))),
            }
        }
        let previous = match pinned {
            Some(previous) => Json::String(previous.clone()),
            None => Json::Bool(false),
        };
        lines.push(json!({
            "source": decl.name,
            "target": relative,
            "pinned": digest,
            "previous": previous,
            "status": status,
        }));
    }
    if !failures.is_empty() {
        return Err(failures);
    }
    let rewritten = if edits.is_empty() {
        None
    } else {
        let mut out = text.clone();
        edits.sort_by_key(|edit| std::cmp::Reverse(edit.0));
        for (start, end, replacement) in edits {
            out.replace_range(start..end, &replacement);
        }
        verify_pins(path, &out, &declared, &lines)?;
        Some(out)
    };
    Ok(LockReport {
        report: SourcesReport {
            lines,
            records: Vec::new(),
        },
        path: path.to_path_buf(),
        rewritten,
    })
}

/// Read the rewritten lock `text` back and require that it declares the
/// same origins, each pinned as `lines` report: an edit that does not read
/// back as the lock it meant is refused, and nothing is written.
fn verify_pins(
    path: &Path,
    text: &str,
    declared: &[crate::manifest::Declaration],
    lines: &[Json],
) -> Result<(), Vec<DiagnosticRecord>> {
    let refuse = |reason: String| {
        vec![record(
            SOURCE_INVALID,
            &[
                &path.display().to_string(),
                &format!("the pinned lock does not read back ({reason}); nothing is written"),
            ],
            ORIGIN,
        )]
    };
    let mut reread = read_lock_text(path, text, ORIGIN).map_err(|records| {
        let reason = records
            .first()
            .map(|r| r.message.clone().unwrap_or_else(|| r.code.clone()))
            .unwrap_or_else(|| "it does not parse".to_owned());
        refuse(reason)
    })?;
    reread.sort_by(|a, b| a.name.cmp(&b.name));
    let names = |decls: &[crate::manifest::Declaration]| {
        decls
            .iter()
            .map(|decl| decl.name.clone())
            .collect::<Vec<_>>()
    };
    if names(&reread) != names(declared) {
        return Err(refuse("its sources differ".to_owned()));
    }
    for line in lines {
        let name = line["source"].as_str().unwrap_or_default();
        let want = line["pinned"].as_str();
        let found = reread
            .iter()
            .find(|decl| decl.name == name)
            .and_then(|decl| match &decl.declared {
                Declared::Origin { pinned, .. } => pinned.as_deref(),
                Declared::Dir(_) => None,
            });
        if found != want {
            return Err(refuse(format!("source {name} is not pinned as computed")));
        }
    }
    Ok(())
}

/// The edit pinning source `name` of the lock `parsed` to `digest`: its
/// `pinned` argument replaced, else one `pinned` line inserted after its
/// `origin` child at that child's indentation.
fn pin_edit(
    parsed: &crate::syntax::ParsedDocument,
    name: &str,
    digest: &str,
) -> Option<(usize, usize, String)> {
    let text = parsed.text();
    let root = parsed.nodes().first()?;
    let source = root.children.iter().find(|node| {
        node.name == "source"
            && matches!(node.args.first().map(|arg| &arg.value), Some(kdlith_model::Value::String(n)) if n == name)
    })?;
    let quoted = format!("\"{digest}\"");
    if let Some(pinned) = source.children.iter().find(|child| child.name == "pinned") {
        let arg = pinned.args.first()?;
        let (start, end) = (arg.span.start as usize, arg.span.end as usize);
        return Some((start, end, quoted));
    }
    let origin = source
        .children
        .iter()
        .find(|child| child.name == "origin")?;
    let start = origin.span.start as usize;
    let line_start = text[..start].rfind('\n').map_or(0, |at| at + 1);
    let indent = &text[line_start..start];
    let last = origin
        .props
        .iter()
        .map(|(_, scalar)| scalar.span.end as usize)
        .chain(origin.args.iter().map(|scalar| scalar.span.end as usize))
        .max()
        .unwrap_or(origin.span.end as usize);
    let mut line_end = text[last..].find('\n').map_or(text.len(), |at| last + at);
    let newline = if line_end > last && text.as_bytes()[line_end - 1] == b'\r' {
        line_end -= 1;
        "\r\n"
    } else {
        "\n"
    };
    // The origin alone on its line: a line of its own after it. Anything
    // else beside it on the line (`source probe { origin …; }`): the
    // pin joins the origin's line, after its last entry.
    let rest = text[last..line_end].trim();
    let alone = indent.chars().all(char::is_whitespace) && (rest.is_empty() || rest == ";");
    if !alone {
        return Some((last, last, format!("; pinned {quoted}")));
    }
    Some((
        line_end,
        line_end,
        format!("{newline}{indent}pinned {quoted}"),
    ))
}

const ORIGIN: &str = "sources-manifest";

fn origins(sources: &Sources) -> impl Iterator<Item = (&String, &OriginTree)> {
    sources
        .named
        .iter()
        .filter_map(|(name, entry)| Some((name, entry.origin.as_deref()?)))
}

fn pin(tree: &OriginTree) -> Json {
    match &tree.pinned {
        Some(pinned) => Json::String(pinned.clone()),
        None => Json::Bool(false),
    }
}

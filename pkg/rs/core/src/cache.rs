//! The compiled-schema cache: a definition compiled once is read in place
//! of being compiled again, in this process and, where the host names a
//! directory, in every later process of the same build.
//!
//! A load is keyed by everything it is a function of that is not read
//! from a file: the core's build ([`build_identity`]), what is loaded (the
//! seed, a meta-schema, or a schema under a meta-schema's key), the entry
//! paths or the in-memory documents with their texts, the extensions, the
//! scope, the use mode, and the reading options. What it reads from files
//! is proved instead: each load runs with its backings recorded, and the
//! tape of questions and answers is played back before a cached definition
//! is used (`record.rs`). A load whose inputs are all in memory asks
//! nothing and plays back nothing.
//!
//! A cached load gives the definition a compiled load gives, its advisory
//! diagnostics included; a load that fails is never cached, so it fails
//! as compiling fails, every time. An entry on disk that is unreadable,
//! damaged, of another build or another key, or stale is passed over and
//! replaced: it never decides a result.
//!
//! The disk cache is opt-in ([`SchemaCache::with_dir`]): the library writes
//! nowhere unless its host names where. The stored form is internal to
//! the build that wrote it and is not a contract.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use kdlith_diagnostic::DiagnosticRecord;
use kdlith_engine::{
    CheckScope, Definition, Extensions, HostFs, IMAGE_FORMAT, ReadOptions, Source, UseMode,
    default_host, image_layout,
};
use sha2::{Digest, Sha256};

use crate::record::{Host, Recorder, Tape};
use crate::store::{self, Refusal};

/// The identity of this build of the core: its version, the digest of the
/// sources a load runs through (when built from a kdlith checkout), the
/// target, and the image layout. A cache entry is read only by the build
/// whose identity wrote it.
pub fn build_identity() -> &'static str {
    static BUILD: OnceLock<String> = OnceLock::new();
    BUILD.get_or_init(|| {
        let mut hasher = Sha256::new();
        for part in [
            "kdlith-core",
            env!("CARGO_PKG_VERSION"),
            env!("KDLITH_CORE_SOURCES"),
            env!("KDLITH_CORE_TARGET"),
        ] {
            field(&mut hasher, part.as_bytes());
        }
        field(&mut hasher, &IMAGE_FORMAT.to_le_bytes());
        for line in image_layout() {
            field(&mut hasher, line.as_bytes());
        }
        store::hex(&hasher.finalize()[..16])
    })
}

/// A field of a digest, its length first, so two fields never read as one.
fn field(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

/// A compiled definition, shared, with the key it was loaded under: a
/// schema loaded under it names it by that key.
#[derive(Clone, Debug)]
pub struct Compiled {
    definition: Arc<Definition>,
    key: [u8; 32],
}

impl Compiled {
    pub fn definition(&self) -> &Definition {
        &self.definition
    }

    /// The definition, shared with the cache.
    pub fn shared(&self) -> Arc<Definition> {
        Arc::clone(&self.definition)
    }

    /// The definition, owned: moved out when nothing else holds it,
    /// copied otherwise.
    pub fn into_definition(self) -> Definition {
        Arc::unwrap_or_clone(self.definition)
    }
}

impl std::ops::Deref for Compiled {
    type Target = Definition;

    fn deref(&self) -> &Definition {
        &self.definition
    }
}

impl AsRef<Definition> for Compiled {
    fn as_ref(&self) -> &Definition {
        &self.definition
    }
}

/// What was loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Load {
    /// The canonical meta-schema, compiled from the documents the core
    /// embeds.
    Seed,
    /// A meta-schema read from its entry documents.
    MetaSchema,
    /// A schema read under a meta-schema.
    Schema,
}

impl Load {
    pub fn name(self) -> &'static str {
        match self {
            Load::Seed => "seed",
            Load::MetaSchema => "meta-schema",
            Load::Schema => "schema",
        }
    }
}

/// What happened to one load, as [`SchemaCache::observe`] reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Outcome {
    /// Served from this process's memory.
    Memory,
    /// Served from the cache directory.
    Disk,
    /// A stored entry was passed over.
    Refused(Refusal),
    /// The definition was compiled.
    Compiled,
    /// The compiled definition was written to the cache directory.
    Stored,
    /// The compiled definition cannot be cached, for the reason given.
    Uncacheable(&'static str),
    /// The entry could not be written, for the reason given; the load
    /// still succeeded.
    Unwritable(String),
}

/// One event of one load.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Event {
    pub load: Load,
    pub outcome: Outcome,
}

impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let load = self.load.name();
        match &self.outcome {
            Outcome::Memory => write!(f, "{load}: memory"),
            Outcome::Disk => write!(f, "{load}: disk"),
            Outcome::Refused(refusal) => write!(f, "{load}: refused {}", refusal.name()),
            Outcome::Compiled => write!(f, "{load}: compiled"),
            Outcome::Stored => write!(f, "{load}: stored"),
            Outcome::Uncacheable(reason) => write!(f, "{load}: uncacheable ({reason})"),
            Outcome::Unwritable(reason) => write!(f, "{load}: unwritable ({reason})"),
        }
    }
}

type Observer = Arc<dyn Fn(&Event) + Send + Sync>;

/// Loads definitions through the compiled-schema cache. Every instance
/// shares this process's memory; only one given a directory reads and
/// writes it.
#[derive(Clone, Default)]
pub struct SchemaCache {
    dir: Option<PathBuf>,
    observer: Option<Observer>,
}

impl fmt::Debug for SchemaCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SchemaCache")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

/// What this process compiled: a definition per key, with the tape that
/// proves it current.
struct Memo {
    definition: Arc<Definition>,
    tape: Arc<Tape>,
}

/// How many definitions the process keeps; past it the oldest goes.
const KEPT: usize = 64;

/// The definitions this process keeps, by key, and their keys in the
/// order they were kept.
#[derive(Default)]
struct Memory {
    memos: HashMap<[u8; 32], Memo>,
    order: Vec<[u8; 32]>,
}

fn memory() -> std::sync::MutexGuard<'static, Memory> {
    static MEMORY: OnceLock<Mutex<Memory>> = OnceLock::new();
    MEMORY
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

impl SchemaCache {
    /// A cache in this process's memory alone.
    pub fn new() -> Self {
        Self::default()
    }

    /// Also read and write compiled definitions under `dir`, one
    /// directory per build. Nothing is written unless a host names a
    /// directory: the library has no default.
    #[must_use]
    pub fn with_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.dir = Some(dir.into());
        self
    }

    /// Report every event of every load to `observer`.
    #[must_use]
    pub fn observe(mut self, observer: impl Fn(&Event) + Send + Sync + 'static) -> Self {
        self.observer = Some(Arc::new(observer));
        self
    }

    /// The directory this cache reads and writes, when it has one.
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Remove what other builds wrote under the directory, and say how
    /// many builds' entries went. Without a directory, nothing.
    pub fn prune(&self) -> std::io::Result<usize> {
        match &self.dir {
            Some(dir) => store::prune(dir, build_identity()),
            None => Ok(0),
        }
    }

    /// Forget what this process compiled.
    pub fn forget() {
        let mut memory = memory();
        memory.memos.clear();
        memory.order.clear();
    }

    /// The canonical meta-schema, as [`kdlith_schema_kdl::seed`] compiles
    /// it.
    pub fn seed(&self, extensions: &Extensions) -> Result<Compiled, Vec<DiagnosticRecord>> {
        let mut key = Key::new(Load::Seed);
        key.debug(extensions);
        self.obtain(Load::Seed, key.finish(), Replay::None, || {
            kdlith_schema_kdl::seed(extensions).map(|definition| (definition, Tape::default()))
        })
    }

    /// A meta-schema read from its entry documents, as
    /// [`kdlith_schema_kdl::load_meta_schema`] reads it.
    pub fn load_meta_schema(
        &self,
        entries: &[&Path],
        extensions: &Extensions,
        scope: CheckScope,
    ) -> Result<Compiled, Vec<DiagnosticRecord>> {
        let mut key = Key::new(Load::MetaSchema);
        key.debug(extensions);
        key.debug(&scope);
        key.paths(entries);
        self.obtain(Load::MetaSchema, key.finish(), Replay::Default, || {
            recorded(None, |_| {
                kdlith_schema_kdl::load_meta_schema(entries, extensions, scope)
            })
        })
    }

    /// A schema read from its entry documents under `meta_schema`, its
    /// uses resolved as `mode` says, as
    /// [`kdlith_schema_kdl::load_schema_with_uses`] reads it.
    pub fn load_schema_with_uses(
        &self,
        meta_schema: &Compiled,
        entries: &[&Path],
        extensions: &Extensions,
        scope: CheckScope,
        options: ReadOptions,
        mode: UseMode,
    ) -> Result<Compiled, Vec<DiagnosticRecord>> {
        let mut key = Key::new(Load::Schema);
        key.bytes(&meta_schema.key);
        key.debug(extensions);
        key.debug(&scope);
        key.debug(&mode);
        key.paths(entries);
        key.debug(&options);
        let replay = Replay::Reading(options.fs());
        self.obtain(Load::Schema, key.finish(), replay, || {
            recorded(Some(options), |options| {
                kdlith_schema_kdl::load_schema_with_uses(
                    meta_schema,
                    entries,
                    extensions,
                    scope,
                    options.unwrap_or_default(),
                    mode,
                )
            })
        })
    }

    /// A schema read from its entry documents under `meta_schema`, as
    /// [`kdlith_schema_kdl::load_schema_with`] reads it.
    pub fn load_schema(
        &self,
        meta_schema: &Compiled,
        entries: &[&Path],
        extensions: &Extensions,
        scope: CheckScope,
        options: ReadOptions,
    ) -> Result<Compiled, Vec<DiagnosticRecord>> {
        self.load_schema_with_uses(
            meta_schema,
            entries,
            extensions,
            scope,
            options,
            UseMode::Referenced,
        )
    }

    /// A schema read from documents held in memory under `meta_schema`,
    /// as [`kdlith_schema_kdl::load_schema_sources_with`] reads it: a
    /// schema whose documents and named sources are all in memory is
    /// cached by their texts alone.
    pub fn load_schema_sources(
        &self,
        meta_schema: &Compiled,
        sources: &[Source],
        extensions: &Extensions,
        scope: CheckScope,
        options: ReadOptions,
    ) -> Result<Compiled, Vec<DiagnosticRecord>> {
        let mut key = Key::new(Load::Schema);
        key.bytes(&meta_schema.key);
        key.debug(extensions);
        key.debug(&scope);
        key.debug(&UseMode::Referenced);
        key.sources(sources);
        key.debug(&options);
        let replay = Replay::Reading(options.fs());
        self.obtain(Load::Schema, key.finish(), replay, || {
            recorded(Some(options), |options| {
                kdlith_schema_kdl::load_schema_sources_with(
                    meta_schema,
                    sources,
                    extensions,
                    scope,
                    options.unwrap_or_default(),
                )
            })
        })
    }

    /// A schema read from its entry documents under the canonical
    /// meta-schema: what a generated crate's `load_with` does.
    pub fn load(
        &self,
        entries: &[&Path],
        extensions: &Extensions,
        scope: CheckScope,
        options: ReadOptions,
    ) -> Result<Compiled, Vec<DiagnosticRecord>> {
        let meta_schema = self.seed(extensions)?;
        self.load_schema(&meta_schema, entries, extensions, scope, options)
    }

    /// A schema read from documents held in memory under the canonical
    /// meta-schema: what a generated crate's `load_sources_with` does.
    pub fn load_sources(
        &self,
        sources: &[Source],
        extensions: &Extensions,
        scope: CheckScope,
        options: ReadOptions,
    ) -> Result<Compiled, Vec<DiagnosticRecord>> {
        let meta_schema = self.seed(extensions)?;
        self.load_schema_sources(&meta_schema, sources, extensions, scope, options)
    }

    fn report(&self, load: Load, outcome: Outcome) {
        if let Some(observer) = &self.observer {
            observer(&Event { load, outcome });
        }
    }

    /// The definition for `key`: from memory, from the directory, or
    /// compiled by `compile` and kept.
    fn obtain(
        &self,
        load: Load,
        key: [u8; 32],
        replay: Replay,
        compile: impl FnOnce() -> Result<(Definition, Tape), Vec<DiagnosticRecord>>,
    ) -> Result<Compiled, Vec<DiagnosticRecord>> {
        if let Some(definition) = self.remembered(&key, &replay) {
            self.report(load, Outcome::Memory);
            return Ok(Compiled { definition, key });
        }
        let path = self
            .dir
            .as_deref()
            .map(|dir| store::entry_path(dir, build_identity(), &key));
        if let Some(path) = &path {
            match self.stored(path, &key, &replay) {
                Ok(Some((definition, tape))) => {
                    self.report(load, Outcome::Disk);
                    let definition = Arc::new(definition);
                    remember(key, &definition, Arc::new(tape));
                    return Ok(Compiled { definition, key });
                }
                Ok(None) => {}
                Err(refusal) => self.report(load, Outcome::Refused(refusal)),
            }
        }
        let (definition, tape) = compile()?;
        self.report(load, Outcome::Compiled);
        let definition = Arc::new(definition);
        if let Some(reason) = uncacheable(&definition, &tape) {
            self.report(load, Outcome::Uncacheable(reason));
            return Ok(Compiled { definition, key });
        }
        if let Some(path) = &path {
            match definition.to_image() {
                Some(image) => {
                    debug_assert!(
                        Definition::from_image(&image).as_ref() == Some(&*definition),
                        "a definition reads back from its image as itself"
                    );
                    match store::write(path, build_identity(), &key, &tape, &image) {
                        Ok(()) => self.report(load, Outcome::Stored),
                        Err(error) => self.report(load, Outcome::Unwritable(error.to_string())),
                    }
                }
                None => self.report(load, Outcome::Uncacheable("no image")),
            }
        }
        remember(key, &definition, Arc::new(tape));
        Ok(Compiled { definition, key })
    }

    /// The definition this process compiled for `key`, when its tape
    /// still holds.
    fn remembered(&self, key: &[u8; 32], replay: &Replay) -> Option<Arc<Definition>> {
        let (definition, tape) = {
            let memory = memory();
            let memo = memory.memos.get(key)?;
            (Arc::clone(&memo.definition), Arc::clone(&memo.tape))
        };
        if replay.holds(&tape) {
            return Some(definition);
        }
        let mut memory = memory();
        memory.memos.remove(key);
        memory.order.retain(|kept| kept != key);
        None
    }

    /// The definition stored at `path`, when there is one and its tape
    /// still holds.
    fn stored(
        &self,
        path: &Path,
        key: &[u8; 32],
        replay: &Replay,
    ) -> Result<Option<(Definition, Tape)>, Refusal> {
        let Some(stored) = store::read(path, build_identity(), key)? else {
            return Ok(None);
        };
        if !replay.holds(&stored.tape) {
            return Err(Refusal::Stale);
        }
        let definition = Definition::from_image(&stored.image).ok_or(Refusal::Image)?;
        Ok(Some((definition, stored.tape)))
    }
}

/// Why a compiled definition is not cached, if it is not.
fn uncacheable(definition: &Definition, tape: &Tape) -> Option<&'static str> {
    if tape.unusable {
        return Some("a file it read cannot be read again the same way");
    }
    if definition.uses.iter().any(|decl| decl.resolved.is_some()) {
        return Some("it resolved a used schema");
    }
    None
}

fn remember(key: [u8; 32], definition: &Arc<Definition>, tape: Arc<Tape>) {
    let mut memory = memory();
    let Memory { memos, order } = &mut *memory;
    if memos
        .insert(
            key,
            Memo {
                definition: Arc::clone(definition),
                tape,
            },
        )
        .is_none()
    {
        order.push(key);
    }
    if order.len() > KEPT {
        let oldest = order.remove(0);
        memos.remove(&oldest);
    }
}

/// The backings a tape is played back through.
enum Replay {
    /// Nothing was read: there is nothing to play back.
    None,
    /// Only this thread's default backing was read.
    Default,
    /// The backing the load's options give, and the thread's default.
    Reading(Arc<dyn HostFs>),
}

impl Replay {
    fn holds(&self, tape: &Tape) -> bool {
        if tape.entries.is_empty() {
            return true;
        }
        let default = default_host();
        match self {
            Replay::None => false,
            Replay::Default => tape.holds(&default, &default),
            Replay::Reading(reading) => tape.holds(reading, &default),
        }
    }
}

/// Run a load with its backings recorded: the options' backing, when the
/// load takes options, and this thread's default, which the engine reads
/// directly in a few places.
fn recorded<T>(
    options: Option<ReadOptions>,
    load: impl FnOnce(Option<ReadOptions>) -> Result<T, Vec<DiagnosticRecord>>,
) -> Result<(T, Tape), Vec<DiagnosticRecord>> {
    let tape = Arc::new(Mutex::new(Tape::default()));
    let options = options.map(|options| {
        let reading: Arc<dyn HostFs> = Arc::new(Recorder::new(
            options.fs(),
            Host::Reading,
            Arc::clone(&tape),
        ));
        options.with_fs(reading)
    });
    let default: Arc<dyn HostFs> = Arc::new(Recorder::new(
        default_host(),
        Host::Default,
        Arc::clone(&tape),
    ));
    let loaded = kdlith_runtime::fs::with_default_host(default, || load(options))?;
    let tape = std::mem::take(&mut *tape.lock().unwrap_or_else(PoisonError::into_inner));
    Ok((loaded, tape))
}

/// A load's key: a digest of everything the load is a function of that
/// it does not read from a file.
struct Key(Sha256);

impl Key {
    fn new(load: Load) -> Self {
        let mut hasher = Sha256::new();
        field(&mut hasher, b"kdlith-schema-cache");
        field(&mut hasher, build_identity().as_bytes());
        field(&mut hasher, load.name().as_bytes());
        Self(hasher)
    }

    fn bytes(&mut self, bytes: &[u8]) {
        field(&mut self.0, bytes);
    }

    /// A value by its debug form: complete and stable within one build,
    /// which the key names.
    fn debug(&mut self, value: &dyn fmt::Debug) {
        self.bytes(format!("{value:?}").as_bytes());
    }

    fn paths(&mut self, paths: &[&Path]) {
        self.bytes(&(paths.len() as u64).to_le_bytes());
        for path in paths {
            self.bytes(path.as_os_str().as_encoded_bytes());
        }
    }

    fn sources(&mut self, sources: &[Source]) {
        self.bytes(&(sources.len() as u64).to_le_bytes());
        for source in sources {
            self.debug(source);
        }
    }

    fn finish(self) -> [u8; 32] {
        self.0.finalize().into()
    }
}

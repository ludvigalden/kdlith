//! `kdlith vet schema|data`: load and check a definition, or
//! bind data documents against one; diagnostics go to stderr. `vet data`
//! streams bound items to stdout as one JSON object per line.

use crate::report::tell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use kdlith_diagnostic::{DiagnosticRecord, ExitStatus};
use std::sync::Arc;

use kdlith_engine::{
    CheckScope, DataReader, Definition, EntryContext, Extensions, Handlers, LAYERED, Layered,
    LinkInputs, LinkReport, RawPolicy, ReadOptions, ResolvedUse, SharedResolver, SourceTree,
    UseMode, check_reading, check_uses, link_reading, resolved_uses,
    wire::{WireOptions, WireSchema, WireWriter},
};
use kdlith_model::{Item, SourceId, Unjudged};
use kdlith_schema_kdl::with_raw_uses;

use crate::handlers;
use crate::report::{mirror_diagnostics_as_json, report_all, say, tell_undeclared, tell_unjudged};
use crate::schema_cache::{self, Governing};
use crate::schema_hint;
use crate::{DiagnosticsArg, ScopeArg, StreamFormatArg, VetCommand, WirePartArg};

/// Run a parsed `vet` subcommand.
pub(crate) fn run(command: VetCommand) -> ExitStatus {
    match command {
        VetCommand::Schema(args) => {
            let entries = paths(&args.files);
            match definition_target(&entries, args.meta_schema.as_deref()) {
                Ok(target) => vet_with(
                    target,
                    args.meta_schema.as_deref(),
                    &entries,
                    scope_of(args.scope),
                    args.locations.read_options(),
                    args.check_use,
                ),
                Err(status) => status,
            }
        }
        VetCommand::Data(args) => {
            mirror_diagnostics_as_json(args.diagnostics.is_some_and(DiagnosticsArg::json));
            match args.profiles.data_options(args.locations, args.handlers) {
                Ok(options) => {
                    let scope = scope_of(args.scope);
                    // A local reading resolves no use, so it reads no
                    // raw subtree with one.
                    let raw = match (scope, args.allow_unvalidated_raw) {
                        (CheckScope::Local, _) => RawPolicy::Off,
                        (_, true) => RawPolicy::AllowUnvalidated,
                        (_, false) => RawPolicy::Require,
                    };
                    let options = options
                        .with_meta_schema(args.meta_schema)
                        .with_scope(scope)
                        .with_raw(raw);
                    match wire_parts(args.format, &args.include) {
                        Ok(None) => vet_data(args.schema.as_deref(), &paths(&args.files), &options),
                        Ok(Some((wire, links))) => {
                            let options = if wire.texts {
                                options.with_document_texts()
                            } else {
                                options
                            };
                            let options = if wire.value_sites {
                                options.with_value_sites()
                            } else {
                                options
                            };
                            vet_data_wire(
                                args.schema.as_deref(),
                                &paths(&args.files),
                                &options,
                                wire,
                                links,
                            )
                        }
                        Err(status) => status,
                    }
                }
                Err(status) => status,
            }
        }
    }
}

fn paths(files: &[PathBuf]) -> Vec<&Path> {
    files.iter().map(PathBuf::as_path).collect()
}

pub(crate) fn scope_of(scope: ScopeArg) -> CheckScope {
    match scope {
        ScopeArg::Local => CheckScope::Local,
        ScopeArg::Complete => CheckScope::Complete,
    }
}

/// The governing meta-schema: the bundled canonical meta-schema, or the one
/// entry document an explicit `--meta-schema` names, itself loaded with
/// complete checking.
pub(crate) fn governing_meta_schema(
    meta_schema: Option<&Path>,
    extensions: &Extensions,
) -> Result<Governing, Vec<DiagnosticRecord>> {
    match meta_schema {
        Some(file) => schema_cache::meta_schema(&[file], extensions, CheckScope::Complete),
        None => schema_cache::seed(extensions),
    }
}

/// The definition the schema verbs read from `entries`: the meta-schema
/// when the first entry document's root is the schema named schema, any
/// other schema otherwise. The meta-schema is read against its own
/// canonical definition, so a `--meta-schema` replacement does not apply
/// to it (`KDLITH-CLI001`, exit 2).
pub(crate) fn definition_target(
    entries: &[&Path],
    meta_schema: Option<&Path>,
) -> Result<VetTarget, ExitStatus> {
    if !entries
        .first()
        .is_some_and(|entry| declares_meta_schema(entry))
    {
        return Ok(VetTarget::Schema);
    }
    if meta_schema.is_some() {
        return Err(crate::usage::report_invalid_argument(
            "--meta-schema does not apply to the meta-schema itself",
        ));
    }
    Ok(VetTarget::MetaSchema)
}

/// Whether the document at `path` opens with the meta-schema's root,
/// `schema schema`. A document that cannot be read or parsed declares no
/// meta-schema here; the loader reports it.
fn declares_meta_schema(path: &Path) -> bool {
    // Read through the host backing the reading reads through, at most
    // the bytes a document may hold, never past them.
    let host = kdlith_engine::default_host();
    let Ok(bytes) = host.read_file_prefix(path, kdlith_engine::MAX_DOCUMENT_BYTES) else {
        return false;
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return false;
    };
    let mut parser = kdlith_parse::Parser::new(&text);
    let mut root = false;
    while let Ok(Some(event)) = parser.next_event() {
        match event.item {
            kdlith_parse::Event::Node { name, .. } if !root => {
                if name != kdlith_engine::DefinitionKind::Schema.root_name() {
                    return false;
                }
                root = true;
            }
            kdlith_parse::Event::Entry(entry) if root && entry.name.is_none() => {
                return matches!(
                    entry.value,
                    kdlith_parse::Value::String(name) if name == kdlith_engine::META_SCHEMA_NAME
                );
            }
            kdlith_parse::Event::Entry(_) => {}
            _ => return false,
        }
    }
    false
}

/// The definition level being vetted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum VetTarget {
    /// The meta-schema, the schema named schema, read against its own
    /// canonical definition.
    MetaSchema,
    /// A schema definition, under the bundled meta-schema or the one given
    /// by an explicit `--meta-schema`.
    Schema,
    /// Data documents, bound against a schema loaded under a meta-schema.
    Data,
}

/// Vet the definition whose entry documents are `entries`. A schema is
/// vetted under the bundled meta-schema, or the meta-schema loaded from the one
/// document `meta_schema` names, which is itself vetted with complete
/// checking first; its import locations resolve under `options`. A
/// meta-schema's imports are literal locations, so it takes none.
pub fn vet(
    target: VetTarget,
    meta_schema: Option<&Path>,
    entries: &[&Path],
    scope: CheckScope,
    options: ReadOptions,
) -> ExitStatus {
    vet_with(target, meta_schema, entries, scope, options, false)
}

/// [`vet`], a schema's every use resolved, transitively: one line per
/// use follows the `ok:` line, naming the schema it resolved to and
/// where. With `check_use`, each used schema's tree, read without its
/// pin, is checked against the pin kdlith.lock records
/// (`KDLITH-USE005`, a warning).
pub fn vet_with(
    target: VetTarget,
    meta_schema: Option<&Path>,
    entries: &[&Path],
    scope: CheckScope,
    options: ReadOptions,
    check_use: bool,
) -> ExitStatus {
    let extensions = definition_extensions();
    let uses = options.for_uses(entries.first().copied());
    let loaded = match target {
        VetTarget::MetaSchema => {
            schema_cache::meta_schema(entries, &extensions, scope).map(Governing::into_definition)
        }
        VetTarget::Schema => match governing_meta_schema(meta_schema, &extensions) {
            Ok(governing) => schema_cache::schema(
                &governing,
                entries,
                &extensions,
                scope,
                options,
                UseMode::All,
            ),
            Err(records) => Err(records),
        },
        VetTarget::Data => {
            tell!("kdlith: vet data binds data documents through vet data");
            return ExitStatus::Usage;
        }
    };
    match loaded {
        Ok(definition) => {
            let mut notes: Vec<DiagnosticRecord> = definition.notes.clone();
            if check_use {
                notes.extend(check_uses(&definition, &uses));
            }
            let status = report_all(&notes);
            say!("{}", summary_line(&definition));
            for (namespace, _, resolved) in resolved_uses(&definition) {
                say!("{}", use_line(&namespace, resolved));
            }
            status
        }
        Err(records) => {
            let status = report_all(&records);
            if scope == CheckScope::Complete && !schema_hint::reads_as_data(entries) {
                tell_undeclared(&records);
            }
            schema_hint::on_definition_failure(entries, status)
        }
    }
}

/// One resolved use as `vet schema` prints it.
fn use_line(namespace: &str, resolved: &ResolvedUse) -> String {
    let used = &resolved.definition;
    let mut line = format!(
        "use {namespace}: schema {} version {} at {} via={}",
        used.name,
        used.version.as_deref().unwrap_or("-"),
        resolved.entry.shown(),
        resolved.entry.via.name(),
    );
    // A tree with no digest (a link or a special file in it) says why.
    match resolved.entry.digest() {
        Ok(digest) => {
            line.push_str(" digest=");
            line.push_str(digest);
        }
        Err(reason) => {
            line.push_str(" digest=none (");
            line.push_str(reason);
            line.push(')');
        }
    }
    line
}

/// The extensions a schema loads under on every verb that reads a
/// definition: the standard set plus the shipped contribution resolver,
/// so a schema naming `layered` loads alike on the schema and data
/// verbs while any other resolver name still fails closed.
pub(crate) fn definition_extensions() -> Extensions {
    Extensions::standard().with_resolver(LAYERED)
}

fn summary_line(definition: &Definition) -> String {
    let declared = definition
        .types
        .iter()
        .filter(|(_, decl)| decl.site.is_some())
        .count();
    format!(
        "ok: {} {} version {} scope={} documents={} types={declared} nodes={} slots={} profiles={} digest={}",
        definition.kind.root_name(),
        definition.name,
        definition.version.as_deref().unwrap_or("-"),
        definition.scope.name(),
        definition.documents.len(),
        definition.bindings.len(),
        definition.slots.len(),
        definition.profiles.len(),
        definition.digest(),
    )
}

/// What one data reading supplies beyond its documents: the meta-schema
/// definition replacing the bundled one, the project root and named
/// sources the command line passes, the profile or profile set the
/// invocation names, the built-in context handlers to install, the
/// value resolver `--resolve-from` loaded, and the checking scope. The
/// data verbs (`vet
/// data`, `inspect data`, `read data`, `list items`, `cache refresh`,
/// and `export`) share one of these, so every path observes the same
/// execution semantics.
#[derive(Default)]
pub struct DataOptions {
    meta_schema: Option<PathBuf>,
    root: Option<PathBuf>,
    sources: Vec<(String, SourceTree)>,
    manifest: Option<PathBuf>,
    overlay: Option<PathBuf>,
    overrides: Vec<(String, PathBuf)>,
    store: Option<PathBuf>,
    lock: Option<PathBuf>,
    workspace_dirs: Vec<PathBuf>,
    profile: Option<String>,
    profiles: Vec<String>,
    handlers: Vec<String>,
    resolver: Option<SharedResolver>,
    scope: CheckScope,
    max_invocations: Option<u32>,
    threads: Option<u32>,
    stdin_name: Option<String>,
    stdin_unanchored: bool,
    raw: RawPolicy,
    document_texts: bool,
    value_sites: bool,
}

impl DataOptions {
    pub fn new(profile: Option<String>, handlers: Vec<String>) -> Self {
        Self {
            meta_schema: None,
            root: None,
            sources: Vec::new(),
            manifest: None,
            overlay: None,
            overrides: Vec::new(),
            store: None,
            lock: None,
            workspace_dirs: Vec::new(),
            profile,
            profiles: Vec::new(),
            handlers,
            resolver: None,
            scope: CheckScope::Complete,
            max_invocations: None,
            threads: None,
            stdin_name: None,
            stdin_unanchored: false,
            raw: RawPolicy::Off,
            document_texts: false,
            value_sites: false,
        }
    }

    /// The same options rooted at `root`, or at the current directory
    /// when it is `None`, registering each `(name, directory)` as a named
    /// source in place of any registered before.
    #[must_use]
    pub fn with_locations(
        mut self,
        root: Option<PathBuf>,
        sources: Vec<(String, PathBuf)>,
    ) -> Self {
        self.root = root;
        self.sources = sources
            .into_iter()
            .map(|(name, dir)| (name, SourceTree::dir(dir)))
            .collect();
        self
    }

    /// The same options reading the sources manifest `manifest` and the
    /// overrides file `overlay`, overriding each `(name, directory)`, and
    /// resolving origin sources from `store`.
    #[must_use]
    pub fn with_manifest(
        mut self,
        manifest: Option<PathBuf>,
        overlay: Option<PathBuf>,
        overrides: Vec<(String, PathBuf)>,
        store: Option<PathBuf>,
    ) -> Self {
        self.manifest = manifest;
        self.overlay = overlay;
        self.overrides = overrides;
        self.store = store;
        self
    }

    /// The same options reading the kdlith.lock `lock` (else the one
    /// beside a schema's root document, for its uses) and searching
    /// `workspace_dirs` for a used schema's checkout.
    #[must_use]
    pub fn with_uses(mut self, lock: Option<PathBuf>, workspace_dirs: Vec<PathBuf>) -> Self {
        self.lock = lock;
        self.workspace_dirs = workspace_dirs;
        self
    }

    /// The same options registering one more named source, after those
    /// registered before.
    #[must_use]
    pub fn with_source(mut self, name: impl Into<String>, tree: SourceTree) -> Self {
        self.sources.push((name.into(), tree));
        self
    }

    /// The same options bounding one reading at `max` invocations,
    /// entries and imports together, or at the engine's default when it
    /// is `None`.
    #[must_use]
    pub fn with_max_invocations(mut self, max: Option<u32>) -> Self {
        self.max_invocations = max;
        self
    }

    /// The same options binding one reading on `threads` threads, or on
    /// one when it is `None`.
    #[must_use]
    pub fn with_threads(mut self, threads: Option<u32>) -> Self {
        self.threads = threads;
        self
    }

    /// The same options naming the document an entry `-` reads from
    /// standard input `name`, or `-` when it is `None`, anchored in the
    /// root unless `unanchored`.
    #[must_use]
    pub fn with_stdin_name(mut self, name: Option<String>, unanchored: bool) -> Self {
        self.stdin_name = name;
        self.stdin_unanchored = unanchored;
        self
    }

    /// The same options checking the reading under `scope`: complete
    /// links the reading's references after binding, local does not.
    /// Only the data verbs that link a reading (`vet data`, `inspect
    /// data`, and `export`) carry a scope.
    #[must_use]
    pub fn with_scope(mut self, scope: CheckScope) -> Self {
        self.scope = scope;
        self
    }

    /// The same options carrying each document's text on its document
    /// item, for `--include texts`.
    #[must_use]
    pub(crate) fn with_document_texts(mut self) -> Self {
        self.document_texts = true;
        self
    }

    /// The same options keeping where every value within an item was
    /// written, for `--include value-sites`.
    #[must_use]
    pub(crate) fn with_value_sites(mut self) -> Self {
        self.value_sites = true;
        self
    }

    /// The same options validating raw subtrees under `policy`.
    #[must_use]
    pub(crate) fn with_raw(mut self, policy: RawPolicy) -> Self {
        self.raw = policy;
        self
    }

    /// The checking scope these options carry.
    pub(crate) fn scope(&self) -> CheckScope {
        self.scope
    }

    /// The same options resolving computed defaults through `resolver`,
    /// or leaving them unresolved when it is `None`.
    #[must_use]
    pub fn with_resolver(mut self, resolver: Option<SharedResolver>) -> Self {
        self.resolver = resolver;
        self
    }

    /// The same options admitting the listed profile set, in listed
    /// order; an empty list admits none. The engine resolves the set
    /// per entry document in its one shared selection order.
    #[must_use]
    pub fn with_profiles(mut self, profiles: Vec<String>) -> Self {
        self.profiles = profiles;
        self
    }

    /// The same options under the meta-schema the one document `meta_schema`
    /// names, or under the bundled meta-schema when it is `None`.
    #[must_use]
    pub fn with_meta_schema(mut self, meta_schema: Option<PathBuf>) -> Self {
        self.meta_schema = meta_schema;
        self
    }

    /// The governing meta-schema: the bundled one, or the one the options
    /// name, itself loaded with complete checking.
    pub(crate) fn governing(
        &self,
        extensions: &Extensions,
    ) -> Result<Governing, Vec<DiagnosticRecord>> {
        governing_meta_schema(self.meta_schema.as_deref(), extensions)
    }

    /// The schema `schema` names, loaded with complete checking under
    /// the governing meta-schema and these options' extensions, its import
    /// locations resolved under the root and sources.
    pub(crate) fn load_schema(
        &self,
        schema: &Path,
        extensions: &Extensions,
    ) -> Result<Definition, Vec<DiagnosticRecord>> {
        let governing = self.governing(extensions)?;
        self.load_schema_under(&governing, schema, extensions)
    }

    /// [`DataOptions::load_schema`] under a governing meta-schema the
    /// caller already compiled.
    fn load_schema_under(
        &self,
        governing: &Governing,
        schema: &Path,
        extensions: &Extensions,
    ) -> Result<Definition, Vec<DiagnosticRecord>> {
        schema_cache::schema(
            governing,
            &[schema],
            extensions,
            CheckScope::Complete,
            self.locations(ReadOptions::new()),
            UseMode::Referenced,
        )
    }

    /// The handler registry the reading installs. Names were validated
    /// against the built-in catalog at argument parse time.
    pub(crate) fn registry(&self) -> Handlers {
        handlers::registry(&self.handlers)
    }

    /// The data reader over `definition` with the installed handlers,
    /// the shipped contribution resolver, and, when one was loaded, the
    /// value resolver.
    pub(crate) fn reader<'d>(&self, definition: &'d Definition) -> DataReader<'d> {
        let reader = DataReader::with_handlers(definition, self.registry())
            .with_contribution_resolver(Arc::new(Layered));
        match &self.resolver {
            Some(resolver) => reader.with_resolver(resolver.clone()),
            None => reader,
        }
    }

    /// The extensions a definition loads under so the compile-time
    /// installed-name check and the runtime registry admit one surface:
    /// the installed handlers and the shipped contribution resolver.
    pub(crate) fn extensions(&self) -> Extensions {
        definition_extensions().with_installed_handlers(&self.registry())
    }

    /// `options` rooted at the project root, with the named sources
    /// registered.
    fn locations(&self, mut options: ReadOptions) -> ReadOptions {
        if let Some(root) = &self.root {
            options = options.with_root(root.clone());
        }
        for (name, tree) in &self.sources {
            options = options.with_source(name.clone(), tree.clone());
        }
        if let Some(manifest) = &self.manifest {
            options = options.with_sources_manifest(manifest.clone());
        }
        if let Some(overlay) = &self.overlay {
            options = options.with_overrides_file(overlay.clone());
        }
        for (name, dir) in &self.overrides {
            options = options.with_override(name.clone(), dir.clone());
        }
        if let Some(store) = &self.store {
            options = options.with_store(store.clone());
        }
        if let Some(lock) = &self.lock {
            options = options.with_lock(lock.clone());
        }
        options.with_workspace_dirs(self.workspace_dirs.clone())
    }

    /// [`DataOptions::read_options`] for a reading of `entries`: where
    /// one is `-`, standard input is read now, bounded as a file is, and
    /// given as the document it names, anchored in the root. A failure
    /// is reported and its exit returned.
    pub(crate) fn read_options_for(&self, entries: &[&Path]) -> Result<ReadOptions, ExitStatus> {
        let options = self.read_options();
        if !entries
            .iter()
            .any(|entry| *entry == Path::new(kdlith_engine::STDIN_ENTRY))
        {
            return Ok(options);
        }
        crate::stdin::document(self.stdin_name.as_deref(), !self.stdin_unanchored)
            .map(|source| options.with_stdin(source))
    }

    /// `read_options` validating raw subtrees as these options ask, with
    /// the used schemas the schema's raw bindings name resolved from it.
    fn raw_options(
        &self,
        schema: Option<&Path>,
        governing: &Definition,
        definition: &Definition,
        extensions: &Extensions,
        read_options: ReadOptions,
    ) -> ReadOptions {
        if self.raw == RawPolicy::Off {
            return read_options;
        }
        let read_options = read_options.with_raw_validation(self.raw);
        match schema {
            Some(file) => with_raw_uses(governing, &[file], extensions, definition, read_options),
            None => read_options,
        }
    }

    /// The reader options: the named profile or profile set, the root
    /// and sources, and the invocation bound.
    pub(crate) fn read_options(&self) -> ReadOptions {
        let mut options = ReadOptions::new().with_profiles(self.profiles.iter().cloned());
        if let Some(profile) = &self.profile {
            options = options.with_profile(profile.clone());
        }
        if let Some(max) = self.max_invocations {
            options = options.with_max_invocations(max as usize);
        }
        if let Some(threads) = self.threads {
            options = options.with_threads(threads as usize);
        }
        if self.document_texts {
            options = options.with_document_texts();
        }
        if self.value_sites {
            options = options.with_value_sites();
        }
        self.locations(options)
    }
}

/// Bind each data document against `schema` under the governing
/// meta-schema — the bundled one, or the single document the options'
/// meta-schema names — or against the meta-schema itself when `schema` is
/// absent. The documents'
/// imports execute as invocations: each document's items follow a
/// document item, and imported records reach the stream with their own
/// source identity. Bound items go to stdout as JSON lines; diagnostics
/// go to stderr.
pub fn vet_data(schema: Option<&Path>, entries: &[&Path], options: &DataOptions) -> ExitStatus {
    stream_data(schema, entries, options, |out, _, item| {
        write_item(out, item)
    })
}

/// What `--format` and `--include` ask of `vet data`: `None` for the
/// JSON lines, else what the wire batches carry and whether the
/// reading's links follow its items. `--include` without `--format
/// wire` is a usage error.
fn wire_parts(
    format: StreamFormatArg,
    include: &[WirePartArg],
) -> Result<Option<(WireOptions, bool)>, ExitStatus> {
    if format == StreamFormatArg::Json {
        if include.is_empty() {
            return Ok(None);
        }
        return Err(crate::usage::report_invalid_argument(
            "--include applies to --format wire only",
        ));
    }
    let mut options = WireOptions::new();
    let mut links = false;
    for part in include {
        match part {
            WirePartArg::Sites => options = options.with_sites(),
            WirePartArg::ValueSites => options = options.with_value_sites(),
            WirePartArg::Origins => options = options.with_origins(),
            WirePartArg::Links => links = true,
            WirePartArg::Texts => options = options.with_texts(),
        }
    }
    Ok(Some((options, links)))
}

/// [`vet_data`] writing the item stream as `kdlith-wire/1` batches,
/// each batch handed to stdout once it fills and the last when the
/// reading ends; with `links`, the reading's every link follows its
/// items as link items. Diagnostics and the exit are `vet data`'s.
pub fn vet_data_wire(
    schema: Option<&Path>,
    entries: &[&Path],
    options: &DataOptions,
    wire: WireOptions,
    links: bool,
) -> ExitStatus {
    use std::cell::{OnceCell, RefCell};
    use std::io::Write as _;
    let plan: OnceCell<WireSchema> = OnceCell::new();
    let writer: RefCell<Option<WireWriter<'_>>> = RefCell::new(None);
    let writer_of = |definition: &Definition| {
        let plan = plan.get_or_init(|| WireSchema::new(definition));
        let mut writer = writer.borrow_mut();
        if writer.is_none() {
            *writer = Some(WireWriter::new(plan, wire));
        }
        drop(writer);
    };
    stream_data_then(
        schema,
        entries,
        options,
        links,
        |out, definition, item| {
            writer_of(definition);
            let mut slot = writer.borrow_mut();
            let Some(writer) = slot.as_mut() else {
                return Ok(());
            };
            writer.push(item);
            let mut written = Ok(());
            if writer.is_full() {
                writer.take(&mut |batch| {
                    if written.is_ok() {
                        written = out.write_all(batch);
                    }
                });
            }
            written
        },
        |definition, _, linked, status| {
            let Some(definition) = definition else {
                return status;
            };
            writer_of(definition);
            let mut slot = writer.borrow_mut();
            let Some(writer) = slot.as_mut() else {
                return status;
            };
            if let (true, Some(linked)) = (links, linked) {
                writer.push_links(linked.report);
            }
            let mut out = stdout();
            let mut written = Ok(());
            writer.take(&mut |batch| {
                if written.is_ok() {
                    written = out.write_all(batch);
                }
            });
            match written.and_then(|()| out.flush()) {
                Ok(()) => status,
                Err(_) => ExitStatus::Failure,
            }
        },
    )
}

/// [`vet_data`] with each item written by `render`, which may reframe
/// it or write nothing. Diagnostics are collected from every item
/// whatever `render` writes, so the exit is decided as `vet data`
/// decides it.
pub(crate) fn stream_data(
    schema: Option<&Path>,
    entries: &[&Path],
    options: &DataOptions,
    render: impl FnMut(&mut Out, &Definition, &Item) -> std::io::Result<()>,
) -> ExitStatus {
    stream_data_then(
        schema,
        entries,
        options,
        false,
        render,
        |_, _, _, status| status,
    )
}

/// One reading's link report, with each document's path as the reading
/// shows it.
pub(crate) struct Linked<'a> {
    pub(crate) report: &'a LinkReport,
    pub(crate) documents: &'a BTreeMap<SourceId, String>,
}

/// [`stream_data`], then `finish` with the definition the data bound
/// under, or `None` when it did not load, the context each entry
/// document's root invocation left, in entry order, the reading's link
/// report when it was linked, and the exit decided so far. A reading
/// that completed is linked under complete scope, or under any scope
/// when `report_links` asks for the report itself; its link diagnostics
/// reach stderr only, after every item, and decide the exit with the
/// binding diagnostics under complete scope alone.
pub(crate) fn stream_data_then(
    schema: Option<&Path>,
    entries: &[&Path],
    options: &DataOptions,
    report_links: bool,
    mut render: impl FnMut(&mut Out, &Definition, &Item) -> std::io::Result<()>,
    finish: impl FnOnce(
        Option<&Definition>,
        &[EntryContext],
        Option<Linked<'_>>,
        ExitStatus,
    ) -> ExitStatus,
) -> ExitStatus {
    let extensions = options.extensions();
    // The governing meta-schema compiles once and serves the schema
    // load and the raw-use resolution alike.
    let governed = options.governing(&extensions).and_then(|governing| {
        let loaded = match schema {
            Some(file) => Some(options.load_schema_under(&governing, file, &extensions)?),
            None => None,
        };
        Ok((governing, loaded))
    });
    let (governing, loaded) = match governed {
        Ok(pair) => pair,
        Err(records) => {
            return schema_hint::on_failure(
                schema,
                entries,
                finish(None, &[], None, report_all(&records)),
            );
        }
    };
    let definition = loaded.as_ref().unwrap_or(&governing);
    let read_options = match options.read_options_for(entries) {
        Ok(read_options) => {
            options.raw_options(schema, &governing, definition, &extensions, read_options)
        }
        Err(status) => return finish(Some(definition), &[], None, status),
    };
    let reader = options.reader(definition);
    let mut records: Vec<DiagnosticRecord> = Vec::new();
    let mut out = stdout();
    let mut written = true;
    let mut unjudged = Unjudged::default();
    let gating = options.scope == CheckScope::Complete;
    let linking = gating || report_links;
    let mut inputs = LinkInputs::new(definition);
    let mut sink = |item: Item| {
        if let Item::Diagnostic(record) = &item {
            records.push((**record).clone());
        }
        if let Item::ScopeComplete(completion) = &item {
            unjudged += completion.unjudged;
        }
        if linking {
            inputs.observe(&item);
        }
        written &= render(&mut out, definition, &item).is_ok();
    };
    let read = reader.read_entry_contexts(entries, &read_options, &mut sink);
    // Every item reaches stdout before any diagnostic reaches stderr.
    written &= std::io::Write::flush(&mut out).is_ok();
    drop(out);
    // Only a consumer of the report itself needs every link; the
    // verdict needs the failed ones alone.
    let report = (linking && read.is_ok()).then(|| {
        if report_links {
            link_reading(&inputs)
        } else {
            check_reading(&inputs)
        }
    });
    let mut ungated: &[DiagnosticRecord] = &[];
    if let Some(report) = &report {
        if gating {
            records.extend(report.diagnostics.iter().cloned());
        } else {
            ungated = &report.diagnostics;
        }
    }
    let (status, contexts) = match read {
        Ok((_, contexts)) if written => {
            let status = report_all(&records);
            report_all(ungated);
            let asks = inputs.demands_references();
            tell_unjudged(unjudged, &records, gating, asks);
            (status, contexts)
        }
        Ok((_, contexts)) => (ExitStatus::Failure, contexts),
        Err(error) => {
            report_all(&records);
            tell!("kdlith: {error}");
            (ExitStatus::Failure, Vec::new())
        }
    };
    let linked = report.as_ref().map(|report| Linked {
        report,
        documents: &inputs.documents,
    });
    let status = finish(Some(definition), &contexts, linked, status);
    schema_hint::on_failure(schema, entries, status)
}

/// Standard output for an item stream: locked for the run and written
/// in blocks, never a line at a time. The stream's writer flushes it
/// before anything is reported on standard error.
pub(crate) type Out = std::io::BufWriter<std::io::StdoutLock<'static>>;

/// How many bytes an item stream gathers between writes.
const OUT_BYTES: usize = 1 << 16;

pub(crate) fn stdout() -> Out {
    std::io::BufWriter::with_capacity(OUT_BYTES, std::io::stdout().lock())
}

pub(crate) fn write_item(out: &mut impl std::io::Write, item: &Item) -> std::io::Result<()> {
    serde_json::to_writer(&mut *out, item)?;
    out.write_all(b"\n")
}

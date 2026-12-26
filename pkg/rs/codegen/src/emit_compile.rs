//! `src/compile.rs` emission: the definition-reader entry point for a
//! meta-schema, assembled from the vocabulary catalog, and the load-only
//! entry point for a schema.

use std::fmt::Write as _;

use crate::Error;
use crate::catalog::{self, RECORD_ORDER};
use crate::layout::use_list;
use crate::model::Emission;

/// Engine names the compile skeleton uses regardless of which items the
/// definition declares.
const SKELETON_INPUTS: [&str; 21] = [
    "CheckScope",
    "Construct",
    "Definition",
    "DefinitionInput",
    "DocumentInput",
    "Extensions",
    "ImportInput",
    "Located",
    "ParsedDocument",
    "ReadOptions",
    "SchemaUses",
    "TypedItem",
    "UseEntry",
    "UseMode",
    "UseRequest",
    "UseResolver",
    "check_reserved_name_with",
    "compile_meta_schema",
    "compile_meta_schema_input",
    "compile_schema_input_with_uses",
    "root_identity",
];

impl Emission<'_> {
    pub(crate) fn compile_rs(&self) -> Result<String, Error> {
        match self.kind {
            kdlith_engine::DefinitionKind::MetaSchema => self.meta_schema_compile_rs(),
            _ => Ok(schema_compile_rs()),
        }
    }

    /// The definition-reader entry point: seed, load, gather, and the
    /// declaration mapping, assembled from the items the meta-schema
    /// declares.
    fn meta_schema_compile_rs(&self) -> Result<String, Error> {
        let glues: Vec<(String, catalog::Glue)> = self
            .items
            .iter()
            .filter(|item| item.declares_variant)
            .map(|item| {
                catalog::glue(&item.ty)
                    .map(|glue| (item.ty.clone(), glue))
                    .ok_or_else(|| Error::UnsupportedItem {
                        name: item.ty.clone(),
                    })
            })
            .collect::<Result<_, _>>()?;

        let mut engine: Vec<String> = SKELETON_INPUTS
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        let mut types: Vec<String> = Vec::new();
        for (_, glue) in &glues {
            for input in glue.engine_inputs {
                let input = (*input).to_owned();
                if !engine.contains(&input) {
                    engine.push(input);
                }
            }
            for ty in glue.types {
                let ty = (*ty).to_owned();
                if !types.contains(&ty) {
                    types.push(ty);
                }
            }
        }
        engine.sort();
        types.sort();

        let mut seed: Vec<(String, String)> = Vec::new();
        for (file_name, _) in self.seed_documents() {
            let include = crate::render::include_path(file_name);
            seed.push((file_name.clone(), include));
        }

        let mut out = String::new();
        out.push_str(
            r##"//! The self-hosted compiler entry point: definition documents load
//! through this processor's own typed reader, and the engine compiles
//! what the reader hands it (see
//! context.internal/reference/40_engine_contract.md for the seed cycle).

use std::path::Path;

use kdlith_diagnostic::{ByteSpan, DiagnosticRecord, Severity};
"##,
        );
        out.push_str(&use_list("", "kdlith_engine", &engine));
        out.push_str(
            r##"use kdlith_runtime::Repeated;

use crate::processors::{Item, reader};
"##,
        );
        out.push_str(&use_list("", "crate::types", &types));

        // The seed: every contributing document, copied into `OUT_DIR`
        // by the crate's `build.rs` from the canonical files, so the
        // embedded seed is the canonical text at build time. Each tuple
        // spans lines, as rustfmt lays out a call wider than its width.
        let _ = writeln!(
            out,
            "
/// The canonical meta-schema's contributing documents, copied into
/// `OUT_DIR` by `build.rs` from the kdlith checkout at build time.
const CANONICAL: [(&str, &str); {}] = [",
            seed.len()
        );
        for (file_name, include) in &seed {
            let _ = write!(
                out,
                "    (\n        \"{file_name}\",\n        include_str!(concat!(env!(\"OUT_DIR\"), \"{include}\")),\n    ),\n"
            );
        }
        let _ = writeln!(out, "];");
        let _ = writeln!(
            out,
            "
/// The meta-schema version the embedded documents declare.
pub const CANONICAL_VERSION: &str = {:?};",
            self.version
        );

        out.push_str(SEED);
        out.push_str(LOAD_META_SCHEMA);
        out.push_str(LOAD_SCHEMA);
        out.push_str(GATHER);
        out.push_str(&self.take_fn(&glues));
        out.push_str(PUSH);
        out.push_str(BROKEN_CONTRACT);
        out.push_str(&self.declaration_fn(&glues));
        if glues.iter().any(|(ty, _)| ty == "ObjectType") {
            out.push_str(DEFAULT);
            out.push_str(CONSTRAINT);
        }
        if glues.iter().any(|(ty, _)| ty == "NodeDef") {
            out.push_str(NODE_INPUT);
            out.push_str(FIELD_BINDING);
            out.push_str(SOURCE);
            out.push_str(EFFECT);
            out.push_str(CHILD_RULE);
        }
        if glues
            .iter()
            .any(|(ty, _)| ty == "ProfileDef" || ty == "LocationsRule")
        {
            out.push_str(catalog::LOCATIONS_INPUT);
        }
        if glues
            .iter()
            .any(|(ty, _)| ty == "NodeDef" || ty == "LayoutRule")
        {
            out.push_str(catalog::LAYOUT_INPUT);
        }
        out.push_str(REPEATED_NAME);

        Ok(format!("{}\n\n{}", crate::RUST_MARKER, out))
    }

    /// `take`, with the record arms the definition's record items
    /// spell, in the catalog's record order.
    fn take_fn(&self, glues: &[(String, catalog::Glue)]) -> String {
        let mut records = String::new();
        for name in RECORD_ORDER {
            if let Some((_, glue)) = glues.iter().find(|(ty, _)| ty == name)
                && let Some(arm) = glue.record_arm
            {
                records.push_str(arm);
            }
        }
        let mut text = String::from(TAKE_HEAD);
        text.push_str(&records);
        text.push_str(TAKE_TAIL);
        text
    }

    /// `declaration`, with one arm per declaration item in item order
    /// and the record catch-all last.
    fn declaration_fn(&self, glues: &[(String, catalog::Glue)]) -> String {
        let declarations: Vec<&(String, catalog::Glue)> = glues
            .iter()
            .filter(|(_, glue)| !glue.arm.is_empty())
            .collect();
        let records: Vec<&str> = RECORD_ORDER
            .iter()
            .filter(|name| glues.iter().any(|(ty, _)| ty == **name))
            .copied()
            .collect();
        let mut text = String::from(DECLARATION_HEAD);
        for (_, glue) in declarations {
            text.push_str(glue.arm);
        }
        if records.is_empty() {
            text.push_str("        _ => return None,\n");
        } else {
            let alternatives: Vec<String> = records
                .iter()
                .map(|name| format!("Item::{name}(_)"))
                .collect();
            // One line when it fits rustfmt's width, else one
            // alternative per line, as rustfmt lays a long pattern out.
            let line = format!("        {} => return None,", alternatives.join(" | "));
            let patterns = if line.len() <= 100 {
                line
            } else {
                format!(
                    "        {} => return None,",
                    alternatives.join("\n        | ")
                )
            };
            text.push_str("        // Records reach `take` as `TypedItem::Record`.\n");
            text.push_str(&patterns);
            text.push('\n');
        }
        text.push_str(DECLARATION_TAIL);
        text
    }
}

/// The schema-form entry point: load this schema's documents through
/// the reference processor against the canonical meta-schema.
fn schema_compile_rs() -> String {
    let body = r##"//! The compile entry point: this schema's documents load through the
//! reference processor against the canonical meta-schema, and the engine
//! compiles what the reader hands it.

use std::path::Path;

use kdlith_diagnostic::DiagnosticRecord;
use kdlith_engine::{CheckScope, Definition, Extensions, ReadOptions, Source};

/// Load this schema's definition from its entry documents and compile it
/// under the canonical meta-schema: the definition language every schema is
/// written in.
pub fn load(
    entries: &[&Path],
    extensions: &Extensions,
    scope: CheckScope,
) -> Result<Definition, Vec<DiagnosticRecord>> {
    load_with(entries, extensions, scope, ReadOptions::new())
}

/// Load this schema's definition as [`load`] does, resolving the
/// documents' own import locations under `options`: its project root
/// and the named sources `$name/` locations address.
pub fn load_with(
    entries: &[&Path],
    extensions: &Extensions,
    scope: CheckScope,
    options: ReadOptions,
) -> Result<Definition, Vec<DiagnosticRecord>> {
    let meta_schema = kdlith_schema_kdl::seed(extensions)?;
    kdlith_schema_kdl::load_schema_with(&meta_schema, entries, extensions, scope, options)
}

/// Load this schema's definition as [`load`] does, over documents held
/// in memory instead of read from disk. An in-memory document belongs
/// to no source, so an import inside it without a `$name/` prefix fails
/// closed (`KDLITH-LOC001`).
pub fn load_sources(
    sources: &[Source],
    extensions: &Extensions,
    scope: CheckScope,
) -> Result<Definition, Vec<DiagnosticRecord>> {
    load_sources_with(sources, extensions, scope, ReadOptions::new())
}

/// Load this schema's definition as [`load_sources`] does, resolving the
/// documents' `$name/` import locations in the named sources `options`
/// registers, such as files the host embeds.
pub fn load_sources_with(
    sources: &[Source],
    extensions: &Extensions,
    scope: CheckScope,
    options: ReadOptions,
) -> Result<Definition, Vec<DiagnosticRecord>> {
    let meta_schema = kdlith_schema_kdl::seed(extensions)?;
    kdlith_schema_kdl::load_schema_sources_with(&meta_schema, sources, extensions, scope, options)
}
"##;
    format!("{}\n\n{}", crate::RUST_MARKER, body)
}

const SEED: &str = r##"
/// The canonical meta-schema, compiled from its embedded documents with the
/// engine's seed bootstrap. This is the only definition the bootstrap
/// ever compiles: the reader every other definition flows through is
/// constructed over it.
pub fn seed(extensions: &Extensions) -> Result<Definition, Vec<DiagnosticRecord>> {
    let mut documents = Vec::with_capacity(CANONICAL.len());
    for (path, text) in CANONICAL {
        let parsed = ParsedDocument::parse(path, text).map_err(|record| vec![*record])?;
        documents.push(parsed);
    }
    compile_meta_schema(&documents, extensions)
}
"##;

const LOAD_META_SCHEMA: &str = r##"
/// Load a meta-schema definition from its entry documents and compile it.
/// The documents are read through the reference processor against the
/// canonical meta-schema — the definition language every meta-schema is written
/// in — so their binding diagnostics are reported before compilation
/// begins.
pub fn load_meta_schema(
    entries: &[&Path],
    extensions: &Extensions,
    scope: CheckScope,
) -> Result<Definition, Vec<DiagnosticRecord>> {
    let meta_schema = seed(extensions)?;
    let input = gather(
        &meta_schema,
        Entries::Paths(entries),
        scope,
        ReadOptions::new(),
    )?;
    compile_meta_schema_input(&input, extensions, scope)
}

/// Load a meta-schema definition as [`load_meta_schema`] does, over documents
/// held in memory instead of read from disk. An in-memory document
/// belongs to no source, so an import inside it fails closed
/// (`KDLITH-LOC001`).
pub fn load_meta_schema_sources(
    sources: &[kdlith_engine::Source],
    extensions: &Extensions,
    scope: CheckScope,
) -> Result<Definition, Vec<DiagnosticRecord>> {
    let meta_schema = seed(extensions)?;
    let input = gather(
        &meta_schema,
        Entries::Sources(sources),
        scope,
        ReadOptions::new(),
    )?;
    compile_meta_schema_input(&input, extensions, scope)
}
"##;

const LOAD_SCHEMA: &str = r##"
/// Load a schema definition from its entry documents and compile it
/// under `meta_schema`: the documents are read through the reference
/// processor against the governing meta-schema, so a construct the meta-schema
/// does not admit is rejected with the binding code any processor
/// binding it reports.
pub fn load_schema(
    meta_schema: &Definition,
    entries: &[&Path],
    extensions: &Extensions,
    scope: CheckScope,
) -> Result<Definition, Vec<DiagnosticRecord>> {
    load_schema_with(meta_schema, entries, extensions, scope, ReadOptions::new())
}

/// Load a schema definition as [`load_schema`] does, resolving the
/// documents' own import locations under `options`: its project root
/// and the named sources `$name/` locations address. The uses a type
/// expression names resolve as [`load_schema_with_uses`] resolves them.
pub fn load_schema_with(
    meta_schema: &Definition,
    entries: &[&Path],
    extensions: &Extensions,
    scope: CheckScope,
    options: ReadOptions,
) -> Result<Definition, Vec<DiagnosticRecord>> {
    load_schema_with_uses(
        meta_schema,
        entries,
        extensions,
        scope,
        options,
        UseMode::Referenced,
    )
}

/// Load a schema definition as [`load_schema_with`] does, resolving the
/// uses `mode` selects: each used schema is located in the use source
/// set (`options`, with the `kdlith.lock` beside the first entry when
/// they name none), read through this processor, and compiled as its
/// own definition under `meta_schema`.
pub fn load_schema_with_uses(
    meta_schema: &Definition,
    entries: &[&Path],
    extensions: &Extensions,
    scope: CheckScope,
    options: ReadOptions,
    mode: UseMode,
) -> Result<Definition, Vec<DiagnosticRecord>> {
    let first = entries.first().copied();
    let uses = options.for_uses(first);
    let input = gather(meta_schema, Entries::Paths(entries), scope, options)?;
    let gather_use = |entry: &UseEntry, options: &ReadOptions| {
        gather(meta_schema, Entries::Use(entry), scope, options.clone())
    };
    let root = first.map(|first| (root_identity(&uses, first), first.display().to_string()));
    let mut resolver = SchemaUses::new(meta_schema, extensions, uses, mode, gather_use);
    if let Some((identity, shown)) = root {
        resolver = resolver.with_root(identity, shown);
    }
    compile_schema_input_with_uses(meta_schema, &input, extensions, scope, &mut resolver, mode)
}

/// `options` with each used schema `definition`'s raw subtrees name and
/// its load left unresolved (a raw-only use is untyped), resolved as a
/// load resolves a use from `entries`, or the records saying why not:
/// what a reading validating raw subtrees reads them with.
pub fn with_raw_uses(
    meta_schema: &Definition,
    entries: &[&Path],
    extensions: &Extensions,
    definition: &Definition,
    options: ReadOptions,
) -> ReadOptions {
    let namespaces = kdlith_engine::unresolved_raw_uses(definition);
    if namespaces.is_empty() {
        return options;
    }
    let first = entries.first().copied();
    let uses = options.for_uses(first);
    let gather_use = |entry: &UseEntry, options: &ReadOptions| {
        gather(
            meta_schema,
            Entries::Use(entry),
            CheckScope::Complete,
            options.clone(),
        )
    };
    let root = first.map(|first| (root_identity(&uses, first), first.display().to_string()));
    let mode = UseMode::Referenced;
    let mut resolver = SchemaUses::new(meta_schema, extensions, uses, mode, gather_use);
    if let Some((identity, shown)) = root {
        resolver = resolver.with_root(identity, shown);
    }
    let mut options = options;
    for namespace in namespaces {
        let Some(decl) = definition.used(&namespace) else {
            continue;
        };
        let request = UseRequest::new(&namespace, &decl.path, &decl.version);
        options = match resolver.resolve(&request) {
            Ok((used, entry)) => options.with_raw_schema(namespace, used, Some(entry.shown())),
            Err(records) => options.with_raw_unavailable(namespace, records),
        };
    }
    options
}

/// Load a schema definition as [`load_schema`] does, over documents
/// held in memory instead of read from disk. An in-memory document
/// belongs to no source, so an import inside it without a `$name/`
/// prefix fails closed (`KDLITH-LOC001`).
pub fn load_schema_sources(
    meta_schema: &Definition,
    sources: &[kdlith_engine::Source],
    extensions: &Extensions,
    scope: CheckScope,
) -> Result<Definition, Vec<DiagnosticRecord>> {
    load_schema_sources_with(meta_schema, sources, extensions, scope, ReadOptions::new())
}

/// Load a schema definition as [`load_schema_sources`] does, resolving
/// the documents' `$name/` import locations in the named sources
/// `options` registers, such as files a host embeds.
pub fn load_schema_sources_with(
    meta_schema: &Definition,
    sources: &[kdlith_engine::Source],
    extensions: &Extensions,
    scope: CheckScope,
    options: ReadOptions,
) -> Result<Definition, Vec<DiagnosticRecord>> {
    let uses = options.for_uses(None);
    let input = gather(meta_schema, Entries::Sources(sources), scope, options)?;
    let gather_use = |entry: &UseEntry, options: &ReadOptions| {
        gather(meta_schema, Entries::Use(entry), scope, options.clone())
    };
    let mode = UseMode::Referenced;
    let mut resolver = SchemaUses::new(meta_schema, extensions, uses, mode, gather_use);
    compile_schema_input_with_uses(meta_schema, &input, extensions, scope, &mut resolver, mode)
}
"##;

const GATHER: &str = r##"
/// The documents a load reads: entry files, documents held in memory,
/// or the root document of a used schema.
#[derive(Clone, Copy)]
enum Entries<'a> {
    Paths(&'a [&'a Path]),
    Sources(&'a [kdlith_engine::Source]),
    Use(&'a UseEntry),
}

/// Read `entries` through the typed reader over `meta_schema`, collecting
/// the item stream into compiler input. An error diagnostic, or a
/// broken reader contract, fails the load with the records collected.
fn gather(
    meta_schema: &Definition,
    entries: Entries<'_>,
    scope: CheckScope,
    options: ReadOptions,
) -> Result<DefinitionInput, Vec<DiagnosticRecord>> {
    // The reserved-name check reads through the reading's own backing.
    let host = options.fs();
    let typed = reader(meta_schema)?.with_options(options);
    let mut input = Gathering::default();
    let mut records: Vec<DiagnosticRecord> = Vec::new();
    let mut sink = |item: TypedItem<Item>| take(item, &mut input, &mut records);
    let read = match (scope, entries) {
        (CheckScope::Complete, Entries::Paths(paths)) => typed.read(paths, &mut sink),
        (CheckScope::Local, Entries::Paths(paths)) => typed.read_local(paths, &mut sink),
        (CheckScope::Complete, Entries::Sources(sources)) => typed.read_sources(sources, &mut sink),
        (CheckScope::Local, Entries::Sources(sources)) => {
            typed.read_sources_local(sources, &mut sink)
        }
        // A used schema is read whole, whatever the using load's scope.
        (_, Entries::Use(entry)) => typed.read_use(entry, &mut sink),
        _ => return Err(vec![broken_contract("an unknown checking scope")]),
    };
    let broken = match read {
        Ok(_) => {
            if records
                .iter()
                .any(|record| record.severity == Severity::Error)
            {
                return Err(records);
            }
            None
        }
        Err(error) => Some(error),
    };
    if let Some(error) = broken {
        records.push(broken_contract(&error.to_string()));
        return Err(records);
    }
    // A definition named schema is this processor's meta-schema only when
    // it reads one of the embedded documents or describes its own root.
    let own = CANONICAL.map(|(_, text)| text);
    check_reserved_name_with(&input.definition, &own, host.as_ref())?;
    // A reading's warnings and notes, such as an overridden source, ride
    // on the definition.
    let mut definition = input.definition;
    definition.notes = records;
    Ok(definition)
}

/// The compiler input being gathered, with the documents still open: an
/// imported document's items interrupt its importer's, which resume once
/// the imported document completes.
#[derive(Default)]
struct Gathering {
    definition: DefinitionInput,
    open: Vec<usize>,
    position: usize,
}
"##;

const TAKE_HEAD: &str = r##"
/// One item of the stream, into compiler input.
fn take(item: TypedItem<Item>, input: &mut Gathering, records: &mut Vec<DiagnosticRecord>) {
    match item {
        TypedItem::Document { path, text, .. } => {
            input.open.push(input.definition.documents.len());
            input.definition.documents.push(DocumentInput {
                path,
                text,
                constructs: Vec::new(),
            });
        }
        TypedItem::Declaration { value, span, .. } => {
            push(input, records, declaration(value), span);
        }
        TypedItem::Record { value, span, .. } => match value {
"##;

const TAKE_TAIL: &str = r##"            // A record of any other type is a reader contract this loader
            // cannot proceed past: the meta-schema declares no such record.
            _ => records.push(broken_contract(
                "a definition reading yielded an unknown record",
            )),
        },
        TypedItem::Import(request) => {
            let span = request.site.span.byte_span();
            push(
                input,
                records,
                Some(Construct::Import(ImportInput {
                    path: request.expression,
                    project: request.project,
                    repeated: repeated_name(request.repeated).to_owned(),
                    namespace: request.namespace,
                })),
                span,
            );
        }
        // An include among a declaration's like members: the splice
        // point the expansion pass applies once every type is declared.
        TypedItem::Expansion(request) => {
            let span = request.site.span.byte_span();
            let Some(owner) = request.owner else {
                records.push(broken_contract(
                    "a definition reading yielded an include outside a declaration",
                ));
                return;
            };
            push(
                input,
                records,
                Some(Construct::Include {
                    owner,
                    target: request.target.written,
                    at: request.at,
                }),
                span,
            );
        }
        TypedItem::Diagnostic(record) => records.push(*record),
        // A document's completion closes it; a node scope's carries
        // nothing.
        TypedItem::ScopeComplete(completion) => {
            if completion.scope.is_none() {
                input.open.pop();
            }
        }
        // The reading's sources are provenance, not definition input.
        TypedItem::Sources(_) => {}
        // A definition vocabulary declares no contribution nodes; a
        // reader that yields one here has broken its contract.
        TypedItem::Contribution(_) => {
            records.push(broken_contract(
                "a definition reading yielded a contribution",
            ));
        }
        _ => {
            records.push(broken_contract(
                "a definition reading yielded an unknown item",
            ));
        }
    }
}
"##;

const PUSH: &str = r##"
/// Append one located construct to the innermost open document.
fn push(
    input: &mut Gathering,
    records: &mut Vec<DiagnosticRecord>,
    construct: Option<Construct>,
    span: ByteSpan,
) {
    let Some(construct) = construct else { return };
    let open = input.open.last().copied();
    let Some(document) = open.and_then(|doc| input.definition.documents.get_mut(doc)) else {
        records.push(broken_contract("a construct arrived before its document"));
        return;
    };
    document.constructs.push(Located {
        item: construct,
        span,
        position: input.position,
    });
    input.position += 1;
}
"##;

const BROKEN_CONTRACT: &str = r##"
/// The record for a reader contract this loader cannot proceed past.
fn broken_contract(reason: &str) -> DiagnosticRecord {
    const MISMATCH: &str = "KDLITH-GEN003";
    DiagnosticRecord::from_code(MISMATCH)
        .expect("the processor mismatch code is registered and never retired")
        .with_message(format!(
            "the definition reading broke its contract: {reason}"
        ))
        .with_origin("processor")
}
"##;

const DECLARATION_HEAD: &str = r##"
/// A declaration's typed value, into the construct it declares.
fn declaration(value: Item) -> Option<Construct> {
    let construct = match value {
"##;

const DECLARATION_TAIL: &str = r##"    };
    Some(construct)
}
"##;

const DEFAULT: &str = r##"
/// The default a bound fallback spells: literal or computed, never
/// silently dropped — the binder's case dispatch selected one variant.
fn default(spec: &DefaultSpec) -> DefaultInput {
    match spec {
        DefaultSpec::Literal(literal) => DefaultInput {
            computed: false,
            value: Some(literal.value.clone()),
            dependencies: Vec::new(),
        },
        DefaultSpec::Computed(computed) => DefaultInput {
            computed: true,
            value: None,
            dependencies: computed.dependencies.clone(),
        },
    }
}
"##;

const CONSTRAINT: &str = r##"
fn constraint(constraint: &Constraint) -> ConstraintInput {
    let (input, severity, message, conditions) = match constraint {
        Constraint::AllOrNone(all_or_none) => (
            ConstraintInput::AllOrNone {
                fields: all_or_none
                    .fields
                    .iter()
                    .map(|field| field.as_str().to_owned())
                    .collect(),
            },
            all_or_none.severity,
            &all_or_none.message,
            &all_or_none.conditions,
        ),
        Constraint::Requires(requires) => (
            ConstraintInput::Requires {
                field: requires.field.as_str().to_owned(),
                required: requires.other_field.as_str().to_owned(),
            },
            requires.severity,
            &requires.message,
            &requires.conditions,
        ),
        Constraint::Bound(bound) => (
            ConstraintInput::Bound {
                field: bound.field.as_str().to_owned(),
                min: bound.min.as_ref().map(|end| end.as_str().to_owned()),
                max: bound.max.as_ref().map(|end| end.as_str().to_owned()),
                above: bound.above.as_ref().map(|end| end.as_str().to_owned()),
                below: bound.below.as_ref().map(|end| end.as_str().to_owned()),
            },
            bound.severity,
            &bound.message,
            &bound.conditions,
        ),
        Constraint::Length(length) => (
            ConstraintInput::Length {
                field: length.field.as_str().to_owned(),
                min: length.min,
                max: length.max,
            },
            length.severity,
            &length.message,
            &length.conditions,
        ),
        Constraint::TextLength(text_length) => (
            ConstraintInput::TextLength {
                field: text_length.field.as_str().to_owned(),
                min: text_length.min,
                max: text_length.max,
                words: matches!(text_length.unit, Some(TextUnit::Words)),
            },
            text_length.severity,
            &text_length.message,
            &text_length.conditions,
        ),
        Constraint::Matches(matches) => (
            ConstraintInput::Matches {
                field: matches.field.as_str().to_owned(),
                pattern: matches.pattern.clone(),
            },
            matches.severity,
            &matches.message,
            &matches.conditions,
        ),
        Constraint::Excludes(excludes) => (
            ConstraintInput::Excludes {
                field: excludes.field.as_str().to_owned(),
                pattern: excludes.pattern.clone(),
            },
            excludes.severity,
            &excludes.message,
            &excludes.conditions,
        ),
        Constraint::Distinct(distinct) => (
            ConstraintInput::Distinct {
                field: distinct.field.as_str().to_owned(),
            },
            distinct.severity,
            &distinct.message,
            &distinct.conditions,
        ),
        Constraint::AtMostOne(at_most_one) => (
            ConstraintInput::AtMostOne {
                fields: at_most_one
                    .fields
                    .iter()
                    .map(|field| field.as_str().to_owned())
                    .collect(),
            },
            at_most_one.severity,
            &at_most_one.message,
            &at_most_one.conditions,
        ),
        Constraint::ExactlyOneField(exactly_one_field) => (
            ConstraintInput::ExactlyOneField {
                fields: exactly_one_field
                    .fields
                    .iter()
                    .map(|field| field.as_str().to_owned())
                    .collect(),
            },
            exactly_one_field.severity,
            &exactly_one_field.message,
            &exactly_one_field.conditions,
        ),
        Constraint::AtLeastOneField(at_least_one_field) => (
            ConstraintInput::AtLeastOneField {
                fields: at_least_one_field
                    .fields
                    .iter()
                    .map(|field| field.as_str().to_owned())
                    .collect(),
            },
            at_least_one_field.severity,
            &at_least_one_field.message,
            &at_least_one_field.conditions,
        ),
    };
    let input = match severity {
        Some(RuleSeverity::Warning) => ConstraintInput::Warning {
            constraint: Box::new(input),
        },
        _ => input,
    };
    let input = match message {
        Some(message) => ConstraintInput::Told {
            constraint: Box::new(input),
            message: message.clone(),
        },
        None => input,
    };
    match conditions.as_deref() {
        None | Some([]) => input,
        Some(any) => ConstraintInput::When {
            constraint: Box::new(input),
            any: any
                .iter()
                .map(|when| (when.field.as_str().to_owned(), when.equals.clone()))
                .collect(),
        },
    }
}
"##;

const NODE_INPUT: &str = r##"
fn node_input(node: NodeDef) -> NodeInput {
    let value = node.value.map(|value| DependentInput {
        target: value.against.target.as_str().to_owned(),
        member: value.against.member.as_str().to_owned(),
        choices: value
            .against
            .choices
            .map(|choices| choices.as_str().to_owned()),
        codec: value.codec.member().to_owned(),
    });
    let value_from_path = node.value_from_path.map(|binding| PathValueInput {
        field: binding.field.as_str().to_owned(),
    });
    let (cases, otherwise) = match node.cases {
        Some(dispatch) => {
            let otherwise = dispatch
                .otherwise
                .map(|fallback| fallback.ty.as_str().to_owned());
            let cases = dispatch
                .cases
                .iter()
                .map(|rule| CaseInput {
                    property: rule.property.as_str().to_owned(),
                    equals: rule.equals.clone(),
                    ty: rule.ty.as_str().to_owned(),
                    fields: rule
                        .fields
                        .iter()
                        .map(|(name, binding)| field_binding(name.as_str().to_owned(), binding))
                        .collect(),
                    children: rule
                        .children
                        .iter()
                        .map(|(name, rule)| child_rule(name.as_str(), rule))
                        .collect(),
                    children_groups: rule
                        .children_groups
                        .iter()
                        .map(|(name, rule)| child_rule(name.as_str(), rule))
                        .collect(),
                })
                .collect();
            (cases, otherwise)
        }
        None => (Vec::new(), None),
    };
    NodeInput {
        name: node.name.as_str().to_owned(),
        aliases: node
            .aliases
            .iter()
            .flatten()
            .map(|name| name.as_str().to_owned())
            .collect(),
        role: node.role.as_ref().map(|role| role.member().to_owned()),
        ty: node.ty.as_ref().map(|ty| ty.as_str().to_owned()),
        parent: node
            .parent
            .as_ref()
            .map(|parent| parent.as_str().to_owned()),
        parents: node
            .parents
            .as_ref()
            .map(|parents| parents.iter().map(|p| p.as_str().to_owned()).collect()),
        parent_group: node
            .parent_group
            .as_ref()
            .map(|group| group.as_str().to_owned()),
        root: node.root,
        profile: node
            .profile
            .as_ref()
            .map(|profile| profile.as_str().to_owned()),
        fields: node
            .fields
            .iter()
            .map(|(name, binding)| field_binding(name.as_str().to_owned(), binding))
            .chain(node.raw.as_ref().map(raw_binding))
            .collect(),
        children: node
            .children
            .iter()
            .map(|(name, rule)| child_rule(name.as_str(), rule))
            .collect(),
        children_groups: node
            .children_groups
            .iter()
            .map(|(name, rule)| child_rule(name.as_str(), rule))
            .collect(),
        effects: node
            .effects
            .iter()
            .map(|group| EffectGroupInput {
                target: group.target.member().to_owned(),
                effects: group.effects.iter().map(effect).collect(),
                replace: group.replace.unwrap_or(false),
            })
            .collect(),
        groups: node
            .groups
            .iter()
            .map(|group| ChildGroupInput {
                kind: GroupKind::ExactlyOne,
                nodes: group.nodes.iter().map(|n| n.as_str().to_owned()).collect(),
                severity: group.severity.map(|severity| severity.member().to_owned()),
                message: group.message.clone(),
            })
            .chain(
                node.at_least_one
                    .iter()
                    .flatten()
                    .map(|group| ChildGroupInput {
                        kind: GroupKind::AtLeastOne,
                        nodes: group.nodes.iter().map(|n| n.as_str().to_owned()).collect(),
                        severity: group.severity.map(|severity| severity.member().to_owned()),
                        message: group.message.clone(),
                    }),
            )
            .collect(),
        descendants: node
            .descendants
            .iter()
            .map(|rule| DescendantRuleInput {
                name: rule.name.as_str().to_owned(),
                min: rule.min_occurs,
                max: rule.max_occurs,
            })
            .collect(),
        sequence: node.sequence.as_ref().map(|sequence| SequenceInput {
            steps: sequence
                .steps
                .iter()
                .map(|step| StepInput {
                    name: step.name.as_ref().map(|name| name.as_str().to_owned()),
                    alternatives: step
                        .alternatives
                        .as_ref()
                        .map(|alternatives| {
                            alternatives
                                .nodes
                                .iter()
                                .map(|name| name.as_str().to_owned())
                                .collect()
                        })
                        .unwrap_or_default(),
                    min: step.min_occurs,
                    max: step.max_occurs,
                    unbounded: step.unbounded.unwrap_or(false),
                })
                .collect(),
        }),
        value,
        value_from_path,
        cases,
        otherwise,
        identity: node.identity.as_ref().map(|identity| IdentityInput {
            domain: identity.domain.name.as_str().to_owned(),
            scope: identity.domain.scope.map(|scope| scope.member().to_owned()),
            referenced: identity.referenced.as_ref().map(|rule| ReferencedInput {
                severity: rule.severity.map(|severity| severity.member().to_owned()),
                unless: rule.unless.as_ref().map(|field| field.as_str().to_owned()),
            }),
            form: identity.compose.form.member().to_owned(),
            fields: identity
                .compose
                .fields
                .iter()
                .map(|field| field.as_str().to_owned())
                .collect(),
        }),
        description: node.description,
        annotations: node
            .annotations
            .iter()
            .flatten()
            .map(|fact| NodeAnnotationInput {
                name: fact.name.as_str().to_owned(),
                value: fact.value.clone(),
            })
            .collect(),
        layout: node.layout.as_ref().map(layout_input),
    }
}

/// A raw subtree binding, as the field binding of the field its text
/// fills; it lands after the node's other field bindings.
fn raw_binding(raw: &RawBinding) -> FieldBindingInput {
    FieldBindingInput {
        name: raw.field.as_str().to_owned(),
        ty: raw.ty.as_ref().map(|ty| ty.as_str().to_owned()),
        sources: vec![SourceInput::Raw {
            schema: raw.schema.as_ref().map(|schema| schema.as_str().to_owned()),
            profile: raw
                .profile
                .as_ref()
                .map(|profile| profile.as_str().to_owned()),
        }],
        ..FieldBindingInput::default()
    }
}
"##;

const FIELD_BINDING: &str = r##"
/// One field binding, its shorthand spellings and its `from` sources
/// arriving as the one source list they compile to.
fn field_binding(name: String, binding: &FieldBinding) -> FieldBindingInput {
    let mut sources = Vec::new();
    if let Some(index) = binding.arg {
        sources.push(SourceInput::Argument(index));
    }
    if let Some(property) = &binding.property {
        sources.push(SourceInput::Property(property.as_str().to_owned()));
    }
    if let Some(child) = &binding.child {
        sources.push(SourceInput::Child {
            name: child.as_str().to_owned(),
            sources: Vec::new(),
            compact: false,
        });
    }
    if let Some(slot) = &binding.context {
        sources.push(SourceInput::Context {
            slot: slot.as_str().to_owned(),
            policy: None,
        });
    }
    sources.extend(binding.sources.iter().map(source));
    FieldBindingInput {
        name,
        ty: binding.ty.as_ref().map(|ty| ty.as_str().to_owned()),
        sources,
        qualify_from: binding
            .qualify_from
            .as_ref()
            .map(|slot| slot.as_str().to_owned()),
        collision: binding
            .collision
            .map(|collision| collision.member().to_owned()),
        duplicate_keys: binding
            .duplicate_keys
            .map(|policy| policy.member().to_owned()),
    }
}
"##;

const SOURCE: &str = r##"
fn source(input: &Source) -> SourceInput {
    match input {
        Source::Argument(argument) => SourceInput::Argument(argument.index),
        Source::Args(_) => SourceInput::Args,
        Source::Property(property) => SourceInput::Property(property.name.as_str().to_owned()),
        Source::Child(child) => SourceInput::Child {
            name: child.name.as_str().to_owned(),
            sources: child.sources.iter().map(&source).collect(),
            compact: child.compact.unwrap_or(false),
        },
        Source::Children(children) => SourceInput::Children {
            name: children.name.as_str().to_owned(),
            sources: children.sources.iter().map(&source).collect(),
            compact: children.compact.unwrap_or(false),
        },
        Source::ChildrenGroup(children_group) => SourceInput::ChildrenGroup {
            name: children_group.name.as_str().to_owned(),
        },
        Source::ChildGroup(child_group) => SourceInput::ChildGroup {
            name: child_group.name.as_str().to_owned(),
        },
        Source::Entries(entries) => SourceInput::Entries {
            node: entries.node.as_str().to_owned(),
            key: entries.key.clone(),
            value: entries.value.as_str().to_owned(),
        },
        Source::Expand(expand) => SourceInput::Expand {
            target: expand.target.as_str().to_owned(),
            member: expand.member.as_str().to_owned(),
        },
        Source::Context(context) => SourceInput::Context {
            slot: context.slot.as_str().to_owned(),
            policy: context.policy.map(|policy| policy.member().to_owned()),
        },
        Source::Ordinal(ordinal) => SourceInput::Ordinal {
            key: ordinal.key.as_ref().map(|key| key.as_str().to_owned()),
        },
        Source::Parent(parent) => SourceInput::Parent {
            field: parent.field.as_str().to_owned(),
        },
    }
}
"##;

const EFFECT: &str = r##"
fn effect(effect: &Effect) -> EffectInput {
    match effect {
        Effect::Set(set) => EffectInput::Set {
            slot: set.slot.as_str().to_owned(),
            field: set.field.as_ref().map(|field| field.as_str().to_owned()),
            value: set.value.clone(),
            layer: set.layer.as_ref().map(|layer| layer.as_str().to_owned()),
        },
        Effect::Remove(remove) => EffectInput::Remove {
            slot: remove.slot.as_str().to_owned(),
        },
        Effect::RemoveFromArgs(remove) => EffectInput::RemoveArgs {
            field: remove.field.as_str().to_owned(),
        },
        Effect::Clear(clear) => EffectInput::Clear {
            namespace: clear.namespace.as_str().to_owned(),
        },
        Effect::Handler(handler) => EffectInput::Handler {
            name: handler.name.as_str().to_owned(),
        },
    }
}
"##;

const CHILD_RULE: &str = r##"
/// One children rule with its when branches, in written order.
fn child_rule(name: &str, rule: &ChildRule) -> ChildRuleInput {
    ChildRuleInput {
        name: name.to_owned(),
        min: rule.min_occurs,
        max: rule.max_occurs,
        branches: rule.branches.iter().flatten().map(condition).collect(),
        severity: rule.severity.map(|severity| severity.member().to_owned()),
        message: rule.message.clone(),
    }
}

fn condition(input: &Condition) -> ConditionInput {
    match input {
        Condition::When(when) => ConditionInput::When {
            property: when.property.as_str().to_owned(),
            equals: when.equals.clone(),
            min: when.min_occurs,
            max: when.max_occurs,
        },
        Condition::WhenAll(group) => ConditionInput::All {
            members: group.members.iter().map(condition).collect(),
            min: group.min_occurs,
            max: group.max_occurs,
        },
        Condition::WhenAny(group) => ConditionInput::Any {
            members: group.members.iter().map(condition).collect(),
            min: group.min_occurs,
            max: group.max_occurs,
        },
    }
}
"##;

const REPEATED_NAME: &str = r##"
fn repeated_name(repeated: Repeated) -> &'static str {
    match repeated {
        Repeated::Reject => "reject",
        Repeated::Coalesce => "coalesce",
        Repeated::Instantiate => "instantiate",
        _ => "reject",
    }
}
"##;

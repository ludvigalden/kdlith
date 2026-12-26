//! The self-hosted compiler entry point: definition documents load
//! through this processor's own typed reader, and the engine compiles
//! what the reader hands it (see
//! context.internal/reference/40_engine_contract.md for the seed cycle).

use std::path::Path;

use kdlith_diagnostic::{ByteSpan, DiagnosticRecord, Severity};
use kdlith_engine::{
    AcyclicInput, AnnotationInput, CaptureInput, CaseInput, CheckScope, ChildGroupInput,
    ChildRuleInput, ConditionInput, ConstraintInput, Construct, DefaultInput, Definition,
    DefinitionInput, DependentInput, DescendantRuleInput, DocumentInput, DocumentRuleInput,
    EffectGroupInput, EffectInput, Extensions, FieldBindingInput, FieldInput, FormatInput,
    GroupInput, GroupKind, IdentityInput, ImportInput, LayoutInput, Located, LocationsInput,
    MatchRuleInput, MemberInput, NodeAnnotationInput, NodeInput, OpenWorldInput, ParsedDocument,
    PathValueInput, ProfileInput, ProviderInput, QualifierInput, ReadOptions, ReferenceInput,
    ReferencedInput, ResolutionInput, SchemaUses, SequenceInput, SlotInput, SourceContextInput,
    SourceFieldInput, SourceInput, StepInput, TextReferenceInput, TypeInput, TypedItem, UseEntry,
    UseInput, UseMode, UseRequest, UseResolver, ValidatorInput, VariantInput,
    check_reserved_name_with, compile_meta_schema, compile_meta_schema_input,
    compile_schema_input_with_uses, root_identity,
};
use kdlith_runtime::Repeated;

use crate::processors::{Item, reader};
use crate::types::{
    AnnotationDef, AssetType, ChildRule, CodecType, Condition, Constraint, DefaultSpec,
    DocumentRule, Effect, EnumType, FieldBinding, LayoutRule, LocationsRule, MapType, MatchRule,
    NodeDef, NodeGroupDef, ObjectType, ProfileDef, RawBinding, ReferenceDef, ResolutionPolicyDef,
    RuleSeverity, SchemaUse, SecretProvider, Source, StringType, TextUnit, UnionType,
};

/// The canonical meta-schema's contributing documents, copied into
/// `OUT_DIR` by `build.rs` from the kdlith checkout at build time.
const CANONICAL: [(&str, &str); 4] = [
    (
        "types.kdl",
        include_str!(concat!(env!("OUT_DIR"), "/schema/types.kdl")),
    ),
    (
        "bindings.kdl",
        include_str!(concat!(env!("OUT_DIR"), "/schema/bindings.kdl")),
    ),
    (
        "context.kdl",
        include_str!(concat!(env!("OUT_DIR"), "/schema/context.kdl")),
    ),
    (
        "documents.kdl",
        include_str!(concat!(env!("OUT_DIR"), "/schema/documents.kdl")),
    ),
];

/// The meta-schema version the embedded documents declare.
pub const CANONICAL_VERSION: &str = "0";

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
            Item::DocumentRule(rule) => {
                let DocumentRule { first, following } = rule;
                push(
                    input,
                    records,
                    Some(Construct::Rule(DocumentRuleInput {
                        first: first.map(|first| {
                            first
                                .exactly_one
                                .iter()
                                .map(|name| name.as_str().to_owned())
                                .collect()
                        }),
                        following: following
                            .iter()
                            .map(|name| name.as_str().to_owned())
                            .collect(),
                    })),
                    span,
                );
            }
            // A source-context block is a record: a statement about the
            // documents a definition reads, never referenced by name.
            Item::SourceContextDef(block) => push(
                input,
                records,
                Some(Construct::SourceContext(SourceContextInput {
                    mode: block.mode.member().to_owned(),
                    fields: block
                        .fields
                        .iter()
                        .map(|(name, field)| SourceFieldInput {
                            name: name.as_str().to_owned(),
                            ty: field.ty.as_str().to_owned(),
                            sources: field
                                .sources
                                .iter()
                                .map(|_| "path-stem".to_owned())
                                .collect(),
                        })
                        .collect(),
                })),
                span,
            ),
            // A schema root's locations rule is a record: the patterns its
            // imports admit, never referenced by name.
            Item::LocationsRule(rule) => push(
                input,
                records,
                Some(Construct::Locations(locations_input(&rule))),
                span,
            ),
            // A schema root's layout rule is a record: how the documents
            // the schema reads are formatted, never referenced by name.
            Item::LayoutRule(rule) => push(
                input,
                records,
                Some(Construct::Layout(layout_input(&rule))),
                span,
            ),
            // A schema use is a record: a statement about another schema,
            // which the compiler resolves when a type names its namespace.
            Item::SchemaUse(SchemaUse {
                path,
                namespace,
                version,
            }) => push(
                input,
                records,
                Some(Construct::Use(UseInput {
                    path: path.as_str().to_owned(),
                    namespace: namespace.as_str().to_owned(),
                    version,
                })),
                span,
            ),
            // A record of any other type is a reader contract this loader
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

/// A declaration's typed value, into the construct it declares.
fn declaration(value: Item) -> Option<Construct> {
    let construct = match value {
        Item::StringType(StringType {
            name,
            parameters,
            format,
            width,
            precision,
            schemes,
            spelling,
            least,
            format_message,
            references,
            pattern,
            validator,
            validator_version,
            min_length,
            max_length,
            layout,
        }) => Construct::Type(TypeInput::String {
            name: name.as_str().to_owned(),
            parameters: parameters
                .iter()
                .flatten()
                .map(|parameter| parameter.as_str().to_owned())
                .collect(),
            format: format.map(|format| {
                Box::new(FormatInput {
                    format: format.member().to_owned(),
                    width,
                    precision: precision.map(|least| least.member().to_owned()),
                    schemes,
                    spelling: spelling.map(|spelling| spelling.member().to_owned()),
                    least,
                })
            }),
            format_message,
            pattern: pattern.as_ref().map(|rule| rule.regex.clone()),
            pattern_message: pattern.and_then(|rule| rule.message),
            validator: validator.map(|validator| ValidatorInput {
                name: validator.as_str().to_owned(),
                version: validator_version,
            }),
            min_length: min_length.as_ref().map(|rule| rule.characters),
            min_length_message: min_length.and_then(|rule| rule.message),
            max_length: max_length.as_ref().map(|rule| rule.characters),
            max_length_message: max_length.and_then(|rule| rule.message),
            layout: layout.map(|layout| layout.member().to_owned()),
            references: references
                .iter()
                .flatten()
                .map(|reference| TextReferenceInput {
                    ty: reference.ty.as_str().to_owned(),
                    pattern: reference.r#match.clone(),
                })
                .collect(),
        }),
        Item::EnumType(EnumType {
            name,
            parameters,
            members,
        }) => Construct::Type(TypeInput::Enum {
            name: name.as_str().to_owned(),
            parameters: parameters
                .iter()
                .flatten()
                .map(|parameter| parameter.as_str().to_owned())
                .collect(),
            members: members
                .iter()
                .map(|(name, member)| MemberInput {
                    name: name.as_str().to_owned(),
                    description: member.description.clone(),
                })
                .collect(),
        }),
        Item::ObjectType(ObjectType {
            name,
            parameters,
            fields,
            constraints,
        }) => Construct::Type(TypeInput::Object {
            name: name.as_str().to_owned(),
            parameters: parameters
                .iter()
                .flatten()
                .map(|parameter| parameter.as_str().to_owned())
                .collect(),
            fields: fields
                .iter()
                .map(|(name, field)| FieldInput {
                    name: name.as_str().to_owned(),
                    ty: field.ty.as_str().to_owned(),
                    description: field.description.clone(),
                    documented_default: field.documented_default.clone(),
                    // The bound fallback spells the default: the literal
                    // alternative supplies an absent value; the computed
                    // one is a descriptor the processor never computes.
                    default: field.fallback.as_ref().map(default),
                    sensitivity: field.sensitivity.map(|s| s.member().to_owned()),
                    merge: field.merge.map(|m| m.member().to_owned()),
                })
                .collect(),
            constraints: constraints.iter().map(constraint).collect(),
        }),
        Item::UnionType(UnionType {
            name,
            parameters,
            variants,
        }) => Construct::Type(TypeInput::Union {
            name: name.as_str().to_owned(),
            parameters: parameters
                .iter()
                .flatten()
                .map(|parameter| parameter.as_str().to_owned())
                .collect(),
            variants: variants
                .iter()
                .map(|(name, variant)| VariantInput {
                    discriminator: name.as_str().to_owned(),
                    ty: variant.ty.as_str().to_owned(),
                    prefix: variant.prefix.clone(),
                })
                .collect(),
        }),
        Item::MapType(MapType {
            name,
            parameters,
            key_type,
            value_type,
        }) => Construct::Type(TypeInput::Map {
            name: name.as_str().to_owned(),
            parameters: parameters
                .iter()
                .flatten()
                .map(|parameter| parameter.as_str().to_owned())
                .collect(),
            key: key_type.as_str().to_owned(),
            value: value_type.as_str().to_owned(),
        }),
        Item::CodecType(CodecType {
            name,
            parameters,
            output,
            r#match: pattern,
            captures,
            namespace,
        }) => Construct::Type(TypeInput::Codec {
            name: name.as_str().to_owned(),
            parameters: parameters
                .iter()
                .flatten()
                .map(|parameter| parameter.as_str().to_owned())
                .collect(),
            output: output.as_str().to_owned(),
            pattern,
            captures: captures
                .iter()
                .map(|(name, capture)| CaptureInput {
                    name: name.as_str().to_owned(),
                    ty: capture.ty.as_str().to_owned(),
                })
                .collect(),
            namespace: namespace.map(|namespace| namespace.as_str().to_owned()),
        }),
        Item::AssetType(AssetType {
            name,
            kind,
            extensions,
            base,
            patterns,
            digest,
        }) => Construct::Type(TypeInput::Asset {
            name: name.as_str().to_owned(),
            kind: kind.map(|kind| kind.member().to_owned()),
            extensions: extensions.unwrap_or_default(),
            base: base.map(|base| base.member().to_owned()),
            patterns: patterns.unwrap_or(false),
            digest: digest.unwrap_or(false),
        }),
        Item::NodeDef(node) => Construct::Node(Box::new(node_input(node))),
        Item::AnnotationDef(AnnotationDef { name, ty, required }) => {
            Construct::Annotation(AnnotationInput {
                name: name.as_str().to_owned(),
                ty: ty.as_str().to_owned(),
                required: required.is_some(),
            })
        }
        Item::NodeGroupDef(NodeGroupDef { name, nodes }) => Construct::Group(GroupInput {
            name: name.as_str().to_owned(),
            nodes: nodes.iter().map(|node| node.as_str().to_owned()).collect(),
        }),
        Item::SlotDef(slot) => Construct::Slot(SlotInput {
            name: slot.name.as_str().to_owned(),
            ty: slot.ty.as_str().to_owned(),
            namespace: slot.namespace.as_ref().map(|ns| ns.as_str().to_owned()),
            description: slot.description,
            accumulate: slot
                .accumulate
                .as_ref()
                .map(|policy| policy.op.member().to_owned()),
            accumulate_duplicates: slot
                .accumulate
                .as_ref()
                .map(|policy| policy.duplicates.member().to_owned()),
            duplicates: Some(slot.duplicates.member().to_owned()),
            layers: slot.layers.as_ref().map(|layers| {
                layers
                    .iter()
                    .map(|layer| layer.as_str().to_owned())
                    .collect()
            }),
        }),
        Item::ProfileDef(ProfileDef {
            name,
            extends,
            default,
            roots,
            locations,
            r#match,
        }) => Construct::Profile(ProfileInput {
            name: name.as_str().to_owned(),
            extends: extends.map(|parent| parent.as_str().to_owned()),
            default,
            roots: roots.map(|roots| {
                roots
                    .allow
                    .iter()
                    .map(|ty| ty.as_str().to_owned())
                    .collect()
            }),
            locations: locations.as_ref().map(locations_input),
            rules: r#match.map(|block| {
                block
                    .rules
                    .iter()
                    .map(|rule| {
                        let (kind, text) = match rule {
                            MatchRule::PathSuffix(rule) => ("path-suffix", &rule.text),
                            MatchRule::PathPrefix(rule) => ("path-prefix", &rule.text),
                            MatchRule::FileName(rule) => ("file-name", &rule.text),
                        };
                        MatchRuleInput {
                            kind: kind.to_owned(),
                            text: text.as_str().to_owned(),
                        }
                    })
                    .collect()
            }),
        }),
        Item::ReferenceDef(ReferenceDef {
            name,
            target,
            also_target,
            codec,
            lookup,
            qualification,
            qualify_from,
            qualifiers,
            open_world,
            acyclic,
        }) => Construct::Reference(ReferenceInput {
            name: name.as_str().to_owned(),
            target: target.as_str().to_owned(),
            also_target: also_target.clone(),
            codec: codec.as_ref().map(|codec| codec.as_str().to_owned()),
            lookup: lookup.as_ref().map(|domain| domain.as_str().to_owned()),
            qualification: qualification.member().to_owned(),
            qualify_from: qualify_from.as_ref().map(|slot| slot.as_str().to_owned()),
            qualifiers: qualifiers
                .iter()
                .map(|qualifier| QualifierInput {
                    name: qualifier.name.as_str().to_owned(),
                    ty: qualifier.ty.as_ref().map(|ty| ty.as_str().to_owned()),
                    from_field: qualifier
                        .from_field
                        .as_ref()
                        .map(|field| field.as_str().to_owned()),
                    // A declared qualifier is required unless it says
                    // otherwise.
                    required: qualifier.required.unwrap_or(true),
                })
                .collect(),
            open_world: open_world.as_ref().map(|arm| OpenWorldInput {
                system_member: arm.system_member.as_str().to_owned(),
                values: arm.values.as_str().to_owned(),
            }),
            acyclic: acyclic.map(|rule| AcyclicInput {
                severity: rule.severity.map(|severity| severity.member().to_owned()),
            }),
        }),
        Item::ResolutionPolicyDef(ResolutionPolicyDef {
            resolver,
            layers,
            selection,
            duplicates,
            missing,
        }) => Construct::Resolution(ResolutionInput {
            resolver: resolver.as_str().to_owned(),
            layers: layers.unwrap_or_default(),
            selection: selection.member().to_owned(),
            duplicates: duplicates.member().to_owned(),
            missing: missing.member().to_owned(),
        }),
        Item::SecretProvider(SecretProvider { id, ttl, command }) => {
            Construct::Provider(ProviderInput {
                id: id.as_str().to_owned(),
                ttl,
                command,
            })
        }
        // Records reach `take` as `TypedItem::Record`.
        Item::DocumentRule(_)
        | Item::SourceContextDef(_)
        | Item::LocationsRule(_)
        | Item::LayoutRule(_)
        | Item::SchemaUse(_) => return None,
    };
    Some(construct)
}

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

/// A locations rule as compiler input: each pattern kind admitted only
/// when declared, an empty match allowed only when declared.
fn locations_input(rule: &LocationsRule) -> LocationsInput {
    let patterns = rule.patterns.as_ref();
    LocationsInput {
        star: patterns.is_some_and(|rules| rules.star.unwrap_or(false)),
        doublestar: patterns.is_some_and(|rules| rules.doublestar.unwrap_or(false)),
        braces: patterns.is_some_and(|rules| rules.braces.unwrap_or(false)),
        allow_empty: rule.allow_empty.unwrap_or(false),
    }
}

/// A layout rule, into its compiler input.
fn layout_input(rule: &LayoutRule) -> LayoutInput {
    LayoutInput {
        width: rule.width,
        content_width: rule.content_width,
        order: rule.order.map(|order| order.member().to_owned()),
    }
}

fn repeated_name(repeated: Repeated) -> &'static str {
    match repeated {
        Repeated::Reject => "reject",
        Repeated::Coalesce => "coalesce",
        Repeated::Instantiate => "instantiate",
        _ => "reject",
    }
}

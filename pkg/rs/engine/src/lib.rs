//! The kdlith engine: loads and compiles definitions once into linked
//! catalogs and a processing plan, binds documents through that plan,
//! and reads them into a typed processor's own types.
#[cfg(test)]
mod anchor_tests;
mod assets;
mod bind;
mod bindings;
mod cache;
mod compile;
mod cycles;
mod data;
mod decode;
mod definition;
mod demand;
mod diag;
mod digest;
mod distinct;
mod documents;
mod export;
mod extensions;
mod formats;
#[cfg(all(test, unix))]
mod fs_tests;
mod image;
mod json_schema;
mod link;
mod list;
mod locations;
mod manifest;
mod message;
mod names;
mod node_form;
mod overlap;
mod pattern;
mod plain;
mod plan;
mod raw_check;
mod resolution;
mod slot_secrets;
mod snapshot_store;
mod snapshots;
mod source_context;
mod sources;
mod structure;
mod summary;
mod symbols;
mod syntax;
mod type_expr;
mod typed;
mod types;
mod uses;
mod value_resolver;
pub mod wire;
mod withhold;

pub use bind::{BindFrame, Binder, BindingSession, EntryValue, NodeStart, ParseEvents};
pub use bindings::{
    Arity, BindingCatalog, BindingCodec, CaseRule, ChildGroup, ChildPlan, ChildRule, Collision,
    Condition, ContextPolicy, DependentBinding, DescendantRule, DuplicateKeys, Effect, EffectGroup,
    EffectTarget, FieldBinding, GroupKind, IdentityDecl, LayoutDecl, LayoutOrder, NodeAnnotation,
    NodeDecl, NodeDeclId, ParentKey, PathValueBinding, Placement, ReferencedRule, Role, Scope,
    ScopeId, SequenceDecl, SequenceStep, SetFrom, Source as FieldSource, WhenBranch,
};
pub use cache::{DerivedState, derive_state};
pub use compile::input::{
    AcyclicInput, AnnotationInput, CaptureInput, CaseInput, ChildGroupInput, ChildRuleInput,
    ConditionInput, ConstraintInput, Construct, DefaultInput, DefinitionInput, DependentInput,
    DescendantRuleInput, DocumentInput, DocumentRuleInput, EffectGroupInput, EffectInput,
    FieldBindingInput, FieldInput, FormatInput, GroupInput, IdentityInput, ImportInput,
    LayoutInput, Located, LocationsInput, MatchRuleInput, MemberInput, NodeAnnotationInput,
    NodeInput, OpenWorldInput, PathValueInput, ProfileInput, ProviderInput, QualifierInput,
    ReferenceInput, ReferencedInput, ResolutionInput, SequenceInput, SlotInput, SourceContextInput,
    SourceFieldInput, SourceInput, StepInput, TextReferenceInput, TypeInput, UseInput,
    ValidatorInput, VariantInput,
};
pub use compile::{
    META_SCHEMA_VERSION, check_reserved_name, check_reserved_name_with, compile_meta_schema,
    compile_meta_schema_input, compile_schema_input, compile_schema_input_with_uses,
};
pub use data::{
    BoundResult, DataReader, EntryContext, LOCK_FILE, ReadOptions, RecordContext, Restored,
    STDIN_ENTRY, Source, SourceHome,
};
pub use definition::{
    AccumulateOp, AnnotationDecl, CheckScope, Definition, DefinitionKind, DocumentRule,
    DuplicateTreatment, ImportDecl, LocationsDecl, META_SCHEMA_NAME, MatchKind, MatchRule,
    MergeDuplicates, MissingRequirement, Patterns, ProfileDecl, ProfileSelection, ProviderDecl,
    Qualification, QualifierDecl, ReferenceDecl, ResolutionPolicyDecl, ResolutionSelection,
    ResolvedUse, SlotDecl, SlotDuplicates, SourceContextDecl, SourceContextMode, SourceFieldDecl,
    UseDecl, match_path, match_path_in,
};
pub use diag::Site;
pub use digest::{tree_digest, tree_digest_with};
pub use documents::MAX_DOCUMENT_BYTES;
pub use export::{Emit, ExportOutcome, export, export_plain, export_read, export_under};
pub use extensions::{
    Extensions, PATH_STEM_SOURCE, TYPE_EXPRESSION_VALIDATOR, TYPE_EXPRESSION_VERSION,
};
/// The stored image of a compiled definition
/// ([`Definition::to_image`]): internal, read only by the build that
/// wrote it. Not part of the API.
#[doc(hidden)]
pub use image::{IMAGE_FORMAT, image_layout};
pub use json_schema::JSON_SCHEMA_DIALECT;
pub use kdlith_model::ResolvedContribution;
/// Deliberate root surface: tools name `Value` through the engine and
/// the generated crates that re-export it, never through `__private`.
pub use kdlith_model::{Asset, SourceKind, SourceOverride, SourceSet, SourceUse, Value};
/// The KDL writer: tools emitting documents name it through the engine
/// and the generated crates that re-export it.
pub use kdlith_parse::{WriteDocument, WriteNode, WriteValue};
pub use kdlith_runtime::{
    CacheEntry, CacheScan, CleanOutcome, Derivation, EncodedEntry, EntryClass, EntryFault,
    OwnedEntry, SnapshotEntry, SnapshotMeta, SnapshotRecord, WriteOutcome, cache_key,
    cache_key_under, clean_state, scan_state, snapshot_key, write_state,
};
pub use kdlith_runtime::{
    ContributionPolicy, ContributionRecord, ContributionResolver, LAYERED, Layered,
};
pub use kdlith_runtime::{
    Delivery, FieldProvenance, HandlerCall, HandlerEffect, HandlerFn, Handlers, Provenance,
    SlotValue, SourceRevision, SourceRevisions, export_line,
};
/// The host backing a reading reads through ([`ReadOptions::with_fs`]),
/// and the one it reads through when its options name none: a host
/// reads the files an invocation names through it too.
pub use kdlith_runtime::{
    EntryKind, HostFs, NormPath, PathError, default_host, default_host_at, platform_host,
};
/// The declaration macros generated types are spelled with; they are
/// `kdlith-typed`'s, re-exported so a generated crate names them through
/// the engine.
pub use kdlith_typed::{
    __typed_wire, asset_type, codec_type, contribution_type, enum_type, inline_union_type,
    item_type, map_type, object_type, reference_type, string_type, union_type,
};
pub use link::{
    BoundReference, DuplicateDeclaration, IdentityIndex, IndexedDeclaration, Link, LinkInputs,
    LinkOutcome, LinkReport, ReferenceLinks, SiblingFill, SiblingWindow, UnmetQualifier,
    check_reading, link_reading,
};
pub use list::{
    IndexEntry, IndexKind, ItemIndex, NodeEntry, ProfileEntry, TypeEntry, index_items, list_nodes,
    list_profiles, list_types, record_identity,
};
pub use locations::{SourceTree, is_literal, pattern_names};
pub use manifest::SourceOrigin;
pub use names::{Names, Sym};
pub use node_form::{near_nodes, node_forms};
/// The pinned `regex` type is public API: tools and the generated
/// crates that re-export it name it through the engine.
pub use pattern::{Regex, matches_line};
pub use plan::{
    ContextPlan, ContextRead, DeferredBinding, EffectStep, EffectSteps, NodePlan, ProcessingPlan,
};
pub use raw_check::{RawPolicy, unresolved_raw_uses};
pub use resolution::{ResolutionError, SharedContributionResolver, resolve};
pub use slot_secrets::SlotSecrets;
pub use snapshot_store::{SnapshotLoad, encode_snapshot_entry, load_snapshot};
pub use snapshots::{
    ContextSnapshot, SNAPSHOT_MISMATCH, SnapshotError, SnapshotIndex, SnapshotIndexEntry,
    ValidationStatus as SnapshotValidation, definition_layout_digest, snapshot_fingerprint,
};
pub use source_context::{AppliedSourceValue, apply as apply_source_context};
pub use sources::{
    DeclaredSource, LockReport, SourcesReport, declared_source, list_sources, lock_sources,
    plan_sources, verify_sources,
};
pub use structure::{Occurs, OrderRule, ScopeGroup, ScopeRules, ScopeState, Violation};
pub use symbols::{ContributionDescriptor, DeclarationDescriptor, ReferencePolicy, SymbolCatalog};
pub use syntax::ParsedDocument;
pub use typed::{
    Decimal, Declarations, Expression, FieldShape, Fields, FromFields, FromValue, Handler,
    ItemVariant, LogicalType, Mismatch, NodeShape, Nullable, OpenError, OrderedMap, Origin, RawKdl,
    RawSchema, ReadError, ReadFn, Reading, Ref, ResolveError, Resolved, Secret, Shaped, SlotShape,
    TypeShape, TypedItem, TypedReader, ValueExpr, VariantShape, member_value, object_value,
    raw_source, read_fields, reference_value, text_value, variant_value,
};
#[cfg(feature = "typed-wire")]
pub use typed::{
    VariantRead, WireRecord, WireSeq, WireValue, member_wire, object_wire, text_wire, variant_wire,
};
pub use types::{
    AssetBase, AssetDecl, AssetKind, Builtin, CaptureDef, CodecDecl, Constraint, DatePrecision,
    DefaultSpec, EnumMember, EnumType, ExpandedGroup, FieldDef, FormatRule, MapType, ObjectType,
    OutputPolicy, QuantitySpelling, Sensitivity, StringFormat, StringType, TextLayout, TypeCatalog,
    TypeDecl, TypeExpr, TypeId, TypeKind, UnionType, UrlScheme, ValidatorUse, Variant, fold_prose,
};

pub use uses::{
    SchemaUses, UseEntry, UseMode, UseRequest, UseResolver, UseVia, check_uses, locate_use,
    resolved_uses, root_identity,
};
pub use value_resolver::{ResolutionCall, SharedResolver, Unresolvable, ValueResolver};

/// Paths the declaration macros expand to; not part of the API.
#[doc(hidden)]
pub mod __private {
    pub use kdlith_model::Value;
    pub use serde;
}

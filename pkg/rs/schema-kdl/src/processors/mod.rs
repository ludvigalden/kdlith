//! Typed readers: the per-role schema-definition processing logic. The
//! meta-schema's items, the handlers that read them, and the declarations
//! the engine conforms to the compiled meta-schema before reading.

mod bindings_kdl;
mod context_kdl;
mod documents_kdl;
mod types_kdl;

use kdlith_diagnostic::DiagnosticRecord;
use kdlith_engine::{
    Declarations, Definition, DefinitionKind, Handler, SharedContributionResolver, SharedResolver,
    TypedReader, item_type,
};

use crate::types::{
    AnnotationDef, AssetType, CodecType, DocumentRule, EnumType, LayoutRule, LocationsRule,
    MapType, NodeDef, NodeGroupDef, ObjectType, ProfileDef, ReferenceDef, ResolutionPolicyDef,
    SchemaUse, SecretProvider, SlotDef, SourceContextDef, StringType, UnionType,
};
use crate::{bindings, contexts, types};

item_type! {
    /// A record or declaration of a definition written in the meta-schema.
    pub enum Item {
        StringType,
        EnumType,
        ObjectType,
        UnionType,
        MapType,
        CodecType,
        AssetType,
        NodeDef,
        AnnotationDef,
        NodeGroupDef,
        SlotDef,
        SourceContextDef,
        DocumentRule,
        SchemaUse,
        ProfileDef,
        LayoutRule,
        LocationsRule,
        ReferenceDef,
        ResolutionPolicyDef,
        SecretProvider,
    }
}

/// Every handler, by contributing document.
const HANDLERS: &[&[Handler<Item>]] = &[
    types_kdl::HANDLERS,
    bindings_kdl::HANDLERS,
    context_kdl::HANDLERS,
    documents_kdl::HANDLERS,
];

/// Everything this processor declares about the meta-schema it reads.
pub static DECLARATIONS: Declarations<Item> =
    Declarations::new(DefinitionKind::MetaSchema, "schema", "0")
        .types(types::TYPES)
        .nodes(bindings::NODES)
        .slots(contexts::SLOTS)
        .handlers(HANDLERS);

/// A reader of definitions written in the compiled meta-schema `meta_schema`.
pub fn reader(meta_schema: &Definition) -> Result<TypedReader<'_, Item>, Vec<DiagnosticRecord>> {
    TypedReader::new(meta_schema, &DECLARATIONS)
}

/// A reader of definitions written in the compiled meta-schema `meta_schema`
/// whose computed defaults resolve through the consuming program's
/// value resolver `resolver`, which receives the declared descriptors
/// as data.
pub fn reader_with_resolver(
    meta_schema: &Definition,
    resolver: SharedResolver,
) -> Result<TypedReader<'_, Item>, Vec<DiagnosticRecord>> {
    reader(meta_schema).map(|typed| typed.with_resolver(resolver))
}

/// A reader of definitions written in the compiled meta-schema `meta_schema`
/// whose contributions resolve through the processor's contribution
/// resolver `resolver` under the declared resolution policy.
pub fn reader_with_contribution_resolver(
    meta_schema: &Definition,
    resolver: SharedContributionResolver,
) -> Result<TypedReader<'_, Item>, Vec<DiagnosticRecord>> {
    reader(meta_schema).map(|typed| typed.with_contribution_resolver(resolver))
}

//! The runtime of a crate generated for the shared backend
//! (`kdlith gen schema --backend shared`): it links no engine. The
//! reading core is libkdlith, loaded at run time ([`Core::load`]) and
//! driven through its C ABI (`kdlith-abi/1`); the batches it writes
//! (`kdlith-wire/1`) are typed here by position through the generated
//! crate's handlers, as the static backend's `decode_wire` types them.
//!
//! The library is looked for, in order: the file the `KDLITH_CORE`
//! environment variable names (and nothing else when it is set); the
//! library beside the running executable, its links resolved; then the
//! library's name alone, which the platform loader looks up on its own
//! search path. Its file name is [`LIBRARY`].
//!
//! The typed layer (the traits and declaration macros the generated
//! types are spelled with) is `kdlith-typed`'s, re-exported here so a
//! shared crate names everything through this one crate.

mod core;
mod ffi;
mod load;
mod typed;

pub use crate::core::{
    Answer, Core, Error, Host, ReadOptions, Reader, Schema, SchemaSource, Step, answer,
    default_answer, diagnostics_of, request, status,
};
pub use crate::ffi::{ABI_VERSION, CALLBACKS_VERSION};
pub use crate::load::{CORE_ENV, LIBRARY, beside_executable};
pub use crate::typed::{Entries, Form, TypedItem, TypedReader};

pub use kdlith_diagnostic::DiagnosticRecord;
pub use kdlith_model::Location;
pub use kdlith_typed::wire;
pub use kdlith_typed::{
    __typed_wire, asset_type, codec_type, contribution_type, enum_type, inline_union_type,
    item_type, map_type, object_type, reference_type, string_type, union_type,
};
pub use kdlith_typed::{
    Asset, Decimal, Declarations, DefinitionKind, Expression, FieldShape, Fields, FromFields,
    FromValue, Handler, ItemVariant, LogicalType, Mismatch, NodeShape, Nullable, OrderedMap,
    Origin, RawKdl, RawSchema, ReadFn, Ref, Secret, Shaped, SlotShape, TypeShape, Value, ValueExpr,
    VariantRead, VariantShape, WireRecord, WireSeq, WireValue, member_value, member_wire,
    object_value, object_wire, read_fields, reference_value, text_value, text_wire, variant_value,
    variant_wire,
};

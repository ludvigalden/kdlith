//! Typed processing: the declarations a typed processor makes about the
//! definition it reads (`kdlith-typed`), their conformance to the
//! compiled definition, and the reader that drives it.

mod conform;
mod read;

pub(crate) use kdlith_typed::shape;
pub use kdlith_typed::{
    Decimal, Declarations, Expression, FieldShape, Fields, FromFields, FromValue, Handler,
    ItemVariant, LogicalType, Mismatch, NodeShape, Nullable, OrderedMap, Origin, RawKdl, RawSchema,
    ReadFn, Ref, Secret, Shaped, SlotShape, TypeShape, ValueExpr, VariantShape, member_value,
    object_value, read_fields, reference_value, text_value, variant_value,
};
#[cfg(feature = "typed-wire")]
pub use kdlith_typed::{
    VariantRead, WireRecord, WireSeq, WireValue, member_wire, object_wire, text_wire, variant_wire,
};
pub use read::{
    OpenError, ReadError, Reading, ResolveError, Resolved, TypedItem, TypedReader, raw_source,
};

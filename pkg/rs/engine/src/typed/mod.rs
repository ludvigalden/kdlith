//! Typed processing: the declarations a typed processor makes about the
//! definition it reads, their conformance to the compiled definition,
//! decoding bound values into its types, and the reader that drives it.

mod conform;
mod links;
mod macros;
mod origin;
mod raw;
mod read;
mod shape;
mod value;
#[cfg(feature = "typed-wire")]
mod wire;

pub use links::{ItemVariant, Ref, reference_value};
pub use origin::Origin;
pub use raw::{RawKdl, RawSchema};
#[cfg(feature = "typed-wire")]
pub use read::WireRecord;
pub use read::{OpenError, ReadError, Reading, ResolveError, Resolved, TypedItem, TypedReader};
pub use shape::{
    Declarations, Expression, FieldShape, Handler, NodeShape, ReadFn, Shaped, SlotShape, TypeShape,
    VariantShape,
};
pub use value::{
    Decimal, Fields, FromFields, FromValue, LogicalType, Mismatch, Nullable, OrderedMap, ValueExpr,
    member_value, object_value, read_fields, text_value, variant_value,
};
#[cfg(feature = "typed-wire")]
pub use wire::{
    VariantRead, WireSeq, WireValue, member_wire, object_wire, text_wire, variant_wire,
};

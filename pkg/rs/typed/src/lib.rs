//! The typed layer of kdlith: what a generated crate's types are made
//! of, without the compiler or the binder. It holds the traits a typed
//! value implements (`FromValue`, `FromFields`, `LogicalType`), the
//! declaration macros the generated code spells, the declarations a
//! processor makes about its definition, and `kdlith-wire/1`: its
//! format, its generic decoder, and (behind `typed-wire`) the typed
//! decoder that reads records by position.
//!
//! `kdlith-engine` re-exports all of it, so a crate generated for the
//! static backend names it through the engine; a crate generated for
//! the shared backend reads through the core library and names it
//! through `kdlith-shared`, linking no engine.

mod links;
mod macros;
#[doc(hidden)]
pub mod number;
mod origin;
#[doc(hidden)]
pub mod raw;
mod roles;
mod secret;
#[doc(hidden)]
pub mod shape;
#[doc(hidden)]
pub mod value;
pub mod wire;

pub use kdlith_model::{Asset, Value};
pub use links::{ItemVariant, Ref, reference_value};
pub use origin::Origin;
pub use raw::{RAW_KDL, RawKdl, RawSchema};
pub use roles::{DefinitionKind, META_SCHEMA_NAME, Role};
pub use secret::{Secret, WITHHELD};
pub use shape::{
    Declarations, Expression, FieldShape, Handler, NodeShape, ReadFn, Shaped, SlotShape, TypeShape,
    VariantShape,
};
pub use value::{
    Decimal, Fields, FromFields, FromValue, LogicalType, Mismatch, Nullable, OrderedMap, ValueExpr,
    member_value, object_value, read_fields, text_value, variant_value,
};
#[cfg(feature = "typed-wire")]
pub use wire::records::{WireRecord, decode_records};
#[cfg(feature = "typed-wire")]
pub use wire::typed::{
    VariantRead, WireSeq, WireValue, member_wire, object_wire, text_wire, variant_wire,
};

/// Paths the declaration macros expand to; not part of the API.
#[doc(hidden)]
pub mod __private {
    pub use kdlith_model::Value;
    pub use serde;
}

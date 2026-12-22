//! `kdlith-wire/1`: the item stream as bytes. A reading's items are
//! written into batches — a fixed header, then many items, each behind
//! its kind and length — with nodes, types, fields, enum members and
//! union variants by the index the compiled definition fixes. This
//! module holds the format, the index tables (`WireSchema`) and the
//! readers; the writer is the engine's (`kdlith_engine::wire`). The
//! contract is `context.internal/reference/47_wire_contract.md`.

#[doc(hidden)]
pub mod decode;
#[doc(hidden)]
pub mod format;
mod layout;
#[cfg(feature = "typed-wire")]
pub(crate) mod records;
#[doc(hidden)]
pub mod schema;
#[cfg(feature = "typed-wire")]
pub(crate) mod typed;

pub use decode::{Batch, Decoded, document};
pub use format::{
    CONTRACT, Cursor, FLAG_CONTEXT, FLAG_ORIGINS, FLAG_SITES, FLAG_TEXTS, FLAG_VALUE_SITES,
    HEADER_LEN, MAGIC, RawValue, VERSION, WireError, kind, tag,
};
pub use layout::{LAYOUT_MAGIC, LAYOUT_VERSION};
pub use schema::{WireSchema, WireTables};

/// Why a wire stream does not decode under a schema.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StreamError {
    /// The bytes are not `kdlith-wire/1`.
    Malformed(WireError),
    /// A batch was written under another definition.
    Digest { batch: u64, schema: u64 },
}

impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StreamError::Malformed(error) => error.fmt(f),
            StreamError::Digest { batch, schema } => write!(
                f,
                "the batch was written for schema digest {batch:016x}, not {schema:016x}"
            ),
        }
    }
}

impl std::error::Error for StreamError {}

/// Decode every batch of `bytes` under `schema`, giving each item to
/// `out` in order; an item kind this version does not know is given as
/// [`Decoded::Skipped`]. A batch whose digest is not the schema's fails
/// before any of its items is given.
pub fn decode_stream(
    schema: &WireSchema,
    mut bytes: &[u8],
    out: &mut dyn FnMut(Decoded),
) -> Result<(), StreamError> {
    while !bytes.is_empty() {
        let (batch, rest) = Batch::split(bytes).map_err(StreamError::Malformed)?;
        if batch.digest != schema.digest() {
            return Err(StreamError::Digest {
                batch: batch.digest,
                schema: schema.digest(),
            });
        }
        let decoder = decode::Decoder::new(schema, batch.flags);
        for item in batch.items() {
            let (kind, body) = item.map_err(StreamError::Malformed)?;
            out(decoder.item(kind, body).map_err(StreamError::Malformed)?);
        }
        bytes = rest;
    }
    Ok(())
}

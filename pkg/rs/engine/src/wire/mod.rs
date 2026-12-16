//! `kdlith-wire/1`: the item stream as bytes. A reading's items are
//! written into batches — a fixed header, then many items, each behind
//! its kind and length — with nodes, types, fields, enum members and
//! union variants by the index the compiled definition fixes. Generated
//! readers decode records by those indices; a host across a boundary
//! reads the same bytes. The contract is
//! `context.internal/reference/47_wire_contract.md`.

mod decode;
mod encode;
pub(crate) mod format;
mod plan;

use std::path::Path;

use crate::typed::ReadError;
use kdlith_model::Item;

pub use decode::{Batch, Decoded};
pub use encode::WireOptions;
pub use format::{
    CONTRACT, Cursor, FLAG_CONTEXT, FLAG_ORIGINS, FLAG_SITES, HEADER_LEN, MAGIC, RawValue, VERSION,
    WireError, kind, tag,
};
pub use plan::WireSchema;

pub(crate) use decode::Decoder;
#[cfg(feature = "typed-wire")]
pub(crate) use decode::RecordHead;
pub(crate) use encode::Encoder;
#[cfg(feature = "typed-wire")]
pub(crate) use plan::Layout;

use crate::data::{DataReader, ReadOptions};
use crate::link::LinkReport;

/// How many bytes a batch gathers before a writer hands it on.
pub const BATCH_BYTES: usize = 1 << 16;

/// Writes items into batches in a buffer it reuses: push items, and
/// take each batch once it is full and at the end.
pub struct WireWriter<'s> {
    encoder: Encoder<'s>,
    buf: Vec<u8>,
    count: u32,
    limit: usize,
}

impl<'s> WireWriter<'s> {
    /// A writer of `schema`'s items with what `options` asks for.
    pub fn new(schema: &'s WireSchema, options: WireOptions) -> Self {
        let mut writer = Self {
            encoder: Encoder::new(schema, options),
            buf: Vec::with_capacity(BATCH_BYTES + BATCH_BYTES / 4),
            count: 0,
            limit: BATCH_BYTES,
        };
        writer.begin();
        writer
    }

    /// Hand batches on once they hold `bytes` bytes, in place of
    /// [`BATCH_BYTES`]; an item is never split across batches.
    #[must_use]
    pub fn with_batch_bytes(mut self, bytes: usize) -> Self {
        self.limit = bytes.max(1);
        self
    }

    fn begin(&mut self) {
        self.buf.clear();
        self.buf.extend_from_slice(&MAGIC);
        self.buf.extend_from_slice(&VERSION.to_le_bytes());
        let options = self.encoder.options;
        let mut flags = 0;
        if options.sites {
            flags |= FLAG_SITES;
        }
        if options.origins {
            flags |= FLAG_ORIGINS;
        }
        self.buf.extend_from_slice(&flags.to_le_bytes());
        self.buf.extend_from_slice(&[0; 8]);
        self.buf
            .extend_from_slice(&self.encoder.schema.digest().to_le_bytes());
        self.count = 0;
    }

    /// Write one item.
    pub fn push(&mut self, item: &Item) {
        let before = self.buf.len();
        self.encoder.item(&mut self.buf, item);
        if self.buf.len() > before {
            self.count += 1;
        }
    }

    /// Write every link a reading's link report holds, as link items.
    pub fn push_links(&mut self, report: &LinkReport) {
        for (at, entry) in report.types.iter().enumerate() {
            for link in &entry.links {
                self.encoder.link(&mut self.buf, at, link);
                self.count += 1;
            }
        }
    }

    /// Whether the batch reached its size and should be taken.
    pub fn is_full(&self) -> bool {
        self.buf.len() >= self.limit
    }

    /// How many items the batch holds.
    pub fn len(&self) -> u32 {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Hand the batch to `out` when it holds any item, then start the
    /// next one in the same buffer.
    pub fn take(&mut self, out: &mut dyn FnMut(&[u8])) {
        if self.count == 0 {
            return;
        }
        let len = u32::try_from(self.buf.len() - HEADER_LEN).unwrap_or(u32::MAX);
        self.buf[8..12].copy_from_slice(&self.count.to_le_bytes());
        self.buf[12..16].copy_from_slice(&len.to_le_bytes());
        out(&self.buf);
        self.begin();
    }
}

/// Read `entries` through `reader` under `options`, writing every item
/// as `kdlith-wire/1` and handing each batch to `out` as it fills, the
/// last one when the reading ends. `Ok(true)` when any error diagnostic
/// was among the items.
pub fn read_batches(
    reader: &DataReader<'_>,
    entries: &[&Path],
    options: &ReadOptions,
    (schema, wire): (&WireSchema, WireOptions),
    out: &mut dyn FnMut(&[u8]),
) -> Result<bool, ReadError> {
    let mut writer = WireWriter::new(schema, wire);
    let failed = reader.read(entries, options, &mut |item| {
        writer.push(&item);
        if writer.is_full() {
            writer.take(out);
        }
    })?;
    writer.take(out);
    Ok(failed)
}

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
        let decoder = Decoder::new(schema, batch.flags);
        for item in batch.items() {
            let (kind, body) = item.map_err(StreamError::Malformed)?;
            out(decoder.item(kind, body).map_err(StreamError::Malformed)?);
        }
        bytes = rest;
    }
    Ok(())
}

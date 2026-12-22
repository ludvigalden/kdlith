//! `kdlith-wire/1`: the item stream as bytes. A reading's items are
//! written into batches — a fixed header, then many items, each behind
//! its kind and length — with nodes, types, fields, enum members and
//! union variants by the index the compiled definition fixes. Generated
//! readers decode records by those indices; a host across a boundary
//! reads the same bytes. The contract is
//! `context.internal/reference/47_wire_contract.md`.

mod encode;
mod plan;

use std::path::Path;

use crate::typed::ReadError;
use kdlith_model::Item;

pub use encode::WireOptions;
pub use kdlith_typed::wire::{
    Batch, CONTRACT, Cursor, Decoded, FLAG_CONTEXT, FLAG_ORIGINS, FLAG_SITES, FLAG_TEXTS,
    FLAG_VALUE_SITES, HEADER_LEN, MAGIC, RawValue, StreamError, VERSION, WireError, WireSchema,
    decode_stream, kind, tag,
};

pub(crate) use encode::Encoder;
pub(crate) use kdlith_typed::wire::format;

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
        if options.texts {
            flags |= FLAG_TEXTS;
        }
        if options.value_sites {
            flags |= FLAG_VALUE_SITES;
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

/// Values written outside a batch, each by its own kind alone (no
/// declared shape names it): what the requests and answers of the core
/// library's host protocol (`kdlith-callbacks/1`) carry. Read them back
/// with [`kdlith_typed::wire::decode`]'s readers.
pub mod values {
    use kdlith_model::{Location, Reference, Value};

    use super::{Encoder, WireOptions, WireSchema};

    /// `value` as a tag, its length and its body, by its own kind.
    pub fn put_value(buf: &mut Vec<u8>, value: &Value) {
        let schema = WireSchema::from_parts(0, Vec::new(), Vec::new());
        Encoder::new(&schema, WireOptions::new()).generic(buf, value);
    }

    /// A reference body, as a `REFERENCE` value's body is written.
    pub fn put_reference(buf: &mut Vec<u8>, reference: &Reference) {
        super::encode::reference_body(buf, reference);
    }

    /// A location: its source id and both positions.
    pub fn put_location(buf: &mut Vec<u8>, location: &Location) {
        super::encode::location(buf, location);
    }
}

//! The last failure on each thread: its status, its message and its
//! diagnostics as one wire batch, borrowed by the host until its next
//! call on the thread.

use std::cell::RefCell;

use kdlith_core::DiagnosticRecord;
use kdlith_core::engine::wire::{WireOptions, WireSchema, WireWriter};
use kdlith_core::model::Item;

pub(crate) const OK: i32 = 0;
pub(crate) const ERR_ABI: i32 = 1;
pub(crate) const ERR_ARGUMENT: i32 = 2;
pub(crate) const ERR_SCHEMA: i32 = 3;
pub(crate) const ERR_DIGEST: i32 = 4;
pub(crate) const ERR_READ: i32 = 5;
pub(crate) const ERR_HOST: i32 = 6;
pub(crate) const ERR_STATE: i32 = 7;
pub(crate) const ERR_CALLBACK: i32 = 8;
pub(crate) const ERR_CANCELLED: i32 = 9;
pub(crate) const ERR_INTERNAL: i32 = 10;
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
pub(crate) const ERR_UNSUPPORTED: i32 = 11;

#[derive(Default)]
struct Last {
    status: i32,
    message: Vec<u8>,
    diagnostics: Vec<u8>,
}

thread_local! {
    static LAST: RefCell<Last> = RefCell::new(Last::default());
}

/// A call succeeded: nothing is pending.
pub(crate) fn clear() {
    LAST.with(|last| {
        let mut last = last.borrow_mut();
        last.status = OK;
        last.message.clear();
        last.diagnostics.clear();
    });
}

/// A call failed with `status`: keep its message, return the status.
pub(crate) fn fail(status: i32, message: impl Into<String>) -> i32 {
    fail_with(status, message, &[])
}

/// A call failed with `status` and `records`: keep both, the records as
/// one batch of diagnostic items whose digest is `0`.
pub(crate) fn fail_with(
    status: i32,
    message: impl Into<String>,
    records: &[DiagnosticRecord],
) -> i32 {
    let diagnostics = batch_of(records);
    LAST.with(|last| {
        let mut last = last.borrow_mut();
        last.status = status;
        last.message = message.into().into_bytes();
        last.diagnostics = diagnostics;
    });
    status
}

fn batch_of(records: &[DiagnosticRecord]) -> Vec<u8> {
    if records.is_empty() {
        return Vec::new();
    }
    let schema = WireSchema::from_parts(0, Vec::new(), Vec::new());
    let mut writer = WireWriter::new(&schema, WireOptions::new()).with_batch_bytes(usize::MAX);
    for record in records {
        writer.push(&Item::Diagnostic(Box::new(record.clone())));
    }
    let mut out = Vec::new();
    writer.take(&mut |batch| out.extend_from_slice(batch));
    out
}

/// The last status and a pointer to its message.
pub(crate) fn message() -> (i32, *const u8, usize) {
    LAST.with(|last| {
        let last = last.borrow();
        (last.status, last.message.as_ptr(), last.message.len())
    })
}

/// The last status and a pointer to its diagnostics batch.
pub(crate) fn diagnostics() -> (i32, *const u8, usize) {
    LAST.with(|last| {
        let last = last.borrow();
        (
            last.status,
            last.diagnostics.as_ptr(),
            last.diagnostics.len(),
        )
    })
}

//! Reading document text for processing: the size bound checked before
//! anything is read, UTF-8 decoding, and import failures, each as its
//! registered diagnostic.

use std::path::Path;

use kdlith_diagnostic::DiagnosticRecord;
use kdlith_runtime::{FsError, HostFs, ImportFailure, NormPath, SourceFs};

use crate::diag::{
    IMPORT_CYCLE, IMPORT_REPEATED, LOCATION_UNRESOLVED, SOURCE_LIMIT, SOURCE_NOT_UTF8,
    SOURCE_UNREADABLE, record,
};
use crate::locations::Opened;

/// A document larger than this is refused before it is read.
///
/// The peak memory and time of a document at this bound, natively and
/// under WASI, and the method behind them, are recorded under G1 in
/// context.internal/reference/44_hosts_sources_and_foreign_schemas.md.
pub const MAX_DOCUMENT_BYTES: u64 = 16 * 1024 * 1024;

/// The text of a document whose size is `size`, when the backing knows
/// it, and whose bytes `read` reads, shown as `shown`. `limit` names the
/// size bound in its diagnostic; `origin` is the document's role.
fn text_of(
    size: Option<u64>,
    read: impl FnOnce() -> Result<Vec<u8>, FsError>,
    shown: &str,
    limit: &str,
    origin: &str,
) -> Result<String, Box<DiagnosticRecord>> {
    let located = |record: DiagnosticRecord| Box::new(record.with_source(shown));
    if size.is_some_and(|size| size > MAX_DOCUMENT_BYTES) {
        let max = MAX_DOCUMENT_BYTES.to_string();
        return Err(located(record(SOURCE_LIMIT, &[limit, &max], origin)));
    }
    let bytes = read()
        .map_err(|error| located(record(SOURCE_UNREADABLE, &[shown, &error.message], origin)))?;
    String::from_utf8(bytes).map_err(|error| {
        let at = error.utf8_error().valid_up_to().to_string();
        located(record(SOURCE_NOT_UTF8, &[shown, &at], origin))
    })
}

/// The text of the document `relative` of `tree`, shown as `shown`.
pub(crate) fn read_text(
    tree: &dyn SourceFs,
    relative: &NormPath,
    shown: &str,
    limit: &str,
    origin: &str,
) -> Result<String, Box<DiagnosticRecord>> {
    text_of(
        tree.size(relative),
        || tree.read(relative),
        shown,
        limit,
        origin,
    )
}

/// The text of the host file `path`, read through `host` by its own
/// path, whatever its name: a document the invocation names, a
/// manifest, an overrides file.
pub(crate) fn read_host_text(
    host: &dyn HostFs,
    path: &Path,
    shown: &str,
    limit: &str,
    origin: &str,
) -> Result<String, Box<DiagnosticRecord>> {
    text_of(
        host.file_size(path),
        || host.read_file(path),
        shown,
        limit,
        origin,
    )
}

/// The text of a placed document, from where it is read.
pub(crate) fn read_opened(
    opened: &Opened,
    shown: &str,
    limit: &str,
    origin: &str,
) -> Result<String, Box<DiagnosticRecord>> {
    match opened {
        Opened::Tree(tree, relative) => read_text(tree.as_ref(), relative, shown, limit, origin),
        Opened::Host(host, path) => read_host_text(host.as_ref(), path, shown, limit, origin),
    }
}

/// An import the invocation stack refused, as its registered diagnostic.
pub(crate) fn import_failure(failure: ImportFailure, origin: &str) -> DiagnosticRecord {
    match failure {
        ImportFailure::Unresolved { target, reason } => {
            record(LOCATION_UNRESOLVED, &[&target, &reason], origin)
        }
        ImportFailure::Cycle { chain } => record(IMPORT_CYCLE, &[&chain.join(" -> ")], origin),
        ImportFailure::Repeated { target, .. } => record(IMPORT_REPEATED, &[&target], origin),
        ImportFailure::Limit { limit, max } => {
            record(SOURCE_LIMIT, &[limit, &max.to_string()], origin)
        }
        ImportFailure::Projection(error) => record(
            LOCATION_UNRESOLVED,
            &["(projected request)", &error.to_string()],
            origin,
        ),
        _ => record(
            LOCATION_UNRESOLVED,
            &["(unknown request)", "the invocation stack refused it"],
            origin,
        ),
    }
}

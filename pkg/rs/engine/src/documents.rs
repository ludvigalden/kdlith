//! Reading document text for processing: the size bound checked before
//! anything is read, UTF-8 decoding, and import failures, each as its
//! registered diagnostic.

use std::path::Path;
use std::sync::Arc;

use kdlith_diagnostic::DiagnosticRecord;
use kdlith_runtime::{FsError, HostFs, ImportFailure, NormPath, SourceFs};

use crate::diag::{
    IMPORT_CYCLE, IMPORT_REPEATED, LOCATION_UNRESOLVED, SOURCE_LIMIT, SOURCE_NOT_UTF8,
    SOURCE_UNREADABLE, record,
};

/// A document larger than this is refused before it is read.
pub const MAX_DOCUMENT_BYTES: u64 = 16 * 1024 * 1024;

/// The text of the document `relative` of `tree`, shown as `shown`.
/// `limit` names the size bound in its diagnostic; `origin` is the
/// document's role.
pub(crate) fn read_text(
    tree: &dyn SourceFs,
    relative: &NormPath,
    shown: &str,
    limit: &str,
    origin: &str,
) -> Result<String, Box<DiagnosticRecord>> {
    let located = |record: DiagnosticRecord| Box::new(record.with_source(shown));
    if tree
        .size(relative)
        .is_some_and(|size| size > MAX_DOCUMENT_BYTES)
    {
        let max = MAX_DOCUMENT_BYTES.to_string();
        return Err(located(record(SOURCE_LIMIT, &[limit, &max], origin)));
    }
    let bytes = tree
        .read(relative)
        .map_err(|error| located(record(SOURCE_UNREADABLE, &[shown, &error.message], origin)))?;
    String::from_utf8(bytes).map_err(|error| {
        let at = error.utf8_error().valid_up_to().to_string();
        located(record(SOURCE_NOT_UTF8, &[shown, &at], origin))
    })
}

/// The text of the document the host path `path` names, read through
/// `host` as [`read_text`] reads a tree's.
pub(crate) fn read_host_text(
    host: &dyn HostFs,
    path: &Path,
    shown: &str,
    limit: &str,
    origin: &str,
) -> Result<String, Box<DiagnosticRecord>> {
    let unreadable = |reason: &str| {
        Box::new(record(SOURCE_UNREADABLE, &[shown, reason], origin).with_source(shown))
    };
    let located = host
        .locate(path)
        .map_err(|error| unreadable(&error.message))?;
    let (tree, file) = host_file(host, &located).map_err(|error| unreadable(&error.message))?;
    read_text(tree.as_ref(), &file, shown, limit, origin)
}

/// The tree holding the located host file `located`, and its name there.
pub(crate) fn host_file(
    host: &dyn HostFs,
    located: &Path,
) -> Result<(Arc<dyn SourceFs>, NormPath), FsError> {
    let dir = located.parent().unwrap_or(Path::new(""));
    let name = located
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let file = NormPath::parse(&name).map_err(|error| FsError::other(error.to_string()))?;
    Ok((host.tree(dir), file))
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

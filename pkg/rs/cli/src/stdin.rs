//! The document an entry `-` names: standard input, read once, bounded
//! as a file is, and anchored at the project root so its imports
//! resolve as a file of its name there would.

use std::io::Read as _;

use kdlith_diagnostic::ExitStatus;
use kdlith_engine::{MAX_DOCUMENT_BYTES, NormPath, Source, SourceHome};

use crate::read::source_error;
use crate::report::report;
use crate::usage;

/// The name standard input is shown under when `--stdin-name` is not
/// given: the spelling `fmt` shows it under too.
pub(crate) const DEFAULT_NAME: &str = "-";

/// Standard input as a document named `name`, anchored in the
/// directory of the local source its name gives (the root, for a bare
/// name), unless `anchored` is off, which leaves it belonging to no
/// source. A name that is absolute, leaves the root, or names no file is
/// an argument fault (`KDLITH-CLI001`); input past
/// [`MAX_DOCUMENT_BYTES`] is `KDLITH-SRC003` and input that is not
/// UTF-8 `KDLITH-SRC002`, as for a file, reported before anything
/// reads.
pub(crate) fn document(name: Option<&str>, anchored: bool) -> Result<Source, ExitStatus> {
    let name = name.unwrap_or(DEFAULT_NAME);
    let home = anchored
        .then(|| {
            anchor(name).map_err(|reason| {
                usage::report_invalid_argument(&format!("--stdin-name {name:?} {reason}"))
            })
        })
        .transpose()?;
    let text = read(name)?;
    let source = Source::new(name, text);
    Ok(match home {
        Some(home) => source.at(home),
        None => source,
    })
}

/// The home a document named `name` takes: the directory of its name
/// in the local source.
fn anchor(name: &str) -> Result<SourceHome, &'static str> {
    if name.ends_with('/') {
        return Err("must name a file, not a directory");
    }
    // The engine anchors the document under the last spelled segment, so
    // a name that ends in a dot segment names a directory, not a file.
    if matches!(name.rsplit(['/', '\\']).next(), Some("." | "..")) {
        return Err("must name a file, not a directory");
    }
    let path = NormPath::parse(name).map_err(|error| match error {
        kdlith_engine::PathError::Absolute => "must be relative to the root",
        kdlith_engine::PathError::Leaves => "must stay inside the root",
        _ => "must be a relative path of /-separated names",
    })?;
    if path.is_root() || path.file_name().is_empty() {
        return Err("must name a file");
    }
    Ok(SourceHome::LocalAt { dir: path.parent() })
}

/// Standard input's text, read no further than the bound.
fn read(shown: &str) -> Result<String, ExitStatus> {
    let mut bytes = Vec::new();
    let read = std::io::stdin()
        .lock()
        .take(MAX_DOCUMENT_BYTES + 1)
        .read_to_end(&mut bytes);
    let fail = |code: &str, values: &[&str]| {
        report(&source_error(code, values).with_source(shown.to_owned()))
    };
    if let Err(error) = read {
        return Err(fail(
            "KDLITH-SRC001",
            &["standard input", &error.to_string()],
        ));
    }
    if bytes.len() as u64 > MAX_DOCUMENT_BYTES {
        let max = MAX_DOCUMENT_BYTES.to_string();
        return Err(fail("KDLITH-SRC003", &["document size", &max]));
    }
    String::from_utf8(bytes).map_err(|error| {
        let at = error.utf8_error().valid_up_to().to_string();
        fail("KDLITH-SRC002", &["standard input", &at])
    })
}

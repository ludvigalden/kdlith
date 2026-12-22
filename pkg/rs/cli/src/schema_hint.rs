//! The `--schema` hint: one plain stderr line, never a diagnostic.
//! See [`on_failure`] for when it fires.

use std::path::Path;

use kdlith_diagnostic::ExitStatus;
use kdlith_parse::{Event, Parser};

/// Print the hint when the run failed, no schema was given, and one of
/// `entries` opens with a root node named `schema`: bound as data
/// against the governing meta-schema, a schema definition fails for the
/// wrong reason, and so does a data document, for which the hint says how
/// it was read. A data document given as the schema is told too. `status`
/// returns unchanged.
pub(crate) fn on_failure(
    schema: Option<&Path>,
    entries: &[&Path],
    status: ExitStatus,
) -> ExitStatus {
    if status == ExitStatus::Success {
        return status;
    }
    if let Some(path) = schema {
        if let Some((_, name)) = data_document(&[path]) {
            eprintln!(
                "hint: {}, given as --schema, opens with a node {name}, not schema; pass the \
                 schema as --schema and this file as data",
                path.display()
            );
        }
        return status;
    }
    if let Some(path) = entries.iter().find(|path| opens_with_schema(path)) {
        eprintln!(
            "hint: {} is a schema definition; pass it as --schema {}",
            path.display(),
            path.display()
        );
    } else if let Some((path, _)) = data_document(entries) {
        eprintln!(
            "hint: without --schema, {} is read as a schema definition; to read it as data, \
             pass the schema it follows as --schema FILE",
            path.display()
        );
    }
    status
}

/// Print the hint when a run that reads `entries` as a schema definition
/// failed, and one of them opens with a node no definition opens with.
pub(crate) fn on_definition_failure(entries: &[&Path], status: ExitStatus) -> ExitStatus {
    if status != ExitStatus::Success
        && let Some((path, name)) = data_document(entries)
    {
        eprintln!(
            "hint: {} opens with a node {name}, not schema; to check it as data, run \
             kdlith vet data --schema FILE {}",
            path.display(),
            path.display()
        );
    }
    status
}

/// The first of `entries` that opens with another node than a definition
/// may, with the node's name.
fn data_document<'p>(entries: &[&'p Path]) -> Option<(&'p Path, String)> {
    entries.iter().find_map(|path| {
        let name = first_node(path)?;
        // An import is written at the top of either.
        let definition = ["schema", "meta-schema", "import"].contains(&name.as_str());
        (!definition).then_some((*path, name))
    })
}

fn opens_with_schema(path: &Path) -> bool {
    first_node(path).is_some_and(|name| name == "schema")
}

/// The name of `path`'s first root node. The document is only sniffed: an
/// unreadable or unparseable file, or one with no nodes, admits no hint,
/// so the real failure output stands alone.
fn first_node(path: &Path) -> Option<String> {
    let bytes = kdlith_engine::default_host().read_file(path).ok()?;
    let source = std::str::from_utf8(&bytes).ok()?;
    let mut parser = Parser::new(source);
    loop {
        match parser.next_event() {
            // The parser emits nothing before the first node, so the
            // first Node event is the document's first root node.
            Ok(Some(event)) => {
                if let Event::Node { name, .. } = event.item {
                    return Some(name.into_owned());
                }
            }
            Ok(None) | Err(_) => return None,
        }
    }
}

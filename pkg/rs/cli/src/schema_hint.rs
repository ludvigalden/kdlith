//! The `--schema` hint: one plain stderr line, never a diagnostic.
//! See [`on_failure`] for when it fires.

use crate::report::tell;
use std::path::{Path, PathBuf};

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
            tell!(
                "hint: {}, given as --schema, opens with a node {name}, not schema; pass the \
                 schema as --schema and this file as data",
                path.display()
            );
        }
        return status;
    }
    if let Some(path) = entries.iter().find(|path| opens_with_schema(path)) {
        if let Some((data, _)) = data_document(entries) {
            tell!(
                "hint: without --schema, {} is read as a schema definition too; to check it \
                 against {}, run kdlith vet data --schema {} {}",
                data.display(),
                path.display(),
                path.display(),
                data.display()
            );
            return status;
        }
        tell!(
            "hint: {} is a schema definition; pass it as --schema {}",
            path.display(),
            path.display()
        );
    } else if let Some((path, _)) = data_document(entries) {
        tell!(
            "hint: without --schema, {} is read as a schema definition; to read it as data, \
             pass the schema it follows as --schema FILE",
            path.display()
        );
    }
    status
}

/// Whether one of `entries` is no definition but a data document, of which a
/// definition's checks say nothing.
pub(crate) fn reads_as_data(entries: &[&Path]) -> bool {
    data_document(entries).is_some()
}

/// Print the hint when a run that reads `entries` as a schema definition
/// failed, and one of them opens with a node no definition opens with.
pub(crate) fn on_definition_failure(entries: &[&Path], status: ExitStatus) -> ExitStatus {
    if status == ExitStatus::Success {
        return status;
    }
    if let [path] = entries
        && let Some(whole) = importer(path)
    {
        tell!(
            "hint: {} imports {}: check the schema as a whole with kdlith vet schema {}, or \
             this file alone with --scope local",
            whole.display(),
            path.display(),
            whole.display()
        );
    }
    if let Some((path, name)) = data_document(entries) {
        tell!(
            "hint: {} opens with a node {name}, not schema; to check it as data, run \
             kdlith vet data --schema FILE {}",
            path.display(),
            path.display()
        );
    }
    status
}

/// The definition beside `path` that imports it, where one does: `path` is
/// then a part of a schema in several files.
fn importer(path: &Path) -> Option<PathBuf> {
    /// The most files of one directory looked into.
    const LOOKED: usize = 200;
    /// The most bytes read of them all.
    const READ: u64 = 4 << 20;
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path.file_name()?.to_str()?;
    let host = kdlith_engine::default_host();
    let listed = host.tree(&host.locate(dir).ok()?);
    let mut beside: Vec<PathBuf> = listed
        .list(&kdlith_engine::NormPath::root())
        .ok()?
        .into_iter()
        .filter(|held| !held.lossy && held.name != name)
        .map(|held| path.with_file_name(held.name))
        .filter(|held| held.extension().is_some_and(|ext| ext == "kdl"))
        .take(LOOKED)
        .collect();
    beside.sort();
    let mut left = READ;
    beside
        .into_iter()
        .find(|held| imports(held, name, &mut left))
}

/// Whether the definition at `path` has an `import` of the file `name`
/// beside it, reading at most `left` bytes, and taking them from it.
fn imports(path: &Path, name: &str, left: &mut u64) -> bool {
    /// The largest file looked into: a hint is worth no long wait.
    const LARGEST: u64 = 1 << 20;
    let host = kdlith_engine::default_host();
    let size = host.file_size(path).unwrap_or(u64::MAX);
    let plain = matches!(host.file_kind(path), Ok(kdlith_engine::EntryKind::File));
    if !plain || size > LARGEST.min(*left) {
        return false;
    }
    *left -= size;
    let Ok(bytes) = host.read_file_prefix(path, LARGEST) else {
        return false;
    };
    let Ok(source) = std::str::from_utf8(&bytes) else {
        return false;
    };
    if !source.contains(name) {
        return false;
    }
    let mut parser = Parser::new(source);
    let mut import = false;
    while let Ok(Some(event)) = parser.next_event() {
        match event.item {
            Event::Node { name, .. } => import = name == "import",
            Event::Entry(entry) if import && entry.name.is_none() => {
                if let kdlith_parse::Value::String(held) = &entry.value
                    && held.strip_prefix("./").unwrap_or(held) == name
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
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

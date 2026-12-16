//! Opening a schema: compiled under the canonical meta-schema through
//! the core's compiled-schema cache, from texts the host holds or from
//! an entry path, its digest checked against the one the host expects.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use kdlith_core::engine::{LAYERED, NormPath, ReadOptions, Source, SourceHome, SourceTree};
use kdlith_core::{CheckScope, Compiled, Definition, Extensions, SchemaCache};
use kdlith_typed::wire::WireSchema;

use crate::error::{ERR_DIGEST, ERR_SCHEMA};
use crate::host::HostBacking;

/// The name of the in-memory source a schema's texts are held in: the
/// main text is anchored at its root, so a relative import resolves
/// among the imported texts.
const TEXTS: &str = "kdlith-schema";

/// What a host opened: the compiled definition, its wire tables and
/// their layout bytes, and the hooks the host answers.
pub(crate) struct Schema {
    pub(crate) compiled: Compiled,
    pub(crate) wire: WireSchema,
    pub(crate) layout: Vec<u8>,
    pub(crate) digest: u64,
    pub(crate) handlers: Vec<String>,
    pub(crate) resolver: Option<String>,
}

impl Schema {
    pub(crate) fn definition(&self) -> &Definition {
        &self.compiled
    }
}

/// How the host asked a schema to be opened.
pub(crate) struct Open<'a> {
    pub(crate) name: &'a str,
    pub(crate) text: &'a str,
    pub(crate) imports: Vec<(&'a str, &'a str)>,
    pub(crate) path: &'a str,
    pub(crate) entries: Vec<&'a str>,
    pub(crate) sources: Vec<(&'a str, &'a str)>,
    pub(crate) digest: Option<u64>,
    pub(crate) handlers: Vec<String>,
    pub(crate) resolver: Option<String>,
    pub(crate) cache_dir: &'a str,
    pub(crate) backing: Option<HostBacking>,
}

/// Why a schema did not open: a status, a message and the diagnostics.
pub(crate) type Refused = (i32, String, Vec<kdlith_core::DiagnosticRecord>);

pub(crate) fn open(request: Open<'_>) -> Result<Schema, Refused> {
    let mut extensions = Extensions::standard().with_resolver(LAYERED);
    for name in &request.handlers {
        extensions = extensions.with_handler(name.clone());
    }
    if let Some(name) = &request.resolver {
        extensions = extensions.with_resolver(name.clone());
    }
    let mut cache = SchemaCache::new();
    if !request.cache_dir.is_empty() {
        cache = cache.with_dir(request.cache_dir);
    }
    let mut options = ReadOptions::new();
    if let Some(backing) = request.backing {
        options = options.with_fs(Arc::new(backing));
    }
    let loaded = if request.text.is_empty() && !request.path.is_empty() {
        for (name, dir) in &request.sources {
            options = options.with_source(*name, SourceTree::dir(*dir));
        }
        let mut paths = vec![Path::new(request.path)];
        paths.extend(request.entries.iter().map(Path::new));
        cache.load(&paths, &extensions, CheckScope::Complete, options)
    } else {
        let name = if request.name.is_empty() {
            "schema.kdl"
        } else {
            request.name
        };
        let anchored = !request.imports.is_empty();
        if anchored {
            // Each document in the tree its name places it in: the named
            // source of a `$NAME/` name, else the texts' own.
            let mut trees: BTreeMap<&str, Vec<(String, String)>> = BTreeMap::new();
            for (path, text) in request.imports.iter().chain([&(name, request.text)]) {
                let (tree, key) = placed(path);
                trees
                    .entry(tree)
                    .or_default()
                    .push((key.to_owned(), (*text).to_owned()));
            }
            for (tree, files) in trees {
                options = options.with_source(tree, SourceTree::embedded(files));
            }
        }
        let mut sources = vec![source(name, request.text, anchored)?];
        for entry in &request.entries {
            let Some((_, text)) = request.imports.iter().find(|(path, _)| path == entry) else {
                return Err((
                    crate::error::ERR_ARGUMENT,
                    format!("the entry {entry:?} is not among the schema's imports"),
                    Vec::new(),
                ));
            };
            sources.push(source(entry, text, anchored)?);
        }
        cache.load_sources(&sources, &extensions, CheckScope::Complete, options)
    };
    let compiled = loaded.map_err(|records| {
        (
            ERR_SCHEMA,
            format!("the schema did not compile ({} diagnostics)", records.len()),
            records,
        )
    })?;
    let wire = WireSchema::new(compiled.definition());
    let digest = wire.digest();
    if let Some(expected) = request.digest
        && expected != digest
    {
        return Err((
            ERR_DIGEST,
            format!(
                "the schema compiled to digest {digest:016x}, and the host was generated against {expected:016x}"
            ),
            Vec::new(),
        ));
    }
    let layout = wire.to_layout();
    Ok(Schema {
        compiled,
        wire,
        layout,
        digest,
        handlers: request.handlers,
        resolver: request.resolver,
    })
}

/// The source a document named `name` is held in, and its path there:
/// `$NAME/PATH` is PATH of the named source NAME, any other name is
/// itself in the texts' own source.
fn placed(name: &str) -> (&str, &str) {
    name.strip_prefix('$')
        .and_then(|rest| rest.split_once('/'))
        .unwrap_or((TEXTS, name))
}

/// An entry document held in memory: anchored, when the schema has other
/// documents, at its directory in the source its name places it in, so
/// its relative imports resolve there.
fn source(name: &str, text: &str, anchored: bool) -> Result<Source, Refused> {
    if !anchored {
        return Ok(Source::new(name, text));
    }
    let (tree, key) = placed(name);
    let dir = NormPath::parse(key)
        .map(|path| path.parent())
        .map_err(|error| {
            (
                crate::error::ERR_ARGUMENT,
                format!("the document name {name:?} is not a relative path: {error}"),
                Vec::new(),
            )
        })?;
    Ok(Source::new(key, text).at(SourceHome::Named {
        source: tree.to_owned(),
        dir,
    }))
}

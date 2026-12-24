//! The definition loads every verb shares, through the compiled-schema
//! cache when `KDLITH_SCHEMA_CACHE` names a directory: the canonical
//! meta-schema, a `--meta-schema`, and the schema a verb reads under it.
//! Unset or empty, every load compiles, as it always has. A cached load
//! gives the definition and the diagnostics a compiled one gives; with
//! `KDLITH_SCHEMA_CACHE_TRACE` set, each load also says on standard
//! error where its definition came from.

use crate::report::tell;
use std::ops::Deref;
use std::path::Path;
use std::sync::OnceLock;

use kdlith_core::{Compiled, SchemaCache};
use kdlith_diagnostic::DiagnosticRecord;
use kdlith_engine::{CheckScope, Definition, Extensions, ReadOptions, UseMode};

/// The variable naming the cache directory.
const DIR_VARIABLE: &str = "KDLITH_SCHEMA_CACHE";

/// The variable that asks for a line per cache event.
const TRACE_VARIABLE: &str = "KDLITH_SCHEMA_CACHE_TRACE";

/// The cache the environment names, once per process.
fn cache() -> Option<&'static SchemaCache> {
    static CACHE: OnceLock<Option<SchemaCache>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let dir = std::env::var_os(DIR_VARIABLE).filter(|dir| !dir.is_empty())?;
            let cache = SchemaCache::new().with_dir(dir);
            let traced = std::env::var_os(TRACE_VARIABLE).is_some_and(|value| !value.is_empty());
            Some(if traced {
                cache.observe(|event| tell!("kdlith: schema cache: {event}"))
            } else {
                cache
            })
        })
        .as_ref()
}

/// A meta-schema a schema loads under: compiled here, or through the
/// cache, which names it by its key.
pub(crate) enum Governing {
    Compiled(Box<Definition>),
    Cached(Compiled),
}

impl Governing {
    /// The definition, owned.
    pub(crate) fn into_definition(self) -> Definition {
        match self {
            Governing::Compiled(definition) => *definition,
            Governing::Cached(compiled) => compiled.into_definition(),
        }
    }
}

impl Deref for Governing {
    type Target = Definition;

    fn deref(&self) -> &Definition {
        match self {
            Governing::Compiled(definition) => definition,
            Governing::Cached(compiled) => compiled,
        }
    }
}

/// The canonical meta-schema.
pub(crate) fn seed(extensions: &Extensions) -> Result<Governing, Vec<DiagnosticRecord>> {
    match cache() {
        Some(cache) => cache.seed(extensions).map(Governing::Cached),
        None => kdlith_schema_kdl::seed(extensions)
            .map(|definition| Governing::Compiled(Box::new(definition))),
    }
}

/// A meta-schema read from its entry documents.
pub(crate) fn meta_schema(
    entries: &[&Path],
    extensions: &Extensions,
    scope: CheckScope,
) -> Result<Governing, Vec<DiagnosticRecord>> {
    match cache() {
        Some(cache) => cache
            .load_meta_schema(entries, extensions, scope)
            .map(Governing::Cached),
        None => kdlith_schema_kdl::load_meta_schema(entries, extensions, scope)
            .map(|definition| Governing::Compiled(Box::new(definition))),
    }
}

/// A schema read from its entry documents under `governing`.
pub(crate) fn schema(
    governing: &Governing,
    entries: &[&Path],
    extensions: &Extensions,
    scope: CheckScope,
    options: ReadOptions,
    mode: UseMode,
) -> Result<Definition, Vec<DiagnosticRecord>> {
    match (cache(), governing) {
        (Some(cache), Governing::Cached(meta_schema)) => cache
            .load_schema_with_uses(meta_schema, entries, extensions, scope, options, mode)
            .map(Compiled::into_definition),
        _ => kdlith_schema_kdl::load_schema_with_uses(
            governing, entries, extensions, scope, options, mode,
        ),
    }
}

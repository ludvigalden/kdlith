//! The built-in context handlers the data verbs install through
//! `--handler`: generic computations a schema may name in an effects
//! group. Generated processors install their own; this catalog gives
//! the CLI a real registry surface.

use std::path::PathBuf;
use std::sync::Arc;

use kdlith_engine::{HandlerCall, HandlerEffect, HandlerFn, Handlers, StringFormat};
use kdlith_model::Value;

/// `copy-fields` sets each context slot the node's field names, from
/// that field's value. A field naming no declared slot fails closed at
/// the effect point (`KDLITH-CTX005`).
const COPY_FIELDS: &str = "copy-fields";

/// `clear-namespace` clears the context namespace each of the node's
/// string fields names. A non-string field names no namespace and
/// produces no effect; an undeclared namespace fails closed at the
/// effect point (`KDLITH-CTX005`).
const CLEAR_NAMESPACE: &str = "clear-namespace";

/// `remove-fields` unsets each context slot the node's field names,
/// whatever the field's value. A field naming no declared slot fails
/// closed at the effect point (`KDLITH-CTX005`).
const REMOVE_FIELDS: &str = "remove-fields";

/// The names of the built-in catalog, in name order.
pub(crate) const BUILT_INS: &[&str] = &[CLEAR_NAMESPACE, COPY_FIELDS, REMOVE_FIELDS];

/// One built-in handler's implementation, or `None` for a name the
/// catalog does not carry.
fn built_in(name: &str) -> Option<HandlerFn> {
    match name {
        CLEAR_NAMESPACE => Some(Arc::new(clear_namespace)),
        COPY_FIELDS => Some(Arc::new(copy_fields)),
        REMOVE_FIELDS => Some(Arc::new(remove_fields)),
        _ => None,
    }
}

fn copy_fields(call: &HandlerCall<'_>) -> Vec<HandlerEffect> {
    call.fields
        .iter()
        .map(|(name, value)| HandlerEffect::Set {
            slot: (*name).clone(),
            value: value.clone(),
        })
        .collect()
}

fn remove_fields(call: &HandlerCall<'_>) -> Vec<HandlerEffect> {
    call.fields
        .keys()
        .map(|name| HandlerEffect::Remove { slot: name.clone() })
        .collect()
}

fn clear_namespace(call: &HandlerCall<'_>) -> Vec<HandlerEffect> {
    call.fields
        .values()
        .filter_map(|value| match value {
            Value::String(namespace) => Some(HandlerEffect::Clear {
                namespace: namespace.clone(),
            }),
            _ => None,
        })
        .collect()
}

/// The registry the named built-ins install. Every name was validated
/// against the catalog at argument parse time, so an unknown name never
/// reaches this constructor.
pub(crate) fn registry(names: &[String]) -> Handlers {
    let mut handlers = Handlers::new();
    for name in names {
        let handler = built_in(name).expect("argument parsing admits only catalog names");
        handlers.install(name.clone(), handler);
    }
    handlers
}

/// Split one `--source` value at its first `=` into a name and a
/// directory, both non-empty; whether the name and directory are
/// admissible is the reading's one decision (`KDLITH-LOC005`).
pub(crate) fn parse_source(value: &str) -> Result<(String, PathBuf), String> {
    match value.split_once('=') {
        Some((name, dir)) if !name.is_empty() && !dir.is_empty() => {
            Ok((name.to_owned(), PathBuf::from(dir)))
        }
        _ => Err(format!("source takes NAME=DIR, not {value:?}")),
    }
}

/// A `--profiles` value: the listed profile names, in listed order.
#[derive(Clone, Debug)]
pub(crate) struct ProfileSet(pub(crate) Vec<String>);

/// Validate one `--profiles` value: a comma-separated list of non-empty
/// kebab names, the `kebab-case` form every declared profile name
/// takes. Whether the
/// schema declares each name is decided at reading time
/// (`KDLITH-SCH011`), never here.
pub(crate) fn parse_profiles(value: &str) -> Result<ProfileSet, String> {
    let mut names = Vec::new();
    for name in value.split(',') {
        if name.is_empty() {
            return Err(format!(
                "profiles takes NAME[,NAME...] with no empty name, not {value:?}"
            ));
        }
        if !StringFormat::KebabCase.matches(name, None) {
            return Err(format!("profile name {name:?} is not a kebab name"));
        }
        names.push(name.to_owned());
    }
    Ok(ProfileSet(names))
}

/// Parse one `read data --scope` value: `local`, `complete`, or a
/// kebab-form scope name.
pub(crate) fn parse_read_scope(value: &str) -> Result<crate::ReadScope, String> {
    match value {
        "local" => Ok(crate::ReadScope::Local),
        "complete" => Ok(crate::ReadScope::Complete),
        name if StringFormat::KebabCase.matches(name, None) => {
            Ok(crate::ReadScope::Named(name.to_owned()))
        }
        _ => Err(format!(
            "scope takes local, complete, or a kebab scope name, not {value:?}"
        )),
    }
}

/// Validate one `--handler` value against the built-in catalog.
pub(crate) fn parse_handler(value: &str) -> Result<String, String> {
    if BUILT_INS.contains(&value) {
        Ok(value.to_owned())
    } else {
        Err(format!(
            "no built-in handler {value:?}; the catalog carries {}",
            BUILT_INS.join(", ")
        ))
    }
}

/// Validate one `--kdlith-path` value: any non-empty path, kept
/// verbatim; whether it exists is the build's question.
pub(crate) fn parse_kdlith_path(value: &str) -> Result<String, String> {
    non_empty(value, "kdlith-path takes a non-empty path")
}

/// Validate one `--kdlith-version` value: any non-empty version
/// requirement, kept verbatim; Cargo parses it.
pub(crate) fn parse_kdlith_version(value: &str) -> Result<String, String> {
    non_empty(value, "kdlith-version takes a non-empty version")
}

/// Validate one `--extern` or `--extern-path` value: `NAMESPACE=VALUE`,
/// neither side empty, where NAMESPACE is a kebab-case namespace or a
/// path of them joined by `.` (a used schema's own use, `probe.units`).
pub(crate) fn parse_extern(value: &str) -> Result<(String, String), String> {
    match value.split_once('=') {
        Some((namespace, rest)) if !namespace.is_empty() && !rest.is_empty() => {
            if let Some(segment) = namespace
                .split('.')
                .find(|segment| !StringFormat::KebabCase.matches(segment, None))
            {
                return Err(format!(
                    "namespace {segment:?} of {value:?} is not a kebab name; NAMESPACE is a \
                     kebab namespace or a path of them joined by `.`"
                ));
            }
            Ok((namespace.to_owned(), rest.to_owned()))
        }
        _ => Err(format!("{value:?} is not NAMESPACE=VALUE")),
    }
}

fn non_empty(value: &str, refusal: &str) -> Result<String, String> {
    if value.is_empty() {
        Err(refusal.to_owned())
    } else {
        Ok(value.to_owned())
    }
}

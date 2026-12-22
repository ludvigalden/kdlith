//! Name and type-expression rendering: how a compiled definition's
//! spellings become Rust identifiers, Rust type spellings, and the
//! pinned layout's include paths. Every function is pure.

use std::collections::BTreeMap;

use kdlith_engine::{DefinitionKind, Names, TypeExpr};

use crate::Error;

/// A kebab-case or already-Pascal spelling, as a Rust type or variant
/// name: each dash-separated word capitalized, words joined.
pub fn pascal(name: &str) -> String {
    let mut spelled = String::with_capacity(name.len());
    for word in name.split('-') {
        let mut characters = word.chars();
        if let Some(first) = characters.next() {
            spelled.extend(first.to_uppercase());
            spelled.push_str(characters.as_str());
        }
    }
    spelled
}

/// The Rust variant a KDL enum value reads as: the value's words, split
/// at `_`, `-`, and whitespace, each capitalized and joined —
/// `not_assessed` as `NotAssessed`, `Not-assessed` as `NotAssessed`. The
/// KDL spelling stays the binding key; only this identifier changes, so
/// parsing and serialization keep the exact value strings. A value whose
/// words spell no Rust identifier, or one whose spelling another member
/// of the same enum shares, fails closed in the caller's check.
pub fn enum_variant(value: &str) -> String {
    let mut spelled = String::with_capacity(value.len());
    for word in value.split(|c: char| c == '_' || c == '-' || c.is_whitespace()) {
        let mut characters = word.chars();
        if let Some(first) = characters.next() {
            spelled.extend(first.to_uppercase());
            spelled.push_str(characters.as_str());
        }
    }
    spelled
}

/// A field key as a Rust field name: the snake_case translation of
/// [`snake_case`] (dashes to underscores, every word boundary starting
/// a new word), `type` spelled `ty` as the declaration tables do, and
/// a whole translated word that spells a Rust keyword taken raw. The
/// KDL spelling stays the binding key; only this identifier changes.
pub fn field_name(key: &str) -> String {
    if key == "type" {
        return "ty".to_owned();
    }
    let snake = snake_case(key);
    if is_keyword(&snake) {
        format!("r#{snake}")
    } else {
        snake
    }
}

/// The snake_case form of a key: word separators stay, a letter run
/// keeps its trailing digits, and the first letter after a digit, a
/// lower-to-upper transition, and an uppercase run's end before a
/// lowercase one each start a new word.
fn snake_case(key: &str) -> String {
    let characters: Vec<char> = key.chars().collect();
    let mut spelled = String::with_capacity(key.len() + 4);
    for (index, &character) in characters.iter().enumerate() {
        if character == '-' || character == '_' {
            spelled.push('_');
            continue;
        }
        if index > 0
            && starts_word(
                characters[index - 1],
                character,
                characters.get(index + 1).copied(),
            )
        {
            spelled.push('_');
        }
        spelled.extend(character.to_lowercase());
    }
    spelled
}

fn starts_word(previous: char, character: char, next: Option<char>) -> bool {
    match character {
        _ if character.is_uppercase() => {
            previous.is_lowercase()
                || previous.is_ascii_digit()
                || previous.is_uppercase() && next.is_some_and(|next| next.is_lowercase())
        }
        _ if character.is_lowercase() => previous.is_ascii_digit(),
        _ => false,
    }
}

fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "as" | "async"
            | "await"
            | "break"
            | "const"
            | "continue"
            | "crate"
            | "dyn"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "fn"
            | "for"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "true"
            | "type"
            | "unsafe"
            | "use"
            | "where"
            | "while"
            | "yield"
            | "abstract"
            | "become"
            | "box"
            | "do"
            | "final"
            | "gen"
            | "macro"
            | "override"
            | "priv"
            | "try"
            | "typeof"
            | "unsized"
            | "virtual"
    )
}

/// Whether `word` is a plain ASCII Rust identifier: a letter or
/// underscore, then letters, digits, or underscores, and not `_` alone.
pub fn is_identifier(word: &str) -> bool {
    let mut characters = word.chars();
    match characters.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    word != "_" && characters.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Every named type a type expression references, spelled as declared.
pub fn named_references(expr: &TypeExpr, names: &Names) -> Vec<String> {
    match expr {
        TypeExpr::Named(sym) => vec![names.resolve(*sym).to_owned()],
        TypeExpr::Foreign(namespace, name) => {
            vec![format!(
                "{}.{}",
                names.resolve(*namespace),
                names.resolve(*name)
            )]
        }
        TypeExpr::Instantiation(_, arguments) | TypeExpr::Union(arguments) => arguments
            .iter()
            .flat_map(|inner| named_references(inner, names))
            .collect(),
        TypeExpr::Optional(inner)
        | TypeExpr::List(inner)
        | TypeExpr::Nullable(inner)
        | TypeExpr::Ref(inner) => named_references(inner, names),
        TypeExpr::Map(key, value) | TypeExpr::OrderedMap(key, value) => {
            let mut found = named_references(key, names);
            found.extend(named_references(value, names));
            found
        }
        // A constructor this version does not know names nothing the
        // tables can spell.
        _ => Vec::new(),
    }
}

/// How a generated file spells the names it does not declare itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spelling {
    /// Bare, through the file's imports: the meta-schema form, byte-equal to
    /// the reference processor.
    Imported,
    /// By absolute path, so no declared type can shadow the spelling: the
    /// schema form, whose type names the schema author chooses.
    Qualified,
}

impl Spelling {
    /// The spelling a definition of `kind` generates under.
    pub fn of(kind: DefinitionKind) -> Self {
        match kind {
            DefinitionKind::MetaSchema => Self::Imported,
            _ => Self::Qualified,
        }
    }

    /// `name`, which `path` exports, as this spelling writes it.
    pub fn path(self, path: &str, name: &str) -> String {
        match self {
            Self::Imported => name.to_owned(),
            Self::Qualified => format!("::{path}::{name}"),
        }
    }

    /// An engine item, as this spelling writes it.
    pub fn engine(self, name: &str) -> String {
        self.path("kdlith_engine", name)
    }
}

/// The Rust type a type expression renders to, or the reason it cannot:
/// exactly the set the engine's decoding supports, everything else
/// fails closed. A generic instance renders under its mangled name in
/// `instances`. An inline `union<…>` renders as `union`, the enum its
/// owner's field declares; where no field owns it, it fails closed.
pub fn rust_type(
    expr: &TypeExpr,
    names: &Names,
    instances: &BTreeMap<String, String>,
    union: Option<&str>,
    spelling: Spelling,
) -> Result<String, Error> {
    let render = |inner: &TypeExpr, union| rust_type(inner, names, instances, union, spelling);
    match expr {
        TypeExpr::Named(sym) => {
            let name = names.resolve(*sym);
            Ok(match name {
                "String" => "String".to_owned(),
                "Bool" => "bool".to_owned(),
                "U64" => "u64".to_owned(),
                "Integer" => "i64".to_owned(),
                "Decimal" => spelling.engine("Decimal"),
                "ValueExpr" => spelling.engine("ValueExpr"),
                "raw-kdl" => spelling.engine("RawKdl"),
                declared => instances
                    .get(declared)
                    .cloned()
                    .unwrap_or_else(|| declared.to_owned()),
            })
        }
        // A used schema's type is the extern crate's own, re-exported
        // under its alias.
        TypeExpr::Foreign(namespace, name) => instances
            .get(&format!(
                "{}.{}",
                names.resolve(*namespace),
                names.resolve(*name)
            ))
            .cloned()
            .ok_or_else(|| Error::UnsupportedExpression {
                spelling: expr.render(names),
            }),
        TypeExpr::Optional(inner) => Ok(format!(
            "{}<{}>",
            spelling.path("core::option", "Option"),
            render(inner, union)?
        )),
        TypeExpr::Nullable(inner) => Ok(format!(
            "{}<{}>",
            spelling.engine("Nullable"),
            render(inner, union)?
        )),
        TypeExpr::List(inner) => Ok(format!(
            "{}<{}>",
            spelling.path("std::vec", "Vec"),
            render(inner, union)?
        )),
        TypeExpr::OrderedMap(key, value) => Ok(format!(
            "{}<{}, {}>",
            spelling.engine("OrderedMap"),
            render(key, union)?,
            render(value, union)?
        )),
        TypeExpr::Map(key, value) => Ok(format!(
            "{}<{}, {}>",
            spelling.path("std::collections", "BTreeMap"),
            render(key, union)?,
            render(value, union)?
        )),
        // A reference reads as the engine's symbolic `Ref`, resolved
        // against the reading's declarations by linking, never by
        // reading; linking admits only a declared type name inside it.
        TypeExpr::Ref(inner) => match inner.as_ref() {
            TypeExpr::Named(_) => Ok(format!(
                "{}<{}>",
                spelling.engine("Ref"),
                render(inner, None)?
            )),
            _ => Err(Error::UnsupportedExpression {
                spelling: expr.render(names),
            }),
        },
        TypeExpr::Union(_) => match union {
            Some(name) => Ok(name.to_owned()),
            None => Err(Error::UnsupportedExpression {
                spelling: expr.render(names),
            }),
        },
        // A generic instantiation surviving to generation, or a
        // constructor this version does not know, cannot decode; it
        // fails closed rather than emitting a type that cannot read.
        _ => Err(Error::UnsupportedExpression {
            spelling: expr.render(names),
        }),
    }
}

/// The Rust type of a field of type `expr`: `T`, or `Secret<T>` within
/// its `Option` where the schema declares the field secret.
pub fn field_type(
    expr: &TypeExpr,
    secret: bool,
    names: &Names,
    instances: &BTreeMap<String, String>,
    union: &str,
    spelling: Spelling,
) -> Result<String, Error> {
    let render = |expr| rust_type(expr, names, instances, Some(union), spelling);
    if !secret {
        return render(expr);
    }
    let wrap = |inner: String| format!("{}<{inner}>", spelling.engine("Secret"));
    Ok(match expr {
        TypeExpr::Optional(inner) => format!(
            "{}<{}>",
            spelling.path("core::option", "Option"),
            wrap(render(inner)?)
        ),
        _ => wrap(render(expr)?),
    })
}

/// Whether a field's value is a secret, so its generated type is one.
pub fn is_secret(field: &kdlith_engine::FieldDef) -> bool {
    field.sensitivity == Some(kdlith_engine::Sensitivity::Secret)
}

/// The name of the enum an inline union in `owner`'s field `key`
/// renders as.
pub fn inline_union_name(owner: &str, key: &str) -> String {
    format!("{owner}{}", pascal(key))
}

/// The Rust name a monomorphized generic instance takes: the words of
/// its rendered name, each capitalized, joined — `Pair<String, Mode>` as
/// `PairStringMode`. Distinct instances can mangle alike, so a caller
/// checks every mangled name for collisions.
pub fn mangle(rendered: &str) -> String {
    variant_name(rendered)
}

/// The variant an inline union member reads as: the words of its Rust
/// rendering, each capitalized, joined — `u64` as `U64`, `Vec<String>`
/// as `VecString`.
pub fn variant_name(rendering: &str) -> String {
    rendering
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .flat_map(|word| {
            let mut characters = word.chars();
            characters
                .next()
                .map(|first| first.to_ascii_uppercase())
                .into_iter()
                .chain(characters)
        })
        .collect()
}

/// Every sub-expression of a type expression, itself first, in
/// pre-order.
pub fn subexpressions(expr: &TypeExpr) -> Vec<&TypeExpr> {
    let mut found = vec![expr];
    match expr {
        TypeExpr::Optional(inner)
        | TypeExpr::Nullable(inner)
        | TypeExpr::List(inner)
        | TypeExpr::Ref(inner) => found.extend(subexpressions(inner)),
        TypeExpr::Map(key, value) | TypeExpr::OrderedMap(key, value) => {
            found.extend(subexpressions(key));
            found.extend(subexpressions(value));
        }
        TypeExpr::Instantiation(_, arguments) | TypeExpr::Union(arguments) => {
            for argument in arguments {
                found.extend(subexpressions(argument));
            }
        }
        _ => {}
    }
    found
}

/// Whether a type expression's rendering spells the standard library's
/// `BTreeMap`, which the file must import.
pub fn spells_btree_map(expr: &TypeExpr) -> bool {
    subexpressions(expr)
        .into_iter()
        .any(|sub| matches!(sub, TypeExpr::Map(_, _)))
}

/// The engine names a type expression's Rust rendering spells, beyond
/// the named types it references: the generic carriers the engine
/// defines, at any depth.
pub fn engine_names(expr: &TypeExpr, names: &Names) -> Vec<&'static str> {
    let mut found = Vec::new();
    collect_engine_names(expr, names, &mut found);
    found
}

fn collect_engine_names(expr: &TypeExpr, names: &Names, found: &mut Vec<&'static str>) {
    let push = |name: &'static str, found: &mut Vec<&'static str>| {
        if !found.contains(&name) {
            found.push(name);
        }
    };
    match expr {
        TypeExpr::Named(sym) => match names.resolve(*sym) {
            "ValueExpr" => push("ValueExpr", found),
            "Decimal" => push("Decimal", found),
            "raw-kdl" => push("RawKdl", found),
            _ => {}
        },
        TypeExpr::Ref(inner) => {
            push("Ref", found);
            collect_engine_names(inner, names, found);
        }
        TypeExpr::OrderedMap(key, value) => {
            push("OrderedMap", found);
            collect_engine_names(key, names, found);
            collect_engine_names(value, names, found);
        }
        TypeExpr::Nullable(inner) => {
            push("Nullable", found);
            collect_engine_names(inner, names, found);
        }
        TypeExpr::Optional(inner) | TypeExpr::List(inner) => {
            collect_engine_names(inner, names, found);
        }
        TypeExpr::Map(key, value) => {
            collect_engine_names(key, names, found);
            collect_engine_names(value, names, found);
        }
        TypeExpr::Instantiation(_, arguments) | TypeExpr::Union(arguments) => {
            for argument in arguments {
                collect_engine_names(argument, names, found);
            }
        }
        _ => {}
    }
}

/// Lexically normalize a document path: resolve `.` and `..` segments
/// without touching the filesystem, so the shown paths a reader reports
/// become the repository-relative paths generation spells.
pub fn normalize_path(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.last().is_some_and(|last| *last != "..") {
                    segments.pop();
                } else if !absolute {
                    segments.push("..");
                }
            }
            other => segments.push(other),
        }
    }
    let joined = segments.join("/");
    if absolute {
        format!("/{joined}")
    } else {
        joined
    }
}

/// Where the meta-schema form's `build.rs` reads the canonical documents,
/// relative to the generated crate: the repository's sibling layout,
/// `pkg/rs/<crate>` beside `pkg/kdl/schemas/schema`. A constant, so
/// generation stays a pure function of its inputs.
pub const SEED_DIR: &str = "../../kdl/schemas/schema";

/// The `OUT_DIR` subdirectory `build.rs` copies the seed into.
pub const SEED_OUT: &str = "schema";

/// The `OUT_DIR`-relative include path a seed document takes from the
/// generated crate's `src/compile.rs`, as the `concat!` suffix.
pub fn include_path(file_name: &str) -> String {
    format!("/{SEED_OUT}/{file_name}")
}

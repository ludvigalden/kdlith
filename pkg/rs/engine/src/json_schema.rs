//! The JSON Schema projection of a declared type: draft 2020-12, as a
//! tool's `input_schema` wants it. The projection describes the JSON
//! form of a value, which is the KDL value without its kind tags: a
//! string is a JSON string, a list an array, a map or object a JSON
//! object.
//!
//! Every declared type that is reached becomes one entry of `$defs`,
//! keyed by its name (`ns.Name` for a type a used schema declares), and
//! is reached through `$ref`. The root type is written inline, and kept
//! in `$defs` too only when a type reachable from it refers back to it.
//! Output is deterministic: `$defs` entries are in name order, and
//! every other member keeps the declaration order of the type.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use kdlith_diagnostic::registry::{lookup, render};
use kdlith_diagnostic::{DiagnosticRecord, Severity};
use serde_json::{Map, Value as Json, json};

use crate::bind::bound::{self, compare};
use crate::definition::Definition;
use crate::diag::UNKNOWN_TYPE;
use crate::names::Sym;
use crate::types::{
    AssetDecl, Builtin, CodecDecl, Constraint, DatePrecision, FormatRule, ObjectType,
    QuantitySpelling, RAW_KDL, Sensitivity, StringFormat, StringType, TextLayout, TextUnit,
    TypeDecl, TypeExpr, TypeId, TypeKind, UnionType,
};

/// The dialect a projection declares in `$schema`.
pub const JSON_SCHEMA_DIALECT: &str = "https://json-schema.org/draft/2020-12/schema";

const ORIGIN: &str = "export";
const GENERIC_TYPE: &str = "KDLITH-EXP004";

impl Definition {
    /// The JSON Schema (draft 2020-12) of the type `type_name`: a
    /// declared type, a built-in, an instantiation by its rendered name
    /// (`Page<String>`), or a type a used schema declares, qualified
    /// (`ns.Name`).
    ///
    /// An object's `properties` follow its fields in declaration order;
    /// a field is `required` unless its type is `optional<_>` or it has
    /// a fallback. A `nullable<T>` of a primitive widens `type` to
    /// `["T", "null"]`, any other to `anyOf`. A map is an object with
    /// `additionalProperties` (and `propertyNames` when its key type
    /// constrains the spelling), a list an `array`, a `ref<_>` a string,
    /// a union a `oneOf` of its variants, and a secret field is
    /// `writeOnly`. A string type's pattern is anchored whole-string, as
    /// the engine matches it. A codec or asset projects to its wire
    /// type, a string, with a `description`; a raw-kdl field is a string
    /// with `contentMediaType` `application/kdl`.
    ///
    /// # Errors
    ///
    /// `KDLITH-SCH001` when no such type is declared (or a used schema
    /// does not resolve), `KDLITH-EXP004` for a generic declaration,
    /// which has parameters no JSON Schema can leave open.
    pub fn json_schema(&self, type_name: &str) -> Result<Json, Box<DiagnosticRecord>> {
        let mut projector = Projector::default();
        let (scope_def, prefix, id, key) = self.root_type(type_name)?;
        let scope = Scope {
            def: scope_def,
            prefix: &prefix,
        };
        let body = projector.root(scope, id, &key)?;
        let mut schema = Map::new();
        schema.insert("$schema".to_owned(), json!(JSON_SCHEMA_DIALECT));
        schema.insert("title".to_owned(), json!(type_name));
        if let Json::Object(members) = body {
            schema.extend(members);
        }
        if !projector.defs.is_empty() {
            schema.insert(
                "$defs".to_owned(),
                Json::Object(projector.defs.into_iter().collect()),
            );
        }
        Ok(Json::Object(schema))
    }

    /// The definition that declares `type_name`, the prefix its nested
    /// names carry in `$defs`, its id there, and the `$defs` key.
    fn root_type(
        &self,
        type_name: &str,
    ) -> Result<(&Definition, String, TypeId, String), Box<DiagnosticRecord>> {
        if let Some(id) = self
            .names
            .get(type_name)
            .and_then(|sym| self.types.lookup(sym))
        {
            return Ok((self, String::new(), id, type_name.to_owned()));
        }
        if let Some((namespace, name)) = type_name.split_once('.')
            && let (Some(ns), Some(written)) = (self.names.get(namespace), self.names.get(name))
            && let Some((foreign, id)) = self.foreign_type(ns, written)
        {
            return Ok((foreign, format!("{namespace}."), id, type_name.to_owned()));
        }
        Err(unknown_type(type_name))
    }
}

/// The definition a type expression is read in, and the `$defs` prefix
/// its declarations carry: empty for the projected definition's own,
/// `ns.` for a used schema's.
#[derive(Clone, Copy)]
struct Scope<'d> {
    def: &'d Definition,
    prefix: &'d str,
}

#[derive(Default)]
struct Projector {
    defs: BTreeMap<String, Json>,
    /// The `$defs` keys some `$ref` reached after the entry existed.
    referenced: BTreeSet<String>,
}

impl Projector {
    /// The schema of the root type, inline.
    fn root(
        &mut self,
        scope: Scope<'_>,
        id: TypeId,
        key: &str,
    ) -> Result<Json, Box<DiagnosticRecord>> {
        let decl = declared(scope, id)?;
        if let TypeKind::Builtin(builtin) = decl.kind {
            return Ok(builtin_schema(builtin));
        }
        self.define(scope, id, key)?;
        let body = self.defs.get(key).cloned().unwrap_or(Json::Null);
        if !self.referenced.contains(key) {
            self.defs.remove(key);
        }
        Ok(body)
    }

    /// The schema of a type expression.
    fn expr(&mut self, scope: Scope<'_>, ty: &TypeExpr) -> Result<Json, Box<DiagnosticRecord>> {
        Ok(match ty {
            TypeExpr::Named(sym) => self.named(scope, *sym)?,
            TypeExpr::Instantiation(..) => {
                return Err(generic_type(&ty.render(&scope.def.names)));
            }
            // Absence is the object's to express; elsewhere the type is
            // the inner one.
            TypeExpr::Optional(inner) => self.expr(scope, inner)?,
            TypeExpr::Nullable(inner) => nullable(self.expr(scope, inner)?),
            TypeExpr::List(inner) => json!({"type": "array", "items": self.expr(scope, inner)?}),
            TypeExpr::Map(key, value) | TypeExpr::OrderedMap(key, value) => {
                self.map(scope, key, value)?
            }
            TypeExpr::Union(members) => {
                let members = members
                    .iter()
                    .map(|member| self.expr(scope, member))
                    .collect::<Result<Vec<_>, _>>()?;
                json!({"anyOf": members})
            }
            TypeExpr::Ref(inner) => json!({
                "type": "string",
                "description": format!("A reference to a {}.", inner.render(&scope.def.names)),
            }),
            TypeExpr::Foreign(namespace, name) => {
                let (spelled_ns, spelled) = (
                    scope.def.names.resolve(*namespace),
                    scope.def.names.resolve(*name),
                );
                let (foreign, id) = scope
                    .def
                    .foreign_type(*namespace, *name)
                    .ok_or_else(|| unknown_type(&format!("{spelled_ns}.{spelled}")))?;
                let prefix = format!("{}{spelled_ns}.", scope.prefix);
                let key = format!("{prefix}{spelled}");
                let inner = Scope {
                    def: foreign,
                    prefix: &prefix,
                };
                self.reach(inner, id, &key)?
            }
        })
    }

    /// The schema of a name in a type expression: a reference type, a
    /// built-in, or a declared type.
    fn named(&mut self, scope: Scope<'_>, name: Sym) -> Result<Json, Box<DiagnosticRecord>> {
        if let Some(reference) = scope.def.references.iter().find(|decl| decl.name == name) {
            let mut schema = json!({
                "type": "string",
                "description": format!(
                    "A reference to a {} declaration.",
                    scope.def.names.resolve(reference.target),
                ),
            });
            if let Some(codec) = reference
                .codec
                .and_then(|codec| scope.def.types.lookup(codec))
                .and_then(|id| scope.def.types.get(id))
                && let TypeKind::Codec(codec) = &codec.kind
                && let Json::Object(members) = &mut schema
            {
                members.insert("pattern".to_owned(), json!(anchor(&codec.pattern)));
            }
            return Ok(schema);
        }
        let spelled = scope.def.names.resolve(name);
        let id = scope
            .def
            .types
            .lookup(name)
            .ok_or_else(|| unknown_type(spelled))?;
        let key = format!("{}{spelled}", scope.prefix);
        self.reach(scope, id, &key)
    }

    /// A reference to the declared type `id`: its built-in schema
    /// inline, or a `$ref` to its `$defs` entry, defining the entry
    /// first when nothing did yet.
    fn reach(
        &mut self,
        scope: Scope<'_>,
        id: TypeId,
        key: &str,
    ) -> Result<Json, Box<DiagnosticRecord>> {
        match declared(scope, id)?.kind {
            TypeKind::Builtin(builtin) => return Ok(builtin_schema(builtin)),
            TypeKind::RawKdl => return Ok(raw_kdl_schema()),
            _ => {}
        }
        if self.defs.contains_key(key) {
            self.referenced.insert(key.to_owned());
        } else {
            self.define(scope, id, key)?;
        }
        Ok(json!({"$ref": format!("#/$defs/{}", fragment(key))}))
    }

    /// Project the declaration `id` into its `$defs` entry. A
    /// placeholder holds the key meanwhile, so a type that reaches
    /// itself ends at its `$ref`.
    fn define(
        &mut self,
        scope: Scope<'_>,
        id: TypeId,
        key: &str,
    ) -> Result<(), Box<DiagnosticRecord>> {
        let decl = declared(scope, id)?;
        if !decl.parameters.is_empty() {
            return Err(generic_type(scope.def.names.resolve(decl.name)));
        }
        self.defs.insert(key.to_owned(), Json::Null);
        let body = match &decl.kind {
            TypeKind::Builtin(builtin) => builtin_schema(*builtin),
            TypeKind::String(string) => string_schema(string),
            TypeKind::Enum(enumeration) => json!({
                "type": "string",
                "enum": enumeration.members.iter().map(|member| json!(member.name)).collect::<Vec<_>>(),
            }),
            TypeKind::Object(object) => self.object(scope, decl.name, object)?,
            TypeKind::Union(union) => self.union(scope, union)?,
            TypeKind::Map(map) => self.map(scope, &map.key, &map.value)?,
            TypeKind::Codec(codec) => codec_schema(scope, codec),
            TypeKind::Asset(asset) => asset_schema(asset),
            TypeKind::RawKdl => raw_kdl_schema(),
        };
        self.defs.insert(key.to_owned(), body);
        Ok(())
    }

    fn object(
        &mut self,
        scope: Scope<'_>,
        owner: Sym,
        object: &ObjectType,
    ) -> Result<Json, Box<DiagnosticRecord>> {
        let mut properties = Map::new();
        let mut required = Vec::new();
        for field in &object.fields {
            let (inner, optional) = strip_optional(&field.ty);
            let mut schema = self.expr(scope, inner)?;
            if let Json::Object(members) = &mut schema {
                if is_raw_kdl(scope, inner)
                    && let Some(description) = raw_description(scope, owner, field.name)
                {
                    members.insert("description".to_owned(), json!(description));
                }
                if let Some(description) = &field.description {
                    members.insert("description".to_owned(), json!(description));
                }
                if field.sensitivity == Some(Sensitivity::Secret) {
                    members.insert("writeOnly".to_owned(), json!(true));
                }
            }
            let name = scope.def.names.resolve(field.name);
            if !optional && field.fallback.is_none() {
                required.push(json!(name));
            }
            properties.insert(name.to_owned(), schema);
        }
        let mut schema = Map::new();
        schema.insert("type".to_owned(), json!("object"));
        schema.insert("properties".to_owned(), Json::Object(properties));
        if !required.is_empty() {
            schema.insert("required".to_owned(), Json::Array(required));
        }
        schema.insert("additionalProperties".to_owned(), json!(false));
        constrain(scope, object, &mut schema);
        Ok(Json::Object(schema))
    }

    /// A union is an `anyOf` of its variants, as the engine dispatches
    /// it: a scalar starting with a variant's prefix is that variant's
    /// alone, and any other scalar is the first un-prefixed variant that
    /// accepts it, so each un-prefixed scalar branch refuses the
    /// prefixes. A variant spelled by a child node (an object, map, or
    /// union) is bound under its discriminator, and projects as the
    /// one-member object that carries it.
    fn union(
        &mut self,
        scope: Scope<'_>,
        union: &UnionType,
    ) -> Result<Json, Box<DiagnosticRecord>> {
        let prefixes: Vec<String> = union
            .variants
            .iter()
            .filter_map(|variant| variant.prefix.as_deref().map(escape))
            .collect();
        let mut variants = Vec::new();
        for variant in &union.variants {
            let name = scope.def.names.resolve(variant.discriminator);
            let mut schema = self.expr(scope, &variant.ty)?;
            match spelling(scope, &variant.ty) {
                Spelling::Child => schema = wrapped(name, schema),
                // A scalar of an inner union binds directly; only its
                // child-bound variants are under the discriminator.
                Spelling::Either => {
                    schema = json!({"anyOf": [schema.clone(), wrapped(name, schema)]});
                }
                Spelling::Scalar => {
                    if let Json::Object(members) = &mut schema {
                        if let Some(prefix) = &variant.prefix {
                            if !members.contains_key("type") {
                                members.insert("type".to_owned(), json!("string"));
                            }
                            let pattern = json!(format!("^{}", escape(prefix)));
                            if members.contains_key("pattern") {
                                let all = members.entry("allOf").or_insert_with(|| json!([]));
                                if let Json::Array(all) = all {
                                    all.push(json!({"pattern": pattern}));
                                }
                            } else {
                                members.insert("pattern".to_owned(), pattern);
                            }
                        } else if !prefixes.is_empty() {
                            members.insert(
                                "not".to_owned(),
                                json!({"type": "string", "pattern": format!("^(?:{})", prefixes.join("|"))}),
                            );
                        }
                    }
                }
            }
            if let Json::Object(members) = &mut schema {
                members.insert("title".to_owned(), json!(name));
            }
            variants.push(schema);
        }
        Ok(json!({"anyOf": variants}))
    }

    fn map(
        &mut self,
        scope: Scope<'_>,
        key: &TypeExpr,
        value: &TypeExpr,
    ) -> Result<Json, Box<DiagnosticRecord>> {
        let key = self.expr(scope, key)?;
        let mut schema = Map::new();
        schema.insert("type".to_owned(), json!("object"));
        schema.insert("additionalProperties".to_owned(), self.expr(scope, value)?);
        if let Some(names) = property_names(key) {
            schema.insert("propertyNames".to_owned(), names);
        }
        Ok(Json::Object(schema))
    }
}

fn declared<'d>(scope: Scope<'d>, id: TypeId) -> Result<&'d TypeDecl, Box<DiagnosticRecord>> {
    scope
        .def
        .types
        .get(id)
        .ok_or_else(|| unknown_type(&format!("#{}", id.index())))
}

/// The projection of a raw subtree: its text, a KDL document's children.
fn raw_kdl_schema() -> Json {
    json!({"type": "string", "contentMediaType": "application/kdl"})
}

fn is_raw_kdl(scope: Scope<'_>, ty: &TypeExpr) -> bool {
    matches!(ty, TypeExpr::Named(sym) if scope.def.names.resolve(*sym) == RAW_KDL)
}

/// What the raw bindings that fill `field` of the object type `owner`
/// agree on: `KDL validated by used schema NS (profile P)`. Nothing
/// when no binding names a schema, or when the bindings disagree.
fn raw_description(scope: Scope<'_>, owner: Sym, field: Sym) -> Option<String> {
    let mut named: Option<(Sym, Option<Sym>)> = None;
    for (_, decl) in scope.def.bindings.iter() {
        if decl.ty != Some(owner) {
            continue;
        }
        let Some((filled, schema, profile)) = crate::compile::raw_binding(decl) else {
            continue;
        };
        if filled.name != field {
            continue;
        }
        let schema = schema?;
        match named {
            None => named = Some((schema, profile)),
            Some(earlier) if earlier == (schema, profile) => {}
            Some(_) => return None,
        }
    }
    let (schema, profile) = named?;
    let names = &scope.def.names;
    Some(match profile {
        Some(profile) => format!(
            "KDL validated by used schema {} (profile {})",
            names.resolve(schema),
            names.resolve(profile)
        ),
        None => format!("KDL validated by used schema {}", names.resolve(schema)),
    })
}

fn builtin_schema(builtin: Builtin) -> Json {
    match builtin {
        Builtin::String => json!({"type": "string"}),
        Builtin::Bool => json!({"type": "boolean"}),
        Builtin::Integer => json!({"type": "integer"}),
        Builtin::U64 => json!({"type": "integer", "minimum": 0, "maximum": u64::MAX}),
        Builtin::Decimal => json!({"type": "number"}),
        Builtin::ValueExpr => json!({"type": ["string", "number", "boolean", "null"]}),
    }
}

fn string_schema(string: &StringType) -> Json {
    let mut schema = Map::new();
    schema.insert("type".to_owned(), json!("string"));
    let mut notes: Vec<String> = Vec::new();
    let mut extra = Vec::new();
    let projection = string.format.as_ref().map(format_projection);
    if let Some(projection) = &projection {
        if let Some(name) = projection.format {
            schema.insert("format".to_owned(), json!(name));
        }
        if let Some(note) = &projection.note {
            notes.push(note.clone());
        }
    }
    match (
        projection.and_then(|projection| projection.pattern),
        &string.pattern,
    ) {
        (Some(format), Some(pattern)) => {
            schema.insert("pattern".to_owned(), json!(anchor(pattern)));
            extra.push(json!({"pattern": format}));
        }
        (Some(format), None) => {
            schema.insert("pattern".to_owned(), json!(format));
        }
        (None, pattern) => {
            if string
                .format
                .as_ref()
                .is_some_and(|rule| rule.format == StringFormat::ZeroPadded && rule.width.is_none())
            {
                // A zero-padded format with no width: the engine rejects
                // every string.
                schema.insert("not".to_owned(), json!({}));
                notes.push(
                    "The type declares a zero-padded format with no width, which no string satisfies."
                        .to_owned(),
                );
            }
            if let Some(pattern) = pattern {
                schema.insert("pattern".to_owned(), json!(anchor(pattern)));
            }
        }
    }
    if let Some(min) = string.min_length {
        schema.insert("minLength".to_owned(), json!(min));
    }
    if let Some(max) = string.max_length {
        schema.insert("maxLength".to_owned(), json!(max));
    }
    if !extra.is_empty() {
        schema.insert("allOf".to_owned(), Json::Array(extra));
    }
    if string.layout == Some(TextLayout::Prose) {
        notes.push(
            "Prose: each run of whitespace within a paragraph reads as one space.".to_owned(),
        );
    }
    if let Some(validator) = &string.validator {
        notes.push(format!(
            "Checked on read by the registered validator {}, which a JSON Schema does not express.",
            validator.name
        ));
    }
    if !notes.is_empty() {
        schema.insert("description".to_owned(), json!(notes.join(" ")));
    }
    Json::Object(schema)
}

/// What a built-in string format projects to.
struct FormatProjection {
    /// The JSON Schema `format` it names, if any.
    format: Option<&'static str>,
    /// The whole-string pattern that spells it exactly (none for a
    /// zero-padded format without a width, which nothing satisfies, and
    /// for a grammar no regular expression captures).
    pattern: Option<String>,
    /// A description of what the schema leaves to kdlith's own check.
    note: Option<String>,
}

fn format_projection(rule: &FormatRule) -> FormatProjection {
    let exact = |format, pattern: &str| FormatProjection {
        format,
        pattern: Some(pattern.to_owned()),
        note: None,
    };
    let named = |format, note: &str| FormatProjection {
        format,
        pattern: None,
        note: Some(note.to_owned()),
    };
    let hex = |count: usize| format!("[0-9a-fA-F]{{{count}}}");
    match rule.format {
        StringFormat::Uuid => FormatProjection {
            format: Some("uuid"),
            pattern: Some(format!(
                "^{}-{}-{}-{}-{}$",
                hex(8),
                hex(4),
                hex(4),
                hex(4),
                hex(12)
            )),
            note: None,
        },
        StringFormat::KebabCase => exact(None, "^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$"),
        StringFormat::LowerSnake => exact(None, "^[a-z][a-z0-9]*(?:_[a-z0-9]+)*$"),
        StringFormat::UpperSnake => exact(None, "^[A-Z][A-Z0-9]*(?:_[A-Z0-9]+)*$"),
        StringFormat::CamelCase => exact(None, "^[a-z][A-Za-z0-9]*$"),
        StringFormat::ZeroPadded => FormatProjection {
            format: None,
            pattern: rule.width.map(|width| format!("^[0-9]{{{width}}}$")),
            note: None,
        },
        StringFormat::Duration | StringFormat::ByteSize => quantity(rule),
        StringFormat::HttpMethod => exact(
            None,
            "^(?:GET|HEAD|POST|PUT|DELETE|CONNECT|OPTIONS|TRACE|PATCH)$",
        ),
        StringFormat::Url if !rule.schemes.is_empty() => {
            let schemes: Vec<&str> = rule.schemes.iter().map(|s| s.name()).collect();
            FormatProjection {
                format: Some("uri"),
                pattern: Some(format!("^(?:{}):", schemes.join("|"))),
                note: Some(format!(
                    "A URL of scheme {}, lowercase, checked by the scheme's own grammar (kdlith format url).",
                    schemes.join(", ")
                )),
            }
        }
        StringFormat::Date => {
            let (format, pattern) = match rule.precision.unwrap_or(DatePrecision::Day) {
                DatePrecision::Year => (None, "^[0-9]{4}(?:-[0-9]{2}(?:-[0-9]{2})?)?$"),
                DatePrecision::Month => (None, "^[0-9]{4}-[0-9]{2}(?:-[0-9]{2})?$"),
                DatePrecision::Day => (Some("date"), "^[0-9]{4}-[0-9]{2}-[0-9]{2}$"),
            };
            FormatProjection {
                format,
                pattern: Some(pattern.to_owned()),
                note: Some("A date of the Gregorian calendar (kdlith format date).".to_owned()),
            }
        }
        StringFormat::Url => named(
            Some("uri"),
            "An absolute http or https URL with a host and no user information (kdlith format url).",
        ),
        StringFormat::Timestamp => named(
            Some("date-time"),
            "An RFC 3339 date-time with seconds and a mandatory offset, uppercase T and Z (kdlith format timestamp).",
        ),
        StringFormat::Regex => named(
            None,
            "A Rust regular expression (regex crate syntax), not ECMA-262, so it carries no JSON Schema regex format: (?i), (?P<n>), \\z and [[:alpha:]] are valid; lookaround and backreferences are not (kdlith format regex).",
        ),
        StringFormat::Glob => named(
            None,
            "A glob of *, **, ?, [...] classes and {a,b} alternations, with backslash escapes (kdlith format glob).",
        ),
        StringFormat::Selector => named(
            None,
            "A comma list of CSS selectors in the Selectors Level 4 grammar; any pseudo-class and pseudo-element name is accepted, only syntax is checked (kdlith format selector).",
        ),
    }
}

/// A `duration` or a `byte-size`: the pattern of its spelling, and in words
/// what a pattern cannot say.
fn quantity(rule: &FormatRule) -> FormatProjection {
    let duration = rule.format == StringFormat::Duration;
    let free = rule.spelling == Some(QuantitySpelling::Free);
    let number = r"[0-9]+(?:\.[0-9]+)?";
    let pattern = match (duration, free) {
        (true, false) => duration_pattern(),
        (true, true) => format!(
            "^(?:(?:{number}(?:w|d|h|m|s|ms|us|\u{b5}s|ns))+|P(?:{number}[WD])*(?:T(?:{number}[HMS])+)?)$"
        ),
        (false, false) => "^[0-9]+(?:B|KB|MB|GB|TB|KiB|MiB|GiB|TiB)$".to_owned(),
        (false, true) => {
            let number = r"[0-9][0-9_]*(?:\.[0-9][0-9_]*)?";
            format!("^{number}(?: ?(?:B|kB|MB|GB|TB|PB|KiB|MiB|GiB|TiB|PiB))?$")
        }
    };
    let what = match (free, duration) {
        (false, _) => None,
        (true, true) => Some("A duration, its units from the longest and each once"),
        (true, false) => Some("A whole number of bytes"),
    };
    let least = rule.least.as_ref().map(|least| match what {
        Some(_) => format!(", at least {least}"),
        None => format!("At least {least}"),
    });
    let note = (what.is_some() || least.is_some()).then(|| {
        let name = rule.format.name();
        let (what, least) = (what.unwrap_or_default(), least.unwrap_or_default());
        format!("{what}{least} (kdlith format {name}).")
    });
    FormatProjection {
        format: None,
        pattern: Some(pattern),
        note,
    }
}

/// `<digits>d`, `h`, `m`, `s`, `ms` groups in that order, the first
/// being any of them: one alternative per first unit, then every later
/// unit optional.
fn duration_pattern() -> String {
    const UNITS: [&str; 5] = ["d", "h", "m", "s", "ms"];
    let alternatives: Vec<String> = (0..UNITS.len())
        .map(|first| {
            let mut alternative = format!("[0-9]+{}", UNITS[first]);
            for later in &UNITS[first + 1..] {
                alternative.push_str(&format!("(?:[0-9]+{later})?"));
            }
            alternative
        })
        .collect();
    format!("^(?:{})$", alternatives.join("|"))
}

/// A codec's wire type is the string it decodes from.
fn codec_schema(scope: Scope<'_>, codec: &CodecDecl) -> Json {
    json!({
        "type": "string",
        "pattern": anchor(&codec.pattern),
        "description": format!(
            "A pattern codec: the string decodes to a {}.",
            codec.output.render(&scope.def.names),
        ),
    })
}

/// An asset's wire type is the location string that names it.
fn asset_schema(asset: &AssetDecl) -> Json {
    let mut description = format!("A location naming a {}", asset.kind.name());
    if !asset.extensions.is_empty() {
        description.push_str(&format!(" with extension {}", asset.extensions.join(", ")));
    }
    description.push_str(", resolved from the ");
    description.push_str(asset.base.name());
    description.push('.');
    json!({"type": "string", "description": description})
}

/// The type without a leading `optional<_>`, and whether it had one.
fn strip_optional(ty: &TypeExpr) -> (&TypeExpr, bool) {
    match ty {
        TypeExpr::Optional(inner) => (strip_optional(inner).0, true),
        other => (other, false),
    }
}

/// `schema` or null: a primitive widens its `type`, anything else is an
/// `anyOf`.
fn nullable(schema: Json) -> Json {
    let Json::Object(mut members) = schema else {
        return schema;
    };
    let primitive = match members.get("type") {
        Some(Json::String(kind)) => {
            matches!(kind.as_str(), "string" | "boolean" | "integer" | "number")
                .then(|| kind.clone())
        }
        Some(Json::Array(kinds)) if kinds.iter().any(|kind| kind == "null") => {
            return Json::Object(members);
        }
        _ => None,
    };
    if let Some(kind) = primitive {
        members.insert("type".to_owned(), json!([kind, "null"]));
        return Json::Object(members);
    }
    json!({"anyOf": [Json::Object(members), {"type": "null"}]})
}

/// What a map's keys must spell, when the key schema says more than "a
/// string".
fn property_names(key: Json) -> Option<Json> {
    let constrained = key.get("$ref").is_some()
        || (key.get("type") == Some(&json!("string"))
            && ["pattern", "enum", "format"]
                .iter()
                .any(|member| key.get(member).is_some()));
    constrained.then_some(key)
}

/// How the engine spells the value of a union variant of some type.
enum Spelling {
    /// A scalar, bound directly.
    Scalar,
    /// An object or map: a child node, bound under the discriminator.
    Child,
    /// A union: its scalar variants bind directly, its child-bound
    /// ones under the discriminators.
    Either,
}

fn spelling(scope: Scope<'_>, ty: &TypeExpr) -> Spelling {
    let (def, id) = match ty {
        TypeExpr::Named(sym) => match scope.def.types.lookup(*sym) {
            Some(id) => (scope.def, id),
            None => return Spelling::Scalar,
        },
        TypeExpr::Foreign(namespace, name) => match scope.def.foreign_type(*namespace, *name) {
            Some(found) => found,
            None => return Spelling::Scalar,
        },
        _ => return Spelling::Scalar,
    };
    match def.types.get(id).map(|decl| &decl.kind) {
        Some(TypeKind::Object(_) | TypeKind::Map(_)) => Spelling::Child,
        Some(TypeKind::Union(_)) => Spelling::Either,
        _ => Spelling::Scalar,
    }
}

/// `schema` as the one-member object that carries it under `name`.
fn wrapped(name: &str, schema: Json) -> Json {
    json!({
        "type": "object",
        "properties": {name: schema},
        "required": [name],
        "additionalProperties": false,
    })
}

/// The object constraints as JSON Schema keywords: a bound on the
/// field's number (or on each element of a list), `dependentRequired`
/// for `requires` and `all-or-none`, and `allOf` entries over
/// `required` for `at-most-one`, `exactly-one-field` and
/// `at-least-one-field`. A constraint that only warns is left out: a
/// JSON Schema can only refuse.
fn constrain(scope: Scope<'_>, object: &ObjectType, schema: &mut Map<String, Json>) {
    let name = |sym: &Sym| scope.def.names.resolve(*sym).to_owned();
    let mut dependent: Map<String, Json> = Map::new();
    let mut all_of = Vec::new();
    let mut depend = |field: String, needs: Vec<String>| {
        if let Json::Array(held) = dependent.entry(field).or_insert_with(|| json!([])) {
            for need in needs {
                if !held.iter().any(|have| have == &json!(need)) {
                    held.push(json!(need));
                }
            }
        }
    };
    let filled: Vec<&str> = object
        .fields
        .iter()
        .filter(|field| field.fallback.is_some())
        .map(|field| scope.def.names.resolve(field.name))
        .collect();
    // A computed fallback is the host's to supply, or not.
    let computed = |field: &Sym| {
        let mut fields = object.fields.iter();
        fields.any(|held| {
            held.name == *field
                && (held.fallback.as_ref()).is_some_and(|fallback| fallback.literal().is_none())
        })
    };
    let never = || json!({"not": {}});
    for constraint in &object.constraints {
        // One that applies only at times is left out: said without its
        // condition, it would refuse what binds.
        if !constraint.conditions().is_empty() {
            continue;
        }
        // One that warns refuses nothing.
        let (constraint, Severity::Error) = constraint.severity() else {
            continue;
        };
        // The fields the rule counts: those a fallback fills are always
        // there, and the others are what a document may leave out.
        let counted = match constraint {
            Constraint::AllOrNone(fields)
            | Constraint::AtMostOne(fields)
            | Constraint::ExactlyOneField(fields)
            | Constraint::AtLeastOneField(fields) => &fields[..],
            _ => &[],
        };
        if counted.iter().any(computed) {
            continue;
        }
        let (always, open): (Vec<String>, Vec<String>) = counted
            .iter()
            .map(&name)
            .partition(|field| filled.contains(&field.as_str()));
        let any_of = |names: &[String]| -> Vec<Json> {
            names
                .iter()
                .map(|name| json!({"required": [name]}))
                .collect()
        };
        match constraint {
            Constraint::Warning(_) | Constraint::When { .. } | Constraint::Told { .. } => {}
            Constraint::AtLeastOneField(_) if !always.is_empty() => {}
            Constraint::AllOrNone(_) if !always.is_empty() => {
                if !open.is_empty() {
                    all_of.push(json!({"required": open}));
                }
            }
            Constraint::AtMostOne(_) | Constraint::ExactlyOneField(_) if always.len() > 1 => {
                all_of.push(never());
            }
            Constraint::AtMostOne(_) | Constraint::ExactlyOneField(_) if always.len() == 1 => {
                if !open.is_empty() {
                    all_of.push(json!({"not": {"anyOf": any_of(&open)}}));
                }
            }
            Constraint::AllOrNone(_) => {
                for field in &open {
                    let others = open.iter().filter(|other| *other != field).cloned();
                    depend(field.clone(), others.collect());
                }
            }
            Constraint::Requires { field, required } => {
                if filled.contains(&name(required).as_str()) || computed(field) {
                    continue;
                }
                if filled.contains(&name(field).as_str()) {
                    all_of.push(json!({"required": [name(required)]}));
                } else {
                    depend(name(field), vec![name(required)]);
                }
            }
            Constraint::AtMostOne(_) => {
                let pairs: Vec<Json> = open
                    .iter()
                    .enumerate()
                    .flat_map(|(at, first)| {
                        open[at + 1..]
                            .iter()
                            .map(move |second| json!({"required": [first, second]}))
                    })
                    .collect();
                if !pairs.is_empty() {
                    all_of.push(json!({"not": {"anyOf": pairs}}));
                }
            }
            Constraint::ExactlyOneField(_) => {
                all_of.push(json!({"oneOf": any_of(&open)}));
            }
            Constraint::Length { field, min, max } => {
                let Some(target) = array(schema, scope.def.names.resolve(*field)) else {
                    continue;
                };
                if let Some(min) = min {
                    let held = target.get("minItems").and_then(Json::as_u64).unwrap_or(0);
                    target.insert("minItems".to_owned(), json!(held.max(*min)));
                }
                if let Some(max) = max {
                    let held = target
                        .get("maxItems")
                        .and_then(Json::as_u64)
                        .unwrap_or(u64::MAX);
                    target.insert("maxItems".to_owned(), json!(held.min(*max)));
                }
            }
            Constraint::Distinct { field } => {
                if let Some(target) = array(schema, scope.def.names.resolve(*field)) {
                    target.insert("uniqueItems".to_owned(), json!(true));
                }
            }
            Constraint::AtLeastOneField(_) => {
                all_of.push(json!({"anyOf": any_of(&open)}));
            }
            Constraint::Bound { field, range } => {
                let Some(target) = element(schema, scope.def.names.resolve(*field)) else {
                    continue;
                };
                for (key, end, looser) in [
                    ("minimum", &range.min, Ordering::Less),
                    ("maximum", &range.max, Ordering::Greater),
                    ("exclusiveMinimum", &range.above, Ordering::Less),
                    ("exclusiveMaximum", &range.below, Ordering::Greater),
                ] {
                    let Some(end) = end else { continue };
                    let held = target.get(key).map(Json::to_string);
                    let tighter = held.is_none_or(|held| compare(&held, end) == Some(looser));
                    if let Some(end) = bound::plain(end, looser.is_lt()).filter(|_| tighter) {
                        target.insert(key.to_owned(), end);
                    }
                }
            }
            // A JSON Schema counts no words.
            Constraint::TextLength {
                unit: TextUnit::Words,
                ..
            } => {}
            Constraint::TextLength {
                field, min, max, ..
            } => {
                let Some(target) = element(schema, scope.def.names.resolve(*field)) else {
                    continue;
                };
                let held = |key: &str| target.get(key).and_then(Json::as_u64);
                let min = min.map(|min| held("minLength").unwrap_or(0).max(min));
                let max = max.map(|max| held("maxLength").unwrap_or(u64::MAX).min(max));
                for (key, end) in [("minLength", min), ("maxLength", max)] {
                    if let Some(end) = end {
                        target.insert(key.to_owned(), json!(end));
                    }
                }
            }
            Constraint::Matches { field, pattern } | Constraint::Excludes { field, pattern } => {
                let Some(target) = element(schema, scope.def.names.resolve(*field)) else {
                    continue;
                };
                let rule = match constraint {
                    Constraint::Matches { .. } => json!({"pattern": anchor(pattern.as_str())}),
                    _ => json!({"not": {"type": "string", "pattern": unnamed(pattern.as_str())}}),
                };
                let rules = target.entry("allOf").or_insert_with(|| json!([]));
                if let Json::Array(rules) = rules {
                    rules.push(rule);
                }
            }
        }
    }
    if !dependent.is_empty() {
        schema.insert("dependentRequired".to_owned(), Json::Object(dependent));
    }
    if !all_of.is_empty() {
        schema.insert("allOf".to_owned(), Json::Array(all_of));
    }
}

/// The schema of the list a property holds, where a nullable one has it in
/// an arm of its `anyOf`.
fn array<'s>(
    schema: &'s mut serde_json::Map<String, Json>,
    name: &str,
) -> Option<&'s mut serde_json::Map<String, Json>> {
    let Json::Object(property) = schema.get_mut("properties")?.get_mut(name)? else {
        return None;
    };
    if property.contains_key("items") {
        return Some(property);
    }
    let arms = property.get_mut("anyOf")?.as_array_mut()?;
    let list = arms.iter_mut().find(|arm| arm.get("items").is_some())?;
    list.as_object_mut()
}

/// The schema of what a rule over a property judges: its elements where it
/// is a list, also inside the `anyOf` a nullable list is.
fn element<'s>(
    schema: &'s mut serde_json::Map<String, Json>,
    name: &str,
) -> Option<&'s mut serde_json::Map<String, Json>> {
    let has_items = |schema: &Json| schema.get("items").is_some();
    let property = schema.get_mut("properties")?.get_mut(name)?;
    if has_items(property) {
        return property.get_mut("items")?.as_object_mut();
    }
    let arm = property.get("anyOf").and_then(Json::as_array);
    match arm.and_then(|arms| arms.iter().position(has_items)) {
        Some(at) => property["anyOf"][at]["items"].as_object_mut(),
        None => property.as_object_mut(),
    }
}

/// The pattern as the engine matches it: the whole string.
fn anchor(pattern: &str) -> String {
    format!("^(?:{})$", unnamed(pattern))
}

/// The pattern with the names of
/// its groups are left out, as the engines a JSON Schema is read by spell
/// them each its own way, and nothing in a pattern refers to one.
fn unnamed(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut rest = pattern;
    let mut class = 0_usize;
    while let Some(next) = rest.chars().next() {
        let named = ["(?<", "(?P<"]
            .iter()
            .find_map(|open| rest.strip_prefix(open))
            .filter(|_| class == 0)
            .and_then(|named| named.split_once('>'));
        if let Some((_, after)) = named {
            out.push('(');
            rest = after;
            continue;
        }
        let taken = match next {
            '\\' => 1 + rest[1..].chars().next().map_or(0, char::len_utf8),
            // A bracket first in a class is one of its characters.
            '[' if rest.starts_with("[^]") => 3,
            '[' if rest.starts_with("[]") => 2,
            _ => next.len_utf8(),
        };
        match next {
            '[' => class += 1,
            ']' => class = class.saturating_sub(1),
            _ => {}
        }
        out.push_str(&rest[..taken]);
        rest = &rest[taken..];
    }
    out
}

/// `text` as a pattern that matches it literally.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if "\\^$.*+?()[]{}|".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// A `$defs` key as a URI fragment of a JSON pointer.
fn fragment(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    for ch in key.chars() {
        match ch {
            '~' => out.push_str("~0"),
            '/' => out.push_str("~1"),
            ch if ch.is_ascii_alphanumeric() || "-._".contains(ch) => out.push(ch),
            ch => {
                let mut buffer = [0; 4];
                for byte in ch.encode_utf8(&mut buffer).bytes() {
                    out.push_str(&format!("%{byte:02X}"));
                }
            }
        }
    }
    out
}

fn record(code: &str, values: &[&str]) -> Box<DiagnosticRecord> {
    let record =
        DiagnosticRecord::from_code(code).expect("the code is registered and never retired");
    Box::new(
        match lookup(code) {
            Some(definition) => record.with_message(render(definition.message_template, values)),
            None => record,
        }
        .with_origin(ORIGIN),
    )
}

fn unknown_type(name: &str) -> Box<DiagnosticRecord> {
    record(UNKNOWN_TYPE, &[name])
}

fn generic_type(name: &str) -> Box<DiagnosticRecord> {
    record(GENERIC_TYPE, &[name])
}

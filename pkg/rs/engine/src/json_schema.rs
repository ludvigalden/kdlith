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

use std::collections::{BTreeMap, BTreeSet};

use kdlith_diagnostic::DiagnosticRecord;
use kdlith_diagnostic::registry::{lookup, render};
use serde_json::{Map, Value as Json, json};

use crate::definition::Definition;
use crate::diag::UNKNOWN_TYPE;
use crate::names::Sym;
use crate::types::{
    AssetDecl, Builtin, CodecDecl, FormatRule, ObjectType, Sensitivity, StringFormat, StringType,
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
    /// type, a string, with a `description`.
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
                json!({"oneOf": members})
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
            return Ok(json!({
                "type": "string",
                "description": format!(
                    "A reference to a {} declaration.",
                    scope.def.names.resolve(reference.target),
                ),
            }));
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
        if let TypeKind::Builtin(builtin) = declared(scope, id)?.kind {
            return Ok(builtin_schema(builtin));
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
            TypeKind::Object(object) => self.object(scope, object)?,
            TypeKind::Union(union) => self.union(scope, union)?,
            TypeKind::Map(map) => self.map(scope, &map.key, &map.value)?,
            TypeKind::Codec(codec) => codec_schema(scope, codec),
            TypeKind::Asset(asset) => asset_schema(asset),
            // A raw node projects to its text, and is one arm here:
            // `{"type": "string", "contentMediaType": "application/kdl"}`.
        };
        self.defs.insert(key.to_owned(), body);
        Ok(())
    }

    fn object(
        &mut self,
        scope: Scope<'_>,
        object: &ObjectType,
    ) -> Result<Json, Box<DiagnosticRecord>> {
        let mut properties = Map::new();
        let mut required = Vec::new();
        for field in &object.fields {
            let (inner, optional) = strip_optional(&field.ty);
            let mut schema = self.expr(scope, inner)?;
            if let Json::Object(members) = &mut schema {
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
        Ok(Json::Object(schema))
    }

    /// A union is a `oneOf` of its variants; a prefixed variant also
    /// carries the pattern its prefix selects it by.
    fn union(
        &mut self,
        scope: Scope<'_>,
        union: &UnionType,
    ) -> Result<Json, Box<DiagnosticRecord>> {
        let mut variants = Vec::new();
        for variant in &union.variants {
            let mut schema = self.expr(scope, &variant.ty)?;
            if let Json::Object(members) = &mut schema {
                members.insert(
                    "title".to_owned(),
                    json!(scope.def.names.resolve(variant.discriminator)),
                );
                if let Some(prefix) = &variant.prefix {
                    members.insert("pattern".to_owned(), json!(format!("^{}", escape(prefix))));
                }
            }
            variants.push(schema);
        }
        Ok(json!({"oneOf": variants}))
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
        if constrains_spelling(&key) {
            schema.insert("propertyNames".to_owned(), key);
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

fn builtin_schema(builtin: Builtin) -> Json {
    match builtin {
        Builtin::String => json!({"type": "string"}),
        Builtin::Bool => json!({"type": "boolean"}),
        Builtin::Integer => json!({"type": "integer"}),
        Builtin::U64 => json!({"type": "integer", "minimum": 0}),
        Builtin::Decimal => json!({"type": "number"}),
        Builtin::ValueExpr => json!({"type": ["string", "number", "boolean", "null"]}),
    }
}

fn string_schema(string: &StringType) -> Json {
    let mut schema = Map::new();
    schema.insert("type".to_owned(), json!("string"));
    let format = string.format.as_ref().map(format_constraint);
    let mut extra = Vec::new();
    match (format, &string.pattern) {
        (Some(Format::Named(name)), pattern) => {
            schema.insert("format".to_owned(), json!(name));
            if let Some(pattern) = pattern {
                schema.insert("pattern".to_owned(), json!(anchor(pattern)));
            }
        }
        (Some(Format::Pattern(format)), Some(pattern)) => {
            schema.insert("pattern".to_owned(), json!(anchor(pattern)));
            extra.push(json!({"pattern": format}));
        }
        (Some(Format::Pattern(format)), None) => {
            schema.insert("pattern".to_owned(), json!(format));
        }
        (None, Some(pattern)) => {
            schema.insert("pattern".to_owned(), json!(anchor(pattern)));
        }
        (None, None) => {}
    }
    if let Some(min) = string.min_length {
        schema.insert("minLength".to_owned(), json!(min));
    }
    if !extra.is_empty() {
        schema.insert("allOf".to_owned(), Json::Array(extra));
    }
    if let Some(validator) = &string.validator {
        schema.insert(
            "description".to_owned(),
            json!(format!(
                "Checked on read by the registered validator {}, which a JSON Schema does not express.",
                validator.name
            )),
        );
    }
    Json::Object(schema)
}

/// What a built-in string format projects to: a JSON Schema `format`
/// where one exists, else the whole-string pattern that spells it.
enum Format {
    Named(&'static str),
    Pattern(String),
}

fn format_constraint(rule: &FormatRule) -> Format {
    match rule.format {
        StringFormat::Uuid => Format::Named("uuid"),
        StringFormat::KebabCase => Format::Pattern("^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$".to_owned()),
        StringFormat::LowerSnake => Format::Pattern("^[a-z][a-z0-9]*(?:_[a-z0-9]+)*$".to_owned()),
        StringFormat::UpperSnake => Format::Pattern("^[A-Z][A-Z0-9]*(?:_[A-Z0-9]+)*$".to_owned()),
        StringFormat::CamelCase => Format::Pattern("^[a-z][A-Za-z0-9]*$".to_owned()),
        StringFormat::ZeroPadded => Format::Pattern(match rule.width {
            Some(width) => format!("^[0-9]{{{width}}}$"),
            None => "^[0-9]+$".to_owned(),
        }),
    }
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

/// Whether a map's key schema says more than "a string".
fn constrains_spelling(key: &Json) -> bool {
    key.get("$ref").is_some()
        || (key.get("type") == Some(&json!("string"))
            && ["pattern", "enum", "format"]
                .iter()
                .any(|member| key.get(member).is_some()))
}

/// The pattern as the engine matches it: the whole string.
fn anchor(pattern: &str) -> String {
    format!("^(?:{pattern})$")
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

//! Decoding scalar values against compiled type expressions: the check a
//! binder runs on every bound scalar and the compiler runs on every
//! literal a definition writes.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::iter;
use std::sync::Arc;

use kdlith_diagnostic::Severity;
use kdlith_model::{Asset, Entry, Location, QualifiedName, Reference, Value};
use regex::Regex;

use crate::bind::CONCEALED;
use crate::definition::{Definition, Qualification, ReferenceDecl};
use crate::distinct;
use crate::extensions::TYPE_EXPRESSION_VALIDATOR;
use crate::message;
use crate::names::{Names, Sym};
use crate::pattern::anchored;
use crate::summary;
use crate::syntax::parse_u64;
use crate::type_expr::{self, ExprError};
use crate::types::{
    Builtin, CodecDecl, Constraint, FieldDef, ObjectType, Sensitivity, StringType, TypeCatalog,
    TypeDecl, TypeExpr, TypeId, TypeKind, UnionType, Variant,
};
pub(crate) use kdlith_typed::number::{Class, class, found};

/// The compiled patterns of one definition's string types and codecs,
/// built once.
#[derive(Clone, Debug, Default)]
pub(crate) struct Decoder {
    patterns: BTreeMap<TypeId, Regex>,
    codecs: BTreeMap<TypeId, Regex>,
    references: BTreeMap<Sym, ReferenceSyntax>,
    /// The references each string type's text holds: the reference type
    /// and the pattern finding it.
    texts: BTreeMap<TypeId, Vec<(Sym, Regex)>>,
    /// The other types a node that binds as a type may bind as.
    cased: Vec<(TypeExpr, Vec<TypeExpr>)>,
    /// Each qualified type name the definition writes, by its namespace
    /// and name symbols, to the used definition and its own symbol for
    /// the type: a foreign value decodes through that definition's
    /// decoder.
    foreign: BTreeMap<(Sym, Sym), (Arc<Definition>, Sym)>,
}

/// How a field typed by a declared reference type decodes its spelling.
#[derive(Clone, Debug)]
struct ReferenceSyntax {
    /// The lookup domain, else the target's.
    domain: String,
    codec: TypeId,
    /// How each of the codec's captures is read, in capture order.
    captures: Vec<CaptureSyntax>,
    /// The qualification may take a missing qualifier from context.
    contextual: bool,
}

/// How one capture of a reference's codec is read.
#[derive(Clone, Copy, Debug)]
struct CaptureSyntax {
    /// The capture's group in the codec's pattern, when it has one.
    group: Option<usize>,
    /// The capture is a qualifier, not a name segment.
    qualifier: bool,
    /// The capture's type is numeric, so its text is a number.
    numeric: bool,
}

/// Where a value is checked: its site, resolved only when the decoded
/// value records it, and the qualifier-context value in effect there —
/// the value of the slot the reference's binding chose — which a
/// reference whose qualification may come from context carries.
#[derive(Clone, Copy)]
pub(crate) struct At<'a> {
    pub(crate) site: &'a dyn Fn() -> Location,
    pub(crate) context: Option<&'a str>,
    /// How many unions, codecs and references read the value, one within
    /// another.
    pub(crate) depth: u16,
    /// What they asked so far, once one of them did.
    pub(crate) asked: Option<&'a RefCell<Asked>>,
    /// The first of them, each still being asked.
    pub(crate) open: Option<&'a Open<'a>>,
}

/// A question being asked, and the one it was asked within.
pub(crate) struct Open<'a> {
    id: TypeId,
    reads: Reads,
    value: &'a Value,
    outer: Option<&'a Open<'a>>,
}

/// The most unions, codecs and references that read one text, one within
/// another. A codec may read its own captures, as a list's tail is a
/// list, and each takes stack.
const NESTED: u16 = 128;

/// The most questions one value is asked. A text read at a depth asks one
/// at each; only types that lead back to themselves in several ways ask
/// more.
const ASKED: u32 = 1 << 16;

/// How deep questions are kept in [`Open`] alone, which takes no memory:
/// few values are read deeper.
const KEPT_OPEN: u16 = 2;

/// What reading one value asked of its unions, codecs and references.
/// They may name each other: one asked again of the same text while it is
/// being asked, or once it refused it, holds it no more than before.
#[derive(Debug, Default)]
pub(crate) struct Asked {
    held: HashSet<Question>,
    /// The questions held, in the order asked.
    order: Vec<Question>,
    count: u32,
    /// Whether the value nests deeper, or asks more, than is read.
    spent: bool,
}

/// A type, how it is asked, and the scalar it is asked of.
type Question = (TypeId, Reads, String);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Reads {
    Text,
    Number,
    Bool,
    Reference,
}

impl Reads {
    /// How a union reads `value`, when it is a scalar.
    fn of(value: &Value) -> Option<Self> {
        match value {
            Value::String(_) => Some(Self::Text),
            Value::Number(_) => Some(Self::Number),
            Value::Bool(_) => Some(Self::Bool),
            _ => None,
        }
    }
}

/// What checking one value against a type came to.
#[derive(Debug)]
pub(crate) enum Decoded {
    /// The value fits as it is.
    Same,
    /// The value decodes to another one: a spelling to the reference,
    /// asset, or codec output it spells.
    Changed(Value),
}

/// What the texts of one value are read under.
#[derive(Clone, Copy)]
pub(crate) struct Texts<'a> {
    pub(crate) types: &'a TypeCatalog,
    pub(crate) names: &'a Names,
    /// Whether a field of this sensitivity is withheld, and so not read.
    pub(crate) conceals: &'a dyn Fn(Sensitivity) -> bool,
    /// Whether a codec decoded the value, so no node bound its objects.
    pub(crate) decoded: bool,
}

/// One reference written inside a text.
#[derive(Debug)]
pub(crate) struct TextMatch<'v> {
    /// The reference type it is read as.
    pub(crate) reference: Sym,
    /// The text holding it, as it reads.
    pub(crate) text: &'v str,
    /// Where its spelling stands in that text.
    pub(crate) range: std::ops::Range<usize>,
}

/// A string type or codec whose pattern does not compile.
pub(crate) struct BadPattern {
    pub(crate) ty: TypeId,
    pub(crate) reason: String,
}

impl Decoder {
    /// Compile every string type's and codec's pattern for whole-string
    /// matching.
    pub(crate) fn new(types: &TypeCatalog) -> (Self, Vec<BadPattern>) {
        let mut decoder = Self::default();
        let mut bad = Vec::new();
        for (id, decl) in types.iter() {
            if let TypeKind::String(string) = &decl.kind {
                for reference in &string.references {
                    match Regex::new(&reference.pattern) {
                        Ok(regex) => decoder
                            .texts
                            .entry(id)
                            .or_default()
                            .push((reference.ty, regex)),
                        Err(error) => bad.push(BadPattern {
                            ty: id,
                            reason: crate::pattern::fault_in(&reference.pattern, &error),
                        }),
                    }
                }
            }
            let pattern = match &decl.kind {
                TypeKind::String(string) => string.pattern.as_ref(),
                TypeKind::Codec(codec) => Some(&codec.pattern),
                _ => None,
            };
            let Some(pattern) = pattern else {
                continue;
            };
            match anchored(pattern) {
                Ok(regex) => {
                    if matches!(&decl.kind, TypeKind::Codec(_)) {
                        decoder.codecs.insert(id, regex);
                    } else {
                        decoder.patterns.insert(id, regex);
                    }
                }
                Err(error) => bad.push(BadPattern {
                    ty: id,
                    reason: crate::pattern::fault_in(pattern, &error),
                }),
            }
        }
        (decoder, bad)
    }

    /// Install the declared reference types, so a field typed by one
    /// decodes through its codec. A declared reference type wins over a
    /// same-named codec: the codec is reached through it.
    pub(crate) fn with_references(
        mut self,
        types: &TypeCatalog,
        names: &Names,
        references: &[ReferenceDecl],
    ) -> Self {
        for reference in references {
            let codec = reference.codec.and_then(|codec| types.lookup(codec));
            let Some(codec) = codec.filter(|id| self.codecs.contains_key(id)) else {
                continue;
            };
            let qualifiers: Vec<&str> = reference
                .qualifiers
                .iter()
                .map(|q| names.resolve(q.name))
                .collect();
            let groups: Vec<Option<&str>> = self
                .codecs
                .get(&codec)
                .map(|regex| regex.capture_names().collect())
                .unwrap_or_default();
            let captures = match types.get(codec).map(|decl| &decl.kind) {
                Some(TypeKind::Codec(decl)) => decl
                    .captures
                    .iter()
                    .map(|capture| CaptureSyntax {
                        group: groups
                            .iter()
                            .position(|group| *group == Some(capture.name.as_str())),
                        qualifier: qualifiers.contains(&capture.name.as_str()),
                        numeric: numeric_builtin(types, &capture.ty).is_some(),
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let syntax = ReferenceSyntax {
                domain: names
                    .resolve(reference.lookup.unwrap_or(reference.target))
                    .to_owned(),
                codec,
                captures,
                contextual: reference.qualification != Qualification::Explicit,
            };
            self.references.insert(reference.name, syntax);
        }
        self
    }

    /// Install the qualified type names the definition's resolved uses
    /// carry, so a field typed by one decodes as its used schema decodes
    /// it.
    pub(crate) fn with_foreign(mut self, def: &Definition) -> Self {
        for decl in &def.uses {
            let Some(resolved) = &decl.resolved else {
                continue;
            };
            for (name, sym) in &resolved.types {
                self.foreign
                    .insert((decl.namespace, *name), (resolved.definition.clone(), *sym));
            }
        }
        self
    }

    /// Install the types each node with cases may bind as, under every
    /// one of them: a value kept in a context slot does not say which it
    /// bound as, and the slot may declare any of them.
    pub(crate) fn with_cases(mut self, def: &Definition) -> Self {
        for (_, node) in def
            .bindings
            .iter()
            .filter(|(_, node)| !node.cases.is_empty())
        {
            let declared = node.ty.map(TypeExpr::Named);
            let selected = node.cases.iter().map(|case| case.ty.clone());
            let bound: Vec<TypeExpr> = declared
                .into_iter()
                .chain(selected)
                .chain(node.otherwise.clone())
                .collect();
            for ty in &bound {
                let others = bound.iter().filter(|other| *other != ty).cloned();
                match self.cased.iter_mut().find(|(held, _)| held == ty) {
                    Some((_, held)) => held.extend(others),
                    None => self.cased.push((ty.clone(), others.collect())),
                }
            }
        }
        self
    }

    /// The other types a value typed `object` may have bound as.
    pub(crate) fn bound_with(&self, object: &TypeExpr) -> &[TypeExpr] {
        let held = self.cased.iter().find(|(held, _)| held == object);
        held.map_or(&[], |(_, others)| others.as_slice())
    }

    /// Whether every type a value typed `object` may have bound as reads
    /// the texts of `field` as `object` does, and withholds none.
    fn read_alike(&self, within: &Texts<'_>, object: Sym, field: &FieldDef) -> bool {
        let mut selected = self.bound_with(&TypeExpr::Named(object)).iter();
        selected.all(|ty| {
            let TypeExpr::Named(name) = ty else {
                return false;
            };
            let id = within.types.lookup(*name);
            let kind = id
                .and_then(|id| within.types.get(id))
                .map(|decl| &decl.kind);
            let Some(TypeKind::Object(selected)) = kind else {
                return false;
            };
            let held = selected.fields.iter().find(|held| held.name == field.name);
            held.is_some_and(|held| {
                held.ty == field.ty && !held.sensitivity.is_some_and(within.conceals)
            })
        })
    }

    /// Decode `value` as `ty`: `Some` with the decoded value (a `ref<T>`
    /// string becomes a reference; everything else is unchanged), or
    /// `None` when the value does not fit, leaving it to the caller's
    /// diagnostic.
    pub(crate) fn decode(
        &self,
        types: &TypeCatalog,
        names: &Names,
        ty: &TypeExpr,
        value: &Value,
        site: Location,
    ) -> Option<Value> {
        let at = At {
            site: &|| site,
            context: None,
            depth: 0,
            asked: None,
            open: None,
        };
        self.decode_at(types, names, ty, value, at)
    }

    /// [`Self::decode`], of a value within the one read at `at`.
    fn decode_at(
        &self,
        types: &TypeCatalog,
        names: &Names,
        ty: &TypeExpr,
        value: &Value,
        at: At<'_>,
    ) -> Option<Value> {
        Some(match self.check(types, names, ty, value, at)? {
            Decoded::Same => value.clone(),
            Decoded::Changed(decoded) => decoded,
        })
    }

    /// Check `value` against `ty` at a bind position, without copying a
    /// value that fits as it is: `Some` says whether the value stands or
    /// what it decodes to, `None` that it does not fit, leaving it to
    /// the caller's diagnostic.
    pub(crate) fn check(
        &self,
        types: &TypeCatalog,
        names: &Names,
        ty: &TypeExpr,
        value: &Value,
        at: At<'_>,
    ) -> Option<Decoded> {
        match ty {
            TypeExpr::Optional(inner) => self.check(types, names, inner, value, at),
            TypeExpr::Nullable(inner) => {
                if *value == Value::Null {
                    Some(Decoded::Same)
                } else {
                    self.check(types, names, inner, value, at)
                }
            }
            TypeExpr::Ref(inner) => match (inner.as_ref(), value) {
                (TypeExpr::Named(target), Value::String(text)) => {
                    let name = QualifiedName(vec![text.clone()]);
                    let domain = names.resolve(*target);
                    let reference = Reference::new(domain, name, text.clone(), (at.site)());
                    Some(Decoded::Changed(Value::Reference(reference)))
                }
                (TypeExpr::Named(target), Value::Reference(reference))
                    if reference.domain == names.resolve(*target) =>
                {
                    Some(Decoded::Same)
                }
                _ => None,
            },
            // Composite values arrive already bound, element by element;
            // checking them again walks the same types.
            TypeExpr::List(inner) => {
                let Value::List(items) = value else {
                    return None;
                };
                let mut changed: Option<Vec<Value>> = None;
                for (position, item) in items.iter().enumerate() {
                    match self.check(types, names, inner, item, at)? {
                        Decoded::Same => {
                            if let Some(decoded) = &mut changed {
                                decoded.push(item.clone());
                            }
                        }
                        Decoded::Changed(element) => changed
                            .get_or_insert_with(|| items[..position].to_vec())
                            .push(element),
                    }
                }
                Some(changed.map_or(Decoded::Same, |items| Decoded::Changed(Value::List(items))))
            }
            TypeExpr::Map(key, inner) | TypeExpr::OrderedMap(key, inner) => {
                let Value::Map(entries) = value else {
                    return None;
                };
                let mut changed: Option<Vec<Entry>> = None;
                for (position, entry) in entries.iter().enumerate() {
                    self.check(types, names, key, &entry.key_value(), at)?;
                    match self.check(types, names, inner, &entry.value, at)? {
                        Decoded::Same => {
                            if let Some(decoded) = &mut changed {
                                decoded.push(entry.clone());
                            }
                        }
                        Decoded::Changed(held) => {
                            let mut decoded = entry.clone();
                            decoded.value = held;
                            changed
                                .get_or_insert_with(|| entries[..position].to_vec())
                                .push(decoded);
                        }
                    }
                }
                Some(changed.map_or(Decoded::Same, |entries| {
                    Decoded::Changed(Value::Map(entries))
                }))
            }
            TypeExpr::Union(members) => members
                .iter()
                .find_map(|member| self.check(types, names, member, value, at)),
            // A surviving instantiation means incomplete checking: fail
            // closed rather than guess the unsubstituted body.
            TypeExpr::Instantiation(_, _) => None,
            // A used schema's type decodes through that schema's own
            // decoder: its patterns, enums, codecs, and unions.
            TypeExpr::Foreign(namespace, name) => {
                let (foreign, sym) = self.foreign.get(&(*namespace, *name))?;
                let runtime = foreign.runtime.get(foreign);
                let at = At {
                    asked: None,
                    open: None,
                    ..at
                };
                runtime.decoder.check(
                    &foreign.types,
                    &foreign.names,
                    &TypeExpr::Named(*sym),
                    value,
                    at,
                )
            }
            TypeExpr::Named(name) => {
                if let Some(syntax) = self.references.get(name) {
                    return self.reference(types, names, syntax, value, at);
                }
                let id = types.lookup(*name)?;
                self.named(types, names, id, value, at)
            }
        }
    }

    /// Whether some string type holds references inside its text.
    pub(crate) fn reads_texts(&self) -> bool {
        !self.texts.is_empty()
    }

    /// Every reference written inside `value`, a value `ty` accepted, in
    /// the order written: the reference type, the byte range of its
    /// spelling in the text it stands in, and that text. An object is
    /// passed over unless `whole` asks for it: the node that spelled one
    /// answers for its own texts.
    pub(crate) fn text_references<'v>(
        &self,
        within: &Texts<'_>,
        ty: &TypeExpr,
        value: &'v Value,
        whole: bool,
        out: &mut Vec<TextMatch<'v>>,
    ) {
        match ty {
            TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) => {
                self.text_references(within, inner, value, whole, out);
            }
            TypeExpr::List(inner) => {
                if let Value::List(items) = value {
                    for item in items {
                        self.text_references(within, inner, item, whole, out);
                    }
                }
            }
            TypeExpr::Map(key, inner) | TypeExpr::OrderedMap(key, inner) => {
                self.entry_references(within, (key, inner), value, whole, out);
            }
            TypeExpr::Union(members) => {
                self.member_references(within, &mut members.iter(), value, whole, out);
            }
            TypeExpr::Named(name) => {
                let Some((id, decl)) = within
                    .types
                    .lookup(*name)
                    .and_then(|id| Some((id, within.types.get(id)?)))
                else {
                    return;
                };
                match (&decl.kind, value) {
                    (TypeKind::String(_), Value::String(text)) => self.written_in(id, text, out),
                    // What a codec decodes to is all written in one text.
                    (TypeKind::Codec(codec), value) => {
                        let decoded = Texts {
                            decoded: true,
                            ..*within
                        };
                        self.text_references(&decoded, &codec.output, value, true, out);
                    }
                    (TypeKind::Map(map), value) => {
                        self.entry_references(within, (&map.key, &map.value), value, whole, out);
                    }
                    (TypeKind::Object(_), Value::Map(entries)) if whole => {
                        self.object_references(within, &mut iter::once(ty), entries, out);
                    }
                    (TypeKind::Union(union), value) => {
                        self.variant_references(within, union, value, whole, out);
                    }
                    _ => {}
                }
            }
            // A used schema's type reaches no text that holds references
            // (`KDLITH-USE006`).
            TypeExpr::Foreign(..) | TypeExpr::Instantiation(..) | TypeExpr::Ref(_) => {}
        }
    }

    /// The references in a value of a declared union.
    fn variant_references<'v>(
        &self,
        within: &Texts<'_>,
        union: &UnionType,
        value: &'v Value,
        whole: bool,
        out: &mut Vec<TextMatch<'v>>,
    ) {
        // A value a node spelled is keyed by its variant's discriminator.
        if let (true, Value::Map(entries)) = (whole, value)
            && let [entry] = entries.as_slice()
            && let Some(variant) = union
                .variants
                .iter()
                .find(|v| within.names.resolve(v.discriminator) == entry.key)
        {
            // The discriminator says which type the object bound as.
            match (&entry.value, self.object(within, &variant.ty)) {
                (Value::Map(entries), Some((_, object))) => {
                    self.field_references(within, &[(None, object)], entries, out);
                }
                (value, _) => self.text_references(within, &variant.ty, value, whole, out),
            }
            return;
        }
        let text = match value {
            Value::String(text) => text.as_str(),
            _ => "",
        };
        let prefixed = union.variants.iter().find(|variant| {
            let prefix = variant.prefix.as_deref();
            prefix.is_some_and(|prefix| text.starts_with(prefix))
        });
        match prefixed {
            Some(variant) => self.text_references(within, &variant.ty, value, whole, out),
            None => {
                let bare = union.variants.iter().filter(|v| v.prefix.is_none());
                self.member_references(within, &mut bare.map(|v| &v.ty), value, whole, out);
            }
        }
    }

    /// The references in a value one of `members` accepted: the first
    /// that accepts it, as no union of texts that hold references has a
    /// member that decodes one text to another (`KDLITH-DLC005`).
    fn member_references<'v>(
        &self,
        within: &Texts<'_>,
        members: &mut dyn Iterator<Item = &TypeExpr>,
        value: &'v Value,
        whole: bool,
        out: &mut Vec<TextMatch<'v>>,
    ) {
        let (types, names) = (within.types, within.names);
        if let Value::Map(entries) = value {
            if whole {
                self.object_references(within, members, entries, out);
            }
            return;
        }
        let at = At {
            site: &nowhere,
            context: None,
            depth: 0,
            asked: None,
            open: None,
        };
        let mut members = members;
        let accepts = |member: &&TypeExpr| self.check(types, names, member, value, at).is_some();
        let member = Iterator::find(&mut members, accepts);
        if let Some(member) = member {
            self.text_references(within, member, value, whole, out);
        }
    }

    /// The references in an object one of `members` holds. It does not
    /// say which, so a field any of them withholds is not read.
    fn object_references<'v>(
        &self,
        within: &Texts<'_>,
        members: &mut dyn Iterator<Item = &TypeExpr>,
        entries: &'v [Entry],
        out: &mut Vec<TextMatch<'v>>,
    ) {
        let objects: Vec<_> = members
            .filter_map(|member| self.object(within, member))
            .map(|(name, object)| ((!within.decoded).then_some(name), object))
            .collect();
        self.field_references(within, &objects, entries, out);
    }

    /// The object type `ty` names, through an optional wrapper.
    fn object<'t>(&self, within: &Texts<'t>, ty: &TypeExpr) -> Option<(Sym, &'t ObjectType)> {
        match ty {
            TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) => self.object(within, inner),
            TypeExpr::Named(name) => {
                let id = within.types.lookup(*name)?;
                match &within.types.get(id)?.kind {
                    TypeKind::Object(object) => Some((*name, object)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The references in the fields of an object one of `objects` types,
    /// each named where the value may have bound as another type.
    fn field_references<'v>(
        &self,
        within: &Texts<'_>,
        objects: &[(Option<Sym>, &ObjectType)],
        entries: &'v [Entry],
        out: &mut Vec<TextMatch<'v>>,
    ) {
        for entry in entries {
            let mut fields = Vec::new();
            for (name, object) in objects {
                let mut held = object.fields.iter();
                let field = held.find(|field| within.names.resolve(field.name) == entry.key);
                fields.extend(field.map(|field| (*name, field)));
            }
            let read = fields.iter().all(|(object, field)| {
                !field.sensitivity.is_some_and(within.conceals)
                    && object.is_none_or(|object| self.read_alike(within, object, field))
            });
            if let (true, Some((_, field))) = (read, fields.first()) {
                self.text_references(within, &field.ty, &entry.value, true, out);
            }
        }
    }

    /// The references in a map's keys and values.
    fn entry_references<'v>(
        &self,
        within: &Texts<'_>,
        (key, inner): (&TypeExpr, &TypeExpr),
        value: &'v Value,
        whole: bool,
        out: &mut Vec<TextMatch<'v>>,
    ) {
        let Value::Map(entries) = value else {
            return;
        };
        for entry in entries {
            self.key_references(within, key, &entry.key, out);
            self.text_references(within, inner, &entry.value, whole, out);
        }
    }

    /// The references in one map key, a text `ty` accepted.
    pub(crate) fn key_references<'v>(
        &self,
        within: &Texts<'_>,
        ty: &TypeExpr,
        key: &'v str,
        out: &mut Vec<TextMatch<'v>>,
    ) {
        let written = Value::String(key.to_owned());
        let mut found = Vec::new();
        self.text_references(within, ty, &written, false, &mut found);
        out.extend(found.into_iter().map(|held| TextMatch {
            reference: held.reference,
            text: key,
            range: held.range,
        }));
    }

    /// The references a text of the string type `id` holds.
    fn written_in<'v>(&self, id: TypeId, text: &'v str, out: &mut Vec<TextMatch<'v>>) {
        let first = out.len();
        for (reference, regex) in self.texts.get(&id).into_iter().flatten() {
            for captures in regex.captures_iter(text) {
                // A match whose group took no part is none of a
                // reference: how a pattern passes over what looks like one.
                let Some(found) = captures.get(usize::from(captures.len() > 1)) else {
                    continue;
                };
                if !found.is_empty() {
                    out.push(TextMatch {
                        reference: *reference,
                        text,
                        range: found.range(),
                    });
                }
            }
        }
        out[first..].sort_by_key(|found| (found.range.start, found.range.end));
    }

    /// Ask `ask` of `value`, once: a type being asked of it, or that
    /// refused it, is not asked again.
    fn asking<T>(
        &self,
        (id, reads): (TypeId, Reads),
        value: &Value,
        at: At<'_>,
        ask: impl FnOnce(At<'_>) -> Option<T>,
    ) -> Option<T> {
        let own = RefCell::default();
        let asked: &RefCell<Asked> = at.asked.unwrap_or(&own);
        let mut open = at.open;
        while let Some(question) = open {
            if (question.id, question.reads) == (id, reads) && question.value == value {
                return None;
            }
            open = question.outer;
        }
        let first = {
            let mut asked = asked.borrow_mut();
            asked.count += 1;
            asked.spent |= at.depth == NESTED || asked.count > ASKED;
            if asked.spent {
                return None;
            }
            let first = asked.order.len();
            if at.depth >= KEPT_OPEN {
                let text = match value {
                    Value::String(text) | Value::Number(text) => text.clone(),
                    value => String::from(if *value == Value::Bool(true) { "1" } else { "" }),
                };
                let question = (id, reads, text);
                if !asked.held.insert(question.clone()) {
                    return None;
                }
                asked.order.push(question);
            }
            first
        };
        let open = Open {
            id,
            reads,
            value,
            outer: at.open,
        };
        let found = ask(At {
            depth: at.depth + 1,
            asked: Some(asked),
            open: if at.depth < KEPT_OPEN {
                Some(&open)
            } else {
                at.open
            },
            ..at
        });
        let mut asked = asked.borrow_mut();
        if asked.spent {
            return None;
        }
        // One refused while this was being asked may hold it after all.
        if found.is_some() {
            let Asked { held, order, .. } = &mut *asked;
            for question in order.drain(first..) {
                held.remove(&question);
            }
        }
        found
    }

    fn named(
        &self,
        types: &TypeCatalog,
        names: &Names,
        id: TypeId,
        value: &Value,
        at: At<'_>,
    ) -> Option<Decoded> {
        let decl = types.get(id)?;
        match (&decl.kind, value) {
            (TypeKind::Builtin(builtin), value) => {
                builtin_accepts(*builtin, value).then_some(Decoded::Same)
            }
            // A prose value reads folded, and is checked as it reads.
            (TypeKind::String(string), Value::String(text))
                if string.layout == Some(crate::types::TextLayout::Prose) =>
            {
                let folded = crate::types::fold_prose(text);
                if !self.string(id, string, &folded) {
                    return None;
                }
                Some(if folded == **text {
                    Decoded::Same
                } else {
                    Decoded::Changed(Value::String(folded))
                })
            }
            (TypeKind::String(string), Value::String(text)) => {
                self.string(id, string, text).then_some(Decoded::Same)
            }
            (TypeKind::Enum(enumeration), Value::String(text)) => enumeration
                .members
                .iter()
                .any(|member| member.name == *text)
                .then_some(Decoded::Same),
            // A prefix selects its variant with no fallback on failure; a
            // scalar no prefix selects binds as the first un-prefixed
            // variant, in declaration order, whose type accepts it.
            (TypeKind::Union(union), Value::String(_) | Value::Number(_) | Value::Bool(_)) => self
                .asking((id, Reads::of(value)?), value, at, |at| {
                    if let Value::String(text) = value
                        && let Some(variant) = union.variants.iter().find(|variant| {
                            variant
                                .prefix
                                .as_deref()
                                .is_some_and(|prefix| text.starts_with(prefix))
                        })
                    {
                        return self.check(types, names, &variant.ty, value, at);
                    }
                    union
                        .variants
                        .iter()
                        .filter(|variant| variant.prefix.is_none())
                        .find_map(|variant| self.check(types, names, &variant.ty, value, at))
                }),
            // A codec decodes a matching string in the stream; the
            // decoded value carries the output type.
            (TypeKind::Codec(codec), Value::String(text)) => self
                .asking((id, Reads::Text), value, at, |at| {
                    self.codec(types, names, (id, codec), text, at)
                })
                .map(Decoded::Changed),
            // An asset's spelling binds as written; the reading resolves
            // it in the source of the document that wrote it.
            (TypeKind::Asset(_), Value::String(text)) => Some(Decoded::Changed(Value::Asset(
                Asset::written(names.resolve(decl.name), text.clone(), (at.site)()),
            ))),
            (TypeKind::Asset(_), Value::Asset(_)) => Some(Decoded::Same),
            // Only a raw binding fills raw-kdl, with the slice it took.
            (TypeKind::RawKdl, Value::Raw(_)) => Some(Decoded::Same),
            // Object, union, and map values are bound from node structure,
            // which the binding already checked field by field.
            (TypeKind::Object(_) | TypeKind::Union(_) | TypeKind::Map(_), Value::Map(_)) => {
                Some(Decoded::Same)
            }
            _ => None,
        }
    }

    /// Whether `value`, bound as some type, is one of `ty` as it stands:
    /// what a codec wrote is judged by what it writes, and nothing is
    /// decoded.
    pub(crate) fn stands(
        &self,
        types: &TypeCatalog,
        names: &Names,
        ty: &TypeExpr,
        value: &Value,
    ) -> bool {
        self.judge(types, names, ty, value, &mut Judged::default())
    }

    /// [`Self::stands`], of a value within the one now judged.
    fn judge_within(
        &self,
        types: &TypeCatalog,
        names: &Names,
        ty: &TypeExpr,
        value: &Value,
        judged: &mut Judged,
    ) -> bool {
        let (seen, cut) = (std::mem::take(&mut judged.seen), judged.cut);
        let stands = self.judge(types, names, ty, value, judged);
        (judged.seen, judged.cut) = (seen, cut);
        stands
    }

    fn judge(
        &self,
        types: &TypeCatalog,
        names: &Names,
        ty: &TypeExpr,
        value: &Value,
        judged: &mut Judged,
    ) -> bool {
        let id = match ty {
            TypeExpr::Optional(inner) => return self.judge(types, names, inner, value, judged),
            TypeExpr::Nullable(inner) => {
                return *value == Value::Null || self.judge(types, names, inner, value, judged);
            }
            TypeExpr::Ref(inner) => {
                return matches!((inner.as_ref(), value),
                    (TypeExpr::Named(target), Value::Reference(reference))
                        if reference.domain == names.resolve(*target));
            }
            TypeExpr::List(inner) => {
                return matches!(value, Value::List(items)
                    if items.iter().all(|item| self.judge_within(types, names, inner, item, judged)));
            }
            TypeExpr::Map(key, inner) | TypeExpr::OrderedMap(key, inner) => {
                return matches!(value, Value::Map(entries) if entries.iter().all(|entry| {
                    self.judge_within(types, names, key, &entry.key_value(), judged) && self.judge_within(types, names, inner, &entry.value, judged)
                }));
            }
            TypeExpr::Union(members) => {
                let mut members = members.iter();
                return members.any(|member| self.judge(types, names, member, value, judged));
            }
            TypeExpr::Instantiation(..) => return true,
            TypeExpr::Foreign(namespace, name) => {
                let Some((foreign, sym)) = self.foreign.get(&(*namespace, *name)) else {
                    return true;
                };
                let (types, names) = (&foreign.types, &foreign.names);
                let decoder = &foreign.runtime.get(foreign).decoder;
                return decoder.stands(types, names, &TypeExpr::Named(*sym), value);
            }
            TypeExpr::Named(name) => {
                if let Some(syntax) = self.references.get(name) {
                    return matches!(value, Value::Reference(reference)
                        if reference.domain == syntax.domain);
                }
                types.lookup(*name)
            }
        };
        let Some((id, decl)) = id.and_then(|id| Some((id, types.get(id)?))) else {
            return true;
        };
        // Each type of a union within a union's may ask for the same again.
        let asked = (id, std::ptr::from_ref(value).addr());
        let kept = matches!(value, Value::Map(_));
        if let Some(stands) = judged.maps.get(&asked).filter(|_| kept) {
            return *stands;
        }
        if judged.seen.contains(&id) {
            judged.cut = true;
            return false;
        }
        judged.seen.push(id);
        let cut = std::mem::take(&mut judged.cut);
        let stands = self.judge_declared(types, names, (id, decl), value, judged);
        // A type found not to hold the value while another is still being
        // asked may hold it as that one.
        if kept && (stands || !judged.cut) {
            judged.maps.insert(asked, stands);
        }
        judged.cut |= cut;
        stands
    }

    fn judge_declared(
        &self,
        types: &TypeCatalog,
        names: &Names,
        (id, decl): (TypeId, &TypeDecl),
        value: &Value,
        judged: &mut Judged,
    ) -> bool {
        match (&decl.kind, value) {
            (TypeKind::Object(object), Value::Map(entries)) => {
                let named = |name: Sym| {
                    let name = names.resolve(name);
                    entries.iter().find(|entry| entry.key == name)
                };
                let held = object
                    .fields
                    .iter()
                    .filter(|f| named(f.name).is_some())
                    .count();
                held == entries.len()
                    && object.fields.iter().all(|field| match named(field.name) {
                        Some(entry) => {
                            self.judge_within(types, names, &field.ty, &entry.value, judged)
                        }
                        None => matches!(field.ty, TypeExpr::Optional(_)),
                    })
            }
            (TypeKind::Map(map), Value::Map(entries)) => entries.iter().all(|entry| {
                self.judge_within(types, names, &map.key, &entry.key_value(), judged)
                    && self.judge_within(types, names, &map.value, &entry.value, judged)
            }),
            (TypeKind::Codec(codec), value) => {
                breach(types, names, codec, value).is_none()
                    && self.judge(types, names, &codec.output, value, judged)
            }
            (TypeKind::Union(union), value) => {
                let kind = |ty: &TypeExpr| match ty {
                    TypeExpr::Named(name) => {
                        let decl = types.lookup(*name).and_then(|id| types.get(id));
                        decl.map(|decl| &decl.kind)
                    }
                    _ => None,
                };
                let object = |ty: &TypeExpr| matches!(kind(ty), Some(TypeKind::Object(_)));
                // A text's prefix selects its variant, save where a codec
                // wrote the text.
                let prefixed = |v: &&Variant| {
                    let prefix = v.prefix.as_deref();
                    matches!((prefix, value), (Some(prefix), Value::String(text))
                        if text.starts_with(prefix))
                };
                let selected = union.variants.iter().find(prefixed);
                let passed = |v: &Variant| {
                    matches!(value, Value::String(_))
                        && selected
                            .map_or(v.prefix.is_some(), |selected| !std::ptr::eq(selected, v))
                        && self.as_written(types, &v.ty, 0)
                };
                // An object stands under its variant's name.
                let labelled = match value {
                    Value::Map(entries)
                        if entries.len() == 1
                            && matches!(entries[0].value, Value::Map(_) | Value::List(_)) =>
                    {
                        union
                            .variants
                            .iter()
                            .find(|v| names.resolve(v.discriminator) == entries[0].key)
                            .is_some_and(|v| {
                                self.judge_within(types, names, &v.ty, &entries[0].value, judged)
                            })
                    }
                    _ => false,
                };
                labelled
                    || (union
                        .variants
                        .iter()
                        .filter(|v| !object(&v.ty) && !passed(v)))
                    .any(|v| self.judge(types, names, &v.ty, value, judged))
            }
            (
                TypeKind::Builtin(_)
                | TypeKind::String(_)
                | TypeKind::Enum(_)
                | TypeKind::Asset(_)
                | TypeKind::RawKdl,
                Value::Null
                | Value::Bool(_)
                | Value::Number(_)
                | Value::String(_)
                | Value::Asset(_)
                | Value::Raw(_),
            ) => {
                let site = &nowhere;
                let at = At {
                    site,
                    context: None,
                    depth: 0,
                    asked: None,
                    open: None,
                };
                let asset = matches!(decl.kind, TypeKind::Asset(_));
                !(asset && matches!(value, Value::String(_)))
                    && self.named(types, names, id, value, at).is_some()
            }
            _ => false,
        }
    }

    /// Whether a value of `ty` is the scalar the document wrote: no codec,
    /// reference or asset made it.
    fn as_written(&self, types: &TypeCatalog, ty: &TypeExpr, depth: u8) -> bool {
        /// The deepest a union is followed into its variants.
        const FOLLOWED: u8 = 4;
        let written = |ty: &TypeExpr| self.as_written(types, ty, depth + 1);
        match present(ty) {
            _ if depth > FOLLOWED => false,
            TypeExpr::Union(members) => members.iter().all(written),
            TypeExpr::Named(name) if !self.references.contains_key(name) => {
                match types.lookup(*name).and_then(|id| types.get(id)) {
                    Some(decl) => match &decl.kind {
                        TypeKind::Union(union) => union.variants.iter().all(|v| written(&v.ty)),
                        kind => !matches!(kind, TypeKind::Codec(_) | TypeKind::Asset(_)),
                    },
                    None => false,
                }
            }
            TypeExpr::Foreign(namespace, name) => {
                let foreign = self.foreign.get(&(*namespace, *name));
                foreign.is_some_and(|(foreign, sym)| {
                    let decoder = &foreign.runtime.get(foreign).decoder;
                    decoder.as_written(&foreign.types, &TypeExpr::Named(*sym), depth + 1)
                })
            }
            _ => false,
        }
    }

    /// Decode a reference's spelling through its codec: qualifier-named
    /// captures become qualifiers, the rest the name's segments in
    /// capture order; a spelling yielding no segment is no reference.
    fn reference(
        &self,
        types: &TypeCatalog,
        names: &Names,
        syntax: &ReferenceSyntax,
        value: &Value,
        at: At<'_>,
    ) -> Option<Decoded> {
        let text = match value {
            Value::String(text) => text,
            Value::Reference(reference) if reference.domain == syntax.domain => {
                return Some(Decoded::Same);
            }
            _ => return None,
        };
        self.asking((syntax.codec, Reads::Reference), value, at, |at| {
            self.spelled(types, names, syntax, text, at)
        })
        .map(Decoded::Changed)
    }

    /// The reference `text` spells in `syntax`.
    fn spelled(
        &self,
        types: &TypeCatalog,
        names: &Names,
        syntax: &ReferenceSyntax,
        text: &str,
        at: At<'_>,
    ) -> Option<Value> {
        let TypeKind::Codec(codec) = &types.get(syntax.codec)?.kind else {
            return None;
        };
        let captures = self.codecs.get(&syntax.codec)?.captures(text)?;
        let mut segments = Vec::new();
        let mut qualifiers = Vec::new();
        for (capture, how) in codec.captures.iter().zip(&syntax.captures) {
            let Some(found) = how.group.and_then(|group| captures.get(group)) else {
                continue;
            };
            // A capture's text decodes as its declared type: a numeric
            // capture carries its text as the number it spells.
            let raw = found.as_str().to_owned();
            let typed = if how.numeric {
                Value::Number(raw)
            } else {
                Value::String(raw)
            };
            self.check(types, names, &capture.ty, &typed, at)?;
            let (Value::Number(raw) | Value::String(raw)) = typed else {
                return None;
            };
            if how.qualifier {
                qualifiers.push((capture.name.clone(), raw));
            } else {
                segments.push(raw);
            }
        }
        if segments.is_empty() {
            return None;
        }
        let mut reference = Reference::new(
            syntax.domain.clone(),
            QualifiedName(segments),
            text.to_owned(),
            (at.site)(),
        );
        reference.qualifiers = qualifiers;
        if syntax.contextual {
            reference.context = at.context.map(Box::from);
        }
        Some(Value::Reference(reference))
    }

    /// Decode a string through a codec: the whole-string match, each
    /// named capture decoded as its declared type, and the result
    /// carrying the codec's output type.
    fn codec(
        &self,
        types: &TypeCatalog,
        names: &Names,
        (id, codec): (TypeId, &CodecDecl),
        text: &str,
        at: At<'_>,
    ) -> Option<Value> {
        let made = self.codec_reads(types, names, (id, codec), text, at)?;
        breach(types, names, codec, &made).is_none().then_some(made)
    }

    /// What a codec reads a text as, whether or not its output object's
    /// constraints admit it.
    fn codec_reads(
        &self,
        types: &TypeCatalog,
        names: &Names,
        (id, codec): (TypeId, &CodecDecl),
        text: &str,
        at: At<'_>,
    ) -> Option<Value> {
        let at = At {
            context: None,
            ..at
        };
        let regex = self.codecs.get(&id)?;
        let captures = regex.captures(text)?;
        let mut entries = Vec::with_capacity(codec.captures.len());
        for capture in &codec.captures {
            let raw = captures.name(&capture.name);
            // An optional capture whose group took no part is absent.
            let ty = match &capture.ty {
                TypeExpr::Optional(_) if raw.is_none() => continue,
                ty => present(ty),
            };
            let raw = raw
                .map(|found| found.as_str().to_owned())
                .unwrap_or_default();
            // A capture's text decodes as its declared type: a numeric
            // capture carries its text as the number it spells.
            let value = match numeric_builtin(types, ty) {
                Some(_) => Value::Number(raw),
                None => Value::String(raw),
            };
            let decoded = self.decode_at(types, names, ty, &value, at)?;
            entries.push(Entry::new(capture.name.clone(), decoded));
        }
        let decoded = Value::Map(entries);
        // The object may ask more of a field than its capture does.
        let make = |value: &Value| {
            let made = self.decode_at(types, names, &codec.output, value, at);
            made.filter(|value| self.stands(types, names, &codec.output, value))
        };
        let made = make(&decoded);
        if made.is_some() {
            return made;
        }
        // A single capture may decode straight into a scalar output.
        if codec.captures.len() == 1
            && let Value::Map(mut pair) = decoded
            && let Some(entry) = pair.pop()
        {
            return make(&entry.value);
        }
        None
    }

    /// The first part of `text` a codec captures that is not of the type its
    /// capture has, told as a note.
    fn capture_off_type(
        &self,
        def: &Definition,
        (id, codec): (TypeId, &CodecDecl),
        text: &str,
    ) -> Option<String> {
        let captures = self.codecs.get(&id)?.captures(text)?;
        codec.captures.iter().find_map(|capture| {
            let part = captures.name(&capture.name)?.as_str();
            let ty = present(&capture.ty);
            // A capture may be typed by the codec itself.
            if part == text {
                return None;
            }
            let value = match numeric_builtin(&def.types, ty) {
                Some(_) => Value::Number(part.to_owned()),
                None => Value::String(part.to_owned()),
            };
            if fits(def, ty, &value) {
                return None;
            }
            let named = || format!("is no {}", summary::expr(&def.names, ty));
            // A codec's own reason is of a part of the part, and one that
            // reads itself has as many of those as the text is long.
            let why = if is_codec(&def.types, ty) {
                named()
            } else {
                match mismatch(def, ty, &value) {
                    Mismatch::Member { ty } => {
                        let members = members_of(def, ty.as_str());
                        match members.filter(|members| members.len() <= LISTED_VARIANTS) {
                            Some(members) => {
                                format!("is no member of {ty}: {}", members.join(", "))
                            }
                            None => format!("is no member of {ty}"),
                        }
                    }
                    Mismatch::Format { reason }
                    | Mismatch::TypeExpression { reason }
                    | Mismatch::Told { message: reason } => {
                        format!("{}: {reason}", named())
                    }
                    _ => named(),
                }
            };
            let shown = if part.chars().count() <= QUOTED_PATTERN {
                format!("{part:?}")
            } else {
                "a longer text".to_owned()
            };
            Some(format!("its part {} is {shown}, which {why}", capture.name))
        })
    }

    fn string(&self, id: TypeId, string: &StringType, text: &str) -> bool {
        if let Some(rule) = &string.format
            && !rule.matches(text)
        {
            return false;
        }
        if string.pattern.is_some() && !self.patterns.get(&id).is_some_and(|re| re.is_match(text)) {
            return false;
        }
        if string.min_length.is_some() || string.max_length.is_some() {
            let count = text.chars().count() as u64;
            if string.min_length.is_some_and(|min| count < min)
                || string.max_length.is_some_and(|max| count > max)
            {
                return false;
            }
        }
        match &string.validator {
            None => true,
            // The only validator the engine implements; any other one
            // fails closed rather than passing unchecked.
            Some(validator) if validator.name == TYPE_EXPRESSION_VALIDATOR => {
                type_expr::parse(text, &mut Names::default()).is_ok()
            }
            Some(_) => false,
        }
    }
}

/// Why a value did not decode, as precisely as one diagnostic code can
/// say it. Every reading path classifies a failed value the same way,
/// so one rejected construct gets one code.
pub(crate) enum Mismatch {
    /// The value is not of the type.
    Value,
    /// A string naming no member of the enum type `ty`.
    Member { ty: String },
    /// A string the type-expression validator rejects.
    TypeExpression { reason: String },
    /// A string a format, a pattern or a length rejects, with the rule it
    /// breaks. The value is still not of the type: the code is the one
    /// every format uses, and the rule is its note.
    Format { reason: String },
    /// A string a format, a pattern or a length rejects, in the words of the
    /// rule's author.
    Told { message: String },
}

/// Classify a value that failed to decode as `ty`.
pub(crate) fn mismatch(def: &Definition, ty: &TypeExpr, value: &Value) -> Mismatch {
    let (types, names) = (&def.types, &def.names);
    let mut ty = ty;
    while let TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) = ty {
        ty = inner;
    }
    // A used schema's type is classified as that schema classifies it,
    // and named as this one writes it.
    if let TypeExpr::Foreign(namespace, name) = ty {
        let Some((foreign, id)) = def.foreign_type(*namespace, *name) else {
            return Mismatch::Value;
        };
        let Some(decl) = foreign.types.get(id) else {
            return Mismatch::Value;
        };
        return match mismatch(foreign, &TypeExpr::Named(decl.name), value) {
            Mismatch::Member { .. } => Mismatch::Member {
                ty: ty.render(names),
            },
            other => other,
        };
    }
    let (TypeExpr::Named(name), Value::String(text)) = (ty, value) else {
        return Mismatch::Value;
    };
    let Some(decl) = types.lookup(*name).and_then(|id| types.get(id)) else {
        // A reference is spelled as its codec reads it.
        return match reference_codec(def, *name) {
            Some(codec) => mismatch(def, &TypeExpr::Named(codec), value),
            None => Mismatch::Value,
        };
    };
    match &decl.kind {
        TypeKind::Enum(_) => {
            let ty = names.resolve(*name);
            Mismatch::Member { ty: ty.to_owned() }
        }
        TypeKind::String(string) => {
            let parsed = string
                .validator
                .as_ref()
                .is_some_and(|v| v.name == TYPE_EXPRESSION_VALIDATOR);
            if parsed
                && let Err(ExprError::Syntax(reason)) =
                    type_expr::parse(text, &mut Names::default())
            {
                return Mismatch::TypeExpression { reason };
            }
            broken(names.resolve(*name), string, text)
        }
        TypeKind::Codec(codec) => unmatched(
            "the codec's match",
            names.resolve(*name),
            &codec.pattern,
            text,
        )
        .or_else(|| {
            let decoder = &def.runtime.get(def).decoder;
            let id = types.lookup(*name)?;
            let at = At {
                site: &nowhere,
                context: None,
                depth: 0,
                asked: None,
                open: None,
            };
            match decoder.codec_reads(types, names, (id, codec), text, at) {
                Some(made) => breach(types, names, codec, &made),
                None => decoder.capture_off_type(def, (id, codec), text),
            }
        })
        .map_or(Mismatch::Value, |reason| Mismatch::Format { reason }),
        TypeKind::Union(union) => unread(def, union, value, text)
            .map_or(Mismatch::Value, |reason| Mismatch::Format { reason }),
        _ => Mismatch::Value,
    }
}

/// The rule of the string type `ty` that refuses `text`, the first in the
/// order its value is judged by, in the words of its author where it has
/// any.
fn broken(ty: &str, string: &StringType, text: &str) -> Mismatch {
    let format = || {
        Some((
            string.format.as_ref()?.violation(text)?,
            &string.format_message,
        ))
    };
    let pattern = || {
        let reason = unmatched("the pattern", ty, string.pattern.as_ref()?, text)?;
        Some((reason, &string.pattern_message))
    };
    let count = text.chars().count() as u64;
    let short = || {
        let min = string.min_length.filter(|min| count < *min)?;
        let reason = format!("it holds fewer than {min} characters");
        Some((reason, &string.min_length_message))
    };
    let long = || {
        let max = string.max_length.filter(|max| count > *max)?;
        let reason = format!("it holds {count} characters; {max} is the most");
        Some((reason, &string.max_length_message))
    };
    match format().or_else(pattern).or_else(short).or_else(long) {
        None => Mismatch::Value,
        Some((_, Some(message))) => Mismatch::Told {
            message: refusing(message, Some(text)),
        },
        Some((reason, None)) => Mismatch::Format { reason },
    }
}

/// The most variants a note lists.
const LISTED_VARIANTS: usize = 12;

/// Why no variant of a union reads `text`: what the variant its prefix
/// selects says of it, else the variants, with their prefixes.
fn unread(def: &Definition, union: &UnionType, value: &Value, text: &str) -> Option<String> {
    let names = &def.names;
    let starts = |variant: &&Variant| {
        let prefix = variant.prefix.as_deref();
        prefix.is_some_and(|prefix| text.starts_with(prefix))
    };
    if let Some(variant) = union.variants.iter().find(starts) {
        // A union may name itself, so one within a union is not asked.
        if matches!(present(&variant.ty), TypeExpr::Named(name) if types_union(def, *name)) {
            return None;
        }
        let reason = match mismatch(def, &variant.ty, value) {
            Mismatch::Format { reason }
            | Mismatch::TypeExpression { reason }
            | Mismatch::Told { message: reason } => reason,
            Mismatch::Member { ty } => format!("it is no member of {ty}"),
            Mismatch::Value => return None,
        };
        let name = names.resolve(variant.discriminator);
        return Some(format!("its prefix makes it the variant {name}: {reason}"));
    }
    let prefixed = union.variants.iter().any(|held| held.prefix.is_some());
    if !prefixed || union.variants.len() > LISTED_VARIANTS {
        return None;
    }
    let shown = union.variants.iter().map(|variant| {
        let name = names.resolve(variant.discriminator);
        match &variant.prefix {
            Some(prefix) => format!("{name}, which starts with {prefix:?}"),
            None => format!("{name}, a {}", summary::expr(names, &variant.ty)),
        }
    });
    let shown: Vec<String> = shown.collect();
    Some(format!("its variants are {}", shown.join("; ")))
}

/// The members of the enum `name`.
fn members_of<'d>(def: &'d Definition, name: &str) -> Option<Vec<&'d str>> {
    let decl = def.types.get(def.types.lookup(def.names.get(name)?)?)?;
    let TypeKind::Enum(held) = &decl.kind else {
        return None;
    };
    Some(
        held.members
            .iter()
            .map(|member| member.name.as_str())
            .collect(),
    )
}

/// Whether `name` is a union, which could name the one that names it.
fn types_union(def: &Definition, name: Sym) -> bool {
    let decl = (def.types.lookup(name)).and_then(|id| def.types.get(id));
    decl.is_some_and(|decl| matches!(decl.kind, TypeKind::Union(_)))
}

/// The first constraint of a codec's output object that what the codec
/// read breaks, told as a note. One that only warns breaks nothing: a
/// text either is of the type or is not.
fn breach(types: &TypeCatalog, names: &Names, codec: &CodecDecl, made: &Value) -> Option<String> {
    let (TypeExpr::Named(output), Value::Map(entries)) = (present(&codec.output), made) else {
        return None;
    };
    let decl = types.get(types.lookup(*output)?)?;
    let TypeKind::Object(object) = &decl.kind else {
        return None;
    };
    let held = |field: Sym| {
        let name = names.resolve(field);
        let mut entries = entries.iter();
        entries
            .find(|entry| entry.key == name)
            .map(|entry| &entry.value)
    };
    let broken = object.constraints.iter().find(|constraint| {
        constraint.severity().1 == Severity::Error && !kept(constraint, &held)
    })?;
    if let Some(message) = broken.message() {
        return Some(message::filled(message, |slot| {
            let Some(value) = names.get(slot.field).and_then(held) else {
                return message::absent(slot.field);
            };
            // Of the field the rule judges, what it refuses is told.
            let of = |field: &Sym| names.resolve(*field) == slot.field;
            let refused = |judged: &dyn Fn(&Value) -> Option<String>| match value {
                Value::List(items) => items.iter().find_map(judged),
                value => judged(value),
            };
            let part = match broken.severity().0 {
                Constraint::TextLength {
                    field,
                    min,
                    max,
                    unit,
                } if of(field) => refused(&|value| {
                    let Value::String(text) = value else {
                        return None;
                    };
                    let count = unit.count(text);
                    let kept =
                        min.is_none_or(|min| count >= min) && max.is_none_or(|max| count <= max);
                    let told = || match slot.count {
                        true => count.to_string(),
                        false => message::told(slot.field, value),
                    };
                    (!kept).then(told)
                }),
                Constraint::Excludes { field, pattern } if of(field) && !slot.count => {
                    refused(&|value| match value {
                        Value::String(text) => {
                            let part = Value::String(pattern.found(text)?.to_owned());
                            Some(message::told(slot.field, &part))
                        }
                        _ => None,
                    })
                }
                Constraint::Matches { field, pattern } if of(field) && !slot.count => {
                    refused(&|value| match value {
                        Value::String(text) if !pattern.covers(text) => {
                            Some(message::told(slot.field, value))
                        }
                        _ => None,
                    })
                }
                Constraint::Bound { field, range } if of(field) && !slot.count => {
                    refused(&|value| match value {
                        Value::Number(text) if !range.holds(text) => Some(text.clone()),
                        _ => None,
                    })
                }
                _ => None,
            };
            part.unwrap_or_else(|| match value {
                Value::List(items) if slot.count => items.len().to_string(),
                value => message::told(slot.field, value),
            })
        }));
    }
    Some(format!(
        "what the codec reads breaks {} of {}",
        summary::constraint(names, broken),
        names.resolve(*output)
    ))
}

/// Whether what a field holds, each element where it is a list, keeps a
/// rule; a field that holds nothing does.
fn every(held: Option<&Value>, keeps: &dyn Fn(&Value) -> bool) -> bool {
    match held {
        Some(Value::List(items)) => items.iter().all(|item| every(Some(item), keeps)),
        Some(value) => keeps(value),
        None => true,
    }
}

/// Whether the values `held` answers keep a constraint, as the binder
/// judges a node's.
pub(crate) fn kept<'v>(constraint: &Constraint, held: &dyn Fn(Sym) -> Option<&'v Value>) -> bool {
    let count = |fields: &[Sym]| {
        let fields = fields.iter();
        fields.filter(|field| held(**field).is_some()).count()
    };
    match constraint {
        Constraint::AllOrNone(fields) => [0, fields.len()].contains(&count(fields)),
        Constraint::Requires { field, required } => {
            held(*field).is_none() || held(*required).is_some()
        }
        Constraint::AtMostOne(fields) => count(fields) <= 1,
        Constraint::ExactlyOneField(fields) => count(fields) == 1,
        Constraint::AtLeastOneField(fields) => count(fields) > 0,
        Constraint::Bound { field, range } => every(held(*field), &|value| match value {
            Value::Number(text) => range.holds(text),
            _ => true,
        }),
        Constraint::TextLength {
            field,
            min,
            max,
            unit,
        } => every(held(*field), &|value| match value {
            Value::String(text) => {
                let count = unit.count(text);
                min.is_none_or(|min| count >= min) && max.is_none_or(|max| count <= max)
            }
            _ => true,
        }),
        Constraint::Matches { field, pattern } => every(held(*field), &|value| match value {
            Value::String(text) => pattern.covers(text),
            _ => true,
        }),
        Constraint::Excludes { field, pattern } => every(held(*field), &|value| match value {
            Value::String(text) => pattern.found(text).is_none(),
            _ => true,
        }),
        Constraint::When {
            constraint: inner, ..
        } => !constraint.applies(held) || kept(inner, held),
        Constraint::Length { field, min, max } => match held(*field) {
            Some(Value::List(items)) => {
                let count = items.len() as u64;
                min.is_none_or(|min| count >= min) && max.is_none_or(|max| count <= max)
            }
            _ => true,
        },
        Constraint::Distinct { field } => match held(*field) {
            Some(Value::List(items)) => distinct::repeated(items).is_empty(),
            _ => true,
        },
        Constraint::Warning(inner)
        | Constraint::Told {
            constraint: inner, ..
        } => kept(inner, held),
    }
}

/// The codec that reads the spelling of the reference type `name`.
fn reference_codec(def: &Definition, name: Sym) -> Option<Sym> {
    let reference = def.references.iter().find(|decl| decl.name == name)?;
    reference.codec
}

/// What `ty` asks of a value written as text, in the schema's words
/// alone: said of a secret that does not fit, whatever is wrong with it.
pub(crate) fn asked(def: &Definition, ty: &TypeExpr) -> Option<String> {
    let name = match present(ty) {
        TypeExpr::Named(name) => *name,
        TypeExpr::Foreign(namespace, name) => {
            let (foreign, id) = def.foreign_type(*namespace, *name)?;
            return asked(foreign, &TypeExpr::Named(foreign.types.get(id)?.name));
        }
        _ => return None,
    };
    let Some(decl) = def.types.lookup(name).and_then(|id| def.types.get(id)) else {
        return asked(def, &TypeExpr::Named(reference_codec(def, name)?));
    };
    let short = |pattern: &&String| pattern.chars().count() <= QUOTED_PATTERN;
    let quoted = "written in quotes unless it is a plain word";
    match &decl.kind {
        TypeKind::Builtin(Builtin::String) => Some(format!("a text is wanted, {quoted}")),
        TypeKind::String(string) => {
            let mut rules = vec![format!("a text is wanted, {quoted}")];
            // Which rule it breaks is not told, and a message says that one
            // is: the format's stands where no other rule may be the broken
            // one, and a length is told as what it asks.
            let others = string.pattern.is_some()
                || string.validator.is_some()
                || string.min_length.or(string.max_length).is_some();
            if let Some(message) = string.format_message.as_ref().filter(|_| !others) {
                rules.push(refusing(message, None));
            }
            if let Some(message) = &string.pattern_message {
                rules.push(refusing(message, None));
            } else if let Some(pattern) = string.pattern.as_ref().filter(short) {
                rules.push(format!(
                    "the pattern is {pattern}, which must match the whole value"
                ));
            }
            if let Some(min) = string.min_length {
                rules.push(format!("it holds at least {min} characters"));
            }
            if let Some(max) = string.max_length {
                rules.push(format!("it holds at most {max} characters"));
            }
            Some(rules.join("; "))
        }
        TypeKind::Codec(codec) => Some(&codec.pattern).filter(short).map(|pattern| {
            format!("the codec's match is {pattern}, which must match the whole value")
        }),
        _ => None,
    }
}

/// Whether `value`, written in a definition, is of the type `ty` of `def`.
pub(crate) fn fits(def: &Definition, ty: &TypeExpr, value: &Value) -> bool {
    let decoder = &def.runtime.get(def).decoder;
    decoder
        .decode(&def.types, &def.names, ty, value, nowhere())
        .is_some()
}

/// How `value`, which is not of the type `ty`, is written so that it is:
/// without the quotes it has, or in the quotes it lacks.
pub(crate) fn respelt(def: &Definition, ty: &TypeExpr, value: &Value) -> Option<String> {
    let quoted = |text: &str| {
        let fits = fits(def, ty, &Value::String(text.to_owned()));
        fits.then(|| format!("a text is written in quotes: \"{text}\""))
    };
    match value {
        Value::String(text) => {
            let (as_read, written) = match text.as_str() {
                "true" => (Value::Bool(true), "#true"),
                "false" => (Value::Bool(false), "#false"),
                "null" => (Value::Null, "#null"),
                number => (Value::Number(number.to_owned()), number),
            };
            let number = matches!(&as_read, Value::Number(_));
            if number && !kdlith_parse::is_number(text) || !fits(def, ty, &as_read) {
                return None;
            }
            Some(match number {
                true => format!("a number is written without quotes: {written}"),
                false => format!("write it {written}, without quotes"),
            })
        }
        Value::Number(text) => quoted(text),
        Value::Bool(held) => quoted(&held.to_string()),
        _ => None,
    }
}

/// The longest pattern a note quotes.
pub(crate) const QUOTED_PATTERN: usize = 120;

/// The own message of a string type's rule for the text it refuses, `None`
/// for one that is withheld.
fn refusing(message: &str, text: Option<&str>) -> String {
    message::filled(message, |slot| {
        if let (true, Some(text)) = (slot.count, text) {
            return text.chars().count().to_string();
        }
        let shown = text.and_then(|text| message::shown(&Value::String(text.to_owned())));
        shown.unwrap_or_else(|| CONCEALED.to_owned())
    })
}

/// Whether `pattern`, which compiles, does not match the whole of `text`.
fn misses(pattern: &str, text: &str) -> bool {
    anchored(pattern).is_ok_and(|pattern| !pattern.is_match(text))
}

/// What to say of a text `pattern` does not match whole: the pattern,
/// where it is short enough to read, else the type `ty` that has it.
fn unmatched(what: &str, ty: &str, pattern: &str, text: &str) -> Option<String> {
    misses(pattern, text).then(|| {
        if pattern.chars().count() <= QUOTED_PATTERN {
            format!("{what} is {pattern}, which must match the whole value")
        } else {
            format!("{what} of {ty}, too long to show here, does not match the whole value")
        }
    })
}

/// A type without its optional and nullable wrappers.
fn present(mut ty: &TypeExpr) -> &TypeExpr {
    while let TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) = ty {
        ty = inner;
    }
    ty
}

/// What judging one bound value has found so far.
#[derive(Default)]
struct Judged {
    /// The declared types asked of the value now judged: each does not
    /// hold it, or is being asked.
    seen: Vec<TypeId>,
    /// One of `seen` was asked again.
    cut: bool,
    /// Whether an object or a map within the value, by its address, is of
    /// a declared type.
    maps: std::collections::HashMap<(TypeId, usize), bool>,
}

/// The site of a value checked where no reference keeps it.
fn nowhere() -> Location {
    let start = kdlith_model::Position::new(0, 0, 0);
    Location::new(
        kdlith_model::SourceId(0),
        kdlith_model::Span::new(start, start),
    )
}

/// Whether a type expression names a codec.
fn is_codec(types: &TypeCatalog, ty: &TypeExpr) -> bool {
    let TypeExpr::Named(name) = ty else {
        return false;
    };
    let decl = types.lookup(*name).and_then(|id| types.get(id));
    decl.is_some_and(|decl| matches!(decl.kind, TypeKind::Codec(_)))
}

/// The numeric builtin a type expression names, if any: a codec capture
/// declared as one carries its matched text as a number.
fn numeric_builtin(types: &TypeCatalog, ty: &TypeExpr) -> Option<Builtin> {
    let TypeExpr::Named(name) = ty else {
        return None;
    };
    let builtin = types.lookup(*name).and_then(|id| types.get(id))?;
    match builtin.kind {
        TypeKind::Builtin(builtin @ (Builtin::Integer | Builtin::Decimal | Builtin::U64)) => {
            Some(builtin)
        }
        _ => None,
    }
}

fn builtin_accepts(builtin: Builtin, value: &Value) -> bool {
    match (builtin, value) {
        (Builtin::String, Value::String(_)) | (Builtin::Bool, Value::Bool(_)) => true,
        (Builtin::Integer, Value::Number(text)) => class(text) == Class::Integer,
        (Builtin::U64, Value::Number(text)) => parse_u64(text).is_some(),
        (Builtin::Decimal, Value::Number(text)) => class(text) != Class::Special,
        (Builtin::ValueExpr, value) => matches!(
            value,
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)
        ),
        _ => false,
    }
}

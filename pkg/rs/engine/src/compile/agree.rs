//! Agreement of the types a value passes through: the field a collecting
//! source fills, the type a case selects, and the object a codec writes.
//! The binder checks a value once, where it is read; a declaration under
//! which that check is not the declared type's is refused here.

use std::collections::{HashMap, HashSet};

use crate::bindings::{BindingCatalog, FieldBinding, NodeDecl, Role, Source};
use crate::compile::Cx;
use crate::compile::link::foreign_kind;
use crate::compile::types::{holds_number, holds_scalar, holds_text};
use crate::compile::uses::expressions;
use crate::diag::{INVALID_FIELD_CHILD_BINDING, MALFORMED, Site};
use crate::names::Sym;
use crate::types::{Builtin, CodecDecl, Constraint, FieldDef, ObjectType, TypeExpr, TypeKind};
use kdlith_model::Value;

pub(crate) fn run(cx: &mut Cx<'_>, bindings: &BindingCatalog) {
    let mut found = Vec::new();
    for (_, node) in bindings.iter() {
        let cased = node.cases.iter().flat_map(|case| &case.fields);
        for field in node.fields.iter().chain(cased) {
            collected(cx, node, field, &mut found);
        }
        selected(cx, node, &mut found);
    }
    for (_, decl) in cx.types.iter() {
        if let (TypeKind::Codec(codec), Some(site)) = (&decl.kind, decl.site) {
            decoded(cx, cx.names.resolve(decl.name), codec, site, &mut found);
        }
        if let (TypeKind::Object(object), Some(site)) = (&decl.kind, decl.site) {
            ruled(cx, cx.names.resolve(decl.name), object, site, &mut found);
        }
        if let (TypeKind::Map(map), Some(site)) = (&decl.kind, decl.site) {
            let label = format!("map {}", cx.names.resolve(decl.name));
            found.extend(keyed(cx, &map.key).map(|why| (MALFORMED, site, malformed(&label, &why))));
        }
    }
    for (site, ty, _) in expressions(cx, bindings) {
        for map in maps(&ty) {
            let key = entries(cx, map).and_then(|(key, _)| keyed(cx, key));
            let label = map.render(&cx.names);
            found.extend(key.map(|why| (MALFORMED, site, malformed(&label, &why))));
        }
    }
    // Two ways to one mistake say it in the same words: once is enough.
    let mut told = HashSet::new();
    for (code, site, message) in found {
        if told.insert((site.document, site.span.start, message.clone())) {
            cx.diags.error_with_message(code, site, &message);
        }
    }
}

type Found = Vec<(&'static str, Site, String)>;

fn malformed(label: &str, why: &str) -> String {
    format!("malformed {label}: {why}")
}

/// The rules over fields of a used schema's types, which could not be
/// judged before the use was resolved: a rule over a text or a number names
/// a field that holds one, and a condition a value the field may hold.
fn ruled(cx: &Cx<'_>, name: &str, object: &ObjectType, site: Site, found: &mut Found) {
    let foreign = |field: Sym| {
        let field = object.fields.iter().find(|held| held.name == field)?;
        let mut ty = &field.ty;
        while let TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) | TypeExpr::List(inner) = ty
        {
            ty = inner;
        }
        let TypeExpr::Foreign(namespace, name) = ty else {
            return None;
        };
        Some((field, ty, foreign_kind(cx, *namespace, *name)?))
    };
    let total = object.constraints.len();
    for (at, constraint) in object.constraints.iter().enumerate() {
        let site = cx.diags.nth(site, ("constraints", None), (at, total));
        let kind = constraint.severity().0.kind();
        let mut refuse = |why: String| {
            found.push((MALFORMED, site, malformed(&format!("object {name}"), &why)));
        };
        let (field, what, fits): (_, _, fn(&TypeKind) -> bool) = match constraint.severity().0 {
            Constraint::TextLength { field, .. }
            | Constraint::Matches { field, .. }
            | Constraint::Excludes { field, .. } => (Some(field), "holds no text", holds_text),
            Constraint::Bound { field, .. } => (Some(field), "is not numeric", holds_number),
            _ => (None, "", |_| true),
        };
        if let Some((field, _, held)) = field.and_then(|field| foreign(*field))
            && !fits(held)
        {
            let field = cx.names.resolve(field.name);
            refuse(format!("{kind} {field} names a field that {what}"));
        }
        for (field, equals) in constraint.conditions() {
            let Some((held, ty, of)) = foreign(*field) else {
                continue;
            };
            let null = *equals == Value::Null && nullable(&held.ty);
            if let (false, Err(why)) = (null, holds_scalar(of, &ty.render(&cx.names), equals)) {
                let field = cx.names.resolve(*field);
                let equals = crate::decode::found(equals);
                refuse(format!(
                    "a when of {kind} asks that {field} equal {equals}, {why}"
                ));
            }
        }
    }
}

/// The maps a type expression writes.
fn maps(ty: &TypeExpr) -> Vec<&TypeExpr> {
    let mut found = Vec::new();
    let mut open = vec![ty];
    while let Some(ty) = open.pop() {
        match ty {
            TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) | TypeExpr::List(inner) => {
                open.push(inner);
            }
            TypeExpr::Map(key, value) | TypeExpr::OrderedMap(key, value) => {
                found.push(ty);
                open.extend([key.as_ref(), value.as_ref()]);
            }
            TypeExpr::Union(members) | TypeExpr::Instantiation(_, members) => open.extend(members),
            _ => {}
        }
    }
    found
}

/// Why no map has a key of the type: a key is text, and stays text once a
/// codec has read it.
fn keyed(cx: &Cx<'_>, key: &TypeExpr) -> Option<String> {
    let held = match present(key) {
        TypeExpr::Foreign(namespace, name) => foreign_shape(cx, *namespace, *name),
        key => shapes(cx, key, true, &mut Vec::new()),
    }?;
    let read = held & !DECODED;
    if read == 0 || held & (TEXT | REFERENCE) != 0 {
        return None;
    }
    let key = key.render(&cx.names);
    let write = match read {
        NUMBER => "String, or by a string type whose pattern admits digits",
        _ => "String, a string type or an enum",
    };
    Some(format!(
        "a key is text, which no {key} is, so no document holds one: key it by {write}"
    ))
}

/// The shape of a used schema's type where it is one alone: what a union's
/// members have is not asked.
fn foreign_shape(cx: &Cx<'_>, namespace: Sym, name: Sym) -> Option<u16> {
    let used = cx.uses.iter().find(|decl| decl.namespace == namespace)?;
    let used = &used.resolved.as_ref()?.definition;
    let kind = |ty: &TypeExpr| match present(ty) {
        TypeExpr::Named(name) => Some(&used.types.get(used.types.lookup(*name)?)?.kind),
        _ => None,
    };
    let shape = |kind: &TypeKind| match kind {
        TypeKind::String(_) | TypeKind::Enum(_) => Some(TEXT),
        TypeKind::Builtin(builtin) => Some(written(*builtin)),
        TypeKind::Object(_) => Some(OBJECT),
        TypeKind::Map(_) => Some(MAP),
        _ => None,
    };
    match foreign_kind(cx, namespace, name)? {
        TypeKind::Codec(codec) => Some(DECODED | shape(kind(&codec.output)?)?),
        own => shape(own),
    }
}

/// The shapes a value of a built-in type has.
fn written(builtin: Builtin) -> u16 {
    match builtin {
        Builtin::String => TEXT,
        Builtin::Integer | Builtin::Decimal | Builtin::U64 => NUMBER,
        Builtin::Bool => BOOL,
        Builtin::ValueExpr => TEXT | NUMBER | BOOL,
    }
}

/// What the sources of a field gather its values into.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Gathers {
    List,
    Map,
}

/// The source of `sources` that gathers, and into what.
fn gathers(sources: &[Source], many: bool) -> Option<(&'static str, Gathers)> {
    sources.iter().find_map(|source| match source {
        Source::Args => Some(("args", Gathers::List)),
        Source::Argument(_) if many => Some(("argument", Gathers::List)),
        Source::Property(_) if many => Some(("property", Gathers::List)),
        Source::Children { sources, .. } if sources.is_empty() => Some(("children", Gathers::List)),
        Source::Child { sources, .. } if sources.is_empty() => {
            many.then_some(("child", Gathers::List))
        }
        Source::Children { sources, .. } => gathers(sources, true),
        Source::Child { sources, .. } => gathers(sources, many),
        Source::Entries { .. } => Some(("entries", Gathers::Map)),
        _ => None,
    })
}

/// A field whose source gives one value where its type is a collection, or
/// gathers values its type cannot hold. A control
/// binds no value a reading shows, only the names its effects take.
fn collected(cx: &Cx<'_>, node: &NodeDecl, field: &FieldBinding, found: &mut Found) {
    if node.role == Some(Role::ContextControl) {
        return;
    }
    let Some(ty) = bound_type(cx, node, field) else {
        return;
    };
    if let (Some(child), Some(into)) = (single(cx, &field.sources), gathered(cx, ty)) {
        let many = match into {
            Gathers::List => "children",
            Gathers::Map => "entries",
        };
        let message = format!(
            "node {}: field {} is {}, and one child {child} gives it one value; \
             gather with {many} {child}",
            cx.names.resolve(node.name),
            cx.names.resolve(field.name),
            ty.render(&cx.names)
        );
        found.push((INVALID_FIELD_CHILD_BINDING, field.site, message));
        return;
    }
    let Some((source, into)) = gathers(&field.sources, false) else {
        return;
    };
    if holds(cx, ty, into, 0) {
        return;
    }
    let what = match into {
        Gathers::List => "a list",
        Gathers::Map => "a map",
    };
    let message = format!(
        "node {}: field {} is {}, and its source {source} gathers {what}",
        cx.names.resolve(node.name),
        cx.names.resolve(field.name),
        ty.render(&cx.names)
    );
    found.push((INVALID_FIELD_CHILD_BINDING, field.site, message));
}

/// The one child whose scalar is all that `sources` give a field. A field
/// that takes a property or an argument of its node may be filled by
/// context instead, and be a collection.
fn single<'a>(cx: &'a Cx<'_>, sources: &[Source]) -> Option<&'a str> {
    let [Source::Child { name, sources, .. }] = sources else {
        return None;
    };
    let scalar = match &sources[..] {
        [Source::Argument(_) | Source::Property(_)] => true,
        sources => single(cx, sources).is_some(),
    };
    scalar.then(|| cx.names.resolve(*name))
}

/// What every value of `ty` is gathered into, where it is a list or a map.
/// A nullable one may be written `#null`, a scalar.
fn gathered(cx: &Cx<'_>, ty: &TypeExpr) -> Option<Gathers> {
    match ty {
        TypeExpr::Optional(inner) => gathered(cx, inner),
        TypeExpr::List(_) => Some(Gathers::List),
        TypeExpr::Map(..) | TypeExpr::OrderedMap(..) => Some(Gathers::Map),
        TypeExpr::Named(name) => {
            matches!(kind(cx, *name), Some(TypeKind::Map(_))).then_some(Gathers::Map)
        }
        _ => None,
    }
}

/// The deepest a union is followed into its variants.
const NESTED: usize = 16;

/// Whether a value of `ty` may be the collection.
fn holds(cx: &Cx<'_>, ty: &TypeExpr, into: Gathers, depth: usize) -> bool {
    match ty {
        TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) => holds(cx, inner, into, depth),
        TypeExpr::List(_) => into == Gathers::List,
        TypeExpr::Map(..) | TypeExpr::OrderedMap(..) => into == Gathers::Map,
        TypeExpr::Union(members) => members.iter().any(|member| holds(cx, member, into, depth)),
        TypeExpr::Named(name) => match kind(cx, *name) {
            Some(TypeKind::Map(_)) => into == Gathers::Map,
            Some(TypeKind::Union(union)) => {
                depth >= NESTED
                    || (union.variants.iter()).any(|v| holds(cx, &v.ty, into, depth + 1))
            }
            Some(_) => false,
            None => true,
        },
        TypeExpr::Ref(_) => false,
        TypeExpr::Instantiation(..) | TypeExpr::Foreign(..) => true,
    }
}

/// A case whose type gives a field the node binds a type no value the
/// node reads can have. A scalar that only may not fit is checked when
/// the case is selected.
fn selected(cx: &Cx<'_>, node: &NodeDecl, found: &mut Found) {
    if node.path_value.is_some() {
        return;
    }
    let cases = (node.cases.iter())
        .map(|case| (&case.ty, Some(case.property), &case.fields[..], case.site));
    let otherwise =
        (node.otherwise.iter()).map(|ty| (ty, None, &[][..], cx.diags.otherwise(node.site)));
    for (ty, on, cased, site) in cases.chain(otherwise) {
        if let TypeExpr::Foreign(namespace, name) = ty {
            undecoded(cx, node, (*namespace, *name), (cased, site), found);
            continue;
        }
        let TypeExpr::Named(name) = ty else { continue };
        let Some(object) = object(cx, *name).filter(|_| Some(*name) != node.ty) else {
            continue;
        };
        for field in &object.fields {
            // What another case binds never stands beside this one.
            let mut binds = node.fields.iter().chain(cased);
            let bound = binds.find(|held| held.name == field.name);
            let Some(bound) = bound.and_then(|held| bound_type(cx, node, held)) else {
                continue;
            };
            if on == Some(field.name) || !apart(cx, bound, &field.ty) {
                continue;
            }
            let message = format!(
                "node {node}: a case selects {selected}, whose field {field} is {declared}, but \
                 the node binds it as {bound}",
                node = cx.names.resolve(node.name),
                selected = cx.names.resolve(*name),
                field = cx.names.resolve(field.name),
                declared = field.ty.render(&cx.names),
                bound = bound.render(&cx.names),
            );
            found.push((INVALID_FIELD_CHILD_BINDING, site, message));
        }
    }
}

/// [`selected`] for a type of a used schema: a field of it that a codec
/// reads, where the node reads the bare text. Any other difference a value
/// shows when the case is selected.
fn undecoded(
    cx: &Cx<'_>,
    node: &NodeDecl,
    (namespace, name): (Sym, Sym),
    (cased, site): (&[FieldBinding], Site),
    found: &mut Found,
) {
    let mut uses = cx.uses.iter();
    let Some(used) = uses
        .find(|decl| decl.namespace == namespace)
        .and_then(|decl| decl.resolved.as_ref())
        .map(|resolved| resolved.definition.as_ref())
    else {
        return;
    };
    let Some(TypeKind::Object(object)) = foreign_kind(cx, namespace, name) else {
        return;
    };
    for field in &object.fields {
        let spelled = used.names.resolve(field.name);
        let mut binds = node.fields.iter().chain(cased);
        let bound = binds.find(|held| cx.names.resolve(held.name) == spelled);
        let Some(bound) = bound.and_then(|held| bound_type(cx, node, held)) else {
            continue;
        };
        let (mut from, mut to) = (present(bound), present(&field.ty));
        while let (TypeExpr::List(one), TypeExpr::List(other)) = (from, to) {
            (from, to) = (present(one), present(other));
        }
        let (TypeExpr::Named(from), TypeExpr::Named(to)) = (from, to) else {
            continue;
        };
        let text = match kind(cx, *from) {
            Some(TypeKind::String(_)) => true,
            _ => cx.names.resolve(*from) == "String",
        };
        let to = used.types.lookup(*to).and_then(|id| used.types.get(id));
        if !text || !matches!(to.map(|decl| &decl.kind), Some(TypeKind::Codec(_))) {
            continue;
        }
        let message = format!(
            "node {node}: a case selects {space}.{selected}, whose field {spelled} is \
             {declared}, but the node binds it as {bound}",
            node = cx.names.resolve(node.name),
            space = cx.names.resolve(namespace),
            selected = cx.names.resolve(name),
            declared = field.ty.render(&used.names),
            bound = bound.render(&cx.names),
        );
        found.push((INVALID_FIELD_CHILD_BINDING, site, message));
    }
}

/// The pairs of types compared so far and what came of it, so types that
/// hold themselves end, and none is compared twice.
#[derive(Default)]
struct Compared(HashMap<(TypeExpr, TypeExpr), bool>);

impl Compared {
    fn pair(
        &mut self,
        from: &TypeExpr,
        to: &TypeExpr,
        meanwhile: bool,
        compare: impl FnOnce(&mut Self) -> bool,
    ) -> bool {
        let pair = (from.clone(), to.clone());
        if let Some(found) = self.0.get(&pair) {
            return *found;
        }
        self.0.insert(pair.clone(), meanwhile);
        let found = compare(self);
        self.0.insert(pair, found);
        found
    }
}

/// Whether no value read as `from` is one of `to`. Where the types don't
/// tell, a value does, so nothing is refused.
fn apart(cx: &Cx<'_>, from: &TypeExpr, to: &TypeExpr) -> bool {
    apart_in(cx, from, to, &mut Compared::default())
}

fn apart_in(cx: &Cx<'_>, from: &TypeExpr, to: &TypeExpr, compared: &mut Compared) -> bool {
    if from == to {
        return false;
    }
    // `#null`, and a list or a map of nothing, is of both.
    let shared = nullable(from) && nullable(to);
    let (from, to) = (present(from), present(to));
    if shared || within(cx, from, to).is_some() {
        return unread(cx, from, to, &mut Vec::new());
    }
    if let (TypeExpr::Named(one), TypeExpr::Named(other)) = (from, to)
        && let (Some(one), Some(other)) = (object(cx, *one), object(cx, *other))
    {
        return compared.pair(from, to, false, |compared| {
            let lacks = |held: &ObjectType, field: &FieldDef| {
                !optional(&field.ty) && !held.fields.iter().any(|f| f.name == field.name)
            };
            one.fields.iter().any(|field| lacks(other, field))
                || other.fields.iter().any(|field| {
                    let read = one.fields.iter().find(|held| held.name == field.name);
                    match read {
                        // Neither holds it.
                        Some(read) if optional(&read.ty) && optional(&field.ty) => {
                            unread(cx, &read.ty, &field.ty, &mut Vec::new())
                        }
                        Some(read) => apart_in(cx, &read.ty, &field.ty, compared),
                        None => lacks(one, field),
                    }
                })
        });
    }
    let Some(from) = shapes(cx, from, true, &mut Vec::new()) else {
        return false;
    };
    // A codec reads a text where it is written; one already read as a text
    // it never decodes.
    let to = shapes(cx, to, from & DECODED != 0, &mut Vec::new());
    to.is_some_and(|to| from & to & !DECODED == 0)
}

/// Whether only a codec of `to` could account for what `from` holds, which
/// was read without it: no value shows that it was never decoded.
fn unread<'c>(
    cx: &'c Cx<'_>,
    from: &'c TypeExpr,
    to: &'c TypeExpr,
    seen: &mut Vec<(&'c TypeExpr, &'c TypeExpr)>,
) -> bool {
    let (from, to) = (present(from), present(to));
    // Maps may hold themselves.
    if from == to || seen.contains(&(from, to)) {
        return false;
    }
    seen.push((from, to));
    if let Some((from, to)) = within(cx, from, to) {
        return unread(cx, from, to, seen);
    }
    let of = |ty: &TypeExpr, codecs: bool| shapes(cx, ty, codecs, &mut Vec::new());
    let (Some(from), Some(bare), decoded) = (of(from, true), of(to, false), of(to, true)) else {
        return false;
    };
    from & DECODED == 0 && from & bare == 0 && decoded.is_none_or(|decoded| from & decoded != 0)
}

/// The types of what two lists, or two maps, hold.
fn within<'c>(
    cx: &'c Cx<'_>,
    from: &'c TypeExpr,
    to: &'c TypeExpr,
) -> Option<(&'c TypeExpr, &'c TypeExpr)> {
    match (from, to) {
        (TypeExpr::List(from), TypeExpr::List(to)) => Some((from, to)),
        _ => Some((entries(cx, from)?.1, entries(cx, to)?.1)),
    }
}

fn nullable(ty: &TypeExpr) -> bool {
    match ty {
        TypeExpr::Nullable(_) => true,
        TypeExpr::Optional(inner) => nullable(inner),
        _ => false,
    }
}

const TEXT: u16 = 1;
const NUMBER: u16 = 2;
const BOOL: u16 = 4;
const LIST: u16 = 8;
const MAP: u16 = 16;
const OBJECT: u16 = 32;
/// A union's value under its variant's name.
const VARIANT: u16 = 64;
const REFERENCE: u16 = 128;
const ASSET: u16 = 256;
/// A value a codec wrote.
const DECODED: u16 = 512;

/// The shapes a bound value of `ty` may have, when they are known; those
/// its codecs write only with `codecs`. A declared union among `seen` has
/// been counted.
fn shapes(cx: &Cx<'_>, ty: &TypeExpr, codecs: bool, seen: &mut Vec<Sym>) -> Option<u16> {
    match ty {
        TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) => shapes(cx, inner, codecs, seen),
        TypeExpr::List(_) => Some(LIST),
        TypeExpr::Map(..) | TypeExpr::OrderedMap(..) => Some(MAP),
        TypeExpr::Ref(_) => Some(REFERENCE),
        TypeExpr::Union(members) => {
            let mut held = 0;
            for member in members {
                held |= shapes(cx, member, codecs, seen)?;
            }
            Some(held)
        }
        TypeExpr::Instantiation(..) => None,
        TypeExpr::Foreign(namespace, name) => {
            let kind = foreign_kind(cx, *namespace, *name);
            (!codecs && matches!(kind, Some(TypeKind::Codec(_)))).then_some(0)
        }
        TypeExpr::Named(name) => match kind(cx, *name) {
            Some(TypeKind::String(_) | TypeKind::Enum(_)) => Some(TEXT),
            Some(TypeKind::Builtin(builtin)) => Some(written(*builtin)),
            Some(TypeKind::Object(_)) => Some(OBJECT),
            Some(TypeKind::Map(_)) => Some(MAP),
            Some(TypeKind::Asset(_)) => Some(ASSET),
            Some(TypeKind::RawKdl) => None,
            Some(TypeKind::Codec(_)) if !codecs => Some(0),
            Some(TypeKind::Codec(codec)) => {
                Some(DECODED | shapes(cx, &codec.output, codecs, seen)?)
            }
            Some(TypeKind::Union(union)) => {
                if seen.contains(name) {
                    return Some(0);
                }
                seen.push(*name);
                let mut held = 0;
                for variant in &union.variants {
                    held |= match shapes(cx, &variant.ty, codecs, seen)? {
                        OBJECT => VARIANT,
                        kept @ (LIST | MAP) => kept | VARIANT,
                        kept => kept,
                    };
                }
                Some(held)
            }
            None => (cx.references.iter())
                .any(|decl| decl.name == *name)
                .then_some(REFERENCE),
        },
    }
}

/// A type without its optional and nullable wrappers.
fn present(mut ty: &TypeExpr) -> &TypeExpr {
    while let TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) = ty {
        ty = inner;
    }
    ty
}

/// A codec whose captures do not make the object it writes.
fn decoded(cx: &Cx<'_>, name: &str, codec: &CodecDecl, site: Site, found: &mut Found) {
    let TypeExpr::Named(output) = &codec.output else {
        return;
    };
    let written = &codec.output;
    let made = object(cx, *output);
    let output = cx.names.resolve(*output);
    let mut refuse = |reason: String| {
        let message = format!("malformed codec {name}: {reason}");
        found.push((MALFORMED, site, message));
    };
    let Some(object) = made else {
        // A declared union holds an object under its variant's name, which
        // no capture gives.
        let object = |held| held & (OBJECT | MAP) == 0;
        let shapes = shapes(cx, written, true, &mut Vec::new());
        if shapes.is_some_and(|held| held & VARIANT != 0 && object(held))
            && match codec.captures.as_slice() {
                [one] => apart(cx, &one.ty, written),
                _ => true,
            }
        {
            refuse(format!(
                "its output {output} holds objects under their variants' names, which no \
                 capture gives; write an object"
            ));
        }
        return;
    };
    for capture in &codec.captures {
        let named = |field: &&crate::types::FieldDef| cx.names.resolve(field.name) == capture.name;
        match object.fields.iter().find(named) {
            None => refuse(format!(
                "it captures {}, which its output {output} does not declare",
                capture.name
            )),
            Some(field)
                if apart(cx, &capture.ty, &field.ty)
                    || optional(&capture.ty) && !optional(&field.ty) =>
            {
                refuse(format!(
                    "it captures {} as {}, but its output {output} declares {}",
                    capture.name,
                    capture.ty.render(&cx.names),
                    field.ty.render(&cx.names)
                ));
            }
            Some(_) => {}
        }
    }
    for field in object.fields.iter().filter(|field| !optional(&field.ty)) {
        let field = cx.names.resolve(field.name);
        if codec.captures.iter().all(|capture| capture.name != field) {
            refuse(format!(
                "its output {output} requires {field}, which it does not capture"
            ));
        }
    }
}

/// Whether every value read as `from` is one of `to`; an absence is the
/// object's to judge, so an optional on either side is looked through.
fn fits(cx: &Cx<'_>, from: &TypeExpr, to: &TypeExpr, compared: &mut Compared) -> bool {
    from == to || compared.pair(from, to, true, |compared| fits_in(cx, from, to, compared))
}

fn fits_in(cx: &Cx<'_>, from: &TypeExpr, to: &TypeExpr, compared: &mut Compared) -> bool {
    let mut next = |from: &TypeExpr, to: &TypeExpr| fits(cx, from, to, compared);
    match (from, to) {
        (TypeExpr::Optional(from), to) => return next(from, to),
        (from, TypeExpr::Optional(to)) => return next(from, to),
        (TypeExpr::Nullable(from), TypeExpr::Nullable(to)) => return next(from, to),
        (TypeExpr::Nullable(_), TypeExpr::Union(_)) => {}
        (TypeExpr::Nullable(_), _) => return false,
        (from, TypeExpr::Nullable(to)) => return next(from, to),
        _ => {}
    }
    if let (Some(from), Some(to)) = (entries(cx, from), entries(cx, to)) {
        return next(from.0, to.0) && next(from.1, to.1);
    }
    match (from, to) {
        (TypeExpr::Union(members), to) => return members.iter().all(|member| next(member, to)),
        (from, TypeExpr::Union(members)) => return members.iter().any(|member| next(from, member)),
        (TypeExpr::List(from), TypeExpr::List(to)) => return next(from, to),
        _ => {}
    }
    if let TypeExpr::Named(name) = from {
        match kind(cx, *name) {
            // A codec's value is what it writes.
            Some(TypeKind::Codec(codec)) => return next(&codec.output, to),
            // A scalar binds bare; anything else under its variant's name.
            Some(TypeKind::Union(union)) => {
                return (union.variants.iter()).all(|v| bare(cx, &v.ty) && next(&v.ty, to));
            }
            _ => {}
        }
    }
    let TypeExpr::Named(to) = to else {
        return false;
    };
    match (from, kind(cx, *to)) {
        (from, Some(TypeKind::Union(union))) => {
            bare(cx, from) && (union.variants.iter()).any(|v| next(from, &v.ty))
        }
        (TypeExpr::Named(from), Some(TypeKind::Object(_))) => shaped_in(cx, *from, *to, compared),
        (TypeExpr::Named(from), Some(TypeKind::Builtin(to))) => match (kind(cx, *from), to) {
            (Some(TypeKind::String(_) | TypeKind::Enum(_)), to) => {
                matches!(to, Builtin::String | Builtin::ValueExpr)
            }
            (Some(TypeKind::Builtin(from)), to) => widens(*from, *to),
            _ => false,
        },
        (TypeExpr::Named(from), Some(TypeKind::Enum(to))) => match kind(cx, *from) {
            Some(TypeKind::Enum(from)) => (from.members.iter())
                .all(|member| to.members.iter().any(|held| held.name == member.name)),
            _ => false,
        },
        _ => false,
    }
}

/// Whether a union binds a value of the type without its variant's name.
fn bare(cx: &Cx<'_>, ty: &TypeExpr) -> bool {
    shapes(cx, ty, true, &mut Vec::new())
        .is_some_and(|held| held & !(TEXT | NUMBER | BOOL | DECODED) == 0)
}

/// The key and value types of a map type, inline or declared.
fn entries<'c>(cx: &'c Cx<'_>, ty: &'c TypeExpr) -> Option<(&'c TypeExpr, &'c TypeExpr)> {
    match ty {
        TypeExpr::Map(key, value) | TypeExpr::OrderedMap(key, value) => Some((key, value)),
        TypeExpr::Named(name) => match kind(cx, *name)? {
            TypeKind::Map(map) => Some((&map.key, &map.value)),
            _ => None,
        },
        _ => None,
    }
}

/// Whether every value of the object type `from` is one of `to`: the same
/// fields where both hold them, no other, and every one `to` requires.
pub(crate) fn shaped(cx: &Cx<'_>, from: Sym, to: Sym) -> bool {
    shaped_in(cx, from, to, &mut Compared::default())
}

fn shaped_in(cx: &Cx<'_>, from: Sym, to: Sym, compared: &mut Compared) -> bool {
    if from == to {
        return true;
    }
    let (Some(from), Some(to)) = (object(cx, from), object(cx, to)) else {
        return false;
    };
    let read = |name: Sym| from.fields.iter().find(|field| field.name == name);
    let admitted = |name: Sym| to.fields.iter().any(|field| field.name == name);
    from.fields.iter().all(|field| admitted(field.name))
        && to.fields.iter().all(|field| match read(field.name) {
            Some(read) => {
                fits(cx, &read.ty, &field.ty, compared)
                    && (optional(&field.ty) || !optional(&read.ty))
            }
            None => optional(&field.ty),
        })
}

fn widens(from: Builtin, to: Builtin) -> bool {
    match to {
        Builtin::Integer => from == Builtin::U64,
        Builtin::Decimal => matches!(from, Builtin::U64 | Builtin::Integer),
        Builtin::ValueExpr => true,
        _ => false,
    }
}

fn optional(ty: &TypeExpr) -> bool {
    matches!(ty, TypeExpr::Optional(_))
}

fn kind<'c>(cx: &'c Cx<'_>, name: Sym) -> Option<&'c TypeKind> {
    Some(&cx.types.get(cx.types.lookup(name)?)?.kind)
}

fn object<'c>(cx: &'c Cx<'_>, name: Sym) -> Option<&'c ObjectType> {
    match kind(cx, name)? {
        TypeKind::Object(object) => Some(object),
        _ => None,
    }
}

/// The type a node binds `field` as: its binding's own, else its object
/// type's.
fn bound_type<'c>(
    cx: &'c Cx<'_>,
    node: &NodeDecl,
    field: &'c FieldBinding,
) -> Option<&'c TypeExpr> {
    if let Some(ty) = &field.ty {
        return Some(ty);
    }
    let own = object(cx, node.ty?)?;
    let declared = own.fields.iter().find(|held| held.name == field.name);
    declared.map(|held| &held.ty)
}

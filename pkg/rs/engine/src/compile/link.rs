//! Linking: every type, node, parent, field, slot, and namespace a
//! definition references must be declared, prefixes must be
//! unambiguous, and dependent targets must resolve.

use std::collections::{BTreeMap, BTreeSet};

use crate::bindings::{
    BindingCatalog, Effect, EffectTarget, FieldBinding, NodeDecl, NodeDeclId, Role, SetFrom, Source,
};
use crate::compile::Cx;
use crate::decode::QUOTED_PATTERN;
use crate::definition::{Definition, DefinitionKind, SlotDuplicates};
use crate::diag::{
    ABSENT_UNDER_CASES, DISPATCH_PREFIX, FALLBACK_IDENTITY, INHERITANCE_CYCLE, NOT_STREAMABLE,
    Site, TYPE_EXPRESSION, UNKNOWN_TYPE, UNRESOLVED_META_SCHEMA, UNRESOLVED_SCHEMA, near_miss_note,
    nearest_names,
};
use crate::names::Sym;
use crate::pattern::may_begin;
use crate::summary;
use crate::summary::expr as expr_name;
use crate::symbols::SymbolCatalog;
use crate::types::{Builtin, TextLayout, TypeExpr, TypeKind};

pub(crate) fn run(cx: &mut Cx<'_>, bindings: &BindingCatalog, symbols: &SymbolCatalog) {
    types(cx, symbols);
    text_unions(cx);
    references(cx, symbols);
    prefixes(cx);
    unread_prefixes(cx, bindings);
    expansions(cx, bindings);
    for slot in cx.slots.clone() {
        expr(cx, symbols, slot.site, &slot.ty, &[]);
    }
    for (id, node) in bindings.iter() {
        node_refs(cx, bindings, symbols, node);
        fallback_identity(cx, symbols, id, node);
        absent_under_cases(cx, node);
    }
    profiles(cx);
    document_rule(cx, bindings);
}

/// A profile's `extends` names a profile the definition declares, and
/// no `extends` chain returns to a profile already on it. Each cycle is
/// reported once, at the first-declared profile on it.
fn profiles(cx: &mut Cx<'_>) {
    let declared = |cx: &Cx<'_>, name: Sym| cx.profiles.iter().position(|p| p.name == name);
    for at in 0..cx.profiles.len() {
        let profile = &cx.profiles[at];
        if let Some(parent) = profile.extends
            && declared(cx, parent).is_none()
        {
            let (site, name) = (profile.site, profile.name);
            let spelled = format!(
                "{} extended by profile {}",
                cx.names.resolve(parent),
                cx.names.resolve(name)
            );
            unresolved(cx, site, "profile", &spelled);
        }
    }
    let mut reported: Vec<usize> = Vec::new();
    for start in 0..cx.profiles.len() {
        let mut chain = vec![start];
        let mut next = cx.profiles[start]
            .extends
            .and_then(|parent| declared(cx, parent));
        while let Some(at) = next {
            if let Some(from) = chain.iter().position(|seen| *seen == at) {
                let cycle = &chain[from..];
                let first = cycle.iter().copied().min().unwrap_or(at);
                if !reported.contains(&first) {
                    reported.extend_from_slice(cycle);
                    let rotation = cycle.iter().position(|i| *i == first).unwrap_or(0);
                    let mut spelled: Vec<&str> = cycle[rotation..]
                        .iter()
                        .chain(&cycle[..rotation])
                        .map(|i| cx.names.resolve(cx.profiles[*i].name))
                        .collect();
                    spelled.push(cx.names.resolve(cx.profiles[first].name));
                    let shown = spelled.join(" -> ");
                    let site = cx.profiles[first].site;
                    cx.diags.error(INHERITANCE_CYCLE, site, &[&shown]);
                }
                break;
            }
            chain.push(at);
            next = cx.profiles[at]
                .extends
                .and_then(|parent| declared(cx, parent));
        }
    }
}

/// An undeclared reference, reported in the definition's own area.
/// A name used in several places is one mistake: its later uses are notes
/// on the first.
pub(crate) fn unresolved(cx: &mut Cx<'_>, site: Site, kind: &str, name: &str) {
    unresolved_near(cx, site, kind, name, &[]);
}

/// The fields of the type `node` binds as that are named much like `name`.
pub(crate) fn near_fields(cx: &Cx<'_>, node: &NodeDecl, name: Sym) -> Vec<String> {
    let declared = node
        .ty
        .and_then(|ty| cx.types.iter().find(|(_, held)| held.name == ty));
    let Some(TypeKind::Object(object)) = declared.map(|(_, held)| &held.kind) else {
        return Vec::new();
    };
    let known = object.fields.iter().map(|held| cx.names.resolve(held.name));
    nearest_names(cx.names.resolve(name), known)
}

/// As [`unresolved`], with the names `near` that may have been meant.
pub(crate) fn unresolved_near(
    cx: &mut Cx<'_>,
    site: Site,
    kind: &str,
    name: &str,
    near: &[String],
) {
    let code = match cx.kind {
        DefinitionKind::MetaSchema => UNRESOLVED_META_SCHEMA,
        DefinitionKind::Schema if kind == "type" => UNKNOWN_TYPE,
        DefinitionKind::Schema => UNRESOLVED_SCHEMA,
    };
    let values: &[&str] = match code {
        UNKNOWN_TYPE => &[name],
        _ => &[kind, name],
    };
    if cx.diags.again(code, site, values) {
        return;
    }
    let near = match kind {
        "type" => {
            let declared = cx
                .types
                .iter()
                .filter(|(_, held)| held.parameters.is_empty());
            let declared = declared.map(|(_, held)| held.name);
            let known = declared.chain(cx.references.iter().map(|held| held.name));
            let count = cx.types.len() + cx.references.len();
            let known = known.map(|name| cx.names.resolve(name));
            cx.diags.nearest(name, count, known)
        }
        _ => near.to_vec(),
    };
    let note = near_miss_note(&near).map(|note| (site.span, note));
    cx.diags.noted(code, site, values, note);
}

fn types(cx: &mut Cx<'_>, symbols: &SymbolCatalog) {
    let mut found: Vec<(Site, TypeExpr, Vec<Sym>)> = Vec::new();
    for (_, decl) in cx.types.iter() {
        let Some(site) = decl.site else { continue };
        // A generic declaration's parameters are placeholders its body
        // references; they are not types to resolve.
        let params = decl.parameters.clone();
        let name = cx.names.resolve(decl.name);
        let at = |kind: &str, key: &str| cx.diags.type_part(site, name, kind, key);
        match &decl.kind {
            TypeKind::Object(object) => {
                found.extend(
                    object
                        .fields
                        .iter()
                        .map(|f| (at("field", cx.names.resolve(f.name)), &f.ty))
                        .map(|(site, ty)| (site, ty.clone(), params.clone())),
                );
            }
            TypeKind::Union(union) => {
                found.extend(
                    union
                        .variants
                        .iter()
                        .map(|v| (at("variant", cx.names.resolve(v.discriminator)), &v.ty))
                        .map(|(site, ty)| (site, ty.clone(), params.clone())),
                );
            }
            TypeKind::Map(map) => {
                found.push((site, map.key.clone(), params.clone()));
                found.push((site, map.value.clone(), params.clone()));
            }
            TypeKind::Codec(codec) => {
                found.push((site, codec.output.clone(), params.clone()));
                found.extend(
                    codec
                        .captures
                        .iter()
                        .map(|c| (at("capture", &c.name), &c.ty))
                        .map(|(site, ty)| (site, ty.clone(), params.clone())),
                );
            }
            _ => {}
        }
    }
    for (site, ty, params) in found {
        expr(cx, symbols, site, &ty, &params);
    }
}

/// A union of texts that hold references has no member that reads one
/// text as another: a codec, or a `layout prose` text beside another
/// member. What such a member read no longer tells which one it was, and
/// so not whose references it holds.
fn text_unions(cx: &mut Cx<'_>) {
    let holds =
        |kind: &TypeKind| matches!(kind, TypeKind::String(text) if !text.references.is_empty());
    if !cx.types.iter().any(|(_, decl)| holds(&decl.kind)) {
        return;
    }
    let mut wrong: Vec<(Site, Sym)> = Vec::new();
    for (_, decl) in cx.types.iter() {
        let Some(site) = decl.site else { continue };
        let exprs: Vec<&TypeExpr> = match &decl.kind {
            TypeKind::Object(object) => object.fields.iter().map(|f| &f.ty).collect(),
            TypeKind::Union(union) => {
                let members: Vec<&TypeExpr> = union.variants.iter().map(|v| &v.ty).collect();
                if undecidable(cx, &members) {
                    wrong.push((site, decl.name));
                    continue;
                }
                members
            }
            TypeKind::Map(map) => vec![&map.key, &map.value],
            TypeKind::Codec(codec) => std::iter::once(&codec.output)
                .chain(codec.captures.iter().map(|capture| &capture.ty))
                .collect(),
            _ => continue,
        };
        if exprs.into_iter().any(|ty| holds_undecidable(cx, ty)) {
            wrong.push((site, decl.name));
        }
    }
    for slot in &cx.slots {
        if holds_undecidable(cx, &slot.ty) {
            wrong.push((slot.site, slot.name));
        }
    }
    for (site, name) in wrong {
        let name = cx.names.resolve(name).to_owned();
        cx.malformed(
            site,
            &name,
            "a union with a text that holds references has a member that rewrites what it \
             reads, a codec or a layout prose text beside another, so a value may not tell \
             which member read it",
        );
    }
}

/// Whether `ty` writes a union [`text_unions`] refuses.
fn holds_undecidable(cx: &Cx<'_>, ty: &TypeExpr) -> bool {
    match ty {
        TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) | TypeExpr::List(inner) => {
            holds_undecidable(cx, inner)
        }
        TypeExpr::Map(key, value) | TypeExpr::OrderedMap(key, value) => {
            holds_undecidable(cx, key) || holds_undecidable(cx, value)
        }
        TypeExpr::Union(members) => {
            undecidable(cx, &members.iter().collect::<Vec<_>>())
                || members.iter().any(|member| holds_undecidable(cx, member))
        }
        _ => false,
    }
}

/// Whether some of `members` reaches a text that holds references and
/// some rewrites a text itself, rather than in a field of an object.
fn undecidable(cx: &Cx<'_>, members: &[&TypeExpr]) -> bool {
    let (mut texts, mut codecs, mut folds) = (false, false, false);
    // The members that read a text, numbers and objects left out.
    let mut plain = 0usize;
    let mut seen = BTreeSet::new();
    let mut open: Vec<(&TypeExpr, bool)> = members.iter().map(|ty| (*ty, false)).collect();
    while let Some((ty, in_object)) = open.pop() {
        match ty {
            TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) | TypeExpr::List(inner) => {
                open.push((inner, in_object));
            }
            TypeExpr::Map(key, value) | TypeExpr::OrderedMap(key, value) => {
                open.extend([(key.as_ref(), in_object), (value.as_ref(), in_object)]);
            }
            TypeExpr::Union(members) => open.extend(members.iter().map(|ty| (ty, in_object))),
            TypeExpr::Foreign(namespace, name) => {
                plain += usize::from(!in_object);
                codecs |= !in_object && foreign_codec(cx, *namespace, *name);
            }
            TypeExpr::Named(name) => {
                let decl = cx.types.lookup(*name).and_then(|id| cx.types.get(id));
                let Some(decl) = decl else {
                    // A reference type reads a text too.
                    plain += usize::from(!in_object);
                    continue;
                };
                if !seen.insert((*name, in_object)) {
                    continue;
                }
                let number = matches!(
                    decl.kind,
                    TypeKind::Builtin(
                        Builtin::Bool | Builtin::Integer | Builtin::Decimal | Builtin::U64
                    )
                );
                plain += usize::from(!in_object && !number);
                match &decl.kind {
                    TypeKind::String(text) => {
                        texts |= !text.references.is_empty();
                        folds |= !in_object && text.layout == Some(TextLayout::Prose);
                    }
                    TypeKind::Codec(codec) => {
                        codecs |= !in_object;
                        open.push((&codec.output, in_object));
                    }
                    TypeKind::Union(union) => {
                        plain -= usize::from(!in_object);
                        open.extend(union.variants.iter().map(|v| (&v.ty, in_object)));
                    }
                    TypeKind::Map(map) => {
                        plain -= usize::from(!in_object);
                        open.extend([(&map.key, in_object), (&map.value, in_object)]);
                    }
                    TypeKind::Object(object) => {
                        plain -= usize::from(!in_object);
                        open.extend(object.fields.iter().map(|field| (&field.ty, true)));
                    }
                    _ => {}
                }
            }
            TypeExpr::Instantiation(..) | TypeExpr::Ref(_) => {}
        }
    }
    texts && (codecs || (folds && plain > 1))
}

/// Whether a used schema's type may decode a text to another: anything
/// but a plain text, scalar or object of its own.
fn foreign_codec(cx: &Cx<'_>, namespace: Sym, name: Sym) -> bool {
    foreign_kind(cx, namespace, name).is_some_and(|kind| match kind {
        TypeKind::String(text) => text.layout == Some(TextLayout::Prose),
        TypeKind::Enum(_) | TypeKind::Builtin(_) | TypeKind::Object(_) => false,
        _ => true,
    })
}

/// What a used schema's type is declared as, once the use is resolved.
pub(super) fn foreign_kind<'c>(cx: &'c Cx<'_>, namespace: Sym, name: Sym) -> Option<&'c TypeKind> {
    let used = cx.uses.iter().find(|decl| decl.namespace == namespace)?;
    let foreign = used.resolved.as_ref()?.definition.as_ref();
    let name = foreign.names.get(cx.names.resolve(name))?;
    Some(&foreign.types.get(foreign.types.lookup(name)?)?.kind)
}

/// A declared reference type names the codec that parses its spelling;
/// without one, no spelling of it could bind.
fn references(cx: &mut Cx<'_>, symbols: &SymbolCatalog) {
    for reference in symbols.references() {
        let label = format!("reference {}", cx.names.resolve(reference.name));
        let Some(codec) = reference.codec else {
            let reason = "declares no codec, so no spelling of it can bind";
            cx.malformed(reference.site, &label, reason);
            continue;
        };
        if !named(cx, reference.site, codec) {
            continue;
        }
        let kind = cx.types.lookup(codec).and_then(|id| cx.types.get(id));
        if !matches!(kind.map(|decl| &decl.kind), Some(TypeKind::Codec(_))) {
            let spelled = cx.names.resolve(codec);
            let reason = format!("codec {spelled} is not a codec type");
            cx.malformed(reference.site, &label, &reason);
        }
    }
}

/// Every parent a node declares is a node: one that is none would leave
/// the declaration unread, and each rule that names it without one.
pub(crate) fn parents(cx: &mut Cx<'_>) {
    let mut nodes: BTreeSet<Sym> = cx.nodes.iter().map(|node| node.name).collect();
    // A child whose parts a field takes is a parent without a declaration.
    let mut open: Vec<&Source> = Vec::new();
    for node in &cx.nodes {
        open.extend(node.fields.iter().flat_map(|field| &field.sources));
        let cased = node.cases.iter().flat_map(|case| &case.fields);
        open.extend(cased.flat_map(|field| &field.sources));
    }
    while let Some(source) = open.pop() {
        if let Source::Child { name, sources, .. } | Source::Children { name, sources, .. } = source
            && !sources.is_empty()
        {
            nodes.insert(*name);
            open.extend(sources);
        }
    }
    let parents = cx.nodes.iter().flat_map(|node| node.placement.parents());
    let parents: BTreeSet<Sym> = parents.copied().collect();
    let mut found = Vec::new();
    for node in &cx.nodes {
        for parent in node.placement.parents() {
            if nodes.contains(parent) {
                continue;
            }
            let given = cx.names.resolve(*parent);
            let site = cx.diags.placed(node.site, given);
            let names = nodes.iter().map(|name| cx.names.resolve(*name));
            let near = cx.diags.nearest(given, nodes.len(), names);
            // A near node that no other names as its parent may be the one
            // misspelled.
            let alone = near.first().and_then(|near| {
                let mut held = cx.nodes.iter();
                held.find(|held| {
                    cx.names.resolve(held.name) == near && !parents.contains(&held.name)
                })
            });
            let note = match alone {
                Some(held) => {
                    let name = cx.names.resolve(held.name);
                    let note = format!("{name} is declared here: is one of the names misspelled?");
                    Some((cx.diags.placed(held.site, name), note))
                }
                None => near_miss_note(&near).map(|note| (site, note)),
            };
            let spelled = format!("{given} of node {}", cx.names.resolve(node.name));
            found.push((*parent, site, spelled, note));
        }
    }
    let code = match cx.kind {
        DefinitionKind::MetaSchema => UNRESOLVED_META_SCHEMA,
        DefinitionKind::Schema => UNRESOLVED_SCHEMA,
    };
    let mut told: BTreeMap<Sym, String> = BTreeMap::new();
    for (parent, site, spelled, note) in found {
        // One name nobody declares is one mistake, however many name it.
        if let Some(first) = told.get(&parent) {
            cx.diags.again(code, site, &["parent", first]);
            continue;
        }
        let values = ["parent", spelled.as_str()];
        match note {
            Some((at, note)) => cx.diags.labelled(code, site, at, &values, &note),
            None => cx.diags.error(code, site, &values),
        }
        told.insert(parent, spelled);
    }
}

/// A variant's prefix is part of the text its type reads, so a type that
/// reads no text beginning with it leaves the variant without a value,
/// unless a child of its name, or a node of its type, gives it one.
fn unread_prefixes(cx: &mut Cx<'_>, bindings: &BindingCatalog) {
    fn children(sources: &[Source], named: &mut BTreeSet<Sym>) {
        for source in sources {
            if let Source::Child { name, sources, .. } | Source::Children { name, sources, .. } =
                source
            {
                named.insert(*name);
                children(sources, named);
            }
        }
    }
    let mut named = BTreeSet::new();
    let mut bound = BTreeSet::new();
    for (_, node) in bindings.iter() {
        bound.extend(node.bound_types());
        let cased = node.cases.iter().flat_map(|case| &case.fields);
        for field in node.fields.iter().chain(cased) {
            children(&field.sources, &mut named);
        }
    }
    let mut found = Vec::new();
    for (_, decl) in cx.types.iter() {
        let (Some(site), TypeKind::Union(union)) = (decl.site, &decl.kind) else {
            continue;
        };
        for variant in &union.variants {
            let Some(prefix) = &variant.prefix else {
                continue;
            };
            if named.contains(&variant.discriminator)
                || matches!(&variant.ty, TypeExpr::Named(name) if bound.contains(name))
            {
                continue;
            }
            if let Some(why) = unread_prefix(cx, &variant.ty, prefix) {
                let owner = cx.names.resolve(decl.name);
                let name = cx.names.resolve(variant.discriminator);
                let site = cx.diags.type_part(site, owner, "variant", name);
                let reason = format!(
                    "no value fits it: its prefix {prefix:?} is part of the text its type {} \
                     reads, and {why}",
                    summary::expr(&cx.names, &variant.ty)
                );
                found.push((site, format!("variant {owner}.{name}"), reason));
            }
        }
    }
    for (site, label, reason) in found {
        cx.malformed(site, &label, &reason);
    }
}

/// Why no text beginning with `prefix` is of the type `ty`, where that is
/// certain.
fn unread_prefix(cx: &Cx<'_>, ty: &TypeExpr, prefix: &str) -> Option<String> {
    let mut ty = ty;
    while let TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) = ty {
        ty = inner;
    }
    let TypeExpr::Named(name) = ty else {
        return None;
    };
    let codec = cx.references.iter().find(|held| held.name == *name);
    let name = codec.map_or(Some(*name), |held| held.codec)?;
    let (what, pattern) = match &cx.types.get(cx.types.lookup(name)?)?.kind {
        TypeKind::String(string) => ("the pattern", string.pattern.as_ref()?),
        TypeKind::Codec(codec) => ("the codec's match", &codec.pattern),
        TypeKind::Enum(held) => {
            let mut members = held.members.iter();
            return (!members.any(|member| member.name.starts_with(prefix)))
                .then(|| "no member begins with it".to_owned());
        }
        TypeKind::Object(_) => return Some("an object is no text".to_owned()),
        _ => return None,
    };
    (!may_begin(pattern, prefix)).then(|| {
        let shown = pattern.chars().count() <= QUOTED_PATTERN;
        let shown = if shown {
            format!(" {pattern}")
        } else {
            String::new()
        };
        format!("{what}{shown} matches no text that begins with it")
    })
}

/// The variant prefixes of one union are pairwise unambiguous: one
/// being a prefix of another leaves value dispatch non-deterministic.
fn prefixes(cx: &mut Cx<'_>) {
    for (_, decl) in cx.types.iter() {
        let TypeKind::Union(union) = &decl.kind else {
            continue;
        };
        let Some(site) = decl.site else {
            continue;
        };
        let prefixed: Vec<&crate::types::Variant> = union
            .variants
            .iter()
            .filter(|v| v.prefix.is_some())
            .collect();
        for (at, variant) in prefixed.iter().enumerate() {
            for other in &prefixed[..at] {
                let (a, b) = (
                    variant.prefix.as_deref().unwrap_or(""),
                    other.prefix.as_deref().unwrap_or(""),
                );
                if a != b && (a.starts_with(b) || b.starts_with(a)) {
                    let (long, short) = if a.len() > b.len() { (a, b) } else { (b, a) };
                    let values = [
                        short,
                        cx.names.resolve(other.discriminator),
                        long,
                        cx.names.resolve(variant.discriminator),
                    ];
                    cx.diags.error(DISPATCH_PREFIX, site, &values);
                }
            }
        }
    }
}

/// Every `expand` source names a declared type and one of its keyed
/// members.
fn expansions(cx: &mut Cx<'_>, bindings: &BindingCatalog) {
    for (_, node) in bindings.iter() {
        for field in &node.fields {
            for source in &field.sources {
                let Source::Expand { target, member } = source else {
                    continue;
                };
                let site = field.site;
                let spelled = cx.names.resolve(*target).to_owned();
                let Some(decl) = cx.types.lookup(*target).and_then(|id| cx.types.get(id)) else {
                    unresolved(cx, site, "type", &spelled);
                    continue;
                };
                let member = cx.names.resolve(*member).to_owned();
                let keyed = match &decl.kind {
                    TypeKind::Object(_) => "fields",
                    TypeKind::Enum(_) => "members",
                    TypeKind::Union(_) => "variants",
                    TypeKind::Codec(_) => "captures",
                    _ => "",
                };
                if member != keyed {
                    let label = format!("expand {spelled}");
                    let reason = if keyed.is_empty() {
                        format!("type {spelled} declares no keyed member")
                    } else {
                        format!("type {spelled} declares no keyed member {member} (it has {keyed})")
                    };
                    cx.malformed(site, &label, &reason);
                }
            }
        }
    }
}

/// Check every name a type expression uses. `params` are the owning
/// declaration's type parameters, which the expression may reference
/// without a declaration.
fn expr(cx: &mut Cx<'_>, symbols: &SymbolCatalog, site: Site, ty: &TypeExpr, params: &[Sym]) {
    match ty {
        TypeExpr::Named(name) => {
            // A declared reference type types a field directly.
            if params.contains(name) || symbols.reference(*name).is_some() {
                return;
            }
            named(cx, site, *name);
        }
        // Complete checking monomorphizes every instantiation first, so
        // one surviving here names its head for the same check.
        TypeExpr::Instantiation(head, args) => {
            named(cx, site, *head);
            for arg in args {
                expr(cx, symbols, site, arg, params);
            }
        }
        // The uses pass resolved every qualified name, and reported the
        // one under ref<...>.
        TypeExpr::Foreign(..) => {}
        TypeExpr::Ref(inner) if matches!(inner.as_ref(), TypeExpr::Foreign(..)) => {}
        TypeExpr::Ref(inner) => {
            let TypeExpr::Named(target) = inner.as_ref() else {
                cx.diags.error(
                    TYPE_EXPRESSION,
                    site,
                    &["ref<...>", "ref takes a declared type name"],
                );
                return;
            };
            // A declared reference type is not unknown; the filled
            // message names the actual fault, and the compile still
            // fails closed here.
            if symbols.reference(*target).is_some() {
                let spelled = cx.names.resolve(*target).to_owned();
                let message = format!(
                    "{spelled} is a declared reference type; ref takes a declared type name"
                );
                cx.diags.error_with_message(UNKNOWN_TYPE, site, &message);
                return;
            }
            if !named(cx, site, *target) {
                return;
            }
            if !symbols.declares(*target) {
                let spelled = cx.names.resolve(*target).to_owned();
                unresolved(cx, site, "declaration of reference target", &spelled);
            }
        }
        TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) | TypeExpr::List(inner) => {
            expr(cx, symbols, site, inner, params);
        }
        TypeExpr::Map(key, value) | TypeExpr::OrderedMap(key, value) => {
            expr(cx, symbols, site, key, params);
            expr(cx, symbols, site, value, params);
        }
        TypeExpr::Union(members) => {
            for member in members {
                expr(cx, symbols, site, member, params);
            }
        }
    }
}

fn named(cx: &mut Cx<'_>, site: Site, name: Sym) -> bool {
    if cx.types.lookup(name).is_some() {
        return true;
    }
    if crate::compile::uses::unqualified(cx, site, name) {
        return false;
    }
    let spelled = cx.names.resolve(name).to_owned();
    unresolved(cx, site, "type", &spelled);
    false
}

fn node_refs(cx: &mut Cx<'_>, bindings: &BindingCatalog, symbols: &SymbolCatalog, node: &NodeDecl) {
    let label = cx.names.resolve(node.name).to_owned();
    let object = node
        .ty
        .and_then(|ty| object_fields(cx, node.site, &label, ty));
    // A declaration's profile= names a profile the definition declares;
    // an unknown name would make the declaration unreachable under every
    // invocation, so it is an undeclared reference like any other.
    if let Some(profile) = node.profile
        && !cx.profiles.iter().any(|declared| declared.name == profile)
    {
        let spelled = format!("{} of node {label}", cx.names.resolve(profile));
        unresolved(cx, node.site, "profile", &spelled);
    }
    for parent in node.placement.parents() {
        let owned = bindings
            .scopes()
            .iter()
            .any(|scope| scope.name == Some(*parent));
        if !owned {
            let spelled = format!("{} of node {label}", cx.names.resolve(*parent));
            unresolved(cx, node.site, "parent", &spelled);
        }
    }
    for field in &node.fields {
        if let Some(fields) = &object
            && !fields.contains(&field.name)
        {
            let ty = node.ty.map_or("", |ty| cx.names.resolve(ty));
            let given = cx.names.resolve(field.name);
            let near = nearest_names(given, fields.iter().map(|name| cx.names.resolve(*name)));
            let note = near_miss_note(&near).map(|note| (field.site.span, note));
            let spelled = format!("{given} of type {ty}");
            let code = match cx.kind {
                DefinitionKind::MetaSchema => UNRESOLVED_META_SCHEMA,
                DefinitionKind::Schema => UNRESOLVED_SCHEMA,
            };
            cx.diags.noted(code, field.site, &["field", &spelled], note);
        }
        if let Some(ty) = &field.ty {
            expr(cx, symbols, field.site, ty, &[]);
        }
        for source in &field.sources {
            if let Source::Context { slot, .. } = source {
                slot_ref(cx, field.site, *slot);
            }
        }
    }
    if let Some(value) = &node.value {
        dependent(cx, node, &label, value);
    }
    if let Some(binding) = &node.path_value {
        path_value(cx, symbols, node, &label, binding);
    }
    let carries = node
        .cases
        .iter()
        .any(|case| !case.fields.is_empty() || !case.children.is_empty());
    // Each selector property reports the guard at most once.
    let mut guarded: Vec<Sym> = Vec::new();
    for case in &node.cases {
        let Some(binding) = node.fields.iter().find(|f| f.name == case.property) else {
            let spelled = format!("{} of node {label}", cx.names.resolve(case.property));
            let near = near_fields(cx, node, case.property);
            unresolved_near(cx, case.site, "field", &spelled, &near);
            continue;
        };
        let from_property = binding
            .sources
            .iter()
            .any(|s| matches!(s, Source::Property(_)));
        if !from_property {
            let spelled = cx.names.resolve(case.property).to_owned();
            cx.malformed(
                case.site,
                &label,
                &format!("case property {spelled} is not bound from a property"),
            );
        }
        // A case that declares bindings makes its property the admission
        // authority for children while the node is still open, so the
        // value must be final in the header: no context fill, no
        // declared default.
        if carries && !guarded.contains(&case.property) {
            guarded.push(case.property);
            let spelled = cx.names.resolve(case.property).to_owned();
            if binding
                .sources
                .iter()
                .any(|s| matches!(s, Source::Context { .. }))
            {
                cx.malformed(
                    case.site,
                    &label,
                    &format!(
                        "case property {spelled} reads a context slot, but a case of this node declares bindings"
                    ),
                );
            }
            if let Some(ty) = node.ty
                && object_field_defaults(cx, ty, case.property)
            {
                cx.malformed(
                    case.site,
                    &label,
                    &format!(
                        "case property {spelled} defaults through type {}, but a case of this node declares bindings",
                        cx.names.resolve(ty)
                    ),
                );
            }
        }
        for field in &case.fields {
            if let Some(fields) = &object
                && !fields.contains(&field.name)
            {
                let ty = node.ty.map_or("", |ty| cx.names.resolve(ty));
                let spelled = format!("{} of type {ty}", cx.names.resolve(field.name));
                unresolved(cx, field.site, "field", &spelled);
            }
            if let Some(ty) = &field.ty {
                expr(cx, symbols, field.site, ty, &[]);
            }
            for source in &field.sources {
                if let Source::Context { slot, .. } = source {
                    slot_ref(cx, field.site, *slot);
                }
            }
        }
        expr(cx, symbols, case.site, &case.ty, &[]);
    }
    if let Some(ty) = &node.otherwise {
        expr(cx, symbols, cx.diags.otherwise(node.site), ty, &[]);
    }
    for group in &node.effects {
        for effect in &group.effects {
            match effect {
                Effect::Set { slot, from, layer } => {
                    slot_ref(cx, group.site, *slot);
                    set_layer(cx, &label, group.site, *slot, *layer);
                    if let SetFrom::Field(field) = from {
                        let slot = cx.names.resolve(*slot).to_owned();
                        effect_field(cx, node, &label, group.target, group.site, &slot, *field);
                    }
                }
                Effect::Remove { slot } => slot_ref(cx, group.site, *slot),
                Effect::RemoveArgs { field } => {
                    effect_field(
                        cx,
                        node,
                        &label,
                        group.target,
                        group.site,
                        "remove-from-args",
                        *field,
                    );
                }
                Effect::Clear { namespace } => {
                    if !cx.slots.iter().any(|s| s.namespace == Some(*namespace)) {
                        let spelled = cx.names.resolve(*namespace).to_owned();
                        unresolved(cx, group.site, "context namespace", &spelled);
                    }
                }
                Effect::Handler { .. } => {}
            }
        }
    }
}

/// A field some cases of a node bind is absent from the records of the
/// others, so the type they share cannot hold it to be there: a reader of
/// such a record would find it missing though the type requires it.
fn absent_under_cases(cx: &mut Cx<'_>, node: &NodeDecl) {
    /// The most cases one message names.
    const NAMED: usize = 3;
    let declared = node.ty.and_then(|ty| cx.types.get(cx.types.lookup(ty)?));
    let Some(TypeKind::Object(object)) = declared.map(|decl| &decl.kind) else {
        return;
    };
    // The cases of the node's own type, and what each binds.
    let own = |ty: &TypeExpr| matches!(ty, TypeExpr::Named(name) if Some(*name) == node.ty);
    let cases = node.cases.iter().filter(|case| own(&case.ty));
    let mut shared: Vec<(String, &[FieldBinding])> = cases
        .map(|case| {
            let property = cx.names.resolve(case.property);
            let value = case.written().unwrap_or_default();
            (format!("case {property}={value}"), &case.fields[..])
        })
        .collect();
    if node.otherwise.as_ref().is_some_and(own) {
        shared.push(("the otherwise case".to_owned(), &[]));
    }
    let mut told = BTreeSet::new();
    let mut found = Vec::new();
    for binding in node.cases.iter().flat_map(|case| &case.fields) {
        let binds = |fields: &[FieldBinding]| fields.iter().any(|held| held.name == binding.name);
        if binds(&node.fields) || !told.insert(binding.name) {
            continue;
        }
        let Some(field) = object.fields.iter().find(|held| held.name == binding.name) else {
            continue;
        };
        let says = match (&field.fallback, &field.ty) {
            (Some(_), _) => "gives a fallback to",
            (None, TypeExpr::Optional(_)) => continue,
            (None, _) => "requires",
        };
        let without = shared.iter().filter(|(_, fields)| !binds(fields));
        let without: Vec<&str> = without.map(|(name, _)| name.as_str()).collect();
        if !without.is_empty() {
            let more = without.len().saturating_sub(NAMED);
            let named = match without.split_last() {
                _ if more > 0 => format!("{} or {more} more", without[..NAMED].join(", ")),
                Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
                _ => without.join(", "),
            };
            found.push((binding.site, says, binding.name, named));
        }
    }
    let ty = node.ty.map_or("", |ty| cx.names.resolve(ty)).to_owned();
    let name = cx.names.resolve(node.name).to_owned();
    for (site, says, field, without) in found {
        let field = cx.names.resolve(field).to_owned();
        let values = [name.as_str(), &ty, says, &field, &without];
        cx.diags.note(ABSENT_UNDER_CASES, site, &values);
    }
}

/// A declaration without an identity block names itself by argument 0's
/// field; binding rejects any value of it that is not a string, so a
/// field type admitting one is noted where the declaration is written.
fn fallback_identity(cx: &mut Cx<'_>, symbols: &SymbolCatalog, id: NodeDeclId, node: &NodeDecl) {
    let Some(declaration) = symbols.declaration(id) else {
        return;
    };
    if declaration.identity.is_some() {
        return;
    }
    let Some(field) = declaration.identity_fields.first().copied() else {
        return;
    };
    let declared = node
        .ty
        .and_then(|ty| match &cx.types.get(cx.types.lookup(ty)?)?.kind {
            TypeKind::Object(object) => object.fields.iter().find(|f| f.name == field),
            _ => None,
        });
    let ty = match declared {
        Some(declared) => Some(declared.ty.clone()),
        None => node
            .fields
            .iter()
            .find(|f| f.name == field)
            .and_then(|f| f.ty.clone()),
    };
    if ty
        .as_ref()
        .is_some_and(|ty| admits_only_strings(cx, symbols, ty, 0))
    {
        return;
    }
    let spelled = ty.map_or_else(|| "untyped".to_owned(), |ty| expr_name(&cx.names, &ty));
    let node_name = cx.names.resolve(node.name).to_owned();
    let field_name = cx.names.resolve(field).to_owned();
    cx.diags.note(
        FALLBACK_IDENTITY,
        node.site,
        &[&node_name, &field_name, &spelled],
    );
}

/// Whether every value `ty` decodes to is a string.
pub(crate) fn admits_only_strings(
    cx: &Cx<'_>,
    symbols: &SymbolCatalog,
    ty: &TypeExpr,
    depth: u8,
) -> bool {
    // A union or codec chain this deep is cyclic; leave it unnoted.
    if depth > 32 {
        return true;
    }
    let next = depth + 1;
    match ty {
        TypeExpr::Named(name) => {
            if symbols.reference(*name).is_some() {
                return false;
            }
            let Some(decl) = cx.types.lookup(*name).and_then(|id| cx.types.get(id)) else {
                return true;
            };
            match &decl.kind {
                TypeKind::Builtin(builtin) => *builtin == Builtin::String,
                TypeKind::String(_) | TypeKind::Enum(_) => true,
                TypeKind::Asset(_) | TypeKind::RawKdl => false,
                TypeKind::Codec(codec) => admits_only_strings(cx, symbols, &codec.output, next),
                TypeKind::Union(union) => union
                    .variants
                    .iter()
                    .all(|variant| admits_only_strings(cx, symbols, &variant.ty, next)),
                TypeKind::Object(_) | TypeKind::Map(_) => false,
            }
        }
        TypeExpr::Optional(inner) => admits_only_strings(cx, symbols, inner, next),
        TypeExpr::Union(members) => members
            .iter()
            .all(|member| admits_only_strings(cx, symbols, member, next)),
        // Complete checking monomorphizes every instantiation first.
        TypeExpr::Instantiation(..) => true,
        TypeExpr::Nullable(_)
        | TypeExpr::List(_)
        | TypeExpr::Map(..)
        | TypeExpr::OrderedMap(..)
        | TypeExpr::Ref(_) => false,
        // A used schema's type: its own definition says, once the use
        // resolved; until then (collection runs before uses resolve) it
        // passes, and the check runs again once they have.
        TypeExpr::Foreign(namespace, name) => {
            let Some(resolved) = cx
                .uses
                .iter()
                .find(|decl| decl.namespace == *namespace)
                .and_then(|decl| decl.resolved.as_ref())
            else {
                return true;
            };
            let foreign = resolved.definition.as_ref();
            let Some(sym) = resolved
                .types
                .get(name)
                .copied()
                .or_else(|| foreign.names.get(cx.names.resolve(*name)))
            else {
                return true;
            };
            foreign_strings(foreign, &TypeExpr::Named(sym), next)
        }
    }
}

/// [`admits_only_strings`] over a used schema's own definition.
fn foreign_strings(foreign: &Definition, ty: &TypeExpr, depth: u8) -> bool {
    if depth > 32 {
        return true;
    }
    let next = depth + 1;
    match ty {
        TypeExpr::Named(name) => {
            if foreign.symbols.reference(*name).is_some() {
                return false;
            }
            let Some(decl) = foreign
                .types
                .lookup(*name)
                .and_then(|id| foreign.types.get(id))
            else {
                return true;
            };
            match &decl.kind {
                TypeKind::Builtin(builtin) => *builtin == Builtin::String,
                TypeKind::String(_) | TypeKind::Enum(_) => true,
                TypeKind::Asset(_) | TypeKind::RawKdl => false,
                TypeKind::Codec(codec) => foreign_strings(foreign, &codec.output, next),
                TypeKind::Union(union) => union
                    .variants
                    .iter()
                    .all(|variant| foreign_strings(foreign, &variant.ty, next)),
                TypeKind::Object(_) | TypeKind::Map(_) => false,
            }
        }
        TypeExpr::Optional(inner) => foreign_strings(foreign, inner, next),
        TypeExpr::Union(members) => members
            .iter()
            .all(|member| foreign_strings(foreign, member, next)),
        TypeExpr::Instantiation(..) => true,
        TypeExpr::Foreign(namespace, name) => match foreign.foreign_type(*namespace, *name) {
            Some((used, id)) => match used.types.get(id) {
                Some(decl) => foreign_strings(used, &TypeExpr::Named(decl.name), next),
                None => true,
            },
            None => true,
        },
        _ => false,
    }
}

/// The field names of a node's `type=`, which must be a declared object.
/// Whether the object type's field named `name` declares a fallback
/// default, so a node holding none still finishes with a value.
fn object_field_defaults(cx: &Cx<'_>, ty: Sym, name: Sym) -> bool {
    cx.types
        .lookup(ty)
        .and_then(|id| cx.types.get(id))
        .and_then(|decl| match &decl.kind {
            TypeKind::Object(object) => Some(
                object
                    .fields
                    .iter()
                    .any(|field| field.name == name && field.fallback.is_some()),
            ),
            _ => None,
        })
        .unwrap_or(false)
}

fn object_fields(cx: &mut Cx<'_>, site: Site, label: &str, ty: Sym) -> Option<Vec<Sym>> {
    let decl = cx.types.lookup(ty).and_then(|id| cx.types.get(id));
    if let Some(TypeKind::Object(object)) = decl.map(|decl| &decl.kind) {
        return Some(object.fields.iter().map(|f| f.name).collect());
    }
    if decl.is_some() {
        let reason = format!(
            "its type {} is no object type, and a node binds as an object: declare one with a \
             field for each value the node holds",
            cx.names.resolve(ty)
        );
        cx.malformed(site, &format!("node {label}"), &reason);
        return None;
    }
    let spelled = format!("{} of node {label}", cx.names.resolve(ty));
    unresolved(cx, site, "object type", &spelled);
    None
}

/// A set's layer against its slot's duplicate policy: every set on a
/// layered slot names one of the slot's layers, and a set on any other
/// slot names none. An undeclared slot is reported by `slot_ref`.
fn set_layer(cx: &mut Cx<'_>, label: &str, site: Site, slot: Sym, layer: Option<Sym>) {
    let Some(decl) = cx.slots.iter().find(|s| s.name == slot) else {
        return;
    };
    let layered = decl.duplicates == SlotDuplicates::Layered;
    let declared = layer.is_none_or(|layer| decl.layers.contains(&layer));
    let spelled = cx.names.resolve(slot).to_owned();
    match layer {
        None if layered => {
            let reason = format!("set {spelled} names no layer, but slot {spelled} is layered");
            cx.malformed(site, label, &reason);
        }
        Some(layer) if !layered => {
            let layer = cx.names.resolve(layer).to_owned();
            let reason =
                format!("set {spelled} names layer {layer}, but slot {spelled} is not layered");
            cx.malformed(site, label, &reason);
        }
        Some(layer) if !declared => {
            let spelled = format!("{} of slot {spelled}", cx.names.resolve(layer));
            unresolved(cx, site, "context layer", &spelled);
        }
        _ => {}
    }
}

fn slot_ref(cx: &mut Cx<'_>, site: Site, slot: Sym) {
    if !cx.slots.iter().any(|s| s.name == slot) {
        let spelled = cx.names.resolve(slot).to_owned();
        unresolved(cx, site, "context slot", &spelled);
    }
}

/// A dependent value's `against`: the node carries a role and a
/// target field holding a reference — `ref<T>` or a declared
/// reference type — to a type declaring the member. Any broken
/// shape is malformed: the payload drops silently.
fn dependent(
    cx: &mut Cx<'_>,
    node: &NodeDecl,
    label: &str,
    value: &crate::bindings::DependentBinding,
) {
    let construct = format!("value binding of node {label}");
    if node.role.is_none() {
        let reason = format!(
            "the node declares no role, so nothing binds its payload; declare role={}, \
             role={}, role={}, role={}, role={}, or role={}",
            Role::Record.name(),
            Role::Declaration.name(),
            Role::Contribution.name(),
            Role::ContextControl.name(),
            Role::SourceImport.name(),
            Role::Container.name(),
        );
        cx.malformed(value.site, &construct, &reason);
        return;
    }
    let Some(binding) = node.fields.iter().find(|f| f.name == value.target) else {
        let spelled = format!("{} of node {label}", cx.names.resolve(value.target));
        unresolved(cx, value.site, "field", &spelled);
        return;
    };
    // A bare type name admits the field only when it names a declared
    // reference type; the identity domain is that declaration's target.
    let target = match crate::plan::field_type(&cx.types, node, binding) {
        Some(TypeExpr::Ref(inner)) => match inner.as_ref() {
            TypeExpr::Named(target) => Some(*target),
            _ => None,
        },
        Some(TypeExpr::Named(name)) => cx
            .references
            .iter()
            .find(|decl| decl.name == *name)
            .map(|decl| decl.target),
        _ => None,
    };
    let Some(target) = target else {
        let field = cx.names.resolve(value.target).to_owned();
        let reason = format!("the target field {field} is not a reference type");
        cx.malformed(value.site, &construct, &reason);
        return;
    };
    let Some(decl) = cx.types.lookup(target).and_then(|id| cx.types.get(id)) else {
        let spelled = cx.names.resolve(target).to_owned();
        unresolved(cx, value.site, "type", &spelled);
        return;
    };
    let declares = matches!(
        &decl.kind,
        TypeKind::Object(object) if object.fields.iter().any(|f| f.name == value.member)
    );
    let declares_choices = value.choices.is_some_and(|choices| {
        matches!(
            &decl.kind,
            TypeKind::Object(object) if object.fields.iter().any(|f| f.name == choices)
        )
    });
    if !declares {
        let member = cx.names.resolve(value.member).to_owned();
        let ty = cx.names.resolve(target).to_owned();
        let reason = format!("the member field {member} is not declared by type {ty}");
        cx.malformed(value.site, &construct, &reason);
    }
    if let Some(choices) = value.choices.filter(|_| !declares_choices) {
        let spelled = cx.names.resolve(choices).to_owned();
        let ty = cx.names.resolve(target).to_owned();
        let reason = format!("the choices field {spelled} is not declared by type {ty}");
        cx.malformed(value.site, &construct, &reason);
    }
}

/// A `value-from-path field=F` shape check: the field exists, admits
/// only strings, and no `value` block sits beside it; the subject type
/// is per-instance data, so nothing further is decidable at compile.
fn path_value(
    cx: &mut Cx<'_>,
    symbols: &SymbolCatalog,
    node: &NodeDecl,
    label: &str,
    binding: &crate::bindings::PathValueBinding,
) {
    let construct = format!("value-from-path binding of node {label}");
    if node.value.is_some() {
        let reason = "the node declares a value block already, so nothing binds a second payload";
        cx.malformed(binding.site, &construct, reason);
        return;
    }
    let Some(field) = node.fields.iter().find(|f| f.name == binding.field) else {
        let spelled = format!("{} of node {label}", cx.names.resolve(binding.field));
        unresolved(cx, binding.site, "field", &spelled);
        return;
    };
    let spelled = cx.names.resolve(binding.field).to_owned();
    match crate::plan::field_type(&cx.types, node, field) {
        Some(ty) if admits_only_strings(cx, symbols, ty, 0) => {}
        Some(_) => {
            let reason = format!("the path field {spelled} does not admit only strings");
            cx.malformed(binding.site, &construct, &reason);
        }
        None => {
            let reason = format!("the path field {spelled} is declared with no type");
            cx.malformed(binding.site, &construct, &reason);
        }
    }
}

/// A `set field=` or `remove-from-args field=` names a field the node
/// binds; on a children effect, that field must come from the header,
/// not from a child.
fn effect_field(
    cx: &mut Cx<'_>,
    node: &NodeDecl,
    label: &str,
    target: EffectTarget,
    site: Site,
    what: &str,
    field: Sym,
) {
    let Some(binding) = node.fields.iter().find(|f| f.name == field) else {
        let spelled = format!("{} of node {label}", cx.names.resolve(field));
        unresolved(cx, site, "field", &spelled);
        return;
    };
    let from_child = binding.sources.iter().any(|source| {
        matches!(
            source,
            Source::Child { .. } | Source::Children { .. } | Source::Entries { .. }
        )
    });
    if target == EffectTarget::Children && from_child {
        let field = cx.names.resolve(field).to_owned();
        cx.diags.error(NOT_STREAMABLE, site, &[label, what, &field]);
    }
}

fn document_rule(cx: &mut Cx<'_>, bindings: &BindingCatalog) {
    let Some(rule) = cx.document_rule.clone() else {
        return;
    };
    let named = rule.first.iter().flatten().chain(rule.following.iter());
    for name in named {
        let root = bindings
            .iter()
            .any(|(_, node)| node.name == *name && node.placement.at_root());
        if !root {
            let spelled = cx.names.resolve(*name).to_owned();
            unresolved(cx, rule.site, "root node", &spelled);
        }
    }
}

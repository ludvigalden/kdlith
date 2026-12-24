//! Literal checks: every value a definition writes (a field's fallback
//! or documented default, a `set value=` effect) must decode as the type
//! it stands for, through the same decoder a binder uses on records.

use std::collections::HashSet;

use kdlith_diagnostic::Severity;
use kdlith_model::{Location, Position, SourceId, Span, Value};

use crate::bindings::{BindingCatalog, Effect, SetFrom, Source};
use crate::compile::Cx;
use crate::decode::{self, Decoder};
use crate::definition::DefinitionKind;
use crate::diag::{MALFORMED, META_SCHEMA_LITERAL, SCHEMA_LITERAL, Site};
use crate::names::Sym;
use crate::summary;
use crate::types::{Constraint, StringType, TypeExpr, TypeKind};

pub(crate) fn run(cx: &mut Cx<'_>, bindings: &BindingCatalog) {
    let (decoder, bad) = Decoder::new(&cx.types);
    for pattern in bad {
        let Some(decl) = cx.types.get(pattern.ty) else {
            continue;
        };
        let (Some(site), name) = (decl.site, cx.names.resolve(decl.name).to_owned()) else {
            continue;
        };
        let site = match &decl.kind {
            TypeKind::String(StringType {
                pattern: Some(text),
                ..
            }) => cx.diags.type_part(site, &name, "pattern", text),
            TypeKind::Codec(codec) => cx.diags.type_part(site, &name, "match", &codec.pattern),
            _ => site,
        };
        let reason = format!("pattern does not compile: {}", pattern.reason);
        cx.diags
            .error(MALFORMED, site, &[&format!("type {name}"), &reason]);
    }
    let mut found: Vec<(Site, String, TypeExpr, Value)> = Vec::new();
    let mut broken: Vec<(Site, String, String)> = Vec::new();
    let filling = filling(cx, bindings);
    for (_, decl) in cx.types.iter() {
        let (Some(site), TypeKind::Object(object)) = (decl.site, &decl.kind) else {
            continue;
        };
        let owner = cx.names.resolve(decl.name);
        for field in &object.fields {
            let name = cx.names.resolve(field.name);
            let site = cx.diags.type_part(site, owner, "field", name);
            let label = format!("field {owner}.{name}");
            if let Some(literal) = &field.documented_default {
                found.push((site, label.clone(), field.ty.clone(), literal.clone()));
            }
            // A computed default is a descriptor the engine never
            // computes; only its literal alternative is a value here.
            if let Some(literal) = field.fallback.as_ref().and_then(|d| d.literal()) {
                // A node that leaves the field out holds the fallback, so
                // one that breaks a bound of its own fails every such node.
                let filled = filling.contains(&(decl.name, field.name));
                let held = |asked: Sym| (asked == field.name).then_some(literal);
                let rule = object.constraints.iter().find(|constraint| {
                    // One that only warns lets the fallback stand.
                    let (constraint, severity) = constraint.severity();
                    let own = severity == Severity::Error
                        && matches!(constraint, Constraint::Bound { field: of, .. }
                        | Constraint::Length { field: of, .. } if *of == field.name);
                    filled && own && !decode::kept(constraint, &held)
                });
                if let Some(rule) = rule {
                    let shown = decode::found(literal);
                    let rule = summary::constraint(&cx.names, rule);
                    broken.push((
                        site,
                        label.clone(),
                        format!("its fallback, {shown}, breaks {rule}"),
                    ));
                }
                found.push((site, label, field.ty.clone(), literal.clone()));
            }
        }
    }
    for (_, node) in bindings.iter() {
        for group in &node.effects {
            for effect in &group.effects {
                let Effect::Set {
                    slot,
                    from: SetFrom::Value(value),
                    ..
                } = effect
                else {
                    continue;
                };
                let Some(decl) = cx.slots.iter().find(|s| s.name == *slot) else {
                    continue;
                };
                let label = format!(
                    "node {} set {}",
                    cx.names.resolve(node.name),
                    cx.names.resolve(*slot)
                );
                found.push((group.site, label, decl.ty.clone(), value.clone()));
            }
        }
    }
    for (site, label, reason) in broken {
        cx.malformed(site, &label, &reason);
    }
    let code = match cx.kind {
        DefinitionKind::MetaSchema => META_SCHEMA_LITERAL,
        DefinitionKind::Schema => SCHEMA_LITERAL,
    };
    // Literals are scalars of the definition itself; no source location
    // is carried into a reference decoded from one.
    let nowhere = Location::new(
        SourceId(0),
        Span::new(Position::new(0, 1, 1), Position::new(0, 1, 1)),
    );
    for (site, label, ty, value) in found {
        if decoder
            .decode(&cx.types, &cx.names, &ty, &value, nowhere)
            .is_none()
        {
            let expected = summary::expr(&cx.names, &ty);
            cx.diags
                .error(code, site, &[&label, &decode::found(&value), &expected]);
        }
    }
}

/// The fields, by type, whose fallback a node that leaves them out holds.
/// A node's own type answers before the one a case selects, and a type no
/// node binds as fills in nothing. A field that also reads its parent or
/// a context slot may never want for a value.
fn filling(cx: &Cx<'_>, bindings: &BindingCatalog) -> HashSet<(Sym, Sym)> {
    let object = |name: Sym| match &cx.types.get(cx.types.lookup(name)?)?.kind {
        TypeKind::Object(object) => Some(object),
        _ => None,
    };
    let mut held = HashSet::new();
    for (_, node) in bindings.iter() {
        let own = node.ty.and_then(object);
        let selected = node.cases.iter().map(|case| &case.ty);
        let selected = selected.chain(node.otherwise.as_ref());
        let selected = selected.filter_map(|ty| match ty {
            TypeExpr::Named(name) => Some(*name),
            _ => None,
        });
        let own = own.iter().flat_map(|own| &own.fields);
        let own = own.filter(|field| field.fallback.is_some());
        let own: HashSet<Sym> = own.map(|field| field.name).collect();
        let cased = node.cases.iter().flat_map(|case| &case.fields);
        let read = node.fields.iter().chain(cased).filter(|bound| {
            let mut sources = bound.sources.iter();
            sources.any(|source| matches!(source, Source::Parent { .. } | Source::Context { .. }))
        });
        let read: HashSet<Sym> = read.map(|bound| bound.name).collect();
        for name in node.ty.into_iter().chain(selected) {
            for field in object(name).iter().flat_map(|object| &object.fields) {
                let answered = own.contains(&field.name);
                if !read.contains(&field.name) && (Some(name) == node.ty || !answered) {
                    held.insert((name, field.name));
                }
            }
        }
    }
    held
}

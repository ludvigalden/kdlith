//! What the message of a rule may show of a value, judged once every type
//! it names is known: a used schema's too, and what a child group's message
//! names, which is told before the node is complete.

use crate::bindings::{CaseRule, NodeDecl};
use crate::definition::Definition;
use crate::diag::{Diagnostics, MALFORMED, Site};
use crate::message;
use crate::names::Sym;
use crate::types::{Constraint, DefaultSpec, ObjectType, TypeExpr, TypeKind};

pub(crate) fn run(diags: &mut Diagnostics<'_>, def: &Definition) {
    let mut found: Vec<(Site, String, String)> = Vec::new();
    for (_, decl) in def.types.iter() {
        let (TypeKind::Object(object), Some(site)) = (&decl.kind, decl.site) else {
            continue;
        };
        let total = object.constraints.len();
        for (at, constraint) in object.constraints.iter().enumerate() {
            if let Constraint::Distinct { field } = constraint.severity().0
                && let Some(fault) = incomparable(def, object, *field)
            {
                let label = format!("object {}", def.names.resolve(decl.name));
                let site = diags.nth(site, ("constraints", None), (at, total));
                found.push((site, label, fault));
            }
            let slots = message::slots(constraint.message().unwrap_or_default());
            let fault = slots.iter().flatten().find_map(|slot| {
                let sym = def.names.get(slot.field)?;
                let field = object.fields.iter().find(|field| field.name == sym)?;
                // What a type parameter stands for is judged on each instance.
                let open = matches!(present(&field.ty), TypeExpr::Named(name) if decl.parameters.contains(name));
                if open {
                    return None;
                }
                // A text-length counts what its own field holds.
                let counts = matches!(constraint.severity().0, Constraint::TextLength { field, .. } if *field == sym);
                if slot.count && counts {
                    return None;
                }
                shows(def, &field.ty, slot)
            });
            if let Some(fault) = fault {
                let kind = constraint.severity().0.kind();
                let label = format!("object {}", def.names.resolve(decl.name));
                let site = diags.nth(site, ("constraints", None), (at, total));
                found.push((site, label, format!("the message of {kind} {fault}")));
            }
        }
    }
    for (_, node) in def.bindings.iter() {
        let groups = node.groups.iter();
        let groups =
            groups.filter_map(|group| Some((group.kind.name(), group.message.as_deref()?)));
        let mut faults: Vec<(String, String)> = groups
            .filter_map(|(kind, message)| {
                Some((kind.to_owned(), early(def, node, None, (message, None))?))
            })
            .collect();
        let own = node.children.iter().chain(&node.children_groups);
        let own = own.map(|rule| (None, rule));
        let cased = node.cases.iter().flat_map(|case| {
            let rules = case.children.iter().chain(&case.children_groups);
            rules.map(move |rule| (Some(case), rule))
        });
        for (case, rule) in own.chain(cased) {
            let Some(message) = rule.judged.message.as_deref() else {
                continue;
            };
            if let Some(fault) = early(def, node, case, (message, Some(rule.name))) {
                faults.push((format!("children {}", def.names.resolve(rule.name)), fault));
            }
        }
        for (kind, fault) in faults {
            let label = format!("node {}", def.names.resolve(node.name));
            found.push((node.site, label, format!("the message of {kind} {fault}")));
        }
    }
    for (site, label, reason) in found {
        diags.error(MALFORMED, site, &[&label, &reason]);
    }
}

/// Why the message of a rule judged before the node is complete, one of its
/// child groups or how often `child` occurs, cannot show what it names.
fn early(
    def: &Definition,
    node: &NodeDecl,
    case: Option<&CaseRule>,
    (message, child): (&str, Option<Sym>),
) -> Option<String> {
    let slots = message::slots(message).ok()?;
    slots.iter().find_map(|slot| {
        let sym = def.names.get(slot.field)?;
        if slot.count && child == Some(sym) {
            return None;
        }
        let cased = case.into_iter().flat_map(|case| &case.fields);
        let mut bound = node.fields.iter().chain(cased);
        let bound = bound.find(|field| field.name == sym)?;
        let own = node.ty.map(TypeExpr::Named);
        let cases = node.cases.iter().map(|case| &case.ty);
        let types = own.iter().chain(cases).chain(&node.otherwise);
        let mut held = types.filter_map(|ty| {
            let (used, object) = crate::withhold::object_of(def, ty)?;
            let name = used.names.get(slot.field)?;
            let field = object.fields.iter().find(|field| field.name == name)?;
            Some((used, field, own.as_ref() != Some(ty)))
        });
        let typed = bound.ty.as_ref().and_then(|ty| shows(def, ty, slot));
        typed.or_else(|| {
            held.find_map(|(used, field, cased)| {
                // Only a literal of the node's own type is known before the
                // node is complete.
                let later = match &field.fallback {
                    Some(DefaultSpec::Computed { .. }) => true,
                    literal => cased && literal.is_some(),
                };
                if later {
                    let name = slot.field;
                    return Some(format!(
                        "names {name}, whose fallback is not known yet where the rule is judged"
                    ));
                }
                shows(used, &field.ty, slot)
            })
        })
    })
}

/// Why a placeholder can show nothing of a value of the type `ty`.
fn shows(def: &Definition, ty: &TypeExpr, slot: &message::Slot<'_>) -> Option<String> {
    let name = slot.field;
    let element = match present(ty) {
        TypeExpr::List(element) => Some(present(element)),
        _ => None,
    };
    if slot.count {
        let list = element.is_some();
        return (!list).then(|| format!("counts {name}, a field that is not a list"));
    }
    textless(def, element.unwrap_or(present(ty)), 0)
        .then(|| format!("names {name}, a field whose value has no text to show"))
}

fn present(mut ty: &TypeExpr) -> &TypeExpr {
    while let TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) = ty {
        ty = inner;
    }
    ty
}

/// Why the elements of a list field are not told apart: only what has a
/// text of its own is compared.
fn incomparable(def: &Definition, object: &ObjectType, field: Sym) -> Option<String> {
    let field = object.fields.iter().find(|held| held.name == field)?;
    let TypeExpr::List(element) = present(&field.ty) else {
        return None;
    };
    textless(def, present(element), 0).then(|| {
        format!(
            "distinct {} names a list of {}, which has no text of its own to compare",
            def.names.resolve(field.name),
            crate::summary::expr(&def.names, element)
        )
    })
}

fn textless(def: &Definition, ty: &TypeExpr, depth: usize) -> bool {
    match ty {
        TypeExpr::List(_) | TypeExpr::Map(..) | TypeExpr::OrderedMap(..) => true,
        TypeExpr::Foreign(namespace, name) => {
            let used = def.foreign_type(*namespace, *name);
            let declared = used.and_then(|(used, id)| Some((used, used.types.get(id)?.name)));
            declared.is_some_and(|(used, name)| textless(used, &TypeExpr::Named(name), depth))
        }
        TypeExpr::Named(name) => {
            let decl = def.types.lookup(*name).and_then(|id| def.types.get(id));
            match decl.map(|decl| &decl.kind) {
                Some(TypeKind::Object(_) | TypeKind::Map(_)) => true,
                Some(TypeKind::Union(union)) if depth < 16 => {
                    let mut variants = union.variants.iter();
                    variants.any(|variant| textless(def, present(&variant.ty), depth + 1))
                }
                Some(TypeKind::Codec(codec)) if depth < 16 => {
                    textless(def, present(&codec.output), depth + 1)
                }
                _ => false,
            }
        }
        TypeExpr::Union(members) if depth < 16 => {
            let mut members = members.iter();
            members.any(|member| textless(def, present(member), depth + 1))
        }
        _ => false,
    }
}

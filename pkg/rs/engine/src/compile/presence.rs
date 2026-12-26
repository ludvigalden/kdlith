//! Rules on which fields are there that name one which always is: a list
//! or a map no `optional` wraps binds empty where none is written, so the
//! rule says nothing of it. One that only some case of a node binds is
//! absent under the others.

use crate::definition::Definition;
use crate::diag::{Diagnostics, MALFORMED};
use crate::names::Sym;
use crate::types::{Constraint, TypeExpr, TypeKind};

pub(crate) fn run(diags: &mut Diagnostics<'_>, def: &Definition) {
    let mut found = Vec::new();
    for (_, decl) in def.types.iter() {
        let (TypeKind::Object(object), Some(site)) = (&decl.kind, decl.site) else {
            continue;
        };
        let total = object.constraints.len();
        for (at, constraint) in object.constraints.iter().enumerate() {
            let constraint = constraint.severity().0;
            let kind = constraint.kind();
            if matches!(
                constraint,
                Constraint::Bound { .. }
                    | Constraint::Length { .. }
                    | Constraint::TextLength { .. }
                    | Constraint::Matches { .. }
                    | Constraint::Excludes { .. }
                    | Constraint::Distinct { .. }
            ) {
                continue;
            }
            let named = constraint.fields();
            let fields = named
                .iter()
                .filter_map(|name| object.fields.iter().find(|field| field.name == *name));
            let always = fields
                .filter(|field| collects(def, &field.ty))
                .find(|field| !by_case(def, decl.name, field.name));
            let Some(always) = always else { continue };
            let ty = crate::summary::expr(&def.names, &always.ty);
            let reason = format!(
                "{kind} names field {}, a {ty} that is there, empty, where none is written: \
                 it is never absent unless it is optional<{ty}>",
                def.names.resolve(always.name)
            );
            let label = format!("object {}", def.names.resolve(decl.name));
            let site = diags.nth(site, ("constraints", None), (at, total));
            found.push((site, label, reason));
        }
    }
    for (site, label, reason) in found {
        diags.error(MALFORMED, site, &[&label, &reason]);
    }
}

fn collects(def: &Definition, ty: &TypeExpr) -> bool {
    match ty {
        TypeExpr::Nullable(inner) => collects(def, inner),
        TypeExpr::List(_) | TypeExpr::Map(..) | TypeExpr::OrderedMap(..) => true,
        TypeExpr::Named(name) => {
            let decl = def.types.lookup(*name).and_then(|id| def.types.get(id));
            matches!(decl.map(|decl| &decl.kind), Some(TypeKind::Map(_)))
        }
        _ => false,
    }
}

/// Whether some node bound as the type `name` binds `field` in a case.
fn by_case(def: &Definition, name: Sym, field: Sym) -> bool {
    def.bindings.iter().any(|(_, node)| {
        let selected = node.cases.iter().map(|case| &case.ty);
        let mut selected = selected.chain(&node.otherwise);
        let mut cased = node.cases.iter().flat_map(|case| &case.fields);
        cased.any(|binding| binding.name == field)
            && (node.ty == Some(name)
                || selected.any(|ty| matches!(ty, TypeExpr::Named(own) if *own == name)))
    })
}

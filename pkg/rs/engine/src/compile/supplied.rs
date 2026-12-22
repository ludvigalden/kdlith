//! Fields that are asked for and never given: a node's type requires one
//! that no binding of the node supplies, so every document that writes the
//! node would be refused for it.

use std::collections::HashSet;

use kdlith_model::Value;

use crate::bind::tables::{DeclInfo, decl_info};
use crate::bindings::NodeDecl;
use crate::definition::Definition;
use crate::diag::{Diagnostics, INVALID_BINDING, Site};
use crate::summary;
use crate::types::{Builtin, TypeExpr, TypeKind};
use crate::withhold;

pub(crate) fn run(diags: &mut Diagnostics<'_>, def: &Definition) {
    let mut found: Vec<(Site, String, String)> = Vec::new();
    for (id, node) in def.bindings.iter() {
        // A path decides what the value's node holds.
        if node.path_value.is_some() {
            continue;
        }
        let name = |name| def.names.resolve(name);
        let label = name(node.name);
        let mut told: Vec<&str> = Vec::new();
        let info = decl_info(def, id, node);
        // A field one case binds is not asked for in the others.
        let cased = node.cases.iter().flat_map(|case| &case.fields);
        let bound = node.fields.iter().chain(cased);
        let bound: HashSet<&str> = bound.map(|binding| name(binding.name)).collect();
        let given = info.fields.iter();
        let given = given.filter(|held| held.fallback.is_some() || held.computed.is_some());
        let given: HashSet<&str> = given.map(|held| name(held.name)).collect();
        if let Some(ty) = node.ty {
            for field in &info.fields {
                let own = name(field.name);
                let supplied = given.contains(own)
                    || bound.contains(own)
                    || field.ty.as_ref().is_none_or(fills_itself);
                if supplied {
                    continue;
                }
                told.push(name(field.name));
                found.push((
                    node.site,
                    label.to_owned(),
                    reason(name(ty), name(field.name), "document"),
                ));
            }
        }
        let cases = node.cases.iter().map(|case| (&case.ty, case.site));
        let otherwise = node
            .otherwise
            .iter()
            .filter(|_| !exhausted(def, node, &info));
        let otherwise = otherwise.map(|ty| (ty, node.site));
        for (ty, site) in cases.chain(otherwise) {
            let Some((used, object)) = withhold::object_of(def, ty) else {
                continue;
            };
            for field in &object.fields {
                let own = used.names.resolve(field.name);
                let supplied = field.fallback.is_some()
                    || fills_itself(&field.ty)
                    || bound.contains(own)
                    || given.contains(own);
                if supplied || told.contains(&own) {
                    continue;
                }
                let ty = summary::expr(&def.names, ty);
                found.push((
                    site,
                    label.to_owned(),
                    reason(&ty, own, "document of this case"),
                ));
            }
        }
    }
    for (site, label, reason) in found {
        diags.error(INVALID_BINDING, site, &[&label, &reason]);
    }
}

/// Whether the cases take every member of an enum, or both booleans, so that nothing is left
/// for `otherwise`.
fn exhausted(def: &Definition, node: &NodeDecl, info: &DeclInfo) -> bool {
    info.fields.iter().any(|field| {
        let Some(ty) = &field.ty else {
            return false;
        };
        let taken = |value: &Value| {
            let mut cases = node.cases.iter();
            cases.any(|case| case.property == field.name && case.equals == *value)
        };
        if let TypeExpr::Named(name) = ty
            && def.names.resolve(*name) == Builtin::Bool.name()
        {
            return taken(&Value::Bool(true)) && taken(&Value::Bool(false));
        }
        match withhold::declared(def, ty) {
            Some((_, TypeKind::Enum(held))) => {
                let mut members = held.members.iter();
                members.all(|member| taken(&Value::String(member.name.clone())))
            }
            _ => false,
        }
    })
}

fn reason(ty: &str, field: &str, whole: &str) -> String {
    format!(
        "its type {ty} requires the field {field}, which nothing binds, so no {whole} fits: \
         bind the field, make it optional or give it a fallback"
    )
}

/// Whether a field of the type `ty` may be left out, bound or not.
fn fills_itself(ty: &TypeExpr) -> bool {
    match ty {
        TypeExpr::Optional(_) => true,
        TypeExpr::Nullable(inner) => fills_itself(inner),
        _ => false,
    }
}

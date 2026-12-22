//! Fields that are asked for and never given: a node's type requires one
//! that no binding of the node supplies, so every document that writes the
//! node would be refused for it.

use kdlith_model::Value;

use crate::bind::tables::{DeclInfo, decl_info};
use crate::bindings::NodeDecl;
use crate::definition::Definition;
use crate::diag::{Diagnostics, INVALID_BINDING, Site};
use crate::summary;
use crate::types::{TypeExpr, TypeKind};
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
        if let Some(ty) = node.ty {
            for field in &info.fields {
                let cased = node.cases.iter().flat_map(|case| &case.fields);
                let mut bound = node.fields.iter().chain(cased);
                let supplied = field.fallback.is_some()
                    || field.computed.is_some()
                    || field.ty.as_ref().is_none_or(fills_itself)
                    || bound.any(|binding| binding.name == field.name);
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
        let cases = node
            .cases
            .iter()
            .map(|case| (&case.ty, case.site, &case.fields[..]));
        let otherwise = node
            .otherwise
            .iter()
            .filter(|_| !exhausted(def, node, &info));
        let otherwise = otherwise.map(|ty| (ty, node.site, &[][..]));
        for (ty, site, fields) in cases.chain(otherwise) {
            let Some((used, object)) = withhold::object_of(def, ty) else {
                continue;
            };
            for field in &object.fields {
                let own = used.names.resolve(field.name);
                // A field one case binds is not asked for in the others.
                let cased = node.cases.iter().flat_map(|case| &case.fields);
                let mut bound = node.fields.iter().chain(fields).chain(cased);
                let mut held = info.fields.iter();
                let supplied = field.fallback.is_some()
                    || fills_itself(&field.ty)
                    || bound.any(|binding| name(binding.name) == own)
                    || held.any(|held| {
                        let given = held.fallback.is_some() || held.computed.is_some();
                        given && name(held.name) == own
                    });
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

/// Whether the cases take every member of an enum, so that nothing is left
/// for `otherwise`.
fn exhausted(def: &Definition, node: &NodeDecl, info: &DeclInfo) -> bool {
    info.fields.iter().any(|field| {
        let Some(TypeKind::Enum(held)) = (field.ty.as_ref())
            .and_then(|ty| withhold::declared(def, ty))
            .map(|(_, kind)| kind)
        else {
            return false;
        };
        held.members.iter().all(|member| {
            let mut cases = node.cases.iter();
            cases.any(|case| {
                case.property == field.name
                    && matches!(&case.equals, Value::String(text) if *text == member.name)
            })
        })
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

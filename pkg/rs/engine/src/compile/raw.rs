//! Raw subtree bindings: the checks a raw binding's declaration and the
//! built-in `raw-kdl` type need once every declaration is read. A raw
//! binding fills one field typed `raw-kdl` or `optional<raw-kdl>`, and
//! nothing else takes that type (`KDLITH-SCH020`); its `schema` names a
//! use of this schema (`KDLITH-RAW002`); and once that use resolved, its
//! `profile` is one the used schema declares (`KDLITH-SCH006`).

use std::collections::BTreeSet;

use crate::bindings::{BindingCatalog, FieldBinding, NodeDecl, Source};
use crate::compile::Cx;
use crate::diag::{INVALID_FIELD_CHILD_BINDING, RAW_UNKNOWN_NAMESPACE, Site, UNRESOLVED_SCHEMA};
use crate::names::Sym;
use crate::types::{RAW_KDL, TypeExpr, TypeKind};

/// The raw binding of `decl`, when it declares one: the field binding it
/// fills, and the use namespace and profile it names.
pub(crate) fn binding(decl: &NodeDecl) -> Option<(&FieldBinding, Option<Sym>, Option<Sym>)> {
    decl.fields.iter().find_map(|field| {
        field.sources.iter().find_map(|source| match source {
            Source::Raw { schema, profile } => Some((field, *schema, *profile)),
            _ => None,
        })
    })
}

/// `KDLITH-RAW002` for a raw binding naming a namespace no use declares,
/// and `KDLITH-SCH020` for `raw-kdl` anywhere but the field a raw
/// binding fills, or a raw binding filling a field of another type.
pub(crate) fn run(cx: &mut Cx<'_>, bindings: &BindingCatalog) {
    let Some(raw) = cx.names.get(RAW_KDL) else {
        return;
    };
    // The (object type, field) pairs a raw binding fills on a typed node.
    let mut filled: BTreeSet<(Sym, Sym)> = BTreeSet::new();
    for (_, decl) in bindings.iter() {
        let node = cx.names.resolve(decl.name).to_owned();
        if let Some((field, schema, _)) = binding(decl) {
            if let Some(schema) = schema
                && !cx.uses.iter().any(|decl| decl.namespace == schema)
            {
                let namespace = cx.names.resolve(schema).to_owned();
                cx.diags
                    .error(RAW_UNKNOWN_NAMESPACE, decl.site, &[&node, &namespace]);
            }
            let ty = match (&field.ty, decl.ty) {
                (Some(ty), _) => Some(ty.clone()),
                (None, Some(object)) => object_field(cx, object, field.name),
                (None, None) => None,
            };
            if let Some(object) = decl.ty {
                filled.insert((object, field.name));
            }
            match ty {
                Some(ty) if is_raw_field(&ty, raw) => {}
                Some(ty) => {
                    let message = format!(
                        "node {node}: field {} filled by the raw binding is typed {}, but a raw binding fills raw-kdl or optional<raw-kdl>",
                        cx.names.resolve(field.name),
                        ty.render(&cx.names)
                    );
                    cx.diags
                        .error_with_message(INVALID_FIELD_CHILD_BINDING, decl.site, &message);
                }
                None => {
                    let message = format!(
                        "node {node}: field {} filled by the raw binding is not a field of its type",
                        cx.names.resolve(field.name)
                    );
                    cx.diags
                        .error_with_message(INVALID_FIELD_CHILD_BINDING, decl.site, &message);
                }
            }
        }
        // Any other field binding typing its field raw-kdl, inline or
        // through the node's object type.
        let fields = decl
            .fields
            .iter()
            .chain(decl.cases.iter().flat_map(|case| &case.fields));
        for field in fields {
            if field
                .sources
                .iter()
                .any(|source| matches!(source, Source::Raw { .. }))
            {
                continue;
            }
            let ty = match (&field.ty, decl.ty) {
                (Some(ty), _) => Some(ty.clone()),
                (None, Some(object)) => object_field(cx, object, field.name),
                (None, None) => None,
            };
            if ty.as_ref().is_some_and(|ty| mentions(ty, raw)) {
                let message = format!(
                    "node {node}: field {} is typed raw-kdl, which only a raw binding fills",
                    cx.names.resolve(field.name)
                );
                cx.diags
                    .error_with_message(INVALID_FIELD_CHILD_BINDING, field.site, &message);
            }
        }
        for case in &decl.cases {
            if mentions(&case.ty, raw) {
                misplaced(cx, case.site, &format!("a case of node {node}"));
            }
        }
        if decl.otherwise.as_ref().is_some_and(|ty| mentions(ty, raw)) {
            misplaced(cx, decl.site, &format!("the otherwise of node {node}"));
        }
    }
    // Declared types: an object field may be raw-kdl, bare or optional,
    // when a raw binding fills it; raw-kdl nowhere else.
    let mut found: Vec<(Site, String)> = Vec::new();
    for (_, decl) in cx.types.iter() {
        let Some(site) = decl.site else { continue };
        let name = cx.names.resolve(decl.name);
        let mut check = |ty: &TypeExpr, what: String, allowed: bool| {
            if mentions(ty, raw) && !(allowed && is_raw_field(ty, raw)) {
                found.push((site, what));
            }
        };
        match &decl.kind {
            TypeKind::Object(object) => {
                for field in &object.fields {
                    let what = format!("field {} of type {name}", cx.names.resolve(field.name));
                    let allowed = filled.contains(&(decl.name, field.name));
                    check(&field.ty, what, allowed);
                }
            }
            TypeKind::Union(union) => {
                for variant in &union.variants {
                    check(&variant.ty, format!("a variant of type {name}"), false);
                }
            }
            TypeKind::Map(map) => {
                check(&map.key, format!("the key of type {name}"), false);
                check(&map.value, format!("the value of type {name}"), false);
            }
            TypeKind::Codec(codec) => {
                check(&codec.output, format!("the output of type {name}"), false);
                for capture in &codec.captures {
                    let what = format!("capture {} of type {name}", capture.name);
                    check(&capture.ty, what, false);
                }
            }
            _ => {}
        }
    }
    for slot in &cx.slots {
        if mentions(&slot.ty, raw) {
            found.push((slot.site, format!("slot {}", cx.names.resolve(slot.name))));
        }
    }
    for annotation in &cx.annotations {
        if mentions(&annotation.ty, raw) {
            let what = format!("annotation {}", cx.names.resolve(annotation.name));
            found.push((annotation.site, what));
        }
    }
    for (site, what) in found {
        misplaced(cx, site, &what);
    }
}

/// `KDLITH-SCH006` for a raw binding whose profile the used schema it
/// names, once resolved, does not declare.
pub(crate) fn profiles(cx: &mut Cx<'_>, bindings: &BindingCatalog) {
    for (_, decl) in bindings.iter() {
        let Some((_, Some(schema), Some(profile))) = binding(decl) else {
            continue;
        };
        let Some(resolved) = cx
            .uses
            .iter()
            .find(|used| used.namespace == schema)
            .and_then(|used| used.resolved.as_ref())
        else {
            continue;
        };
        let foreign = resolved.definition.as_ref();
        let spelled = cx.names.resolve(profile).to_owned();
        let declared = foreign
            .names
            .get(&spelled)
            .is_some_and(|sym| foreign.profiles.iter().any(|p| p.name == sym));
        if !declared {
            let namespace = cx.names.resolve(schema).to_owned();
            let name = format!("{spelled} of used schema {namespace}");
            cx.diags
                .error(UNRESOLVED_SCHEMA, decl.site, &["profile", &name]);
        }
    }
}

fn misplaced(cx: &mut Cx<'_>, site: Site, what: &str) {
    let message =
        format!("{what} is typed raw-kdl, which only types the field a raw binding fills");
    cx.diags
        .error_with_message(INVALID_FIELD_CHILD_BINDING, site, &message);
}

/// The type of field `field` of the object type `object`.
fn object_field(cx: &Cx<'_>, object: Sym, field: Sym) -> Option<TypeExpr> {
    let decl = cx.types.get(cx.types.lookup(object)?)?;
    match &decl.kind {
        TypeKind::Object(object) => object
            .fields
            .iter()
            .find(|f| f.name == field)
            .map(|f| f.ty.clone()),
        _ => None,
    }
}

/// `raw-kdl` or `optional<raw-kdl>`.
fn is_raw_field(ty: &TypeExpr, raw: Sym) -> bool {
    match ty {
        TypeExpr::Named(name) => *name == raw,
        TypeExpr::Optional(inner) => matches!(**inner, TypeExpr::Named(name) if name == raw),
        _ => false,
    }
}

/// Whether `raw-kdl` appears anywhere in `ty`.
fn mentions(ty: &TypeExpr, raw: Sym) -> bool {
    match ty {
        TypeExpr::Named(name) => *name == raw,
        TypeExpr::Foreign(..) => false,
        TypeExpr::Instantiation(head, args) => {
            *head == raw || args.iter().any(|arg| mentions(arg, raw))
        }
        TypeExpr::Ref(inner)
        | TypeExpr::Optional(inner)
        | TypeExpr::Nullable(inner)
        | TypeExpr::List(inner) => mentions(inner, raw),
        TypeExpr::Map(key, value) | TypeExpr::OrderedMap(key, value) => {
            mentions(key, raw) || mentions(value, raw)
        }
        TypeExpr::Union(members) => members.iter().any(|member| mentions(member, raw)),
    }
}

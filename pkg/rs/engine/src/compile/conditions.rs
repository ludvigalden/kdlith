//! When branches of children rules: the disjointness proof applied when
//! a rule is collected, and the checks needing the schema's types (a
//! scalar or enum gating field, a decodable `equals`), with those of the
//! values a node's cases take.

use kdlith_model::{Location, Position, SourceId, Span, Value};

use crate::bindings::{BindingCatalog, CaseRule, Condition, NodeDecl, WhenBranch};
use crate::compile::Cx;
use crate::compile::link::unresolved;
use crate::decode::{self, Decoder};
use crate::definition::Definition;
use crate::diag::{INVALID_CONDITION_PROPERTY, Site, near_miss_note, nearest_names};
use crate::names::Sym;
use crate::summary;
use crate::types::{Builtin, TypeExpr, TypeKind};

/// Whether every pair of branches is provably disjoint: some property
/// carries a required leaf in both with structurally distinct values, so
/// no node instance can match both. Unprovable pairs are refused.
pub(crate) fn disjoint(branches: &[WhenBranch]) -> bool {
    let required: Vec<Vec<(Sym, &Value)>> = branches
        .iter()
        .map(|branch| {
            let mut leaves = Vec::new();
            required_leaves(&branch.condition, &mut leaves);
            leaves
        })
        .collect();
    (0..required.len()).all(|a| {
        (a + 1..required.len()).all(|b| {
            required[a].iter().any(|(property, value)| {
                required[b]
                    .iter()
                    .any(|(other, held)| other == property && held != value)
            })
        })
    })
}

/// The leaves every match of `condition` satisfies: those reached
/// through conjunctions only.
fn required_leaves<'c>(condition: &'c Condition, out: &mut Vec<(Sym, &'c Value)>) {
    match condition {
        Condition::Equals { property, equals } => out.push((*property, equals)),
        Condition::All(members) => {
            for member in members {
                required_leaves(member, out);
            }
        }
        Condition::Any(_) => {}
    }
}

/// Check every condition leaf against its node's declared fields, after
/// linking has resolved the type names. Each defect is reported once per
/// written rule, however many rules a group rule expanded to.
pub(crate) fn run(cx: &mut Cx<'_>, bindings: &BindingCatalog) {
    let mut found: Vec<(Site, Defect)> = Vec::new();
    let (decoder, _) = Decoder::new(&cx.types);
    let mut seen: Vec<(Site, Sym, Value)> = Vec::new();
    for (_, node) in bindings.iter() {
        let label = cx.names.resolve(node.name).to_owned();
        let rules = node
            .children
            .iter()
            .chain(node.cases.iter().flat_map(|case| &case.children));
        for rule in rules {
            let mut leaves = Vec::new();
            for branch in &rule.branches {
                every_leaf(&branch.condition, &mut leaves);
            }
            for (property, equals) in leaves {
                let key = (rule.site, property, equals.clone());
                if seen.contains(&key) {
                    continue;
                }
                seen.push(key);
                let spelled = cx.names.resolve(property).to_owned();
                let Some(ty) = field_type(cx, node, property) else {
                    let name = format!("{spelled} of node {label}");
                    found.push((rule.site, Defect::Undeclared(name)));
                    continue;
                };
                let Some(reads) = reads(cx, &decoder, &ty, equals) else {
                    let shown = summary::expr(&cx.names, &ty);
                    found.push((
                        rule.site,
                        Defect::NotGateable([label.clone(), spelled, shown]),
                    ));
                    continue;
                };
                if !reads {
                    let mut reason = format!(
                        "when property {spelled} equals {}, which does not decode as {}",
                        decode::found(equals),
                        summary::expr(&cx.names, &ty)
                    );
                    if let Some(note) = near_member(cx, &ty, equals) {
                        reason.push_str("; ");
                        reason.push_str(&note);
                    }
                    found.push((
                        rule.site,
                        Defect::Undecodable(format!("node {label}"), reason),
                    ));
                }
            }
        }
    }
    for (_, node) in bindings.iter() {
        let label = cx.names.resolve(node.name).to_owned();
        for (at, case) in node.cases.iter().enumerate() {
            let spelled = cx.names.resolve(case.property).to_owned();
            let shown = decode::found(&case.equals);
            let same =
                |held: &&CaseRule| held.property == case.property && held.equals == case.equals;
            if node.cases[..at].iter().any(|held| same(&held)) {
                let reason = format!(
                    "case {spelled} equals {shown} is written twice; the first takes every node"
                );
                found.push((
                    case.site,
                    Defect::Undecodable(format!("node {label}"), reason),
                ));
                continue;
            }
            // A field of no plain type is compared as it is.
            let Some(ty) = field_type(cx, node, case.property) else {
                continue;
            };
            let Some(reads) = reads(cx, &decoder, &ty, &case.equals) else {
                continue;
            };
            if !reads {
                let expected = summary::expr(&cx.names, &ty);
                let mut reason = format!("case {spelled} equals {shown}, which is no {expected}");
                if let Some(note) = near_member(cx, &ty, &case.equals) {
                    reason.push_str("; ");
                    reason.push_str(&note);
                }
                found.push((
                    case.site,
                    Defect::Undecodable(format!("node {label}"), reason),
                ));
            }
        }
    }
    for (site, defect) in found {
        match defect {
            Defect::Undeclared(name) => unresolved(cx, site, "field", &name),
            Defect::NotGateable([node, field, ty]) => {
                cx.diags
                    .error(INVALID_CONDITION_PROPERTY, site, &[&node, &field, &ty]);
            }
            Defect::Undecodable(label, reason) => cx.malformed(site, &label, &reason),
        }
    }
}

/// Whether `value` reads as the type `ty`; `None` where it is no plain
/// type.
fn reads(cx: &Cx<'_>, decoder: &Decoder, ty: &TypeExpr, value: &Value) -> Option<bool> {
    if let Some((foreign, own)) = used(cx, ty) {
        let mut ty = ty;
        while let TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) = ty {
            if *value == Value::Null && matches!(ty, TypeExpr::Nullable(_)) {
                return Some(true);
            }
            ty = inner;
        }
        return Some(decode::fits(foreign, &own, value));
    }
    // Condition values are literals of the definition itself; no source
    // location is carried into a value decoded from one.
    let nowhere = Location::new(
        SourceId(0),
        Span::new(Position::new(0, 1, 1), Position::new(0, 1, 1)),
    );
    gateable(cx, ty).then(|| {
        decoder
            .decode(&cx.types, &cx.names, ty, value, nowhere)
            .is_some()
    })
}

/// The schema that declares `ty`, a plain type of a used schema, with the
/// type as that schema names it.
fn used<'c>(cx: &'c Cx<'_>, ty: &TypeExpr) -> Option<(&'c Definition, TypeExpr)> {
    let mut ty = ty;
    while let TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) = ty {
        ty = inner;
    }
    let TypeExpr::Foreign(namespace, name) = ty else {
        return None;
    };
    let held = cx.uses.iter().find(|held| held.namespace == *namespace)?;
    let resolved = held.resolved.as_ref()?;
    let foreign = resolved.definition.as_ref();
    let own = match resolved.types.get(name) {
        Some(own) => *own,
        None => foreign.names.get(cx.names.resolve(*name))?,
    };
    let kind = &foreign.types.get(foreign.types.lookup(own)?)?.kind;
    let plain = matches!(kind, TypeKind::String(_) | TypeKind::Enum(_));
    plain.then_some((foreign, TypeExpr::Named(own)))
}

/// The members of the enum `ty` near the text `given`, as a note.
fn near_member(cx: &Cx<'_>, ty: &TypeExpr, given: &Value) -> Option<String> {
    let mut ty = ty;
    while let TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) = ty {
        ty = inner;
    }
    let Value::String(given) = given else {
        return None;
    };
    let kind = match (ty, used(cx, ty)) {
        (_, Some((foreign, TypeExpr::Named(own)))) => {
            &foreign.types.get(foreign.types.lookup(own)?)?.kind
        }
        (TypeExpr::Named(name), _) => &cx.types.get(cx.types.lookup(*name)?)?.kind,
        _ => return None,
    };
    let TypeKind::Enum(held) = kind else {
        return None;
    };
    let members = held.members.iter().map(|member| member.name.as_str());
    near_miss_note(&nearest_names(given, members))
}

/// One rejected condition leaf.
enum Defect {
    /// The node declares no field of that name.
    Undeclared(String),
    /// Node, field, and the field's type, which no condition gates on.
    NotGateable([String; 3]),
    /// The `equals` value does not decode as the field's type.
    Undecodable(String, String),
}

fn every_leaf<'c>(condition: &'c Condition, out: &mut Vec<(Sym, &'c Value)>) {
    match condition {
        Condition::Equals { property, equals } => out.push((*property, equals)),
        Condition::All(members) | Condition::Any(members) => {
            for member in members {
                every_leaf(member, out);
            }
        }
    }
}

/// The declared type of the node's field named `property`: from its
/// `type=` object when it has one, else from the inline binding.
fn field_type(cx: &Cx<'_>, node: &NodeDecl, property: Sym) -> Option<TypeExpr> {
    let binding = node.fields.iter().find(|field| field.name == property)?;
    if let Some(ty) = &binding.ty {
        return Some(ty.clone());
    }
    let decl = cx.types.get(cx.types.lookup(node.ty?)?)?;
    match &decl.kind {
        TypeKind::Object(object) => object
            .fields
            .iter()
            .find(|field| field.name == property)
            .map(|field| field.ty.clone()),
        _ => None,
    }
}

/// Whether a condition may gate on a field of type `ty`: one scalar or
/// enum value, possibly optional or nullable. References, codecs,
/// unions, and composite types hold nothing scalar equality is defined
/// over.
fn gateable(cx: &Cx<'_>, ty: &TypeExpr) -> bool {
    match ty {
        TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) => gateable(cx, inner),
        TypeExpr::Named(name) => {
            let kind = cx
                .types
                .lookup(*name)
                .and_then(|id| cx.types.get(id))
                .map(|decl| &decl.kind);
            matches!(
                kind,
                Some(
                    TypeKind::Builtin(
                        Builtin::String
                            | Builtin::Bool
                            | Builtin::Integer
                            | Builtin::Decimal
                            | Builtin::U64
                            | Builtin::ValueExpr
                    ) | TypeKind::String(_)
                        | TypeKind::Enum(_)
                )
            )
        }
        _ => false,
    }
}

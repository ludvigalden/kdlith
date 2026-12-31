//! The fields of an object type or a node whose references qualify from each other.
//!
//! Linking resolves the sibling a reference qualifies from before the
//! reference itself. Where the way through the siblings leads back, some
//! reference must be resolved without its sibling, and the order the fields
//! are held in would say which. Such a schema is refused. Little is lost: the
//! identity a sibling supplies leads the one it qualifies, so where each
//! field holds one reference type, those round a cycle are equally long, and
//! none has a segment of its own to add.

use std::collections::BTreeSet;

use crate::bindings::{BindingCatalog, FieldBinding, NodeDecl, Role};
use crate::compile::Cx;
use crate::cycles::{self, Edge};
use crate::definition::{Definition, Qualification, ReferenceDecl, UseDecl};
use crate::diag::Site;
use crate::names::{Names, Sym};
use crate::types::{FieldDef, ObjectType, TypeCatalog, TypeExpr, TypeKind};

/// A field and the sibling-qualified reference types it may hold.
type Field = (Sym, BTreeSet<usize>);

/// Refuse each object type and each node with fields that qualify from each
/// other: one error for each separate cycle.
pub(crate) fn run(cx: &mut Cx<'_>, bindings: &BindingCatalog) {
    let mut refused = Vec::new();
    let mut told = BTreeSet::new();
    for (_, decl) in cx.types.iter() {
        let (TypeKind::Object(object), Some(site)) = (&decl.kind, decl.site) else {
            continue;
        };
        let fields = (object.fields.iter())
            .map(|field| (field.name, may_hold(cx, &field.ty)))
            .collect();
        let label = format!("type {}", cx.names.resolve(decl.name));
        if refuse(cx, site, &label, fields, &mut refused) {
            told.insert(decl.name);
        }
    }
    for (_, decl) in bindings.iter() {
        // Linking gives the references of no other node a holder.
        if !matches!(decl.role, Some(Role::Record | Role::Declaration)) {
            continue;
        }
        let label = format!("node {}", cx.names.resolve(decl.name));
        // Where a node has cases, one of them or its `otherwise` types it.
        let mut read: Vec<(Option<&TypeExpr>, &[FieldBinding])> = (decl.cases.iter())
            .map(|case| (Some(&case.ty), case.fields.as_slice()))
            .collect();
        read.extend(decl.otherwise.iter().map(|ty| (Some(ty), &[][..])));
        if read.is_empty() {
            read.push((None, &[]));
        }
        for (selected, bound) in read {
            let bound: Vec<&FieldBinding> = bound.iter().chain(&decl.fields).collect();
            let (label, name) = match selected {
                Some(TypeExpr::Named(name)) => (
                    format!("{label} as {}", cx.names.resolve(*name)),
                    Some(*name),
                ),
                // Any other type names none of this schema: the node keeps its own.
                _ => (label.clone(), decl.ty),
            };
            if name.is_some_and(|name| told.contains(&name)) {
                continue;
            }
            let fields = match name.and_then(|name| object(cx, name)) {
                Some(object) => (object.fields.iter())
                    .map(|field| (field.name, retyped(cx, decl, &bound, field)))
                    .collect(),
                // Linking has no object to look a field up in, only what was read.
                None => {
                    let own = decl.ty.and_then(|own| object(cx, own));
                    let own = own.iter().flat_map(|own| &own.fields).map(|own| own.name);
                    let names: BTreeSet<Sym> =
                        (bound.iter().map(|held| held.name).chain(own)).collect();
                    (names.into_iter())
                        .map(|name| {
                            let read = read_as(cx, decl, &bound, name).into_iter();
                            (name, read.flat_map(|ty| may_lead_to(cx, ty)).collect())
                        })
                        .collect()
                }
            };
            if refuse(cx, decl.site, &label, fields, &mut refused) {
                break;
            }
        }
    }
    for (site, label, reason) in refused {
        cx.malformed(site, &label, &reason);
    }
}

fn object<'a>(cx: &'a Cx<'_>, name: Sym) -> Option<&'a ObjectType> {
    match &cx.types.get(cx.types.lookup(name)?)?.kind {
        TypeKind::Object(object) => Some(object),
        _ => None,
    }
}

/// The types a node's field may be read by: those its bindings give it, else
/// the one the node's own type does.
fn read_as<'a>(
    cx: &'a Cx<'_>,
    node: &NodeDecl,
    bound: &[&'a FieldBinding],
    name: Sym,
) -> Vec<&'a TypeExpr> {
    let mut read: Vec<&TypeExpr> = (bound.iter())
        .filter(|held| held.name == name)
        .filter_map(|held| held.ty.as_ref())
        .collect();
    if read.is_empty()
        && let Some(object) = node.ty.and_then(|own| object(cx, own))
    {
        let own = object.fields.iter().filter(|own| own.name == name);
        read.extend(own.map(|own| &own.ty));
    }
    read
}

/// What a field of the type a node is given may hold, whichever type read
/// it. A reference type that names the field takes every reference of its
/// domain.
fn retyped(
    cx: &Cx<'_>,
    node: &NodeDecl,
    bound: &[&FieldBinding],
    field: &FieldDef,
) -> BTreeSet<usize> {
    let read = read_as(cx, node, bound, field.name);
    let schema = Schema::compiled(cx);
    let domain = |at: usize| schema.spelled(&schema.references[at]).domain;
    let named = named_by(cx, &field.ty).map(domain);
    let mut held = may_hold(cx, &field.ty);
    for ty in read.into_iter().filter(|ty| **ty != field.ty) {
        let others = may_lead_to(cx, ty).into_iter();
        held.extend(others.filter(|at| Some(domain(*at)) != named));
    }
    held
}

/// The reference type a field's type names, through any optional, nullable,
/// or list wrapper.
fn named_by(cx: &Cx<'_>, ty: &TypeExpr) -> Option<usize> {
    match ty {
        TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) | TypeExpr::List(inner) => {
            named_by(cx, inner)
        }
        TypeExpr::Named(name) => Schema::compiled(cx).reference(*name),
        _ => None,
    }
}

/// One refusal for each separate cycle among the fields of one holder, and
/// whether there was any.
fn refuse(
    cx: &Cx<'_>,
    site: Site,
    label: &str,
    fields: Vec<Field>,
    refused: &mut Vec<(Site, String, String)>,
) -> bool {
    let before = refused.len();
    for cycle in cycles::cycles(edges(cx, &fields), fields.len(), |field| field) {
        let steps: Vec<String> = cycle
            .iter()
            .map(|edge| {
                let [from, to] =
                    [edge.from, edge.to].map(|field| cx.names.resolve(fields[field as usize].0));
                let reference = cx
                    .names
                    .resolve(cx.references[edge.reference as usize].name);
                format!("{from} (read as {reference}) from {to}")
            })
            .collect();
        let reason = format!(
            "its fields qualify from each other, so none could be resolved first: {}",
            steps.join(", ")
        );
        refused.push((site, label.to_owned(), reason));
    }
    refused.len() > before
}

/// Which field each reference the fields may hold qualifies from. A field
/// that qualifies from itself is left out: the order of its holder's fields
/// says nothing of which reference it holds last.
fn edges(cx: &Cx<'_>, fields: &[Field]) -> Vec<Edge> {
    let mut edges = Vec::new();
    for (from, (_, held)) in (0..).zip(fields) {
        for at in held {
            let siblings = cx.references[*at].qualifiers.iter().filter_map(|rule| {
                let sibling = rule.from_field?;
                let position = fields.iter().position(|(name, _)| *name == sibling);
                u32::try_from(position?).ok()
            });
            edges.extend(siblings.filter(|to| *to != from).map(|to| Edge {
                from,
                to,
                reference: u32::try_from(*at).unwrap_or(u32::MAX),
            }));
        }
    }
    edges
}

/// The sibling-qualified reference types, by position, that linking may read
/// the references of an object's field by: the one its type names, also as a
/// map's key, else those it may take for a reference the type leads to.
fn may_hold(cx: &Cx<'_>, ty: &TypeExpr) -> BTreeSet<usize> {
    match ty {
        TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) | TypeExpr::List(inner) => {
            may_hold(cx, inner)
        }
        TypeExpr::Map(key, value) | TypeExpr::OrderedMap(key, value) => {
            let mut held = may_hold(cx, key);
            held.extend(may_lead_to(cx, value));
            held
        }
        ty => match named_by(cx, ty) {
            Some(named) if from_sibling(cx, named) => BTreeSet::from([named]),
            Some(_) => BTreeSet::new(),
            None => may_lead_to(cx, ty),
        },
    }
}

/// The sibling-qualified reference types linking may take for a reference a
/// type leads to, where no object's field names one.
fn may_lead_to(cx: &Cx<'_>, ty: &TypeExpr) -> BTreeSet<usize> {
    let schema = Schema::compiled(cx);
    let mut spelled = BTreeSet::new();
    schema.leads_to(ty, &mut BTreeSet::new(), &mut spelled);
    let read = spelled.iter().flat_map(|spelled| schema.read_by(spelled));
    read.filter(|at| from_sibling(cx, *at)).collect()
}

fn from_sibling(cx: &Cx<'_>, at: usize) -> bool {
    cx.references[at].qualification == Qualification::ExplicitOrSibling
}

/// What linking knows of a reference no field's type names: the domain it
/// looks up and the qualifiers it may spell. Both are names, so a used
/// schema's reference is read as this schema's are.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Spelled<'d> {
    domain: &'d str,
    qualifiers: BTreeSet<&'d str>,
}

/// What a type is read against: the schema being compiled, or one it uses.
#[derive(Clone, Copy)]
struct Schema<'d> {
    names: &'d Names,
    types: &'d TypeCatalog,
    references: &'d [ReferenceDecl],
    uses: &'d [UseDecl],
}

impl<'d> Schema<'d> {
    /// The reference types linking takes for a reference: of those of its
    /// domain, the first whose qualifiers cover the ones it spells. One is
    /// taken for some spelling unless an earlier one covers all they share.
    fn read_by(self, held: &Spelled<'_>) -> Vec<usize> {
        let mut earlier: Vec<BTreeSet<&str>> = Vec::new();
        let mut taken = Vec::new();
        for (at, decl) in self.references.iter().enumerate() {
            let Spelled { domain, qualifiers } = self.spelled(decl);
            if domain != held.domain {
                continue;
            }
            let shared: BTreeSet<&str> =
                qualifiers.intersection(&held.qualifiers).copied().collect();
            if !earlier.iter().any(|covered| shared.is_subset(covered)) {
                taken.push(at);
            }
            earlier.push(qualifiers);
        }
        taken
    }

    /// The references a type leads to.
    fn leads_to(self, ty: &TypeExpr, seen: &mut BTreeSet<Sym>, held: &mut BTreeSet<Spelled<'d>>) {
        match ty {
            TypeExpr::Named(name) => {
                if let Some(at) = self.reference(*name) {
                    held.insert(self.spelled(&self.references[at]));
                    return;
                }
                if !seen.insert(*name) {
                    return;
                }
                let decl = self.types.lookup(*name).and_then(|id| self.types.get(id));
                match decl.map(|decl| &decl.kind) {
                    // Linking gives what a nested object holds to the field
                    // that holds the object.
                    Some(TypeKind::Object(object)) => {
                        for field in &object.fields {
                            self.leads_to(&field.ty, seen, held);
                        }
                    }
                    Some(TypeKind::Union(union)) => {
                        for variant in &union.variants {
                            self.leads_to(&variant.ty, seen, held);
                        }
                    }
                    Some(TypeKind::Map(map)) => {
                        self.leads_to(&map.key, seen, held);
                        self.leads_to(&map.value, seen, held);
                    }
                    Some(TypeKind::Codec(codec)) => self.leads_to(&codec.output, seen, held),
                    _ => {}
                }
            }
            TypeExpr::Foreign(namespace, name) => {
                let used = self.uses.iter().find(|decl| decl.namespace == *namespace);
                let Some(resolved) = used.and_then(|decl| decl.resolved.as_ref()) else {
                    return;
                };
                let used = Schema::of(&resolved.definition);
                if let Some(name) = used.names.get(self.names.resolve(*name)) {
                    used.leads_to(&TypeExpr::Named(name), &mut BTreeSet::new(), held);
                }
            }
            TypeExpr::Ref(inner) => {
                if let TypeExpr::Named(target) = inner.as_ref() {
                    held.insert(Spelled {
                        domain: self.names.resolve(*target),
                        qualifiers: BTreeSet::new(),
                    });
                }
            }
            TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) | TypeExpr::List(inner) => {
                self.leads_to(inner, seen, held);
            }
            TypeExpr::Map(key, value) | TypeExpr::OrderedMap(key, value) => {
                self.leads_to(key, seen, held);
                self.leads_to(value, seen, held);
            }
            TypeExpr::Union(members) => {
                for member in members {
                    self.leads_to(member, seen, held);
                }
            }
            TypeExpr::Instantiation(..) => {}
        }
    }

    fn compiled(cx: &'d Cx<'_>) -> Self {
        Self {
            names: &cx.names,
            types: &cx.types,
            references: &cx.references,
            uses: &cx.uses,
        }
    }

    fn of(definition: &'d Definition) -> Self {
        Self {
            names: &definition.names,
            types: &definition.types,
            references: &definition.references,
            uses: &definition.uses,
        }
    }

    /// The position of the reference type of a name.
    fn reference(self, name: Sym) -> Option<usize> {
        self.references.iter().position(|decl| decl.name == name)
    }

    /// What a reference of a type may spell: its lookup domain, else its
    /// target's, and its qualifiers.
    fn spelled(self, decl: &ReferenceDecl) -> Spelled<'d> {
        Spelled {
            domain: self.names.resolve(decl.lookup.unwrap_or(decl.target)),
            qualifiers: decl
                .qualifiers
                .iter()
                .map(|rule| self.names.resolve(rule.name))
                .collect(),
        }
    }
}

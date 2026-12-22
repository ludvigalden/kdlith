//! The output policy inside a value: a sensitive field of an object a
//! field holds, at any depth, passes the policy its own declaration asks
//! for, as a field of the item itself does.

use std::collections::HashMap;

use kdlith_model::Value;

use crate::bindings::NodeDecl;
use crate::definition::Definition;
use crate::names::Sym;
use crate::types::{FieldDef, ObjectType, OutputPolicy, Sensitivity, TypeExpr, TypeKind, Variant};

/// Whether some declared type, or some type of a schema `def` uses, has
/// a sensitive field, so a value may hold one.
pub(crate) fn declares_sensitive(def: &Definition) -> bool {
    any_holds(def, &|_| true)
}

/// A type a value may be read as.
#[derive(Clone, Copy)]
enum Reading<'d> {
    Type(&'d Definition, &'d TypeExpr),
    /// Exactly this object, whatever else a node may bind its type as.
    Object(&'d Definition, &'d ObjectType),
}

/// How one reading of a value reads what is directly within it.
#[derive(Clone, Copy, PartialEq)]
enum Shape<'d> {
    /// The elements of a list.
    Items(&'d TypeExpr),
    /// The values of a map.
    Values(&'d TypeExpr),
    /// The one entry of a union's value, whose key names the variant.
    Variant(&'d TypeExpr),
    /// The fields of an object.
    Fields(&'d ObjectType),
}

/// `value`, of the type `ty` of `def`, with every sensitive field within
/// it as `policy` leaves it.
///
/// A value does not always say which type read it: which variant of a
/// union read a text, or which of its types a node with cases bound an
/// object as. What any of them withholds is withheld, and the value is
/// walked once, with every type it may be of.
pub(crate) fn withhold(
    def: &Definition,
    ty: &TypeExpr,
    value: Value,
    policy: &dyn Fn(Sensitivity) -> OutputPolicy,
) -> Value {
    walk(&[Reading::Type(def, ty)], value, policy)
}

fn walk(
    readings: &[Reading<'_>],
    value: Value,
    policy: &dyn Fn(Sensitivity) -> OutputPolicy,
) -> Value {
    if !matches!(value, Value::List(_) | Value::Map(_)) {
        return value;
    }
    let shapes = shapes(readings, &value);
    match value {
        Value::List(items) => {
            let mut within = Vec::new();
            for (def, shape) in &shapes {
                if let Shape::Items(inner) = *shape {
                    within.push(Reading::Type(def, inner));
                }
            }
            if within.is_empty() {
                return Value::List(items);
            }
            let items = items.into_iter().map(|item| walk(&within, item, policy));
            Value::List(items.collect())
        }
        Value::Map(entries) => {
            let entries = entries.into_iter().filter_map(|mut entry| {
                let mut value = std::mem::replace(&mut entry.value, Value::Null);
                let mut within = Vec::new();
                for (def, shape) in &shapes {
                    let def = *def;
                    match *shape {
                        Shape::Items(_) => {}
                        Shape::Values(inner) => within.push(Reading::Type(def, inner)),
                        Shape::Variant(ty) => within.push(match object_of(def, ty) {
                            Some((used, object)) => Reading::Object(used, object),
                            None => Reading::Type(def, ty),
                        }),
                        Shape::Fields(object) => {
                            let mut fields = object.fields.iter();
                            let named =
                                |held: &&FieldDef| def.names.resolve(held.name) == entry.key;
                            let Some(field) = fields.find(named) else {
                                continue;
                            };
                            match field.sensitivity.map(policy) {
                                Some(policy) if policy != OutputPolicy::Emit => {
                                    value = policy.apply(value)?;
                                }
                                _ => within.push(Reading::Type(def, &field.ty)),
                            }
                        }
                    }
                }
                entry.value = walk(&within, value, policy);
                Some(entry)
            });
            Value::Map(entries.collect())
        }
        value => value,
    }
}

/// How each of `readings` reads what is directly within `value`, each
/// shape once.
fn shapes<'d>(readings: &[Reading<'d>], value: &Value) -> Vec<(&'d Definition, Shape<'d>)> {
    let mut found: Vec<(&Definition, Shape<'_>)> = Vec::new();
    let mut push = |def: &'d Definition, shape: Shape<'d>| {
        let held = |(used, held): &(&Definition, Shape<'_>)| {
            std::ptr::eq(*used, def)
                && match (held, &shape) {
                    (Shape::Fields(one), Shape::Fields(other)) => std::ptr::eq(*one, *other),
                    (one, other) => *one == *other,
                }
        };
        if !found.iter().any(held) {
            found.push((def, shape));
        }
    };
    let mut open: Vec<(&Definition, &TypeExpr)> = Vec::new();
    for reading in readings {
        match *reading {
            Reading::Type(def, ty) => open.push((def, ty)),
            Reading::Object(def, object) => push(def, Shape::Fields(object)),
        }
    }
    let mut seen: Vec<(&Definition, Sym)> = Vec::new();
    while let Some((def, ty)) = open.pop() {
        let (used, id) = match ty {
            TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) => {
                open.push((def, inner));
                continue;
            }
            TypeExpr::List(inner) => {
                push(def, Shape::Items(inner));
                continue;
            }
            TypeExpr::Map(_, inner) | TypeExpr::OrderedMap(_, inner) => {
                push(def, Shape::Values(inner));
                continue;
            }
            TypeExpr::Union(members) => {
                open.extend(members.iter().map(|member| (def, member)));
                continue;
            }
            TypeExpr::Named(name) => (def, def.types.lookup(*name)),
            TypeExpr::Foreign(namespace, name) => match def.foreign_type(*namespace, *name) {
                Some((used, id)) => (used, Some(id)),
                None => continue,
            },
            TypeExpr::Ref(_) | TypeExpr::Instantiation(..) => continue,
        };
        let Some(decl) = id.and_then(|id| used.types.get(id)) else {
            continue;
        };
        // The types a node with cases may have bound an object as instead.
        let bound_otherwise = |def: &'d Definition, ty: &TypeExpr| {
            let others = def.runtime.get(def).decoder.bound_with(ty).iter();
            others.filter_map(|other| object_of(def, other))
        };
        if matches!(decl.kind, TypeKind::Object(_)) {
            for (used, object) in bound_otherwise(def, ty) {
                push(used, Shape::Fields(object));
            }
        }
        if seen
            .iter()
            .any(|(held, name)| std::ptr::eq(*held, used) && *name == decl.name)
        {
            continue;
        }
        seen.push((used, decl.name));
        match &decl.kind {
            TypeKind::Object(object) => {
                push(used, Shape::Fields(object));
                if !std::ptr::eq(used, def) {
                    for (used, object) in bound_otherwise(used, &TypeExpr::Named(decl.name)) {
                        push(used, Shape::Fields(object));
                    }
                }
            }
            TypeKind::Union(union) => {
                let labelled = labelled(used, &union.variants, value);
                if let Some(variant) = labelled {
                    push(used, Shape::Variant(&variant.ty));
                }
                // A codec whose one field is named like the variant spells
                // the same shape as the variant does.
                let types = unlabelled(used, &union.variants).into_iter();
                open.extend(types.filter(|(used, ty)| labelled.is_none() || decodes(used, ty)));
            }
            TypeKind::Map(map) => push(used, Shape::Values(&map.value)),
            TypeKind::Codec(codec) => open.push((used, &codec.output)),
            _ => {}
        }
    }
    found
}

/// The variant the key of a value's one entry names, which says the type
/// a node bound the entry's object as.
fn labelled<'d>(def: &Definition, variants: &'d [Variant], value: &Value) -> Option<&'d Variant> {
    let Value::Map(entries) = value else {
        return None;
    };
    let [held] = entries.as_slice() else {
        return None;
    };
    let mut variants = variants.iter();
    variants
        .find(|v| def.names.resolve(v.discriminator) == held.key)
        .filter(|_| matches!(held.value, Value::Map(_)))
}

/// The types that may have read a value a union of `def` holds without a
/// label, each with the definition it is written in: its variants', with
/// those of a union among them in its place, each once, as unions may
/// name each other.
fn unlabelled<'d>(
    def: &'d Definition,
    variants: &'d [Variant],
) -> Vec<(&'d Definition, &'d TypeExpr)> {
    let mut types = Vec::new();
    let mut open: Vec<(&Definition, &TypeExpr)> =
        variants.iter().rev().map(|v| (def, &v.ty)).collect();
    let mut seen: Vec<(&Definition, &TypeExpr)> = Vec::new();
    while let Some((def, ty)) = open.pop() {
        let known =
            |(used, held): &(&Definition, &TypeExpr)| std::ptr::eq(*used, def) && *held == ty;
        if seen.iter().any(known) {
            continue;
        }
        seen.push((def, ty));
        match (ty, declared(def, ty)) {
            (TypeExpr::Optional(inner) | TypeExpr::Nullable(inner), _) => open.push((def, inner)),
            (TypeExpr::Union(members), _) => {
                open.extend(members.iter().rev().map(|member| (def, member)));
            }
            (_, Some((used, TypeKind::Union(union)))) => {
                open.extend(union.variants.iter().rev().map(|v| (used, &v.ty)));
            }
            _ => types.push((def, ty)),
        }
    }
    types
}

/// What `ty`, a type of `def` or of a schema it uses, is declared as, with
/// the definition declaring it.
pub(crate) fn declared<'d>(
    def: &'d Definition,
    ty: &TypeExpr,
) -> Option<(&'d Definition, &'d TypeKind)> {
    let (used, id) = match ty {
        TypeExpr::Named(name) => (def, def.types.lookup(*name)?),
        TypeExpr::Foreign(namespace, name) => def.foreign_type(*namespace, *name)?,
        _ => return None,
    };
    Some((used, &used.types.get(id)?.kind))
}

/// Whether a value of the type `ty` is decoded from one text.
fn decodes(def: &Definition, ty: &TypeExpr) -> bool {
    matches!(declared(def, ty), Some((_, TypeKind::Codec(_))))
}

/// The object type `ty` names, with the definition declaring it.
pub(crate) fn object_of<'d>(
    def: &'d Definition,
    ty: &TypeExpr,
) -> Option<(&'d Definition, &'d ObjectType)> {
    match declared(def, ty)? {
        (used, TypeKind::Object(object)) => Some((used, object)),
        _ => None,
    }
}

impl Definition {
    /// Whether the field `name` of the declared object `owner` is a
    /// secret in some value read as one: by its own declaration, or by
    /// that of another type a node nested in an item may bind as beside
    /// `owner`, as its cases select: the value does not say which it is.
    pub fn is_secret_field(&self, owner: Sym, name: Sym) -> bool {
        let secret = |ty: &TypeExpr| {
            field_sensitivity(self, ty, name).is_some_and(|held| held == Sensitivity::Secret)
        };
        let nested = self.bindings.iter().map(|(_, node)| node);
        let nested = nested.filter(|node| {
            node.role.is_none() && !node.cases.is_empty() && node.bound_types().contains(&owner)
        });
        secret(&TypeExpr::Named(owner))
            || nested
                .flat_map(|node| {
                    node.cases
                        .iter()
                        .map(|case| &case.ty)
                        .chain(&node.otherwise)
                })
                .any(secret)
    }
}

/// The sensitivity `field` has under the object type `ty` names.
pub(crate) fn field_sensitivity(
    def: &Definition,
    ty: &TypeExpr,
    field: Sym,
) -> Option<Sensitivity> {
    let (used, object) = object_of(def, ty)?;
    let name = def.names.resolve(field);
    let mut fields = object.fields.iter();
    let field = fields.find(|held| used.names.resolve(held.name) == name)?;
    field.sensitivity
}

/// The sensitivities each field has under the types the cases of `node`
/// select, by its name.
pub(crate) fn sensitivities<'d>(
    def: &'d Definition,
    node: &'d NodeDecl,
) -> HashMap<&'d str, Vec<Sensitivity>> {
    let mut held: HashMap<&str, Vec<Sensitivity>> = HashMap::new();
    let selected = node.cases.iter().map(|case| &case.ty);
    for ty in selected.chain(&node.otherwise) {
        let Some((used, object)) = object_of(def, ty) else {
            continue;
        };
        for field in &object.fields {
            if let Some(sensitivity) = field.sensitivity {
                let name = used.names.resolve(field.name);
                held.entry(name).or_default().push(sensitivity);
            }
        }
    }
    held
}

/// Whether a value of some type `def` or a schema it uses declares may
/// hold a field `conceals` names.
pub(crate) fn any_holds(def: &Definition, conceals: &dyn Fn(Sensitivity) -> bool) -> bool {
    let own = def.types.iter().any(|(_, decl)| match &decl.kind {
        TypeKind::Object(object) => {
            let mut fields = object.fields.iter();
            fields.any(|field| field.sensitivity.is_some_and(conceals))
        }
        _ => false,
    });
    let mut used = def.uses.iter().filter_map(|decl| decl.resolved.as_ref());
    own || used.any(|resolved| any_holds(&resolved.definition, conceals))
}

/// An object type, by the definition declaring it and its name there.
pub(crate) type Holder = (*const Definition, Sym);

/// Whether a value of the type `ty` may hold a field `conceals` names.
pub(crate) fn holds(
    def: &Definition,
    ty: &TypeExpr,
    conceals: &dyn Fn(Sensitivity) -> bool,
) -> bool {
    let mut held = false;
    objects(def, ty, &mut |_, object| {
        held |= keeps(object, conceals);
        held
    });
    held
}

/// The object types with a field `conceals` names that a value of the
/// type `ty` may hold.
pub(crate) fn holders(
    def: &Definition,
    ty: &TypeExpr,
    conceals: &dyn Fn(Sensitivity) -> bool,
) -> Vec<Holder> {
    let mut held = Vec::new();
    objects(def, ty, &mut |holder, object| {
        if keeps(object, conceals) {
            held.push(holder);
        }
        false
    });
    held
}

fn keeps(object: &ObjectType, conceals: &dyn Fn(Sensitivity) -> bool) -> bool {
    let mut fields = object.fields.iter();
    fields.any(|field| field.sensitivity.is_some_and(conceals))
}

/// Give `visit` each object type a value of the type `ty` may hold, once,
/// until it answers true.
fn objects<'d>(
    def: &'d Definition,
    ty: &'d TypeExpr,
    visit: &mut dyn FnMut(Holder, &ObjectType) -> bool,
) {
    let mut open = vec![(def, ty)];
    let mut seen: Vec<Holder> = Vec::new();
    while let Some((def, ty)) = open.pop() {
        let (used, id) = match ty {
            TypeExpr::Optional(inner) | TypeExpr::Nullable(inner) | TypeExpr::List(inner) => {
                open.push((def, inner));
                continue;
            }
            TypeExpr::Map(key, inner) | TypeExpr::OrderedMap(key, inner) => {
                open.extend([(def, key.as_ref()), (def, inner.as_ref())]);
                continue;
            }
            TypeExpr::Union(members) => {
                open.extend(members.iter().map(|member| (def, member)));
                continue;
            }
            TypeExpr::Named(name) => (def, def.types.lookup(*name)),
            TypeExpr::Foreign(namespace, name) => match def.foreign_type(*namespace, *name) {
                Some((used, id)) => (used, Some(id)),
                None => continue,
            },
            TypeExpr::Ref(_) | TypeExpr::Instantiation(..) => continue,
        };
        let Some(decl) = id.and_then(|id| used.types.get(id)) else {
            continue;
        };
        if seen.contains(&(std::ptr::from_ref(used), decl.name)) {
            continue;
        }
        seen.push((std::ptr::from_ref(used), decl.name));
        match &decl.kind {
            TypeKind::Object(object) => {
                if visit((std::ptr::from_ref(used), decl.name), object) {
                    return;
                }
                // A node with cases may have bound it as another.
                let others = |def: &'d Definition, ty: &TypeExpr| {
                    let held = def.runtime.get(def).decoder.bound_with(ty).iter();
                    held.map(move |ty| (def, ty))
                };
                open.extend(others(def, ty));
                if !std::ptr::eq(used, def) {
                    open.extend(others(used, &TypeExpr::Named(decl.name)));
                }
                open.extend(object.fields.iter().map(|field| (used, &field.ty)));
            }
            TypeKind::Union(union) => open.extend(union.variants.iter().map(|v| (used, &v.ty))),
            TypeKind::Map(map) => open.extend([(used, &map.key), (used, &map.value)]),
            TypeKind::Codec(codec) => open.push((used, &codec.output)),
            _ => {}
        }
    }
}

//! What `kdlith-wire/1` fixes from a compiled definition: the index of
//! every node, type, field, enum member and union variant, and the shape
//! each field's value is written in, taken from the definition's
//! catalogs into the tables `kdlith_typed::wire::WireSchema` holds.

use kdlith_typed::wire::schema::{
    EntryKind, Layout, NodeEntry, Scalar, Shape, TypeEntry, VariantEntry, WireTables,
};

use crate::bindings::Role;
use crate::definition::Definition;
use crate::types::{Builtin, TypeExpr, TypeKind};

use kdlith_typed::wire::WireSchema;

impl WireTables for Definition {
    /// The tables of the definition, with its digest: what a batch
    /// header pins.
    fn wire_schema(&self) -> WireSchema {
        let mut schema = tables(self);
        schema.digest = parse_digest(&self.digest());
        schema
    }
}

fn tables(def: &Definition) -> WireSchema {
    let names = &def.names;
    let references: Vec<&str> = def
        .references
        .iter()
        .map(|decl| names.resolve(decl.name))
        .collect();
    let shape = |ty: &TypeExpr| shape_of(def, &references, ty);
    let mut types = Vec::with_capacity(def.types.len());
    for (_, decl) in def.types.iter() {
        let name: Box<str> = names.resolve(decl.name).into();
        let kind = if !decl.parameters.is_empty() {
            EntryKind::Template
        } else {
            match &decl.kind {
                TypeKind::Builtin(builtin) => EntryKind::Scalar(match builtin {
                    Builtin::String => Scalar::Text,
                    Builtin::Bool => Scalar::Bool,
                    Builtin::Integer => Scalar::Integer,
                    Builtin::Decimal => Scalar::Decimal,
                    Builtin::U64 => Scalar::U64,
                    _ => Scalar::Any,
                }),
                TypeKind::String(_) => EntryKind::Scalar(Scalar::Text),
                TypeKind::Enum(enumeration) => EntryKind::Enum(
                    enumeration
                        .members
                        .iter()
                        .map(|m| m.name.as_str().into())
                        .collect(),
                ),
                TypeKind::Object(object) => EntryKind::Object(Layout {
                    names: object
                        .fields
                        .iter()
                        .map(|f| names.resolve(f.name).into())
                        .collect(),
                    shapes: object.fields.iter().map(|f| shape(&f.ty)).collect(),
                }),
                TypeKind::Union(union) => EntryKind::Union(
                    union
                        .variants
                        .iter()
                        .map(|v| VariantEntry {
                            discriminator: names.resolve(v.discriminator).into(),
                            prefix: v.prefix.as_deref().map(Into::into),
                            shape: shape(&v.ty),
                        })
                        .collect(),
                ),
                TypeKind::Map(map) => EntryKind::Map(shape(&map.key), shape(&map.value)),
                TypeKind::Codec(codec) => EntryKind::Codec(shape(&codec.output)),
                TypeKind::Asset(_) => EntryKind::Scalar(Scalar::Asset),
                TypeKind::RawKdl => EntryKind::Scalar(Scalar::Raw),
            }
        };
        types.push(TypeEntry { name, kind });
    }
    let nodes = def
        .bindings
        .iter()
        .map(|(_, node)| {
            let name: Box<str> = names.resolve(node.name).into();
            let ty = node
                .ty
                .and_then(|sym| def.types.lookup(sym))
                .map_or(0, |id| index(id.index()));
            let items = matches!(node.role, Some(Role::Record | Role::Declaration));
            let local = (items && node.ty.is_none()).then(|| Layout {
                names: node
                    .fields
                    .iter()
                    .map(|f| names.resolve(f.name).into())
                    .collect(),
                shapes: node
                    .fields
                    .iter()
                    .map(|f| f.ty.as_ref().map_or(Shape::Unknown, &shape))
                    .collect(),
            });
            let type_name = match node.ty {
                Some(sym) => names.resolve(sym).into(),
                None => name.clone(),
            };
            NodeEntry {
                name,
                ty,
                type_name,
                local,
            }
        })
        .collect();
    WireSchema::from_parts(0, types, nodes)
}

fn index(at: usize) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}

fn parse_digest(hex: &str) -> u64 {
    u64::from_str_radix(hex, 16).unwrap_or(0)
}

fn shape_of(def: &Definition, references: &[&str], ty: &TypeExpr) -> Shape {
    let inner = |ty: &TypeExpr| Box::new(shape_of(def, references, ty));
    match ty {
        TypeExpr::Named(sym) => match def.types.lookup(*sym) {
            Some(id) => Shape::Named(index(id.index())),
            None if references.contains(&def.names.resolve(*sym)) => {
                Shape::Scalar(Scalar::Reference)
            }
            None => Shape::Unknown,
        },
        TypeExpr::Optional(ty) => Shape::Optional(inner(ty)),
        TypeExpr::Nullable(ty) => Shape::Nullable(inner(ty)),
        TypeExpr::List(ty) => Shape::List(inner(ty)),
        TypeExpr::Map(key, value) | TypeExpr::OrderedMap(key, value) => {
            Shape::Map(inner(key), inner(value))
        }
        TypeExpr::Ref(_) => Shape::Scalar(Scalar::Reference),
        _ => Shape::Unknown,
    }
}

//! What `kdlith-wire/1` fixes from a compiled definition: the index of
//! every node, type, field, enum member and union variant, and the shape
//! each field's value is written in. Built once per definition; reading
//! it never allocates.

use std::collections::HashMap;

use crate::bindings::Role;
use crate::definition::Definition;
use crate::types::{Builtin, TypeExpr, TypeKind};

/// A built-in or scalar-like type, as a value of it is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scalar {
    Text,
    Bool,
    U64,
    Integer,
    Decimal,
    /// `ValueExpr`: any single scalar.
    Any,
    Reference,
    Asset,
    Raw,
}

/// How one value is written: by the declared type its field names, or
/// generically when the type tells the writer nothing it can use.
#[derive(Clone, Debug)]
pub(crate) enum Shape {
    Unknown,
    Scalar(Scalar),
    /// A type of the definition's catalog, by index.
    Named(u32),
    List(Box<Shape>),
    Map(Box<Shape>, Box<Shape>),
    Optional(Box<Shape>),
    Nullable(Box<Shape>),
}

/// The fields of an object type or a node-local item type, in
/// declaration order: a field's index is its position here.
#[derive(Clone, Debug, Default)]
pub(crate) struct Layout {
    pub(crate) names: Vec<Box<str>>,
    pub(crate) shapes: Vec<Shape>,
}

impl Layout {
    pub(crate) fn names(&self) -> &[Box<str>] {
        &self.names
    }
}

#[derive(Clone, Debug)]
pub(crate) struct VariantEntry {
    pub(crate) discriminator: Box<str>,
    pub(crate) prefix: Option<Box<str>>,
    pub(crate) shape: Shape,
}

#[derive(Clone, Debug)]
pub(crate) enum EntryKind {
    Scalar(Scalar),
    Enum(Vec<Box<str>>),
    Object(Layout),
    Union(Vec<VariantEntry>),
    Map(Shape, Shape),
    Codec(Shape),
    /// A generic declaration: a template no value has as its type.
    Template,
}

#[derive(Clone, Debug)]
pub(crate) struct TypeEntry {
    pub(crate) name: Box<str>,
    pub(crate) kind: EntryKind,
}

#[derive(Clone, Debug)]
pub(crate) struct NodeEntry {
    pub(crate) name: Box<str>,
    /// The catalog index of the node's declared type; `0` when it has
    /// none (index 0 is the built-in `String`, which types no item).
    pub(crate) ty: u32,
    /// The type name the node's items carry by default.
    pub(crate) type_name: Box<str>,
    /// The node-local item type's fields, for an item node bound
    /// without `type=`.
    pub(crate) local: Option<Layout>,
}

/// The index tables of one compiled definition, as `kdlith-wire/1`
/// numbers them, and the definition's digest that pins them.
#[derive(Clone, Debug)]
pub struct WireSchema {
    pub(crate) digest: u64,
    pub(crate) types: Vec<TypeEntry>,
    pub(crate) nodes: Vec<NodeEntry>,
    pub(crate) by_type: HashMap<Box<str>, u32>,
}

/// The layout a record's fields are written in, and the indices its
/// header carries.
pub(crate) struct RecordLayout<'s> {
    pub(crate) node: u32,
    pub(crate) ty: u32,
    pub(crate) layout: Option<&'s Layout>,
}

/// The layout of a block that declares no fields.
pub(crate) static EMPTY: Layout = Layout {
    names: Vec::new(),
    shapes: Vec::new(),
};

impl WireSchema {
    /// The tables of `def`, with its digest: what a batch header pins.
    pub fn new(def: &Definition) -> Self {
        let mut schema = Self::tables(def);
        schema.digest = parse_digest(&def.digest());
        schema
    }

    /// The tables of `def` without computing its digest, for a reader
    /// that writes no batch header.
    fn tables(def: &Definition) -> Self {
        let names = &def.names;
        let references: Vec<&str> = def
            .references
            .iter()
            .map(|decl| names.resolve(decl.name))
            .collect();
        let shape = |ty: &TypeExpr| shape_of(def, &references, ty);
        let mut types = Vec::with_capacity(def.types.len());
        let mut by_type = HashMap::new();
        for (id, decl) in def.types.iter() {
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
            by_type.insert(name.clone(), index(id.index()));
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
        Self {
            digest: 0,
            types,
            nodes,
            by_type,
        }
    }

    /// The digest of the definition the indices were taken from: the
    /// canonical summary's 64-bit FNV-1a digest `vet schema` prints.
    pub fn digest(&self) -> u64 {
        self.digest
    }

    /// The node entry and type a record's header names, and the layout
    /// its fields are written in. `decl` is the binder's node
    /// declaration when the item carries it; a restored item does not,
    /// and is found by its node's name instead.
    pub(crate) fn record_layout(
        &self,
        decl: Option<u32>,
        node_name: &str,
        type_name: &str,
    ) -> RecordLayout<'_> {
        let node = decl
            .filter(|at| (*at as usize) < self.nodes.len())
            .or_else(|| {
                let found = self.nodes.iter().position(|n| {
                    &*n.name == node_name && (&*n.type_name == type_name || n.local.is_some())
                });
                found
                    .or_else(|| self.nodes.iter().position(|n| &*n.name == node_name))
                    .map(index)
            });
        let entry = node.and_then(|at| self.nodes.get(at as usize));
        let node = node.unwrap_or(u32::MAX);
        if let Some(entry) = entry
            && &*entry.type_name == type_name
        {
            if entry.ty != 0 {
                return RecordLayout {
                    node,
                    ty: entry.ty,
                    layout: self.object(entry.ty),
                };
            }
            return RecordLayout {
                node,
                ty: 0,
                layout: entry.local.as_ref(),
            };
        }
        match self.by_type.get(type_name) {
            Some(ty) => RecordLayout {
                node,
                ty: *ty,
                layout: self.object(*ty),
            },
            None => RecordLayout {
                node,
                ty: 0,
                layout: entry.and_then(|entry| entry.local.as_ref()),
            },
        }
    }

    /// The fields of the object type at `ty`.
    pub(crate) fn object(&self, ty: u32) -> Option<&Layout> {
        match &self.types.get(ty as usize)?.kind {
            EntryKind::Object(layout) => Some(layout),
            _ => None,
        }
    }

    /// The layout whose names a record's field block is read with: its
    /// type's, else its node's local type's.
    pub(crate) fn block_layout(&self, node: u32, ty: u32) -> &Layout {
        if ty != 0
            && let Some(layout) = self.object(ty)
        {
            return layout;
        }
        self.nodes
            .get(node as usize)
            .and_then(|entry| entry.local.as_ref())
            .unwrap_or(&EMPTY)
    }

    pub(crate) fn kind(&self, ty: u32) -> Option<&EntryKind> {
        self.types.get(ty as usize).map(|entry| &entry.kind)
    }

    pub(crate) fn type_name(&self, ty: u32) -> Option<&str> {
        self.types.get(ty as usize).map(|entry| &*entry.name)
    }

    pub(crate) fn node_name(&self, node: u32) -> Option<&str> {
        self.nodes.get(node as usize).map(|entry| &*entry.name)
    }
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

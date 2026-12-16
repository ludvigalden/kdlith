//! What `kdlith-wire/1` fixes from a compiled definition: the index of
//! every node, type, field, enum member and union variant, and the shape
//! each field's value is written in. Built once per definition; reading
//! it never allocates.

use std::collections::HashMap;

/// A built-in or scalar-like type, as a value of it is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scalar {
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
pub enum Shape {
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
pub struct Layout {
    pub names: Vec<Box<str>>,
    pub shapes: Vec<Shape>,
}

impl Layout {
    pub fn names(&self) -> &[Box<str>] {
        &self.names
    }
}

#[derive(Clone, Debug)]
pub struct VariantEntry {
    pub discriminator: Box<str>,
    pub prefix: Option<Box<str>>,
    pub shape: Shape,
}

#[derive(Clone, Debug)]
pub enum EntryKind {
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
pub struct TypeEntry {
    pub name: Box<str>,
    pub kind: EntryKind,
}

#[derive(Clone, Debug)]
pub struct NodeEntry {
    pub name: Box<str>,
    /// The catalog index of the node's declared type; `0` when it has
    /// none (index 0 is the built-in `String`, which types no item).
    pub ty: u32,
    /// The type name the node's items carry by default.
    pub type_name: Box<str>,
    /// The node-local item type's fields, for an item node bound
    /// without `type=`.
    pub local: Option<Layout>,
}

/// A compiled definition whose `kdlith-wire/1` index tables can be
/// taken: the engine's `Definition`.
pub trait WireTables {
    fn wire_schema(&self) -> WireSchema;
}

/// The index tables of one compiled definition, as `kdlith-wire/1`
/// numbers them, and the definition's digest that pins them.
#[derive(Clone, Debug)]
pub struct WireSchema {
    pub digest: u64,
    pub types: Vec<TypeEntry>,
    pub nodes: Vec<NodeEntry>,
    pub by_type: HashMap<Box<str>, u32>,
}

/// The layout a record's fields are written in, and the indices its
/// header carries.
pub struct RecordLayout<'s> {
    pub node: u32,
    pub ty: u32,
    pub layout: Option<&'s Layout>,
}

/// The layout of a block that declares no fields.
pub static EMPTY: Layout = Layout {
    names: Vec::new(),
    shapes: Vec::new(),
};

impl WireSchema {
    /// The tables of a compiled definition, with its digest: what a
    /// batch header pins.
    pub fn new<D: WireTables + ?Sized>(def: &D) -> Self {
        def.wire_schema()
    }

    /// The tables as a builder assembles them.
    #[doc(hidden)]
    pub fn from_parts(digest: u64, types: Vec<TypeEntry>, nodes: Vec<NodeEntry>) -> Self {
        let by_type = types
            .iter()
            .enumerate()
            .map(|(at, entry)| (entry.name.clone(), index(at)))
            .collect();
        Self {
            digest,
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
    pub fn record_layout(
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
    pub fn object(&self, ty: u32) -> Option<&Layout> {
        match &self.types.get(ty as usize)?.kind {
            EntryKind::Object(layout) => Some(layout),
            _ => None,
        }
    }

    /// The layout whose names a record's field block is read with: its
    /// type's, else its node's local type's.
    pub fn block_layout(&self, node: u32, ty: u32) -> &Layout {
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

    pub fn kind(&self, ty: u32) -> Option<&EntryKind> {
        self.types.get(ty as usize).map(|entry| &entry.kind)
    }

    pub fn type_name(&self, ty: u32) -> Option<&str> {
        self.types.get(ty as usize).map(|entry| &*entry.name)
    }

    pub fn node_name(&self, node: u32) -> Option<&str> {
        self.nodes.get(node as usize).map(|entry| &*entry.name)
    }
}

fn index(at: usize) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}

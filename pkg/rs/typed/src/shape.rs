//! What a typed processor declares about the definition it reads: its
//! logical types, node declarations, context slots, and the handlers
//! that turn bound items into its own values.

use kdlith_diagnostic::DiagnosticRecord;
use kdlith_diagnostic::registry::{lookup, render};

use crate::roles::{DefinitionKind, Role};
use crate::value::{Fields, FromFields, LogicalType, Mismatch, read_fields};

/// The type expression a Rust type stands for, as the definition spells it.
pub type Expression = fn() -> String;

/// How a handler reads one bound item's fields into a processor's value.
pub type ReadFn<T> = for<'a> fn(Fields<'a>) -> Result<T, Mismatch>;

/// A logical type as a processor declares it.
#[derive(Clone, Copy, Debug)]
pub enum TypeShape {
    String {
        name: &'static str,
    },
    Enum {
        name: &'static str,
        members: &'static [&'static str],
    },
    Object {
        name: &'static str,
        fields: &'static [FieldShape],
    },
    Union {
        name: &'static str,
        variants: &'static [VariantShape],
    },
    /// A named reference type: the declaration type it targets, the
    /// domain it looks up in, and its qualifier names in declaration
    /// order.
    Reference {
        name: &'static str,
        target: &'static str,
        lookup: &'static str,
        qualifiers: &'static [&'static str],
    },
    /// A codec: the expression of the output type a decoded value
    /// carries.
    Codec {
        name: &'static str,
        output: Expression,
    },
    /// A declared map type: the expressions of its key and value types.
    Map {
        name: &'static str,
        key: Expression,
        value: Expression,
    },
    /// An asset type: a location the reading resolved and checked.
    Asset {
        name: &'static str,
    },
}

impl TypeShape {
    pub const fn string(name: &'static str) -> Self {
        Self::String { name }
    }

    pub const fn enumeration(name: &'static str, members: &'static [&'static str]) -> Self {
        Self::Enum { name, members }
    }

    pub const fn object(name: &'static str, fields: &'static [FieldShape]) -> Self {
        Self::Object { name, fields }
    }

    pub const fn union(name: &'static str, variants: &'static [VariantShape]) -> Self {
        Self::Union { name, variants }
    }

    pub const fn reference(
        name: &'static str,
        target: &'static str,
        lookup: &'static str,
        qualifiers: &'static [&'static str],
    ) -> Self {
        Self::Reference {
            name,
            target,
            lookup,
            qualifiers,
        }
    }

    pub const fn codec(name: &'static str, output: Expression) -> Self {
        Self::Codec { name, output }
    }

    pub const fn map(name: &'static str, key: Expression, value: Expression) -> Self {
        Self::Map { name, key, value }
    }

    pub const fn asset(name: &'static str) -> Self {
        Self::Asset { name }
    }

    pub const fn name(&self) -> &'static str {
        match self {
            Self::String { name }
            | Self::Enum { name, .. }
            | Self::Object { name, .. }
            | Self::Union { name, .. }
            | Self::Reference { name, .. }
            | Self::Codec { name, .. }
            | Self::Map { name, .. }
            | Self::Asset { name } => name,
        }
    }
}

/// One field of an object type: its name and the expression of its type.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct FieldShape {
    pub name: &'static str,
    pub expression: Expression,
}

impl FieldShape {
    pub const fn new(name: &'static str, expression: Expression) -> Self {
        Self { name, expression }
    }
}

/// One variant of a union type: its discriminating node name and type.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct VariantShape {
    pub discriminator: &'static str,
    pub expression: Expression,
}

impl VariantShape {
    pub const fn new(discriminator: &'static str, expression: Expression) -> Self {
        Self {
            discriminator,
            expression,
        }
    }
}

/// A Rust type declared for one logical type of a definition.
pub trait Shaped: LogicalType {
    const SHAPE: TypeShape;
}

/// A node declaration: its name, placement, role, and logical type.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct NodeShape {
    pub name: &'static str,
    /// The parents it may appear under; empty for a root node.
    pub parents: &'static [&'static str],
    /// Admitted at the root as well as under `parents` (`root=#true`).
    pub root: bool,
    pub role: Option<Role>,
    pub ty: Option<&'static str>,
}

impl NodeShape {
    /// A root node with no role and no type.
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            parents: &[],
            root: false,
            role: None,
            ty: None,
        }
    }

    pub const fn under(mut self, parents: &'static [&'static str]) -> Self {
        self.parents = parents;
        self
    }

    /// Admit a node placed `under` parents at the root as well.
    pub const fn also_root(mut self) -> Self {
        self.root = true;
        self
    }

    /// Whether the node may appear at the root of a document.
    pub const fn at_root(&self) -> bool {
        self.parents.is_empty() || self.root
    }

    pub const fn record(self) -> Self {
        self.role(Role::Record)
    }

    pub const fn declaration(self) -> Self {
        self.role(Role::Declaration)
    }

    pub const fn contribution(self) -> Self {
        self.role(Role::Contribution)
    }

    pub const fn context_control(self) -> Self {
        self.role(Role::ContextControl)
    }

    pub const fn source_import(self) -> Self {
        self.role(Role::SourceImport)
    }

    pub const fn container(self) -> Self {
        self.role(Role::Container)
    }

    const fn role(mut self, role: Role) -> Self {
        self.role = Some(role);
        self
    }

    pub const fn ty(mut self, ty: &'static str) -> Self {
        self.ty = Some(ty);
        self
    }
}

/// A typed context slot.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct SlotShape {
    pub name: &'static str,
    pub expression: Expression,
    pub namespace: Option<&'static str>,
}

impl SlotShape {
    pub const fn new(name: &'static str, expression: Expression) -> Self {
        Self {
            name,
            expression,
            namespace: None,
        }
    }

    pub const fn in_namespace(mut self, namespace: &'static str) -> Self {
        self.namespace = Some(namespace);
        self
    }
}

/// Reads the bound items of one role and logical type. An item's role
/// and declaring node select a handler registered for that node; failing
/// one, its role and type name select the type's handler.
#[derive(Debug)]
#[non_exhaustive]
pub struct Handler<T> {
    pub role: Role,
    pub ty: &'static str,
    /// The declared node whose items alone this handler reads, when one
    /// type backs several nodes; `None` reads every node of the type.
    pub node: Option<&'static str>,
    pub read: ReadFn<T>,
}

impl<T> Handler<T> {
    /// Read record items of `D`'s logical type as `D`.
    pub const fn record<D: Shaped + FromFields>() -> Self
    where
        T: From<D>,
    {
        Self {
            role: Role::Record,
            ty: D::SHAPE.name(),
            node: None,
            read: read_as::<D, T>,
        }
    }

    /// Read declaration items of `D`'s logical type as `D`.
    pub const fn declaration<D: Shaped + FromFields>() -> Self
    where
        T: From<D>,
    {
        Self {
            role: Role::Declaration,
            ty: D::SHAPE.name(),
            node: None,
            read: read_as::<D, T>,
        }
    }

    /// Read record items of `D`'s logical type through `read`, which
    /// chooses the item's variant: a type backing several nodes reads
    /// into the variant of the node a handler is keyed to.
    pub const fn record_with<D: Shaped>(read: ReadFn<T>) -> Self {
        Self {
            role: Role::Record,
            ty: D::SHAPE.name(),
            node: None,
            read,
        }
    }

    /// Read declaration items of `D`'s logical type through `read`,
    /// which chooses the item's variant.
    pub const fn declaration_with<D: Shaped>(read: ReadFn<T>) -> Self {
        Self {
            role: Role::Declaration,
            ty: D::SHAPE.name(),
            node: None,
            read,
        }
    }

    /// The same handler for items whose type name is `ty`: a node bound
    /// without `type=` yields items named after the node, which its
    /// node-local Rust type reads.
    #[must_use]
    pub const fn named(mut self, ty: &'static str) -> Self {
        self.ty = ty;
        self
    }

    /// The same handler for the items of the declared node `name` alone,
    /// so nodes binding one type can read as distinct values.
    #[must_use]
    pub const fn node(mut self, name: &'static str) -> Self {
        self.node = Some(name);
        self
    }
}

impl<T> Clone for Handler<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Handler<T> {}

fn read_as<D: FromFields, T: From<D>>(fields: Fields<'_>) -> Result<T, Mismatch> {
    read_fields::<D>(fields).map(T::from)
}

/// Everything a typed processor declares about the one definition it
/// reads, grouped by contributing document. Conforming it to a compiled
/// definition proves the two agree before anything is read.
#[derive(Debug)]
#[non_exhaustive]
pub struct Declarations<T: 'static> {
    pub kind: DefinitionKind,
    pub name: &'static str,
    pub version: &'static str,
    pub types: &'static [&'static [TypeShape]],
    pub nodes: &'static [&'static [NodeShape]],
    pub slots: &'static [&'static [SlotShape]],
    pub handlers: &'static [&'static [Handler<T>]],
    /// The used schemas whose types this processor reuses from their own
    /// generated crates, then their own typed uses, transitively: each
    /// use's namespace (below a used schema, the path of namespaces
    /// joined by `.`) and the digest of the definition it resolved to
    /// when the processor was generated.
    pub uses: &'static [(&'static str, &'static str)],
}

impl<T: 'static> Declarations<T> {
    /// The declarations of a processor for the definition `name` at
    /// `version`, with nothing declared yet.
    pub const fn new(kind: DefinitionKind, name: &'static str, version: &'static str) -> Self {
        Self {
            kind,
            name,
            version,
            types: &[],
            nodes: &[],
            slots: &[],
            handlers: &[],
            uses: &[],
        }
    }

    pub const fn types(mut self, types: &'static [&'static [TypeShape]]) -> Self {
        self.types = types;
        self
    }

    pub const fn nodes(mut self, nodes: &'static [&'static [NodeShape]]) -> Self {
        self.nodes = nodes;
        self
    }

    pub const fn slots(mut self, slots: &'static [&'static [SlotShape]]) -> Self {
        self.slots = slots;
        self
    }

    pub const fn handlers(mut self, handlers: &'static [&'static [Handler<T>]]) -> Self {
        self.handlers = handlers;
        self
    }

    /// The reused used schemas, each as its namespace and the digest of
    /// the definition the reused types were generated from.
    pub const fn uses(mut self, uses: &'static [(&'static str, &'static str)]) -> Self {
        self.uses = uses;
        self
    }
}

/// The code a processor's disagreement with what it reads is reported
/// under.
const MISMATCH: &str = "KDLITH-GEN003";

impl<T: 'static> Declarations<T> {
    /// The handler registered for an item's declaring node, else the
    /// one registered for its type.
    #[doc(hidden)]
    pub fn handler(&self, role: Role, node: &str, type_name: &str) -> Option<&'static Handler<T>> {
        let handlers = || {
            self.handlers
                .iter()
                .flat_map(|handlers| handlers.iter())
                .filter(move |handler| handler.role == role && handler.ty == type_name)
        };
        handlers()
            .find(|handler| handler.node == Some(node))
            .or_else(|| handlers().find(|handler| handler.node.is_none()))
    }

    /// The `KDLITH-GEN003` mismatch of a `role` item of `type_name`.
    #[doc(hidden)]
    pub fn failed(&self, role: Role, type_name: &str, reason: &str) -> Box<DiagnosticRecord> {
        let processor = format!("{} {}", self.kind.root_name(), self.name);
        let subject = format!("{} items of type {type_name}", role.name());
        Box::new(mismatch(&processor, &subject, reason))
    }
}

/// The `KDLITH-GEN003` record of a processor disagreeing with what it
/// reads.
#[doc(hidden)]
pub fn mismatch(processor: &str, subject: &str, reason: &str) -> DiagnosticRecord {
    let record = DiagnosticRecord::from_code(MISMATCH)
        .expect("the processor mismatch code is registered and never retired");
    let record = match lookup(MISMATCH) {
        Some(definition) => record.with_message(render(
            definition.message_template,
            &[processor, subject, reason],
        )),
        None => record,
    };
    record.with_origin("processor")
}

//! The roles a node binds under and the authoring level a definition
//! belongs to, as a typed processor declares them.

/// What a session does with a node's bound result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Record,
    Declaration,
    Contribution,
    ContextControl,
    SourceImport,
    Container,
}

impl Role {
    /// The role as a definition spells it.
    pub fn name(self) -> &'static str {
        match self {
            Role::Record => "record",
            Role::Declaration => "declaration",
            Role::Contribution => "contribution",
            Role::ContextControl => "context-control",
            Role::SourceImport => "source-import",
            Role::Container => "container",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "record" => Role::Record,
            "declaration" => Role::Declaration,
            "contribution" => Role::Contribution,
            "context-control" => Role::ContextControl,
            "source-import" => Role::SourceImport,
            "container" => Role::Container,
            _ => return None,
        })
    }
}

/// The name reserved for the meta-schema: the schema every schema
/// definition, its own included, is written in.
pub const META_SCHEMA_NAME: &str = "schema";

/// Which authoring level a definition belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DefinitionKind {
    MetaSchema,
    Schema,
}

impl DefinitionKind {
    /// The root node every definition document opens with: the
    /// meta-schema is the schema named [`META_SCHEMA_NAME`].
    pub fn root_name(self) -> &'static str {
        "schema"
    }

    /// The kind a definition root named `name` declares.
    pub fn of_name(name: &str) -> Self {
        if name == META_SCHEMA_NAME {
            DefinitionKind::MetaSchema
        } else {
            DefinitionKind::Schema
        }
    }

    #[doc(hidden)]
    pub fn origin(self) -> &'static str {
        match self {
            DefinitionKind::MetaSchema => "meta-schema-definition",
            DefinitionKind::Schema => "schema-definition",
        }
    }
}

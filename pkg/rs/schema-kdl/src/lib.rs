//! The reference typed reader for schema definitions: the hand-maintained
//! processor that generated processors mirror. It declares the meta-schema's
//! types, node bindings, and context; reading is the engine's.
pub mod bindings;
pub mod compile;
pub mod contexts;
pub mod processors;
pub mod types;

pub use compile::{
    load_meta_schema, load_meta_schema_sources, load_schema, load_schema_sources,
    load_schema_sources_with, load_schema_with, load_schema_with_uses, seed, with_raw_uses,
};
pub use kdlith_engine::{
    ContributionResolver, LAYERED, Layered, ResolutionCall, SharedContributionResolver,
    SharedResolver, Unresolvable, ValueResolver,
};
pub use processors::{
    DECLARATIONS, Item, reader, reader_with_contribution_resolver, reader_with_resolver,
};

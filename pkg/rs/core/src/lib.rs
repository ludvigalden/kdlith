//! The reading core of kdlith: everything a program needs to read
//! documents against a schema, and nothing of generation, formatting or
//! the command line.
//!
//! It is one surface over the crates a reading runs through — the parser
//! ([`parse`]), the model ([`model`]), the diagnostics ([`diagnostic`]),
//! the runtime ([`runtime`]), the engine that compiles definitions and
//! binds, links and reads documents ([`engine`]), and the definition
//! loaders with the reference processor for the meta-schema
//! ([`schema`]) — and it adds the compiled-schema cache ([`cache`]),
//! which keeps what a load compiled in memory for the process and, where
//! a host names a directory, on disk for later processes of the same
//! build.
//!
//! The stable contracts later layers build on (an item wire, a C ABI, a
//! WebAssembly module) are built over this crate; the compiled form of a
//! definition stays internal to it.

pub mod cache;
mod record;
mod store;

pub use kdlith_diagnostic as diagnostic;
pub use kdlith_engine as engine;
pub use kdlith_model as model;
pub use kdlith_parse as parse;
pub use kdlith_runtime as runtime;
pub use kdlith_schema_kdl as schema;

pub use cache::{Compiled, Event, Load, Outcome, SchemaCache, build_identity};
pub use kdlith_diagnostic::DiagnosticRecord;
pub use kdlith_engine::{
    CheckScope, DataReader, Definition, Extensions, ReadOptions, Source, SourceHome, SourceTree,
    TypedItem, TypedReader, UseMode,
};
pub use store::Refusal;

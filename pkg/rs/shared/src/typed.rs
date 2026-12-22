//! A shared-backend generated crate's reader: documents read by the
//! core, their batches typed here by position through the crate's
//! handlers.

use std::cell::RefCell;
use std::path::Path;

use kdlith_typed::Declarations;
use kdlith_typed::wire::{Cursor, kind};
use kdlith_typed::{WireRecord, decode_records};

use crate::core::{Error, Host, ReadOptions, Schema, status};

/// One item of a shared reading.
///
/// Its debug form prints no item it does not type, which may hold a secret.
#[non_exhaustive]
pub enum TypedItem<'r, T> {
    /// A record, typed.
    Record(WireRecord<'r, T>),
    /// A declaration, typed; its identity is set.
    Declaration(WireRecord<'r, T>),
    /// A diagnostic, as its JSON record.
    Diagnostic(serde_json::Value),
    /// Any other item (a document, a link, a source set): its
    /// `kdlith-wire/1` kind and payload.
    Other { kind: u64, body: &'r [u8] },
}

impl<T: std::fmt::Debug> std::fmt::Debug for TypedItem<'_, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TypedItem::Record(held) => f.debug_tuple("Record").field(held).finish(),
            TypedItem::Declaration(held) => f.debug_tuple("Declaration").field(held).finish(),
            TypedItem::Diagnostic(held) => f.debug_tuple("Diagnostic").field(held).finish(),
            TypedItem::Other { kind, body } => f
                .debug_struct("Other")
                .field("kind", kind)
                .field("body", &format_args!("[{} bytes]", body.len()))
                .finish(),
        }
    }
}

/// How a [`TypedReader`] drives the core.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Form {
    /// Pause/resume (`kdlith_step`): the core reads on its own thread,
    /// binding the next batch while this one is typed. The default;
    /// a core without it (the WebAssembly one) is read synchronously.
    #[default]
    Stepping,
    /// The synchronous form (`kdlith_read`): the core reads on the
    /// calling thread, and each batch is typed before the next is bound.
    Synchronous,
}

/// A reader of documents written in a schema, typed through a
/// generated crate's declarations.
pub struct TypedReader<'s, T: 'static> {
    schema: &'s Schema,
    declarations: &'static Declarations<T>,
    options: ReadOptions,
    form: Form,
}

impl<'s, T: 'static> TypedReader<'s, T> {
    pub fn new(schema: &'s Schema, declarations: &'static Declarations<T>) -> Self {
        Self {
            schema,
            declarations,
            options: ReadOptions::default(),
            form: Form::default(),
        }
    }

    /// The reader driving the core in `form`.
    pub fn with_form(mut self, form: Form) -> Self {
        self.form = form;
        self
    }

    /// The reader with `options`: profiles, root, named sources, scope
    /// and the wire flags.
    pub fn with_options(mut self, options: ReadOptions) -> Self {
        self.options = options;
        self
    }

    pub fn schema(&self) -> &'s Schema {
        self.schema
    }

    /// Read the entry documents at `entries`, each item to `each`.
    /// `Ok(true)` when an error diagnostic was among the items.
    pub fn read(
        &self,
        entries: &[&Path],
        each: &mut dyn FnMut(TypedItem<'_, T>),
    ) -> Result<bool, Error> {
        self.read_with(Entries::Paths(entries), None, each)
    }

    /// Read entry documents held in memory, each `(shown name, text)`.
    pub fn read_sources(
        &self,
        sources: &[(&str, &str)],
        each: &mut dyn FnMut(TypedItem<'_, T>),
    ) -> Result<bool, Error> {
        self.read_with(Entries::Sources(sources), None, each)
    }

    /// Read as [`TypedReader::read`] does, the host answering what the
    /// reading asks (a request of a kind it does not serve is answered
    /// as [`crate::default_answer`] says).
    pub fn read_with(
        &self,
        entries: Entries<'_>,
        host: Option<&mut dyn Host>,
        each: &mut dyn FnMut(TypedItem<'_, T>),
    ) -> Result<bool, Error> {
        let mut reader = self.schema.reader(&self.options)?;
        match entries {
            Entries::Paths(paths) => {
                for path in paths {
                    reader.add_path(path)?;
                }
            }
            Entries::Sources(sources) => {
                for (name, text) in sources {
                    reader.add_source(name, text)?;
                }
            }
        }
        let wire = self.schema.wire();
        let each = RefCell::new(each);
        let mut broken: Option<Error> = None;
        let mut give = |batch: &[u8]| {
            let decoded = decode_records(
                wire,
                self.declarations,
                batch,
                &mut |record| {
                    let item = if record.identity.is_some() {
                        TypedItem::Declaration(record)
                    } else {
                        TypedItem::Record(record)
                    };
                    (each.borrow_mut())(item);
                },
                &mut |item, body| {
                    let item = match item {
                        kind::DIAGNOSTIC => Cursor::new(body)
                            .str()
                            .ok()
                            .and_then(|text| serde_json::from_str(text).ok())
                            .map_or(TypedItem::Other { kind: item, body }, TypedItem::Diagnostic),
                        _ => TypedItem::Other { kind: item, body },
                    };
                    (each.borrow_mut())(item);
                },
            );
            match decoded {
                Ok(()) => true,
                Err(error) => {
                    broken = Some(Error::new(status::DECODE, error.to_string()));
                    false
                }
            }
        };
        let read = match self.form {
            Form::Stepping => reader.read_stepping(host, &mut give),
            Form::Synchronous => reader.read(host, &mut give),
        };
        if let Some(error) = broken {
            return Err(error);
        }
        read
    }
}

/// The entry documents of a reading.
#[derive(Clone, Copy, Debug)]
pub enum Entries<'a> {
    Paths(&'a [&'a Path]),
    Sources(&'a [(&'a str, &'a str)]),
}

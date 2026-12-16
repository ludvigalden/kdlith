//! Validating raw subtrees: a reading that asks for it reads each raw
//! subtree naming a used schema with that schema, at the point bound
//! items reach the caller in document order, and reports what the
//! nested reading found at host positions.

use std::collections::BTreeMap;
use std::sync::Arc;

use kdlith_diagnostic::{ByteSpan, DiagnosticRecord, Label, Severity};
use kdlith_model::{DocumentPlace, Field, Item, RawSubtree, RawValidated, SourceId, Value};
use kdlith_runtime::NormPath;

use crate::bindings::Source as FieldSource;
use crate::data::{DataReader, ReadOptions, SourceHome};
use crate::definition::Definition;
use crate::diag::{RAW_UNAVAILABLE, RAW_UNVALIDATED, UNRESOLVED_SCHEMA, record};
use crate::link::{LinkInputs, check_reading};
use crate::typed::{FromValue, RawKdl};

const ORIGIN: &str = "data-document";

/// Whether a reading validates the raw subtrees it binds against the
/// used schemas their bindings name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum RawPolicy {
    /// Raw subtrees are kept as text and never read: every reading but
    /// `vet data`.
    #[default]
    Off,
    /// Each raw subtree is read with its used schema; one whose schema
    /// cannot be had is an error (`KDLITH-RAW003`).
    Require,
    /// As `Require`, but a subtree whose schema cannot be had is left
    /// unvalidated with a note (`KDLITH-RAW004`).
    AllowUnvalidated,
}

/// A used schema a host resolved ahead of a reading for its raw
/// subtrees, or the records saying why it could not.
#[derive(Clone, Debug)]
pub(crate) enum RawUse {
    Found {
        definition: Arc<Definition>,
        /// The used schema's root document as a use shows it.
        shown: Option<String>,
    },
    Unavailable(Vec<DiagnosticRecord>),
}

/// The used schema one namespace's subtrees are read with.
struct Foreign {
    definition: Arc<Definition>,
    shown: Option<String>,
}

/// Whether `definition` binds any raw subtree.
pub(crate) fn binds_raw(definition: &Definition) -> bool {
    definition.bindings.iter().any(|(_, decl)| {
        decl.fields.iter().any(|field| {
            field
                .sources
                .iter()
                .any(|source| matches!(source, FieldSource::Raw { .. }))
        })
    })
}

/// The use namespaces `definition`'s raw bindings name whose use the
/// definition's load left unresolved, in declaration order: what a host
/// resolves for a validating reading ([`ReadOptions::with_raw_schema`]).
pub fn unresolved_raw_uses(definition: &Definition) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for (_, decl) in definition.bindings.iter() {
        for field in &decl.fields {
            for source in &field.sources {
                if let FieldSource::Raw {
                    schema: Some(schema),
                    ..
                } = source
                {
                    let namespace = definition.names.resolve(*schema);
                    let unresolved = definition
                        .used(namespace)
                        .is_some_and(|decl| decl.resolved.is_none());
                    if unresolved && !found.iter().any(|known| known == namespace) {
                        found.push(namespace.to_owned());
                    }
                }
            }
        }
    }
    found
}

/// The validation of one reading: the documents it has shown, and each
/// namespace's used schema once looked up.
pub(crate) struct RawCheck<'o> {
    host: &'o Definition,
    options: &'o ReadOptions,
    /// Each document's shown path, and the source directory it is a
    /// file of when it is one.
    documents: BTreeMap<SourceId, (String, Option<DocumentPlace>)>,
    schemas: BTreeMap<String, Result<Foreign, Vec<DiagnosticRecord>>>,
    /// Whether an error record was delivered.
    pub(crate) failed: bool,
}

impl<'o> RawCheck<'o> {
    pub(crate) fn new(host: &'o Definition, options: &'o ReadOptions) -> Self {
        Self {
            host,
            options,
            documents: BTreeMap::new(),
            schemas: BTreeMap::new(),
            failed: false,
        }
    }

    /// Deliver `item` to `sink`, validating its raw subtrees first, then
    /// the records their readings kept.
    pub(crate) fn deliver(&mut self, mut item: Item, sink: &mut dyn FnMut(Item)) {
        let found = match &mut item {
            Item::Document(document) => {
                self.documents.insert(
                    document.source,
                    (document.path.clone(), document.place.clone()),
                );
                Vec::new()
            }
            Item::Record(record) => self.fields(&record.node_name, &mut record.fields),
            Item::Declaration(declaration) => {
                self.fields(&declaration.node_name, &mut declaration.fields)
            }
            _ => Vec::new(),
        };
        sink(item);
        for record in found {
            self.failed |= record.severity == Severity::Error;
            sink(Item::Diagnostic(Box::new(record)));
        }
    }

    fn fields(&mut self, node: &str, fields: &mut [Field]) -> Vec<DiagnosticRecord> {
        let mut found = Vec::new();
        for field in fields {
            if let Value::Raw(raw) = &mut field.value
                && raw.schema.is_some()
            {
                found.extend(self.validate(node, &field.name, raw));
            }
        }
        found
    }

    fn validate(&mut self, node: &str, field: &str, raw: &mut RawSubtree) -> Vec<DiagnosticRecord> {
        let Some(namespace) = raw.schema.clone() else {
            return Vec::new();
        };
        let (host, place) = self
            .documents
            .get(&raw.source)
            .cloned()
            .unwrap_or_else(|| (raw.document().to_owned(), None));
        if !self.schemas.contains_key(&namespace) {
            let looked = self.lookup(&namespace);
            self.schemas.insert(namespace.clone(), looked);
        }
        let foreign = match &self.schemas[&namespace] {
            Ok(foreign) => foreign,
            Err(failures) => {
                return vec![self.unavailable(node, field, &namespace, raw, &host, failures)];
            }
        };
        // Each subtree names its own profile: one the used schema lacks
        // is the binding's fault, whatever the policy.
        if let Some(profile) = &raw.profile {
            let used = &foreign.definition;
            let declared = used
                .profiles
                .iter()
                .any(|decl| used.names.resolve(decl.name) == profile);
            if !declared {
                let name = format!("{profile} of used schema {namespace}");
                return vec![
                    record(UNRESOLVED_SCHEMA, &["profile", &name], ORIGIN)
                        .with_source(host.as_str())
                        .with_span(
                            ByteSpan::new(raw.span.start.offset, raw.span.end.offset),
                            Some(raw.span.start.line),
                            Some(raw.span.start.column),
                        ),
                ];
            }
        }
        let definition = Arc::clone(&foreign.definition);
        let shown = foreign.shown.clone();
        let mut typed = match RawKdl::from_value(&Value::Raw(Box::new(raw.clone()))) {
            Ok(typed) => typed,
            Err(_) => return Vec::new(),
        };
        typed.origin.path = host.clone();
        let source = crate::typed::raw_source(&typed, place.as_ref().and_then(home));
        let mut options = self.options.for_raw(raw.profile.as_deref());
        options = options.with_threads(1);
        let reader = DataReader::new(&definition);
        let mut records: Vec<DiagnosticRecord> = Vec::new();
        let mut inputs = LinkInputs::new(&definition);
        let read = reader.read_sources(&[source], &options, &mut |item: Item| {
            if let Item::Diagnostic(record) = &item {
                records.push((**record).clone());
            }
            inputs.observe(&item);
        });
        match read {
            Ok(_) => records.extend(check_reading(&inputs).diagnostics),
            Err(error) => {
                let failure = DiagnosticRecord::from_code(RAW_UNAVAILABLE)
                    .expect("engine diagnostic codes are registered")
                    .with_message(error.to_string());
                return vec![self.unavailable(node, field, &namespace, raw, &host, &[failure])];
            }
        }
        let mut note = format!(
            "in used schema {namespace}, read as schema {} version {}",
            definition.name,
            definition.version.as_deref().unwrap_or("-"),
        );
        if let Some(profile) = &raw.profile {
            note.push_str(" profile ");
            note.push_str(profile);
        }
        let kept: Vec<DiagnosticRecord> = records
            .into_iter()
            .map(|record| {
                typed.rebase(record).with_label(Label::new(
                    shown.clone(),
                    ByteSpan::new(0, 0),
                    note.clone(),
                ))
            })
            .collect();
        if !kept.iter().any(|record| record.severity == Severity::Error) {
            raw.validated = Some(RawValidated::new(
                definition.name.clone(),
                definition.version.clone().unwrap_or_default(),
                definition.digest(),
            ));
        }
        kept
    }

    /// The used schema `namespace` names: the host definition's own
    /// resolution of the use, else one the host passed.
    fn lookup(&self, namespace: &str) -> Result<Foreign, Vec<DiagnosticRecord>> {
        let resolved = self
            .host
            .used(namespace)
            .and_then(|decl| decl.resolved.as_ref())
            .map(|resolved| Foreign {
                definition: Arc::clone(&resolved.definition),
                shown: Some(resolved.entry.shown()),
            });
        let foreign = match resolved {
            Some(foreign) => foreign,
            None => match self.options.raw_use(namespace) {
                Some(RawUse::Found { definition, shown }) => Foreign {
                    definition: Arc::clone(definition),
                    shown: shown.clone(),
                },
                Some(RawUse::Unavailable(records)) => return Err(records.clone()),
                None => {
                    return Err(vec![
                        DiagnosticRecord::from_code(RAW_UNAVAILABLE)
                            .expect("engine diagnostic codes are registered")
                            .with_message("the reading was given no resolution of it"),
                    ]);
                }
            },
        };
        Ok(foreign)
    }

    /// `KDLITH-RAW003`, or `KDLITH-RAW004` when the policy allows it,
    /// at the subtree's own span, carrying the first failure's message
    /// and every failure's code.
    fn unavailable(
        &self,
        node: &str,
        field: &str,
        namespace: &str,
        raw: &RawSubtree,
        host: &str,
        failures: &[DiagnosticRecord],
    ) -> DiagnosticRecord {
        let reason = failures
            .first()
            .and_then(|failure| failure.message.clone())
            .unwrap_or_else(|| "it was not resolved".to_owned());
        let code = if self.options.raw_policy() == RawPolicy::AllowUnvalidated {
            RAW_UNVALIDATED
        } else {
            RAW_UNAVAILABLE
        };
        let mut found = record(code, &[field, node, namespace, &reason], ORIGIN)
            .with_source(host)
            .with_span(
                ByteSpan::new(raw.span.start.offset, raw.span.end.offset),
                Some(raw.span.start.line),
                Some(raw.span.start.column),
            );
        for failure in failures {
            if failure.code != RAW_UNAVAILABLE && !found.related.contains(&failure.code) {
                found.related.push(failure.code.clone());
            }
        }
        found
    }
}

/// The place a nested reading anchors a host document's text at: the
/// source directory the host document is a file of.
fn home(place: &DocumentPlace) -> Option<SourceHome> {
    let dir = NormPath::parse(&place.dir).ok()?;
    Some(match &place.source {
        Some(source) => SourceHome::Named {
            source: source.clone(),
            dir,
        },
        None => SourceHome::LocalAt { dir },
    })
}
